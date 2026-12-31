#!/usr/bin/env bash
# The project's one check script (requirement 14.1): its own steps, on the
# gate machinery every neoteletext repository shares (scripts/gate.sh,
# copied from neoteletext-common; DEVELOPMENT.md section 9 there). Every step either
# passes or fails the run: nothing is skipped, a missing tool or an
# unreachable host is a failure.
#   scripts/check.sh commit   the code compiles clean (the text checks,
#                             formatting and Clippy), on what is staged
#   scripts/check.sh push     Clippy in every feature shape and for the
#                             microcontrollers, the dependency trees, the
#                             advisories and the tests: a push of
#                             livedevelopment
#   scripts/check.sh full     the engine's unsafe-code check and its own
#                             full gate, release and feature-off tests,
#                             licences, unused dependencies and fuzzing,
#                             with the Linux build and tests on
#                             $NEOTELETEXT_LINUX_HOST after them: a push to
#                             main
# The push and full tiers first run a pre-check, then the quick steps
# (advisories, licences, unused dependencies, the fuzz regressions replayed),
# keep going past a failing step that nothing else needs, report every
# failure at the end, and resume at the first step that did not pass on the
# same tree (DEVELOPMENT.md section 9.2, TODO-8434).
# Windows is checked by hand in the virtual machine (DEVELOPMENT.md
# section 12.1, DEC-2358), not by a stage of this script.
set -euo pipefail
cd "$(dirname "$0")/.."

# The Linux host the browser is built and tested on: the fastest of the
# Linux test machines (20 cores, against oldvga's 4).
linux_host="${NEOTELETEXT_LINUX_HOST:-foundintelquiet4060}"
# Seconds each fuzz target runs in the full gate, after replaying every
# input that has ever found a fault (native/fuzz/regressions/).
fuzz_seconds="${NEOTELETEXT_FUZZ_SECONDS:-20}"

# The engine's checkout, whose pinned tools the engine's full gate uses
# ($NEOTELETEXT_ENGINE names another).
engine_checkout="${NEOTELETEXT_ENGINE:-$HOME/devel/neoteletext-renderer-teletext}"

# What the pre-check looks for before anything long starts (TODO-8434,
# DEVELOPMENT.md section 9.2). A build here and the Linux half's together
# hold the push steps' debug output (about 40 GB on 18 December 2026) and the
# full steps' builds: the floor is the build machine's 25 GB.
disk_floor_gb=25
readonly REQUIRED_CHECKOUTS=(engine="$engine_checkout")
readonly REQUIRED_FILES=("$engine_checkout/tools")
readonly REQUIRED_HOST_TOOLS=(cmake ninja)

# What the gates read.
readonly CHECKED_PATHS=(native scripts .githooks rust-toolchain.toml)

. scripts/gate.sh

. scripts/tools.sh
out_of_date="$(tools_out_of_date)"
[[ -z "$out_of_date" ]] || fail "tools missing or at another version (run scripts/tools.sh):
$out_of_date"

# The crates that read input from outside their process, each with the
# same no-panic lint list at its root.
readonly NO_PANIC_ROOTS=(native/protocol/src/lib.rs native/decoder/src/lib.rs native/decoder/src/main.rs native/fetcher/src/main.rs native/fetcher/src/lib.rs
    native/core/src/lib.rs native/core/src/main.rs native/interface/src/lib.rs native/interface/src/main.rs native/interface-core/src/lib.rs native/draw-raster/src/lib.rs native/draw-embedded/src/lib.rs
    native/web-opener/src/lib.rs native/dock-menu/src/lib.rs native/dbus/src/lib.rs native/secret-store/src/lib.rs native/dialog/src/lib.rs
    native/keyboard/src/main.rs native/sound/src/lib.rs native/sound/src/main.rs native/instruments/src/lib.rs native/instruments/src/main.rs native/confine/src/lib.rs native/script/src/lib.rs
    native/script-host/src/lib.rs native/script-host/src/main.rs
    native/script-run/src/lib.rs native/script-run/src/main.rs
    native/update/src/lib.rs native/icon/src/lib.rs native/launcher/src/lib.rs native/launcher/src/main.rs native/os-install/src/lib.rs native/installer/src/main.rs
    native/tuf/updater/src/lib.rs native/tuf/updater/src/main.rs native/tuf/release/src/main.rs native/tuf/release/src/bin/test_host.rs)

check_no_panic_lists() {
    step "the no-panic lint list is the same in every crate that reads outside input"
    local first="" root list
    for root in "${NO_PANIC_ROOTS[@]}"; do
        [[ -f "$root" ]] || fail "$root is listed in NO_PANIC_ROOTS but does not exist"
        list="$(sed -n '/^#!\[deny(/,/^)\]/p' "$root")"
        [[ -n "$list" ]] || fail "$root has no #![deny(...)] list"
        if [[ -z "$first" ]]; then
            first="$list"
        elif [[ "$list" != "$first" ]]; then
            fail "$root's #![deny(...)] list differs from ${NO_PANIC_ROOTS[0]}'s"
        fi
    done
}

