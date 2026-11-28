"""Private HTTPS reconnect case for tui-paste-private.py."""

import asyncio
import codecs
from collections import deque
from contextlib import ExitStack, contextmanager
import json
import os
from pathlib import Path
import pty
import re
import select
import shlex
import signal
import shutil
import socket
import subprocess
import sys
import tempfile
import termios
import threading
import time
import uuid

from tui_https_fixture import rex_server, test_certificate, tls_relay


TARGET_FIELDS = ("host", "session", "window", "pane")
ROWS, COLS = 35, 160
OUTAGE = ("Disconnected", "Reconnecting")
PASTE_REFUSAL = "Wait for the shell to connect before pasting"


def forward_backend(backend_fd, trace_fd):
    """Run as the frontend's companion, forwarding an already supervised backend."""
    with socket.socket(fileno=backend_fd) as backend, os.fdopen(trace_fd, "wb") as trace:
        def forward_input():
            try:
                while data := os.read(sys.stdin.fileno(), 65536):
                    backend.sendall(data)
                backend.shutdown(socket.SHUT_WR)
            except OSError:
                pass

        threading.Thread(target=forward_input, daemon=True).start()
        with backend.makefile("rb") as output:
            for line in output:
                message = json.loads(line)
                if message["type"] == "state":
                    terminal = message.get("terminal") or {}
                    projection = {
                        "target": [message.get(field) for field in TARGET_FIELDS],
                        "epoch": message.get("epoch"),
                        "connected": message.get("connected"),
                        "status": message.get("status"),
                        "ready": terminal.get("connected") is True,
                        "terminal_status": terminal.get("status"),
                        "panes": [pane["id"] for pane in message.get("panes", [])],
                        "ready_panes": [pane["id"] for pane in message.get("panes", [])
                                        if (pane["terminal"] or {}).get("connected") is True],
                    }
                    trace.write(json.dumps(projection).encode() + b"\n")
                    trace.flush()
                sys.stdout.buffer.write(line)
                sys.stdout.buffer.flush()


def reap(process):
    if process.poll() is None:
        os.killpg(process.pid, signal.SIGTERM)
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait(timeout=3)


@contextmanager
def launch(frontend, root, env, profile):
    with ExitStack() as stack:
        master, slave = pty.openpty()
        stack.callback(os.close, master)
        stack.callback(os.close, slave)
        termios.tcsetwinsize(slave, (ROWS, COLS))
        original = termios.tcgetattr(slave)

        actual, bridge = socket.socketpair()
        trace_read, trace_write = os.pipe()
        stack.callback(os.close, trace_read)
        with actual, bridge, os.fdopen(trace_write, "wb") as trace:
            backend_log = stack.enter_context((root / "backend.log").open("wb"))
            # Match the environment the frontend gives its companion with default settings.
            backend = subprocess.Popen(
                [frontend.with_name("rex-qt-backend"), "--config", profile],
                cwd=root, env={**env, "REX_BACKEND_COLOR_ROLES": "1", "REX_BACKEND_ANSI_ROLES": "0"},
                stdin=actual, stdout=actual, stderr=backend_log, start_new_session=True,
            )
            stack.callback(reap, backend)
            wrapper = root / "observed-backend"
            command = shlex.join([sys.executable, str(Path(__file__).resolve()),
                                  str(bridge.fileno()), str(trace.fileno())])
            wrapper.write_text(f"#!/bin/sh\nexec {command}\n")
            wrapper.chmod(0o700)
            app = subprocess.Popen(
                [frontend, wrapper, profile],
                cwd=root, env=env, stdin=slave, stdout=slave, stderr=slave,
                pass_fds=(bridge.fileno(), trace.fileno()), start_new_session=True,
            )
            stack.callback(reap, app)
        terminal = Terminal(app, backend, master, trace_read)
        try:
            yield terminal, slave, original
        finally:
            if app.poll() is None:
                # Let the frontend reap its companion even when an assertion fails.
                terminal.key(b"\x1b[21~")
                try:
                    app.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    pass


