# Logs a user in to a NixOS machine whose only program is Insulr, in a
# virtual machine, and checks that insulrd's socket is there, that the app
# opens and that a terminal in it has the user's own environment.
{ testers }:
testers.runNixOSTest {
  name = "insulr";

  nodes.machine = {
    imports = [ ./nixos.nix ];
    programs.insulr.enable = true;

    users.users.alice = {
      isNormalUser = true;
      uid = 1000;
    };
    services.cage = {
      enable = true;
      user = "alice";
      program = "/run/current-system/sw/bin/insulr";
    };

    # As NixOS's modules for desktops have it.
    fonts.enableDefaultPackages = true;

    # Cage needs another graphics card than the default one.
    virtualisation.qemu.options = [ "-vga none -device virtio-gpu-pci" ];
    virtualisation.memorySize = 2048;
  };

  testScript = ''
    import shlex

    def alice(command):
        return f"su - alice -c {shlex.quote('XDG_RUNTIME_DIR=/run/user/1000 ' + command)}"

    machine.wait_until_succeeds(alice("systemctl --user is-active insulrd.socket"))

    with subtest("insulrd answers, as the service"):
        machine.succeed(alice("insulr workspace create demo"))
        assert "demo" in machine.succeed(alice("insulr workspace list"))
        machine.succeed(alice("systemctl --user is-active insulrd.service"))
        machine.succeed(alice("insulr daemon install"))

    with subtest("the app opens"):
        machine.wait_until_succeeds(alice("insulr window list | grep ."))

    with subtest("a terminal has none of what the wrapper sets"):
        machine.succeed(alice("insulr open terminal -- sh -c 'env >/tmp/terminal; sleep 1d'"))
        machine.wait_for_file("/tmp/terminal")
        machine.fail("grep -E 'WRAPPED|^GST_|^GDK_PIXBUF|/nix/store/[^:]*-insulr-' /tmp/terminal")

    # Drawn by the processor, the window takes a while to show.
    machine.sleep(15)
    machine.screenshot("insulr")
  '';
}
