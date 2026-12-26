# SPDX-License-Identifier: GPL-3.0-or-later
# Template Homebrew formula. Before publishing, replace the release tarball
# checksum with the real sha256 of the v1.0.0 archive.
class Fcopy < Formula
  desc "Copy files to the clipboard as real files"
  homepage "https://github.com/Rimix98/fcopy"
  url "https://github.com/Rimix98/fcopy/archive/refs/tags/v1.0.0.tar.gz"
  sha256 "0000000000000000000000000000000000000000000000000000000000000000"
  license "GPL-3.0-or-later"
  head "https://github.com/Rimix98/fcopy.git", branch: "main"

  depends_on "rust" => :build

  def install
    system "cargo", "install", "--locked", "--root", prefix, "--path", "."
    (bash_completion/"fcopy").write Utils.safe_popen_read(bin/"fcopy", "--completions", "bash")
    (zsh_completion/"fcopy").write Utils.safe_popen_read(bin/"fcopy", "--completions", "zsh")
    (fish_completion/"fcopy.fish").write Utils.safe_popen_read(bin/"fcopy", "--completions", "fish")
    (man1/"fcopy.1").write Utils.safe_popen_read(bin/"fcopy", "--man")
  end

  test do
    assert_match "fcopy #{version}", shell_output("#{bin}/fcopy --version")
    assert_match ".TH FCOPY", shell_output("#{bin}/fcopy --man")
  end
end