class Footer:
    """Read the TUI's last two rows, including text split across cursor moves."""

    csi = re.compile(r"\[([0-?]*)(?:[ -/]*)([@-~])")

    def __init__(self):
        self.decoder = codecs.getincrementaldecoder("utf-8")(errors="replace")
        self.pending = ""
        self.row, self.column = 1, 1
        self.clear()

    def clear(self):
        self.lines = {row: [" "] * COLS for row in (ROWS - 1, ROWS)}

    def write(self, text):
        for char in text:
            if char == "\r":
                self.column = 1
            elif char == "\n":
                self.row += 1
            elif char.isprintable():
                if self.row in self.lines and self.column <= COLS:
                    self.lines[self.row][self.column - 1] = char
                self.column += 1

    def feed(self, data):
        plain, *escapes = (self.pending + self.decoder.decode(data)).split("\x1b")
        self.pending = ""
        self.write(plain)
        for i, fragment in enumerate(escapes):
            match = self.csi.match(fragment)
            if match is None:
                if i == len(escapes) - 1 and (not fragment or fragment.startswith("[")):
                    self.pending = "\x1b" + fragment
                continue
            args, verb = match.groups()
            if verb == "H":
                row, _, column = args.partition(";")
                self.row, self.column = int(row or 1), int(column or 1)
            elif verb == "J" and args == "2":
                self.clear()
            self.write(fragment[match.end():])

    def contains(self, text):
        return any(text in "".join(row) for row in self.lines.values())


class Terminal:
    def __init__(self, app, backend, master, trace_read):
        self.app = app
        self.backend = backend
        self.master = master
        self.trace_read = trace_read
        self.output = b""
        self.footer = Footer()
        self.pending = b""
        self.state = {}
        self.expected = None
        self.divergence = None
        self.transitions = deque(maxlen=24)

    def pump(self):
        assert self.app.poll() is None, f"TUI exited {self.app.returncode}"
        assert self.backend.poll() is None, f"Backend exited {self.backend.returncode}"
        readers = select.select([self.master, self.trace_read], [], [], 0)[0]
        for fd in readers:
            data = os.read(fd, 65536)
            assert data, "Fixture lost the frontend or backend output pipe"
            if fd == self.master:
                self.output = (self.output + data)[-32768:]
                self.footer.feed(data)
                continue
            lines = (self.pending + data).split(b"\n")
            self.pending = lines.pop()
            for line in lines:
                self.state = json.loads(line)
                if not self.transitions or self.transitions[-1] != self.state:
                    self.transitions.append(self.state)
                if (self.expected is not None and self.state["target"] != self.expected
                        and self.divergence is None):
                    self.divergence = self.state

    async def wait(self, predicate, description, seconds=10):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            self.pump()
            if predicate():
                return self.state
            await asyncio.sleep(.02)
        raise AssertionError(f"Timed out waiting for {description}")

    async def observe(self, seconds):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            self.pump()
            await asyncio.sleep(.02)

    def key(self, data):
        os.write(self.master, data)

    def paste(self, text):
        self.key(b"\x1b[200~" + text.encode() + b"\x1b[201~")


def block_ids(layout):
    if "split" in layout:
        split = layout["split"]
        yield from block_ids(split["before"])
        yield from block_ids(split["after"])
    else:
        yield layout["block_id"]


def inventory(api):
    return {
        sid: {
            window["window_id"]: sorted(
                block for layer in window["layers"] for block in block_ids(layer["layout"])
            )
            for window in api("session.view", session_id=sid)["windows"]
        }
        for sid in (entry["session_id"] for entry in api("session.list")["sessions"])
    }


def tag_shells(api, panes):
    for sid, pane, name in panes:
        api("block.event", session_id=sid, block_id=pane,
            event={"type": "paste", "payload": {"text": f"export FOCUS_PANE={name}"}})
        api("block.event", session_id=sid, block_id=pane,
            event={"type": "key", "payload": {"key": "enter", "action": "press", "mods": ""}})


def command(marker, tag):
    # The acknowledgement is assembled by the shell. It cannot match the echoed command.
    return (f"""printf '%s %s\\n' {tag} "$FOCUS_PANE" >> {shlex.quote(str(marker))}; """
            f"""printf '\\n%s%s\\n' REX_ACK_ {tag}""")


def entries(marker):
    return marker.read_text().splitlines() if marker.exists() else []


