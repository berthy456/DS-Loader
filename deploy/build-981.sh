#!/bin/sh
# build-981.sh — install the patched DS 9.81.98 app.asar into the second
# Design Space bundle on the test MacBook and relaunch it.
#
# The baseline (deploy/build/app-981.asar) is the 9.81 tree with:
#   - the deploy shim + preload (wire log, cmd channel, diagnostics)
#   - BETAFIX: beta01 API/api2/update hosts redirected to prod at runtime
#     (9.81.98 is a beta01-environment build; those hosts are dead)
#   - update block: AUTO_UPDATE_ENABLED defaults flipped + the about2 update
#     gate closed (patch-autoupdate.py UPDATE_RULES/GATE_RULES — the same
#     rules the 10.16 build applies), so DS never downloads/applies updates
#
# To rebuild the baseline from the extracted tree:
#   asar pack /tmp/x981 deploy/build/app-981.asar
# (the tree also needs the BETAFIX snippet prepended to each renderer main.js
#  and the about2 update-gate skip — see memory/notes for the exact edits)
#
# The ds-bridge plugin swap (Contents/Resources/plugins/device-common/
# CricutDevice, backed up as CricutDevice.orig) is a one-time step and is NOT
# repeated here; re-run it after reinstalling the bundle from scratch.
set -e

SRC="${1:-$(dirname "$0")/build/app-981.asar}"
APP="/Applications/Cricut Design Space 9.81.app"

scp -O "$SRC" macbook:/tmp/x981-app.asar
scp -O "$(dirname "$0")/fix-981-runtime.py" macbook:/tmp/fix-981-runtime.py
scp -O "$(dirname "$0")/preload-shim.js" macbook:/tmp/preload-shim.js
ssh macbook "pkill -f 'Cricut Design Space 9.81' 2>/dev/null; sleep 2
cp /tmp/x981-app.asar '$APP/Contents/Resources/app.asar'
python3 /tmp/fix-981-runtime.py '$APP' /tmp/preload-shim.js
codesign --force --deep -s - '$APP'
xattr -cr '$APP' 2>/dev/null || true
open -a '$APP'
echo 981-INSTALLED"