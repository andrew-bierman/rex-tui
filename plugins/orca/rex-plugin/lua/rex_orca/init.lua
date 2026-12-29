local bridge = require("rex_orca.bridge")

local M = {}

local function log_info(msg)
  if type(rex) == "table" and rex.log ~= nil then
    rex.log("info", msg)
  end
end

local function merge_opts(base, overrides)
  local merged = {}
  if type(base) == "table" then
    for k, v in pairs(base) do
      merged[k] = v
    end
  end
  if type(overrides) == "table" then
    for k, v in pairs(overrides) do
      merged[k] = v
    end
  end
  return merged
end

local function unavailable_response(res)
  log_info("rex-orca: Orca bridge unavailable (" .. tostring(res.reason) .. ")")
  return {
    ok = false,
    available = false,
    noop = true,
    reason = res.reason,
    socket_path = res.socket_path,
  }
end

local function pick_terminal_id(opts)
  if not (type(rex) == "table" and type(rex.ui) == "table" and rex.ui.pick ~= nil) then
    return nil, "terminal_id is required"
  end

  local ws_res = bridge.call("workspace.list", { includeStatus = true }, opts)
  if not ws_res.ok then
    return nil, ws_res
  end

  local items = {}
  local workspaces = (type(ws_res.result) == "table" and ws_res.result.workspaces) or {}
  for _, ws in ipairs(workspaces) do
    local t_res = bridge.call("terminal.list", { workspaceId = ws.id }, opts)
    if t_res.ok and type(t_res.result) == "table" and type(t_res.result.terminals) == "table" then
      for _, term in ipairs(t_res.result.terminals) do
        items[#items + 1] = {
          id = term.id,
          title = term.title or term.id,
          subtitle = (ws.name or ws.id) .. (ws.branch and (" (" .. ws.branch .. ")") or ""),
        }
      end
    end
  end

  if #items == 0 then
    return nil, { ok = false, available = true, reason = "no Orca terminals found" }
  end

  local picked, why = rex.ui.pick({
    title = "Orca Terminals",
    placeholder = "Choose an Orca terminal",
    items = items,
  })
  if not picked then
    return nil, { ok = false, available = true, cancelled = (why == "cancelled"), reason = tostring(why or "cancelled") }
  end
  return picked, nil
end

function M.status(args, opts)
  args = type(args) == "table" and args or {}
  local params = { includeStatus = true }
  if type(args.workspace_id) == "string" and args.workspace_id ~= "" then
    params.workspaceId = args.workspace_id
  end

  local res = bridge.call("status", params, opts)
  if not res.ok then
    if not res.available then
      local out = unavailable_response(res)
      out.workspaces = {}
      out.agents = {}
      out.recent_events = {}
      return out
    end
    return res
  end

  local payload = type(res.result) == "table" and res.result or {}
  local workspaces = (type(payload.workspaces) == "table" and payload.workspaces.workspaces) or {}
  local agents = (type(payload.agents) == "table" and payload.agents.agents) or {}
  local recent_events = type(payload.recentEvents) == "table" and payload.recentEvents or {}

  return {
    ok = true,
    available = true,
    api = payload.api,
    workspaces = workspaces,
    agents = agents,
    recent_events = recent_events,
    socket_path = res.socket_path,
  }
end

function M.read(args, opts)
  args = type(args) == "table" and args or {}
  local terminal_id = args.terminal_id or args.terminalId
  if type(terminal_id) ~= "string" or terminal_id == "" then
    -- Probe availability first so missing Orca socket always degrades gracefully.
    local ping = bridge.call("ping", {}, opts)
    if not ping.ok and not ping.available then
      return unavailable_response(ping)
    end
    local picked, perr = pick_terminal_id(opts)
    if not picked then
      if type(perr) == "table" then
        return perr
      end
      return {
        ok = false,
        available = true,
        error = { code = "invalid_params", message = tostring(perr) },
        reason = tostring(perr),
      }
    end
    terminal_id = picked
  end

  local params = { terminalId = terminal_id }
  if args.max_lines ~= nil or args.maxLines ~= nil then
    local n = tonumber(args.max_lines or args.maxLines)
    if not n or math.floor(n) ~= n or n < 1 or n > 2000 then
      return {
        ok = false,
        available = true,
        error = { code = "invalid_params", message = "max_lines must be an integer between 1 and 2000" },
        reason = "max_lines must be an integer between 1 and 2000",
      }
    end
    params.maxLines = n
  end

  local res = bridge.call("terminal.read", params, opts)
  if not res.ok and not res.available then
    return unavailable_response(res)
  end
  if not res.ok then
    return res
  end

  local payload = type(res.result) == "table" and res.result or {}
  return {
    ok = true,
    available = true,
    terminal_id = terminal_id,
    lines = payload.lines or {},
    truncated = payload.truncated == true,
    socket_path = res.socket_path,
  }
