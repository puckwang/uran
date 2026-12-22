# Homebrew formula：url、version、sha256 由 release workflow 的 homebrew job 在每次釋出後更新
class Uran < Formula
  desc "Run AI agents in a sandboxed container environment"
  homepage "https://github.com/puckwang/uran"
  url "https://github.com/puckwang/uran/releases/download/v0.5.0/uran-macos-arm64.tar.gz"
  version "0.5.0"
  sha256 "3633de7e9c5a561e376d84f29fc40e1920e19ea3c35c1a210cac1d79891faced"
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
