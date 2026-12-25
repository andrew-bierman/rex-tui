#!/usr/bin/env python3
"""Exercise paste, Linux package resize, or HTTPS reconnection against disposable Rex."""

import argparse
import fcntl
import json
import os
from pathlib import Path
import pty
import pwd
import select
import shlex
import signal
import subprocess
import sys
import tempfile
import termios
import time

from tui_screen import Screen


def stop(process):
    if process.poll() is None:
        os.killpg(process.pid, signal.SIGTERM)
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("launcher", type=Path, help="Path to the packaged rex-tui launcher")
    scenario = parser.add_mutually_exclusive_group()
    scenario.add_argument("--reconnect", action="store_true",
                          help="Cut and restore private HTTPS with a live split workspace (needs OpenSSL)")
    scenario.add_argument("--linux-package", action="store_true",
                          help="Check the installed Linux pair and outer PTY resize (needs procfs)")
    args = parser.parse_args()
    rex = os.environ.get("REX_BIN", "rex")
    if args.reconnect:
        from tui_reconnect import run_reconnect

        run_reconnect(args.launcher.resolve(), rex)
        return
    if args.linux_package and (sys.platform != "linux" or not Path(rex).is_absolute()):
        parser.error("--linux-package requires Linux and an absolute REX_BIN")
    assert subprocess.check_output([args.launcher, "--version"], text=True).startswith("rex-tui ")
    with tempfile.TemporaryDirectory(prefix="rex-tui-paste-") as temp:
        root = Path(temp)
        profile = root / "config" / "rex-tui" / "workspace.json"
        profile.parent.mkdir(parents=True)
        endpoint = f"unix://{root / 'rex.sock'}"
        profile.write_text(json.dumps({"hosts": [{"label": "Private Rex", "endpoint": endpoint}]}))
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(("REX_", "HERDR_"))}
        if args.linux_package:
            profile.with_name("settings.toml").write_text(
                "[sidebar]\nwidth = 33\n[panes]\nborders = true\nheaders = true\n"
            )
            for key in ("DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
                env.pop(key, None)
        env.update(HOME=temp, XDG_CONFIG_HOME=str(root / "config"),
                   XDG_CACHE_HOME=str(root / "cache"), XDG_STATE_HOME=str(root / "state"),
                   XDG_RUNTIME_DIR=temp, DBUS_SESSION_BUS_ADDRESS=f"unix:path={root / 'no-bus'}",
                   TERM="xterm-256color", SHELL="/bin/sh", PS1="rex-paste-private> ")
        with (root / "server.log").open("wb") as log:
            server = subprocess.Popen(
                [rex, "server", "run", "--listen", endpoint, "--restore=false",
                 "--config", "/dev/null", "--state-dir", str(root / "server")],
                env=env, cwd=root, stdout=log, stderr=log, start_new_session=True,
            )
            try:
                deadline = time.monotonic() + 10
                while not (root / "rex.sock").is_socket():
                    if server.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError("Disposable Rex server did not open its Unix socket")
                    time.sleep(.05)
                exercise(args.launcher.resolve(), root, env, args.linux_package)
            except Exception as error:
                error.add_note((root / "server.log").read_text(errors="replace")[-2000:])
                raise
            finally:
                stop(server)


def claim_controlling_pty():
    # Popen has mapped the slave to stdin and called setsid in the child.
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


def installed_backend(app, launcher):
    proc = Path("/proc", str(app.pid))
    assert (proc / "exe").readlink() == launcher, "The client did not run the installed launcher"
    backend = launcher.with_name("rex-qt-backend")
    children = proc / "task" / str(app.pid) / "children"
    for pid in children.read_text().split():
        try:
            if Path("/proc", pid, "exe").readlink() == backend:
                return pid
        except FileNotFoundError:
            # A child can exit between reading the list and its executable.
            continue
    return None


def exercise(launcher, root, env, linux_package):
    master, slave = pty.openpty()
    try:
        termios.tcsetwinsize(slave, (35, 140))
        original = termios.tcgetattr(slave)
        app = subprocess.Popen([launcher], env=env, cwd=root, stdin=slave, stdout=slave,
                               stderr=slave, start_new_session=True,
                               preexec_fn=claim_controlling_pty if linux_package else None)
    except BaseException:
        os.close(slave)
        os.close(master)
        raise
    output = bytearray()
    screen = Screen(35, 140)

    def wait_for(predicate, description):
        deadline = time.monotonic() + 8
        while True:
            if result := predicate():
                return result
            if app.poll() is not None or time.monotonic() >= deadline:
                raise AssertionError("\n".join([description, *screen.lines()]))
            if select.select([master], [], [], 0.05)[0]:
                data = os.read(master, 65536)
                output.extend(data)
                screen.feed(data)

    def paste(text):
        os.write(master, b"\x1b[200~" + text.encode() + b"\x1b[201~")

    def command(text):
        paste(text)
        os.write(master, b"\r")

    def resize_shell():
        observations = root / "sizes"
        # Keep sampling from one focused shell through the resize. Two
        # consecutive samples at the expected size show that it settled.
        command(
            'previous=; for attempt in $(seq 180); do size=$(stty size) || break; '
            f'printf "%s %s\\n" "$$" "$size" >> {shlex.quote(str(observations))}; '
            '[ "$size" = "37 127" ] && [ "$size" = "$previous" ] && break; '
            'previous=$size; sleep 0.1; done'
        )

        def wait_for_size(rows, columns):
            def sampled_shell():
                if observations.exists():
                    lines = observations.read_text().splitlines()
                    if len(lines) >= 2 and lines[-2] == lines[-1]:
                        pid, _, size = lines[-1].partition(" ")
                        if pid.isdecimal() and size == f"{rows} {columns}":
                            return pid
                return None

            try:
                return wait_for(sampled_shell, f"shell reaches {rows}x{columns}")
            except AssertionError as error:
                if observations.exists():
                    error.add_note(f"Recent stty samples (PID, rows, columns) {observations.read_text()[-400:]}")
                raise

        shell = wait_for_size(29, 105)
        termios.tcsetwinsize(slave, (43, 162))
        assert wait_for_size(37, 127) == shell, "Resize changed the shell"
        print(f"Shell PID {shell} resized from 29x105 to 37x127 (rows x columns)")

    try:
        wait_for(lambda: screen.contains("F2 Create session"), "connect to private Rex")
        if linux_package:
            assert os.tcgetpgrp(master) == app.pid, "The client must own the controlling PTY"
            backend_pid = wait_for(lambda: installed_backend(app, launcher),
                                   "start the adjacent rex-qt-backend")
            print(f"Installed launcher {launcher} and adjacent rex-qt-backend PID {backend_pid}")
        os.write(master, b"\x1bOP")
        wait_for(lambda: screen.contains("Keyboard shortcuts"), "open help")
        os.write(master, b"/")
        wait_for(lambda: screen.contains("Search:"), "open command search")
        command("create session")
        # Login Bash may replace PS1 on macOS and Ubuntu runners.
        user = pwd.getpwuid(os.getuid()).pw_name
        host = os.uname().nodename.split(".", 1)[0]
        prompts = (b"rex-paste-private>", f"{user}$".encode(), f"{user}@{host}:~$".encode())
        wait_for(
            lambda: any(prompt in output for prompt in prompts)
            or screen.contains("Waiting for terminal"),
            "open session",
        )
        forbidden = root / "sidebar-paste"
        paste(f"touch {shlex.quote(str(forbidden))}\n")
        wait_for(lambda: screen.contains("before pasting"), "explain why sidebar paste is ignored")
        os.write(master, b"\x1b[17~")
        wait_for(lambda: screen.contains("Browse"), "focus the remote shell")
        marker = root / "pasted"
        command(f"echo PASTE_OK >> {shlex.quote(str(marker))}")
        wait_for(marker.exists, "execute the pasted command")
        if linux_package:
            resize_shell()
        os.write(master, b"\x1b[21~")
        exit_code = app.wait(timeout=3)
        assert exit_code == 0, f"rex-tui exited with status {exit_code}"
        assert termios.tcgetattr(slave) == original, "rex-tui did not restore the PTY"
        assert marker.read_text() == "PASTE_OK\n", "Expected exactly one PASTE_OK marker"
        assert not forbidden.exists()
        if linux_package:
            print("Input marker PASTE_OK occurred exactly once. Client exited 0 and restored the PTY.")
        else:
            print("Bracketed paste reached only the focused Rex shell, exactly once.")
    finally:
        stop(app)
        os.close(slave)
        os.close(master)


if __name__ == "__main__":
    main()
