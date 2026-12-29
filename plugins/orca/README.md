# Rex–Orca Bidirectional Binding

Two-way bridge between [Rex](https://github.com/andrew-bierman/rex-tui) and [Orca](https://github.com/stablyai/orca) over a local NDJSON-RPC Unix domain socket.

## Layout

- [`orca-plugin/`](orca-plugin/) — Orca Host API `1.10` `trusted-worker` plugin (`orca-plugin.json`, `src/main.ts`, `src/bridge.ts`). Subscribes to Orca workspace/agent events and serves NDJSON-RPC over the Unix domain socket.
- [`rex-plugin/`](rex-plugin/) — Rex Lua plugin (`init.lua`, `lua/rex_orca/`). Registers `orca_status`, `orca_read`, and `orca_send` actions and degrades to a graceful no-op when the Orca socket is absent.

## Socket & Protocol

Socket path resolution (identical on both sides):

1. `$REX_ORCA_SOCKET` (if non-empty)
2. `$XDG_RUNTIME_DIR/rex-orca.sock` (if `$XDG_RUNTIME_DIR` is set)
3. `~/.cache/rex-orca/bridge.sock`

Wire format is newline-delimited JSON-RPC (`\n`-terminated JSON objects):

- Request: `{"id": 1, "method": "status", "params": {}}`
- Response: `{"id": 1, "result": ...}` or `{"id": 1, "error": {"code": "...", "message": "..."}}`
- Event notification (after `events.subscribe`): `{"event": "agent.status.changed", "params": ...}`

Supported methods:

| Method | Params | Description |
| --- | --- | --- |
| `ping` | `{}` | Health check, Host API version, and subscribed events |
| `status` | `{ includeStatus?, workspaceId? }` | Combined `workspace.list`, `agents.list`, and `recentEvents` |
| `workspace.list` | `{ includeStatus? }` | Wraps Orca `workspace.list` |
| `agents.list` | `{ workspaceId? }` | Wraps Orca `agents.list` |
| `terminal.list` | `{ workspaceId }` | Wraps Orca `terminal.list` |
| `terminal.read` | `{ terminalId, maxLines? }` | Wraps Orca `terminal.read` (`maxLines` 1..2000) |
| `terminal.sendText` | `{ terminalId, text, enter? }` | Wraps Orca `terminal.sendText` |
| `events.subscribe` | `{ events? }` | Subscribes the socket connection to live Orca events |

## Setup

### Orca side

Load `plugins/orca/orca-plugin` in Orca as a local/development plugin (requires Orca `>= 1.4.260` / Host API `1.10`) and approve the requested capabilities (`workspace:read`, `agent:read`, `terminal:read`, `terminal:send`).

### Rex side

In `~/.config/rex/init.lua`:

```lua
dofile(os.getenv("HOME") .. "/Code/rex-tui/plugins/orca/rex-plugin/init.lua").setup({
  -- Optional keybindings:
  keys = {
    orca_status = "alt+o",
  },
})
```

Actions exposed in Rex:

- `orca_status` — list Orca workspaces, active agents, and recent events
- `orca_read` — read recent output from an Orca terminal (`terminal_id`, `max_lines`)
- `orca_send` — send text/commands to an Orca terminal (`terminal_id`, `text`, `enter`)

When Orca is not running (socket absent), all actions return `{ ok = false, available = false, noop = true }` without errors.

## Testing

```bash
# Orca plugin unit + Unix socket tests
bun test --cwd plugins/orca/orca-plugin

# Rex Lua plugin unit tests (Lua 5.1 / LuaJIT)
lua5.1 plugins/orca/rex-plugin/tests/test_rex_orca.lua
luajit plugins/orca/rex-plugin/tests/test_rex_orca.lua
```
