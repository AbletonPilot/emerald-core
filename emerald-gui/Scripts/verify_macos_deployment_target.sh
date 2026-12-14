#!/bin/bash

set -euo pipefail

if [[ $# -ne 2 ]]; then
    echo "Usage: $0 <static-library> <maximum-macos-version>" >&2
    exit 64
fi

archive=$1
maximum_version=$2

if [[ ! -f "$archive" ]]; then
    echo "Error: static library not found: $archive" >&2
    exit 66
fi

if [[ ! "$maximum_version" =~ ^[0-9]+([.][0-9]+){0,2}$ ]]; then
    echo "Error: invalid macOS version: $maximum_version" >&2
    exit 64
fi

set +e
violations="$({ xcrun otool -l "$archive"; } | awk -v maximum="$maximum_version" '
    function version_number(version, parts) {
        split(version, parts, ".")
        return (parts[1] + 0) * 1000000 + (parts[2] + 0) * 1000 + (parts[3] + 0)
    }

    $1 == "cmd" {
        load_command = $2
    }

    $1 == "minos" {
        seen += 1
        if (version_number($2) > version_number(maximum) && !reported[$2]++) {
            print "Error: archive contains object code requiring macOS " $2 ", above " maximum
            invalid += 1
        }
    }

    $1 == "version" && load_command == "LC_VERSION_MIN_MACOSX" {
        seen += 1
        if (version_number($2) > version_number(maximum) && !reported[$2]++) {
            print "Error: archive contains object code requiring macOS " $2 ", above " maximum
            invalid += 1
        }
    }

    END {
        if (seen == 0) {
            print "Error: no macOS deployment metadata found in archive"
            exit 2
        }
        if (invalid > 0) {
            exit 1
        }
    }
')"
status=$?
set -e

if [[ $status -ne 0 ]]; then
    echo "$violations" >&2
    exit "$status"
fi

echo "OK: $(basename "$archive") supports the macOS $maximum_version deployment target"
