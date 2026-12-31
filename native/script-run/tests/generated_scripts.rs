//! Scripts generated from the script API's declarations (REQ-8058 part
//! 4(a)): each calls the API's members with random and extreme arguments
//! in a random order, at the top level, on ticks and from inside its own
//! callbacks, and is run by the runner with every process boundary
//! encoded (part 1). The properties:
//!
//! - nothing crashes: the run does not panic, and no container traps;
//! - nothing would restart a helper: the run is not broken (status 5);
//! - every refusal is a clean error the script receives: whatever a call
//!   throws, or a promise it returns rejects with, is an `Error` with a
//!   message, never another value.
//!
//! The members are every member of every interface the declarations of
//! neoteletext-common's `api/` declare (`generated/*.d.ts` and
//! `declarations/nt-audio.d.ts`), read by a small reader of the
//! declarations' own form, so a member added there is called here without
//! a change to this file; the test fails when a member reachable from `nt`
//! is never called. An object a script calls a member on is one the API
//! gave it, through a property, a member's result or a callback's
//! argument, kept by the type its declaration names.
//!
//! The test is ignored in the push gate's debug run: the full gate runs it
//! in release (`scripts/check.sh` `full_steps`). neoteletext-common is
//! found as the gate finds it (`scripts/gate.sh`): where
//! `NEOTELETEXT_COMMON` names it, or at `~/devel/neoteletext-common`.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]

mod common;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::path::PathBuf;

use common::{Given, message, run, status};
use script_run::Status;
use script_run::blobs::find;
use script_run::run::LOG_FILE;

/// The environment variable that names neoteletext-common's checkout,
/// the gate's own, and where it is looked for without it.
const COMMON_VARIABLE: &str = "NEOTELETEXT_COMMON";
const COMMON_DEFAULT: &str = "devel/neoteletext-common";
/// The declarations the members are read from, under the checkout.
const DECLARATIONS: [&str; 6] = [
    "api/generated/nt-common.d.ts",
    "api/generated/nt-teletext.d.ts",
    "api/generated/nt-regis.d.ts",
    "api/generated/nt-naplps.d.ts",
    "api/generated/nt-audio-settings.d.ts",
    "api/declarations/nt-audio.d.ts",
];
/// The environment variable that sets how many scripts are run, for a
/// longer run by hand.
const SCRIPTS_VARIABLE: &str = "NT_GENERATED_SCRIPTS";
/// How many scripts the full gate runs: each renderer 40 times, so that
/// every method is an action's own several times on each renderer's page
/// (253 in turns of 120 a script).
const DEFAULT_SCRIPTS: u64 = 120;
/// The ticks a run lasts, and the tick the script reports what it called:
/// a few before the end, so that the report is made before the run's last
/// step.
const TICKS: u64 = 60;
const REPORT_TICK: u64 = TICKS - 5;
/// The ticks between two reports of what a script has called so far.
const TELL_TICKS: u64 = 5;
/// The calls a script makes: some at the top level, the rest on ticks and
/// from callbacks.
const ACTIONS: usize = 240;
const TOP_LEVEL_ACTIONS: usize = 40;
/// How deep an argument's value nests: an object's fields, an array's
/// elements.
const MOST_DEPTH: u32 = 3;
/// How many aliases a type is followed through before it is given a wild
/// value: deeper than any chain in the declarations, short of a cycle.
const MOST_ALIASES: u32 = 8;
/// The hexadecimal digits of the called-members map one log line carries:
/// under the log's line bound, `MAX_LOG_CHARS` (400), with room for its
/// prefix.
const CALLED_DIGITS_PER_LINE: usize = 300;
const _: () = assert!(CALLED_DIGITS_PER_LINE + 32 < protocol::script::MAX_LOG_CHARS);
/// The renderers, one a script; each script's page is drawn in one.
const RENDERERS: [&str; 3] = ["teletext", "regis", "naplps"];
/// The keys every script claims and its input presses.
const KEYS: [&str; 4] = ["Enter", "a", "ArrowUp", "Escape"];
/// The stops that are a script's own doing: a time, memory or stack
/// limit passed, or its callbacks failed one after another. A trap is
/// the container failing, and is a crash.
const OWN_STOPS: [&str; 4] = ["Time", "Memory", "Stack", "Failures"];

/// A seed's numbers: `SplitMix64` (Steele, Lea and Flood, "Fast splittable
/// pseudorandom number generators", OOPSLA 2014), so that a failure names
/// a seed that makes the same script again.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 { 0 } else { usize::try_from(self.next() % bound as u64).unwrap() }
    }

    /// True once in `times`.
    fn one_in(&mut self, times: usize) -> bool {
        self.below(times) == 0
    }

    fn pick<'a, T>(&mut self, choices: &'a [T]) -> &'a T {
        &choices[self.below(choices.len())]
    }
}

// ---------------------------------------------------------------- the declarations

/// A parameter of a declared method.
#[derive(Clone, Debug)]
struct Parameter {
    type_text: String,
    optional: bool,
    rest: bool,
}

/// A declared member: a method, or a property.
#[derive(Clone, Debug)]
struct Member {
    interface: String,
    name: String,
    /// A method's parameters; none for a property.
    parameters: Option<Vec<Parameter>>,
    /// A method's result, or a property's type.
    type_text: String,
    readonly: bool,
    /// A class's constructor, called with `new`.
    constructs: bool,
    /// The method's own type parameters and their constraints.
    generics: BTreeMap<String, String>,
}

/// An interface, or a class, or an object type written inline.
#[derive(Default, Debug)]
struct Interface {
    extends: Vec<String>,
    members: Vec<usize>,
    generics: BTreeMap<String, String>,
}

/// The global object's own name among the interfaces: what `declare
/// function` and `declare const` declare.
const GLOBAL: &str = "globalThis";

#[derive(Default, Debug)]
struct Api {
    interfaces: BTreeMap<String, Interface>,
    aliases: BTreeMap<String, String>,
    members: Vec<Member>,
}

