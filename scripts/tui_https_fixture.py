"""Loopback Rex HTTPS fixtures shared by the portable TUI smoke tests."""

import asyncio
from contextlib import asynccontextmanager, contextmanager
import json
import os
import signal
import socket
import ssl
import subprocess
import time


def test_certificate(root, openssl):
    ca, ca_key = root / "ca.pem", root / "ca.key"
    cert, key, request = root / "fixture.pem", root / "fixture.key", root / "fixture.csr"
    extensions = root / "server.ext"
    extensions.write_text(
        "basicConstraints=critical,CA:FALSE\nsubjectAltName=IP:127.0.0.1\n"
        "extendedKeyUsage=serverAuth\nkeyUsage=critical,digitalSignature,keyEncipherment\n",
        encoding="ascii",
    )

    def certificate(*args):
        subprocess.run([openssl, *args], check=True, timeout=15, capture_output=True)

    certificate("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                "-subj", "/CN=rex-tui ephemeral CI CA", "-addext", "basicConstraints=critical,CA:TRUE",
                "-addext", "keyUsage=critical,keyCertSign,cRLSign", "-keyout", ca_key, "-out", ca)
    certificate("req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=127.0.0.1",
                "-keyout", key, "-out", request)
    certificate("x509", "-req", "-in", request, "-CA", ca, "-CAkey", ca_key,
                "-set_serial", "1", "-days", "1", "-extfile", extensions, "-out", cert)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(cert, key)
    return context, ca


@contextmanager
def rex_server(rex, root, env):
    with socket.socket() as address:
        address.bind(("127.0.0.1", 0))
        port = address.getsockname()[1]
    endpoint = f"http://127.0.0.1:{port}"
    config = root / "blank.lua"
    config.touch()
    log_path = root / "server.log"
    with log_path.open("wb") as log:
        process = subprocess.Popen(
            [rex, "server", "run", "--listen", endpoint, "--allow-anonymous", "--restore=false",
             "--config", config, "--state-dir", root / "rex-state"],
            cwd=root, env=env, stdout=log, stderr=log, start_new_session=os.name == "posix",
        )

        def api(method, **payload):
            if process.poll() is not None:
                raise RuntimeError(f"Disposable Rex exited {process.returncode}")
            return json.loads(subprocess.check_output(
                [rex, "--autostart=false", "--server", endpoint, "api", "call", method,
                 json.dumps(payload)],
                env=env, cwd=root, text=True, timeout=5, stderr=subprocess.PIPE,
            ))

        try:
            deadline = time.monotonic() + 20
            while True:
                try:
                    api("session.list")
                    break
                except subprocess.CalledProcessError:
                    if time.monotonic() >= deadline:
                        raise
                    time.sleep(.1)
            yield port, api
        except Exception as error:
            error.add_note(log_path.read_text(encoding="utf-8", errors="replace")[-4000:])
            raise
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    if os.name == "posix":
                        os.killpg(process.pid, signal.SIGKILL)
                    else:
                        process.kill()
                    process.wait(timeout=5)


class TlsRelay:
    def __init__(self, upstream_port):
        self.upstream_port = upstream_port
        self.generation = 0
        self.forwarding = True
        self.streams = {}

    def protocol(self):
        # Capture admission at TCP accept, before an asynchronous TLS handshake.
        generation = self.generation
        allowed = self.forwarding
        reader = asyncio.StreamReader()

        def connected(down_reader, down_writer):
            if not allowed or not self.forwarding or generation != self.generation:
                down_writer.transport.abort()
                return
            task = asyncio.create_task(self.connect(down_reader, down_writer))
            self.streams[task] = [down_writer]
            task.add_done_callback(self.streams.pop)

        return asyncio.StreamReaderProtocol(reader, connected)

    async def connect(self, down_reader, down_writer):
        writers = self.streams[asyncio.current_task()]
        tasks = []
        try:
            up_reader, up_writer = await asyncio.open_connection("127.0.0.1", self.upstream_port)
            writers.append(up_writer)
            tasks = [
                asyncio.create_task(self.forward(down_reader, up_writer)),
                asyncio.create_task(self.forward(up_reader, down_writer)),
            ]
            await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
        except OSError:
            pass
        finally:
            for writer in writers:
                writer.transport.abort()
            for task in tasks:
                task.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)

    @staticmethod
    async def forward(reader, writer):
        while data := await reader.read(65536):
            writer.write(data)
            await writer.drain()

    async def cut(self):
        self.forwarding = False
        self.generation += 1
        tasks = list(self.streams)
        established = 0
        for task in tasks:
            writers = self.streams[task]
            established += len(writers) == 2
            for writer in writers:
                writer.transport.abort()
            task.cancel()
        await asyncio.gather(*tasks, return_exceptions=True)
        return established

    def restore(self):
        self.forwarding = True


@asynccontextmanager
async def tls_relay(port, context):
    relay = TlsRelay(port)
    server = await asyncio.get_running_loop().create_server(
        relay.protocol, "127.0.0.1", 0, ssl=context, ssl_handshake_timeout=5,
    )
    relay.endpoint = f"https://127.0.0.1:{server.sockets[0].getsockname()[1]}"
    async with server:
        try:
            yield relay
        finally:
            await relay.cut()