# DEC-7471 item 1 (REQ-7504): every file a module may open, read, write,
# list, link or delete directly is at a reviewed site. Clippy refuses each
# such call (native/clippy.toml's disallowed-methods and disallowed-types,
# denied in every workspace); a site is allowed only by an attribute whose
# reason begins "file access:", and these are its files, the audit of
# every file access in the browser, kept with its reasons in
# docs/sandboxing.md. A file added to or dropped from it changes this list
# in the same commit. The fuzz workspaces alone allow the two lints in
# their manifests: their targets are tests, and libFuzzer's macro writes
# a file.
readonly FILE_ALLOWANCES=(
    native/confine/src/bin/confine-probe.rs
    native/confine/src/identity.rs
    native/confine/src/instance.rs
    native/confine/src/linux/landlock.rs
    native/confine/src/linux/namespace.rs
    native/confine/src/linux/paths.rs
    native/confine/src/linux/probe.rs
    native/confine/src/macos/probe.rs
    native/confine/src/linux/runtime.rs
    native/confine/src/linux/scheduling.rs
    native/confine/src/process.rs
    native/confine/src/spawn/tests.rs
    native/confine/src/unix/opening.rs
    native/confine/src/windows/instance.rs
    native/confine/src/windows/security_tests.rs
    native/confine/tests/escape_macos.rs
    native/confine/tests/executable_memory_macos.rs
    native/confine/tests/instance.rs
    native/confine/tests/probe.rs
    native/confine/tests/wayland_display.rs
    native/core/build.rs
    native/core/src/bookmarks/file.rs
    native/core/src/bookmarks/tests.rs
    native/core/src/broker.rs
    native/core/src/broker/access.rs
    native/core/src/grants.rs
    native/core/src/history.rs
    native/core/src/history/tests.rs
    native/core/src/private_file.rs
    native/core/src/recording.rs
    native/core/src/sealed_file.rs
    native/core/src/session_file/tests.rs
    native/core/src/settings/tests.rs
    native/core/src/snapshots.rs
    native/core/src/snapshots/tests.rs
    native/core/src/source.rs
    native/core/src/trusted_core/hostile_tests.rs
    native/core/src/trusted_core/hostile_tests/real_helpers.rs
    native/core/src/trusted_core/library/tests.rs
    native/core/src/trusted_core/recording.rs
    native/core/src/trusted_core/scripts/loading_tests.rs
    native/core/src/trusted_core/scripts/scriptdemo_tests.rs
    native/core/src/trusted_core/startup.rs
    native/core/src/trusted_core/test_support.rs
    native/core/src/trusted_core/thumbnails.rs
    native/core/src/trusted_core/viewer_state.rs
    native/core/src/viewer_keys/tests.rs
    native/core/tests/confined_core.rs
    native/core/tests/every_page.rs
    native/core/tests/process_list.rs
    native/core/tests/script_read_grant.rs
    native/core/tests/timed_processes.rs
    native/core/tests/window_on_screen.rs
    native/core/tests/x11_not_supported.rs
    native/dbus/tests/session_bus.rs
    native/draw-embedded/examples/write_screen.rs
    native/draw-raster/examples/write_window.rs
    native/fetcher/src/tabs/shared_tests.rs
    native/fetcher/src/web/tests/hostile.rs
    native/icon/src/macos.rs
    native/icon/src/macos/tests.rs
    native/icon/src/windows.rs
    native/icon/src/windows/tests.rs
    native/installer/build.rs
    native/installer/src/main.rs
    native/interface/build.rs
    native/launcher/src/bin/launcher-test-broker.rs
    native/launcher/src/launcher.rs
    native/launcher/src/launcher_release.rs
    native/launcher/src/macos.rs
    native/launcher/src/macos/translocation.rs
    native/launcher/src/state.rs
    native/launcher/src/tidy.rs
    native/launcher/src/trial.rs
    native/launcher/src/unix.rs
    native/launcher/src/unix/linux.rs
    native/launcher/src/windows.rs
    native/launcher/tests/launcher.rs
    native/launcher/tests/x11_not_supported.rs
    native/protocol/src/timed_test.rs
    native/release-identity/build.rs
    native/script-code/build.rs
    native/script-code/tests/image.rs
    native/script-host/tests/deadline.rs
    native/script-host/tests/process.rs
    native/script-run/src/files.rs
    native/script-run/src/live.rs
    native/script-run/src/main.rs
    native/script-run/tests/components.rs
    native/script-run/tests/generated_scripts.rs
    native/script-run/tests/live.rs
    native/script-run/tests/naplps_components.rs
    native/script-run/tests/program.rs
    native/script-run/tests/readers.rs
    native/script-run/tests/regis.rs
    native/script-run/tests/scriptdemo.rs
    native/script-wpt/tests/wpt.rs
    native/script-wpt/tests/wpt/expect.rs
    native/script-wpt/tests/wpt/page.rs
    native/script-wpt/tests/wpt/server.rs
    native/script-wpt/tests/wpt/tree.rs
    native/script/tests/bitmap.rs
    native/script/tests/common/mod.rs
    native/script/tests/measure.rs
    native/script/tests/naplps_drawn/mod.rs
    native/script/tests/regis_page/receiver.rs
    native/script/tests/sound_tables.rs
    native/script/tests/teletext.rs
    native/script/tests/teletext_examples.rs
    native/script/tests/teletext_sprites.rs
    native/script/tests/ui.rs
    native/site/src/build.rs
    native/site/src/podcast/tests.rs
    native/site/src/podcast/wave.rs
    native/site/src/serve.rs
    native/stub/src/main.rs
    native/tuf/release/src/bin/test_host.rs
    native/tuf/release/src/command.rs
    native/tuf/release/src/keys.rs
    native/tuf/release/src/package.rs
    native/tuf/release/src/repo.rs
    native/tuf/release/src/test_identity.rs
    native/tuf/release/tests/identity.rs
    native/tuf/release/tests/timestamp_rotation.rs
    native/tuf/release/tests/updates.rs
    native/tuf/updater/src/bin/updater-drive.rs
    native/tuf/updater/src/client.rs
    native/tuf/updater/src/staging.rs
    native/update/src/accept.rs
    native/update/src/files.rs
    native/update/src/profile.rs
    native/update/tests/copy.rs
    native/update/tests/files.rs
)
# DEC-7470 item 3 (REQ-7485, TODO-7498): nothing resolves a name or opens
# an outgoing socket but the fetcher's gateway (native/fetcher/src/
# gateway.rs). Clippy refuses every direct way (native/clippy.toml, between
# "# --- network (DEC-7470) ---" and "# --- end of network ---"); each site
# allowed is an `#[expect]` whose reason starts "network:", or a direct call
# in a file the file session's whole-file allowance already covers, and
# both are found here. The list is the audit of every such site: review a
# site, then change the list.
readonly NETWORK_ALLOWANCES=(
    # The gateway's one call to the system resolver.
    native/fetcher/src/gateway.rs
    # The broker's one resolver call, for the network helpers and for the
    # proxy's address the trusted core shows, and its connections for the
    # network helpers, which it hands over (DEC-7469, DEC-7502, DEC-637),
    # and its tests.
    native/confine/src/broker/connect/server.rs
    # The updater's lookup and connection in its unit tests, which have no
    # broker; outside them the broker makes both (DEC-7502).
    native/tuf/updater/src/transport.rs
    # The sandbox probes, which connect and resolve to prove they cannot.
    native/confine/src/bin/confine-probe.rs
    native/confine/src/linux/probe.rs
    # Tests and test tools: clients of servers on this computer, a test's
    # proxy, a free port taken, the release tool's test host.
    native/confine/src/spawn/tests.rs
    native/fetcher/src/tabs/shared_tests.rs
    native/fetcher/src/transport/tests.rs
    native/fetcher/src/web/tests/protections.rs
    native/site/src/terminal/server/tests.rs
    native/tuf/release/src/bin/test_host.rs
    native/tuf/release/tests/updates.rs
)
# The direct ways to resolve or connect native/clippy.toml refuses, as they
# are written in source: found in a file a whole-file allowance covers.
readonly NETWORK_CALLS='TcpStream::connect|TcpSocket::|UdpSocket::bind|to_socket_addrs|lookup_host|libc::(socket|connect|getaddrinfo|gethostbyname)\b'
# REQ-7486 and REQ-7483: names are resolved by the system resolver alone,
# through the gateway; no program's tree holds a DNS client of its own.
readonly DNS_CLIENT_CRATES='async-std-resolver|c-ares|c-ares-resolver|c-ares-sys|dns-lookup|dnsclient|domain|hickory-client|hickory-proto|hickory-resolver|libmdns|mdns|mdns-sd|resolv-conf|rsdns|rustdns|trust-dns-client|trust-dns-proto|trust-dns-resolver'

check_network_allowances() {
    step "every direct lookup and outgoing connection is at a reviewed site, and no DNS client is linked (DEC-7470 item 3, NETWORK_ALLOWANCES)"
    local found expected
    found="$( (grep -rl --include='*.rs' 'reason = "network:' native; grep -rlE --include='*.rs' "$NETWORK_CALLS" native) | grep -v -e '/target/' -e '^native/fuzz/' -e '^native/tuf/fuzz/' | sort -u)"
    expected="$(printf '%s\n' "${NETWORK_ALLOWANCES[@]}" | sort)"
    if [[ "$found" != "$expected" ]]; then
        diff <(printf '%s\n' "$expected") <(printf '%s\n' "$found") >&2 || true
        fail "the files resolving or connecting directly differ from NETWORK_ALLOWANCES (< listed, > found): review each, then change the list"
    fi
    grep -q '^    # --- network (DEC-7470) ---$' native/clippy.toml && grep -q '^    # --- end of network ---$' native/clippy.toml \
        || fail "native/clippy.toml has lost its network block"
    found="$( (tree_names --workspace; cd native/tuf && cargo tree --quiet --locked --workspace -e normal,build --target all --prefix none -f '{p}' | sed 's/ .*//') | sort -u | grep -xE "$DNS_CLIENT_CRATES" || true)"
    [[ -z "$found" ]] || fail "a program's tree holds a DNS client of its own, past the gateway and the system resolver: $found"
}

readonly FILE_BAN_MANIFESTS=(native/Cargo.toml native/tuf/Cargo.toml)
readonly FILE_BAN_EXEMPT_MANIFESTS=(native/fuzz/Cargo.toml native/tuf/fuzz/Cargo.toml)