/// The text without its comments; strings are kept whole.
fn without_comments(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut kept = String::with_capacity(text.len());
    let mut at = 0;
    while at < characters.len() {
        let character = characters[at];
        let next = characters.get(at + 1).copied();
        if character == '/' && next == Some('*') {
            at += 2;
            while at < characters.len() && !(characters[at] == '*' && characters.get(at + 1) == Some(&'/')) {
                at += 1;
            }
            at += 2;
        } else if character == '/' && next == Some('/') {
            while at < characters.len() && characters[at] != '\n' {
                at += 1;
            }
        } else if matches!(character, '"' | '\'' | '`') {
            kept.push(character);
            at += 1;
            while at < characters.len() && characters[at] != character {
                if characters[at] == '\\' {
                    kept.push(characters[at]);
                    at += 1;
                }
                if let Some(inside) = characters.get(at) {
                    kept.push(*inside);
                }
                at += 1;
            }
            if at < characters.len() {
                kept.push(character);
            }
            at += 1;
        } else {
            kept.push(character);
            at += 1;
        }
    }
    kept
}

/// Where the bracket opened at byte `open` closes: brackets of every kind
/// and strings nest. With `angles`, `<` and `>` count too, but not the
/// arrow's `=>`.
fn closing(text: &str, open: usize, angles: bool) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0_i32;
    let mut at = open;
    while at < bytes.len() {
        match bytes[at] {
            b'"' | b'\'' | b'`' => {
                let quote = bytes[at];
                at += 1;
                while at < bytes.len() && bytes[at] != quote {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
            }
            b'(' | b'[' | b'{' => depth += 1,
            b'<' if angles => depth += 1,
            b'>' if angles && !(at > 0 && bytes[at - 1] == b'=') => depth -= 1,
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return Some(at);
        }
        at += 1;
    }
    None
}

/// The text split at each `separator` outside brackets, strings and type
/// arguments.
fn split_top(text: &str, separator: u8) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut parts = Vec::new();
    let (mut depth, mut start, mut at) = (0_i32, 0, 0);
    while at < bytes.len() {
        match bytes[at] {
            b'"' | b'\'' | b'`' => {
                let quote = bytes[at];
                at += 1;
                while at < bytes.len() && bytes[at] != quote {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
            }
            b'(' | b'[' | b'{' | b'<' => depth += 1,
            b'>' if !(at > 0 && bytes[at - 1] == b'=') => depth -= 1,
            b')' | b']' | b'}' => depth -= 1,
            byte if byte == separator && depth == 0 => {
                parts.push(text[start..at].trim().to_owned());
                start = at + 1;
            }
            _ => {}
        }
        at += 1;
    }
    parts.push(text[start..].trim().to_owned());
    parts.retain(|part| !part.is_empty());
    parts
}

/// The identifier at the start of `text`, and what follows it.
fn identifier(text: &str) -> (&str, &str) {
    let end = text.find(|character: char| !(character.is_alphanumeric() || character == '_' || character == '$')).unwrap_or(text.len());
    (&text[..end], &text[end..])
}

/// A `<...>` list of type parameters at the start of `text`, as names and
/// constraints, and what follows it.
fn type_parameters(text: &str) -> (BTreeMap<String, String>, &str) {
    let mut generics = BTreeMap::new();
    if !text.starts_with('<') {
        return (generics, text);
    }
    let Some(end) = closing(text, 0, true) else { return (generics, text) };
    for parameter in split_top(&text[1..end], b',') {
        let (name, rest) = identifier(&parameter);
        let constraint = rest.trim().strip_prefix("extends").map_or("unknown", str::trim);
        let constraint = constraint.split_once('=').map_or(constraint, |(constraint, _)| constraint.trim());
        generics.insert(name.to_owned(), constraint.to_owned());
    }
    (generics, &text[end + 1..])
}

impl Api {
    fn read(texts: &[String]) -> Self {
        let mut api = Self::default();
        for text in texts {
            api.statements(&without_comments(text));
        }
        api
    }

    fn statements(&mut self, text: &str) {
        let mut rest = text.trim_start();
        while !rest.is_empty() {
            let statement = rest.strip_prefix("export ").unwrap_or(rest);
            rest = if let Some(after) = statement.strip_prefix("interface ") {
                self.interface(after, false)
            } else if let Some(after) = statement.strip_prefix("declare class ") {
                self.interface(after, true)
            } else if let Some(after) = statement.strip_prefix("type ") {
                self.alias(after)
            } else if let Some(after) = statement.strip_prefix("declare function ") {
                self.global_function(after)
            } else if let Some(after) = statement.strip_prefix("declare const ") {
                self.global_constant(after)
            } else {
                // Anything else the declarations hold is skipped a line at
                // a time.
                statement.split_once('\n').map_or("", |(_, after)| after)
            }
            .trim_start();
        }
    }

