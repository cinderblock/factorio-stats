-- JSON encoding in plain Lua. helpers.table_to_json converts the whole table into the engine's own
-- representation first, which made it the largest single cost of collecting every second; building the
-- string directly is several times cheaper.
--
-- Tables with a value at index 1 are arrays (1..#t); all others, including empty ones, are objects, matching
-- helpers.table_to_json. Numbers must be finite.

local json = {}

local concat, format, tostring, type, pairs = table.concat, string.format, tostring, type, pairs

local escapes = { ['"'] = '\\"', ['\\'] = '\\\\', ['\b'] = '\\b', ['\f'] = '\\f', ['\n'] = '\\n', ['\r'] = '\\r', ['\t'] = '\\t' }

local function escape_char(c)
  return escapes[c] or format('\\u%04x', c:byte())
end

local function quote(s)
  if s:find('[%c"\\]') then
    s = s:gsub('[%c"\\]', escape_char)
  end
  return '"' .. s .. '"'
end

local function number(n)
  -- %.17g round-trips every double; integers (the common case) print without an exponent or fraction.
  if n == math.floor(n) and n > -1e15 and n < 1e15 then
    return format('%d', n)
  end
  return format('%.17g', n)
end

local encode_into

local function value(buf, n, v)
  local t = type(v)
  if t == 'string' then
    n = n + 1
    buf[n] = quote(v)
  elseif t == 'number' then
    n = n + 1
    buf[n] = number(v)
  elseif t == 'boolean' then
    n = n + 1
    buf[n] = v and 'true' or 'false'
  elseif t == 'table' then
    n = encode_into(buf, n, v)
  else
    error('cannot encode ' .. t .. ' as JSON')
  end
  return n
end

encode_into = function(buf, n, tbl)
  if tbl[1] ~= nil then
    n = n + 1
    buf[n] = '['
    for i = 1, #tbl do
      if i > 1 then
        n = n + 1
        buf[n] = ','
      end
      n = value(buf, n, tbl[i])
    end
    n = n + 1
    buf[n] = ']'
    return n
  end
  n = n + 1
  buf[n] = '{'
  local first = true
  for k, v in pairs(tbl) do
    n = n + 1
    buf[n] = first and quote(tostring(k)) .. ':' or ',' .. quote(tostring(k)) .. ':'
    first = false
    n = value(buf, n, v)
  end
  n = n + 1
  buf[n] = '}'
  return n
end

--- @param tbl table
--- @return string
function json.encode(tbl)
  local buf = {}
  encode_into(buf, 0, tbl)
  return concat(buf)
end

return json
