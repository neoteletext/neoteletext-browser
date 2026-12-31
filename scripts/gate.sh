# Copied by neoteletext-common gates/sync; change it there, not here.
# neoteletext-common gates at ea367c55c7f71753d01fd6f8eba794298bbd5b39
# The gate machinery every neoteletext repository shares (DEVELOPMENT.md
# section 9). A
# repository's scripts/check.sh sets its own steps and sources its copy of
# this file, scripts/gate.sh, which gates/sync writes; the commit gate
# fails when the copy differs from this file at the commit it names.
#
# Before sourcing, check.sh defines:
#   CHECKED_PATHS   the paths the gates read, as git pathspecs; a stamp is
#                   keyed on these alone, so a change elsewhere runs no gate
#   linux_host      the Linux host of the full gate, or local: the gate
#                   runs on a Linux machine, and its Linux steps run there
#                   too, in the same copy under $HOME, without ssh
#   commit_steps    the commit gate's steps: the code compiles clean
# and, where it has them:
#   push_steps      what a push of the work branch adds: shapes and tests
#   full_steps      what a push to main adds, on this machine
#   linux_steps     the full gate's steps on $linux_host, run after the
#                   rest of the full gate, never alongside it
# and, where it has them (TODO-8434, DEVELOPMENT.md section 9.2):
#   quick_steps     the cheap checks (advisories, licences, unused
#                   dependencies, replay of the fuzz regressions), run first
#   REQUIRED_CHECKOUTS (name=path), REQUIRED_FILES, REQUIRED_ENV,
#   REQUIRED_HOST_PATHS, REQUIRED_HOST_TOOLS, DISK_PATHS, disk_floor_gb,
#   PUSH_USES_HOST (true where a push's steps reach the Linux host) and
#   precheck_more (which calls gap): what the pre-check looks for
#   HOST_ENV        names of environment variables passed to the Linux half
# A tiered step is declared `run_step ID AFTER FUNCTION [ARGUMENT]...`, AFTER
# the comma-separated IDs it needs to have passed, or -.
# then calls gate_main "$@".

# The folder of neoteletext-common, whose gates/ this file is copied from.
common="${NEOTELETEXT_COMMON:-$HOME/devel/neoteletext-common}"
# The Linux host's copy has no git directory, and records nothing.
git_dir="$(git rev-parse --git-common-dir 2>/dev/null || true)"
# Git in neoteletext-common. A hook in a linked worktree inherits GIT_DIR
# and its neighbours, which would override -C and read the wrong repository.
common_git() { env -u GIT_DIR -u GIT_INDEX_FILE -u GIT_WORK_TREE git -C "$common" "$@"; }
# Names of the documents deleted because rdm or DEVELOPMENT.md now holds
# them (DEC-2022's protocol documents; the gate and rdm documents folded into
# DEVELOPMENT.md on 3 November 2026; the server's applications document,
# deleted for its items the same day, TODO-2245), as a tracked file might write them:
# bare, or with the dot escaped in a pattern. A longer name that ends in one
# of them is another document. This text cannot match itself, as a closing
# bracket stands where a name would meet its extension.
readonly DELETED_DOCUMENT_NAMES='(^|[^-A-Za-z0-9_])(INPUT|SERVER|CHANNEL|gates|rdm|applications)\\*\.md'

# Where a failing tiered step's message is kept for the summary at the end.
step_failure_file=""
fail() {
    printf '\nFAILED: %s\n' "$*" >&2
    if [[ -n "$step_failure_file" ]]; then printf '%s\n' "${*%%$'\n'*}" >"$step_failure_file"; fi
    exit 1
}

