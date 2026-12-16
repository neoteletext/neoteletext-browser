//! The sound API's tables against neoteletext-common's (rdm TODO-7908;
//! `neoteletext-common/docs/script-api.md` sections 3.5.4, 3.5.6 and
//! 3.5.14 item 5). The prelude's `nt.sound.kinds` is written from the
//! engine's tables (`ops::sound_tables` shares its code), and
//! neoteletext-common generates its declarations and its data of
//! `nt.sound.kinds` from the export of those tables it checks in. These
//! tests fail on any difference between the two: an engine whose tables
//! changed under a moved pin, or a checkout whose export or generated
//! files are stale.
//!
//! neoteletext-common is found as the gate finds it (`scripts/gate.sh`):
//! where `NEOTELETEXT_COMMON` names it, or at `~/devel/neoteletext-common`.
//! With `NT_BLESS` set, the export test writes the export there first, as
//! the other kept files of these tests are written.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]

mod common;

use std::path::{Path, PathBuf};

use common::{assert_checks, lines, page, script, tick};

/// The environment variable that names neoteletext-common's checkout,
/// the gate's own (`scripts/gate.sh`), and where it is looked for without
/// it, under the home folder.
const COMMON_VARIABLE: &str = "NEOTELETEXT_COMMON";
const COMMON_DEFAULT: &str = "devel/neoteletext-common";
/// The export of the engine's tables, checked in beside the schemas.
const EXPORT: &str = "api/schemas/nt-audio.tables.json";
/// What neoteletext-common's generator (`api/tools/sound.mts`) writes of
/// `nt.sound.kinds` from the export.
const GENERATED_KINDS: &str = "api/generated/nt-audio-kinds.json";
/// The engine's crate whose tables the prelude reads, as `Cargo.lock`
/// names it.
const ENGINE_PACKAGE: &str = "neoteletext-audio-instruments";
/// The most differences the comparison logs: a few, so that the check's
/// own lines fit in a step's log (`MAX_LOG_LINES`).
const MOST_DIFFERENCES: usize = 16;
const _: () = assert!(MOST_DIFFERENCES < neoteletext_script::limits::MAX_LOG_LINES);

fn common_checkout() -> PathBuf {
    let checkout = std::env::var_os(COMMON_VARIABLE).map_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(COMMON_DEFAULT), PathBuf::from);
    assert!(checkout.join("api").is_dir(), "no neoteletext-common at {}: set {COMMON_VARIABLE} to its checkout", checkout.display());
    checkout
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|error| {
        panic!("{}: {error}; in neoteletext-common, write it with this test under NT_BLESS and then `node api/tools/generate.mts`", path.display())
    })
}

/// The commit of the engine this build reads its tables from: the
/// commit `native/Cargo.lock` resolves the engine's crate to, which the
/// pin in `native/Cargo.toml` names.
fn engine_commit() -> String {
    let lock = read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.lock"));
    let name = format!("\nname = \"{ENGINE_PACKAGE}\"\n");
    let package = lock.split("[[package]]").find(|package| package.contains(&name)).unwrap_or_else(|| panic!("Cargo.lock holds no {ENGINE_PACKAGE}"));
    let source = package.lines().find_map(|line| line.strip_prefix("source = \"")).unwrap_or_else(|| panic!("{ENGINE_PACKAGE} has no source in Cargo.lock"));
    let (_, commit) = source.trim_end_matches('"').rsplit_once('#').unwrap_or_else(|| panic!("{ENGINE_PACKAGE}'s source names no commit: {source}"));
    commit.to_owned()
}

