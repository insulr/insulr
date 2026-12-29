#!/usr/bin/env bash
# Tries Insulr's shell integration with the vte.sh and shells of each
# distribution Insulr targets, and of their development branches, in
# containers. In each, bash and zsh (as login shells and not) and fish start
# as a built-in terminal starts them, with the distribution's own startup
# files, run `true`, `false` and `cd /tmp`, and what they tell the terminal
# is checked: a command starting, its exit status, and the directory. Each
# also runs started as a terminal without Insulr would start it, so what
# Insulr changes shows, and what the distribution does by itself isn't
# taken for Insulr's.
#
# Run it before a release, or after a distribution updates VTE, to find a
# vte.sh that Insulr's tweaks no longer fit before its users do. It needs
# podman or docker and the network, and builds insulr (debug).
#
#   scripts/check-vte-sh.sh                    every image below
#   scripts/check-vte-sh.sh docker.io/library/fedora:rawhide    just those
#
# Each case says ok, WARN (works, but something changed that needs a look)
# or FAIL. It exits with 1 when any case isn't ok. The logs stay in the
# directory it prints.
set -euo pipefail
cd "$(dirname "$0")/.."

images=(
  # what Insulr targets
  docker.io/library/archlinux:latest
  docker.io/library/debian:trixie
  docker.io/library/ubuntu:26.04
  docker.io/library/fedora:45
  docker.io/opensuse/tumbleweed:latest
  docker.io/opensuse/leap:16.1
  # their development branches
  docker.io/library/debian:sid
  docker.io/library/ubuntu:devel
  docker.io/library/fedora:rawhide
)
(($#)) && images=("$@")

engine=${CONTAINER_ENGINE:-$(command -v podman || command -v docker || true)}
if [[ -z $engine ]]; then
  echo "check-vte-sh: needs podman or docker" >&2
  exit 2
fi

cargo build -q -p insulr
work=$(mktemp -d "${TMPDIR:-/tmp}/insulr-check-vte-sh.XXXXXX")
# The scripts name their own directory, so the containers see it at the same
# path.
start=$(target/debug/insulr generate --shell-integration "$work/scripts")
printf '#!/bin/sh\nexec "$@"\n' > "$work/plain"
chmod +x "$work/plain"

cat > "$work/driver.py" <<'PY'
# Runs one shell in a pseudoterminal twice, started plainly and through
# Insulr's start script, types a few commands into each, and says what VTE
# would have been told, and what Insulr changed.
import os, pty, re, select, sys, time

plain, start, shell, login = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4] == "login"
name = os.path.basename(shell)
mode = "login" if login else "plain"
EVENT = re.compile(rb"\x1b\](666|7);([^\x1b\x07]*)(?:\x1b\\|\x07)")
PRECMD = ("666", "vte.shell.precmd!")
PREEXEC = ("666", "vte.shell.preexec!")


def session(launcher, who):
    home = "/tmp/home-%s-%s-%s" % (name, mode, who)
    os.makedirs(home, exist_ok=True)
    if os.path.isdir("/etc/skel"):
        os.system("cp -a /etc/skel/. %s/ 2>/dev/null" % home)
    env = {
        "HOME": home, "USER": "root", "LOGNAME": "root", "SHELL": shell,
        "TERM": "xterm-256color", "VTE_VERSION": os.environ["VTE_VERSION"], "LANG": "C.UTF-8",
        "PATH": "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
    }
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(home)
        os.execve(launcher, [launcher, shell] + (["-l"] if login else []), env)
    out = bytearray()

    def read(seconds):
        end = time.time() + seconds
        while time.time() < end:
            ready, _, _ = select.select([fd], [], [], 0.05)
            if ready:
                try:
                    data = os.read(fd, 65536)
                except OSError:
                    return
                if not data:
                    return
                out.extend(data)

    def events(since):
        return [(m.group(1).decode(), m.group(2).decode(errors="replace")) for m in EVENT.finditer(bytes(out[since:]))]

    def wait_prompt(since, seconds):
        end = time.time() + seconds
        while time.time() < end:
            if PRECMD in events(since):
                read(0.3)
                return True
            read(0.1)
        return False

    def run(line, seconds=6):
        since = len(out)
        os.write(fd, line.encode() + b"\r")
        wait_prompt(since, seconds)
        if not PRECMD in events(since):
            read(1)
        return since

    seen = {"first": wait_prompt(0, 20)}
    if not seen["first"]:
        read(2)
    run("true")
    since = run("false")
    statuses = [t.split("=", 1)[1] for k, t in events(since) if k == "666" and t.startswith("vte.shell.postexec=")]
    seen["status"] = statuses[-1] if statuses else None
    seen["preexec"] = PREEXEC in events(since)
    seen["prompts"] = events(since).count(PRECMD)
    since = run("cd /tmp")
    seen["cwd"] = any(k == "7" and t.endswith("/tmp") for k, t in events(since))
    seen["tweak"] = "n/a"
    if name in ("bash", "zsh"):
        since = run("echo INSULR-TWEAK-$(typeset -f __insulr_status >/dev/null 2>&1 && echo on || echo off)")
        found = re.search(rb"INSULR-TWEAK-(on|off)\r?\n", bytes(out[since:]))
        seen["tweak"] = found.group(1).decode() if found else "?"
    os.write(fd, b"exit\r")
    read(1)
    return seen


base = session(plain, "alone")
ours = session(start, "insulr")
problems, notes = [], []
if not ours["first"]:
    problems.append("no prompt signal")
if not ours["preexec"]:
    problems.append("no command-start signal")
elif not base["preexec"]:
    notes.append("command start from Insulr")
if not ours["cwd"]:
    problems.append("no directory")
alone = "alone: %s" % ("status " + base["status"] if base["status"] else "no status")
if ours["status"] is None:
    problems.append("no exit status")
elif ours["status"] == "1":
    if name == "fish":
        notes.append("status from Insulr's fish script")
    elif ours["tweak"] == "on":
        notes.append("status from Insulr's tweak (%s)" % alone)
    else:
        notes.append("status from vte.sh (%s)" % alone)
elif ours["tweak"] == "on":
    problems.append("status %s with Insulr's tweak on" % ours["status"])
verdict = "FAIL" if problems else "ok"
if not problems and ours["status"] != "1":
    verdict = "WARN"
    notes.append("status %s: vte.sh changed, and Insulr's tweak doesn't fit it" % ours["status"])
if ours["prompts"] > 1:
    if base["prompts"] > 1:
        notes.append("prompt signal twice, as alone: the distribution's files load vte.sh twice")
    else:
        verdict = "WARN" if verdict == "ok" else verdict
        notes.append("prompt signal %d times, once alone" % ours["prompts"])
print("RESULT %s %s %s: %s" % (verdict, name, mode, "; ".join(problems + notes)))
PY

cat > "$work/inside.sh" <<'SH'
# Installs VTE's GTK 4 library (which brings vte.sh), the shells and python,
# then runs the driver for each shell.
set -u
plain=$1 start=$2 driver=$3
. /etc/os-release
case " $ID ${ID_LIKE-} " in
*" arch "*)
  pacman -Syu --noconfirm --needed vte4 zsh fish python >/dev/null
  vte=$(pacman -Q vte4 | cut -d' ' -f2) ;;
