import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import type {
  OrcaDisposable,
  OrcaEventName,
  OrcaWorkerApi,
  RpcError,
  RpcNotification,
  RpcRequest,
  RpcResponse,
} from "./types";

export const SUBSCRIBED_EVENTS: readonly OrcaEventName[] = [
  "workspace.created",
  "workspace.removed",
  "workspace.changed",
  "agent.status.changed",
];

const MAX_RECENT_EVENTS = 50;
const MAX_LINE_BYTES = 1024 * 1024;

export interface BridgeOptions {
  socketPath?: string;
}

export interface RecordedEvent {
  event: OrcaEventName;
  payload: unknown;
  receivedAt: number;
}

export interface RexOrcaBridge {
  socketPath: string;
  start(): Promise<void>;
  stop(): Promise<void>;
  handleRequest(req: RpcRequest, client?: ClientState): Promise<RpcResponse>;
}

interface ClientState {
  socket: net.Socket;
  subscribedEvents: Set<OrcaEventName>;
}

class BridgeValidationError extends Error {
  readonly code = "invalid_params";
  readonly retryable = false;

  constructor(message: string) {
    super(message);
    this.name = "BridgeValidationError";
  }
}

export function resolveSocketPath(
  env: Record<string, string | undefined> = process.env,
  homeDir: string = os.homedir()
): string {
  const explicit = env.REX_ORCA_SOCKET?.trim();
  if (explicit) {
    return explicit;
  }
  const runtimeDir = env.XDG_RUNTIME_DIR?.trim();
  if (runtimeDir) {
    return path.join(runtimeDir, "rex-orca.sock");
  }
  return path.join(homeDir, ".cache", "rex-orca", "bridge.sock");
}

function asParamsObject(params: unknown): Record<string, unknown> {
  if (params === undefined || params === null) {
    return {};
  }
  if (typeof params !== "object" || Array.isArray(params)) {
    throw new BridgeValidationError("params must be an object");
  }
  return params as Record<string, unknown>;
}

function requireNonEmptyString(params: Record<string, unknown>, key: string): string {
  const value = params[key];
  if (typeof value !== "string" || value.trim().length === 0) {
    throw new BridgeValidationError(`${key} must be a non-empty string`);
  }
  return value;
}

function requireString(params: Record<string, unknown>, key: string): string {
  const value = params[key];
  if (typeof value !== "string") {
    throw new BridgeValidationError(`${key} must be a string`);
  }
  return value;
}

function optionalString(params: Record<string, unknown>, key: string): string | undefined {
  const value = params[key];
  if (value === undefined) {
    return undefined;
  }
  if (typeof value !== "string" || value.trim().length === 0) {
    throw new BridgeValidationError(`${key} must be a non-empty string when provided`);
  }
  return value;
}

function optionalBoolean(params: Record<string, unknown>, key: string): boolean | undefined {
  const value = params[key];
  if (value === undefined) {
    return undefined;
  }
  if (typeof value !== "boolean") {
    throw new BridgeValidationError(`${key} must be a boolean`);
  }
  return value;
}

function optionalIntInRange(
  params: Record<string, unknown>,
  key: string,
  min: number,
  max: number
): number | undefined {
  const value = params[key];
  if (value === undefined) {
    return undefined;
  }
  if (typeof value !== "number" || !Number.isInteger(value) || value < min || value > max) {
    throw new BridgeValidationError(`${key} must be an integer between ${min} and ${max}`);
  }
  return value;
}

function toRpcError(err: unknown): RpcError {
  if (err instanceof BridgeValidationError) {
    return { code: err.code, message: err.message, retryable: false };
  }
  if (err && typeof err === "object") {
    const record = err as Record<string, unknown>;
    const code = typeof record.code === "string" ? record.code : "action_failed";
    const message =
      typeof record.message === "string" ? record.message : "Unexpected bridge error";
    const retryable = typeof record.retryable === "boolean" ? record.retryable : undefined;
    return retryable !== undefined ? { code, message, retryable } : { code, message };
  }
  return { code: "action_failed", message: String(err) };
}

function safeUnlink(filePath: string): void {
  try {
    if (fs.existsSync(filePath)) {
      fs.unlinkSync(filePath);
    }
  } catch {
    // Best-effort cleanup.
  }
}

