-- Minimal test harness for --test-scenario runs. Results go to stdout as lines prefixed with "TEST ",
-- which the Rust runner (daemon/tests/factorio.rs) collects.

local harness = {}

local tests = {}

function harness.test(name, fn)
  tests[#tests + 1] = { name = name, fn = fn }
end

local function deep_equal(a, b)
  if a == b then
    return true
  end
  if type(a) ~= 'table' or type(b) ~= 'table' then
    return false
  end
  for k, v in pairs(a) do
    if not deep_equal(v, b[k]) then
      return false
    end
  end
  for k in pairs(b) do
    if a[k] == nil then
      return false
    end
  end
  return true
end

function harness.eq(actual, expected, what)
  if not deep_equal(actual, expected) then
    error(
      string.format('%s: expected %s, got %s', what or 'value', serpent.line(expected), serpent.line(actual)),
      2
    )
  end
end

function harness.ok(cond, what)
  if not cond then
    error(what or 'assertion failed', 2)
  end
end

--- Run every registered test. Returns true if all passed.
function harness.run()
  local failed = 0
  for _, t in ipairs(tests) do
    local ok, err = pcall(t.fn)
    if ok then
      print('TEST PASS ' .. t.name)
    else
      failed = failed + 1
      print('TEST FAIL ' .. t.name .. ': ' .. tostring(err))
    end
  end
  print(string.format('TEST SUMMARY %d passed, %d failed', #tests - failed, failed))
  return failed == 0
end

return harness