    /// `interface Name<...> extends A, B { members }`.
    fn interface<'a>(&mut self, text: &'a str, class: bool) -> &'a str {
        let (name, after) = identifier(text);
        let (generics, after) = type_parameters(after.trim_start());
        let Some(open) = after.find('{') else { return "" };
        let extends: Vec<String> = after[..open]
            .trim()
            .strip_prefix("extends")
            .map(|list| split_top(list, b',').iter().map(|base| identifier(base.trim()).0.to_owned()).collect())
            .unwrap_or_default();
        let Some(close) = closing(after, open, false) else { return "" };
        let body = &after[open + 1..close];
        let interface = self.interfaces.entry(name.to_owned()).or_default();
        interface.extends.extend(extends);
        interface.generics.extend(generics);
        self.members_of(name, body, class);
        after[close + 1..].trim_start().strip_prefix(';').unwrap_or(&after[close + 1..])
    }

    /// `type Name<...> = text;`.
    fn alias<'a>(&mut self, text: &'a str) -> &'a str {
        let (name, after) = identifier(text);
        let (_, after) = type_parameters(after.trim_start());
        let Some(after) = after.trim_start().strip_prefix('=') else { return "" };
        let statement = split_top(after, b';').into_iter().next().unwrap_or_default();
        let end = after.find(statement.as_str()).map_or(after.len(), |start| start + statement.len());
        self.aliases.insert(name.to_owned(), statement);
        after[end..].trim_start().strip_prefix(';').unwrap_or(&after[end..])
    }

    fn global_function<'a>(&mut self, text: &'a str) -> &'a str {
        let statement_end = statement_end(text);
        self.member(GLOBAL, &text[..statement_end], false);
        &text[(statement_end + 1).min(text.len())..]
    }

    fn global_constant<'a>(&mut self, text: &'a str) -> &'a str {
        let statement_end = statement_end(text);
        self.member(GLOBAL, &format!("readonly {}", &text[..statement_end]), false);
        &text[(statement_end + 1).min(text.len())..]
    }

    fn members_of(&mut self, interface: &str, body: &str, class: bool) {
        for text in split_top(body, b';') {
            self.member(interface, &text, class);
        }
    }

    /// One member's declaration: `readonly name?: Type`, or
    /// `name<T extends C>(parameters): Result`.
    fn member(&mut self, interface: &str, text: &str, class: bool) {
        let text = text.trim();
        let (readonly, text) = text.strip_prefix("readonly ").map_or((false, text), |rest| (true, rest.trim_start()));
        let (name, after) = identifier(text);
        if name.is_empty() {
            // An index signature or a call signature: no member to call by
            // name.
            return;
        }
        let after = after.strip_prefix('?').unwrap_or(after).trim_start();
        let (generics, after) = type_parameters(after);
        let after = after.trim_start();
        let (parameters, type_text) = if after.starts_with('(') {
            let Some(close) = closing(after, 0, false) else { return };
            let parameters = split_top(&after[1..close], b',').iter().map(|parameter| parse_parameter(parameter)).collect();
            (Some(parameters), after[close + 1..].trim_start().strip_prefix(':').unwrap_or("void").trim().to_owned())
        } else if let Some(type_text) = after.strip_prefix(':') {
            (None, type_text.trim().to_owned())
        } else {
            return;
        };
        let constructs = class && name == "constructor";
        let type_text = if type_text.starts_with('{') && closing(&type_text, 0, false) == Some(type_text.len() - 1) {
            // An object type written inline is an interface of its own.
            let inline = format!("{interface}.{name}");
            self.interfaces.entry(inline.clone()).or_default();
            self.members_of(&inline, &type_text[1..type_text.len() - 1], false);
            inline
        } else if constructs {
            interface.to_owned()
        } else {
            type_text
        };
        let (interface, name) = if constructs { (GLOBAL.to_owned(), interface.to_owned()) } else { (interface.to_owned(), name.to_owned()) };
        let index = self.members.len();
        self.members.push(Member { interface: interface.clone(), name, parameters, type_text, readonly, constructs, generics });
        self.interfaces.entry(interface).or_default().members.push(index);
    }

    /// The interface a type names, followed through aliases: the names of
    /// the interfaces a value of it may be, and whether it is a list of
    /// them.
    fn kinds_of(&self, type_text: &str, generics: &BTreeMap<String, String>, depth: u32) -> (BTreeSet<String>, bool) {
        let mut kinds = BTreeSet::new();
        let mut list = false;
        if depth > MOST_ALIASES {
            return (kinds, list);
        }
        for branch in split_top(type_text, b'|') {
            let branch = branch.trim().strip_prefix("readonly ").unwrap_or(branch.trim());
            if let Some(element) = branch.strip_suffix("[]") {
                list = true;
                kinds.extend(self.kinds_of(element.trim_start_matches('(').trim_end_matches(')'), generics, depth + 1).0);
            } else if branch.starts_with('[') {
                list = true;
                for element in split_top(&branch[1..branch.len() - 1], b',') {
                    kinds.extend(self.kinds_of(&element, generics, depth + 1).0);
                }
            } else {
                let (name, after) = identifier(branch);
                if name == "Promise" {
                    let inside = after.trim().trim_start_matches('<').trim_end_matches('>');
                    let (inner, inner_list) = self.kinds_of(inside, generics, depth + 1);
                    kinds.extend(inner);
                    list |= inner_list;
                } else if let Some(constraint) = generics.get(name) {
                    kinds.extend(self.kinds_of(constraint, generics, depth + 1).0);
                } else if after.starts_with('[')
                    && let Some(interface) = self.interfaces.get(name)
                {
                    // One field of a map from names to types: any of them.
                    for &index in &interface.members {
                        kinds.extend(self.kinds_of(&self.members[index].type_text, generics, depth + 1).0);
                    }
                } else if self.interfaces.contains_key(name) {
                    kinds.insert(name.to_owned());
                } else if let Some(alias) = self.aliases.get(name) {
                    let (inner, inner_list) = self.kinds_of(alias, generics, depth + 1);
                    kinds.extend(inner);
                    list |= inner_list;
                }
            }
        }
        (kinds, list)
    }

    /// Each interface with the interfaces that extend it, itself among
    /// them: an object of any of them has its members.
    fn subtypes(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut subtypes: BTreeMap<String, BTreeSet<String>> = self.interfaces.keys().map(|name| (name.clone(), BTreeSet::from([name.clone()]))).collect();
        let mut changed = true;
        while changed {
            changed = false;
            for (name, interface) in &self.interfaces {
                for base in &interface.extends {
                    let below = subtypes.get(name).cloned().unwrap_or_default();
                    let entry = subtypes.entry(base.clone()).or_default();
                    for sub in below {
                        changed |= entry.insert(sub);
                    }
                }
            }
        }
        subtypes
    }
}

impl Api {
    /// The members a script can come to: those of the interfaces that the
    /// global object's and `nt`'s properties, results and callbacks give,
    /// and theirs in turn; the options a script itself writes are not
    /// among them. In the order they are come to, breadth first.
    fn reachable(&self) -> Vec<usize> {
        let mut seen = BTreeSet::from([GLOBAL.to_owned(), "Nt".to_owned()]);
        let mut waiting: VecDeque<String> = [GLOBAL.to_owned(), "Nt".to_owned()].into();
        let mut members = Vec::new();
        while let Some(name) = waiting.pop_front() {
            let Some(interface) = self.interfaces.get(&name) else { continue };
            let mut gives: BTreeSet<String> = interface.extends.iter().cloned().collect();
            for &index in &interface.members {
                let member = &self.members[index];
                members.push(index);
                let mut generics = interface.generics.clone();
                generics.extend(member.generics.clone());
                gives.extend(self.kinds_of(&member.type_text, &generics, 0).0);
                for parameter in member.parameters.iter().flatten().filter(|parameter| parameter.type_text.contains("=>")) {
                    for given in callback_parameters(&parameter.type_text) {
                        gives.extend(self.kinds_of(&given.type_text, &generics, 0).0);
                    }
                }
            }
            for given in gives {
                if seen.insert(given.clone()) {
                    waiting.push_back(given);
                }
            }
        }
        members
    }
}

