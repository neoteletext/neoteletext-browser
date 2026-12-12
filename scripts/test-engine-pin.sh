#!/usr/bin/env bash
# The tests of check.sh's check_engine_pin (requirement 2.5): it passes a
# workspace whose path dependencies stay inside the repository, and fails
# one whose path leads out of it, by `..` or through a symbolic link, or
# names no folder. The function is taken from scripts/check.sh as it is,
# and run in a git repository made for each test in a scratch folder, so
# what is tested is the gate's own code on this machine's tools: it once
# called GNU realpath's -m, which macOS's realpath does not have, and the
# commit gate failed there on every workspace.
#
#   scripts/test-engine-pin.sh
#
# Each test prints ok or FAILED with its reason; the script fails when any
# test failed.
set -uo pipefail
cd "$(dirname "$0")/.."
# A hook run in a linked worktree inherits these, which would point every
# git command in a test's repository at the checkout that started it.
unset GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE

definition="$(sed -n '/^check_engine_pin() {$/,/^}$/p' scripts/check.sh)"
[[ -n "$definition" ]] || { echo "scripts/check.sh defines no check_engine_pin" >&2; exit 1; }

scratch="$(mktemp -d "${TMPDIR:-/tmp}/neoteletext-engine-pin.XXXXXX")" || exit 1
trap 'rm -rf -- "$scratch"' EXIT

# A commit of the engine's form: forty hexadecimal digits.
readonly REVISION=0123456789abcdef0123456789abcdef01234567
readonly ENGINE="file:///engine/neoteletext-renderer-teletext"

# Makes a repository in $scratch/<name>/repository whose workspace names
# the engine at REVISION and has the dependency line given, with a crate
# folder native/inner, a folder outside the repository at
# $scratch/<name>/outside and a link to it at native/link. Prints the
# repository's folder.
repository() {
    local name="$1" dependency="$2" folder="$scratch/$1/repository"
    mkdir -p "$folder/native/inner" "$scratch/$name/outside"
    ln -s "$scratch/$name/outside" "$folder/native/link"
    printf '[workspace.dependencies]\nneoteletext-core = { git = "%s", rev = "%s" }\n%s\n' "$ENGINE" "$REVISION" "$dependency" >"$folder/native/Cargo.toml"
    printf '[package]\nname = "inner"\n' >"$folder/native/inner/Cargo.toml"
    printf 'source = "git+%s?rev=%s#%s"\n' "$ENGINE" "$REVISION" "$REVISION" >"$folder/native/Cargo.lock"
    git -C "$folder" init --quiet && git -C "$folder" add --all || return 1
    printf '%s\n' "$folder"
}

# Runs check_engine_pin in the repository: its output, and its status.
check_in() {
    (
        cd "$1" || exit 1
        step() { :; }
        fail() {
            printf '%s\n' "$*"
            exit 1
        }
        eval "$definition"
        check_engine_pin
    )
}

passes() {
    local folder said
    folder="$(repository "$1" "$2")" || return 1
    said="$(check_in "$folder")" || { echo "refused $2: $said"; return 1; }
}

fails_saying() {
    local folder said
    folder="$(repository "$1" "$2")" || return 1
    if said="$(check_in "$folder")"; then
        echo "passed $2"
        return 1
    fi
    [[ "$said" == *"$3"* ]] || { echo "refused $2, but not saying \"$3\": $said"; return 1; }
}

a_path_inside_the_repository_passes() { passes inside 'inner = { path = "inner" }'; }
a_path_out_by_parent_folders_fails() { fails_saying parent 'outer = { path = "../../outside" }' "outside this repository"; }
a_path_out_through_a_link_fails() { fails_saying link 'linked = { path = "link" }' "outside this repository"; }
a_path_that_names_no_folder_fails() { fails_saying missing 'gone = { path = "nothing" }' "no folder"; }

failed=0
passed=0
run_test() {
    local why
    if why="$("$1" 2>&1)"; then
        printf 'test %s ... ok\n' "$1"
        passed=$((passed + 1))
    else
        printf 'test %s ... FAILED\n    %s\n' "$1" "$why"
        failed=$((failed + 1))
    fi
}

run_test a_path_inside_the_repository_passes
run_test a_path_out_by_parent_folders_fails
run_test a_path_out_through_a_link_fails
run_test a_path_that_names_no_folder_fails

printf '\n%d passed, %d failed\n' "$passed" "$failed"
[[ "$failed" -eq 0 ]]
