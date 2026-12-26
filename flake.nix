# SPDX-License-Identifier: GPL-3.0-or-later
{
  description = "fcopy - copy files to the clipboard as real files";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f (import nixpkgs { inherit system; }));
    in {
      packages = forAllSystems (pkgs: {
        default = pkgs.rustPlatform.buildRustPackage {
          pname = "fcopy";
          version = "1.0.0";
          src = self;
          cargoLock.lockFile = ./Cargo.lock;

          postInstall = ''
            mkdir -p $out/share/man/man1 \
              $out/share/bash-completion/completions \
              $out/share/zsh/site-functions \
              $out/share/fish/vendor_completions.d
            $out/bin/fcopy --man > $out/share/man/man1/fcopy.1
            $out/bin/fcopy --completions bash > $out/share/bash-completion/completions/fcopy
            $out/bin/fcopy --completions zsh > $out/share/zsh/site-functions/_fcopy
            $out/bin/fcopy --completions fish > $out/share/fish/vendor_completions.d/fcopy.fish
          '';

          meta = with pkgs.lib; {
            description = "Copy files to the clipboard as real files";
            homepage = "https://github.com/Rimix98/fcopy";
            license = licenses.gpl3Plus;
            mainProgram = "fcopy";
            platforms = platforms.unix;
          };
        };
      });

      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = "${self.packages.${pkgs.system}.default}/bin/fcopy";
        };
      });
    };
}