/// The parameters of a function type written `(name: Type, ...) => Type`.
fn callback_parameters(type_text: &str) -> Vec<Parameter> {
    type_text
        .find('(')
        .and_then(|open| closing(type_text, open, false).map(|close| &type_text[open + 1..close]))
        .map(|parameters| split_top(parameters, b',').iter().map(|parameter| parse_parameter(parameter)).collect())
        .unwrap_or_default()
}

/// Where a `declare` statement ends: its `;` outside brackets.
fn statement_end(text: &str) -> usize {
    let first = split_top(text, b';').into_iter().next().unwrap_or_default();
    text.find(first.as_str()).map_or(text.len(), |start| start + first.len())
}

fn parse_parameter(text: &str) -> Parameter {
    let text = text.trim();
    let (rest, text) = text.strip_prefix("...").map_or((false, text), |after| (true, after));
    let (_, after) = identifier(text);
    let (optional, after) = after.strip_prefix('?').map_or((false, after), |after| (true, after));
    let (type_text, optional) = match after.split_once('=') {
        // A default value makes it optional.
        Some((type_text, _)) if !type_text.contains(':') => ("unknown".to_owned(), true),
        _ => (after.trim_start().strip_prefix(':').unwrap_or("unknown").trim().to_owned(), optional),
    };
    Parameter { type_text, optional, rest }
}

// ---------------------------------------------------------------- the values

/// Numbers at a bound or past one: zero and its sign, the integer ranges'
/// ends, beyond the exact integers, the non-finite and fractions.
const NUMBERS: [&str; 22] = [
    "0",
    "-0",
    "1",
    "-1",
    "2",
    "255",
    "256",
    "-129",
    "65535",
    "65536",
    "2147483647",
    "-2147483648",
    "4294967296",
    "9007199254740993",
    "1e308",
    "-1e308",
    "5e-324",
    "0.5",
    "NaN",
    "Infinity",
    "-Infinity",
    "1.0000001",
];
/// Strings at a bound or past one: empty, a full stop (what an id may not
/// start with), controls, a lone surrogate, combining marks, past every
/// length bound, a number, and names the API uses.
const STRINGS: [&str; 16] = [
    "\"\"",
    "\".\"",
    "\"a\"",
    "\"\\u0000\\u001b[2J\"",
    "\"\\ud800\"",
    "\"e\\u0301\\u0301\\u0301\\u0301\\u0301\\u0301\\u0301\\u0301\"",
    "\"x\".repeat(70000)",
    "\"\\u{1F600}\".repeat(300)",
    "\"0\"",
    "\"-1\"",
    "\"level\"",
    "\"synth303\"",
    "\"Enter\"",
    "\".rock\"",
    "\"https://channel.test/101\"",
    "\"__proto__\"",
];
/// Values of no declared type: what a script may pass anywhere.
const WILD: [&str; 18] = [
    "undefined",
    "null",
    "NaN",
    "true",
    "[]",
    "{}",
    "[[[[[]]]]]",
    "Symbol(\"generated\")",
    "(() => {})",
    "new Proxy({}, { get() { throw new Error(\"generated: a proxy's field\"); } })",
    "({ valueOf() { throw new Error(\"generated: valueOf\"); }, toString() { throw new Error(\"generated: toString\"); } })",
    "Object.create(null)",
    "new Uint8Array(0)",
    "new Uint8Array(65537)",
    "Array.from({ length: 5000 }, (_, at) => at)",
    "\"x\".repeat(70000)",
    "-1",
    "1e308",
];

/// What a script's own throws say first, so that a clean error of the
/// script's own making is told from one the API threw.
const OWN_ERROR: &str = "generated:";

/// The generator of one script.
struct Writer<'a> {
    api: &'a Api,
    numbers: Numbers,
    /// How many actions the script has, for a callback to run one.
    actions: usize,
    /// The values still to be made by their types in this action, of
    /// [`MOST_VALUES`].
    values_left: u32,
}

/// The most values of one action made by their types; those after are of
/// [`WILD`]. An object of a field for each device, whose fields are such
/// objects again, otherwise grew one action to 700 KB, and the script past
/// the longest a page may have (`protocol::script::MAX_SCRIPT_BYTES`).
const MOST_VALUES: u32 = 400;

