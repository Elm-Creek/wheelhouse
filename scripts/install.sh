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
# So the keychain treats every build as the same program (macOS only).
scripts/sign.sh "$BIN/wheelhoused" dev.wheelhouse.wheelhoused
"$BIN/wheelhouse" install
echo
echo "Next: 'wheelhouse init <fleet name>' on the first machine,"
echo "      'wheelhouse pair' there and 'wheelhouse join <code>' on each other machine."
