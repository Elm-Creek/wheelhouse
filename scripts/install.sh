#!/bin/sh
# Build Wheelhouse and install it for the current user:
#   wheelhouse, wh and wheelhoused go to ~/.local/bin, and the daemon is set
#   to start at login. Run it again to upgrade.
set -eu
cd "$(dirname "$0")/.."
cargo build --release -p wh-daemon -p wh-cli
BIN="${WHEELHOUSE_BIN:-$HOME/.local/bin}"
mkdir -p "$BIN"
for f in wheelhouse wh wheelhoused; do
  install -m 0755 "target/release/$f" "$BIN/$f"
done
# This also signs the daemon so the keychain treats every build as the same
# program (macOS only).
"$BIN/wheelhouse" install
echo
echo "Next: run 'wheelhouse setup'. It checks this machine and walks you through the rest."
