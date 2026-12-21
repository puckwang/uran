# Homebrew formula：url、version、sha256 由 release workflow 的 homebrew job 在每次釋出後更新
class Uran < Formula
  desc "Run AI agents in a sandboxed container environment"
  homepage "https://github.com/puckwang/uran"
  url "https://github.com/puckwang/uran/releases/download/v0.4.0/uran-macos-arm64.tar.gz"
  version "0.4.0"
  sha256 "adc781220b8fe437a6de4070f5028ee9b118bec08992fbdc50caf7514d994b75"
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
