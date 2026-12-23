# Homebrew formula：url、version、sha256 由 release workflow 的 homebrew job 在每次釋出後更新
class Uran < Formula
  desc "Run AI agents in a sandboxed container environment"
  homepage "https://github.com/puckwang/uran"
  url "https://github.com/puckwang/uran/releases/download/v0.6.1/uran-macos-arm64.tar.gz"
  version "0.6.1"
  sha256 "3a9b762a5df1f7193323de17113f7557134ffeea3f0bdb1e08886968de86a5ee"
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
