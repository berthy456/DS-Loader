#!/bin/sh
# fetch-orig.sh — copy the stock app.asar off the test MacBook into build/.
#
#   sh fetch-orig.sh
#
# The MacBook keeps an untouched copy at Resources/app.asar.orig (made by the first
# install). build/app-orig.asar is the baseline every build starts from, so a build
# never depends on the state of the installed asar.

set -e
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
PW=$(python3 -I -c "import re,os;p='/Users/admin/cricut_deploy/src/mac.sh';print(re.search(r'-p\s+(\S+)', open(p).read()).group(1) if os.path.exists(p) else '')" 2>/dev/null || true)
SRC='macbook@192.168.1.54:/Applications/Cricut\ Design\ Space.app/Contents/Resources/app.asar.orig'

mkdir -p "$HERE/build"
if [ -n "$PW" ]; then
    sshpass -p "$PW" scp -O -o ConnectTimeout=10 \
        -o PreferredAuthentications=password,keyboard-interactive \
        -o PubkeyAuthentication=no -o NumberOfPasswordPrompts=1 \
        "$SRC" "$HERE/build/app-orig.asar"
else
    scp -O -o ConnectTimeout=10 "$SRC" "$HERE/build/app-orig.asar"
fi
ls -l "$HERE/build/app-orig.asar"
