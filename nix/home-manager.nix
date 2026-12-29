# Insulr for one user, with insulrd's socket listening in their session.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.insulr;
  units = "${cfg.package}/share/systemd/user";
in
{
  options.programs.insulr = import ./options.nix { inherit lib pkgs; };

  config = lib.mkIf cfg.enable {
    home.packages = [ cfg.package ];
    xdg.configFile = {
      "systemd/user/insulrd.service".source = "${units}/insulrd.service";
      "systemd/user/insulrd.socket".source = "${units}/insulrd.socket";
      "systemd/user/sockets.target.wants/insulrd.socket".source = "${units}/insulrd.socket";
    };
  };
}
