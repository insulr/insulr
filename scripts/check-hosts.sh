#!/usr/bin/env bash
# Tries `insulr host` and `insulr terminal attach --host` against machines
# in containers, each with sshd and a user `dev` who logs in with a key.
# From a home, runtime directory and ssh configuration of its own (never
# ~/.ssh), it installs Insulr on a machine, links to it, and checks a far
# shell: its environment, detaching and attaching again with the screen
# back, what runs in it, more terminals at once than sshd's MaxSessions,
# the ssh agent across links, a link cut and a machine that stops
# answering with the shell's state intact, what a pane is told when the
# link can't be made, disconnecting, and attach making the link itself,
# quietly in a pane.
# A second machine, older than this one, has no insulr and can't run the
# programs built here, and what `insulr host` says of that is checked too,
# with a connection's pane offering to install it there. Where the
# x86_64-unknown-linux-musl Rust target is installed, it builds the static
# programs too, which `insulr host install` sends to that machine instead.
#
# It needs podman or docker, ssh, ssh-agent, python3 and the network, and
# builds insulr and insulrd (debug). It takes about three minutes, most of
# it waiting for ssh to notice a machine that stopped answering.
#
#   scripts/check-hosts.sh             every case below
#   scripts/check-hosts.sh --systemd   and a machine with systemd as PID 1,
#                                      for the service and lingering
#   scripts/check-hosts.sh --rebuild   builds the images again first
#
# The systemd machine's container gets CAP_SYS_ADMIN, which systemd needs
# to mount its cgroups: in a cgroup namespace of its own it sees only its
# own part of them. Leave it out where that's more than you allow.
#
# Each case says ok or FAIL, and it exits with 1 when any fails. The logs
# stay in the directory it prints. The images (insulr-hosttest-check-*)
# stay for the next run, and the containers go.
set -euo pipefail
cd "$(dirname "$0")/.."

systemd=false rebuild=false
for arg in "$@"; do
  case $arg in
  --systemd) systemd=true ;;
  --rebuild) rebuild=true ;;
  *) echo "check-hosts: unknown option $arg" >&2; exit 2 ;;
  esac
done

engine=${CONTAINER_ENGINE:-$(command -v podman || command -v docker || true)}
if [[ -z $engine ]]; then
  echo "check-hosts: needs podman or docker" >&2
  exit 2
fi
real_ssh=$(command -v ssh) || { echo "check-hosts: needs ssh" >&2; exit 2; }

cargo build -q -p insulr -p insulrd
bin=$PWD/target/debug
static=false
if [[ -d $(rustc --print sysroot)/lib/rustlib/x86_64-unknown-linux-musl ]]; then
  make -s hosts PROFILE=dev HOST_MACHINES=x86_64 CARGOFLAGS="--locked -q" >/dev/null
  static=true
fi
# Short, for the sockets' paths.
work=$(mktemp -d "${TMPDIR:-/tmp}/insulr-check-hosts.XXXXXX")
suffix=$(tr 'A-Z' 'a-z' <<<"${work##*.}")
logs=$work/logs
mkdir -p "$logs" "$work/images" "$work/home" "$work/cfg" "$work/data" "$work/state" "$work/bin" "$work/ssh"
mkdir -m 700 "$work/rt"
chmod 700 "$work/ssh"
echo "Checking insulr host with $(basename "$engine"); logs in $work"

# The machines. The older one has a C library older than this machine's
# programs need, where this machine's is new enough.
cat > "$work/images/Dockerfile.arch" <<'EOF'
FROM docker.io/library/archlinux:latest
RUN pacman -Syu --noconfirm --needed openssh procps-ng && pacman -Scc --noconfirm
COPY setup.sh /setup.sh
RUN sh /setup.sh && rm /setup.sh
EXPOSE 22
CMD ["/usr/sbin/sshd", "-D", "-e"]
EOF
cat > "$work/images/Dockerfile.old" <<'EOF'
FROM docker.io/library/almalinux:8
RUN dnf -y -q install openssh-server procps-ng && dnf clean all
COPY setup.sh /setup.sh
RUN sh /setup.sh && rm /setup.sh
EXPOSE 22
CMD ["/usr/sbin/sshd", "-D", "-e"]
EOF
cat > "$work/images/Dockerfile.systemd" <<'EOF'
FROM insulr-hosttest-check-arch
COPY boot.sh /boot.sh
RUN chmod +x /boot.sh && printf 'UsePAM yes\n' > /etc/ssh/sshd_config.d/20-pam.conf && systemctl enable sshd \
 && systemd-machine-id-setup \
 && systemctl mask systemd-firstboot.service systemd-homed.service systemd-networkd.service systemd-resolved.service systemd-userdbd.socket
