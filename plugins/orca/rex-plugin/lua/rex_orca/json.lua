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

-- Largest gapped array written out with "null" holes.
local MAX_SPARSE_LENGTH = 10000

-- Returns the length of a table whose keys are all positive integers, or nil.
-- Gaps are allowed because decoding "[1,null,3]" leaves index 2 empty.
local function array_length(tbl)
  local count = 0
  local max_idx = 0
  for k, _ in pairs(tbl) do
    if type(k) ~= "number" or k < 1 or math.floor(k) ~= k then
      return nil
    end
    count = count + 1
    if k > max_idx then
      max_idx = k
    end
  end
  if count ~= max_idx and max_idx > MAX_SPARSE_LENGTH then
    error("cannot encode sparse array to JSON", 0)
  end
  return max_idx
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
    local length = array_length(val)
    if length then
      local parts = {}
      for i = 1, length do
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

local MAX_DEPTH = 128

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
        if #hex ~= 4 or not hex:match("^[0-9a-fA-F]+$") then
          error("invalid unicode escape in JSON string", 0)
        end
        local code = tonumber(hex, 16)
        local width = 6
        if code >= 0xD800 and code <= 0xDFFF then
          -- Characters above U+FFFF arrive as a high and low surrogate pair.
          local low = s:sub(i + 6, i + 11):match("^\\u([dD][c-fC-F]%x%x)$")
          if code >= 0xDC00 or not low then
            error("unpaired surrogate in JSON string", 0)
          end
          code = 0x10000 + (code - 0xD800) * 0x400 + (tonumber(low, 16) - 0xDC00)
          width = 12
        end
        if code < 128 then
          out[#out + 1] = string.char(code)
        elseif code < 2048 then
          out[#out + 1] = string.char(
            192 + math.floor(code / 64),
            128 + (code % 64)
          )
        elseif code < 65536 then
          out[#out + 1] = string.char(
            224 + math.floor(code / 4096),
            128 + (math.floor(code / 64) % 64),
            128 + (code % 64)
          )
        else
          out[#out + 1] = string.char(
            240 + math.floor(code / 262144),
            128 + (math.floor(code / 4096) % 64),
            128 + (math.floor(code / 64) % 64),
            128 + (code % 64)
          )
        end
        i = i + width
      else
        error("invalid JSON escape: \\" .. esc, 0)
      end
    else
      local next_special = s:find('[%z\1-\31\\"]', i)
      if not next_special then
        error("unterminated JSON string", 0)
      end
      local special = s:sub(next_special, next_special)
      if special ~= '"' and special ~= "\\" then
        error("unescaped control character in JSON string at " .. tostring(next_special), 0)
      end
      out[#out + 1] = s:sub(i, next_special - 1)
      i = next_special
    end
  end
  error("unterminated JSON string", 0)
end

local function decode_number(s, pos)
  local i = pos
  if s:sub(i, i) == "-" then
    i = i + 1
  end
  local first = s:sub(i, i)
  if first == "0" then
    i = i + 1
    local after_zero = s:sub(i, i)
    if after_zero >= "0" and after_zero <= "9" then
      error("invalid JSON number (leading zero) at " .. tostring(pos), 0)
    end
  elseif first >= "1" and first <= "9" then
    local _, int_end = s:find("^%d+", i)
    i = int_end + 1
  else
    error("invalid JSON number at " .. tostring(pos), 0)
  end

  if s:sub(i, i) == "." then
    local _, frac_end = s:find("^%d+", i + 1)
    if not frac_end then
      error("invalid JSON number (missing fraction digits) at " .. tostring(pos), 0)
    end
    i = frac_end + 1
  end

  local exp = s:sub(i, i)
  if exp == "e" or exp == "E" then
    i = i + 1
    local sign = s:sub(i, i)
    if sign == "+" or sign == "-" then
      i = i + 1
    end
    local _, exp_end = s:find("^%d+", i)
    if not exp_end then
      error("invalid JSON number (missing exponent digits) at " .. tostring(pos), 0)
    end
    i = exp_end + 1
  end

  local num_str = s:sub(pos, i - 1)
  local num = tonumber(num_str)
  if not num then
    error("invalid JSON number: " .. num_str, 0)
  end
  return num, i
end

local function decode_array(s, pos, depth)
  if depth > MAX_DEPTH then
    error("JSON nesting exceeds maximum depth", 0)
  end
  local arr = {}
  local i = skip_ws(s, pos + 1)
  if s:sub(i, i) == "]" then
    return arr, i + 1
  end
  local idx = 0
  while true do
    local val
    val, i = decode_value(s, i, depth)
    idx = idx + 1
    arr[idx] = val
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

local function decode_object(s, pos, depth)
  if depth > MAX_DEPTH then
    error("JSON nesting exceeds maximum depth", 0)
  end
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
    val, i = decode_value(s, i, depth)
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

decode_value = function(s, pos, depth)
  local i = skip_ws(s, pos)
  local ch = s:sub(i, i)
  if ch == '"' then
    return decode_string(s, i)
  elseif ch == "{" then
    return decode_object(s, i, depth + 1)
  elseif ch == "[" then
    return decode_array(s, i, depth + 1)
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
  local val, next_pos = decode_value(text, 1, 0)
  local tail = skip_ws(text, next_pos)
  if tail <= #text then
    error("trailing characters after JSON at " .. tostring(tail), 0)
  end
  return val
end

return M