async def reconnect(term, relay, api, root):
    def ready():
        return term.state.get("connected") is True and term.state["ready"]

    await term.wait(lambda: term.state.get("connected") is True
                    and b"F2 Create session" in term.output, "initial HTTPS connection")
    term.key(b"\x1bOQ")  # F2, create the first session.
    first = await term.wait(lambda: ready() and b"rex-reconnect-private>" in term.output,
                            "first session, ready terminal and fixture shell prompt")
    first_sid = first["target"][1]
    term.key(b"\x1bOQ")  # F2, create and select a second session.
    second = await term.wait(lambda: ready() and term.state["target"][1] != first_sid,
                             "selected second session and ready terminal")
    _, sid, first_tab, _ = second["target"]

    await term.observe(.1)
    term.key(b"\x1b[15~")  # F5, new tab.
    tab = await term.wait(lambda: ready() and term.state["target"][2] != first_tab,
                          "second tab and ready terminal")
    _, _, window, left = tab["target"]
    await term.observe(.1)
    term.key(b"\x1b[19~")  # F8, split right.
    split = await term.wait(lambda: ready() and len(term.state["ready_panes"]) == 2,
                            "both ready panes in the split tab")
    await term.observe(.1)
    first_pane, right = split["panes"]
    assert first_pane == left, split
    # Establish left as the starting pane, then deliberately choose its competitor.
    if split["target"][3] != left:
        term.key(b"\x1b[18~")  # F7, cycle pane focus.
        await term.wait(lambda: ready() and term.state["target"][3] == left, "left pane")

    before = await asyncio.to_thread(inventory, api)
    assert (set(before) == {first_sid, sid} and len(before[first_sid]) == 1
            and set(before[sid]) == {first_tab, window}
            and len(before[sid][first_tab]) == 1
            and before[sid][window] == sorted((left, right))), before

    other_session_pane, = next(iter(before[first_sid].values()))
    first_tab_pane, = before[sid][first_tab]
    await asyncio.to_thread(tag_shells, api, [
        (first_sid, other_session_pane, "other_session"), (sid, first_tab_pane, "first_tab"),
        (sid, left, "left"), (sid, right, "right"),
    ])
    term.key(b"\x1b[18~")  # F7, choose the non-default pane through the TUI.
    focused = await term.wait(lambda: ready() and term.state["target"][3] == right,
                              "non-default right pane")
    assert focused["target"] == [first["target"][0], sid, window, right], focused
    assert all(focused["target"]), focused
    await term.observe(.1)
    assert term.state["target"] == focused["target"], term.state
    term.output = b""
    term.key(b"\x1b[17~")  # F6, focus terminal input before the baseline.
    await term.wait(lambda: b"Browse" in term.output, "terminal input focus")

    marker = root / "reconnect-markers"
    nonce = uuid.uuid4().hex[:12]
    baseline, paused, fresh = (f"{name}_{nonce}" for name in ("BASE", "PAUSED", "FRESH"))
    term.output = b""
    term.paste(command(marker, baseline))
    term.key(b"\r")
    await term.wait(lambda: f"REX_ACK_{baseline}".encode() in term.output,
                    "non-echo baseline acknowledgement")
    assert entries(marker) == [f"{baseline} right"], entries(marker)
    old_epoch = focused["epoch"]
    assert isinstance(old_epoch, int) and ready() and term.state["epoch"] == old_epoch
    assert term.state["target"] == focused["target"], term.state
    print(f"HTTPS preflight passed, selected {focused['target']} on epoch {old_epoch}, "
          "and proved shell input in the right pane.", flush=True)

    assert not any(term.footer.contains(word) for word in OUTAGE), "TUI already showed an outage"
    assert not term.footer.contains(PASTE_REFUSAL), "TUI already showed a paste refusal"
    term.expected = focused["target"]
    term.output = b""
    streams = await relay.cut()
    assert streams >= 2, f"Cut only {streams} streams, expected live control and terminal data"
    await term.wait(lambda: term.state["connected"] is False and not term.state["ready"]
                    and any(term.footer.contains(word) for word in OUTAGE), "fresh outage in the TUI")
    assert await asyncio.to_thread(inventory, api) == before, "Inventory changed during the cut"
    term.output = b""
    term.paste(command(marker, paused))
    term.key(b"\r")
    await term.wait(lambda: term.footer.contains(PASTE_REFUSAL), "fresh disconnected paste refusal")
    assert entries(marker) == [f"{baseline} right"], "The paused command executed"
    print(f"Cut {streams} streams. The TUI showed the outage and refused the paused paste; "
          "the upstream Rex inventory survived.", flush=True)

    relay.restore()
    recovered = await term.wait(lambda: ready() and term.state["epoch"] > old_epoch,
                                "new control epoch with a ready terminal", seconds=45)
    print(f"Control and terminal data became ready on epoch {recovered['epoch']} "
          f"({recovered['terminal_status']}).", flush=True)
    assert recovered["target"] == term.expected, f"Recovered on the wrong target: {recovered}"
    # The observer sees the state just before the frontend receives it.
    await term.observe(.2)
    assert ready() and term.state["target"] == term.expected, term.state
    term.output = b""
    term.paste(command(marker, fresh))
    term.key(b"\r")
    await term.wait(lambda: f"REX_ACK_{fresh}".encode() in term.output,
                    "non-echo fresh acknowledgement")
    await term.observe(1)
    assert entries(marker) == [f"{baseline} right", f"{fresh} right"], entries(marker)
    assert await asyncio.to_thread(inventory, api) == before, "Inventory changed after recovery"
    term.pump()
    if term.divergence is not None:
        raise AssertionError(f"First divergent state: {term.divergence}; expected {term.expected}")
    term.key(b"\x1b[21~")  # F10, quit.
    assert await asyncio.to_thread(term.app.wait, 5) == 0