check_file_allowances() {
    step "every direct file access is at a reviewed site (DEC-7471 item 1, FILE_ALLOWANCES)"
    local found expected manifest
    found="$(grep -rl --include='*.rs' 'reason = "file access:' native | grep -v '/target/' | sort)"
    expected="$(printf '%s\n' "${FILE_ALLOWANCES[@]}" | sort)"
    if [[ "$found" != "$expected" ]]; then
        diff <(printf '%s\n' "$expected") <(printf '%s\n' "$found") >&2 || true
        fail "the files allowing a direct file access differ from FILE_ALLOWANCES (< listed, > found): review each, then change the list"
    fi
    for manifest in "${FILE_BAN_MANIFESTS[@]}"; do
        grep -qx 'disallowed_methods = "deny"' "$manifest" && grep -qx 'disallowed_types = "deny"' "$manifest" \
            || fail "$manifest does not deny disallowed_methods and disallowed_types"
    done
    # No manifest but the fuzz workspaces' turns the ban off, and no
    # command line of a gate does.
    found="$(grep -rlE '^disallowed_(methods|types) = "(allow|warn)"' --include=Cargo.toml native | grep -v '/target/' | sort)"
    expected="$(printf '%s\n' "${FILE_BAN_EXEMPT_MANIFESTS[@]}" | sort)"
    [[ "$found" == "$expected" ]] || fail "a manifest other than the fuzz workspaces' allows a direct file access: $found"
    if grep -nE '(-A|--allow|-W|--warn) *clippy::disallowed_(methods|types)' scripts/*.sh; then
        fail "a gate turns the file ban off"
    fi
}

# Requirement 2.5 (REQ-666), DEVELOPMENT.md section 11 and appendix B
# browser item 4: every workspace depends on the engine by one commit of
# one repository, through every neoteletext-* dependency, never through a
# copy, a working tree or a patch. Each manifest line that names a source
# is read: a git source must be the engine's, in the one form below; a
# path must stay inside this repository; an engine crate without either
# inherits the workspace's line. A form this does not read fails, so that
# a dependency cannot pass by being written differently. The lockfiles are
# read too, since they are what Cargo builds: every git package in them is
# the same commit of the same repository.
check_engine_pin() {
    step "every renderer dependency names its repository at one commit (requirement 2.5)"
    local manifest line target sources="" unread="" outside="" missing="" patched="" locked
    # The engine's crates, the ReGIS renderer's (DEC-6335) and the NAPLPS renderer's (DEC-6407).
    local -r engine_line='^(neoteletext-[a-z0-9-]+|regis|regis-fonts|naplps|naplps-fonts) = \{ git = "([^"]+)", rev = "([0-9a-f]{40})"(, [^{}]*)? \}$'
    local root
    root="$(pwd -P)"
    while IFS= read -r manifest; do
        patched+="$(grep -nE '^\[(patch|replace)' "$manifest" | sed "s|^|$manifest:|" || true)"
        while IFS= read -r line; do
            if [[ "$line" =~ $engine_line ]]; then
                sources+="${BASH_REMATCH[2]} ${BASH_REMATCH[3]}"$'\n'
            elif [[ "$line" == *'git = '* || "$line" =~ ^\[.*dependencies\. ]]; then
                unread+="$manifest: $line"$'\n'
            elif [[ "$line" =~ path\ =\ \"([^\"]+)\" ]]; then
                # The folder as it is on disk, every symbolic link
                # resolved, so that a link inside this repository cannot
                # lead to a working tree of the engine. `cd` and `pwd -P`
                # are POSIX: macOS's realpath has no -m. A path that names
                # no folder is no dependency Cargo could build, so it fails.
                if target="$(CDPATH="" cd -- "$(dirname "$manifest")/${BASH_REMATCH[1]}" 2>/dev/null && pwd -P)"; then
                    [[ "$target" == "$root"/* ]] || outside+="$manifest: $line"$'\n'
                else
                    missing+="$manifest: $line"$'\n'
                fi
            elif [[ "$line" =~ ^neoteletext-[a-z0-9-]+\ = && "$line" != *'workspace = true'* ]]; then
                unread+="$manifest: $line"$'\n'
            fi
        done < <(grep -E '^(neoteletext-[a-z0-9-]+ *=|[a-z0-9_-]+ *= *\{.*(git|path) = |\[.*dependencies\.)' "$manifest")
    done < <(git ls-files -- 'native/Cargo.toml' 'native/**/Cargo.toml')
    [[ -z "$patched" ]] || fail "a manifest patches or replaces a dependency, which requirement 2.5 forbids:
$patched"
    [[ -z "$unread" ]] || fail "these name a git source, or an engine crate, in a form this check does not read; write each as neoteletext-<crate> = { git = \"...\", rev = \"<40 hexadecimal digits>\", ... } or with workspace = true:
$unread"
    [[ -z "$outside" ]] || fail "these name a path outside this repository, such as a working tree of the engine:
$outside"
    [[ -z "$missing" ]] || fail "these name a path that is no folder:
$missing"
    sources="$(sort -u <<<"$sources" | sed '/^$/d')"
    # One commit of each renderer repository: the engine's, and the ReGIS
    # renderer's where a workspace uses it.
    local repositories allowed="" source
    repositories="$(sed 's/ .*//' <<<"$sources")"
    [[ -n "$sources" && "$(sort -u <<<"$repositories")" == "$repositories" ]] || fail "the workspaces must name each renderer repository at one commit, found: ${sources:-none}"
    while IFS= read -r source; do
        [[ "${source% *}" == */neoteletext-renderer-teletext || "${source% *}" == */neoteletext-renderer-regis || "${source% *}" == */neoteletext-renderer-naplps ]] || fail "the workspaces name a git source that is not the engine, the ReGIS renderer or the NAPLPS renderer: $source"
        allowed+="git+${source% *}?rev=${source#* }#${source#* }"$'\n'
    done <<<"$sources"
    [[ "$repositories" == *neoteletext-renderer-teletext* ]] || fail "the workspaces name no engine repository"
    while IFS= read -r locked; do
        grep -qxF "$locked" <<<"$allowed" || fail "a lockfile builds a git package from $locked, not a renderer at its pinned commit"
    done < <(git ls-files -- 'native/Cargo.lock' 'native/**/Cargo.lock' | xargs sed -n 's/^source = "\(git+[^"]*\)"$/\1/p' | sort -u)
}

# Requirement 3.2 (REQ-668, DEC-2355): the trusted core (the package
# neoteletext, which is also the broker's program) links no engine crate
# but these, each for the bounded use DEC-2355 names, and no web engine,
# script engine or interpreter. An engine crate added to its tree fails
# here until that decision names it.
# neoteletext-rules comes with neoteletext-input, whose RULE_EVENT, PAGE_STATE
# and RULES_FAULT name the rule table's targets, values and limits
# (page-rules.md RULE-46 to RULE-48), and with the protocol crate, which
# takes its limits by name. The trusted core calls neither its decoder nor
# its evaluator (RULE-58).
# neoteletext-local-access, the one local access rule (DEC-7470, the
# engine's REQ-7487), comes with the protocol crate and with
# neoteletext-web: the core reads the --allow-local-ips list with it once,
# writes the list into each helper's arguments, and resolves no name and
# opens no socket with it; the crate has no dependency, no allocation
# beyond the list, and no network access (DEC-2355 version 4).
readonly CORE_ENGINE_CRATES="neoteletext-audio neoteletext-core neoteletext-formats neoteletext-input neoteletext-local-access neoteletext-opus neoteletext-rules neoteletext-web"
# DEC-2355 and requirement 3.2 (REQ-668), finding P01-1 of the security
# review of 3 December 2026 (TODO-7598): the trusted core's and broker's
# program links nothing that makes, encrypts or speaks over a network
# connection. The engine-crate list above cannot see these, since none is
# an engine crate: each is a crate the fetcher, the web client or the
# updater reaches the network with (HTTP/1 and HTTP/2, the async runtime
# under them, TLS and its certificate checks, QUIC, cookies and the
# public suffix list, a general HTTP client) or, last, the general URL
# parser the broker would otherwise run on the core's spawn arguments.
readonly CORE_NETWORK_CRATES='cookie_store|h2|h3|hyper|hyper-util|publicsuffix|quinn|quinn-proto|reqwest|rustls|rustls-webpki|tokio|tokio-rustls|tungstenite|ureq|url|webpki-roots'
# Requirement 1.3 (REQ-661): no crate in any program's tree executes or
# interprets code from outside. Each is a crate a program could run a
# script, a WebAssembly module or a web page with. One is allowed in one
# place (the owner's DEC-7246 and DEC-7693 version 2; DEC-7699 item 4; the
# security review's finding S-11, TODO-7277 item 3): wasmtime, which runs
# the browser's own QuickJS module and nothing else, in the tree of the
# script library, its compiled code and the programs built on them alone,
# named in SCRIPT_PACKAGES. Every other package of the workspace, the
# trusted core, the fetcher, the decoder, the interface and the broker
# among them, is held to having none. wasmi, the interpreter it replaced,
# stays in the list, so that it cannot come back unnoticed.
readonly INTERPRETER_CRATES='boa_engine|deno_core|dyon|gluon|hlua|js-sandbox|ketos|koto|mlua|mun_runtime|pyo3|quickjs|quickjs-rs|rhai|rlua|rquickjs|rune|rustpython-vm|servo|starlark|steel-core|tauri|v8|wasm3|wasmer|wasmi|wasmtime|webkit2gtk|webview2-com|wry'
# The packages that may hold the script engine's interpreter, and the one
# interpreter they may hold.
readonly SCRIPT_PACKAGES=(neoteletext-script neoteletext-script-code neoteletext-script-host neoteletext-script-run)
readonly SCRIPT_INTERPRETER='wasmtime'
# DEC-7699 item 4 (TODO-7702 step 7): the module is compiled when the
# browser is built, by a build dependency of neoteletext-script-code
# alone, so no program that ships links a compiler of WebAssembly that a
# compromised script process could drive: neither Cranelift, nor Winch,
# nor wasmtime's bridges to them.
readonly COMPILER_CRATES='cranelift-codegen|winch-codegen|wasmtime-internal-cranelift|wasmtime-internal-winch'
# Requirement 2.2 (REQ-663): no engine crate the browser uses brings a
# user interface or graphics toolkit; those are the interface's alone.
readonly TOOLKIT_CRATES='cairo-rs|cocoa|druid|eframe|egui|embedded-graphics|femtovg|fltk|fontique|gdk|gdk4|glib|glow|glutin|gtk|gtk4|iced|minifb|objc2-app-kit|pango|parley|sdl2|slint|smithay-client-toolkit|softbuffer|tao|tiny-skia|vello|vello_cpu|vello_hybrid|wayland-client|wgpu|winit|x11rb|xilem'

