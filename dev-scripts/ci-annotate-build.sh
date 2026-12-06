#!/usr/bin/env bash
# Turn the errors in a captured build log into step annotations.
#
# The release workflow's job logs are not always reachable from every
# environment (they are served from a storage host that some sandboxes cannot
# fetch), but check annotations always are, and they attach the file and line
# to the failure. So the build steps tee their output to a log and this script
# republishes the interesting parts of it as `::error::` commands.
#
# Usage: ci-annotate-build.sh <log> [max-errors]
set -u

log=${1:-}
max=${2:-20}
if [[ -z $log || ! -s $log ]]; then
    echo "ci-annotate-build: no build log to read (${log:-<unset>})"
    exit 0
fi

# rustc  : error[E0308]: mismatched types
#           --> src/main.rs:10:5
# clang  : /path/file.c:174:9: error: 'x' is unavailable
# cmake  : CMake Error at CMakeLists.txt:12 (msg):
# linker : error: linker `cc` not found
awk -v max="$max" '
    function emit(msg) {
        if (count >= max) return
        gsub(/\r/, "", msg)
        sub(/^[ \t]+/, "", msg)
        if (length(msg) > 900) msg = substr(msg, 1, 900) "..."
        printf "::error::%s\n", msg
        count++
    }
    /^error(\[|:)/ || /: error: / || /^CMake Error/ {
        emit($0)
        pending = 1
        next
    }
    pending && /^ *--> / {
        emit($0)
        pending = 0
        next
    }
    { pending = 0 }
' "$log"

if ! grep -qE '^error(\[|:)|: error: |^CMake Error' <<<"$(cat "$log")"; then
    echo "ci-annotate-build: no compiler errors found in $log; last 30 lines follow"
    tail -30 "$log"
fi
