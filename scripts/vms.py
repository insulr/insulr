#!/usr/bin/env python3
"""Tests Insulr in throwaway virtual machines of the distributions it supports.

`prepare` downloads a distribution's cloud image, checks its checksum, and
in a machine started on it installs a desktop, the dependencies with the
commands docs/guide/install.md gives, and this checkout with
scripts/install.sh, uncommitted changes and all, and does what that says to
have insulr on the PATH. With --package it installs a deb or rpm in place of
the last two. The disk is kept as prepared. `up`
starts a machine on a new layer over that disk, logged in to the desktop,
and `down` throws the layer away, so each test starts as a new user would.
`smoke` does both, with the smoke test between.

  scripts/vms.py list                    the distributions, and what's kept
  scripts/vms.py prepare DISTRO [--package FILE]
                                         make its disk, for tens of minutes
  scripts/vms.py smoke DISTRO            try the main things Insulr does
  scripts/vms.py up DISTRO [--session S] a machine to try things in
  scripts/vms.py ssh [COMMAND...]        run COMMAND there, in the session
  scripts/vms.py shot FILE.png           a picture of its screen
  scripts/vms.py key ctrl+alt+r ...      press keys, one combination after another
  scripts/vms.py type TEXT               type TEXT
  scripts/vms.py click X Y [BUTTON]      click there, in the picture's pixels
  scripts/vms.py down                    stop it and delete its layer
  scripts/vms.py clean DISTRO...         delete what's kept of them

One machine runs at a time. Keys and clicks go in through QEMU, as a
keyboard's and a mouse's would, whatever the desktop. Everything is in
$INSULR_VMS, or ~/.cache/insulr-vms, and `prepare` refuses to start once
that has more than 40 GB ($INSULR_VMS_GB). It needs qemu, KVM, genisoimage,
ssh and the network, and no root.
"""

import argparse
import hashlib
import json
import os
import pathlib
import re
import shlex
import shutil
import signal
import socket
import struct
import subprocess
import sys
import time
import urllib.request
import zlib

REPO = pathlib.Path(__file__).resolve().parent.parent
HOME = pathlib.Path(os.environ.get("INSULR_VMS") or pathlib.Path.home() / ".cache/insulr-vms")
LIMIT_GB = int(os.environ.get("INSULR_VMS_GB", "40"))
CPUS = os.environ.get("INSULR_VMS_CPUS", "8")
MEMORY = os.environ.get("INSULR_VMS_MEMORY", "6G")
PORT = 22022
SCREEN = (1600, 1000)

FEDORA = "https://dl.fedoraproject.org/pub/fedora/linux/releases/{0}/Cloud/x86_64/images/"
SUSE = "https://download.opensuse.org/"


class Distro:
    """What differs between distributions. `guide` is the text before the
    commands for it in docs/guide/install.md, and `desktop` installs GDM, a
    desktop and what the tests use besides."""

    def __init__(self, image, sums, guide, desktop, gdm="/etc/gdm/custom.conf", swap=()):
        self.image, self.sums, self.guide = image, sums, guide
        self.desktop, self.gdm, self.swap = desktop, gdm, swap

    def dependencies(self):
        """The commands the install guide gives, answering yes."""
        text = (REPO / "docs/guide/install.md").read_text()
        at = text.index(self.guide)
        commands = re.search(r"```sh\n(.*?)```", text[at:], re.S)[1]
        for old, new in self.swap:
            commands = commands.replace(old, new)
        for old, new in [
            ("sudo apt install", "sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -q"),
            ("sudo dnf install", "sudo dnf install -y -q"),
            ("sudo pacman -S", "sudo pacman -S --noconfirm --noprogressbar"),
            ("sudo zypper install", "sudo zypper --non-interactive --quiet install"),
        ]:
            commands = commands.replace(old, new)
        return commands


def apt(packages):
    return (
        "sudo apt-get update -q\n"
        f"sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -q {packages}\n"
    )


def dnf(packages):
    return f"sudo dnf install -y -q {packages}\n"


def zypper(packages):
    # The cloud image has no fonts, without which GNOME Shell crashes.
    return (
        "sudo zypper --non-interactive --quiet refresh\n"
        f"sudo zypper --non-interactive --quiet install adwaita-fonts {packages}\n"
    )


def fedora(version):
    return Distro(
        image=(FEDORA.format(version), rf"Fedora-Cloud-Base-Generic-{version}-[\d.]+x86_64\.qcow2"),
        sums=(FEDORA.format(version), rf"Fedora-Cloud-{version}-[\d.]+-x86_64-CHECKSUM"),
        guide="On Fedora,",
        desktop=dnf(
            "gdm gnome-shell gnome-session-wayland-session gnome-keyring nautilus xdg-desktop-portal-gnome "
            "gnome-control-center kernel-modules firefox zsh fish python3 dbus-tools libnotify"
        ),
    )