# The packages in the normal and build dependencies of `$@` (cargo tree's
# package options), on every target, run in native/: one a line, as the
# package's name, then its source in brackets where it has one.
tree_packages() {
    (cd native && cargo tree --quiet --locked -e normal,build --target all --prefix none -f '{p}' "$@") | sed 's/ (\*)$//' | sort -u
}
# Their names alone.
tree_names() { tree_packages "$@" | sed 's/ .*//' | sort -u; }
# The engine's crates among them: those from a git source, which
# check_engine_pin holds to the engine's one commit. An extended
# expression, since `\|` in a basic one is GNU sed's alone.
engine_names() { tree_packages "$@" | sed -E -n 's/^([^ ]*) v[^ ]* \((https|file):.*/\1/p' | sort -u; }

check_dependency_trees() {
    step "the trusted core's engine crates, no instrument in the sound helper, no interpreter or toolkit where none may be, and no compiler in a shipped program (requirements 1.3, 2.2 and 3.2; DEC-7699 item 4)"
    local found crate
    found="$(engine_names -p neoteletext | tr '\n' ' ' | sed 's/ $//')"
    [[ "$found" == "$CORE_ENGINE_CRATES" ]] || fail "the trusted core links the engine crates \"$found\", not the \"$CORE_ENGINE_CRATES\" DEC-2355 permits"
    # DEC-7605 (TODO-7590): the sound helper, which holds the sound
    # server's socket, parses and renders no instrument; its instrument
    # process, confined as a decoder is, alone links them.
    found="$(tree_names -p neoteletext-sound | grep -x 'neoteletext-audio-instruments' || true)"
    [[ -z "$found" ]] || fail "the sound helper links the instruments, which only its instrument process may (DEC-7605)"
    found="$(tree_names -p neoteletext | grep -xE "$CORE_NETWORK_CRATES" | tr '\n' ' ' | sed 's/ $//' || true)"
    [[ -z "$found" ]] || fail "the trusted core's tree holds a network crate, which DEC-2355 keeps out of the broker's program: $found"
    local -a outside=(--workspace)
    for crate in "${SCRIPT_PACKAGES[@]}"; do outside+=(--exclude "$crate"); done
    found="$( (tree_names "${outside[@]}"; cd native/tuf && cargo tree --quiet --locked --workspace -e normal,build --target all --prefix none -f '{p}' | sed 's/ .*//') | sort -u | grep -xE "$INTERPRETER_CRATES" || true)"
    [[ -z "$found" ]] || fail "a program's tree holds a script engine, a web engine or an interpreter: $found"
    # The trusted core by name as well, so that it is held even if it were
    # ever listed among the script packages by mistake.
    found="$(tree_names -p neoteletext | grep -xE "$INTERPRETER_CRATES" || true)"
    [[ -z "$found" ]] || fail "the trusted core's tree holds a script engine, a web engine or an interpreter: $found"
    for crate in "${SCRIPT_PACKAGES[@]}"; do
        found="$(tree_names -p "$crate" | grep -xE "$INTERPRETER_CRATES" | tr '\n' ' ' | sed 's/ $//' || true)"
        [[ "$found" == "$SCRIPT_INTERPRETER" ]] || fail "the script package $crate holds the interpreters \"$found\", not exactly \"$SCRIPT_INTERPRETER\""
    done
    # Every program a release script builds, by its normal dependencies
    # alone: what is linked into it, not what builds it.
    local script program
    local -a programs
    for script in scripts/release/build-macos.sh scripts/release/build-linux.sh scripts/release/build-windows.ps1; do
        programs=()
        for program in $(release_programs "$script"); do programs+=(-p "$program"); done
        [[ ${#programs[@]} -gt 0 ]] || fail "no list of programs found in $script"
        found="$( (cd native && cargo tree --quiet --locked -e normal --target all --prefix none -f '{p}' "${programs[@]}") | sed 's/ .*//' | sort -u | grep -xE "$COMPILER_CRATES" | tr '\n' ' ' | sed 's/ $//' || true)"
        [[ -z "$found" ]] || fail "a program $script ships links a WebAssembly compiler, which only the build may (DEC-7699 item 4): $found"
    done
    for crate in $(engine_names --workspace); do
        found="$(tree_names -p "$crate" | grep -xE "$TOOLKIT_CRATES" || true)"
        [[ -z "$found" ]] || fail "the engine crate $crate brings a user interface or graphics toolkit: $found"
    done
}

# The programs a release script builds together, as it names them: the
# macOS and Linux scripts' shell lists and the Windows script's array.
release_programs() {
    case "$1" in
    *.ps1) sed -n 's/^\$programs = @(\(.*\))$/\1/p' "$1" | tr -d '",' ;;
    *build-macos.sh) sed -n 's/^programs=(\(.*\))$/\1/p' "$1" ;;
    *build-linux.sh) sed -n 's/^programs="\(.*\)"$/\1/p' "$1" ;;
    esac
}

# The features of the engine's audio crate in a build of `$@`'s packages
# with no tests, as Cargo resolves them: a development dependency's
# features (the decoder's tests write sounds with `encode`, which brings
# `ima`) stay out of such a build, as `-e normal,build` reproduces.
audio_features() {
    (cd native && cargo tree --quiet --locked -e normal,build --target all "$@" --prefix none -f '{p}|{f}') | sed -n 's/^neoteletext-audio [^|]*|//p' | sed 's/ (\*)$//' | sort -u
}

# Decision 121, the owner's instruction of 28 October 2026 and the engine's
# decision E.131: PCM16 and IMA ADPCM are compiled out of the desktop
# builds (Windows, macOS, Linux). Every release script's programs, built
# together as the script builds them, and the Windows installer, built on
# its own, have the engine's audio crate with neither codec.
check_desktop_codecs() {
    step "the shipped programs are built without PCM16 and IMA ADPCM"
    local script programs program features
    local -a arguments
    for script in scripts/release/build-macos.sh scripts/release/build-linux.sh scripts/release/build-windows.ps1; do
        programs="$(release_programs "$script")"
        [[ -n "$programs" ]] || fail "no list of programs found in $script"
        arguments=()
        for program in $programs; do arguments+=(-p "$program"); done
        features="$(audio_features "${arguments[@]}")"
        [[ -n "$features" ]] || fail "$script's programs do not build neoteletext-audio, so its codecs cannot be checked"
        if grep -Eq '(^|,)(ima|pcm16)(,|$)' <<<"$features"; then
            fail "$script's programs build neoteletext-audio with PCM16 or IMA ADPCM ($features); the desktop builds have neither"
        fi
    done
    features="$(audio_features -p neoteletext-installer)"
    if grep -Eq '(^|,)(ima|pcm16)(,|$)' <<<"$features"; then
        fail "the Windows installer builds neoteletext-audio with PCM16 or IMA ADPCM ($features)"
    fi
}

# Decision 123: a release is built only at the workspace's version, which
# the fetcher's user agent sends, so the version on the tab strip is the
# one sent. The macOS and Linux scripts are run with another version, and
# refuse it before they build anything; the Windows script, which runs
# only in the virtual machine, is read for its check.
check_release_versions() {
    step "the release scripts build only the workspace's version"
    local script output
    for script in scripts/release/build-macos.sh scripts/release/build-linux.sh; do
        if output="$(env -u NEOTELETEXT_RELEASE_IDENTITY bash "$script" 0.0.0-not-the-workspace /nonexistent 2>&1)"; then
            fail "$script built a version other than the workspace's"
        fi
        [[ "$output" == *"is not the workspace's"* ]] || fail "$script did not refuse a version other than the workspace's: $output"
    done
    grep -q 'if (\$Version -ne \$workspaceVersion)' scripts/release/build-windows.ps1 || fail "scripts/release/build-windows.ps1 does not refuse a version other than the workspace's"
}