impl Writer<'_> {
    /// A value of `type_text`, at `depth` of nesting.
    fn value(&mut self, type_text: &str, generics: &BTreeMap<String, String>, depth: u32) -> String {
        self.values_left = self.values_left.saturating_sub(1);
        if depth > MOST_DEPTH || self.values_left == 0 || self.numbers.one_in(8) {
            return (*self.numbers.pick(&WILD)).to_owned();
        }
        let branches = split_top(type_text, b'|');
        let branch = if branches.is_empty() { "unknown".to_owned() } else { self.numbers.pick(&branches).clone() };
        let branch = branch.trim().strip_prefix("readonly ").unwrap_or(branch.trim()).to_owned();
        self.value_of_branch(&branch, generics, depth)
    }

    fn value_of_branch(&mut self, branch: &str, generics: &BTreeMap<String, String>, depth: u32) -> String {
        if branch.starts_with('"') || branch.starts_with('\'') || branch.parse::<f64>().is_ok() || matches!(branch, "true" | "false" | "null" | "undefined") {
            return branch.to_owned();
        }
        if branch.starts_with('`') {
            return if self.numbers.one_in(2) { "\"#fff\"".to_owned() } else { (*self.numbers.pick(&STRINGS)).to_owned() };
        }
        if branch.starts_with('(') && branch.contains("=>") {
            return self.callback(branch);
        }
        if branch.starts_with('(') && branch.ends_with(')') {
            return self.value(&branch[1..branch.len() - 1], generics, depth);
        }
        if let Some(element) = branch.strip_suffix("[]") {
            return self.list(element, generics, depth);
        }
        if branch.starts_with('[') && branch.ends_with(']') {
            let elements: Vec<String> = split_top(&branch[1..branch.len() - 1], b',').iter().map(|element| self.value(element, generics, depth + 1)).collect();
            return format!("[{}]", elements.join(", "));
        }
        if branch.starts_with('{') && branch.ends_with('}') {
            return self.inline_object(&branch[1..branch.len() - 1], generics, depth);
        }
        let (name, after) = identifier(branch);
        match name {
            "number" => (*self.numbers.pick(&NUMBERS)).to_owned(),
            "string" | "keyof" => (*self.numbers.pick(&STRINGS)).to_owned(),
            "boolean" => if self.numbers.one_in(2) { "true" } else { "false" }.to_owned(),
            "unknown" | "any" | "object" | "never" | "void" => (*self.numbers.pick(&WILD)).to_owned(),
            "Uint8Array" | "Int32Array" | "Float64Array" | "Float32Array" | "Int16Array" | "Uint16Array" => {
                format!("new {name}({})", self.numbers.pick(&["0", "1", "16", "4096", "65537"]))
            }
            "ArrayBuffer" => "new ArrayBuffer(16)".to_owned(),
            "ReadonlyArray" | "Array" => self.list(after.trim().trim_start_matches('<').trim_end_matches('>'), generics, depth),
            "Readonly" | "Partial" | "Required" | "NonNullable" => self.value(after.trim().trim_start_matches('<').trim_end_matches('>'), generics, depth),
            "Record" => {
                let arguments = split_top(after.trim().trim_start_matches('<').trim_end_matches('>'), b',');
                let field = arguments.get(1).cloned().unwrap_or_default();
                format!("{{ \"0\": {}, a: {} }}", self.value(&field, generics, depth + 1), self.value(&field, generics, depth + 1))
            }
            _ => {
                if let Some(constraint) = generics.get(name).cloned() {
                    self.value(&constraint, generics, depth + 1)
                } else if let Some(alias) = self.api.aliases.get(name).cloned() {
                    self.value(&alias, generics, depth + 1)
                } else if self.api.interfaces.contains_key(name) {
                    self.object(name, generics, depth)
                } else {
                    (*self.numbers.pick(&WILD)).to_owned()
                }
            }
        }
    }

    fn list(&mut self, element: &str, generics: &BTreeMap<String, String>, depth: u32) -> String {
        let element = element.trim().trim_start_matches('(').trim_end_matches(')').to_owned();
        if self.numbers.one_in(6) {
            // Past any list's bound, with elements of the declared type.
            let one = self.value(&element, generics, depth + 1);
            return format!("Array.from({{ length: {} }}, () => ({one}))", self.numbers.pick(&["257", "1025", "70000"]));
        }
        let count = self.numbers.below(5);
        let elements: Vec<String> = (0..count).map(|_| self.value(&element, generics, depth + 1)).collect();
        format!("[{}]", elements.join(", "))
    }

    /// An object of an interface's properties, each optional one at times
    /// left out, at times a field of no declared name added.
    fn object(&mut self, name: &str, generics: &BTreeMap<String, String>, depth: u32) -> String {
        let Some(interface) = self.api.interfaces.get(name) else { return "{}".to_owned() };
        let members: Vec<Member> = interface.members.iter().map(|index| self.api.members[*index].clone()).collect();
        let mut fields = Vec::new();
        for member in members {
            if self.numbers.one_in(4) {
                continue;
            }
            let value = match &member.parameters {
                Some(_) => self.callback("() => void"),
                None => self.value(&member.type_text, generics, depth + 1),
            };
            fields.push(format!("{}: {value}", json(&member.name)));
        }
        if self.numbers.one_in(6) {
            fields.push(format!("undeclared: {}", self.numbers.pick(&WILD)));
        }
        format!("({{ {} }})", fields.join(", "))
    }

    fn inline_object(&mut self, body: &str, generics: &BTreeMap<String, String>, depth: u32) -> String {
        let mut fields = Vec::new();
        for member in split_top(body, b';').iter().flat_map(|part| split_top(part, b',')) {
            let member = member.trim().strip_prefix("readonly ").unwrap_or(member.trim());
            let (name, after) = identifier(member);
            if name.is_empty() || self.numbers.one_in(4) {
                continue;
            }
            let after = after.strip_prefix('?').unwrap_or(after);
            let Some(type_text) = after.trim_start().strip_prefix(':') else { continue };
            fields.push(format!("{}: {}", json(name), self.value(type_text, generics, depth + 1)));
        }
        format!("({{ {} }})", fields.join(", "))
    }

    /// A function the API calls back: one that keeps what it is given by
    /// its parameters' types, one that throws, or one that runs another of
    /// the script's actions, so that the API is called from inside its own
    /// callbacks.
    fn callback(&mut self, type_text: &str) -> String {
        let kinds: Vec<String> =
            callback_parameters(type_text).iter().map(|parameter| kinds_literal(&self.api.kinds_of(&parameter.type_text, &BTreeMap::new(), 0).0)).collect();
        match self.numbers.below(4) {
            0 => format!("((...given) => {{ throw new Error(\"{OWN_ERROR} a callback\"); }})"),
            1 => format!("((...given) => {{ __act({}); }})", self.numbers.below(self.actions)),
            _ => format!("((...given) => {{ __given(given, [{}]); }})", kinds.join(", ")),
        }
    }

    /// The arguments of a call of `member`: its declared parameters, at
    /// times one of them wild, at times one fewer or one more.
    fn arguments(&mut self, member: &Member) -> String {
        let generics = self.generics_of(member);
        let parameters = member.parameters.clone().unwrap_or_default();
        let mut values: Vec<String> = Vec::new();
        for parameter in &parameters {
            if parameter.optional && self.numbers.one_in(3) {
                break;
            }
            let count = if parameter.rest { self.numbers.below(4) } else { 1 };
            for _ in 0..count {
                let type_text = if parameter.rest { parameter.type_text.trim_end_matches("[]").to_owned() } else { parameter.type_text.clone() };
                values.push(if self.numbers.one_in(7) { (*self.numbers.pick(&WILD)).to_owned() } else { self.value(&type_text, &generics, 0) });
            }
        }
        if self.numbers.one_in(10) {
            values.pop();
        }
        if self.numbers.one_in(10) {
            values.push((*self.numbers.pick(&WILD)).to_owned());
        }
        values.join(", ")
    }

    fn generics_of(&self, member: &Member) -> BTreeMap<String, String> {
        let mut generics = self.api.interfaces.get(&member.interface).map(|interface| interface.generics.clone()).unwrap_or_default();
        generics.extend(member.generics.clone());
        generics
    }
}