DISTROS = {
    "debian13": Distro(
        image="https://cloud.debian.org/images/cloud/trixie/latest/debian-13-generic-amd64.qcow2",
        sums="https://cloud.debian.org/images/cloud/trixie/latest/SHA512SUMS",
        guide="On Debian and Ubuntu:",
        desktop=apt("gnome-core firefox-esr zsh fish python3 libnotify-bin"),
        gdm="/etc/gdm3/daemon.conf",
    ),
    "ubuntu2604": Distro(
        image="https://cloud-images.ubuntu.com/releases/26.04/release/ubuntu-26.04-server-cloudimg-amd64.img",
        sums="https://cloud-images.ubuntu.com/releases/26.04/release/SHA256SUMS",
        guide="On Debian and Ubuntu:",
        desktop=apt("ubuntu-desktop-minimal linux-generic firefox zsh fish python3 libnotify-bin"),
        gdm="/etc/gdm3/custom.conf",
    ),
    "fedora45": fedora(45),
    "fedora44": fedora(44),
    "arch": Distro(
        image="https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2",
        sums="https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2.SHA256",
        guide="On Arch Linux, install",
        desktop="sudo pacman -Syu --noconfirm --noprogressbar --needed gdm gnome-shell gnome-session gnome-keyring "
        "nautilus xdg-desktop-portal-gnome gnome-control-center firefox zsh fish python libnotify\n",
    ),
    "tumbleweed": Distro(
        image=SUSE + "tumbleweed/appliances/openSUSE-Tumbleweed-Minimal-VM.x86_64-Cloud.qcow2",
        sums=SUSE + "tumbleweed/appliances/openSUSE-Tumbleweed-Minimal-VM.x86_64-Cloud.qcow2.sha256",
        guide="On openSUSE Tumbleweed,",
        desktop=zypper("gdm gnome-shell gnome-session-wayland gnome-keyring nautilus xdg-desktop-portal-gnome "
                       "gnome-control-center MozillaFirefox zsh fish python3 libnotify-tools"),
    ),
    "leap161": Distro(
        image=SUSE + "distribution/leap/16.1/appliances/Leap-16.1-Minimal-VM.x86_64-Cloud.qcow2",
        sums=SUSE + "distribution/leap/16.1/appliances/Leap-16.1-Minimal-VM.x86_64-Cloud.qcow2.sha256",
        guide="On openSUSE Tumbleweed,",
        swap=[(" webkitgtk4-devel", " webkit2gtk4-devel")],
        desktop=zypper("gdm gnome-shell gnome-session-wayland gnome-keyring nautilus xdg-desktop-portal-gnome "
                       "gnome-control-center MozillaFirefox zsh fish python3 libnotify-tools"),
    ),
}


def fail(message):
    print(f"vms: {message}", file=sys.stderr)
    sys.exit(1)


def say(message):
    print(time.strftime("%H:%M:%S"), message, flush=True)


def size_gb(path):
    """What it takes on the disk, which for a disk image is less than its size."""
    files = path.rglob("*") if path.is_dir() else [path]
    return sum(f.lstat().st_blocks * 512 for f in files if f.is_file() or f.is_symlink()) / 1e9


# Images


def page(url):
    with urllib.request.urlopen(url, timeout=60) as answer:
        return answer.read().decode()


def resolve(where):
    """An address, or the one a directory's listing has for a pattern."""
    if isinstance(where, str):
        return where
    directory, pattern = where
    found = re.findall(pattern, page(directory))
    if not found:
        fail(f"nothing at {directory} is named like {pattern}")
    return directory + sorted(set(found))[-1]


def image(name):
    """The distribution's image, downloaded unless it's here."""
    kept = HOME / "images" / f"{name}.qcow2"
    if kept.exists():
        return kept
    distro = DISTROS[name]
    url = resolve(distro.image)
    file = url.rsplit("/", 1)[1]
    sums = page(resolve(distro.sums))
    digest = next(
        (m[0] for line in sums.splitlines() if file in line for m in [re.search(r"\b([0-9a-f]{128}|[0-9a-f]{64})\b", line)] if m),
        None,
    )
    if not digest:
        fail(f"no checksum is published for {file}")
    kept.parent.mkdir(parents=True, exist_ok=True)
    part = kept.with_suffix(".part")
    say(f"downloading {url}")
    subprocess.run(["curl", "-fsSL", "--retry", "9", "--retry-all-errors", "-C", "-", "-o", part, url], check=True)
    with open(part, "rb") as data:
        got = hashlib.file_digest(data, "sha512" if len(digest) == 128 else "sha256").hexdigest()
    if got != digest:
        part.unlink()
        fail(f"{file} has the checksum {got}, and {digest} is published")
    part.rename(kept)
    return kept


