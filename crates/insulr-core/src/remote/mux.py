# Runs a program on the machine a connection reaches and carries its sockets
# over this script's own input and output (see remote.rs). Arguments: a
# directory, the names of the sockets to listen on in it, separated by commas,
# then the program and its arguments.
import os, select, signal, socket, struct, subprocess, sys, time

d, names, command = sys.argv[1], sys.argv[2].split(","), sys.argv[3:]
HIGH = 4 << 20


def frame(kind, channel, data=b""):
    return struct.pack(">cII", kind, channel, len(data)) + data


listeners = {}
for index, name in enumerate(names):
    listener = socket.socket(socket.AF_UNIX)
    listener.bind(os.path.join(d, name))
    listener.listen(16)
    listener.setblocking(False)
    listeners[listener.fileno()] = (listener, index)

child = subprocess.Popen(
    command, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True
)
pipes = {child.stdout.fileno(): b"o", child.stderr.fileno(): b"e"}
os.write(1, b"insulr:mux\n")
os.set_blocking(0, False)
os.set_blocking(1, False)

out = bytearray()
taken = bytearray()
channels = {}
ends = {}
last = 0
status = None
drained = None
stopping = None
# A connection couldn't be accepted, as when no more files can be opened. It
# waits, so the listeners are left out of the next select, which would return
# for it at once.
resting = False


def stop(*_):
    global stopping
    if stopping is None:
        stopping = time.time()
        end(signal.SIGTERM)


def end(sig):
    try:
        os.killpg(child.pid, sig)
    except OSError:
        pass


def close(channel, tell):
    global out
    sock, _ = channels.pop(channel)
    ends.pop(sock.fileno(), None)
    sock.close()
    if tell:
        out += frame(b"C", channel)


for sig in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
    signal.signal(sig, stop)

while True:
    if status is None:
        code = child.poll()
        if code is not None:
            status = code if code >= 0 else 128 - code
            drained = time.time() + 0.5
    if status is not None and (not pipes or time.time() > drained):
        break
    if stopping is not None and time.time() - stopping > 3:
        end(signal.SIGKILL)
    full = any(len(waiting) > HIGH for _, waiting in channels.values())
    reads = [] if stopping is not None or full else [0]
    if len(out) < HIGH:
        reads += ([] if resting else list(listeners)) + list(pipes) + list(ends)
    resting = False
    writes = ([1] if out else []) + [sock.fileno() for sock, waiting in channels.values() if waiting]
    try:
        readable, writable, _ = select.select(reads, writes, [], 0.2)
    except InterruptedError:
        continue
    for fd in readable:
        if fd == 0:
            try:
                data = os.read(0, 65536)
            except BlockingIOError:
                continue
            except OSError:
                data = b""
            if not data:
                stop()
                continue
            taken += data
            while len(taken) >= 9:
                kind, channel, size = struct.unpack(">cII", taken[:9])
                if len(taken) < 9 + size:
                    break
                data = bytes(taken[9 : 9 + size])
                del taken[: 9 + size]
                if channel not in channels:
                    continue
                if kind == b"D":
                    channels[channel][1].extend(data)
                elif kind == b"C":
                    close(channel, False)
        elif fd in listeners:
            listener, index = listeners[fd]
            try:
                sock, _ = listener.accept()
            except OSError:
                resting = True
                continue
            sock.setblocking(False)
            last += 1
            channels[last] = (sock, bytearray())
            ends[sock.fileno()] = last
            out += frame(b"O", last, bytes([index]))
        elif fd in pipes:
            data = os.read(fd, 65536)
            if data:
                out += frame(pipes[fd], 0, data)
            else:
                del pipes[fd]
        elif fd in ends:
            channel = ends[fd]
            try:
                data = channels[channel][0].recv(65536)
            except BlockingIOError:
                continue
            except OSError:
                data = b""
            if data:
                out += frame(b"D", channel, data)
            else:
                close(channel, True)
    for fd in writable:
        try:
            if fd == 1:
                del out[: os.write(1, out[:65536])]
            elif fd in ends:
                waiting = channels[ends[fd]][1]
                del waiting[: channels[ends[fd]][0].send(waiting[:65536])]
        except BlockingIOError:
            pass
        except OSError:
            if fd == 1:
                stop()
                out.clear()
            elif fd in ends:
                close(ends[fd], True)

out += frame(b"X", 0, struct.pack(">I", status))
os.set_blocking(1, True)
try:
    while out:
        del out[: os.write(1, out[:65536])]
except OSError:
    pass
end(signal.SIGTERM)
subprocess.call(["rm", "-rf", d])
sys.exit(status)
