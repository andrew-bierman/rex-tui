-- Minimal JSON encoder/decoder for Lua 5.1 / LuaJIT.
-- Prefers rex.json when running inside Rex.
local M = {}

local ESCAPE_MAP = {
  ['"'] = '\\"',
  ["\\"] = "\\\\",
  ["\b"] = "\\b",
  ["\f"] = "\\f",
  ["\n"] = "\\n",
  ["\r"] = "\\r",
  ["\t"] = "\\t",
}

local function encode_string(s)
  return '"' .. s:gsub('[%z\1-\31\\"]', function(ch)
    if ESCAPE_MAP[ch] then
      return ESCAPE_MAP[ch]
    end
    return string.format("\\u%04x", string.byte(ch))
  end) .. '"'
end

local function is_array(tbl)
  local count = 0
  local max_idx = 0
  for k, _ in pairs(tbl) do
    if type(k) ~= "number" or k < 1 or math.floor(k) ~= k then
      return false
    end
    count = count + 1
    if k > max_idx then
      max_idx = k
    end
  end
  return count == max_idx
end

local function encode_value(val, seen)
  local t = type(val)
  if val == nil then
    return "null"
  elseif t == "boolean" then
    return val and "true" or "false"
  elseif t == "number" then
    if val ~= val or val == math.huge or val == -math.huge then
      error("cannot encode non-finite number to JSON", 0)
    end
    return tostring(val)
  elseif t == "string" then
    return encode_string(val)
  elseif t == "table" then
    if seen[val] then
      error("cannot encode circular table to JSON", 0)
    end
    seen[val] = true
    local out
    if is_array(val) then
      local parts = {}
      for i = 1, #val do
        parts[i] = encode_value(val[i], seen)
      end
      out = "[" .. table.concat(parts, ",") .. "]"
    else
      local keys = {}
      for k in pairs(val) do
        if type(k) == "string" then
          keys[#keys + 1] = k
        end
      end
      table.sort(keys)
      local parts = {}
      for _, k in ipairs(keys) do
        parts[#parts + 1] = encode_string(k) .. ":" .. encode_value(val[k], seen)
      end
      out = "{" .. table.concat(parts, ",") .. "}"
    end
    seen[val] = nil
    return out
  else
    error("unsupported JSON type: " .. t, 0)
  end
end

function M.encode(val)
  if type(rex) == "table" and type(rex.json) == "table" and rex.json.encode ~= nil then
    local ok, encoded = pcall(rex.json.encode, val)
    if ok and type(encoded) == "string" then
      return encoded
    end
  end
  return encode_value(val, {})
end

local UNESCAPE_MAP = {
  ['"'] = '"',
  ["\\"] = "\\",
  ["/"] = "/",
  b = "\b",
  f = "\f",
  n = "\n",
  r = "\r",
  t = "\t",
}

local function skip_ws(s, pos)
  local _, next_pos = s:find("^[ \t\r\n]*", pos)
  return (next_pos or (pos - 1)) + 1
end

local decode_value

local function decode_string(s, pos)
  local i = pos + 1
  local out = {}
  local len = #s
  while i <= len do
    local ch = s:sub(i, i)
    if ch == '"' then
      return table.concat(out), i + 1
    elseif ch == "\\" then
      local esc = s:sub(i + 1, i + 1)
      if esc == "" then
        error("unterminated JSON string escape", 0)
      end
      if UNESCAPE_MAP[esc] then
        out[#out + 1] = UNESCAPE_MAP[esc]
        i = i + 2
      elseif esc == "u" then
        local hex = s:sub(i + 2, i + 5)
        local code = tonumber(hex, 16)
        if not code or #hex < 4 then
          error("invalid unicode escape in JSON string", 0)
        end
        if code < 128 then
          out[#out + 1] = string.char(code)
        elseif code < 2048 then
          out[#out + 1] = string.char(
            192 + math.floor(code / 64),
            128 + (code % 64)
          )
        else
          out[#out + 1] = string.char(
            224 + math.floor(code / 4096),
            128 + (math.floor(code / 64) % 64),
            128 + (code % 64)
          )
        end
        i = i + 6
      else
        error("invalid JSON escape: \\" .. esc, 0)
      end
    else
      local next_special = s:find('[\\"]', i)
      if not next_special then
        error("unterminated JSON string", 0)
      end
      out[#out + 1] = s:sub(i, next_special - 1)
      i = next_special
    end
  end
  error("unterminated JSON string", 0)
end

local function decode_number(s, pos)
  local num_str = s:match("^-?%d+%.?%d*[eE]?[+-]?%d*", pos)
  if not num_str or num_str == "" then
    error("invalid JSON number at " .. tostring(pos), 0)
  end
  local num = tonumber(num_str)
  if not num then
    error("invalid JSON number: " .. num_str, 0)
  end
  return num, pos + #num_str
end

local function decode_array(s, pos)
  local arr = {}
  local i = skip_ws(s, pos + 1)
  if s:sub(i, i) == "]" then
    return arr, i + 1
  end
  while true do
    local val
    val, i = decode_value(s, i)
    arr[#arr + 1] = val
    i = skip_ws(s, i)
    local sep = s:sub(i, i)
    if sep == "]" then
      return arr, i + 1
    elseif sep == "," then
      i = skip_ws(s, i + 1)
    else
      error("expected ',' or ']' in JSON array at " .. tostring(i), 0)
    end
  end
end

local function decode_object(s, pos)
  local obj = {}
  local i = skip_ws(s, pos + 1)
  if s:sub(i, i) == "}" then
    return obj, i + 1
  end
  while true do
    if s:sub(i, i) ~= '"' then
      error("expected string key in JSON object at " .. tostring(i), 0)
    end
    local key
    key, i = decode_string(s, i)
    i = skip_ws(s, i)
    if s:sub(i, i) ~= ":" then
      error("expected ':' in JSON object at " .. tostring(i), 0)
    end
    i = skip_ws(s, i + 1)
    local val
    val, i = decode_value(s, i)
    obj[key] = val
    i = skip_ws(s, i)
    local sep = s:sub(i, i)
    if sep == "}" then
      return obj, i + 1
    elseif sep == "," then
      i = skip_ws(s, i + 1)
    else
      error("expected ',' or '}' in JSON object at " .. tostring(i), 0)
    end
  end
end

decode_value = function(s, pos)
  local i = skip_ws(s, pos)
  local ch = s:sub(i, i)
  if ch == '"' then
    return decode_string(s, i)
  elseif ch == "{" then
    return decode_object(s, i)
  elseif ch == "[" then
    return decode_array(s, i)
  elseif ch == "t" and s:sub(i, i + 3) == "true" then
    return true, i + 4
  elseif ch == "f" and s:sub(i, i + 4) == "false" then
    return false, i + 5
  elseif ch == "n" and s:sub(i, i + 3) == "null" then
    return nil, i + 4
  elseif ch == "-" or (ch >= "0" and ch <= "9") then
    return decode_number(s, i)
  else
    error("unexpected character in JSON at " .. tostring(i) .. ": " .. ch, 0)
  end
end

function M.decode(text)
  if type(text) ~= "string" then
    error("json.decode expected string", 0)
  end
  if type(rex) == "table" and type(rex.json) == "table" and rex.json.decode ~= nil then
    local ok, decoded = pcall(rex.json.decode, text)
    if ok then
      return decoded
    end
  end
  local val, next_pos = decode_value(text, 1)
  local tail = skip_ws(text, next_pos)
  if tail <= #text then
    error("trailing characters after JSON at " .. tostring(tail), 0)
  end
  return val
end

return M