# The machine

RUN = HOME / "run"
KEY = HOME / "key"


def layer(base, disk, size=None):
    subprocess.run(
        ["qemu-img", "create", "-q", "-f", "qcow2", "-b", base, "-F", "qcow2", disk] + ([size] if size else []), check=True
    )


def seed():
    """The settings cloud-init reads as the image first starts."""
    if not KEY.exists():
        HOME.mkdir(parents=True, exist_ok=True)
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "insulr-vms", "-f", KEY], check=True)
    user = {
        "name": "tester",
        "gecos": "Tester",
        "shell": "/bin/bash",
        "sudo": "ALL=(ALL) NOPASSWD:ALL",
        "ssh_authorized_keys": [KEY.with_suffix(".pub").read_text().strip()],
    }
    # Arch's ssh server waits for the time from the network, which may not come.
    clock = "systemctl mask --now systemd-time-wait-sync.service || true"
    (RUN / "user-data").write_text(
        "#cloud-config\n" + json.dumps({"users": [user], "ssh_pwauth": False, "bootcmd": [clock]})
    )
    (RUN / "meta-data").write_text(json.dumps({"instance-id": "insulr", "local-hostname": "insulr-vm"}))
    subprocess.run(
        ["genisoimage", "-quiet", "-output", "seed.iso", "-volid", "cidata", "-joliet", "-rock", "user-data", "meta-data"],
        cwd=RUN, check=True,
    )


def intel_or_first():
    """The render node to draw with: a GPU of Mesa's, which QEMU can use."""
    nodes = sorted(pathlib.Path("/dev/dri").glob("renderD*"))
    for node in nodes:
        vendor = pathlib.Path(f"/sys/class/drm/{node.name}/device/vendor").read_text().strip()
        if vendor in ("0x8086", "0x1002"):
            return node
    return None


def running():
    try:
        pid = int((RUN / "pid").read_text())
        return pid if "qemu" in pathlib.Path(f"/proc/{pid}/cmdline").read_text() else None
    except (OSError, ValueError):
        return None


def boot(disk):
    if running():
        fail("a machine is running already; scripts/vms.py down stops it")
    node = intel_or_first()
    display = (
        ["-device", f"virtio-vga-gl,xres={SCREEN[0]},yres={SCREEN[1]}", "-display", f"egl-headless,rendernode={node}"]
        if node
        else ["-device", f"virtio-vga,xres={SCREEN[0]},yres={SCREEN[1]}", "-display", "none"]
    )
    with open(RUN / "qemu.log", "w") as log:
        machine = subprocess.Popen(
            ["nice", "qemu-system-x86_64", "-name", "insulr-vm", "-machine", "q35,accel=kvm", "-cpu", "host"]
            + ["-smp", CPUS, "-m", MEMORY]
            + ["-drive", f"file={disk},if=virtio,discard=unmap,detect-zeroes=unmap,cache=unsafe"]
            + ["-drive", f"file={RUN / 'seed.iso'},if=virtio,media=cdrom,readonly=on"]
            + ["-nic", f"user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:{PORT}-:22"]
            + ["-device", "virtio-rng-pci", "-device", "virtio-tablet-pci", "-device", "virtio-keyboard-pci"]
            + display
            + ["-vnc", f"unix:{RUN / 'vnc'}"]
            + ["-qmp", f"unix:{RUN / 'qmp'},server,nowait", "-serial", f"file:{RUN / 'console.log'}"],
            stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True,
        )
    (RUN / "pid").write_text(str(machine.pid))
    until = time.monotonic() + 240
    while time.monotonic() < until:
        if machine.poll() is not None:
            fail(f"qemu ended: {(RUN / 'qemu.log').read_text().strip()}")
        if ssh("true", check=False, quiet=True, session=False).returncode == 0:
            return
        time.sleep(1)
    fail(f"the machine didn't answer ssh; its console is in {RUN / 'console.log'}")


def halt():
    """Shuts it down, or ends it when it takes too long."""
    pid = running()
    if not pid:
        return
    ssh("sudo systemctl poweroff", check=False, quiet=True, session=False)
    for _ in range(60):
        if not running():
            return
        time.sleep(1)
    os.kill(pid, signal.SIGTERM)
    time.sleep(2)


# What a login over ssh lacks and a program the desktop starts has, from
# the user manager, which the desktop gives it to.
SESSION = (
    "while IFS= read -r line; do case $line in "
    "WAYLAND_DISPLAY=*|DISPLAY=*|XAUTHORITY=*|XDG_CURRENT_DESKTOP=*|XDG_SESSION_TYPE=*|XDG_SESSION_DESKTOP=*|PATH=*) "
    'export "${line?}";; esac; done < <(systemctl --user show-environment); '
)