# TODO-1280: source code does not name another browser as the source of
# a rule or a number (the owner's baseline rule: no outside reference
# project is named in code). A rule the browser follows from another
# browser is stated in its design document, which may name that browser,
# and the comment cites the section. Allowed are only the lines below,
# each as git grep prints it (path:text), where the browser is the
# subject: a bookmarks file as that browser writes it, which the
# bookmarks import reads.
readonly BROWSER_NAMES='chrome|chromium|firefox'
readonly BROWSER_NAMES_ALLOWED=(
    "native/decoder/src/netscape/tests.rs:/// As Chrome writes it, with Firefox's comments and descriptions."
    'native/decoder/src/netscape/tests.rs:const CHROME: &str = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>'
    'native/decoder/src/netscape/tests.rs:    let found = read(CHROME.as_bytes()).unwrap();'
    'native/decoder/tests/confined_bookmarks.rs:/// As Firefox writes it.'
    'native/decoder/tests/confined_bookmarks.rs:const FIREFOX: &str = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>'
    'native/decoder/tests/confined_bookmarks.rs:    write_to_decoder(&mut input, &ToDecoder::Data(FIREFOX.as_bytes().to_vec())).unwrap();'
    # The Public Suffix List is its publisher's file, kept unchanged
    # (DEC-7340), and one of the top-level domains it lists has this name.
    'native/fetcher/data/public-suffix/public_suffix_list.dat:// chrome : Charleston Road Registry Inc.'
    'native/fetcher/data/public-suffix/public_suffix_list.dat:// https://www.iana.org/domains/root/db/chrome.html'
    'native/fetcher/data/public-suffix/public_suffix_list.dat:chrome'
)
check_browser_names() {
    step "no source line names Chrome, Chromium or Firefox outside the allow list (TODO-1280)"
    local found status=0 line allowed unexpected=""
    found="$(git grep --cached -IiwE "$BROWSER_NAMES" -- native)" || status=$?
    [[ "$status" -le 1 ]] || fail "git grep failed looking for other browsers' names"
    while IFS= read -r line; do
        [[ -n "$line" ]] || continue
        for allowed in "${BROWSER_NAMES_ALLOWED[@]}"; do
            [[ "$line" == "$allowed" ]] && continue 2
        done
        unexpected+="$line"$'\n'
    done <<<"$found"
    [[ -z "$unexpected" ]] || fail "these lines name another browser; state the rule in its design document and cite the section, or, where the browser is the subject, add the line to BROWSER_NAMES_ALLOWED in scripts/check.sh:
$unexpected"
}

# The engine's REQ-329 (TODO-2422): the standard's page ranges, 100 to
# 8FF and the keyable 100 to 899, are named once, in the engine's
# `neoteletext_core::limits`; no range here ends in them as a literal.
readonly PAGE_RANGE_LITERAL='\.\.=? *0x(8ff|899)\b'
check_page_range_literals() {
    step "no page range is written with the literals 0x8FF or 0x899 (the engine's REQ-329)"
    local found status=0
    found="$(git grep --cached -n -IiE "$PAGE_RANGE_LITERAL" -- 'native/*.rs')" || status=$?
    [[ "$status" -le 1 ]] || fail "git grep failed looking for page range literals"
    [[ -z "$found" ]] || fail "these lines write a page range's end as a literal; use neoteletext_core::limits's FIRST_PAGE_ADDRESS, LAST_PAGE_ADDRESS, FIRST_KEYABLE_PAGE or LAST_KEYABLE_PAGE:
$found"
}

# rdm TODO-7390: two things the url crate offers are used nowhere, since
# at the pinned version 2.5.9 each panics on an address a script or a
# server can give.
# 1. Slicing an address by position (`&url[..Position::X]`): its
#    `BeforePassword` and `AfterPassword` read the byte at the user name's
#    end, which is past the end of an address that ends at an empty
#    authority (`foo://`), and fail an assertion in a debug build for a
#    user name with no password.
# 2. The methods `Url::set_host` and `Url::set_ip_host`: a host of nothing
#    set on an address with a port and no special scheme (`foo://h:1`)
#    leaves `foo://:1` with the port's colon where a password's would be,
#    and `Url::password`, the `quirks` getter of the password and the
#    address's `Debug` then panic, in a release build too.
# An address is read by the crate's accessors or its `quirks` getters, and
# a host is set by `quirks::set_host` or `quirks::set_hostname`, which
# refuse that case; none of these goes through the faulty code. Comment
# lines may name what is refused, to say why.
readonly URL_FAULTY='url::Position|Position::(Before|After)(Scheme|Username|Password|Host|Port|Path|Query|Fragment)\b|\.set_(ip_)?host\('
check_url_faulty_functions() {
    step "no address is sliced by the url crate's Position or has its host set by Url::set_host (TODO-7390)"
    local found status=0
    found="$(git grep --cached -n -IE "$URL_FAULTY" -- 'native/*.rs' | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//')" || status=$?
    [[ "$status" -le 1 ]] || fail "git grep failed looking for the url crate's faulty functions"
    [[ -z "$found" ]] || fail "these lines slice an address by the url crate's Position or call Url::set_host or Url::set_ip_host, which panic on addresses from outside (rdm TODO-7390); read the address by the crate's accessors or its quirks getters, and set a host by quirks::set_host:
$found"
}

# The security review's finding S-11 (TODO-7277): the script engine's
# module, native/script/qjs/nt-quickjs.wasm, is a committed binary that
# every script runs in, built by native/script/qjs/build.sh from pinned
# sources with a pinned compiler. The commit gate holds the committed file
# to the SHA-256 recorded beside it, and the fuzz crate's list of targets
# to those the script library owes (script-api.md section 11.4). The
# full gate builds the module again from its sources and requires the
# same SHA-256 of the build and of the committed file; the build script
# itself refuses a module that holds a bulk-memory instruction, and fails,
# never skips, when a tool it needs is missing.
readonly SCRIPT_FUZZ_TARGETS=(script_host_ops script_teletext_ops script_animation script_regis_rotated script_bitmap_ops script_imports script_js painter_programs script_url_resolve script_web_host script_web_answers script_manifest script_batch_apply ui_options script_raw_escape script_sound_operations batch_sound_section stream_rate_and_peaks)
check_script_engine_committed() {
    step "the script engine's committed module has its recorded SHA-256, and its fuzz targets exist (TODO-7277)"
    native/script/qjs/build.sh --committed
    # The streams library bundled into the prelude is the pinned bytes
    # (neoteletext-common's DEC-7261; native/script/src/web/streams/NOTICE.txt).
    (cd native/script/src/web/streams && sha256sum --check --quiet SHA256SUMS) || fail "the bundled web-streams-polyfill is not the bytes native/script/src/web/streams/SHA256SUMS records"
    local target
    for target in "${SCRIPT_FUZZ_TARGETS[@]}"; do
        [[ -f "native/fuzz/fuzz_targets/$target.rs" ]] && grep -q "^name = \"$target\"$" native/fuzz/Cargo.toml ||
            fail "the fuzz target $target, which script-api.md section 11.4 gives the script library, is missing from native/fuzz"
    done
}
# The Public Suffix List built into the web client's cookie jars is the
# publisher's file, never edited (DEC-7340, TODO-7341;
# native/fetcher/data/public-suffix/NOTICE.txt).
check_public_suffix_list() {
    step "the public suffix list and its licence have their recorded SHA-256 (TODO-7341)"
    (cd native/fetcher/data/public-suffix && sha256sum --check --quiet SHA256SUMS) || fail "the public suffix list is not the bytes native/fetcher/data/public-suffix/SHA256SUMS records"
}
# The interface's two fonts, which its text drawing parses, are the bytes
# recorded with their provenance (the security review of 3 December 2026,
# finding P14-3, TODO-7602; native/draw-raster/fonts/NOTICE.txt).
check_interface_fonts() {
    step "the interface's fonts and their licences have their recorded SHA-256 (TODO-7602)"
    (cd native/draw-raster/fonts && sha256sum --check --quiet SHA256SUMS) || fail "the interface's fonts are not the bytes native/draw-raster/fonts/SHA256SUMS records"
}
# The script engine's C and its streams library are watched for security
# releases, which RustSec does not cover: the recorded check is at most a
# month old and names the versions built (the security review of
# 3 December 2026, finding P02-4, TODO-7277 item 4).
check_script_engine_upstream() {
    step "the script engine's upstream projects were checked for security releases within the month (TODO-7277)"
    native/script/qjs/upstream-check.sh
}
# The compiler the module is built with is wasi-sdk's for x86_64 Linux, so
# the rebuild runs on Linux: here when this machine is Linux, and always
# on the Linux host with its other steps (linux_steps).
check_script_engine_rebuilds() {
    [[ "$(uname -s)" == Linux ]] || return 0
    step "the script engine's module rebuilds from its pinned sources to the committed bytes (TODO-7277)"
    need_tool cmake "the wasi-libc build's generator; the system's package cmake"
    need_tool ninja "the wasi-libc build; the system's package ninja-build"
    native/script/qjs/build.sh --check
}

# DEC-8236 (TODO-8237): every audio device is named by its own name, in
# lower case, and no file names a maker or a product outside DEC-8236 item
# 4's places: a citation line, and the credit and licensing documents. Where
# "SID" is a Windows security identifier or a cookie's name, not the sound
# chip, only that word is let be. The check is neoteletext-common's
# gates/device-names.
readonly DEVICE_NAMES=(
    --file CREDITS.md
    --file docs/licensing.md
    # Windows security identifiers: the sandbox, the loopback exemption and
    # the settings that show it, and the documents and scripts that use it.
    --not-the-chip native/confine/src/windows/
    --not-the-chip native/confine/src/windows.rs
    --not-the-chip native/confine/src/lib.rs
    --not-the-chip native/core/src/trusted_core/loopback.rs
    --not-the-chip native/interface-core/src/browser/settings_panel/
    --not-the-chip native/protocol/src/settings.rs
    --not-the-chip docs/installation-and-updates.md
    --not-the-chip docs/settings-home-console-proxy.md
    --not-the-chip scripts/updates-e2e.ps1
    --not-the-chip IMPLEMENTATION-LOG.md
    # The fetcher: Windows security identifiers, cookies of that name, and the
    # Public Suffix List as its publisher writes it (DEC-7340).
    --not-the-chip native/fetcher/
)
check_device_names() {
    step "every device is named in lower case, and no maker or product outside DEC-8236 item 4's places (TODO-8237)"
    "$common/gates/device-names" "${DEVICE_NAMES[@]}"
}