fn json(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            _ => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

fn kinds_literal(kinds: &BTreeSet<String>) -> String {
    format!("[{}]", kinds.iter().map(|kind| json(kind)).collect::<Vec<_>>().join(", "))
}

// ---------------------------------------------------------------- the script

/// The script's own part: the pool of objects the API gave it, kept by
/// type; the call of an action on one; the check of what a call threw;
/// and the report of what it called.
const PRELUDE: &str = r#"
const __pool = new Map();
const __most = 32;
const __called = new Uint8Array(__members);
let __errors = 0, __unclean = 0, __noDetail = 0, __reported = false;
function __keep(value, kinds, list) {
  if (value === null || (typeof value !== "object" && typeof value !== "function")) return;
  if (typeof value.then === "function") {
    try { value.then((settled) => __keep(settled, kinds, list), (error) => __caught(-1, error)); } catch (error) { __caught(-1, error); }
    return;
  }
  if (list && typeof value.length === "number") {
    for (let at = 0; at < Math.min(value.length, 8); at++) { try { __keep(value[at], kinds, false); } catch (error) { __caught(-1, error); } }
  }
  for (const kind of [...kinds, ""]) {
    let kept = __pool.get(kind);
    if (kept === undefined) { kept = []; __pool.set(kind, kept); }
    if (kept.length < __most && !kept.includes(value)) kept.push(value);
  }
}
function __given(given, kinds) {
  for (let at = 0; at < given.length; at++) __keep(given[at], kinds[at] ?? [], false);
}
function __caught(member, error) {
  __errors++;
  let clean = false;
  try { clean = error instanceof Error && typeof error.message === "string" && error.message.length > 0; } catch (_) {}
  if (!clean) {
    __unclean++;
    let what = "?";
    try { what = typeof error + " " + String(error).slice(0, 120); } catch (_) {}
    nt.log(`UNCLEAN ${member} ${what}`);
  } else {
    try { if (!error.message.startsWith(__own) && error.detail === undefined) __noDetail++; } catch (_) {}
  }
}
function __do(member, subtypes, name, pick, call, kinds, list) {
  let candidates = [];
  for (const kind of subtypes) for (const value of __pool.get(kind) ?? []) candidates.push(value);
  if (candidates.length > 0) {
    __called[member] = 1;
  } else {
    for (const value of __pool.get("") ?? []) { try { if (name in value) candidates.push(value); } catch (_) {} }
  }
  if (candidates.length === 0) return false;
  try { __keep(call(candidates[pick % candidates.length]), kinds, list); } catch (error) { __caught(member, error); }
  return true;
}
// Actions whose object the script has not yet, tried again on later ticks.
const __waiting = [];
function __act(action) { if (!__acts[action]()) __waiting.push(action); }
function __again() {
  for (const action of __waiting.splice(0, 16)) __act(action);
}
// Told now and then too, for a script a limit of its own stops before its
// last report.
function __tell() {
  let hex = "";
  for (let at = 0; at < __called.length; at += 4) {
    let digit = 0;
    for (let bit = 0; bit < 4; bit++) digit |= (__called[at + bit] ?? 0) << bit;
    hex += digit.toString(16);
  }
  for (let at = 0; at < hex.length; at += __digits) nt.log(`CALLED ${at} ${hex.slice(at, at + __digits)}`);
}
function __report() {
  if (__reported) return;
  __reported = true;
  __tell();
  nt.log(`ERRORS ${__errors} UNCLEAN ${__unclean} NODETAIL ${__noDetail}`);
}
"#;

/// One generated script and the members it calls.
fn script(api: &Api, subtypes: &BTreeMap<String, BTreeSet<String>>, (reads, targets): (&[usize], &[usize]), renderer: &str, seed: u64) -> String {
    let mut writer = Writer { api, numbers: Numbers(seed), actions: ACTIONS, values_left: MOST_VALUES };
    let mut text = format!(
        "/*! nt {{\"api\": 3, \"renderer\": \"{renderer}\", \"keys\": {}, \"text\": true, \"pointer\": \"move\", \"wheel\": true, \"tick\": 1}} */\n",
        kinds_literal(&KEYS.iter().map(|key| (*key).to_owned()).collect())
    );
    writeln!(text, "const __members = {};\nconst __digits = {CALLED_DIGITS_PER_LINE};\nconst __own = {};", api.members.len(), json(OWN_ERROR)).unwrap();
    text.push_str(PRELUDE);
    writeln!(text, "__keep(nt, [\"Nt\"], false);\n__keep(globalThis, [\"{GLOBAL}\"], false);\nconst __acts = [];").unwrap();
    // First every property a script can come to is read, breadth first, so
    // that the pool holds the API's own objects before any action.
    for &index in reads {
        let member = &api.members[index];
        let (kinds, list) =
            api.kinds_of(&member.type_text, &api.interfaces.get(&member.interface).map(|interface| interface.generics.clone()).unwrap_or_default(), 0);
        let within = subtypes.get(&member.interface).cloned().unwrap_or_else(|| BTreeSet::from([member.interface.clone()]));
        let name = json(&member.name);
        writeln!(text, "__do({index}, {}, {name}, 0, (target) => target[{name}], {}, {list});", kinds_literal(&within), kinds_literal(&kinds)).unwrap();
    }
    for action in 0..ACTIONS {
        writer.values_left = MOST_VALUES;
        // Every other action takes the next method or settable property a
        // script can come to, in turn over the seeds of one renderer; the
        // rest are any member at all.
        let index = if action % 2 == 0 && !targets.is_empty() {
            let turn = seed / RENDERERS.len() as u64 * (ACTIONS / 2) as u64 + (action / 2) as u64;
            targets[usize::try_from(turn % targets.len() as u64).unwrap()]
        } else {
            writer.numbers.below(api.members.len())
        };
        let member = &api.members[index];
        let (kinds, list) = api.kinds_of(&member.type_text, &writer.generics_of(member), 0);
        let call = match (&member.parameters, member.constructs) {
            (Some(_), true) => format!("(target) => new target[{}]({})", json(&member.name), writer.arguments(member)),
            (Some(_), false) => format!("(target) => target[{}]({})", json(&member.name), writer.arguments(member)),
            (None, _) if !member.readonly && writer.numbers.one_in(2) => {
                let generics = writer.generics_of(member);
                format!("(target) => {{ target[{}] = {}; }}", json(&member.name), writer.value(&member.type_text, &generics, 0))
            }
            (None, _) => format!("(target) => target[{}]", json(&member.name)),
        };
        let within = subtypes.get(&member.interface).cloned().unwrap_or_else(|| BTreeSet::from([member.interface.clone()]));
        writeln!(
            text,
            "__acts[{action}] = () => __do({index}, {}, {}, {}, {call}, {}, {list});",
            kinds_literal(&within),
            json(&member.name),
            writer.numbers.next() % u64::from(u32::MAX),
            kinds_literal(&kinds)
        )
        .unwrap();
    }
    // The order: some at the top level, the rest on ticks before the report.
    let mut on_ticks: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    for action in TOP_LEVEL_ACTIONS..ACTIONS {
        let tick = 1 + writer.numbers.next() % (REPORT_TICK - 1);
        on_ticks.entry(tick).or_default().push(action);
    }
    for action in 0..TOP_LEVEL_ACTIONS {
        writeln!(text, "__act({action});").unwrap();
    }
    let schedule: Vec<String> = on_ticks.iter().map(|(tick, actions)| format!("{tick}: {actions:?}")).collect();
    writeln!(
        text,
        "const __schedule = {{ {} }};\nnt.addEventListener(\"tick\", (event) => {{\n  if (event.tick >= {REPORT_TICK}) {{ __report(); return; }}\n  if (event.tick % {TELL_TICKS} === 0) __tell();\n  for (const action of __schedule[event.tick] ?? []) __act(action);\n  __again();\n}});",
        schedule.join(", ")
    )
    .unwrap();
    text
}

/// Input for a run: the keys the script claims, text, the pointer, the
/// wheel, focus and the tab hidden and shown, at random ticks.
fn input(seed: u64) -> String {
    let mut numbers = Numbers(seed ^ 0x1A2B_3C4D);
    let mut lines = String::new();
    for tick in 1..REPORT_TICK {
        if !numbers.one_in(3) {
            continue;
        }
        let (x, y) = (numbers.below(1000), numbers.below(600));
        let line = match numbers.below(9) {
            0 => format!("keydown {}", numbers.pick(&KEYS)),
            1 => format!("keyup {}", numbers.pick(&KEYS)),
            2 => format!("key {}", numbers.pick(&KEYS)),
            3 => "text h\u{e9}llo".to_owned(),
            4 => format!("pointer down {x} {y} button=1 buttons=1"),
            5 => format!("pointer move {x} {y}"),
            6 => format!("pointer up {x} {y}"),
            7 => format!("wheel 30 -390 at={},{}", x / 25, y / 25),
            _ => (*numbers.pick(&["focus", "blur", "hide", "show"])).to_owned(),
        };
        writeln!(lines, "{tick} {line}").unwrap();
    }
    lines
}

fn common_checkout() -> PathBuf {
    let checkout = std::env::var_os(COMMON_VARIABLE).map_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(COMMON_DEFAULT), PathBuf::from);
    assert!(checkout.join("api").is_dir(), "no neoteletext-common at {}: set {COMMON_VARIABLE} to its checkout", checkout.display());
    checkout
}