def ssh(command, check=True, quiet=False, session=True, stdin=None, timeout=None):
    script = (SESSION if session else "") + command
    to = subprocess.PIPE if quiet else None
    done = subprocess.run(
        ["ssh", "-q", "-i", KEY, "-p", str(PORT), "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null"]
        + ["-o", "IdentitiesOnly=yes", "-o", "ConnectTimeout=5", "-F", "/dev/null"]
        + ["tester@127.0.0.1", "bash -c " + shlex.quote(script)],
        stdin=stdin or subprocess.DEVNULL, stdout=to, stderr=subprocess.STDOUT if quiet else None, text=True, timeout=timeout,
    )
    if check and done.returncode:
        if quiet:
            print(done.stdout)
        fail(f"this failed in the machine, with {done.returncode}: {command.strip().splitlines()[0]}")
    return done


def qmp(*commands):
    """Has QEMU do each command, a name and its arguments."""
    with socket.socket(socket.AF_UNIX) as link:
        link.settimeout(20)
        link.connect(str(RUN / "qmp"))
        lines = link.makefile("rw")
        lines.readline()
        for name, arguments in [("qmp_capabilities", {}), *commands]:
            lines.write(json.dumps({"execute": name, "arguments": arguments}) + "\n")
            lines.flush()
            while "event" in (answer := json.loads(lines.readline())):
                pass
            if "error" in answer:
                fail(f"qemu refused {name}: {answer['error']['desc']}")
            if name == "input-send-event":
                time.sleep(0.03)


KEYS = {
    "ctrl": "ctrl", "alt": "alt", "shift": "shift", "super": "meta_l", "enter": "ret", "escape": "esc", "tab": "tab",
    "space": "spc", "backspace": "backspace", "up": "up", "down": "down", "left": "left", "right": "right",
    "pgup": "pgup", "pgdn": "pgdn", "home": "home", "end": "end",
}
TYPED = {
    " ": "spc", "\n": "ret", "-": "minus", "=": "equal", "[": "bracket_left", "]": "bracket_right", ";": "semicolon",
    "'": "apostrophe", "`": "grave_accent", "\\": "backslash", ",": "comma", ".": "dot", "/": "slash",
}
SHIFTED = dict(zip('_+{}:"~|<>?!@#$%^&*()', "-=[];'`\\,./1234567890"))


def press(*names):
    """Holds each key in turn, then lets go of them backwards."""
    codes = [KEYS.get(name, TYPED.get(name, name)) for name in names]
    turns = [(code, True) for code in codes] + [(code, False) for code in reversed(codes)]
    qmp(*[
        ("input-send-event", {"events": [{"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": code}}}]})
        for code, down in turns
    ])


def write(text):
    """Types it on a US keyboard."""
    for letter in text:
        plain = SHIFTED.get(letter, letter.lower())
        press(*(["shift"] if plain != letter else []), plain)


def click(x, y, button="left"):
    at = [
        {"type": "abs", "data": {"axis": axis, "value": round(value * 0x7FFF / size)}}
        for axis, value, size in [("x", x, SCREEN[0]), ("y", y, SCREEN[1])]
    ]
    qmp(
        ("input-send-event", {"events": at}),
        *[("input-send-event", {"events": [{"type": "btn", "data": {"down": down, "button": button}}]}) for down in (True, False)],
    )


def shot(file):
    """Asks QEMU's VNC server for one frame and writes it as a PNG. QEMU's
    own screendump has nothing to save while the guest draws with the GPU."""
    with socket.socket(socket.AF_UNIX) as link:
        link.settimeout(20)
        link.connect(str(RUN / "vnc"))
        data = link.makefile("rb")

        def read(form):
            return struct.unpack(form, data.read(struct.calcsize(form)))

        link.sendall(data.read(12))
        data.read(read("B")[0])
        link.sendall(b"\x01")  # no password
        data.read(4)
        link.sendall(b"\x01")  # beside any other viewer
        width, height = read(">HH")
        data.read(16)
        data.read(read(">I")[0])
        # 32 bits a pixel, red first, sent as they are.
        link.sendall(
            struct.pack(">BxxxBBBBHHHBBBxxx", 0, 32, 24, 1, 1, 255, 255, 255, 24, 16, 8) + struct.pack(">BxHi", 2, 1, 0)
        )
        pixels = bytearray(width * height * 3)
        left = width * height
        link.sendall(struct.pack(">BBHHHH", 3, 0, 0, 0, width, height))
        while left > 0:
            kind = read("B")[0]
            if kind == 2:
                continue
            if kind == 3:
                data.read(3)
                data.read(read(">I")[0])
                continue
            for _ in range(read(">xH")[0]):
                x, y, w, h, _encoding = read(">HHHHi")
                part = data.read(w * h * 4)
                for row in range(h):
                    line = part[row * w * 4 : (row + 1) * w * 4]
                    at = ((y + row) * width + x) * 3
                    for channel in range(3):
                        pixels[at + channel : at + w * 3 : 3] = line[channel::4]
                left -= w * h

    def chunk(kind, body):
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", zlib.crc32(kind + body))

    rows = b"".join(b"\0" + pixels[y * width * 3 : (y + 1) * width * 3] for y in range(height))
    file = pathlib.Path(file)
    file.parent.mkdir(parents=True, exist_ok=True)
    file.write_bytes(
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(rows, 6))
        + chunk(b"IEND", b"")
    )


