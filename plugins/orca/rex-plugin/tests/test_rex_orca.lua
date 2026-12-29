-- Offline mock-socket unit tests for plugins/orca/rex-plugin (Lua 5.1 / LuaJIT).
local script_dir = (debug and debug.getinfo(1, "S").source or ""):match("^@?(.*)/[^/]*$")
local plugin_root = script_dir and script_dir:match("^(.*)/tests$") or "."

local json = dofile(plugin_root .. "/lua/rex_orca/json.lua")
package.path = plugin_root .. "/lua/?.lua;" .. plugin_root .. "/lua/?/init.lua;" .. package.path
local bridge = require("rex_orca.bridge")
local rex_orca = dofile(plugin_root .. "/init.lua")

local passed = 0
local failed = 0

local function assert_eq(actual, expected, msg)
  if actual ~= expected then
    error(
      string.format("%s: expected %s, got %s", msg or "assert_eq", tostring(expected), tostring(actual)),
      2
    )
  end
end

local function assert_true(val, msg)
  if not val then
    error(msg or "expected truthy value", 2)
  end
end

local function assert_error(fn, expected_pattern, msg)
  local ok, err = pcall(fn)
  if ok then
    error((msg or "assert_error") .. ": expected error, got success", 2)
  end
  if expected_pattern and not tostring(err):find(expected_pattern, 1, true) then
    error(
      string.format(
        "%s: expected error containing %q, got %q",
        msg or "assert_error",
        expected_pattern,
        tostring(err)
      ),
      2
    )
  end
end

local function run_test(name, fn)
  local ok, err = pcall(fn)
  if ok then
    passed = passed + 1
    io.write("✓ " .. name .. "\n")
  else
    failed = failed + 1
    io.stderr:write("✗ " .. name .. ": " .. tostring(err) .. "\n")
  end
end

run_test("json roundtrip handles objects, arrays, escapes, booleans, and numbers", function()
  local input = {
    id = 42,
    method = "terminal.sendText",
    params = {
      terminalId = "term-1",
      text = 'echo "hello\nworld"\t\\ok',
      enter = true,
      tags = { "a", "b", 3 },
    },
  }
  local encoded = json.encode(input)
  local decoded = json.decode(encoded)
  assert_eq(decoded.id, 42, "id")
  assert_eq(decoded.method, "terminal.sendText", "method")
  assert_eq(decoded.params.terminalId, "term-1", "terminalId")
  assert_eq(decoded.params.text, 'echo "hello\nworld"\t\\ok', "text")
  assert_eq(decoded.params.enter, true, "enter")
  assert_eq(decoded.params.tags[1], "a", "tags[1]")
  assert_eq(decoded.params.tags[3], 3, "tags[3]")
end)

