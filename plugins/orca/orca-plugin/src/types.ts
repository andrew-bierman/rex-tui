export type OrcaEventName =
  | "workspace.created"
  | "workspace.removed"
  | "workspace.changed"
  | "agent.status.changed";

export interface OrcaDisposable {
  dispose(): void;
}

export interface OrcaHostApi {
  has(method: string): boolean;
  call<T = unknown>(
    method: string,
    params?: Record<string, unknown>,
    options?: { signal?: AbortSignal }
  ): Promise<T>;
}

export interface OrcaWorkerApi {
  api: { major: number; minor: number };
  host: OrcaHostApi;
  events: {
    on(event: OrcaEventName, handler: (payload: unknown) => void): OrcaDisposable;
  };
  log?(message: string): void;
  grantedCapabilities?: readonly string[];
}

export interface RpcRequest {
  id: string | number;
  method: string;
  params?: Record<string, unknown>;
}

export interface RpcError {
  code: string;
  message: string;
  retryable?: boolean;
}

export interface RpcResponse {
  id: string | number | null;
  result?: unknown;
  error?: RpcError;
}

export interface RpcNotification {
  event: string;
  params: unknown;
}