async def run_terminal(frontend, root, env, port, api, context):
    async with tls_relay(port, context) as relay:
        shell = root / "fixture-shell"
        shell.write_text("#!/bin/sh\nexport PS1='rex-reconnect-private> '\nexec /bin/sh -i\n")
        shell.chmod(0o700)
        profile = root / "workspace.json"
        profile.write_text(json.dumps({"hosts": [{
            "label": "Private HTTPS", "endpoint": relay.endpoint, "shell": str(shell),
        }]}))
        with launch(frontend, root, env, profile) as (term, slave, original):
            try:
                await reconnect(term, relay, api, root)
                assert termios.tcgetattr(slave) == original, "rex-tui did not restore the PTY"
            except Exception as error:
                if term.divergence is not None:
                    error.add_note(f"First divergent state: {term.divergence}; expected {term.expected}")
                error.add_note(f"Backend transitions: {list(term.transitions)}")
                error.add_note(f"TUI footer: {[''.join(row) for row in term.footer.lines.values()]}")
                error.add_note(f"TUI output tail: {term.output[-3000:]!r}")
                error.add_note((root / "backend.log").read_text(errors="replace")[-2000:])
                raise


def run_reconnect(frontend, rex):
    base = Path(os.environ.get("TMPDIR") or Path.home() / ".cache").resolve()
    if any(base.is_relative_to(path) for path in (Path("/tmp").resolve(), Path("/dev/shm"))):
        base = Path.home() / ".cache"
    base.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="rex-tui-reconnect-", dir=base) as temp:
        root = Path(temp)
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(("REX_", "HERDR_"))
               and key not in ("SSL_CERT_DIR", "DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET")}
        for name in ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME",
                     "XDG_DATA_HOME", "XDG_RUNTIME_DIR", "XDG_CONFIG_DIRS",
                     "XDG_DATA_DIRS", "TMPDIR"):
            path = root / name
            path.mkdir(mode=0o700)
            env[name] = str(path)
        env.update(TERM="xterm-256color", SHELL="/bin/sh",
                   DBUS_SESSION_BUS_ADDRESS=f"unix:path={root / 'no-bus'}")
        openssl = shutil.which("openssl")
        assert openssl, "OpenSSL is required for the disposable TLS certificate"
        context, ca = test_certificate(root, openssl)
        env["SSL_CERT_FILE"] = str(ca)
        rex = shutil.which(rex)
        assert rex, "Rex fixture binary is required (set REX_BIN)"
        with rex_server(Path(rex).resolve(), root, env) as (port, api):
            asyncio.run(run_terminal(frontend, root, env, port, api, context))
    print("HTTPS reconnect kept every target, preserved inventory and accepted only fresh input.")


if __name__ == "__main__":
    forward_backend(*(int(fd) for fd in sys.argv[1:]))