# A step that cannot run fails the gate, naming what it lacks and how to get
# it (DEVELOPMENT.md section 9.2). A step never asks whether its tool is there and goes on
# without it: that gate would pass having checked nothing.
need_tool() {
    command -v "$1" >/dev/null 2>&1 || fail "$1 is not installed, so this gate cannot run; $2"
}
need_host() {
    if [[ "$linux_host" == local ]]; then
        [[ "$(uname -s)" == Linux ]] || fail "the Linux host is local, but this machine runs $(uname -s); the full gate needs Linux"
        local_runtime_dir >/dev/null
        return 0
    fi
    ssh -o BatchMode=yes -o ConnectTimeout=10 "$linux_host" true || fail "$linux_host is unreachable; the full gate needs it"
}
# A tool on the Linux host. A command over ssh has neither folder on its path.
need_host_tool() {
    # shellcheck disable=SC2016 # $HOME and $PATH are the host's, expanded there
    on_host 'PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH command -v '"$1"' >/dev/null 2>&1' ||
        fail "$1 is not installed on $linux_host, so this gate cannot run; $2"
}
# The runtime folder an ssh command gets from its login (pam_systemd sets
# XDG_RUNTIME_DIR to /run/user/<uid>), which a local Linux step must have
# too: a test makes its private sockets there (TODO-8299). Fails, saying
# so, when it is missing or not this user's.
local_runtime_dir() {
    local dir="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"
    [[ -d "$dir" && -O "$dir" ]] ||
        fail "the Linux host is local, but $dir, the runtime folder (XDG_RUNTIME_DIR) an ssh command gets from its login, is missing or not this user's; log in to this machine once so that it is made, or name one in XDG_RUNTIME_DIR"
    printf '%s' "$dir"
}
# Runs a command on the Linux host, from its home folder. With the host
# local (DEC-8048: nothing compiles on chunko, so the gates run whole on
# foundintelquiet4060, which is also their Linux host) the command runs here
# with the environment an ssh command gets, not the gate's own, so that the
# Linux steps see what they would see over ssh: the login's runtime folder
# included, and of the gate's own, CARGO_BUILD_JOBS alone, so that the two
# halves of the gate can share the machine.
on_host() {
    local pair prefix=""
    host_environment
    if [[ "$linux_host" == local ]]; then
        local runtime
        runtime="$(local_runtime_dir)" || exit 1
        (cd "$HOME" && env -i HOME="$HOME" USER="${USER:-}" LANG="${LANG:-C.UTF-8}" PATH=/usr/local/bin:/usr/bin:/bin \
            XDG_RUNTIME_DIR="$runtime" ${CARGO_BUILD_JOBS:+CARGO_BUILD_JOBS="$CARGO_BUILD_JOBS"} \
            "${host_pairs[@]+"${host_pairs[@]}"}" bash -c "$1")
    else
        for pair in "${host_pairs[@]+"${host_pairs[@]}"}"; do
            prefix+="export ${pair%%=*}=$(printf '%q' "${pair#*=}"); "
        done
        # shellcheck disable=SC2029 # the command is expanded here on purpose
        ssh -o BatchMode=yes "$linux_host" "$prefix$1"
    fi
}
# The variables the Linux half is given, as NAME=value, in host_pairs: the
# half runs with a reduced environment, and a variable it needs but was not
# given failed a gate four hours in (TODO-8434). Local, the half is given
# NEOTELETEXT_COMMON, this machine's neoteletext-common; every host is given
# those of HOST_ENV that are set here, whose values must hold there.
host_environment() {
    local name
    host_pairs=()
    if [[ "$linux_host" == local ]]; then host_pairs+=("NEOTELETEXT_COMMON=$common"); fi
    for name in "${HOST_ENV[@]+"${HOST_ENV[@]}"}"; do
        if [[ -n "${!name+x}" ]]; then host_pairs+=("$name=${!name}"); fi
    done
}
# A path on the Linux host, relative to its home folder, as rsync names it.
host_path() {
    if [[ "$linux_host" == local ]]; then
        printf '%s/%s' "$HOME" "$1"
    else
        printf '%s:%s' "$linux_host" "$1"
    fi
}

# Each step prints its time as it ends; a pass records its steps' times,
# for the next run's warning, and the tree it passed on, so a higher tier
# does not run it again.
step_name=""
step_start=$SECONDS
step_times=""
minutes() { printf '%dm%02ds' $(($1 / 60)) $(($1 % 60)); }
end_step() {
    [[ -n "$step_name" ]] || return 0
    local took=$((SECONDS - step_start))
    printf '   (%s)\n' "$(minutes "$took")"
    step_times+="$took	$step_name"$'\n'
    step_name=""
}
step() {
    end_step
    step_name="$*"
    step_start=$SECONDS
    printf '\n== %s\n' "$*"
}
announce() {
    local file="$git_dir/gate-times-$1"
    if [[ -f "$file" ]]; then
        printf '== the %s gate: its last pass took %s; its slowest steps:\n' "$1" "$(minutes "$(head -1 "$file")")"
        tail -n +2 "$file" | sort -rn | head -3 | while IFS=$'\t' read -r took name; do
            printf '   %s  %s\n' "$(minutes "$took")" "$name"
        done
    else
        printf '== the %s gate: no pass measured yet\n' "$1"
    fi
}
checked_tree() {
    git ls-tree "$1" -- "${CHECKED_PATHS[@]}" | git hash-object --stdin
}
passed() {
    [[ -n "$2" && -f "$git_dir/gate-passed-$1" && "$(cat "$git_dir/gate-passed-$1")" == "$2" ]]
}
stamp() {
    printf '%s\n' "$2" >"$git_dir/gate-passed-$1"
}
# Every tree a whole full gate passed on here. The tier's stamp above names
# the last alone, and a repository that builds on this one may pin an earlier
# commit (DEC-8450 item 1).
readonly FULL_PASSES=gate-full-passes
record_full_tree() {
    printf '%s\n' "$1" >>"$git_dir/$FULL_PASSES"
}
# Whether the full gate of the repository checked out at $1 passed, on this
# machine, on the tree whose hash is $2, as checked_tree makes it. The tree
# holds the repository's check script and its copy of this file, so a pass is
# of the same gate steps too. Only a gate writes the record.
full_gate_passed_in() {
    local dir
    dir="$(env -u GIT_DIR -u GIT_INDEX_FILE -u GIT_WORK_TREE git -C "$1" rev-parse --path-format=absolute --git-common-dir)" || return 1
    [[ -n "$2" && -f "$dir/$FULL_PASSES" ]] && grep -qxF -- "$2" "$dir/$FULL_PASSES"
}
record_pass() {
    local took=$((SECONDS - gate_start))
    end_step
    printf '%s\n%s' "$took" "$step_times" >"$git_dir/gate-times-$1"
    stamp "$1" "$tree"
    printf '\nthe %s gate passed in %s\n' "$1" "$(minutes "$took")"
}
defined() { declare -F "$1" >/dev/null; }

# Paths with changes that are not staged, or files git does not track,
# under any of the given paths.
unstaged_under() {
    git diff --name-only -- "$@"
    git ls-files --others --exclude-standard -- "$@"
}

# No tracked file names a deleted document (DEC-2022): the protocol's text
# is in rdm's items, and a reference to a file that is gone sends a reader
# nowhere. It reads the index, what is being committed, and every path, since
# a document is where such a mention lives and CHECKED_PATHS may not hold it.
# A repository that must keep a mention as history, such as a dated review,
# names that file alone in DELETED_DOCUMENT_HISTORY before sourcing this.
check_deleted_documents() {
    step "no tracked file names a deleted document (DEC-2022)"
    local found status=0 path
    local paths=(.)
    for path in "${DELETED_DOCUMENT_HISTORY[@]+"${DELETED_DOCUMENT_HISTORY[@]}"}"; do
        paths+=(":(exclude,literal)$path")
    done
    found="$(git grep --cached -nIE "$DELETED_DOCUMENT_NAMES" -- "${paths[@]}")" || status=$?
    [[ "$status" -le 1 ]] || fail "git grep failed looking for deleted documents"
    [[ -z "$found" ]] || fail "these name a document that is deleted; cite what holds it now: the item, DOC-n of neoteletext-common's PROTOCOL.html, the rdm record, or a section of DEVELOPMENT.md:
$found"
}

# A check script that can report a step as skipped can pass without running
# it, which DEVELOPMENT.md section 9.2 forbids. The word is written in two parts, so that this
# file does not name it.
readonly SKIP_REPORT='SKIP''PED'
check_no_skipping() {
    step "no step of this gate can be skipped (DEVELOPMENT.md section 9.2)"
    local found status=0
    found="$(git grep --cached -nF "$SKIP_REPORT" -- 'scripts/*.sh' ':(exclude)scripts/gate.sh')" || status=$?
    [[ "$status" -le 1 ]] || fail "git grep failed looking for a step that can be skipped"
    [[ -z "$found" ]] || fail "a step that cannot run must fail the gate, with need_tool or need_host, and not report itself skipped:
$found"
}

# The copy of this file and the hooks are neoteletext-common's at the
# commit the copy names on its second line, unedited. neoteletext-common
# itself runs the original.
check_gate_copy() {
    [[ ! -f gates/gate.sh ]] || return 0
    step "the gate machinery is neoteletext-common's, unedited"
    local revision file
    revision="$(sed -n '2s/^# neoteletext-common gates at \([0-9a-f]*\)$/\1/p' scripts/gate.sh)"
    [[ -n "$revision" ]] || fail "scripts/gate.sh names no neoteletext-common commit; run $common/gates/sync"
    [[ -d "$common/.git" ]] || fail "neoteletext-common is needed at $common (or NEOTELETEXT_COMMON) to check the gate's copy"
    # A commit neoteletext-common lacks is a checkout to bring up to date,
    # not a copy that differs: say which, rather than blame the copy.
    common_git cat-file -e "$revision:gates/gate.sh" 2>/dev/null ||
        fail "neoteletext-common at $common could not be read at $revision, which scripts/gate.sh names; pull or fetch neoteletext-common so that it has that commit"
    tail -n +3 scripts/gate.sh | cmp -s - <(common_git show "$revision:gates/gate.sh") ||
        fail "scripts/gate.sh differs from neoteletext-common's gates/gate.sh at $revision; change it there and run gates/sync"
    for file in pre-commit pre-merge-commit pre-push; do
        cmp -s ".githooks/$file" <(common_git show "$revision:gates/$file") ||
            fail ".githooks/$file differs from neoteletext-common's gates/$file at $revision; run $common/gates/sync"
    done
}

commit_gate() {
    if [[ -z "$(git diff --cached --name-only)" ]]; then
        step "nothing staged"
        return 0
    fi
    check_deleted_documents
    if [[ -z "$(git diff --cached --name-only -- "${CHECKED_PATHS[@]}")" ]]; then
        step "nothing staged that the gates read"
        return 0
    fi
    # What is checked must be what is committed: no unstaged edit or
    # untracked file may sit in a part being checked.
    local loose
    loose="$(unstaged_under "${CHECKED_PATHS[@]}")"
    [[ -z "$loose" ]] || fail "changes that are not staged would make this check test something other than the commit; stage or stash them:
$loose"
    tree="$(checked_tree "$(git write-tree)")"
    if passed commit "$tree"; then
        printf '\n== the commit gate already passed on this tree\n'
        return 0
    fi
    check_gate_copy
    check_no_skipping
    commit_steps
    record_pass commit
}

# The commit pushed is the one checked: the pre-push hook passes the
# pushed commits, and the tree must be clean at HEAD.
clean_head() {
    local pushed loose
    for pushed in "$@"; do
        [[ "$pushed" == "$(git rev-parse HEAD)" ]] || fail "pushing $pushed, but HEAD is $(git rev-parse HEAD); check out what you push"
    done
    loose="$(unstaged_under .; git diff --cached --name-only)"
    [[ -z "$loose" ]] || fail "the tree has changes that are not committed; the $mode gate checks the commit being pushed:
$loose"
    check_deleted_documents
    tree="$(checked_tree HEAD)"
    if passed "$mode" "$tree"; then
        printf '\n== the %s gate already passed on this tree\n' "$mode"
        exit 0
    fi
}

# Tiered steps (TODO-8434). The push and full gates run their steps with
# run_step, which keeps going after a failure where the steps after it do not
# need it, reports every failure at the end, and records each pass against
# the tree it ran on, so that a rerun on that tree starts at the first step
# that did not pass. Only run_step writes a pass; a changed tree is another
# key, which every earlier pass fails to match.
step_pass_dir="$git_dir/gate-step-passes"
step_key=""
unpassed_steps=()
failed_steps=()
failure_messages=()
blocked_steps=()

# run_step ID AFTER FUNCTION [ARGUMENT]...: AFTER is the comma-separated IDs
# of the steps this one needs to have passed, or -. The function runs in a
# subshell under errexit, so a fail ends the step and not the gate.
run_step() {
    local id="$1" after="$2" dep started status
    shift 2
    end_step
    if [[ "$after" != - ]]; then
        for dep in ${after//,/ }; do
            if [[ " ${unpassed_steps[*]-} " == *" $dep "* ]]; then
                printf '\n== %s: not run, as %s did not pass\n' "$id" "$dep"
                unpassed_steps+=("$id")
                blocked_steps+=("$id (needs $dep)")
                return 0
            fi
        done
    fi
    if [[ -n "$step_key" && -f "$step_pass_dir/$id" && "$(cat "$step_pass_dir/$id")" == "$step_key" ]]; then
        printf '\n== %s: passed earlier on this tree, not run again\n' "$id"
        return 0
    fi
    started=$SECONDS
    step_failure_file="$git_dir/gate-failure-$$"
    rm -f "$step_failure_file"
    set +e
    (
        set -e
        step_name=""
        "$@"
        end_step
    )
    status=$?
    set -e
    if [[ "$status" -eq 0 ]]; then
        if [[ -n "$step_key" ]]; then
            mkdir -p "$step_pass_dir"
            printf '%s\n' "$step_key" >"$step_pass_dir/$id"
        fi
        step_times+="$((SECONDS - started))	$id"$'\n'
    else
        unpassed_steps+=("$id")
        failed_steps+=("$id")
        failure_messages+=("$id: $(cat "$step_failure_file" 2>/dev/null || echo "exit status $status")")
        printf '\n== %s FAILED; the steps that do not need it go on\n' "$id"
    fi
    rm -f "$step_failure_file"
    step_failure_file=""
}
# Every failure and every step not run, at the end, then the gate fails.
report_steps() {
    local line
    end_step
    [[ "${#failed_steps[@]}" -gt 0 ]] || return 0
    printf '\n== the %s gate FAILED\n' "$mode"
    for line in "${failure_messages[@]}"; do printf '   failed:  %s\n' "$line"; done
    for line in "${blocked_steps[@]+"${blocked_steps[@]}"}"; do printf '   not run: %s\n' "$line"; done
    printf 'Passes already recorded on this tree are kept: run the gate again to resume at the failed steps.\n'
    exit 1
}

# One gate at a time on a machine (TODO-8434): two at once starved a timed
# test of its processor, and it failed after 4,764 seconds. A directory is
# the lock, as mkdir is atomic and macOS has no flock; it names the process
# holding it, and one whose process has gone is taken over. A gate the
# holder starts (the browser's full gate runs the engine's) is let in by the
# NEOTELETEXT_GATE_HOLDER the holder exports.
gate_lock="${NEOTELETEXT_GATE_LOCK:-$HOME/.neoteletext-gate.lock}"
release_gate_lock() {
    [[ "$(cat "$gate_lock/pid" 2>/dev/null)" != "$$" ]] || rm -rf "$gate_lock"
}
take_gate_lock() {
    local holder
    if [[ -n "${NEOTELETEXT_GATE_HOLDER:-}" && "$(cat "$gate_lock/pid" 2>/dev/null)" == "$NEOTELETEXT_GATE_HOLDER" ]] &&
        kill -0 "$NEOTELETEXT_GATE_HOLDER" 2>/dev/null; then
        return 0
    fi
    until mkdir "$gate_lock" 2>/dev/null; do
        holder="$(cat "$gate_lock/pid" 2>/dev/null || true)"
        # A holder that has made its folder but not yet written its process.
        [[ -n "$holder" ]] || { sleep 1; holder="$(cat "$gate_lock/pid" 2>/dev/null || true)"; }
        if [[ -n "$holder" ]] && kill -0 "$holder" 2>/dev/null; then
            fail "another gate is running on this machine (process $holder: $(cat "$gate_lock/what" 2>/dev/null)); one gate runs at a time, so that timed tests do not compete for the processor and the disk. Run this one when it ends"
        fi
        rm -rf "$gate_lock"
    done
    printf '%s\n' "$$" >"$gate_lock/pid"
    printf '%s %s\n' "$(pwd -P)" "$mode" >"$gate_lock/what"
    export NEOTELETEXT_GATE_HOLDER=$$
    trap release_gate_lock EXIT
}

# A fuzz target's working corpus, made empty: a target is fuzzed from what is
# committed (its regressions and seeds) and nothing a run before left in an
# ignored corpus folder, which once made a gate find a fault in inputs that
# are not part of the code under test (TODO-8434). Prints the folder.
fuzz_work_corpus() {
    local folder="$1/target/fuzz-work/$2"
    rm -rf "$folder"
    mkdir -p "$folder"
    printf '%s' "$folder"
}

# The pre-check (TODO-8434): everything the gate needs, found in about a
# minute, before anything long starts. It lists every gap and stops.
# The floor: a check script's disk_floor_gb, else NEOTELETEXT_DISK_FLOOR_GB,
# else 15 GB (DEVELOPMENT.md section 12).
floor_gb() { printf '%s' "${disk_floor_gb:-${NEOTELETEXT_DISK_FLOOR_GB:-15}}"; }
gaps=()
gap() { gaps+=("$*"); }
precheck() {
    local entry name path variable free_kb
    gaps=()
    if [[ ! -f gates/gate.sh && ! -d "$common/.git" ]]; then
        gap "neoteletext-common is needed at $common (NEOTELETEXT_COMMON names another)"
    fi
    for entry in "${REQUIRED_CHECKOUTS[@]+"${REQUIRED_CHECKOUTS[@]}"}"; do
        name="${entry%%=*}"
        path="${entry#*=}"
        [[ -e "$path/.git" ]] || gap "the sibling checkout $name is missing at $path"
    done
    for path in "${REQUIRED_FILES[@]+"${REQUIRED_FILES[@]}"}"; do
        [[ -e "$path" ]] || gap "the reference file $path is missing"
    done
    for variable in "${REQUIRED_ENV[@]+"${REQUIRED_ENV[@]}"}"; do
        [[ -n "${!variable:-}" ]] || gap "the environment variable $variable is not set"
    done
    # DEVELOPMENT.md section 12: a build host keeps more than 15 GB free; a
    # repository whose builds are larger names its own floor.
    for path in "${DISK_PATHS[@]-.}"; do
        free_kb="$(df -Pk "$path" 2>/dev/null | awk 'NR == 2 { print $4 }')"
        if [[ -z "$free_kb" ]]; then
            gap "cannot read the free disk space of $path"
        elif [[ "$free_kb" -lt $(($(floor_gb) * 1024 * 1024)) ]]; then
            gap "$path has $((free_kb / 1024 / 1024)) GB free, under the floor of $(floor_gb) GB"
        fi
    done
    # The Linux host is looked for only by a gate that will reach it: a full
    # gate, and a push where the repository's quick steps run there. A push
    # of the browser needs no Linux host, and an unreachable one must not
    # stop it.
    if defined linux_steps && [[ "$mode" == full || "${PUSH_USES_HOST:-}" == true ]]; then precheck_host; fi
    if defined precheck_more; then precheck_more; fi
    [[ "${#gaps[@]}" -eq 0 ]] && return 0
    printf '\n== the pre-check found %d gap(s); nothing has been run:\n' "${#gaps[@]}" >&2
    printf '   %s\n' "${gaps[@]}" >&2
    exit 1
}
precheck_host() {
    local path tool
    if [[ "$linux_host" == local ]]; then
        [[ "$(uname -s)" == Linux ]] || { gap "the Linux host is local, but this machine runs $(uname -s)"; return 0; }
        (local_runtime_dir) >/dev/null 2>&1 || gap "the Linux host is local, but its runtime folder (XDG_RUNTIME_DIR) is missing or not this user's"
    elif ! ssh -o BatchMode=yes -o ConnectTimeout=10 "$linux_host" true 2>/dev/null; then
        gap "$linux_host is unreachable"
        return 0
    fi
    for path in "${REQUIRED_HOST_PATHS[@]+"${REQUIRED_HOST_PATHS[@]}"}"; do
        on_host "test -e $path" || gap "$path is missing on $linux_host"
    done
    for tool in "${REQUIRED_HOST_TOOLS[@]+"${REQUIRED_HOST_TOOLS[@]}"}"; do
        # shellcheck disable=SC2016 # $HOME and $PATH are the host's
        on_host 'PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH command -v '"$tool"' >/dev/null 2>&1' || gap "$tool is not installed on $linux_host"
    done
    # shellcheck disable=SC2016 # $HOME is the host's
    if ! on_host 'test "$(df -Pk "$HOME" | awk "NR == 2 { print \$4 }")" -ge '"$(($(floor_gb) * 1024 * 1024))"; then
        gap "$linux_host has less than $(floor_gb) GB free"
    fi
}

# What a tiered gate does before its steps: the lock, the pre-check, and the
# key its passes are recorded under, the checked inputs' hash, as a tier's
# pass is. Not the commit: a reworded or rebased commit of the same inputs
# would otherwise run again from its first step. Passes of another key are
# forgotten.
begin_tiered() {
    take_gate_lock
    precheck
    step_key="$tree"
    if [[ "$(cat "$step_pass_dir/.key" 2>/dev/null)" != "$step_key" ]]; then
        rm -rf "$step_pass_dir"
        mkdir -p "$step_pass_dir"
        printf '%s\n' "$step_key" >"$step_pass_dir/.key"
    fi
}

commit_stage() {
    if passed commit "$tree"; then
        printf '\n== the commit gate passed on this tree: skipped\n'
        return 0
    fi
    check_gate_copy
    check_no_skipping
    commit_steps
}

# The quick steps first, so that a fault they find costs minutes and not the
# hours the builds and tests take (TODO-8434).
push_gate() {
    if defined quick_steps; then quick_steps; fi
    run_step commit - commit_stage
    if defined push_steps; then push_steps; fi
}

full_gate() {
    local loose
    if passed push "$tree"; then
        printf '\n== the push gate passed on this tree: skipped\n'
    else
        push_gate
    fi
    if defined full_steps; then full_steps; fi
    # After the rest, not alongside it: a timed test on the Linux half would
    # compete with the fuzzing here for the processor (TODO-8433).
    if defined linux_steps; then linux_steps; fi
    step "the gate changed nothing that is committed"
    loose="$(git status --porcelain --untracked-files=no)"
    if [[ -n "$loose" ]]; then
        failed_steps+=(unchanged)
        failure_messages+=("unchanged: running the gate changed committed files, so what passed is not what is committed: $loose")
    fi
}

gate_main() {
    mode="${1:-}"
    tree=""
    case "$mode" in
    commit | push | full) announce "$mode" ;;
    *) fail "usage: scripts/check.sh commit | push | full [pushed commit]..." ;;
    esac
    gate_start=$SECONDS
    shift
    case "$mode" in
    commit) commit_gate ;;
    push)
        clean_head "$@"
        begin_tiered
        push_gate
        report_steps
        record_pass push
        stamp commit "$tree"
        ;;
    full)
        clean_head "$@"
        begin_tiered
        full_gate
        report_steps
        record_pass full
        record_full_tree "$tree"
        stamp push "$tree"
        stamp commit "$tree"
        ;;
    esac
    step "All checks passed ($mode)"
    step_name=""
}