export function createBridge(orca: OrcaWorkerApi, options: BridgeOptions = {}): RexOrcaBridge {
  const socketPath = options.socketPath ?? resolveSocketPath();
  const clients = new Set<ClientState>();
  const disposables: OrcaDisposable[] = [];
  const recentEvents: RecordedEvent[] = [];
  let server: net.Server | null = null;
  let started = false;

  function log(message: string): void {
    try {
      orca.log?.(`[rex-bridge] ${message}`);
    } catch {
      // Never let logging break bridge operations.
    }
  }

  function writeLine(socket: net.Socket, payload: RpcResponse | RpcNotification): void {
    if (socket.destroyed || !socket.writable) {
      return;
    }
    try {
      socket.write(`${JSON.stringify(payload)}\n`);
    } catch {
      // Ignore broken pipes from disconnecting clients.
    }
  }

  function recordAndBroadcast(event: OrcaEventName, payload: unknown): void {
    recentEvents.push({ event, payload, receivedAt: Date.now() });
    if (recentEvents.length > MAX_RECENT_EVENTS) {
      recentEvents.shift();
    }
    for (const client of clients) {
      if (client.subscribedEvents.has(event)) {
        writeLine(client.socket, { event, params: payload });
      }
    }
  }

  function subscribeHostEvents(): void {
    for (const eventName of SUBSCRIBED_EVENTS) {
      const disposable = orca.events.on(eventName, (payload) => {
        recordAndBroadcast(eventName, payload);
      });
      disposables.push(disposable);

      if (orca.host.has("events.subscribe")) {
        void orca.host.call("events.subscribe", { event: eventName }).catch(() => {
          // Worker event delivery uses orca.events.on; ignore if surface rejects events.subscribe.
        });
      }
    }
  }

  function disposeHostSubscriptions(): void {
    for (const d of disposables.splice(0, disposables.length)) {
      try {
        d.dispose();
      } catch {
        // Ignore disposal errors during cleanup.
      }
    }
  }

  async function handleRequest(req: RpcRequest, client?: ClientState): Promise<RpcResponse> {
    const id = req.id ?? null;
    try {
      const params = asParamsObject(req.params);
      switch (req.method) {
        case "ping": {
          return {
            id,
            result: {
              ok: true,
              api: orca.api,
              subscribedEvents: [...SUBSCRIBED_EVENTS],
            },
          };
        }

        case "status": {
          const includeStatus = optionalBoolean(params, "includeStatus") ?? true;
          const workspaceId = optionalString(params, "workspaceId");
          const workspaces = await orca.host.call("workspace.list", { includeStatus });
          let agents: unknown = { agents: [] };
          let agentsError: string | undefined;
          try {
            agents = await orca.host.call(
              "agents.list",
              workspaceId ? { workspaceId } : {}
            );
          } catch (err) {
            agentsError = toRpcError(err).message;
          }
          return {
            id,
            result: {
              ok: true,
              api: orca.api,
              workspaces,
              agents,
              ...(agentsError ? { agentsError } : {}),
              recentEvents: [...recentEvents],
            },
          };
        }

        case "workspace.list": {
          const includeStatus = optionalBoolean(params, "includeStatus");
          const callParams = includeStatus !== undefined ? { includeStatus } : {};
          const result = await orca.host.call("workspace.list", callParams);
          return { id, result };
        }

        case "agents.list": {
          const workspaceId = optionalString(params, "workspaceId");
          const callParams = workspaceId !== undefined ? { workspaceId } : {};
          const result = await orca.host.call("agents.list", callParams);
          return { id, result };
        }

        case "terminal.list": {
          const workspaceId = requireNonEmptyString(params, "workspaceId");
          const result = await orca.host.call("terminal.list", { workspaceId });
          return { id, result };
        }

        case "terminal.read": {
          const terminalId = requireNonEmptyString(params, "terminalId");
          const maxLines = optionalIntInRange(params, "maxLines", 1, 2000);
          const callParams =
            maxLines !== undefined ? { terminalId, maxLines } : { terminalId };
          const result = await orca.host.call("terminal.read", callParams);
          return { id, result };
        }

        case "terminal.sendText": {
          const terminalId = requireNonEmptyString(params, "terminalId");
          const text = requireString(params, "text");
          const enter = optionalBoolean(params, "enter");
          const callParams =
            enter !== undefined ? { terminalId, text, enter } : { terminalId, text };
          const result = await orca.host.call("terminal.sendText", callParams);
          return { id, result };
        }

        case "events.subscribe": {
          const requested = params.events;
          let targetEvents: OrcaEventName[] = [...SUBSCRIBED_EVENTS];
          if (requested !== undefined) {
            if (!Array.isArray(requested)) {
              throw new BridgeValidationError("events must be an array of event names");
            }
            targetEvents = [];
            for (const item of requested) {
              if (
                typeof item !== "string" ||
                !SUBSCRIBED_EVENTS.includes(item as OrcaEventName)
              ) {
                throw new BridgeValidationError(`unsupported event: ${String(item)}`);
              }
              targetEvents.push(item as OrcaEventName);
            }
          }
          if (client) {
            client.subscribedEvents.clear();
            for (const ev of targetEvents) {
              client.subscribedEvents.add(ev);
            }
          }
          return {
            id,
            result: {
              ok: true,
              events: targetEvents,
            },
          };
        }

        default:
          return {
            id,
            error: {
              code: "unknown_method",
              message: `Unknown RPC method: ${String(req.method)}`,
              retryable: false,
            },
          };
      }
    } catch (err) {
      return { id, error: toRpcError(err) };
    }
  }

  function handleConnection(socket: net.Socket): void {
    const client: ClientState = {
      socket,
      subscribedEvents: new Set<OrcaEventName>(),
    };
    clients.add(client);

    let buffer = "";
    socket.setEncoding("utf8");

    socket.on("data", (chunk: string) => {
      buffer += chunk;
      if (Buffer.byteLength(buffer, "utf8") > MAX_LINE_BYTES) {
        writeLine(socket, {
          id: null,
          error: { code: "too_large", message: "NDJSON line exceeds 1 MiB limit", retryable: false },
        });
        socket.destroy();
        return;
      }

      let newlineIdx = buffer.indexOf("\n");
      while (newlineIdx !== -1) {
        const line = buffer.slice(0, newlineIdx).trim();
        buffer = buffer.slice(newlineIdx + 1);

        if (line.length > 0) {
          let parsed: unknown;
          try {
            parsed = JSON.parse(line);
          } catch {
            writeLine(socket, {
              id: null,
              error: { code: "invalid_request", message: "Malformed JSON", retryable: false },
            });
            newlineIdx = buffer.indexOf("\n");
            continue;
          }

          if (
            !parsed ||
            typeof parsed !== "object" ||
            Array.isArray(parsed) ||
            typeof (parsed as RpcRequest).method !== "string"
          ) {
            const reqId =
              parsed && typeof parsed === "object" && "id" in parsed
                ? ((parsed as { id?: string | number | null }).id ?? null)
                : null;
            writeLine(socket, {
              id: reqId,
              error: {
                code: "invalid_request",
                message: "Request must be an object with a string method",
                retryable: false,
              },
            });
            newlineIdx = buffer.indexOf("\n");
            continue;
          }

          void handleRequest(parsed as RpcRequest, client).then((response) => {
            writeLine(socket, response);
          });
        }

        newlineIdx = buffer.indexOf("\n");
      }
    });

    socket.on("close", () => {
      clients.delete(client);
    });
    socket.on("error", () => {
      clients.delete(client);
    });
  }

  async function start(): Promise<void> {
    if (started) {
      return;
    }
    fs.mkdirSync(path.dirname(socketPath), { recursive: true });
    safeUnlink(socketPath);

    const nextServer = net.createServer(handleConnection);
    server = nextServer;
    try {
      subscribeHostEvents();
      await new Promise<void>((resolve, reject) => {
        nextServer.once("error", reject);
        nextServer.listen(socketPath, () => {
          nextServer.removeListener("error", reject);
          try {
            fs.chmodSync(socketPath, 0o600);
          } catch {
            // Best-effort permissions tightening.
          }
          resolve();
        });
      });
    } catch (err) {
      disposeHostSubscriptions();
      if (server === nextServer) {
        server = null;
      }
      if (nextServer.listening) {
        try {
          nextServer.close(() => {});
        } catch {
          // Best-effort server cleanup.
        }
      }
      log(`failed to listen on ${socketPath}: ${toRpcError(err).message}`);
      throw err;
    }

    started = true;
    log(`listening on ${socketPath}`);
  }

  async function stop(): Promise<void> {
    if (!started && !server) {
      return;
    }
    started = false;

    disposeHostSubscriptions();

    for (const client of clients) {
      try {
        client.socket.destroy();
      } catch {
        // Ignore socket destroy errors.
      }
    }
    clients.clear();

    if (server) {
      const currentServer = server;
      server = null;
      await new Promise<void>((resolve) => {
        currentServer.close(() => resolve());
      });
    }

    safeUnlink(socketPath);
    log("stopped");
  }

  return {
    socketPath,
    start,
    stop,
    handleRequest,
  };
}