# Preparing one


def send_source():
    """This checkout's files as they are, without what git ignores."""
    listed = subprocess.run(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=REPO, check=True, capture_output=True
    ).stdout
    here = b"\0".join(f for f in listed.split(b"\0") if f and (REPO / os.fsdecode(f)).exists())
    tar = subprocess.Popen(["tar", "-cz", "--null", "-T", "-"], cwd=REPO, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    with open(RUN / "source.tar.gz", "wb") as file:
        tar.stdin.write(here)
        tar.stdin.close()
        shutil.copyfileobj(tar.stdout, file)
    if tar.wait():
        fail("the source couldn't be packed")
    with open(RUN / "source.tar.gz", "rb") as file:
        ssh("rm -rf ~/insulr && mkdir ~/insulr && tar -xzf - -C ~/insulr", stdin=file, session=False)


# A package's file, and what it depends on.
PACKAGES = {
    ".deb": "sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -q ./{0}",
    ".rpm": "if command -v dnf >/dev/null; then sudo dnf install -y -q ./{0}; "
    "else sudo zypper --non-interactive --quiet install --allow-unsigned-rpm ./{0}; fi",
}


def install_source():
    """Runs scripts/install.sh, then the line it gives where it says that the
    directory it installs to isn't on the PATH."""
    ssh("set -o pipefail; cd ~/insulr && scripts/install.sh | tee /tmp/install.log", session=False)
    said = ssh("cat /tmp/install.log", quiet=True, session=False).stdout
    if line := re.search(r"isn't on your PATH.* run:\n  (.+)", said):
        say(f"running {line[1]}")
        ssh(line[1], session=False)


def install_package(package):
    with open(package, "rb") as file:
        ssh(f"cat > {shlex.quote(package.name)}", stdin=file, session=False)
    ssh(PACKAGES[package.suffix].format(shlex.quote(package.name)), session=False)


AUTOLOGIN = """
sudo mkdir -p "$(dirname {gdm})"
printf '[daemon]\\nAutomaticLoginEnable=True\\nAutomaticLogin=tester\\n' | sudo tee {gdm} >/dev/null
[ ! -f /etc/sysconfig/displaymanager ] || sudo sed -i -e 's/^DISPLAYMANAGER_AUTOLOGIN=.*/DISPLAYMANAGER_AUTOLOGIN="tester"/' /etc/sysconfig/displaymanager
sudo systemctl enable gdm.service 2>/dev/null || sudo systemctl enable gdm3.service 2>/dev/null || true
sudo systemctl set-default graphical.target
sudo mkdir -p /etc/dconf/db/local.d /etc/dconf/profile
printf 'user-db:user\\nsystem-db:local\\n' | sudo tee /etc/dconf/profile/user >/dev/null
printf "[org/gnome/desktop/session]\\nidle-delay=uint32 0\\n[org/gnome/desktop/screensaver]\\nlock-enabled=false\\n[org/gnome/shell]\\nwelcome-dialog-last-shown-version='999'\\n" | sudo tee /etc/dconf/db/local.d/00-vm >/dev/null
sudo dconf update
mkdir -p ~/.config && echo yes > ~/.config/gnome-initial-setup-done
"""


def prepare(name, args):
    if args.package and (args.package.suffix not in PACKAGES or not args.package.is_file()):
        fail(f"{args.package} isn't a deb or an rpm")
    disk = HOME / "prepared" / f"{name}.qcow2"
    if disk.exists():
        fail(f"{name} is prepared already; scripts/vms.py clean {name} deletes it")
    used = size_gb(HOME) if HOME.exists() else 0
    if used > LIMIT_GB:
        fail(f"{HOME} has {used:.0f} GB already, and the limit is {LIMIT_GB}; scripts/vms.py clean makes room")
    distro = DISTROS[name]
    base = image(name)
    if running():
        fail("a machine is running already; scripts/vms.py down stops it")
    shutil.rmtree(RUN, ignore_errors=True)
    RUN.mkdir(parents=True)
    seed()
    layer(base, RUN / "disk.qcow2", "40G")
    say(f"starting {name}")
    boot(RUN / "disk.qcow2")
    ssh("cloud-init status --wait >/dev/null 2>&1 || true", session=False)
    steps = [("installing a desktop", distro.desktop)]
    if not args.package:
        steps.append(("installing the dependencies the install guide gives", distro.dependencies()))
    for what, command in steps:
        say(what)
        ssh("set -e\n" + command, session=False)
    ssh("set -e\n" + AUTOLOGIN.format(gdm=distro.gdm), session=False)
    # As on a desktop: a login from before its packages has no session bus.
    halt()
    boot(RUN / "disk.qcow2")
    logged_in()
    say(f"installing {args.package.name}" if args.package else "running scripts/install.sh")
    # The smoke test opens a file of it, too.
    send_source()
    began = time.monotonic()
    if args.package:
        install_package(args.package)
    else:
        install_source()
    say(f"installed Insulr in {time.monotonic() - began:.0f} s")
    ssh("rm -rf ~/insulr/target ~/.cargo/registry; sync; sudo fstrim -a", session=False)
    halt()
    disk.parent.mkdir(exist_ok=True)
    (RUN / "disk.qcow2").rename(disk)
    shutil.rmtree(RUN)
    say(f"{name} is prepared, and its disk takes {size_gb(disk):.1f} GB")


def logged_in():
    """Waits for the desktop, which gives the user manager its display."""
    for _ in range(90):
        if re.search(r"^(WAYLAND_)?DISPLAY=", ssh("env", check=False, quiet=True).stdout, re.M):
            say("logged in")
            return
        time.sleep(1)
    fail("the desktop didn't start; scripts/vms.py shot and ssh show why")


def up(name, args):
    disk = HOME / "prepared" / f"{name}.qcow2"
    if not disk.exists():
        fail(f"{name} isn't prepared; scripts/vms.py prepare {name} does it")
    if running():
        fail("a machine is running already; scripts/vms.py down stops it")
    shutil.rmtree(RUN, ignore_errors=True)
    RUN.mkdir()
    seed()
    layer(disk, RUN / "disk.qcow2")
    say(f"starting {name}")
    boot(RUN / "disk.qcow2")
    if args.session:
        ssh(
            "sudo mkdir -p /var/lib/AccountsService/users && "
            f"printf '[User]\\nSession={args.session}\\nSystemAccount=false\\n' | "
            "sudo tee /var/lib/AccountsService/users/tester >/dev/null && sync",
            session=False,
        )
        # A desktop started while another ends can find the screen taken.
        halt()
        boot(RUN / "disk.qcow2")
    logged_in()


class Failed(Exception):
    pass


def insulr(arguments, timeout=60):
    """What `insulr ARGUMENTS` prints there, run in the session but in no pane."""
    done = ssh(f"PATH=$HOME/.local/bin:$PATH; insulr {arguments}", check=False, quiet=True, timeout=timeout)
    if done.returncode:
        raise Failed(f"insulr {arguments}: {done.returncode}, {done.stdout.strip()[:400]}")
    return done.stdout


def until(what, look, seconds=30):
    """What `look` finds, once it finds something."""
    end = time.monotonic() + seconds
    while True:
        try:
            if found := look():
                return found
        except (Failed, ValueError, StopIteration):
            pass
        if time.monotonic() > end:
            raise Failed(f"{what}: not after {seconds} s")
        time.sleep(0.5)


def panes():
    return json.loads(insulr("pane list --json"))


def pane(number):
    return next(p for p in panes() if p["pane"] == number)


def opened(arguments):
    return json.loads(insulr(f"open {arguments}"))


def there(file):
    return ssh(f"cat {file} 2>/dev/null", check=False, quiet=True).stdout.strip()


def journal():
    return ssh("sudo journalctl -b -q --no-pager -o short", check=False, quiet=True, session=False).stdout


def launch():
    """Starts Insulr as a person would: from GNOME's overview, by its name."""
    overview = "gdbus call --session --dest org.gnome.Shell --object-path /org/gnome/Shell " \
        "--method org.freedesktop.DBus.Properties.Get org.gnome.Shell OverviewActive"
    active = ssh(overview, check=False, quiet=True)
    if active.returncode:
        ssh("setsid -f gtk-launch dev.insulr.Insulr >/dev/null 2>&1 </dev/null", quiet=True)
    else:
        if "true" not in active.stdout:
            press("super")
            time.sleep(1.5)
        write("insulr")
        time.sleep(2.5)
        press("enter")
    # Only the app answers for the queue. insulrd lists the windows it keeps
    # for an Insulr that's closed.
    until("Insulr's window opens", lambda: insulr("queue --json") and json.loads(insulr("window list --json")), 45)
    time.sleep(2)


class Smoke:
    """The checks, in the order they run. Each says what it saw."""

    def first_start(self):
        launch()
        shot(self.out / "setup.png")
        press("escape")
        time.sleep(1.5)
        shot(self.out / "started.png")
        self.first = panes()[0]["terminal"]
        return insulr("debug info").replace("\n", ", ").strip(", ")

    def service(self):
        state = ssh("systemctl --user is-active insulrd.socket insulrd.service", check=False, quiet=True).stdout.split()
        if state != ["active", "active"]:
            raise Failed(f"insulrd's socket and service are {state}")
        return "insulrd runs as its service"

    def focus(self):
        write("touch /tmp/focused\n")
        time.sleep(1)
        if ssh("test -e /tmp/focused", check=False, quiet=True).returncode:
            # So that the checks after this one can type.
            click(SCREEN[0] // 2, SCREEN[1] // 2)
            time.sleep(0.5)
            raise Failed("with the setup closed, the first terminal doesn't have the keyboard until it's clicked")
        return "the first terminal has the keyboard once the setup closes"

    def typing(self):
        write("echo typed-$((40+2)) | tee /tmp/typed\n")
        until("what's typed in the first terminal runs", lambda: there("/tmp/typed") == "typed-42", 15)
        return "keys reach the first terminal"

    def in_a_pane(self):
        write("insulr pane list --json > /tmp/panes; echo $? > /tmp/status\n")
        until("insulr runs in a pane", lambda: there("/tmp/status") == "0" and json.loads(there("/tmp/panes")), 15)
        return "insulr is on PATH in a pane and lists it"

    def shell_marks(self):
        write("cd /tmp; false\n")
        until("the pane's directory follows cd", lambda: panes()[0]["directory"] == "/tmp", 10)
        done = lambda: any(
            e.get("status") == 1 for e in map(json.loads, insulr("event list --json --kind command.finished").splitlines())
        )
        until("a failed command's status is known", done, 10)
        return "the directory and a command's exit status are known"

    def viewer(self):
        number = opened("viewer ~/insulr/README.md --split right --json")["pane"]
        until("the viewer shows the file", lambda: pane(number)["title"] == "README.md", 20)
        time.sleep(2)
        shot(self.out / "viewer.png")
        return "README.md shows"

    def browser(self):
        ssh("mkdir -p /tmp/site && echo '<title>Smoke page</title><h1>It works</h1>' > /tmp/site/index.html; "
            "setsid -f python3 -m http.server -d /tmp/site 8123 >/dev/null 2>&1 </dev/null", quiet=True)
        number = opened("browser http://localhost:8123/ --tab --json")["pane"]
        until("the page's title shows", lambda: pane(number)["title"] == "Smoke page", 30)
        time.sleep(1)
        shot(self.out / "browser.png")
        return "a page loads"

    def application(self):
        program = ssh("command -v firefox || command -v firefox-esr", quiet=True).stdout.strip()
        number = opened(f"app --tab --json -- {program}")["pane"]
        until("Firefox's window shows", lambda: "Firefox" in pane(number)["title"], 90)
        time.sleep(4)
        shot(self.out / "application.png")
        return f"{program} shows in a pane"

    def connection(self):
        ssh("[ -f ~/.ssh/id_ed25519 ] || ssh-keygen -q -t ed25519 -N '' -f ~/.ssh/id_ed25519; "
            "cat ~/.ssh/id_ed25519.pub >> ~/.ssh/authorized_keys; "
            "printf 'Host here\n  HostName 127.0.0.1\n  StrictHostKeyChecking no\n' > ~/.ssh/config; chmod 600 ~/.ssh/config")
        terminal = until("the connection opens", lambda: opened("connection here --tab --json")["terminal"], 5)
        # Its shell says where it came from only over ssh.
        time.sleep(3)
        insulr(f"terminal send --pane {terminal} 'echo from-${{SSH_CONNECTION%% *}}\n'")
        insulr(f"terminal wait --pane {terminal} --match from-127 --timeout 20s")
        shot(self.out / "connection.png")
        return "a shell over ssh, from ~/.ssh/config"

    def notification(self):
        terminal = opened("terminal --tab --json")["terminal"]
        time.sleep(1.5)
        opened("terminal --tab --focus --json")
        ssh("printf \"printf '\\\\\\\\033]9;smoke note\\\\\\\\007'\\\\n\" > /tmp/note", quiet=True)
        insulr(f"terminal send --pane {terminal} 'sh /tmp/note\n'")
        until("the notification is in the history", lambda: "smoke note" in insulr("notification list"), 15)
        return "a program's notification is in the history"

    def restart(self):
        insulr(f"terminal send --pane {self.first} 'echo kept-$((40+2))\n'")
        insulr(f"terminal wait --pane {self.first} --match kept-42 --timeout 10s")
        insulr("action run quit --yes")
        until("Insulr quits", lambda: ssh("pgrep -x insulr-app", check=False, quiet=True).returncode, 20)
        if self.first not in insulr("terminal list"):
            raise Failed("the terminal ended with Insulr")
        launch()
        until("the terminal is back in a pane", lambda: any(p["terminal"] == self.first for p in panes()), 20)
        if "kept-42" not in insulr(f"terminal read --pane {self.first}"):
            raise Failed("the terminal lost its screen")
        shot(self.out / "restarted.png")
        return "a terminal runs on through a restart of the app"

    def logs(self):
        log = journal()
        (self.out / "log.txt").write_text(log)
        found = "\n".join(
            line for line in log.splitlines()
            if re.search("insulr", line.replace("insulr-vm", ""), re.I) and re.search("panicked|CRITICAL|WARNING|ERROR|dumped core", line)
            and "Glycin" not in line  # Firefox's snap
        )
        if found:
            raise Failed(f"{len(found.splitlines())} lines, the first {found.splitlines()[0][:300]}")
        return "no crash, critical or warning"


def smoke(name, args):
    up(name, args)
    checks = Smoke()
    checks.out = HOME / "results" / name
    shutil.rmtree(checks.out, ignore_errors=True)
    checks.out.mkdir(parents=True)
    failed = 0
    time.sleep(3)
    for title, check in [(k, v) for k, v in vars(Smoke).items() if not k.startswith("_")]:
        try:
            print(f"ok    {title}: {check(checks)}", flush=True)
        except (Failed, subprocess.TimeoutExpired, KeyError, IndexError, StopIteration, ValueError) as e:
            failed += 1
            print(f"FAIL  {title}: {e}", flush=True)
            shot(checks.out / f"failed-{title}.png")
            if title == "first_start":
                (checks.out / "log.txt").write_text(journal())
                print("      the rest needs Insulr's window, and wasn't tried")
                break
    down()
    print(f"{name}: {failed} failed; the pictures and the log are in {checks.out}")
    sys.exit(1 if failed else 0)


def down(*_):
    halt()
    shutil.rmtree(RUN, ignore_errors=True)


def listing(*_):
    for name in DISTROS:
        disk = HOME / "prepared" / f"{name}.qcow2"
        kept = HOME / "images" / f"{name}.qcow2"
        print(f"{name:12}", f"prepared, {size_gb(disk):.1f} GB" if disk.exists() else "downloaded" if kept.exists() else "")
    if HOME.exists():
        print(f"{HOME} has {size_gb(HOME):.1f} GB of the {LIMIT_GB} it may")


def clean(names):
    for name in names:
        for file in [HOME / "prepared" / f"{name}.qcow2", HOME / "images" / f"{name}.qcow2"]:
            file.unlink(missing_ok=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True, metavar="COMMAND")
    commands.add_parser("list")
    for name in ["prepare", "up", "smoke"]:
        command = commands.add_parser(name)
        command.add_argument("distro", choices=DISTROS)
        if name != "prepare":
            command.add_argument("--session", help="a session of /usr/share/wayland-sessions or xsessions, in place of GNOME's")
        else:
            command.add_argument(
                "--package", type=pathlib.Path, metavar="FILE", help="a deb or rpm to install, in place of the checkout"
            )
    commands.add_parser("ssh").add_argument("words", nargs=argparse.REMAINDER)
    commands.add_parser("shot").add_argument("file")
    commands.add_parser("key").add_argument("keys", nargs="+")
    commands.add_parser("type").add_argument("text")
    command = commands.add_parser("click")
    command.add_argument("x", type=int)
    command.add_argument("y", type=int)
    command.add_argument("button", nargs="?", default="left", choices=["left", "middle", "right"])
    commands.add_parser("down")
    commands.add_parser("clean").add_argument("distros", nargs="+", choices=DISTROS)
    args = parser.parse_args()
    if args.command in ("ssh", "shot", "key", "type", "click") and not running():
        fail("no machine is running; scripts/vms.py up DISTRO starts one")
    match args.command:
        case "list":
            listing()
        case "prepare":
            prepare(args.distro, args)
        case "up":
            up(args.distro, args)
        case "smoke":
            smoke(args.distro, args)
        case "ssh":
            sys.exit(ssh(" ".join(args.words) or "bash -l", check=False, stdin=sys.stdin).returncode)
        case "shot":
            shot(args.file)
        case "key":
            for keys in args.keys:
                press(*keys.split("+"))
                time.sleep(0.2)
        case "type":
            write(args.text)
        case "click":
            click(args.x, args.y, args.button)
        case "down":
            down()
        case "clean":
            clean(args.distros)


if __name__ == "__main__":
    main()