# What the commit gate checks: the code compiles clean.
check_compiles() {
    check_browser_names
    check_device_names
    check_page_range_literals
    check_url_faulty_functions
    check_engine_pin
    step "the renderer pin check's own tests, on this machine's tools"
    scripts/test-engine-pin.sh
    check_desktop_codecs
    check_release_versions
    # The fuzz crate has a lockfile of its own, which a dependency change
    # in the workspace can leave stale.
    step "native: lockfiles up to date"
    (cd native && cargo metadata --quiet --locked --format-version 1 >/dev/null)
    (cd native/fuzz && cargo metadata --quiet --locked --format-version 1 >/dev/null)
    step "native: formatting"
    (cd native && cargo fmt --check)
    check_no_panic_lists
    check_file_allowances
    check_network_allowances
    check_script_engine_committed
    check_public_suffix_list
    check_interface_fonts
    step "native: Clippy, warnings as errors"
    (cd native && cargo clippy --quiet --workspace --all-targets -- -D warnings)
    # The updater's workspace (native/tuf: the updater and the release
    # tool, with `tough`), apart so its dependencies' features never reach
    # the browser's crates (installation-and-updates.md section 14).
    step "native/tuf: lockfiles up to date, formatting"
    (cd native/tuf && cargo metadata --quiet --locked --format-version 1 >/dev/null && cargo fmt --check)
    (cd native/tuf/fuzz && cargo metadata --quiet --locked --format-version 1 >/dev/null)
    step "native/tuf: Clippy, warnings as errors"
    (cd native/tuf && cargo clippy --quiet --workspace --all-targets -- -D warnings)
}

# Cargo's line for the one package a development build compiles on every
# run, the trusted core's (native/core, the package `neoteletext`): its
# name alone before the version, so that no `neoteletext-...` package
# matches, and its folder after it.
readonly COUNTED_PACKAGE_COMPILE='^ +Compiling neoteletext v[^ ]+ \(.*/native/core\)$'

# Of Cargo's output on standard input, the lines that say a package was
# compiled, other than the trusted core's.
needless_compiles() {
    grep -E '^ +Compiling ' | grep -vE "$COUNTED_PACKAGE_COMPILE" || true
}

# What the push gate adds: every feature shape, and the tests. Each is a
# step of its own (run_step), so that a failure in one leaves the others
# running and a rerun on the same tree starts at the one that failed.
check_feature_shapes() {
    # Hyperlinks are a feature on by default; the browser must build without
    # them too (hyperlinks.md).
    step "native: Clippy with hyperlinks, typing and the phone keyboard compiled out, warnings as errors"
    (cd native && cargo clippy --quiet --workspace --all-targets --no-default-features -- -D warnings)
    # Each optional area alone, and typing without the phone keyboard
    # (interaction.md, requirement 18.10).
    local area
    for area in "links" "interaction" "links interaction"; do
        step "native: Clippy with only: $area"
        (cd native && cargo clippy --quiet --workspace --all-targets --no-default-features --features "$(feature_list $area)" -- -D warnings)
    done
    # The phone keyboard alone (it brings typing with it): an unused test
    # import in that shape once slipped past the shapes above.
    step "native: Clippy with only: phone-keyboard"
    (cd native && cargo clippy --quiet -p interface-core -p protocol -p neoteletext -p neoteletext-interface -p neoteletext-keyboard --all-targets \
        --no-default-features --features "interface-core/phone-keyboard,protocol/phone-keyboard,neoteletext/phone-keyboard,neoteletext-interface/phone-keyboard,neoteletext-keyboard/phone-keyboard" -- -D warnings)
}

check_native_tests() {
    step "native: tests"
    (cd native && cargo nextest run --workspace --hide-progress-bar --status-level fail --final-status-level fail)
    step "native/tuf: tests"
    (cd native/tuf && cargo nextest run --workspace --hide-progress-bar --status-level fail --final-status-level fail)
}

check_build_number() {
    # REQ-7047's tests that run Cargo: in a worktree of their own, so that
    # neither this checkout's count nor its build lock is touched (TODO-7049).
    step "native: the development build's count and --version (REQ-7047)"
    scripts/test-build-number.sh HEAD
}

check_ignored_tests() {
    # DEVELOPMENT.md section 9.2: a pass says nothing of a test that is
    # ignored, so the gate says
    # which ones, each with what would make it run.
    step "the tests that have not run: each ignored test and its reason (DEVELOPMENT.md section 9.2)"
    git grep -n -A1 -F '#[ignore' -- 'native/*.rs'
}

# A build with nothing changed must build nothing it need not. A build
# script that watched files that do not exist once rebuilt the crates
# under it on every Cargo run, which cost each step of this gate
# minutes. One package is built again by design: the trusted core's,
# whose build script runs on every development compile to count it
# (REQ-7047 item 1), and Cargo compiles again the package whose script
# ran. That one line is expected; any other fails the step.
check_nothing_rebuilt() {
    step "native: a build with nothing changed builds nothing but the trusted core's package (REQ-7047)"
    local built others
    built="$(cd native && cargo nextest run --workspace --no-run 2>&1)" || fail "the build failed:
$built"
    others="$(needless_compiles <<<"$built")"
    [[ -z "$others" ]] || fail "a build with nothing changed compiled again:
$others"
}

# Requirement 15.3 (REQ-789, DEC-2357): the interface core and its
# microcontroller back end build for microcontrollers with no standard
# library: Arm Cortex-M0 (no atomic compare-and-swap, no floating point)
# and RISC-V RV32IMC, the smallest of the engine's targets (its
# REQ-GEN-015), with every optional area and with none.
readonly MICROCONTROLLER_TARGETS=(thumbv6m-none-eabi riscv32imc-unknown-none-elf)
check_microcontroller_builds() {
    local target
    for target in "${MICROCONTROLLER_TARGETS[@]}"; do
        # rust-toolchain.toml installs each target's standard library.
        grep -qE "^targets = \[.*\"$target\"" rust-toolchain.toml || fail "$target is not among rust-toolchain.toml's targets"
        step "native: Clippy for $target, interface-core and draw-embedded, with every optional area and with none, warnings as errors"
        (cd native && cargo clippy --quiet --locked -p interface-core -p draw-embedded --target "$target" -- -D warnings &&
            cargo clippy --quiet --locked -p interface-core -p draw-embedded --target "$target" --no-default-features -- -D warnings)
    done
}

# The packages that have each optional area, as `package/area` features.
feature_list() {
    local area package list=""
    for area in "$@"; do
        for package in interface-core protocol neoteletext-decoder neoteletext-fetcher neoteletext neoteletext-interface; do
            list="${list:+$list,}$package/$area"
        done
    done
    printf '%s' "$list"
}

linux_half() {
    step "Linux on $linux_host: native, Clippy and tests, and the script engine's module rebuilt"
    need_host
    need_host_tool cmake "the script engine's wasi-libc build needs it; the system's package cmake"
    need_host_tool ninja "the script engine's wasi-libc build needs it; the system's package ninja-build"
    # Files are compared by content and written with the host's own time:
    # with this machine's times kept, a file edited here before the host's
    # last build looks older than that build, and Cargo reuses it.
    rsync -a --no-times --checksum --delete --exclude target --exclude tools --exclude .git \
        --exclude native/fuzz/corpus --exclude native/fuzz/artifacts --exclude native/tuf/fuzz/corpus --exclude native/tuf/fuzz/artifacts \
        ./ "$(host_path neoteletext-browser-check/)"
    # The host fetches the engine from its published repository, as Cargo
    # does here. rustup installs the toolchain rust-toolchain.toml pins if
    # the host does not have it yet.
    on_host "set -e; . ~/.cargo/env; cd neoteletext-browser-check; rustup toolchain install
        native/script/qjs/build.sh --check
        (cd native && cargo clippy --quiet --workspace --all-targets -- -D warnings && cargo test --quiet --workspace \\
            && cargo clippy --quiet --workspace --all-targets --no-default-features -- -D warnings)
        (cd native/tuf && cargo clippy --quiet --workspace --all-targets -- -D warnings && cargo test --quiet --workspace)"
    every_page_step
}

