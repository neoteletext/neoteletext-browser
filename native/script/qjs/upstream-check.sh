#!/usr/bin/env bash
# Fails when the recorded check of the script engine's upstream projects
# for security releases (UPSTREAM-CHECK, beside this file) is older than
# MAX_CHECK_AGE_DAYS, or names a version other than the one built: the
# quickjs-ng release, the wasi-sdk release and the wasi-libc tag build.sh
# pins, and the web-streams-polyfill version the streams library's
# fetch.py pins. Run by the full gate (scripts/check.sh,
# check_script_engine_upstream; rdm TODO-7277 item 4, the security review
# of 3 December 2026, finding P02-4), so that the watch cannot lapse
# without the gate saying so.
#
#   native/script/qjs/upstream-check.sh [record]
#
# The record is UPSTREAM-CHECK beside this file unless another is named.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
record="${1:-$here/UPSTREAM-CHECK}"
streams="$here/../src/web/streams/fetch.py"

# The most days a check stays good. quickjs-ng made ten releases between
# February and November 2026, about one a month, and published its
# advisories in batches; a month keeps a published fix from waiting more
# than about a month for someone to look.
readonly MAX_CHECK_AGE_DAYS=30
readonly SECONDS_PER_DAY=86400

fail() {
    echo "upstream-check.sh: $*" >&2
    exit 1
}

[[ -f "$record" ]] || fail "$record is missing"
# A line of the record: the value after its name.
recorded() { sed -n "s/^$1 \(.*\)$/\1/p" "$record" | head -n 1; }
# A version build.sh pins: its readonly variable's value.
pinned() { sed -n "s/^readonly $1=\"\(.*\)\"$/\1/p" "$here/build.sh"; }
# The same name must give the same version in the record and the pin.
same() {
    local name="$1" pin="$2" got
    got="$(recorded "$name")"
    [[ -n "$pin" ]] || fail "no pin of $name was found to compare the record with"
    [[ "$got" == "$pin" ]] || fail "$record names $name ${got:-nothing}, but $pin is what is built; check upstream for $pin and record the check"
}
same quickjs-ng "$(pinned QUICKJS_VERSION)"
same wasi-sdk "$(pinned WASI_SDK_VERSION)"
same wasi-libc "$(pinned WASI_LIBC_TAG)"
same web-streams-polyfill "$(sed -n 's/^VERSION = "\(.*\)"$/\1/p' "$streams")"

checked="$(recorded checked)"
[[ "$checked" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || fail "$record gives no date of its check as YYYY-MM-DD"
# GNU date reads a date with -d; the Mac's BSD date with -j -f.
checked_at="$(date -u -d "$checked" +%s 2>/dev/null || date -u -j -f %Y-%m-%d "$checked" +%s 2>/dev/null)" || fail "$checked is not a date"
now="$(date -u +%s)"
age_days=$(((now - checked_at) / SECONDS_PER_DAY))
((age_days >= 0)) || fail "$record's check date, $checked, is after today"
((age_days <= MAX_CHECK_AGE_DAYS)) ||
    fail "the last check of quickjs-ng, wasi-libc and web-streams-polyfill for security releases was $checked, $age_days days ago, past the limit of $MAX_CHECK_AGE_DAYS; check each project's releases and advisories (listed in $record) and record the date"
