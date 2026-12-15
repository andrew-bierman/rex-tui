"""Drive both real clients against a disposable disconnected workspace on Linux."""

import json
import os
from pathlib import Path
import pty
import select
import signal
import subprocess
import tempfile
import termios
import time

import pyte

TARGET = Path(__file__).resolve().parents[1] / "target"
DRIVER = TARGET / "qt-driver/rex-qt-test-driver"
BACKEND = TARGET / "debug/rex-qt-backend"
TUI = TARGET / "debug/rex-tui"


def environment(root):
    env = {
        "HOME": str(root),
        "TMPDIR": str(root),
        "PATH": str(root / "empty-bin"),
        "TERM": "xterm-256color",
        "LANG": "C.UTF-8",
        "QT_QPA_PLATFORM": "offscreen",
        "QT_QPA_PLATFORMTHEME": "generic",
        "QT_QUICK_BACKEND": "software",
        "DBUS_SESSION_BUS_ADDRESS": f"unix:path={root}/no-bus",
        "REX_SERVER": f"unix://{root}/offline.sock",
    }
    for key in ("CONFIG_HOME", "CACHE_HOME", "STATE_HOME", "DATA_HOME", "RUNTIME_DIR"):
        path = root / key
        path.mkdir(mode=0o700)
        env["XDG_" + key] = str(path)
    return env


def qt_preferences(root, env):
    config = root / "workspace.json"
    events = root / "steps.json"

    def click(control):
        return {"op": "click", "control": control}

    def wait(control, prop, value):
        return {"op": "waitControl", "control": control, "property": prop, "value": value}

    def edit(size, button):
        return [
            {"op": "waitState", "field": "preferences.font_size", "value": size},
            click("settingsButton"),
            wait("settingsPopup", "opened", True),
            {"op": "field", "control": "settingsSearch", "text": "font size"},
            wait("setting-font_size", "value", size),
            click("setting-font_size"),
            {"op": "controlKey", "key": "Up"},
            wait("setting-font_size", "value", size + 1),
            click(button),
            wait("settingsPopup", "visible", False),
        ]

    def run(steps):
        events.write_text(json.dumps(steps))
        subprocess.run(
            [DRIVER, "--backend", BACKEND, "--config", config, "--script", events],
            env=env, cwd=root, timeout=60, check=True,
        )
        saved = json.loads(config.read_text())
        if saved["font_size"] != 16 or saved["hosts"][0]["label"] != "OfflineFixture":
            raise AssertionError("Unexpected persisted preferences or host")

    run(edit(15, "applyPreferences"))
    # A new backend must recover the saved value. A cancelled edit must also
    # be gone when the dialog is opened again in the same process.
    run(edit(16, "cancelPreferences") + edit(16, "cancelPreferences"))


def terminal_shortcuts(root, env):
    settings = root / "settings.toml"
    settings.write_text('[sidebar]\nwidth = 28\n')
    screen = pyte.Screen(120, 40)
    stream = pyte.ByteStream(screen)

    def expect(text, *, absent=None):
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            view = "\n".join(screen.display)
            if text in view and (not absent or absent not in view):
                return
            if child.poll() is not None:
                break
            if select.select([master], [], [], 0.2)[0]:
                stream.feed(os.read(master, 65536))
        raise AssertionError(f"Missing {text!r}\n" + "\n".join(screen.display))

    master, slave = pty.openpty()
    try:
        termios.tcsetwinsize(slave, (40, 120))
        child = subprocess.Popen(
            [TUI, "--config", "workspace.json", "--settings", "settings.toml"],
            cwd=root, env=env, stdin=slave, stdout=slave, stderr=slave, start_new_session=True,
        )
        try:
            expect("OfflineFixture")
            expect("SecondHost")
            os.write(master, b"/OFFLINE")
            expect("/ OFFLINE", absent="SecondHost")
            os.write(master, b"\x15second")  # Ctrl-U, then a case-insensitive match
            expect("/ second")
            expect("SecondHost")
            os.write(master, b"\x1b")
            expect("OfflineFixture", absent="/ second")
            os.write(master, b"\x1bOP")  # F1
            expect("Keyboard shortcuts")
            os.write(master, b"/zzzzzz")
            expect("No matching commands")
            os.write(master, b"\x1b")
            expect("Keyboard shortcuts")
            os.write(master, b"\t")
            expect("Left, 28")
            settings.write_text('[sidebar]\nwidth = 34\n[keys]\nquit = "F12"\n')
            os.write(master, b"r")
            expect("Left, 34")
            settings.write_text('[sidebar]\nwidth = 40\n[keys]\nquit = "F1"\n')
            os.write(master, b"r")
            expect("Duplicate shortcut")
            expect("Left, 34")
            os.write(master, b"\x1b")
            expect("OfflineFixture", absent="Tab Help")
            os.write(master, b"\x1b[24~")  # Last valid F12 binding
            if child.wait(timeout=10) != 0:
                raise AssertionError("Detach failed")
        finally:
            if child.poll() is None:
                os.killpg(child.pid, signal.SIGKILL)
                child.wait()
    finally:
        os.close(master)
        os.close(slave)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="clients-") as work:
        root = Path(work)
        env = environment(root)
        profile = {
            "hosts": [
                {"label": "OfflineFixture", "endpoint": env["REX_SERVER"]},
                {"label": "SecondHost", "endpoint": f"unix://{root}/other.sock"},
            ],
            "font_size": 15,
        }
        (root / "workspace.json").write_text(json.dumps(profile))
        qt_preferences(root, env)
        terminal_shortcuts(root, env)
        print("Qt preferences and terminal shortcuts passed")
