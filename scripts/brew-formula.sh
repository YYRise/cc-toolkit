#!/bin/sh
# Print the Homebrew formula for a published release, using the checksums the
# release workflow uploaded. Usage: scripts/brew-formula.sh 0.1.6 > Formula/cck.rb
# (in a checkout of YYRise/homebrew-tap).
# The tap updates itself with a copy of this script (scripts/cck-formula.sh
# there): change both together. This one is the manual fallback.
set -eu

version=${1:?usage: $0 VERSION}
repo=YYRise/cc-toolkit
base="https://github.com/$repo/releases/download/v$version"

# A failed download must stop the script: a pipe into cut, or a substitution
# inside the heredoc, would hide it and print sha256 "".
sha() {
	s=$(curl -fsSL "$base/cck-v$version-$1.tar.gz.sha256") || exit 1
	s=${s%% *}
	if [ ${#s} -ne 64 ] || [ -n "$(printf %s "$s" | tr -d 0-9a-f)" ]; then
		echo "brew-formula.sh: bad checksum for $1: $s" >&2
		exit 1
	fi
	echo "$s"
}

mac_arm=$(sha aarch64-apple-darwin)
mac_intel=$(sha x86_64-apple-darwin)
linux_arm=$(sha aarch64-unknown-linux-musl)
linux_intel=$(sha x86_64-unknown-linux-musl)

cat <<EOF
class Cck < Formula
  desc "Browse, search, resume and delete local Claude Code sessions"
  homepage "https://github.com/$repo"
  license "MIT"

  on_macos do
    on_arm do
      url "$base/cck-v$version-aarch64-apple-darwin.tar.gz"
      sha256 "$mac_arm"
    end
    on_intel do
      url "$base/cck-v$version-x86_64-apple-darwin.tar.gz"
      sha256 "$mac_intel"
    end
  end

  on_linux do
    on_arm do
      url "$base/cck-v$version-aarch64-unknown-linux-musl.tar.gz"
      sha256 "$linux_arm"
    end
    on_intel do
      url "$base/cck-v$version-x86_64-unknown-linux-musl.tar.gz"
      sha256 "$linux_intel"
    end
  end

  def install
    bin.install "cck"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/cck --version")
  end
end
EOF