# The channels' built folders the real browser opens every page of, on the
# Linux host (REQ-8058 part 3): each channel's `dist/<name>/` under its
# short name, the Hackaday channel's `dist/hackaday-streams/` inside its
# `hackaday/`. The test's own documentation (native/core/tests/every_page.rs)
# says how to make it.
EVERY_PAGE_CHANNELS="neoteletext-every-page-channels"

# The release browser, headless under a private sway, over every page of
# every channel served on the host itself (REQ-8058 part 3): it fails on a
# helper's error line or restart, a crash, or a page that stays blank when
# its page file says it should not. In the full gate only: it starts the
# browser once for each of about 1,400 pages, then once for each channel,
# whose other pages it reaches in one tab by typing their addresses with
# wtype, as a viewer reaches them (TODO-8076). The two passes run one after
# the other, so their browsers do not double.
every_page_step() {
    step "Linux on $linux_host: the release browser over every page of every channel (REQ-8058)"
    need_host_tool sway "the real browser runs under a private headless sway (DEVELOPMENT.md section 12.3); the system's package sway"
    need_host_tool grim "the page's window is captured with it; the system's package grim"
    need_host_tool wtype "the pass that reaches pages from their channel's start page types their addresses with it; the system's package wtype"
    local tool
    for tool in pipewire pipewire-pulse wireplumber pw-cli wpctl; do
        need_host_tool "$tool" "the browser's sound helper plays into a private PipeWire; the system's packages pipewire, pipewire-pulse and wireplumber"
    done
    # shellcheck disable=SC2016 # $HOME is the host's, expanded there
    on_host 'test -f "$HOME/'"$EVERY_PAGE_CHANNELS"'/home/channel.ttx"' ||
        fail "$linux_host has no channels' built folders in ~/$EVERY_PAGE_CHANNELS; native/core/tests/every_page.rs says how to make them"
    # shellcheck disable=SC2016 # $HOME is the host's, expanded there
    on_host 'set -e; . ~/.cargo/env; cd neoteletext-browser-check/native
        NEOTELETEXT_EVERY_PAGE_CHANNELS="$HOME/'"$EVERY_PAGE_CHANNELS"'" cargo test --quiet --locked --release -p neoteletext --test every_page -- \
            --ignored --test-threads=1'
}

# The Linux half runs after the local half, never alongside it: its timed
# tests (the launcher's deadlines of 5 and 15 seconds) failed on 18 December
# 2026 while the local half fuzzed on the same disk (TODO-8433, TODO-8434).
#
# On the Linux host itself (linux_host local) there is no half to run: the
# local steps have already run Clippy in both shapes, the tests of both
# workspaces and the script engine's module rebuild on this tree and this
# machine (the steps commit, shapes, tests, doc-tests and
# engine-module-rebuild; DEC-8450 item 2).
linux_steps() {
    if [[ "$linux_host" == local ]]; then
        printf '\n== the Linux steps are the local ones: this machine is the Linux host\n'
        return 0
    fi
    run_step linux commit linux_half
}

# libFuzzer's options for a target whose inputs must reach past its
# default length limit of 4,096 bytes: dbus_message reads messages up to
# neoteletext-dbus's MAX_MESSAGE_BYTES, 128 KiB (131,072 bytes), where the
# security review of 22 November 2026 found its fault (TODO-7173 A1). The
# script link's and the web client's messages are read up to a whole
# frame, the protocol crate's MAX_PAYLOAD (262,144 bytes) after its five
# header bytes: a batch's longest lists lie past 4,096 (TODO-7288).
fuzz_options() {
    case "$1" in
        dbus_message) echo "-max_len=131072" ;;
        # The built-in fonts that seed it are 9 to 19 KB, past libFuzzer's
        # default of 4,096 (finding P15-1 of the review of 3 December 2026,
        # TODO-7603 section 3 step 4).
        picture_font_file) echo "-max_len=32768" ;;
        # A whole script, and a memory image of a page.
        script_js | script_imports) echo "-max_len=65536" ;;
        # A web client's answers, the longest of which is a piece of a body.
        script_web_host | script_web_answers) echo "-max_len=65536" ;;
        # A decompression bomb, and a Public Suffix List with cookies.
        web_body_ratio | web_cookie_suffixes) echo "-max_len=65536" ;;
        script_link_to_host | script_link_to_decoder | web_to_client | web_from_client) echo "-max_len=262149" ;;
        # The same messages on the pipes they share, and a script host's
        # whole input (TODO-7292).
        script_relay_pipes | script_host_serve) echo "-max_len=262149" ;;
        # A compromised script host's whole frames, applied by the decoder.
        script_batch_apply) echo "-max_len=262149" ;;
    esac
}

# The browser's fuzz workspaces, and the updater workspace's (The Update
# Framework's metadata through `tough`, the update host's responses).
readonly FUZZ_FOLDERS=(native/fuzz native/tuf/fuzz)

# What a target is fuzzed from: its committed regressions, which every input
# that ever found a fault is in, and its committed seeds where it has any
# (script_js starts from the security review's hostile scripts), never the
# ignored corpus folders an earlier run left (TODO-8434).
fuzz_committed_inputs() {
    local target="$1"
    mkdir -p "regressions/$target"
    printf '%s\n' "regressions/$target"
    if [[ -d "seeds/$target" ]]; then printf '%s\n' "seeds/$target"; fi
}

# Runs a fuzz target that `cargo fuzz build` built, as `cargo fuzz run` would
# (cargo-fuzz 0.13.2: the same binary, artifact prefix and ASAN_OPTIONS,
# traced on 22 December 2026) but without its cargo build and cargo run.
# Those two compile the core again for every target, as its build script
# reruns on every build to count builds (REQ-7047): 47 seconds a target, 85
# minutes for the browser's targets, to replay inputs that take under one.
# Arguments: the target, then libFuzzer's options and the corpus folders.
run_fuzz_target() {
    local target="$1" host
    shift
    host="$(rustc "+$FUZZ_NIGHTLY" -vV | sed -n 's/^host: //p')"
    mkdir -p "artifacts/$target"
    ASAN_OPTIONS=detect_odr_violation=0 "target/$host/release/$target" -artifact_prefix="$PWD/artifacts/$target/" "$@"
}

# Replays every committed regression of every target, once, in minutes: the
# targets are built, then each runs its inputs and nothing more (libFuzzer's
# -runs=0), writing any new input to a folder of the run's own.
check_fuzz_replay() {
    local folder
    for folder in "${FUZZ_FOLDERS[@]}"; do
        step "$folder: every fuzz target builds and replays its committed regressions"
        (
            cd "$folder"
            local target log inputs
            cargo "+$FUZZ_NIGHTLY" fuzz build
            mkdir -p target
            for target in $(cargo "+$FUZZ_NIGHTLY" fuzz list); do
                log="target/fuzz-replay-$target.log"
                mapfile -t inputs < <(fuzz_committed_inputs "$target")
                run_fuzz_target "$target" -runs=0 -timeout=10 -rss_limit_mb=2048 $(fuzz_options "$target") \
                    "$(fuzz_work_corpus "$PWD" "$target")" "${inputs[@]}" >"$log" 2>&1 ||
                    { tail -40 "$log"; fail "fuzz target $target fails on a committed regression ($folder/regressions/$target, seeds/$target)"; }
            done
        )
    done
}

check_fuzz() {
    local folder
    for folder in "${FUZZ_FOLDERS[@]}"; do
        step "$folder: Clippy, then $fuzz_seconds seconds a target after its regressions"
        (
            cd "$folder"
            cargo "+$FUZZ_NIGHTLY" clippy --quiet --all-targets -- -D warnings
            cargo "+$FUZZ_NIGHTLY" fuzz build
            mkdir -p target
            local target log inputs
            for target in $(cargo "+$FUZZ_NIGHTLY" fuzz list); do
                log="target/fuzz-$target.log"
                mapfile -t inputs < <(fuzz_committed_inputs "$target")
                run_fuzz_target "$target" -max_total_time="$fuzz_seconds" -timeout=10 -rss_limit_mb=2048 $(fuzz_options "$target") \
                    "$(fuzz_work_corpus "$PWD" "$target")" "${inputs[@]}" >"$log" 2>&1 ||
                    { tail -40 "$log"; fail "fuzz target $target found a fault; its input is in $folder/artifacts/$target/"; }
                printf '%s: %s\n' "$target" "$(grep '^Done' "$log")"
            done
        )
    done
}