run_test("json handles deeply nested arrays and objects with mixed types", function()
  local payload = {
    matrix = {
      { 1, 2, { 3, 4 } },
      { { label = "leaf", flags = { true, false } }, {} },
    },
    meta = {
      nested = {
        counts = { zero = 0, neg = -12.5, sci = 1.25e3 },
        empty = {},
      },
      unicode = "A\195\169\226\152\131",
    },
  }
  local encoded = json.encode(payload)
  local decoded = json.decode(encoded)
  assert_eq(decoded.matrix[1][1], 1, "matrix[1][1]")
  assert_eq(decoded.matrix[1][3][2], 4, "matrix[1][3][2]")
  assert_eq(decoded.matrix[2][1].label, "leaf", "nested object in array")
  assert_eq(decoded.matrix[2][1].flags[1], true, "nested bool true")
  assert_eq(decoded.matrix[2][1].flags[2], false, "nested bool false")
  assert_eq(type(decoded.matrix[2][2]), "table", "empty nested array")
  assert_eq(#decoded.matrix[2][2], 0, "empty nested array len")
  assert_eq(decoded.meta.nested.counts.zero, 0, "zero")
  assert_eq(decoded.meta.nested.counts.neg, -12.5, "negative float")
  assert_eq(decoded.meta.nested.counts.sci, 1250, "scientific notation")
  assert_eq(decoded.meta.unicode, "A\195\169\226\152\131", "utf8 preserved")

  local parsed = json.decode(
    ' { "a" : [ { "b" : [ [ 1, -0, 2.5e-1 ], {} ] }, [] ], "u" : "\\u0041\\u00e9\\u2603" } '
  )
  assert_eq(parsed.a[1].b[1][1], 1, "parsed nested int")
  assert_eq(parsed.a[1].b[1][2], 0, "parsed -0")
  assert_eq(parsed.a[1].b[1][3], 0.25, "parsed negative exponent")
  assert_eq(type(parsed.a[1].b[2]), "table", "parsed empty object in nested array")
  assert_eq(type(parsed.a[2]), "table", "parsed empty inner array")
  assert_eq(parsed.u, "A\195\169\226\152\131", "unicode escapes decoded")
end)

run_test("json handles null encoding and decoding in scalars, objects, and arrays", function()
  assert_eq(json.encode(nil), "null", "encode nil -> null")
  assert_eq(json.decode("null"), nil, "decode top-level null")
  assert_eq(json.decode("  null\n "), nil, "decode whitespace-padded null")

  local obj = json.decode('{"id":null,"ok":true,"nested":{"missing":null,"present":"yes"}}')
  assert_eq(obj.id, nil, "object null field")
  assert_eq(obj.ok, true, "object non-null field")
  assert_eq(obj.nested.missing, nil, "nested object null field")
  assert_eq(obj.nested.present, "yes", "nested object present field")

  local arr = json.decode('[1, null, 3, null, {"x": null, "y": [null, "tail"]}]')
  assert_eq(arr[1], 1, "array index 1")
  assert_eq(arr[2], nil, "array null preserves index 2")
  assert_eq(arr[3], 3, "array index 3 not shifted by null")
  assert_eq(arr[4], nil, "array null preserves index 4")
  assert_eq(arr[5].x, nil, "object null inside array")
  assert_eq(arr[5].y[1], nil, "leading null in nested array preserves index 1")
  assert_eq(arr[5].y[2], "tail", "element after leading null stays at index 2")
end)

run_test("json re-encodes null holes and decodes surrogate pairs", function()
  assert_eq(json.encode(json.decode('[1,null,3]')), '[1,null,3]', "middle hole round trip")
  assert_eq(json.encode(json.decode('[null,"tail"]')), '[null,"tail"]', "leading hole round trip")
  assert_error(function() json.encode({ [1000000] = true }) end, "sparse array", "huge gap")
  assert_eq(json.decode('"\\ud83d\\ude00"'), "\240\159\152\128", "surrogate pair to UTF-8")
  assert_error(function() json.decode('"\\ud83d"') end, "unpaired surrogate", "lone high")
  assert_error(function() json.decode('"\\ude00"') end, "unpaired surrogate", "lone low")
end)

run_test("json rejects malformed inputs and invalid encode values", function()
  assert_error(function() json.decode(nil) end, "expected string", "decode nil")
  assert_error(function() json.decode(123) end, "expected string", "decode number")
  assert_error(function() json.decode("") end, "unexpected character", "empty string")
  assert_error(function() json.decode("   \t\n ") end, "unexpected character", "whitespace only")

  local malformed_cases = {
    { "123 456", "trailing characters", "trailing number" },
    { '{"a":1} extra', "trailing characters", "trailing token after object" },
    { "truefalse", "trailing characters", "glued literals" },
    { "nullx", "trailing characters", "trailing char after null" },
    { "tru", "unexpected character", "truncated true" },
    { "fals", "unexpected character", "truncated false" },
    { "nul", "unexpected character", "truncated null" },
    { '"unterminated', "unterminated JSON string", "unterminated string" },
    { '"dangling\\', "unterminated JSON string escape", "dangling backslash" },
    { '"bad\\xescape"', "invalid JSON escape", "invalid escape" },
    { '"\\u12"', "invalid unicode escape", "short unicode escape" },
    { '"\\uZZZZ"', "invalid unicode escape", "non-hex unicode escape" },
    { '"\\u-123"', "invalid unicode escape", "signed unicode escape" },
    { '"raw\nnewline"', "unescaped control character", "raw newline in string" },
    { "-", "invalid JSON number", "bare minus" },
    { "01", "leading zero", "leading zero" },
    { "-01", "leading zero", "negative leading zero" },
    { "1.", "missing fraction digits", "trailing decimal point" },
    { "1.e2", "missing fraction digits", "dot before exponent" },
    { "1e", "missing exponent digits", "dangling exponent" },
    { "1e+", "missing exponent digits", "dangling exponent sign" },
    { ".5", "unexpected character", "leading dot" },
    { "+1", "unexpected character", "leading plus" },
    { "[1, 2", "expected ',' or ']'", "unclosed array" },
    { "[1,]", "unexpected character", "trailing comma in array" },
    { "[,1]", "unexpected character", "leading comma in array" },
    { "[1 2]", "expected ',' or ']'", "missing comma in array" },
    { '{"a": 1', "expected ',' or '}'", "unclosed object" },
    { '{"a": 1,}', "expected string key", "trailing comma in object" },
    { '{a: 1}', "expected string key", "unquoted object key" },
    { '{"a" 1}', "expected ':'", "missing colon in object" },
    { '{"a":}', "unexpected character", "missing value in object" },
    { '{"a": 1 "b": 2}', "expected ',' or '}'", "missing comma in object" },
    { string.rep("[", 130) .. string.rep("]", 130), "maximum depth", "excessive array nesting" },
    { string.rep('{"a":', 130) .. "1" .. string.rep("}", 130), "maximum depth", "excessive object nesting" },
  }

  for _, case in ipairs(malformed_cases) do
    assert_error(function() json.decode(case[1]) end, case[2], case[3])
  end

  local cyclic = {}
  cyclic.self = cyclic
  assert_error(function() json.encode(cyclic) end, "circular table", "encode circular table")
  assert_error(function() json.encode(0 / 0) end, "non-finite number", "encode NaN")
  assert_error(function() json.encode(math.huge) end, "non-finite number", "encode +inf")
  assert_error(function() json.encode(-math.huge) end, "non-finite number", "encode -inf")
  assert_error(function() json.encode(function() end) end, "unsupported JSON type", "encode function")
end)

run_test("resolve_socket_path honors explicit opts and falls back cleanly", function()
  assert_eq(
    bridge.resolve_socket_path({ socket_path = "/custom/bridge.sock" }),
    "/custom/bridge.sock",
    "explicit socket_path"
  )
  local default_path = bridge.resolve_socket_path({})
  assert_true(type(default_path) == "string" and #default_path > 0, "default path non-empty")
end)

run_test("graceful no-op when Orca socket is absent", function()
  local missing_path = "/nonexistent-rex-orca-dir/missing.sock"
  local logs = {}
  _G.rex = {
    log = function(level, msg)
      logs[#logs + 1] = { level = level, msg = msg }
    end,
  }

  local status_res = rex_orca.status({}, { socket_path = missing_path })
  assert_eq(status_res.ok, false, "status ok")
  assert_eq(status_res.available, false, "status available")
  assert_eq(status_res.noop, true, "status noop")
  assert_eq(#status_res.workspaces, 0, "status workspaces empty")
  assert_eq(#status_res.agents, 0, "status agents empty")

  local read_res = rex_orca.read({ terminal_id = "term-1" }, { socket_path = missing_path })
  assert_eq(read_res.ok, false, "read ok")
  assert_eq(read_res.available, false, "read available")
  assert_eq(read_res.noop, true, "read noop")

  local send_res = rex_orca.send({ terminal_id = "term-1", text = "hi" }, { socket_path = missing_path })
  assert_eq(send_res.ok, false, "send ok")
  assert_eq(send_res.available, false, "send available")
  assert_eq(send_res.noop, true, "send noop")
  assert_true(#logs >= 3, "logged unavailable notices")

  _G.rex = nil
end)

run_test("mock-socket transport handles orca_status, orca_read, and orca_send", function()
  local seen_requests = {}
  local function mock_transport(socket_path, request_line)
    local req = json.decode(request_line)
    seen_requests[#seen_requests + 1] = { socket_path = socket_path, req = req }

    if req.method == "status" then
      return json.encode({
        id = req.id,
        result = {
          ok = true,
          api = { major = 1, minor = 10 },
          workspaces = {
            workspaces = {
              { id = "ws-1", name = "feat-79", branch = "feat/79-orca-binding" },
            },
          },
          agents = {
            agents = {
              { terminalId = "term-1", agent = "claude", state = "working" },
            },
          },
          recentEvents = {
            { event = "agent.status.changed", receivedAt = 1000 },
          },
        },
      }), nil, true
    elseif req.method == "terminal.read" then
      return json.encode({
        id = req.id,
        result = {
          lines = { "hello", "world" },
          truncated = false,
        },
      }), nil, true
    elseif req.method == "terminal.sendText" then
      return json.encode({
        id = req.id,
        result = { accepted = true },
      }), nil, true
    end

    return json.encode({
      id = req.id,
      error = { code = "unknown_method", message = "Unknown method" },
    }), nil, true
  end

  local opts = { socket_path = "/mock/rex-orca.sock", transport = mock_transport }

  local st = rex_orca.status({}, opts)
  assert_eq(st.ok, true, "status ok")
  assert_eq(st.available, true, "status available")
  assert_eq(st.workspaces[1].id, "ws-1", "workspace id")
  assert_eq(st.agents[1].terminalId, "term-1", "agent terminalId")
  assert_eq(st.recent_events[1].event, "agent.status.changed", "recent event")

  local rd = rex_orca.read({ terminal_id = "term-1", max_lines = 25 }, opts)
  assert_eq(rd.ok, true, "read ok")
  assert_eq(rd.lines[1], "hello", "read line 1")
  assert_eq(rd.lines[2], "world", "read line 2")
  assert_eq(seen_requests[2].req.params.terminalId, "term-1", "read terminalId param")
  assert_eq(seen_requests[2].req.params.maxLines, 25, "read maxLines param")

  local sd = rex_orca.send({ terminal_id = "term-1", text = "git status", enter = true }, opts)
  assert_eq(sd.ok, true, "send ok")
  assert_eq(sd.accepted, true, "send accepted")
  assert_eq(seen_requests[3].req.params.text, "git status", "send text param")
  assert_eq(seen_requests[3].req.params.enter, true, "send enter param")
end)

run_test("validates max_lines and propagates RPC errors", function()
  local function err_transport(_, request_line)
    local req = json.decode(request_line)
    return json.encode({
      id = req.id,
      error = { code = "capability_denied", message = "terminal:send denied" },
    }), nil, true
  end

  local opts = { socket_path = "/mock/rex-orca.sock", transport = err_transport }

  local bad_read = rex_orca.read({ terminal_id = "term-1", max_lines = 9999 }, opts)
  assert_eq(bad_read.ok, false, "bad max_lines ok")
  assert_eq(bad_read.error.code, "invalid_params", "bad max_lines code")

  local denied = rex_orca.send({ terminal_id = "term-1", text = "rm" }, opts)
  assert_eq(denied.ok, false, "denied ok")
  assert_eq(denied.available, true, "denied available")
  assert_eq(denied.error.code, "capability_denied", "denied code")
end)

run_test("setup registers orca_status, orca_read, and orca_send actions and keybinds", function()
  local actions = {}
  local binds = {}
  _G.rex = {
    action = function(spec)
      actions[spec.name] = spec
    end,
    bind = function(key, action_name)
      binds[action_name] = key
    end,
  }

  local function mock_transport(_, request_line)
    local req = json.decode(request_line)
    return json.encode({
      id = req.id,
      result = { ok = true, workspaces = { workspaces = {} }, agents = { agents = {} } },
    }), nil, true
  end

  rex_orca.setup({
    socket_path = "/mock/rex-orca.sock",
    transport = mock_transport,
    keys = { orca_status = "alt+o" },
  })

  assert_true(actions.orca_status ~= nil, "orca_status registered")
  assert_true(actions.orca_read ~= nil, "orca_read registered")
  assert_true(actions.orca_send ~= nil, "orca_send registered")
  assert_eq(binds.orca_status, "alt+o", "keybind registered")

  local res = actions.orca_status.run({}, {})
  assert_eq(res.ok, true, "orca_status action callable")

  _G.rex = nil
end)

io.write(string.format("\nSummary: %d passed, %d failed\n", passed, failed))
if failed > 0 then
  os.exit(1)
end
