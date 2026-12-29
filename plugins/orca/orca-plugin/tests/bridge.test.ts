import { afterEach, describe, expect, test } from "bun:test";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { createBridge, resolveSocketPath } from "../src/bridge";
import activate, { deactivate } from "../src/main";
import type { OrcaEventName, OrcaWorkerApi } from "../src/types";

function makeMockOrca() {
  const calls: Array<{ method: string; params: Record<string, unknown> | undefined }> = [];
  const handlers = new Map<OrcaEventName, Set<(payload: unknown) => void>>();
  let hostOverride: ((method: string, params?: Record<string, unknown>) => unknown) | null =
    null;

  const orca: OrcaWorkerApi = {
    api: { major: 1, minor: 10 },
    host: {
      has: (method: string) => method !== "nonexistent.method",
      call: async <T = unknown>(method: string, params?: Record<string, unknown>): Promise<T> => {
        calls.push({ method, params });
        if (hostOverride) {
          return hostOverride(method, params) as T;
        }
        switch (method) {
          case "workspace.list":
            return {
              workspaces: [
                {
                  id: "ws-1",
                  kind: "worktree",
                  name: "feat-79",
                  path: "/home/user/Code/rex-tui",
                  branch: "feat/79-orca-binding",
                  hostId: "local",
                  status: { state: "working", unread: false, terminalCount: 2, lastActivityAt: 1000 },
                },
              ],
              truncated: false,
            } as T;
          case "agents.list":
            return {
              agents: [
                {
                  terminalId: "term-1",
                  title: "Claude",
                  agent: "claude",
                  state: "working",
                  stateStartedAt: 1000,
                  sessionId: "sess-1",
                  task: { title: "Implement Orca bridge" },
                },
              ],
            } as T;
          case "terminal.list":
            return {
              terminals: [{ id: "term-1", title: "claude" }],
              truncated: false,
            } as T;
          case "terminal.read":
            return {
              lines: ["line 1", "line 2"],
              truncated: false,
            } as T;
          case "terminal.sendText":
            return { accepted: true } as T;
          case "events.subscribe":
            return { ok: true } as T;
          default:
            throw { code: "unknown_method", message: `Unknown method: ${method}` };
        }
      },
    },
    events: {
      on(event, handler) {
        let set = handlers.get(event);
        if (!set) {
          set = new Set();
          handlers.set(event, set);
        }
        set.add(handler);
        return {
          dispose() {
            set?.delete(handler);
          },
        };
      },
    },
    log() {},
  };

  return {
    orca,
    calls,
    setHostOverride(fn: ((method: string, params?: Record<string, unknown>) => unknown) | null) {
      hostOverride = fn;
    },
    emit(event: OrcaEventName, payload: unknown) {
      for (const handler of handlers.get(event) ?? []) {
        handler(payload);
      }
    },
    listenerCount(): number {
      let total = 0;
      for (const set of handlers.values()) {
        total += set.size;
      }
      return total;
    },
  };
}

async function sendRawAndCollect(
  socketPath: string,
  raw: string
): Promise<{ lines: Array<Record<string, unknown>>; closed: boolean }> {
  return new Promise((resolve, reject) => {
    const client = net.createConnection(socketPath);
    const lines: Array<Record<string, unknown>> = [];
    let buffer = "";
    client.setEncoding("utf8");
    client.on("connect", () => {
      client.write(raw);
    });
    client.on("data", (chunk: string) => {
      buffer += chunk;
      let idx = buffer.indexOf("\n");
      while (idx !== -1) {
        const line = buffer.slice(0, idx).trim();
        buffer = buffer.slice(idx + 1);
        if (line) {
          lines.push(JSON.parse(line) as Record<string, unknown>);
        }
        idx = buffer.indexOf("\n");
      }
    });
    client.on("close", () => resolve({ lines, closed: true }));
    client.on("error", (err: NodeJS.ErrnoException) => {
      // The server may reset the connection after rejecting an oversized line.
      if (err.code === "EPIPE" || err.code === "ECONNRESET") {
        resolve({ lines, closed: true });
        return;
      }
      reject(err);
    });
  });
}

