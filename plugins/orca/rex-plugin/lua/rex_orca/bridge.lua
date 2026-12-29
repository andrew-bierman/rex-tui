local json = require("rex_orca.json")

local M = {}

local next_request_id = 0

local PYTHON_UNIX_RPC = [[
import socket, sys
sock_path, payload = sys.argv[1], sys.argv[2]
timeout = float(sys.argv[3]) if len(sys.argv) > 3 else 5.0
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(timeout)
s.connect(sock_path)
s.sendall((payload + "\n").encode("utf-8"))
buf = b""
while b"\n" not in buf:
    chunk = s.recv(65536)
    if not chunk:
        break
    buf += chunk
s.close()
sys.stdout.write(buf.split(b"\n", 1)[0].decode("utf-8"))
]]

local function shell_quote(s)
  return "'" .. tostring(s):gsub("'", "'\\''") .. "'"
end

function M.resolve_socket_path(opts)
  if type(opts) == "table" and type(opts.socket_path) == "string" and opts.socket_path ~= "" then
    return opts.socket_path
  end
  local explicit = os.getenv("REX_ORCA_SOCKET")
  if type(explicit) == "string" and explicit ~= "" then
    return explicit
  end
  local runtime_dir = os.getenv("XDG_RUNTIME_DIR")
  if type(runtime_dir) == "string" and runtime_dir ~= "" then
    return runtime_dir .. "/rex-orca.sock"
  end
  local home = os.getenv("HOME") or ""
  return home .. "/.cache/rex-orca/bridge.sock"
end

function M.socket_exists(socket_path)
  if type(socket_path) ~= "string" or socket_path == "" then
    return false
  end
  if type(rex) == "table" and rex.exec ~= nil then
    local res = rex.exec({ "/bin/test", "-S", socket_path }, { timeout = 2 })
    return res ~= nil and res.code == 0
  end
  local rc = os.execute("test -S " .. shell_quote(socket_path) .. " >/dev/null 2>&1")
  return rc == 0 or rc == true
end

function M.default_transport(socket_path, request_line, opts)
  if not M.socket_exists(socket_path) then
    return nil, "orca socket not found: " .. tostring(socket_path), false
  end

  local timeout = (type(opts) == "table" and tonumber(opts.timeout)) or 5
  local has_luasocket, unix_mod = pcall(require, "socket.unix")
  if has_luasocket and type(unix_mod) == "function" then
    local sock = unix_mod()
    if sock.settimeout then
      sock:settimeout(timeout)
    end
    local ok, cerr = sock:connect(socket_path)
    if not ok then
      return nil, "failed to connect to orca socket: " .. tostring(cerr), false
    end
    sock:send(request_line .. "\n")
    local line, rerr = sock:receive("*l")
    sock:close()
    if not line then
      return nil, "failed to read response from orca socket: " .. tostring(rerr), true
    end
    return line, nil, true
  end

  if type(rex) == "table" and rex.exec ~= nil then
    local res, xerr = rex.exec(
      { "python3", "-c", PYTHON_UNIX_RPC, socket_path, request_line, tostring(timeout) },
      { timeout = timeout + 2 }
    )
    if not res then
      return nil, "orca socket transport error: " .. tostring(xerr), false
    end
    if res.code ~= 0 then
      local msg = (res.stderr and res.stderr ~= "") and res.stderr or ("exit " .. tostring(res.code))
      return nil, "orca socket error: " .. msg, false
    end
    return res.stdout or "", nil, true
  end

  local cmd = "python3 -c " .. shell_quote(PYTHON_UNIX_RPC)
    .. " " .. shell_quote(socket_path)
    .. " " .. shell_quote(request_line)
    .. " " .. shell_quote(tostring(timeout))
  local pipe = io.popen(cmd, "r")
  if not pipe then
    return nil, "failed to spawn python3 unix socket helper", false
  end
  local out = pipe:read("*a")
  pipe:close()
  if not out or out == "" then
    return nil, "empty response from orca socket", false
  end
  return out, nil, true
end

function M.call(method, params, opts)
  opts = type(opts) == "table" and opts or {}
  local socket_path = M.resolve_socket_path(opts)
  next_request_id = next_request_id + 1

  local request_line = json.encode({
    id = next_request_id,
    method = method,
    params = params or {},
  })

  local transport = opts.transport or M.default_transport
  local raw, terr, available = transport(socket_path, request_line, opts)
  if not raw then
    return {
      ok = false,
      available = available == true,
      reason = terr or "orca socket unavailable",
      socket_path = socket_path,
    }
  end

  local ok_dec, decoded = pcall(json.decode, raw)
  if not ok_dec or type(decoded) ~= "table" then
    return {
      ok = false,
      available = true,
      reason = "invalid JSON response from orca bridge",
      socket_path = socket_path,
    }
  end

  if type(decoded.error) == "table" then
    return {
      ok = false,
      available = true,
      error = decoded.error,
      reason = decoded.error.message or decoded.error.code or "orca rpc error",
      socket_path = socket_path,
    }
  end

  return {
    ok = true,
    available = true,
    result = decoded.result,
    socket_path = socket_path,
  }
end

return M