STOPSIGNAL SIGRTMIN+3
CMD ["/boot.sh"]
EOF
cat > "$work/images/setup.sh" <<'EOF'
set -e
mkdir -p /run/sshd /etc/ssh/sshd_config.d
ssh-keygen -A >/dev/null
useradd -m -s /bin/bash dev
install -d -m 700 -o dev -g dev /home/dev/.ssh
grep -q '^Include /etc/ssh/sshd_config.d' /etc/ssh/sshd_config ||
  sed -i '1i Include /etc/ssh/sshd_config.d/*.conf' /etc/ssh/sshd_config
conf=/etc/ssh/sshd_config.d/10-check-hosts.conf
printf '%s\n' 'PasswordAuthentication no' 'AllowAgentForwarding yes' 'MaxSessions 10' 'PerSourcePenalties no' > "$conf"
# An sshd from before it kept count of each address's failures.
/usr/sbin/sshd -t 2>/dev/null || sed -i '/PerSourcePenalties/d' "$conf"
/usr/sbin/sshd -t
EOF
cat > "$work/images/boot.sh" <<'EOF'
#!/bin/sh
# In a cgroup namespace of the container's own, a cgroup2 mounted here
# shows only the container's cgroup, which systemd can then manage.
umount /sys/fs/cgroup && mount -t cgroup2 -o nsdelegate cgroup2 /sys/fs/cgroup || exit 1
exec /usr/lib/systemd/systemd
EOF
images=(arch old)
$systemd && images+=(systemd)
for image in "${images[@]}"; do
  if $rebuild || ! "$engine" image inspect "insulr-hosttest-check-$image" >/dev/null 2>&1; then
    echo "Building insulr-hosttest-check-$image"
    "$engine" build -q -t "insulr-hosttest-check-$image" -f "$work/images/Dockerfile.$image" "$work/images" \
      >"$logs/build-$image.log" 2>&1 || { echo "check-hosts: building it failed; see $logs/build-$image.log" >&2; exit 2; }
  fi
done

ssh-keygen -q -t ed25519 -N '' -C insulr-check-hosts -f "$work/ssh/key"
ssh-keygen -q -t ed25519 -N '' -C insulr-check-hosts-agent -f "$work/ssh/agent-key"
printf '#!/bin/sh\nexec %s -F %s/ssh/config "$@"\n' "$real_ssh" "$work" > "$work/bin/ssh"
chmod +x "$work/bin/ssh"
mkdir -p "$work/cfg/insulr"
printf 'secret_store = "file"\n' > "$work/cfg/insulr/config.toml"

