#!/bin/sh
set -eu
if [ ! -x /usr/bin/python3 ]; then
    printf '%s\n' 'P180-I01 Debian 12 build environment requires /usr/bin/python3' >&2
    exit 3
fi
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
exec /usr/bin/python3 -E -B "$here/install.py" --bundle "$here/payload" "$@"
