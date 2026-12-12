#!/bin/sh
# Install Wheelhouse from a ready-built release, for the current user.
#
#   curl -fsSL https://www.getwheelhouse.ai/install.sh | sh
#
# It downloads the daemon and command line tools for this machine, checks
# them against the release's published checksum, puts them in ~/.local/bin,
# and starts the daemon at login. Run it again to upgrade. Nothing is
# installed outside your home folder and nothing needs sudo.
#
# Settings, all optional:
#   WHEELHOUSE_VERSION     a release such as v0.1.0   (default: the latest)
#   WHEELHOUSE_BIN         where the programs go      (default: ~/.local/bin)
#   WHEELHOUSE_NO_SERVICE  set to 1 to only install the programs
set -eu

REPO="Elm-Creek/wheelhouse"
BIN="${WHEELHOUSE_BIN:-$HOME/.local/bin}"
VERSION="${WHEELHOUSE_VERSION:-latest}"

say() { printf '%s\n' "$*"; }
fail() { printf 'install: %s\n' "$*" >&2; exit 1; }

case "$(uname -s)" in
  Darwin) os="apple-darwin" ;;
  Linux) os="unknown-linux-gnu" ;;
  *) fail "Wheelhouse has no ready-built release for $(uname -s). Build it from source: https://github.com/$REPO" ;;
esac
case "$(uname -m)" in
  arm64 | aarch64) arch="aarch64" ;;
  x86_64 | amd64) arch="x86_64" ;;
  *) fail "Wheelhouse has no ready-built release for $(uname -m) processors." ;;
esac
target="$arch-$os"
if [ "$target" = "x86_64-apple-darwin" ]; then
  fail "There is no ready-built release for Intel Macs. Build it from source: https://github.com/$REPO"
fi

command -v curl >/dev/null 2>&1 || fail "curl is needed to download the release."
command -v tar >/dev/null 2>&1 || fail "tar is needed to unpack the release."
if command -v shasum >/dev/null 2>&1; then
  sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
elif command -v sha256sum >/dev/null 2>&1; then
  sha() { sha256sum "$1" | cut -d' ' -f1; }
else
  fail "shasum or sha256sum is needed to check the download."
fi

file="wheelhouse-$target.tar.gz"
if [ "$VERSION" = latest ]; then
  base="https://github.com/$REPO/releases/latest/download"
else
  base="https://github.com/$REPO/releases/download/$VERSION"
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

say "Downloading Wheelhouse ($VERSION) for $target"
curl -fsSL --proto '=https' --tlsv1.2 -o "$tmp/$file" "$base/$file" || fail "could not download $base/$file"
curl -fsSL --proto '=https' --tlsv1.2 -o "$tmp/$file.sha256" "$base/$file.sha256" || fail "could not download the checksum for $file"

want=$(cut -d' ' -f1 < "$tmp/$file.sha256")
got=$(sha "$tmp/$file")
[ -n "$want" ] && [ "$want" = "$got" ] || fail "the download does not match its published checksum; nothing was installed."

tar -xzf "$tmp/$file" -C "$tmp"
src="$tmp/wheelhouse"
for f in wheelhouse wh wheelhoused; do
  [ -f "$src/$f" ] || fail "the release is missing $f; nothing was installed."
done

mkdir -p "$BIN"
for f in wheelhouse wh wheelhoused; do
  # Write beside the old program and rename over it, so one that is running
  # is replaced whole.
  cp "$src/$f" "$BIN/.$f.new"
  chmod 0755 "$BIN/.$f.new"
  mv -f "$BIN/.$f.new" "$BIN/$f"
done
say "Installed wheelhouse, wh and wheelhoused in $BIN"
"$BIN/wheelhouse" --version 2>/dev/null || true

if [ "${WHEELHOUSE_NO_SERVICE:-0}" != 1 ]; then
  "$BIN/wheelhouse" install
fi

# An upgrade ('wheelhouse upgrade' sets this) ends here.
[ "${WHEELHOUSE_UPGRADE:-0}" = 1 ] && exit 0

case ":$PATH:" in
  *":$BIN:"*) run="wheelhouse" ;;
  *)
    run="$BIN/wheelhouse"
    say
    say "$BIN is not on your PATH. Add this line to your shell profile:"
    say "  export PATH=\"$BIN:\$PATH\""
    ;;
esac
say
say "Next: $run setup"
say "It checks this machine and walks you through starting or joining a fleet."