*" debian "*|*" ubuntu "*)
  export DEBIAN_FRONTEND=noninteractive
  apt-get update -qq >/dev/null && apt-get install -y -qq --no-install-recommends libvte-2.91-gtk4-0 zsh fish python3 >/dev/null
  vte=$(dpkg-query -W -f='${Version}' libvte-2.91-gtk4-0) ;;
*" fedora "*)
  dnf -y -q --setopt=install_weak_deps=False install vte291-gtk4 zsh fish python3 >/dev/null
  vte=$(rpm -q --qf '%{VERSION}' vte291-gtk4) ;;
*" suse "*|*" opensuse "*)
  zypper -q -n install --no-recommends libvte-2_91-0 zsh fish python3 >/dev/null
  vte=$(rpm -q --qf '%{VERSION}' libvte-2_91-0) ;;
*) echo "RESULT FAIL setup: no way to install VTE on $ID"; exit ;;
esac
vte=${vte#*:}
vte=${vte%%[-+~]*}
IFS=. read -r major minor micro <<EOF
$vte
EOF
export VTE_VERSION=$((major * 10000 + minor * 100 + ${micro:-0}))
found=
for file in /etc/profile.d/vte.sh /etc/profile.d/vte-2.91.sh /etc/profile.d/vte*.sh; do
  case $file in *.csh) continue ;; esac
  if [ -f "$file" ]; then found=$file; break; fi
done
echo "INFO $PRETTY_NAME, VTE $vte, ${found:-no vte.sh}"
[ -n "$found" ] || echo "RESULT WARN setup: no vte.sh, so bash and zsh get no integration"
for shell in bash zsh; do
  for mode in plain login; do
    python3 "$driver" "$plain" "$start" "$(command -v $shell)" $mode 2>&1 | grep '^RESULT' ||
      echo "RESULT FAIL $shell $mode: the driver failed"
  done
done
python3 "$driver" "$plain" "$start" "$(command -v fish)" plain 2>&1 | grep '^RESULT' ||
  echo "RESULT FAIL fish plain: the driver failed"
SH

echo "Trying ${#images[@]} images with $(basename "$engine"); logs in $work"
for image in "${images[@]}"; do
  log=$work/$(tr -c 'a-zA-Z0-9.\n' '_' <<<"$image").log
  "$engine" run --rm -v "$work:$work:ro,z" "$image" sh "$work/inside.sh" "$work/plain" "$start" "$work/driver.py" \
    >"$log" 2>&1 &
done
wait

status=0
for image in "${images[@]}"; do
  log=$work/$(tr -c 'a-zA-Z0-9.\n' '_' <<<"$image").log
  echo
  echo "== $image"
  grep '^INFO' "$log" | sed 's/^INFO /   /' || true
  if ! grep -q '^RESULT' "$log"; then
    echo "   FAIL: nothing ran; see $log"
    status=1
    continue
  fi
  grep '^RESULT' "$log" | sed 's/^RESULT /   /'
  grep -q '^RESULT \(WARN\|FAIL\)' "$log" && status=1
done
exit $status
