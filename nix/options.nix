# The options of the NixOS and home-manager modules, programs.insulr.*.
{ lib, pkgs }:
{
  enable = lib.mkEnableOption "Insulr";
  package = lib.mkOption {
    type = lib.types.package;
    default = pkgs.callPackage ./package.nix { };
    defaultText = lib.literalMD "Insulr, built with the system's own nixpkgs";
    description = "The Insulr to install.";
  };
}