function makeTestSocketDir(): string {
  const dir = path.join(
    os.homedir(),
    ".cache",
    "rex-orca-tests",
    `run-${process.pid}-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`
  );
  fs.mkdirSync(dir, { recursive: true });
  return dir;
}

async function sendRpc(
  socketPath: string,
  payload: unknown
): Promise<Record<string, unknown>> {
  return new Promise((resolve, reject) => {
    const client = net.createConnection(socketPath);
    let buffer = "";
    client.setEncoding("utf8");
    client.on("connect", () => {
      const line = typeof payload === "string" ? payload : JSON.stringify(payload);
      client.write(`${line}\n`);
    });
    client.on("data", (chunk: string) => {
      buffer += chunk;
      const idx = buffer.indexOf("\n");
      if (idx !== -1) {
        const raw = buffer.slice(0, idx);
        client.end();
        resolve(JSON.parse(raw) as Record<string, unknown>);
      }
    });
    client.on("error", reject);
  });
}

const cleanupDirs: string[] = [];

afterEach(async () => {
  await deactivate();
  while (cleanupDirs.length > 0) {
    const dir = cleanupDirs.pop()!;
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

describe("resolveSocketPath", () => {
  test("prefers REX_ORCA_SOCKET over XDG_RUNTIME_DIR and fallback", () => {
    expect(
      resolveSocketPath(
        { REX_ORCA_SOCKET: "/custom/rex.sock", XDG_RUNTIME_DIR: "/run/user/1000" },
        "/home/test"
      )
    ).toBe("/custom/rex.sock");
  });

  test("uses XDG_RUNTIME_DIR/rex-orca.sock when set", () => {
    expect(resolveSocketPath({ XDG_RUNTIME_DIR: "/run/user/1000" }, "/home/test")).toBe(
      "/run/user/1000/rex-orca.sock"
    );
  });

  test("falls back to ~/.cache/rex-orca/bridge.sock", () => {
    expect(resolveSocketPath({}, "/home/test")).toBe(
      "/home/test/.cache/rex-orca/bridge.sock"
    );
  });
});

describe("createBridge", () => {
  test("serves NDJSON-RPC over Unix domain socket and wraps Host API 1.10 methods", async () => {
    const dir = makeTestSocketDir();
    cleanupDirs.push(dir);
    const socketPath = path.join(dir, "bridge.sock");
    const mock = makeMockOrca();
    const bridge = createBridge(mock.orca, { socketPath });
    await bridge.start();

    try {
      const ping = await sendRpc(socketPath, { id: 1, method: "ping" });
      expect(ping).toEqual({
        id: 1,
        result: {
          ok: true,
          api: { major: 1, minor: 10 },
          subscribedEvents: [
            "workspace.created",
            "workspace.removed",
            "workspace.changed",
            "agent.status.changed",
          ],
        },
      });

      const status = await sendRpc(socketPath, { id: 2, method: "status" });
      expect((status.result as { ok: boolean }).ok).toBe(true);
      expect(
        ((status.result as { workspaces: { workspaces: Array<{ id: string }> } }).workspaces
          .workspaces[0].id)
      ).toBe("ws-1");
      expect(
        ((status.result as { agents: { agents: Array<{ terminalId: string }> } }).agents
          .agents[0].terminalId)
      ).toBe("term-1");

      const terms = await sendRpc(socketPath, {
        id: 3,
        method: "terminal.list",
        params: { workspaceId: "ws-1" },
      });
      expect(terms).toEqual({
        id: 3,
        result: { terminals: [{ id: "term-1", title: "claude" }], truncated: false },
      });

      const read = await sendRpc(socketPath, {
        id: 4,
        method: "terminal.read",
        params: { terminalId: "term-1", maxLines: 50 },
      });
      expect(read).toEqual({
        id: 4,
        result: { lines: ["line 1", "line 2"], truncated: false },
      });

      const send = await sendRpc(socketPath, {
        id: 5,
        method: "terminal.sendText",
        params: { terminalId: "term-1", text: "ls -la", enter: true },
      });
      expect(send).toEqual({ id: 5, result: { accepted: true } });
      expect(mock.calls.at(-1)).toEqual({
        method: "terminal.sendText",
        params: { terminalId: "term-1", text: "ls -la", enter: true },
      });
    } finally {
      await bridge.stop();
    }

    expect(fs.existsSync(socketPath)).toBe(false);
  });

  test("validates params and returns structured RPC errors", async () => {
    const dir = makeTestSocketDir();
    cleanupDirs.push(dir);
    const socketPath = path.join(dir, "bridge.sock");
    const mock = makeMockOrca();
    const bridge = createBridge(mock.orca, { socketPath });
    await bridge.start();

    try {
      const badJson = await sendRpc(socketPath, "{not-json");
      expect(badJson).toEqual({
        id: null,
        error: { code: "invalid_request", message: "Malformed JSON", retryable: false },
      });

      const unknownMethod = await sendRpc(socketPath, { id: "u1", method: "nope.foo" });
      expect(unknownMethod).toEqual({
        id: "u1",
        error: {
          code: "unknown_method",
          message: "Unknown RPC method: nope.foo",
          retryable: false,
        },
      });

      const missingWorkspace = await sendRpc(socketPath, {
        id: "t1",
        method: "terminal.list",
        params: {},
      });
      expect((missingWorkspace.error as { code: string }).code).toBe("invalid_params");

      const badMaxLines = await sendRpc(socketPath, {
        id: "r1",
        method: "terminal.read",
        params: { terminalId: "term-1", maxLines: 9999 },
      });
      expect((badMaxLines.error as { code: string }).code).toBe("invalid_params");

      const badSendText = await sendRpc(socketPath, {
        id: "s1",
        method: "terminal.sendText",
        params: { terminalId: "term-1", text: 123 },
      });
      expect((badSendText.error as { code: string }).code).toBe("invalid_params");

      mock.setHostOverride(() => {
        throw { code: "capability_denied", message: "terminal:send denied", retryable: false };
      });
      const hostErr = await sendRpc(socketPath, {
        id: "h1",
        method: "terminal.sendText",
        params: { terminalId: "term-1", text: "hi" },
      });
      expect(hostErr).toEqual({
        id: "h1",
        error: { code: "capability_denied", message: "terminal:send denied", retryable: false },
      });
    } finally {
      await bridge.stop();
    }
  });

  test("rejects non-object and missing-method requests with invalid_request", async () => {
    const dir = makeTestSocketDir();
    cleanupDirs.push(dir);
    const socketPath = path.join(dir, "bridge.sock");
    const mock = makeMockOrca();
    const bridge = createBridge(mock.orca, { socketPath });
    await bridge.start();

    const invalid = {
      code: "invalid_request",
      message: "Request must be an object with a string method",
      retryable: false,
    };

    try {
      for (const raw of ["[1,2,3]", '"ping"', "42", "true", "null"]) {
        expect(await sendRpc(socketPath, raw)).toEqual({ id: null, error: invalid });
      }

      expect(await sendRpc(socketPath, { id: 7 })).toEqual({ id: 7, error: invalid });
      expect(await sendRpc(socketPath, { id: "m8", method: 5 })).toEqual({
        id: "m8",
        error: invalid,
      });
      expect(await sendRpc(socketPath, { method: null })).toEqual({ id: null, error: invalid });

      // Invalid lines must not poison the connection: a valid request on the same
      // socket after an invalid one still gets served.
      const { lines } = await new Promise<{ lines: Array<Record<string, unknown>> }>(
        (resolve, reject) => {
          const client = net.createConnection(socketPath);
          const got: Array<Record<string, unknown>> = [];
          let buffer = "";
          client.setEncoding("utf8");
          client.on("connect", () => {
            client.write(`[]\n${JSON.stringify({ id: 11, method: "ping" })}\n`);
          });
          client.on("data", (chunk: string) => {
            buffer += chunk;
            let idx = buffer.indexOf("\n");
            while (idx !== -1) {
              got.push(JSON.parse(buffer.slice(0, idx)) as Record<string, unknown>);
              buffer = buffer.slice(idx + 1);
              idx = buffer.indexOf("\n");
            }
            if (got.length >= 2) {
              client.end();
              resolve({ lines: got });
            }
          });
          client.on("error", reject);
        }
      );
      expect(lines[0]).toEqual({ id: null, error: invalid });
      expect(lines[1].id).toBe(11);
      expect((lines[1].result as { ok: boolean }).ok).toBe(true);
      expect(mock.calls.filter((c) => c.method !== "events.subscribe")).toEqual([]);
    } finally {
      await bridge.stop();
    }
  });

  test("rejects NDJSON lines over 1 MiB with too_large and closes the connection", async () => {
    const dir = makeTestSocketDir();
    cleanupDirs.push(dir);
    const socketPath = path.join(dir, "bridge.sock");
    const mock = makeMockOrca();
    const bridge = createBridge(mock.orca, { socketPath });
    await bridge.start();

    try {
      const oversized = JSON.stringify({
        id: "big",
        method: "terminal.sendText",
        params: { terminalId: "term-1", text: "x".repeat(1024 * 1024 + 16) },
      });
      const { lines, closed } = await sendRawAndCollect(socketPath, `${oversized}\n`);
      expect(closed).toBe(true);
      expect(lines).toEqual([
        {
          id: null,
          error: { code: "too_large", message: "NDJSON line exceeds 1 MiB limit", retryable: false },
        },
      ]);
      expect(mock.calls.some((c) => c.method === "terminal.sendText")).toBe(false);

      // Also reject oversized input split across multiple chunks with no trailing newline.
      const chunked = await new Promise<{ lines: Array<Record<string, unknown>>; closed: boolean }>(
        (resolve, reject) => {
          const client = net.createConnection(socketPath);
          const got: Array<Record<string, unknown>> = [];
          let buf = "";
          client.setEncoding("utf8");
          client.on("connect", () => {
            client.write("a".repeat(600 * 1024));
            setTimeout(() => {
              if (!client.destroyed) {
                client.write("b".repeat(600 * 1024));
              }
            }, 10);
          });
          client.on("data", (chunk: string) => {
            buf += chunk;
            let idx = buf.indexOf("\n");
            while (idx !== -1) {
              const line = buf.slice(0, idx).trim();
              buf = buf.slice(idx + 1);
              if (line) {
                got.push(JSON.parse(line) as Record<string, unknown>);
              }
              idx = buf.indexOf("\n");
            }
          });
          client.on("close", () => resolve({ lines: got, closed: true }));
          client.on("error", (err: NodeJS.ErrnoException) => {
            if (err.code === "EPIPE" || err.code === "ECONNRESET") {
              resolve({ lines: got, closed: true });
              return;
            }
            reject(err);
          });
        }
      );
      expect(chunked.closed).toBe(true);
      expect(chunked.lines).toEqual([
        {
          id: null,
          error: { code: "too_large", message: "NDJSON line exceeds 1 MiB limit", retryable: false },
        },
      ]);

      // The bridge keeps serving other clients after rejecting oversized lines.
      const ping = await sendRpc(socketPath, { id: "after", method: "ping" });
      expect((ping.result as { ok: boolean }).ok).toBe(true);
    } finally {
      await bridge.stop();
    }
  });

  test("start() failure disposes host event listeners and allows a clean retry", async () => {
    const dir = makeTestSocketDir();
    cleanupDirs.push(dir);
    const socketPath = path.join(dir, "bridge.sock");
    // A directory at the socket path cannot be unlinked or bound, so listen() fails.
    fs.mkdirSync(socketPath);
    const mock = makeMockOrca();
    const bridge = createBridge(mock.orca, { socketPath });

    await expect(bridge.start()).rejects.toBeDefined();
    expect(mock.listenerCount()).toBe(0);

    // stop() after a failed start is a no-op rather than a crash.
    await bridge.stop();
    expect(mock.listenerCount()).toBe(0);

    fs.rmdirSync(socketPath);
    await bridge.start();
    try {
      expect(mock.listenerCount()).toBe(4);
      const ping = await sendRpc(socketPath, { id: "retry", method: "ping" });
      expect((ping.result as { ok: boolean }).ok).toBe(true);
    } finally {
      await bridge.stop();
    }
    expect(mock.listenerCount()).toBe(0);
  });

  test("streams subscribed host events to connected clients and records recentEvents", async () => {
    const dir = makeTestSocketDir();
    cleanupDirs.push(dir);
    const socketPath = path.join(dir, "bridge.sock");
    const mock = makeMockOrca();
    const bridge = createBridge(mock.orca, { socketPath });
    await bridge.start();

    try {
      const client = net.createConnection(socketPath);
      client.setEncoding("utf8");

      const lines: Array<Record<string, unknown>> = [];
      let buffer = "";

      const receivedTwo = new Promise<void>((resolve) => {
        client.on("data", (chunk: string) => {
          buffer += chunk;
          let idx = buffer.indexOf("\n");
          while (idx !== -1) {
            const line = buffer.slice(0, idx).trim();
            buffer = buffer.slice(idx + 1);
            if (line) {
              lines.push(JSON.parse(line) as Record<string, unknown>);
              if (lines.length >= 2) {
                resolve();
              }
            }
            idx = buffer.indexOf("\n");
          }
        });
      });

      await new Promise<void>((resolve) => client.on("connect", () => resolve()));
      client.write(
        `${JSON.stringify({
          id: "sub-1",
          method: "events.subscribe",
          params: { events: ["agent.status.changed"] },
        })}\n`
      );

      // Give the server a tick to process subscription before emitting.
      await new Promise((r) => setTimeout(r, 20));
      mock.emit("agent.status.changed", {
        workspaceId: "ws-1",
        paneKey: "pane-1",
        state: "blocked",
        receivedAt: 2000,
      });

      await receivedTwo;
      client.end();

      expect(lines[0]).toEqual({
        id: "sub-1",
        result: { ok: true, events: ["agent.status.changed"] },
      });
      expect(lines[1]).toEqual({
        event: "agent.status.changed",
        params: {
          workspaceId: "ws-1",
          paneKey: "pane-1",
          state: "blocked",
          receivedAt: 2000,
        },
      });
    } finally {
      await bridge.stop();
    }
  });

  test("activate and deactivate manage bridge lifecycle via REX_ORCA_SOCKET", async () => {
    const dir = makeTestSocketDir();
    cleanupDirs.push(dir);
    const socketPath = path.join(dir, "main.sock");
    const prev = process.env.REX_ORCA_SOCKET;
    process.env.REX_ORCA_SOCKET = socketPath;

    try {
      const mock = makeMockOrca();
      await activate(mock.orca);
      expect(fs.existsSync(socketPath)).toBe(true);

      const ping = await sendRpc(socketPath, { id: 9, method: "ping" });
      expect((ping.result as { ok: boolean }).ok).toBe(true);

      await deactivate();
      expect(fs.existsSync(socketPath)).toBe(false);
    } finally {
      if (prev === undefined) {
        delete process.env.REX_ORCA_SOCKET;
      } else {
        process.env.REX_ORCA_SOCKET = prev;
      }
    }
  });
});
