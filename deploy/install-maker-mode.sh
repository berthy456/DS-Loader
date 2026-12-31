#!/bin/sh
# install-maker-mode.sh [off] — build ds-bridge + the RFCOMM shim on the
# test MacBook, deploy both into the app bundles' device-common dirs, and
# toggle real-machine mode via ~/.cricut-design-space/real-maker (present =
# on; contents = the machine's classic MAC, or empty for the identity
# default). The bridge looks for the shim next to itself (or at $MAKER_SHIM).
set -e
ssh macbook 'set -e
  cd ~/DS-Loader
  git fetch -q origin && git reset -q --hard origin/main
  ~/.cargo/bin/cargo build --release 2>&1 | tail -1
  swiftc -O -o target/release/maker-rfcomm-shim tools/maker-rfcomm-shim.swift
  for D in "/Applications/Cricut Design Space 9.81.app" "/Applications/Cricut Design Space.app"; do
    P="$D/Contents/Resources/plugins/device-common"
    [ -d "$P" ] || continue
    cp target/release/ds-bridge "$P/CricutDevice"
    cp target/release/maker-rfcomm-shim "$P/maker-rfcomm-shim"
    chmod +x "$P/CricutDevice" "$P/maker-rfcomm-shim"
    echo "deployed to $D"
  done
  if [ "$1" = "off" ]; then rm -f ~/.cricut-design-space/real-maker; else touch ~/.cricut-design-space/real-maker; fi
  if [ -f ~/.cricut-design-space/real-maker ]; then echo "real mode: on"; else echo "real mode: off"; fi'