started=() agent_pid=
# What's left of a run goes, whatever happened: the links, the agent, the
# containers, and what else runs with this run's runtime directory.
cleanup() {
  set +e
  for ctl in "$work"/rt/insulr/hosts/*/ctl; do
    [[ -S $ctl ]] && "$work/bin/ssh" -o ControlPath="$ctl" -O exit x >/dev/null 2>&1
  done
  [[ -n $agent_pid ]] && kill "$agent_pid" 2>/dev/null
  for container in "${started[@]}"; do
    "$engine" unpause "$container" >/dev/null 2>&1
    "$engine" rm -f "$container" >/dev/null 2>&1
  done
  local rt=$work/rt p
  [[ -n $work && -d $rt ]] || return 0
  for p in /proc/[0-9]*; do
    grep -qzx "XDG_RUNTIME_DIR=$rt" "$p/environ" 2>/dev/null && kill "${p#/proc/}" 2>/dev/null
  done
}
trap cleanup EXIT

ssh-agent -D -a "$work/agent.sock" >"$logs/agent.log" 2>&1 &
agent_pid=$!
for _ in $(seq 50); do [[ -S $work/agent.sock ]] && break; sleep 0.1; done
SSH_AUTH_SOCK=$work/agent.sock ssh-add -q "$work/ssh/agent-key"

# start IMAGE [ARGS...]: a container of insulr-hosttest-check-IMAGE on a
# port of loopback, which the key logs in to as dev. Its name is in
# $name, and the port in $port.
start() {
  local image=insulr-hosttest-check-$1
  name=insulr-hosttest-check-$suffix-$1
  shift
  "$engine" run -d --name "$name" -p 127.0.0.1::22 "$@" "$image" >/dev/null
  started+=("$name")
  "$engine" port "$name" 22/tcp >"$work/port" 2>&1
  port=$(sed -n '1s/.*://p' "$work/port")
  for _ in $(seq 100); do
    "$engine" exec "$name" test -d /home/dev/.ssh 2>/dev/null && break
    sleep 0.2
  done
  "$engine" exec -i "$name" sh -c 'cat > /home/dev/.ssh/authorized_keys && chown dev /home/dev/.ssh/authorized_keys && chmod 600 /home/dev/.ssh/authorized_keys' \
    <"$work/ssh/key.pub"
}

start arch
arch=$name arch_port=$port
start old
old=$name old_port=$port
sd= sd_port=
if $systemd; then
  start systemd -t --cap-add SYS_ADMIN --cgroupns=private --tmpfs /run --tmpfs /run/lock --tmpfs /tmp
  sd=$name sd_port=$port
fi
{
  printf 'Host check\n  HostName 127.0.0.1\n  Port %s\n  ForwardAgent yes\n' "$arch_port"
  printf 'Host old\n  HostName 127.0.0.1\n  Port %s\n' "$old_port"
  [[ -n $sd_port ]] && printf 'Host sd\n  HostName 127.0.0.1\n  Port %s\n' "$sd_port"
  printf 'Host *\n  User dev\n  IdentityFile %s/ssh/key\n  IdentitiesOnly yes\n' "$work"
  printf '  UserKnownHostsFile %s/ssh/known_hosts\n  StrictHostKeyChecking accept-new\n' "$work"
  printf '  ControlMaster no\n  ControlPath none\n  LogLevel ERROR\n'
} > "$work/ssh/config"
for host in check old ${sd:+sd}; do
  for _ in $(seq 60); do
    "$work/bin/ssh" -o BatchMode=yes "$host" true >/dev/null 2>&1 && break
    sleep 0.5
  done
done

scratch=(
  HOME="$work/home" XDG_RUNTIME_DIR="$work/rt" XDG_CONFIG_HOME="$work/cfg" XDG_DATA_HOME="$work/data"
  XDG_STATE_HOME="$work/state" PATH="$work/bin:/usr/bin:/bin" TERM=xterm-256color LANG=C.UTF-8
  SSH_AUTH_SOCK="$work/agent.sock"
)
# i LOG [VAR=VALUE...] ARGS...: insulr in the scratch environment, with
# what it prints in LOG; its exit status in $rc.
i() {
  local log=$logs/$1.log
  shift
  local env=()
  while [[ $# -gt 0 && $1 == *=* && $1 != -* ]]; do env+=("$1"); shift; done
  rc=0
  env -i "${scratch[@]}" "${env[@]}" "$bin/insulr" "$@" >"$log" 2>&1 </dev/null || rc=$?
}
said() { grep -q -- "$2" "$logs/$1.log"; }
results=$work/results
result() { printf 'RESULT %s %s: %s\n' "$1" "$2" "${3-}" >>"$results"; }
# check NAME DETAIL CONDITION...: ok when CONDITION succeeds.
check() {
  local name=$1 detail=$2
  shift 2
  if "$@"; then result ok "$name" "$detail"; else result FAIL "$name" "$detail; see the logs"; fi
}
far() { "$engine" exec -u dev "$arch" sh -c "$1"; }

cat > "$work/driver.py" <<'PY'
# The cases that need a terminal: insulr runs in a pseudoterminal, and
# what's typed and shown is checked. Each prints one RESULT line.
import json, os, pty, re, select, signal, socket, struct, fcntl, subprocess, sys, termios, time

INSULR, ENGINE, CONTAINER, WORK = (os.environ.pop(name) for name in ("CHECK_INSULR", "CHECK_ENGINE", "CHECK_CONTAINER", "CHECK_WORK"))
HOST = "check"
PROMPT = r"\$ "
STATIC = os.environ.pop("CHECK_STATIC") == "true"


class Session:
    def __init__(self, *args, env=None):
        self.out = bytearray()
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            os.chdir("/")
            os.execve(INSULR, [INSULR] + list(args), dict(os.environ, **(env or {})))
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0))

    def read(self, seconds):
        end = time.time() + seconds
        while time.time() < end:
            ready, _, _ = select.select([self.fd], [], [], 0.05)
            if ready:
                try:
                    data = os.read(self.fd, 65536)
                except OSError:
                    return
                if not data:
                    return
                self.out.extend(data)

    def expect(self, pattern, seconds=15, since=0):
        end = time.time() + seconds
        while time.time() < end:
            found = re.search(pattern.encode(), bytes(self.out[since:]))
            if found:
                return found
            self.read(0.1)
        return None

    def mark(self):
        return len(self.out)

    def send(self, text):
        os.write(self.fd, text.encode())

    # Runs `line` and gives what matched `pattern` in what followed, which
    # is written so that the line's own echo doesn't match it.
    def run(self, line, pattern, seconds=15):
        since = self.mark()
        self.send(line + "\r")
        found = self.expect(pattern, seconds, since)
        self.expect(PROMPT, 5, found.end() + since if found else since)
        return found

    # ~. at the start of a line.
    def detach(self):
        self.send("\r")
        self.read(0.5)
        self.send("~.")
        return self.ended(10)

    def ended(self, seconds=10):
        end = time.time() + seconds
        while time.time() < end:
            self.read(0.1)
            pid, status = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                return os.waitstatus_to_exitcode(status)
        return None

    def text(self, since=0):
        return bytes(self.out[since:]).decode(errors="replace")


def attach(id, *more, env=None):
    return Session("terminal", "attach", id, "--host", HOST, *more, env=env)


def result(ok, name, detail):
    print("RESULT %s %s: %s" % ("ok" if ok else "FAIL", name, detail), flush=True)


def log(name, session):
    with open(os.path.join(WORK, "logs", name + ".log"), "w") as out:
        out.write(session.text())


def socket_path():
    with open(os.path.join(WORK, "logs", "py-list.log"), "w") as out:
        subprocess.run([INSULR, "host", "list", "--json"], stdout=out, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
    with open(os.path.join(WORK, "logs", "py-list.log")) as said:
        return next(h["socket"] for h in json.load(said) if h["name"] == HOST)


def ask(request):
    c = socket.socket(socket.AF_UNIX)
    c.connect(socket_path())
    c.sendall((json.dumps(request) + "\n").encode())
    line = c.makefile().readline()
    c.close()
    return json.loads(line)


def cut():
    ctl = os.path.join(os.environ["XDG_RUNTIME_DIR"], "insulr", "hosts", HOST, "ctl")
    subprocess.run(["ssh", "-o", "ControlPath=" + ctl, "-O", "exit", HOST], capture_output=True)


def logins(on):
    keys = ["/home/dev/.ssh/authorized_keys", "/home/dev/.ssh/off"]
    subprocess.run([ENGINE, "exec", "-u", "dev", CONTAINER, "mv"] + (keys[::-1] if on else keys), check=True)


def environment():
    # The machine has C.utf8, and no xx_XX.
    s = attach("t1", env={"INSULR_PANE": "p7", "LC_TIME": "C.UTF-8", "LC_MONETARY": "xx_XX.UTF-8"})
    found = s.expect(PROMPT, 30) and s.run(
        'echo "E-$((6*7)) home=$HOME id=$INSULR_TERMINAL pane=$INSULR_PANE lc=$LC_TIME money=${LC_MONETARY-none} term=$TERM dir=$(pwd) agent=$SSH_AUTH_SOCK path=$PATH"',
        r"E-42 [^\r]*")
    seen = found.group(0).decode() if found else ""
    wanted = ["home=/home/dev ", "id=t1 ", "pane=p7 ", "lc=C.UTF-8 ", "money=none ", "term=xterm-256color ", "dir=/home/dev "]
    missing = [w.strip() for w in wanted if w not in seen]
    if WORK in seen:
        missing.append("nothing of this machine's own")
    if "agent=/tmp/insulr-" not in seen and "agent=/run/user/" not in seen:
        missing.append("insulrd's agent socket")
    status = s.detach()
    log("py-environment", s)
    result(found and not missing and status == 0, "far attach and its environment",
           "a login there: " + seen[5:] if found and not missing else "missing %s; %s" % (missing, seen or "no shell"))


def reattach():
    s = attach("t1")
    s.expect(PROMPT, 30)
    s.run("cd /usr/share; kept=yes; echo M-$((40+2))-marker", r"M-42-marker")
    first = s.detach()
    s = attach("t1")
    back = s.expect("M-42-marker", 15)
    state = s.run('echo "S-$((1+1)) kept=$kept dir=$(pwd)"', r"S-2 kept=yes dir=/usr/share")
    second = s.detach()
    log("py-reattach", s)
    result(first == 0 and back and state and second == 0, "detach and reattach",
           "~. exits with %s, the screen comes back, the shell kept its variable and directory" % first)


def process():
    s = attach("t1")
    s.expect(PROMPT, 30)
    s.send("cd /etc && sleep 600\r")
    time.sleep(1)
    busy = ask({"op": "process", "id": "t1"})
    s.send("\x03")
    s.expect(PROMPT, 5)
    s.run("cd /usr/share; echo P-$((3*3))", r"P-9")
    idle = ask({"op": "process", "id": "t1"})
    none = ask({"op": "process", "id": "nothing"})
    s.detach()
    fg = busy.get("foreground") or {}
    ok = (busy.get("busy") is True and fg.get("argv") == ["sleep", "600"] and fg.get("cwd") == "/etc"
          and idle.get("busy") is False and idle.get("cwd") == "/usr/share" and none.get("code") == "not_found")
    result(ok, "Process through the link", "busy with %s in %s, then idle in %s" % (fg.get("argv"), fg.get("cwd"), idle.get("cwd"))
           if ok else "busy %s, idle %s, none %s" % (busy, idle, none))


def many():
    sessions = [attach("m%d" % n) for n in range(12)]
    answered = sum(1 for n, s in enumerate(sessions) if s.expect(PROMPT, 30) and s.run("echo N-$((%d+100))" % n, r"N-%d\r" % (n + 100)))
    for s in sessions:
        s.send("exit\r")
    statuses = [s.ended(15) for s in sessions]
    log("py-many", sessions[-1])
    result(answered == 12 and statuses == [0] * 12, "twelve terminals at once on one link",
           "%d of 12 answered, exit statuses %s (sshd allows 10 sessions)" % (answered, sorted(set(statuses), key=str)))


def agent():
    s = attach("t1")
    s.expect(PROMPT, 30)
    found = s.run("ssh-add -l >/dev/null 2>&1; echo A-$?-done", r"A-(\d+)-done")
    s.detach()
    print("AGENT %s" % (found.group(1).decode() if found else "none"), flush=True)


def dropped():
    s = attach("t1")
    s.expect(PROMPT, 30)
    s.run("dropped=survives; echo D-$((2+2))", r"D-4")
    since = s.mark()
    cut()
    said = s.expect(r"link to check dropped", 10, since)
    back = s.expect(PROMPT, 30, since)
    state = s.run('echo "D-$((2+3)) $dropped"', r"D-5 survives")
    s.detach()
    log("py-dropped", s)
    result(said and back and state, "a link cut under an attach", "relinked once, the shell kept its state")


def paused():
    s = attach("t1")
    s.expect(PROMPT, 30)
    s.run("paused=survives; echo Q-$((5+5))", r"Q-10")
    since = s.mark()
    start = time.time()
    subprocess.run([ENGINE, "pause", CONTAINER], check=True, capture_output=True)
    try:
        said = s.expect(r"link to check dropped", 90, since)
        noticed = time.time() - start
        waits = s.expect(r"Press Enter to link again", 60, since)
        waited = time.time() - start
    finally:
        subprocess.run([ENGINE, "unpause", CONTAINER], check=True, capture_output=True)
    time.sleep(1)
    since = s.mark()
    s.send("\r")
    back = s.expect(PROMPT, 30, since)
    state = s.run('echo "Q-$((5+6)) $paused"', r"Q-11 survives")
    s.detach()
    log("py-paused", s)
    result(said and waits and back and state, "a machine that stops answering",
           "noticed after %d s, gave up linking after %d s, Enter linked again and the shell kept its state" % (noticed, waited)
           if said and waits else "dropped %s, waited %s" % (bool(said), bool(waits)))


def failed_in_pane():
    s = attach("t1", "--in-pane")
    s.expect(PROMPT, 30)
    logins(False)
    try:
        since = s.mark()
        cut()
        status = s.ended(60)
    finally:
        logins(True)
    said = re.search(r"\[No link to check: [^\]]*Permission denied", s.text(since))
    log("py-pane", s)
    result(status == 255 and said, "relink fails in a pane", "one line, then exit status %s" % status)


def failed_in_connection():
    choice = os.path.join(os.environ["XDG_RUNTIME_DIR"], "insulr", "choices", "t1")
    s = attach("t1", "--in-pane", "--connection", "devbox")
    s.expect(PROMPT, 30)
    logins(False)
    try:
        since = s.mark()
        cut()
        holds = s.expect(r"devbox lost its link to check\. Press Enter to connect again, or Escape to pick another", 60, since)
    finally:
        logins(True)
    s.send("\r")
    status = s.ended(10)
    chose = open(choice).read() if os.path.exists(choice) else None
    log("py-connection", s)
    result(holds and status == 0 and chose == "again", "relink fails in a connection pane",
           "holds, and Enter writes %r for the pane, exit status %s" % (chose, status))


def install_in_pane():
    global HOST
    HOST = "old"
    choice = os.path.join(os.environ["XDG_RUNTIME_DIR"], "insulr", "choices", "o1")
    s = attach("o1", "--in-pane", "--connection", "old")
    offered = s.expect(r"old has no Insulr, which keeps the shell there when the connection drops\. "
                       r"Press Enter to install it there, or Escape to pick another connection", 60)
    since = s.mark()
    s.send("\r")
    if STATIC:
        status = s.ended(120)
        chose = open(choice).read() if os.path.exists(choice) else None
        done = s.expect(r"Installed\. insulr host connect old links to it", 1, since) and status == 0 and chose == "again"
        detail = "offered, Enter installed it and wrote %r for the pane, exit status %s" % (chose, status)
    else:
        done = s.expect(r"Installing Insulr on old failed\. Press Enter to connect again, or Escape to pick another", 120, since)
        detail = "offered, and Enter said why installing failed"
        s.send("\x1b")
        s.ended(10)
    log("py-install-in-pane", s)
    result(offered and done, "install from a connection pane", detail)


def links_first():
    s = attach("t1")
    linked = s.expect(r"Linked to check", 60)
    back = s.expect(PROMPT, 30)
    state = s.run('echo "L-$((7+7)) $dropped"', r"L-14 survives")
    s.detach()
    log("py-links-first", s)
    result(linked and back and state, "attach makes the link itself", "the link was down; the shell there kept its state")


def links_quietly():
    cut()
    s = attach("t1", "--in-pane")
    back = s.expect(PROMPT, 60)
    before = bytes(s.out[: back.start()] if back else s.out).decode(errors="replace")
    noisy = [w for w in ("Connecting to", "Starting insulr", "Forwarding", "Linked to", "ssh agent") if w in before]
    state = back and s.run('echo "Z-$((9+9)) $dropped"', r"Z-18 survives")
    os.kill(s.pid, signal.SIGHUP)
    s.ended(10)
    log("py-links-quietly", s)
    result(back and state and not noisy, "a pane makes the link quietly",
           "the link was down; nothing showed before the shell" if not noisy else "it said %s" % noisy)


def systemd():
    global HOST
    HOST = "sd"
    s = attach("s1")
    found = s.expect(PROMPT, 30) and s.run('echo "Y-$((8*8)) $XDG_RUNTIME_DIR $(systemctl --user is-active insulrd.service)"', r"Y-64 \S+ \S+")
    s.detach()
    log("py-systemd", s)
    seen = found.group(0).decode() if found else ""
    result(seen.endswith(" active") and "/run/user/" in seen, "systemd: a shell kept by the service", seen[5:] or "no shell")


{"environment": environment, "reattach": reattach, "process": process, "many": many, "agent": agent,
 "dropped": dropped, "paused": paused, "failed-in-pane": failed_in_pane, "failed-in-connection": failed_in_connection,
 "links-first": links_first, "links-quietly": links_quietly, "install-in-pane": install_in_pane, "systemd": systemd}[sys.argv[1]]()
PY

# py CASE [CONTAINER]: a case of the driver's, in the scratch environment.
py() {
  env -i "${scratch[@]}" CHECK_INSULR="$bin/insulr" CHECK_ENGINE="$engine" CHECK_CONTAINER="${2:-$arch}" \
    CHECK_WORK="$work" CHECK_STATIC="$static" python3 "$work/driver.py" "$1" >"$logs/py-$1.out" 2>&1 </dev/null || true
  grep '^RESULT' "$logs/py-$1.out" >>"$results" || result FAIL "$1" "the driver failed; see $logs/py-$1.out"
}

# agent LOG: what `ssh-add -l` exits with in the kept shell t1 now.
agent() {
  env -i "${scratch[@]}" CHECK_INSULR="$bin/insulr" CHECK_ENGINE="$engine" CHECK_CONTAINER="$arch" \
    CHECK_WORK="$work" CHECK_STATIC="$static" python3 "$work/driver.py" agent >"$logs/py-$1.out" 2>&1 </dev/null || true
  sed -n 's/^AGENT //p' "$logs/py-$1.out"
}

echo "Running the cases"
i connect-none host connect check
check "no insulr there" "says so, and names insulr host install" \
  eval '[[ $rc == 1 ]] && said connect-none "check has no insulr; .insulr host install check. puts it there"'

i install host install check
check "install" "$(grep -m1 'runs there$' "$logs/install.log" || echo 'no version')" \
  eval '[[ $rc == 0 ]] && said install "^Installed\." && far "test -x ~/.local/bin/insulr && test -x ~/.local/bin/insulrd"'

i connect host connect check
check "connect" "$(grep -m1 '^Linked to' "$logs/connect.log" || echo 'not linked')" \
  eval '[[ $rc == 0 ]] && said connect "^Linked to check" && said connect "ssh agent reaches the terminals"'

i connect-again host connect check
check "connect again" "says it's linked already" eval '[[ $rc == 0 ]] && said connect-again "is linked already"'

i list host list --json
check "list" "$(tr -d '\n' <"$logs/list.log" | cut -c1-90)" \
  eval '[[ $rc == 0 ]] && said list "\"name\":\"check\"" && said list "\"link\":\"up\""'

i list-far terminal list --host check
listed=$rc
i version INSULR_HOST=check --version
i refused daemon start --host check
refused=$rc
i refused-shell workspace shell x --host check
check "--host and INSULR_HOST" "reach the far insulrd; daemon and workspace shell say they're this machine's" \
  eval '[[ $listed == 0 && $refused == 1 && $rc == 1 ]] && said version "^insulrd 0" && said refused "insulr daemon is about the insulrd of this machine" && said refused-shell "starts a shell on this machine"'

py environment
py reattach
py process
py many

agent_linked=$(agent agent-linked)
i disconnect-agent host disconnect check
i connect-no-agent SSH_AUTH_SOCK= host connect check
agent_none=$(agent agent-none)
i disconnect-agent2 host disconnect check
i connect-agent host connect check
agent_back=$(agent agent-back)
check "ssh agent across links" "ssh-add -l in a kept shell: $agent_linked, then $agent_none with a login that had none, then $agent_back" \
  eval '[[ $agent_linked == 0 && $agent_none == 2 && $agent_back == 0 ]] && said connect-no-agent "No ssh agent came with the login"'

py dropped
py paused
py failed-in-pane
py failed-in-connection

# The link is down since the last relink failed.
i reconnect host connect check
i terminals-before terminal list --host check --json
shell_pid=$(python3 -c 'import json,sys; print(next(t["pid"] for t in json.load(open(sys.argv[1])) if t["id"] == "t1"))' "$logs/terminals-before.log" 2>/dev/null || echo none)
i disconnect host disconnect check
i list-down host list --json
i list-far-down terminal list --host check
check "disconnect" "the far shell (pid $shell_pid) runs on; --host says to connect" \
  eval 'said disconnect "Disconnected from check. Its terminals keep running." && said list-down "\"link\":\"down\"" && said list-far-down "insulr host connect check" && far "kill -0 $shell_pid"'

py links-first
py links-quietly

i connect-old host connect old
check "no insulr on an older machine" "says so, and names insulr host install" \
  eval '[[ $rc == 1 ]] && said connect-old "old has no insulr; .insulr host install old. puts it there"'
# What a weak symbol needs is used only where it's there.
need=$(objdump -T "$bin/insulr" 2>/dev/null | grep -v '^[0-9a-f]* *w ' | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -n 1 || true)
have=$("$engine" exec "$old" sh -c 'ldd --version | head -n 1' | grep -o '[0-9]*\.[0-9]*$' || true)
py install-in-pane "$old"
i install-old host install old
if [[ -n $need && $(printf '%s\n' "${need#GLIBC_}" "$have" | sort -V | tail -n 1) != "$have" ]] && $static; then
  check "install on an older machine" "these need glibc ${need#GLIBC_}, it has $have: the static programs went instead" \
    eval '[[ $rc == 0 ]] && said install-old "This machine.s programs don.t run there" && said install-old "Copying the static programs for x86_64" && said install-old "^Installed\."'
elif [[ -n $need && $(printf '%s\n' "${need#GLIBC_}" "$have" | sort -V | tail -n 1) != "$have" ]]; then
  check "install where they can't run" "these need glibc ${need#GLIBC_}, it has $have: refused, nothing changed there" \
    eval '[[ $rc == 1 ]] && said install-old "couldn.t put programs that run there on old" && said install-old "Nothing there was changed" && ! "$engine" exec -u dev "$old" test -e /home/dev/.local/bin/insulr'
else
  check "install on an older machine" "these need glibc ${need#GLIBC_}, it has $have, so they run there" \
    eval '[[ $rc == 0 ]] && said install-old "^Installed\."'
fi

if $systemd; then
  i install-sd host install sd
  check "systemd: install" "$(grep -m1 -o 'Lingering [^:(]*' "$logs/install-sd.log" || echo 'no lingering line')" \
    eval '[[ $rc == 0 ]] && said install-sd "systemd runs your services there" && said install-sd "Installed insulrd.service and insulrd.socket"'
  i connect-sd host connect sd
  check "systemd: connect" "$(grep -m1 '^Forwarding' "$logs/connect-sd.log" || echo 'not linked')" \
    eval '[[ $rc == 0 ]] && said connect-sd "/run/user/[0-9]*/insulr/daemon.sock"'
  py systemd "$sd"
fi

echo
status=0
while read -r _ verdict rest; do
  printf '%-5s %s\n' "$verdict" "$rest"
  [[ $verdict == ok ]] || status=1
done <"$results"
echo
echo "Logs: $logs"
exit $status