end

function M.send(args, opts)
  args = type(args) == "table" and args or {}
  local terminal_id = args.terminal_id or args.terminalId
  local text = args.text

  if type(terminal_id) ~= "string" or terminal_id == "" then
    local ping = bridge.call("ping", {}, opts)
    if not ping.ok and not ping.available then
      return unavailable_response(ping)
    end
    local picked, perr = pick_terminal_id(opts)
    if not picked then
      if type(perr) == "table" then
        return perr
      end
      return {
        ok = false,
        available = true,
        error = { code = "invalid_params", message = tostring(perr) },
        reason = tostring(perr),
      }
    end
    terminal_id = picked
  end

  if type(text) ~= "string" then
    if type(rex) == "table" and type(rex.ui) == "table" and rex.ui.input ~= nil then
      local entered, why = rex.ui.input({
        title = "Send to Orca Terminal (" .. terminal_id .. ")",
        placeholder = "Text or command to send",
        confirm = "Send",
      })
      if entered == nil then
        return {
          ok = false,
          available = true,
          cancelled = (why == "cancelled"),
          reason = tostring(why or "cancelled"),
        }
      end
      text = entered
    else
      return {
        ok = false,
        available = true,
        error = { code = "invalid_params", message = "text is required" },
        reason = "text is required",
      }
    end
  end

  local params = { terminalId = terminal_id, text = text }
  if args.enter ~= nil then
    params.enter = args.enter == true
  end

  local res = bridge.call("terminal.sendText", params, opts)
  if not res.ok and not res.available then
    return unavailable_response(res)
  end
  if not res.ok then
    return res
  end

  local payload = type(res.result) == "table" and res.result or {}
  return {
    ok = true,
    available = true,
    terminal_id = terminal_id,
    accepted = payload.accepted == true,
    socket_path = res.socket_path,
  }
end

function M.setup(opts)
  local cfg = merge_opts({}, opts)

  if type(rex) == "table" and rex.action ~= nil then
    rex.action({
      name = "orca_status",
      title = "Orca: Show Workspaces & Agents",
      category = "Orca",
      description = "Query Orca workspaces, active agents, and recent events over the local bridge socket.",
      keywords = "orca agents workspaces status bridge",
      args = { workspace_id = "string?" },
      run = function(_, args)
        return M.status(args, cfg)
      end,
    })

    rex.action({
      name = "orca_read",
      title = "Orca: Read Terminal Output",
      category = "Orca",
      description = "Read recent output lines from an Orca terminal.",
      keywords = "orca terminal read output",
      args = { terminal_id = "string?", max_lines = "number?" },
      run = function(_, args)
        return M.read(args, cfg)
      end,
    })

    rex.action({
      name = "orca_send",
      title = "Orca: Send Text to Terminal",
      category = "Orca",
      description = "Send text or a command to an Orca terminal.",
      keywords = "orca terminal send text prompt",
      args = { terminal_id = "string?", text = "string?", enter = "boolean?" },
      run = function(_, args)
        return M.send(args, cfg)
      end,
    })
  end

  if type(rex) == "table" and type(rex.bind) == "function" then
    for action_name, binding in pairs(cfg.keys or {}) do
      if type(binding) == "string" and binding ~= "" then
        rex.bind(binding, action_name)
      end
    end
  end

  return cfg
end

return M
