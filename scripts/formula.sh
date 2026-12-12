#!/bin/sh
# Print the Homebrew formula for a release, from the checksums published
# with it. The formula lives in the tap repository Elm-Creek/homebrew-tap as
# Formula/wheelhouse.rb:
#
#   scripts/formula.sh v0.1.0 > ../homebrew-tap/Formula/wheelhouse.rb
set -eu
TAG="${1:?give a release tag, such as v0.1.0}"
REPO="Elm-Creek/wheelhouse"
BASE="https://github.com/$REPO/releases/download/$TAG"

sum() {
  curl -fsSL "$BASE/wheelhouse-$1.tar.gz.sha256" | cut -d' ' -f1
}
MAC_ARM=$(sum aarch64-apple-darwin)
LINUX_X86=$(sum x86_64-unknown-linux-gnu)
LINUX_ARM=$(sum aarch64-unknown-linux-gnu)

cat <<EOF
class Wheelhouse < Formula
  desc "See and run coding agents across your machines"
  homepage "https://www.getwheelhouse.ai/"
  version "${TAG#v}"
  license "Apache-2.0"

  on_macos do
    on_arm do
      url "$BASE/wheelhouse-aarch64-apple-darwin.tar.gz"
      sha256 "$MAC_ARM"
    end
  end

  on_linux do
    on_intel do
      url "$BASE/wheelhouse-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "$LINUX_X86"
    end
    on_arm do
      url "$BASE/wheelhouse-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "$LINUX_ARM"
    end
  end

  def install
    odie "Wheelhouse has no ready-built release for Intel Macs; build it from source." if OS.mac? && Hardware::CPU.intel?
    bin.install "wheelhouse", "wh", "wheelhoused"
  end

  def caveats
    <<~EOS
      Start the daemon, now and at every login:
        wheelhouse install
      Then check this machine and start or join a fleet:
        wheelhouse setup
      After \`brew upgrade wheelhouse\`, run \`wheelhouse install\` again to restart the daemon on the new version.
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/wheelhouse --version")
  end
end
EOF
