{
  description = "Terminals, browsers, and apps, side by side";

  # The unstable branch has the current stable Rust, as CI does, and a C
  # library no older than the one a system's graphics drivers, which GTK
  # loads, were built with.
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      eachSystem =
        f:
        nixpkgs.lib.genAttrs [ "x86_64-linux" "aarch64-linux" ] (
          system: f nixpkgs.legacyPackages.${system} self.packages.${system}.insulr
        );
    in
    {
      packages = eachSystem (
        pkgs: insulr: {
          insulr = pkgs.callPackage ./nix/package.nix { };
          default = insulr;
        }
      );

      overlays.default = final: _: { insulr = final.callPackage ./nix/package.nix { }; };

      # Each has programs.insulr.enable, which installs Insulr and has
      # insulrd's socket listen in the user's session.
      nixosModules.default = ./nix/nixos.nix;
      homeModules.default = ./nix/home-manager.nix;

      checks = eachSystem (
        pkgs: insulr: {
          insulr = insulr.overrideAttrs { doCheck = true; };
          nixos = pkgs.callPackage ./nix/test.nix { };
        }
      );

      devShells = eachSystem (
        pkgs: insulr: {
          default = pkgs.mkShell {
            inputsFrom = [ insulr ];
            packages = with pkgs; [
              cargo-about
              cargo-deny
              clippy
              groff
              nodejs
              pnpm
              rust-analyzer
              rustfmt
            ];
            inherit (insulr) INSULR_PROFILE_D;
            # What the package's wrapper sets for insulr-app.
            shellHook = ''
              export XDG_DATA_DIRS=$GSETTINGS_SCHEMAS_PATH:''${XDG_DATA_DIRS:-/usr/local/share:/usr/share}
              export GIO_EXTRA_MODULES=${pkgs.glib-networking}/lib/gio/modules
            '';
          };
        }
      );

      formatter = eachSystem (pkgs: _: pkgs.nixfmt-tree);
    };
}
