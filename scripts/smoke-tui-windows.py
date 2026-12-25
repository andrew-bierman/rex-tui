#!/usr/bin/env python3
"""Install the Windows artifact and exercise Rex through a private HTTPS ConPTY."""

import argparse
import asyncio
from collections import deque
from contextlib import contextmanager
import functools
import hashlib
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading
import time
import zipfile

from tui_https_fixture import rex_server, test_certificate, tls_relay
from tui_screen import Screen


def wait_for(check, label, seconds=20):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if result := check():
            return result
        time.sleep(0.1)
    raise RuntimeError(f"Timed out waiting for {label}")


@contextmanager
def file_mirror(root):
    handler = functools.partial(SimpleHTTPRequestHandler, directory=root)
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}"
        finally:
            server.shutdown()
            worker.join()


def install_pair(installer, archive, root, env):
    mirror = root / "mirror"
    mirror.mkdir()
    mirrored = mirror / archive.name
    shutil.copyfile(archive, mirrored)
    destination = root / "installed pair"
    with file_mirror(mirror) as url:
        command = ["pwsh", "-NoLogo", "-NoProfile", "-NonInteractive",
                   "-ExecutionPolicy", "Bypass", "-File", installer]
        install_env = {**env, "REX_TUI_DOWNLOAD_URL": url, "REX_TUI_NO_MODIFY_PATH": "1",
                       "REX_TUI_UNMANAGED_INSTALL": str(destination)}
        subprocess.run(command, env=install_env, check=True, timeout=45)
        with zipfile.ZipFile(archive) as package:
            for name in ("rex-tui.exe", "rex-qt-backend.exe"):
                if (destination / name).read_bytes() != package.read(name):
                    raise RuntimeError(f"Installer changed {name}")
        with mirrored.open("ab") as output:
            output.write(b"tamper")
        rejected = root / "rejected"
        install_env["REX_TUI_UNMANAGED_INSTALL"] = str(rejected)
        result = subprocess.run(command, env=install_env, capture_output=True, text=True, timeout=45)
        if (result.returncode == 0 or "checksum mismatch" not in result.stdout + result.stderr
                or list(rejected.rglob("*.exe"))):
            raise RuntimeError(f"Installer failed the tamper check: {result.stdout}\n{result.stderr}")
    return destination


def exercise_conpty(frontend, root, profile, sessions, env):
    from winpty import Backend, PtyProcess

    settings = root / "smoke settings.toml"
    settings.write_text('startup_focus = "terminal"\n', encoding="utf-8")
    terminal = PtyProcess.spawn(
        [str(frontend), "--config", str(profile), "--settings", str(settings)],
        env=env, dimensions=(30, 120), backend=Backend.ConPTY,
    )
    chunks = deque(maxlen=1500)
    # Only the reader feeds the screen; the main thread only looks at it.
    screen = Screen(30, 120)

    def collect():
        try:
            while terminal.isalive():
                data = terminal.read(4096)
                chunks.append(data)
                screen.feed(data)
        except (EOFError, OSError):
            pass

    output = threading.Thread(target=collect, daemon=True)
    output.start()
    try:
        wait_for(lambda: screen.contains("F2 Create session"), "HTTPS connection in rex-tui")
        terminal.write("\x1bOQ")  # F2 creates the disposable session.
        wait_for(sessions, "session created through ConPTY and HTTPS")
        wait_for(lambda: screen.contains("USERPROFILE>"), "disposable PowerShell prompt")
        terminal.write("\x1b[17~")  # F6 focuses the shell.
        wait_for(lambda: screen.contains("Browse"), "terminal input focus")
        marker = root / "command-result.txt"
        escaped_marker = str(marker).replace("'", "''")
        terminal.write(f"[IO.File]::WriteAllText('{escaped_marker}', 'verified')\r")
        def verified_output():
            try:
                return marker.read_text().strip() == "verified"
            except (FileNotFoundError, PermissionError):
                return False

        wait_for(verified_output, "remote shell command")
        terminal.write("\x1b[21~")  # F10 quits the installed frontend.
        wait_for(lambda: not terminal.isalive(), "clean rex-tui exit")
        if terminal.exitstatus != 0 or len(sessions()) != 1:
            raise RuntimeError(f"Unexpected exit status {terminal.exitstatus}")
    except Exception:
        print(ascii("\n".join(screen.lines())))
        print("".join(chunks.copy())[-7000:].encode("unicode_escape").decode())
        raise
    finally:
        terminal.close(force=True)
        output.join(timeout=3)


async def run_terminal(frontend, root, port, sessions, context, env):
    async with tls_relay(port, context) as relay:
        profile = root / "workspace profile.json"
        profile.write_text(json.dumps({
            "hosts": [{"label": "Private HTTPS", "endpoint": relay.endpoint}],
        }), encoding="utf-8")
        await asyncio.to_thread(exercise_conpty, frontend, root, profile, sessions, env)


@contextmanager
def smoke_directory():
    temp = tempfile.TemporaryDirectory(prefix="rex-tui-windows-")
    try:
        yield Path(temp.name)
    finally:
        # ConPTY helpers can briefly retain the disposable server's working directory.
        deadline = time.monotonic() + 5
        while True:
            try:
                temp.cleanup()
                break
            except PermissionError as error:
                if getattr(error, "winerror", None) not in (5, 32) or time.monotonic() >= deadline:
                    raise
                time.sleep(0.1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("installer", type=Path)
    parser.add_argument("archive", type=Path)
    parser.add_argument("rex", type=Path)
    parser.add_argument("--openssl", default="openssl")
    args = parser.parse_args()
    with smoke_directory() as root:
        env = {key: value for key, value in os.environ.items() if not key.startswith(("REX_", "HERDR_"))}
        for name in ("APPDATA", "LOCALAPPDATA", "USERPROFILE", "HOME", "XDG_CONFIG_HOME",
                     "XDG_STATE_HOME", "XDG_CACHE_HOME"):
            path = root / name
            path.mkdir()
            env[name] = str(path)
        installed = install_pair(args.installer.resolve(), args.archive.resolve(), root, env)
        context, ca = test_certificate(root, args.openssl)
        # rustls-native-certs honors this process-local trust bundle on Windows.
        env.pop("SSL_CERT_DIR", None)
        env["SSL_CERT_FILE"] = str(ca)
        with rex_server(args.rex.resolve(), root, env) as (port, api):
            def sessions():
                return api("session.list")["sessions"]

            asyncio.run(run_terminal(installed / "rex-tui.exe", root, port, sessions, context, env))
    print("PowerShell installation, package tamper refusal, HTTPS, ConPTY input and clean exit passed.")


if __name__ == "__main__":
    main()
