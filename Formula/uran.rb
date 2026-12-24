# Homebrew formula：url、version、sha256 由 release workflow 的 homebrew job 在每次釋出後更新
class Uran < Formula
  desc "Run AI agents in a sandboxed container environment"
  homepage "https://github.com/puckwang/uran"
  url "https://github.com/puckwang/uran/releases/download/v0.7.0/uran-macos-arm64.tar.gz"
  version "0.7.0"
  sha256 "5a5bb0c3f75161139f8c7f5a37ba8f394200091ecbe1c774bc8dbd233d2ea01a"
  license "Apache-2.0"

  depends_on arch: :arm64
  depends_on :macos

  def install
    bin.install "uran"
    doc.install "THIRD-PARTY-LICENSES"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/uran --version")
  end
end