/// What the reader of the declarations makes of a small declaration of
/// each form it reads.
#[test]
fn the_declarations_are_read() {
    let api = Api::read(&[r#"
        /** A comment { with braces }; and a semicolon. */
        type Kind = "a" | "b";
        interface Base { readonly id: string; }
        interface Thing<T extends Kind> extends Base {
          // A line comment.
          readonly kind: T;
          title: string;
          move(x: number, y?: number, ...rest: readonly Kind[]): Thing<T>;
          on<K extends Kind>(type: K, listener: (event: Base) => void): void;
          readonly keys: { down(name: string): boolean; pressed(name: string): boolean };
          [name: string]: unknown;
        }
        declare const nt: Thing<"a">;
        declare function regis(strings: TemplateStringsArray, ...values: unknown[]): void;
        declare class Source { constructor(url: string); close(): void; }
    "#
    .to_owned()]);
    let names: BTreeSet<String> = api.members.iter().map(|member| format!("{}.{}", member.interface, member.name)).collect();
    let expected: BTreeSet<String> = [
        "Base.id",
        "Thing.kind",
        "Thing.title",
        "Thing.move",
        "Thing.on",
        "Thing.keys",
        "Thing.keys.down",
        "Thing.keys.pressed",
        "globalThis.nt",
        "globalThis.regis",
        "globalThis.Source",
        "Source.close",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(names, expected);
    let moving = api.members.iter().find(|member| member.name == "move").unwrap();
    let parameters = moving.parameters.as_ref().unwrap();
    assert_eq!(
        parameters.iter().map(|parameter| (parameter.type_text.as_str(), parameter.optional, parameter.rest)).collect::<Vec<_>>(),
        [("number", false, false), ("number", true, false), ("readonly Kind[]", false, true)]
    );
    assert_eq!(api.kinds_of(&moving.type_text, &BTreeMap::new(), 0), (BTreeSet::from(["Thing".to_owned()]), false));
    assert_eq!(api.subtypes()["Base"], BTreeSet::from(["Base".to_owned(), "Thing".to_owned()]));
    assert_eq!(api.aliases["Kind"], "\"a\" | \"b\"");
}

/// REQ-8058 part 4(a): the generated scripts run without a crash, a
/// broken boundary or an unclean error, and between them call every
/// member of every interface reachable from `nt`.
#[test]
#[ignore = "REQ-8058 part 4(a)'s generated scripts, some minutes in a debug build: the full gate runs them in release (scripts/check.sh full_steps); by hand with --ignored and neoteletext-common's checkout"]
fn generated_scripts_call_every_member_cleanly() {
    let checkout = common_checkout();
    let texts: Vec<String> = DECLARATIONS
        .iter()
        .map(|path| std::fs::read_to_string(checkout.join(path)).unwrap_or_else(|error| panic!("{}: {error}", checkout.join(path).display())))
        .collect();
    let api = Api::read(&texts);
    assert!(
        api.interfaces.contains_key("Nt") && api.members.len() > 100,
        "the declarations read as {} members: {:?}",
        api.members.len(),
        api.interfaces.keys()
    );
    let subtypes = api.subtypes();
    let reachable = api.reachable();
    let acted = |member: &Member| member.parameters.is_some() || !member.readonly;
    let reads: Vec<usize> = reachable.iter().copied().filter(|&index| api.members[index].parameters.is_none()).collect();
    let targets: Vec<usize> = reachable.iter().copied().filter(|&index| acted(&api.members[index])).collect();
    let scripts = std::env::var(SCRIPTS_VARIABLE).ok().and_then(|count| count.parse().ok()).unwrap_or(DEFAULT_SCRIPTS);
    let kept = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("generated-scripts");
    std::fs::create_dir_all(&kept).unwrap();
    let ticks = TICKS.to_string();
    let arguments: &[&str] = &["--ticks", &ticks];
    let mut called = vec![false; api.members.len()];
    let (mut stops, mut errors, mut no_detail) = (BTreeMap::<String, u64>::new(), 0_u64, 0_u64);
    let mut faults = Vec::new();
    for seed in 0..scripts {
        let renderer = RENDERERS[usize::try_from(seed % RENDERERS.len() as u64).unwrap()];
        let page = script(&api, &subtypes, (&reads, &targets), renderer, seed);
        // Every other seed, a channel script too, of its own.
        let channel = (seed % 2 == 1).then(|| script(&api, &subtypes, (&reads, &targets), renderer, seed ^ 0xC4A2_2E15));
        let input = input(seed);
        let path = kept.join(format!("seed-{seed}.js"));
        std::fs::write(&path, &page).unwrap();
        let given = Given { arguments, page: Some(&page), channel: channel.as_deref(), input: Some(&input), ..Given::default() };
        let Ok(made) = std::panic::catch_unwind(|| run(&given)) else {
            faults.push(format!("seed {seed} ({}): the run panicked", path.display()));
            continue;
        };
        let (status, said, lines) =
            (status(&made), message(&made), find(&made, LOG_FILE).map(|bytes| String::from_utf8_lossy(bytes).into_owned()).unwrap_or_default());
        match status {
            Status::Matched => {}
            status if status == Status::Stopped || said.contains("the container is stopped (") => {
                let reason = OWN_STOPS.iter().find(|reason| said.contains(*reason)).map_or("another", |reason| *reason);
                *stops.entry(reason.to_owned()).or_default() += 1;
                if reason == "another" {
                    faults.push(format!("seed {seed} ({}): stopped by no limit of its own: {said}", path.display()));
                }
            }
            _ => faults.push(format!("seed {seed} ({}): {status:?}: {said}", path.display())),
        }
        for line in lines.lines() {
            // The report's own line carries the word too.
            if let Some((_, unclean)) = line.split_once("UNCLEAN ").filter(|_| !line.contains("ERRORS ")) {
                faults.push(format!("seed {seed} ({}): an unclean error: {unclean}", path.display()));
            }
            if let Some((_, report)) = line.split_once("CALLED ") {
                let (offset, digits) = report.split_once(' ').unwrap();
                let offset: usize = offset.parse().unwrap();
                for (at, digit) in digits.chars().enumerate() {
                    let digit = digit.to_digit(16).unwrap();
                    for bit in 0..4 {
                        if digit & (1 << bit) != 0
                            && let Some(member) = called.get_mut((offset + at) * 4 + bit)
                        {
                            *member = true;
                        }
                    }
                }
            }
            if let Some((_, counts)) = line.split_once("ERRORS ") {
                let numbers: Vec<u64> = counts.split(' ').filter_map(|word| word.parse().ok()).collect();
                errors += numbers.first().copied().unwrap_or(0);
                no_detail += numbers.get(2).copied().unwrap_or(0);
            }
        }
    }
    // Every method and settable property of an interface whose object some
    // script held is called at least once.
    let reached: BTreeSet<&str> = called.iter().zip(&api.members).filter(|(called, _)| **called).map(|(_, member)| member.interface.as_str()).collect();
    let never: Vec<String> = targets
        .iter()
        .filter(|&&index| !called[index] && reached.contains(api.members[index].interface.as_str()))
        .map(|&index| format!("{}.{}", api.members[index].interface, api.members[index].name))
        .collect();
    let unreached: BTreeSet<&str> = api.members.iter().map(|member| member.interface.as_str()).filter(|interface| !reached.contains(interface)).collect();
    println!(
        "{scripts} scripts, {} members of {} interfaces: {} called, {} of the {} methods and settable properties a script can come to; errors caught {errors}, of which without their detail {no_detail}; stops {stops:?}; interfaces no script reached: {unreached:?}",
        api.members.len(),
        api.interfaces.len(),
        called.iter().filter(|called| **called).count(),
        targets.iter().filter(|&&index| called[index]).count(),
        targets.len(),
    );
    assert!(faults.is_empty(), "{} faults:\n{}", faults.len(), faults.join("\n"));
    assert!(never.is_empty(), "members of reached interfaces never called: {never:?}");
}
