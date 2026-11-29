"""Forward opaque small frames, excluding each connection's opening and ATTACH."""

import socket
import sys
import threading
from pathlib import Path

fault_lock = threading.Lock()
fault = Path(sys.argv[3])
calls = 0


def exact(source, length):
    result = b""
    while len(result) < length:
        part = source.recv(length - len(result))
        if not part:
            raise EOFError
        result += part
    return result


def relay(source, target, dropped, counted=False):
    global calls
    try:
        segment = 0
        while True:
            prefix = exact(source, 2)
            payload = exact(source, int.from_bytes(prefix, "big"))
            if counted and segment >= 2:
                with fault_lock:
                    calls += 1
                    if fault.exists():
                        remaining = int(fault.read_text()) - 1
                        if remaining == 0:
                            fault.unlink()
                            dropped.set()
                        else:
                            fault.write_text(str(remaining))
            elif not counted and dropped.is_set():
                # Drain the reply to prove the board processed this request,
                # then close without delivering its receipt to the client.
                break
            segment += 1
            target.sendall(prefix + payload)
    except (EOFError, OSError):
        pass
    finally:
        for stream in (source, target):
            try:
                stream.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass


def control():
    for command in sys.stdin:
        if command.strip() == "count":
            with fault_lock:
                print(calls, flush=True)


listener = socket.socket(socket.AF_UNIX)
listener.bind(sys.argv[1])
listener.listen()
print("ready", flush=True)
threading.Thread(target=control, daemon=True).start()
while True:
    client, _ = listener.accept()
    server = socket.socket(socket.AF_UNIX)
    server.connect(sys.argv[2])
    dropped = threading.Event()
    threading.Thread(target=relay, args=(client, server, dropped, True), daemon=True).start()
    threading.Thread(target=relay, args=(server, client, dropped), daemon=True).start()
