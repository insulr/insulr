# Insulr for every user of a NixOS system, with insulrd's socket listening in
# each one's session.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.insulr;
in
{
  options.programs.insulr = import ./options.nix { inherit lib pkgs; };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [ cfg.package ];
    systemd.packages = [ cfg.package ];
    systemd.user.sockets.insulrd.wantedBy = [ "sockets.target" ];
  };
}
