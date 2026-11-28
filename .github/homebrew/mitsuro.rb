# Homebrew formula for Mitsuro
# To use: brew install BurgessTG/tap/mitsuro
#
# Release CI renders this template and attaches mitsuro.rb to the GitHub Release.
# Publishing Formula/mitsuro.rb to BurgessTG/homebrew-tap is a separate maintainer
# step unless an explicitly configured, repository-scoped token enables it.

class Mitsuro < Formula
  desc "Mitsuro coding assistant CLI and server"
  homepage "https://github.com/honeycomb-Technologies/Mitsuro"
  version "VERSION_PLACEHOLDER"
  license "MIT"
  conflicts_with "krusty", because: "both install the same compatibility commands"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/honeycomb-Technologies/Mitsuro/releases/download/vVERSION_PLACEHOLDER/mitsuro-aarch64-apple-darwin.tar.gz"
      sha256 "SHA256_MACOS_ARM64"
    else
      url "https://github.com/honeycomb-Technologies/Mitsuro/releases/download/vVERSION_PLACEHOLDER/mitsuro-x86_64-apple-darwin.tar.gz"
      sha256 "SHA256_MACOS_X64"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/honeycomb-Technologies/Mitsuro/releases/download/vVERSION_PLACEHOLDER/mitsuro-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "SHA256_LINUX_ARM64"
    else
      url "https://github.com/honeycomb-Technologies/Mitsuro/releases/download/vVERSION_PLACEHOLDER/mitsuro-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "SHA256_LINUX_X64"
    end
  end

  def install
    bin.install "mitsuro"
    bin.install "krusty"
  end

  test do
    canonical_cli = shell_output("#{bin}/mitsuro --version").strip
    assert_equal canonical_cli, shell_output("#{bin}/krusty --version").strip
  end
end
