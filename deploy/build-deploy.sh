#!/bin/sh
# build-deploy.sh [flags] — rebuild app.asar and install it on the test MacBook.
#
#   sh build-deploy.sh                      build only
#   sh build-deploy.sh --install            build, push, install, re-sign
#   sh build-deploy.sh --install --launch   ... and start the app
#   sh build-deploy.sh --install --unlock --diagnostics
#
# Flags after --install/--launch are passed through to patch-autoupdate.py.
# The build always starts from build/app-orig.asar (sh fetch-orig.sh), so the result
# does not depend on whatever state the installed asar is in.

set -e
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
BUILD="$HERE/build"
ORIG="$BUILD/app-orig.asar"
TREE="$BUILD/extracted"
PACKED="$BUILD/app.asar"
APP='/Applications/Cricut Design Space.app'
PW=$(python3 -I -c "import re,os;p='/Users/admin/cricut_deploy/src/mac.sh';print(re.search(r'-p\s+(\S+)', open(p).read()).group(1) if os.path.exists(p) else '')" 2>/dev/null || true)
SSH="ssh macbook"
if [ -n "$PW" ]; then
    SSH="sshpass -p $PW ssh -o ConnectTimeout=10 -o PreferredAuthentications=password,keyboard-interactive -o PubkeyAuthentication=no -o NumberOfPasswordPrompts=1 macbook@192.168.1.54"
fi

INSTALL=0
LAUNCH=0
REUSE=0
NOSHIM=0
NOFLAGS=0
NOSIGN=0
EXTRA=""
for a in "$@"; do
    case "$a" in
        --install) INSTALL=1 ;;
        --launch)  LAUNCH=1 ;;
        --reuse)   REUSE=1 ;;
        --no-shim)  NOSHIM=1 ;;
        --no-sign)  NOSIGN=1 ;;
        --no-flags) NOFLAGS=1 ;;
        *) EXTRA="$EXTRA $a" ;;
    esac
done

[ -f "$ORIG" ] || { echo "no baseline: run  sh fetch-orig.sh"; exit 1; }

# A broken shim breaks main.js, so the app would start and show nothing.
node --check "$HERE/shim.js"
node --check "$HERE/preload-shim.js"

# A tree that already carries both changes cannot be used to test one of them alone.
if [ "$NOSHIM" = 1 ] || [ "$NOFLAGS" = 1 ]; then REUSE=0; fi

if [ "$REUSE" = 1 ] && [ -d "$TREE/cricut-ele-design-space" ]; then
    echo '== extract (skipped, --reuse)'
else
    echo '== extract'
    rm -rf "$TREE"
    mkdir -p "$TREE"
    asar extract "$ORIG" "$TREE"
fi

if [ "$NOFLAGS" = 1 ]; then
    echo '== patch flags (skipped, --no-flags)'
else
    echo '== patch flags'
    eval python3 -I "\"$HERE/patch-autoupdate.py\"" --tree "\"$TREE\"" $EXTRA
fi

if [ "$NOSHIM" = 1 ]; then
    echo '== inject shim (skipped, --no-shim)'
else
    echo '== inject shim'
    node "$HERE/inject-shim.js" "$TREE/cricut-ele-design-space/main.js" "$HERE/shim.js"
    node "$HERE/inject-preload.js" "$TREE/cricut-ele-design-space/preload.js" "$HERE/preload-shim.js"
    node "$HERE/inject-preload.js" "$TREE/cricut-ele-design-space/preload-plugin.js" "$HERE/preload-shim.js"
fi

node --check "$TREE/cricut-ele-design-space/main.js"
node --check "$TREE/cricut-ele-design-space/preload.js"

# Every file the patch touched must still parse. A rule that breaks a bundle otherwise
# only shows up as an app that starts and renders nothing.
if [ -f "$TREE/.patched-files" ]; then
    while IFS= read -r f; do
        [ -n "$f" ] || continue
        node --check "$f" || { echo "patch broke $f"; exit 1; }
    done < "$TREE/.patched-files"
    echo "syntax ok: $(wc -l < "$TREE/.patched-files" | tr -d ' ') patched file(s)"
fi

echo '== pack'
rm -f "$TREE/.patched-files" "$PACKED"
asar pack "$TREE" "$PACKED"
ls -l "$PACKED"

[ "$INSTALL" = 1 ] || { echo 'built only (add --install to push it)'; exit 0; }

echo '== entitlements'
$SSH "codesign -d --entitlements :- '$APP' 2>/dev/null > ~/cricut-deploy/entitlements.plist; wc -c < ~/cricut-deploy/entitlements.plist"

echo '== push'
echo '== push'
if [ -n "$PW" ]; then
    sshpass -p "$PW" scp -O -o ConnectTimeout=10 \
        -o PreferredAuthentications=password,keyboard-interactive \
        -o PubkeyAuthentication=no -o NumberOfPasswordPrompts=1 \
        "$PACKED" "macbook@192.168.1.54:cricut-deploy/app-patched.asar"
else
    scp -O -o ConnectTimeout=10 "$PACKED" "macbook:cricut-deploy/app-patched.asar"
fi

echo "== install${NOSIGN:+ + re-sign}"
if [ "$NOSIGN" = 1 ]; then
    # Re-signing changes the code identity, and macOS then re-asks for Bluetooth on every
    # install. Without it the bundle keeps its old identity and the grant survives.
    $SSH "bash -s" <<'REMOTE'
set -e
APP="/Applications/Cricut Design Space.app"
osascript -e 'quit app "Cricut Design Space"' 2>/dev/null || true
sleep 2
cp "$HOME/cricut-deploy/app-patched.asar" "$APP/Contents/Resources/app.asar"
xattr -cr "$APP"
codesign -v "$APP" 2>&1 | tail -2
ls -l "$APP/Contents/Resources/app.asar"
REMOTE
else
$SSH "bash -s" <<'REMOTE'
set -e
APP="/Applications/Cricut Design Space.app"
ST="$HOME/cricut-deploy"
osascript -e 'quit app "Cricut Design Space"' 2>/dev/null || true
sleep 2
cp "$ST/app-patched.asar" "$APP/Contents/Resources/app.asar"
if [ -s "$ST/entitlements.plist" ]; then
    codesign --force --deep --options runtime --entitlements "$ST/entitlements.plist" -s - "$APP" 2>&1 | tail -2
else
    codesign --force --deep -s - "$APP" 2>&1 | tail -2
fi
xattr -cr "$APP"
codesign -v "$APP" && echo 'signature ok'
ls -l "$APP/Contents/Resources/app.asar"
REMOTE
fi

if [ "$LAUNCH" = 1 ]; then
    echo '== launch'
    $SSH "open -a 'Cricut Design Space'"
fi

echo 'done. app log: ~/.cricut-design-space/Logs/cricut-deploy.log'