# The engine's repository and pinned commit, as native/Cargo.toml names
# them (check_engine_pin holds every workspace to the same), fetched into
# a bare copy the gate keeps between runs, native/target/engine.git. A
# hook runs with git's GIT_DIR set to this repository, absolute in a
# worktree, which git would follow instead of the copy's.
engine_copy="native/target/engine.git"
engine_git() { env -u GIT_DIR -u GIT_WORK_TREE -u GIT_INDEX_FILE git --git-dir "$engine_copy" "$@"; }
engine_fetch() {
    engine="$(sed -n 's/^neoteletext-[a-z-]* = { git = "\([^"]*\)".*/\1/p' native/Cargo.toml | sort -u)"
    revision="$(sed -n 's/^neoteletext-[a-z-]* = { git = "[^"]*", rev = "\([0-9a-f]*\)".*/\1/p' native/Cargo.toml | sort -u)"
    [[ -n "$engine" && "$engine" != *$'\n'* ]] || fail "native/Cargo.toml must name one engine repository, found: ${engine:-none}"
    [[ -n "$revision" && "$revision" != *$'\n'* ]] || fail "native/Cargo.toml must name one engine commit, found: ${revision:-none}"
    [[ -d "$engine_copy" ]] || env -u GIT_DIR -u GIT_WORK_TREE -u GIT_INDEX_FILE git init --quiet --bare "$engine_copy"
    engine_git cat-file -e "$revision^{commit}" 2>/dev/null || engine_git fetch --quiet "$engine" "$revision" ||
        fail "the engine repository $engine has no commit $revision"
}

# The browser builds the engine with its lints capped, so the engine's own
# forbid(unsafe_code) is held only by the engine's gate (finding F-88):
# the source at the pinned commit is read here, and the word `unsafe` in
# any line's code, outside its string literals and its comment, fails the
# gate. A string is a word the code looks for, as the engine's own
# source checks look for "unsafe", not code that is unsafe.
check_engine_safe() {
    step "the engine at its pinned commit has no unsafe code"
    local engine revision found line code hits="" status=0
    engine_fetch
    found="$(engine_git grep --line-number -I --word-regexp -e unsafe "$revision" -- '*.rs')" || status=$?
    # 1 is no line found.
    ((status <= 1)) || fail "reading the engine at $revision failed"
    # git grep names each line as commit:path:line:text.
    while IFS= read -r line; do
        [[ -n "$line" ]] || continue
        code="${line#*:*:*:}"
        # A character literal of a quote first, so it cannot open a string.
        code="$(sed -E -e "s/'\\\\?\"'//g" -e 's/"([^"\\]|\\.)*"//g' <<<"$code")"
        code="${code%%//*}"
        if [[ "$code" =~ (^|[^A-Za-z0-9_])unsafe([^A-Za-z0-9_]|$) ]]; then
            hits="$hits${line#*:}"$'\n'
        fi
    done <<<"$found"
    [[ -z "$hits" ]] || fail "the engine at $revision has unsafe code:
$hits"
}

# Requirement 2.3 (REQ-664, DEC-2360): the engine's crates are built with
# their own checks, fuzzing and feature rules, so the engine's own full
# gate runs at the commit the browser builds against; its feature rule
# for a browser build, decision E.131, is check_desktop_codecs. It runs
# in a clone of the bare
# copy, native/target/engine-check, never in a working tree of the
# engine, and the clone keeps the engine gate's record of what passed, so
# the step takes seconds until the pin moves. It does not run at all when
# the engine's checkout records a full gate passed on the same tree. The
# engine's pinned tools are linked from its checkout ($NEOTELETEXT_ENGINE, as worktrees of the
# engine link them); at another version, the engine's gate says so and
# fails.
engine_check="native/target/engine-check"
check_engine_gate() {
    step "the engine's own full gate at its pinned commit (requirement 2.3)"
    local engine revision
    engine_fetch
    # The engine's own full gate may have passed on this machine on exactly
    # this tree, its check script and gate machinery among it: hours not run
    # again (DEC-8450 item 1). Only the engine's gate writes that record.
    local tree
    tree="$(engine_git ls-tree "$revision" -- . | git hash-object --stdin)"
    if full_gate_passed_in "$engine_checkout" "$tree"; then
        printf 'the engine full gate passed on this machine at the tree of %s; not run again\n' "$revision"
        return 0
    fi
    check_git() { env -u GIT_DIR -u GIT_WORK_TREE -u GIT_INDEX_FILE git -C "$engine_check" "$@"; }
    [[ -d "$engine_check/.git" ]] || env -u GIT_DIR -u GIT_WORK_TREE -u GIT_INDEX_FILE git init --quiet "$engine_check"
    check_git cat-file -e "$revision^{commit}" 2>/dev/null || check_git fetch --quiet "$(pwd -P)/$engine_copy" "$revision"
    check_git checkout --quiet --detach "$revision"
    [[ -z "$(check_git status --porcelain)" ]] || fail "$engine_check has changes; the engine's gate would check something other than $revision"
    [[ -d "$engine_checkout/tools" ]] || fail "the engine's pinned tools are needed at $engine_checkout/tools (or NEOTELETEXT_ENGINE); run scripts/tools.sh there"
    [[ -e "$engine_check/tools" ]] || ln -s "$engine_checkout/tools" "$engine_check/tools"
    (cd "$engine_check" && env -u GIT_DIR -u GIT_WORK_TREE -u GIT_INDEX_FILE scripts/check.sh full) ||
        fail "the engine's full gate failed at $revision"
}

# A release script refuses a test identity unless told it is a test
# (finding F-24). publish.sh, given no destination, copies nothing
# anywhere; with the variable set and no --test it must refuse before it
# reads its arguments, so the arguments here name nothing.
check_release_identity() {
    step "release scripts: a test identity is refused without --test"
    local said
    if said="$(NEOTELETEXT_RELEASE_IDENTITY=/x bash scripts/release/publish.sh r root t s ts -- 2>&1 </dev/null)"; then
        fail "publish.sh ran with a test identity and no --test"
    fi
    [[ "$said" == *"names a test identity"* ]] || fail "publish.sh failed with a test identity, but not by refusing it:
$said"
}

check_advisories_and_licences() {
    # Requirement 14.3 (REQ-783, DEC-2354): the advisory check runs at every
    # push, not only on the way to main, so a crate yanked or found unsafe
    # stops the work while it is fresh; the licences and sources are checked
    # with it, as one command does all three.
    step "native, native/tuf: advisories, licences and sources"
    (cd native && cargo deny check)
    (cd native/tuf && cargo deny check)
}
check_unused_dependencies() {
    step "native: no unused dependencies"
    (cd native && cargo machete)
    (cd native/tuf && cargo machete)
}

# The cheap checks first (TODO-8434): a fault they find costs minutes, not
# the hours the builds and tests take.
quick_steps() {
    run_step deny - check_advisories_and_licences
    run_step machete - check_unused_dependencies
    run_step fuzz-replay - check_fuzz_replay
}
commit_steps() { check_compiles; }
# Each step needs the commit steps, which compile everything clean; the
# tests do not need the other shapes, nor the shapes the tests.
push_steps() {
    run_step shapes commit check_feature_shapes
    run_step trees commit check_dependency_trees
    run_step microcontrollers commit check_microcontroller_builds
    run_step tests commit check_native_tests
    run_step build-number commit check_build_number
    run_step ignored-tests - check_ignored_tests
    run_step nothing-rebuilt tests check_nothing_rebuilt
}
check_documentation_tests() {
    step "native: documentation tests"
    (cd native && cargo test --quiet --workspace --doc)
}
check_release_tests() {
    step "native: release tests"
    (cd native && cargo nextest run --workspace --release --hide-progress-bar --status-level fail --final-status-level fail)
}
# REQ-8058 part 4(a): scripts generated from neoteletext-common's
# declarations of the script API, run by the standalone runner with every
# process boundary encoded; ignored in the push gate's debug run.
check_generated_scripts() {
    step "native: the script API's generated scripts, in release (REQ-8058)"
    (cd native && cargo nextest run --release -p neoteletext-script-run --run-ignored only -E 'test(generated_scripts_call_every_member_cleanly)' \
        --hide-progress-bar --status-level fail --final-status-level fail)
}
check_no_hyperlink_tests() {
    step "native: tests with hyperlinks compiled out"
    (cd native && cargo nextest run --workspace --no-default-features --hide-progress-bar --status-level fail --final-status-level fail)
}
check_tuf_release_tests() {
    step "native/tuf: release tests"
    (cd native/tuf && cargo nextest run --workspace --release --hide-progress-bar --status-level fail --final-status-level fail)
}
# Fuzzing ends before the Linux half's timed tests begin (linux_steps).
full_steps() {
    run_step engine-safe - check_engine_safe
    run_step engine-gate - check_engine_gate
    run_step doc-tests commit check_documentation_tests
    run_step release-tests commit check_release_tests
    run_step generated-scripts release-tests check_generated_scripts
    run_step no-hyperlinks commit check_no_hyperlink_tests
    run_step release-identity - check_release_identity
    run_step engine-module-rebuild commit check_script_engine_rebuilds
    run_step engine-module-upstream - check_script_engine_upstream
    run_step tuf-release-tests commit check_tuf_release_tests
    run_step fuzz commit,fuzz-replay check_fuzz
}

gate_main "$@"