/// TODO-7908 step 1: the export neoteletext-common checks in is the
/// engine's tables as this build reads them, at the commit it names.
#[test]
fn neoteletext_commons_export_is_the_engines_tables() {
    let path = common_checkout().join(EXPORT);
    let written = neoteletext_script::ops::sound_tables(&engine_commit());
    if std::env::var_os("NT_BLESS").is_some() {
        std::fs::write(&path, &written).unwrap();
    }
    let kept = read(&path);
    let first = kept.lines().zip(written.lines()).position(|(kept, written)| kept != written);
    assert!(
        kept == written,
        "{} is not the engine's tables as this build reads them, first at line {}: write it again with NT_BLESS and run `node api/tools/generate.mts` there",
        path.display(),
        first.map_or_else(|| "the end of the shorter".to_owned(), |line| (line + 1).to_string())
    );
}

/// What the script compares: `nt.sound.kinds` as a script reads it, each
/// kind's members that the tables give (its parts and pressure are the
/// family documents' and are written by hand), each setting without its
/// functions, against neoteletext-common's generated data, `expected`.
const COMPARISON: &str = r#"
const differences = [];
function compare(path, got, want) {
  if (differences.length >= MOST_DIFFERENCES) return;
  if (want !== null && typeof want === "object") {
    if (got === null || typeof got !== "object" || Array.isArray(got) !== Array.isArray(want)) {
      differences.push(path + ": the prelude has " + JSON.stringify(got) + ", neoteletext-common " + JSON.stringify(want));
      return;
    }
    for (const key of new Set([...Object.keys(got), ...Object.keys(want)])) compare(path + "." + key, got[key], want[key]);
    return;
  }
  if (got !== want) differences.push(path + ": the prelude has " + JSON.stringify(got) + ", neoteletext-common " + JSON.stringify(want));
}
const actual = {};
for (const name of Object.keys(nt.sound.kinds)) {
  const kind = nt.sound.kinds[name];
  actual[name] = {
    kind: kind.kind,
    code: kind.code,
    variant: kind.variant,
    document: kind.document,
    settings: kind.settings.map((setting) => ({
      name: setting.name,
      least: setting.least,
      greatest: setting.greatest,
      positions: [...setting.positions],
      start: setting.start,
      settable: setting.settable,
      inert: setting.inert,
      group: setting.group,
      priority: setting.priority,
      unit: setting.unit,
      law: setting.law,
    })),
    presets: [...kind.presets],
    drums: [...kind.drums],
  };
}
compare("nt.sound.kinds", actual, expected);
for (const difference of differences) console.error("FAIL " + difference);
check("nt.sound.kinds is neoteletext-common's generated table", differences.length === 0);
done();
"#;

/// TODO-7908 step 3: the prelude's `nt.sound.kinds` is neoteletext-common's
/// generated one, every kind, setting, preset and drum.
#[test]
fn the_preludes_kinds_are_neoteletext_commons_generated_ones() {
    let generated = read(&common_checkout().join(GENERATED_KINDS));
    let body = format!("const MOST_DIFFERENCES = {MOST_DIFFERENCES};\nconst expected = ({generated}).kinds;\n{COMPARISON}");
    let mut container = page(&script(&body));
    let batch = container.step(&tick(1, 0)).unwrap();
    assert_checks(&lines(&batch), 1);
}

/// DEC-8301 item 6 (script-api.md section 3.5.15): `nt.sound.limits` is
/// neoteletext-common's audio limits card, `api/limits/nt-audio.limits.json`,
/// every entry by name and value, frozen. Before it `nt.sound` had no
/// `limits`.
#[test]
fn the_preludes_sound_limits_are_neoteletext_commons_card() {
    let card = read(&common_checkout().join("api/limits/nt-audio.limits.json"));
    let body = format!(
        r#"const card = ({card});
        const expected = Object.fromEntries(card.entries.map((entry) => [entry.name, entry.value]));
        equal("the card's entries, by name and value", JSON.stringify(nt.sound.limits), JSON.stringify(expected));
        equal("frozen", Object.isFrozen(nt.sound.limits), true);
        done();"#
    );
    let mut container = page(&script(&body));
    let batch = container.step(&tick(1, 0)).unwrap();
    assert_checks(&lines(&batch), 2);
}
