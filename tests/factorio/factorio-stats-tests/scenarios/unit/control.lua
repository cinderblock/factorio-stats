-- Unit tests for the pure modules of factorio-stats, run inside the real game's Lua.

local harness = require('__factorio-stats-tests__.lib.harness')
local counts = require('__factorio-stats__.scripts.counts')
local kinds = require('__factorio-stats__.scripts.kinds')
local output = require('__factorio-stats__.scripts.output')
local collect = require('__factorio-stats__.scripts.collect')
local backfill = require('__factorio-stats__.scripts.backfill')
local json = require('__factorio-stats__.scripts.json')

local test, eq = harness.test, harness.eq

test('diff: no previous returns everything', function()
  local cur = { normal = { a = 1, b = 2 } }
  eq(counts.diff(nil, cur), cur)
end)

test('diff: unchanged returns nil', function()
  eq(counts.diff({ normal = { a = 1 } }, { normal = { a = 1 } }), nil)
end)

test('diff: only changed entries, per quality', function()
  local prev = { normal = { a = 1, b = 2 }, rare = { a = 5 } }
  local cur = { normal = { a = 1, b = 3, c = 1 }, rare = { a = 5 }, epic = { a = 1 } }
  eq(counts.diff(prev, cur), { normal = { b = 3, c = 1 }, epic = { a = 1 } })
end)

test('diff: entries missing from current are not changes', function()
  eq(counts.diff({ normal = { a = 1 } }, {}), nil)
end)

test('entries: union of non-zero', function()
  local list = counts.entries({ normal = { b = 1, z = 0 }, rare = { a = 2 } }, { normal = { a = 1, b = 4 } })
  table.sort(list, function(x, y)
    return x.name .. x.quality < y.name .. y.quality
  end)
  eq(list, {
    { name = 'a', quality = 'normal' },
    { name = 'a', quality = 'rare' },
    { name = 'b', quality = 'normal' },
  })
end)

test('trim: drops trailing zeros only', function()
  eq(counts.trim({ 0, 1, 0, 2, 0, 0 }), { 0, 1, 0, 2 })
  eq(counts.trim({ 0, 0 }), {})
end)

test('useful_precisions: young game reads only the finest', function()
  local names = {}
  for _, p in ipairs(kinds.useful_precisions(1000)) do
    names[#names + 1] = p.name
  end
  eq(names, { 'one_hour' })
end)

test('useful_precisions: each coarser level only when the finer one cannot reach the start', function()
  local names = {}
  -- 20 hours: one_hour covers 1h, ten_hours covers 10h, fifty_hours is needed for the rest.
  for _, p in ipairs(kinds.useful_precisions(20 * 216000)) do
    names[#names + 1] = p.name
  end
  eq(names, { 'one_hour', 'ten_hours', 'fifty_hours' })
end)

test('precision spans match the game', function()
  for _, p in ipairs(kinds.precisions) do
    harness.ok(defines.flow_precision_index[p.name] ~= nil, 'unknown precision ' .. p.name)
  end
end)

test('kinds: every statistics getter returns flow statistics', function()
  local surface = game.surfaces[1]
  for _, kind in ipairs(kinds.list) do
    local stats = kind.get(game.forces.player, surface)
    -- Item statistics are a subclass (LuaItemProductionFlowStatistics) in 2.1.
    harness.ok(stats.object_name:find('FlowStatistics$'), kind.name .. ' gave ' .. stats.object_name)
  end
end)

local function lines(data)
  local list = {}
  for line in data:gmatch('[^\n]+') do
    list[#list + 1] = helpers.json_to_table(line)
  end
  return list
end

test('output: buffered until flushed, segment header first, rolled by size', function()
  local writes = {}
  local out = output.new({
    write = function(path, data)
      writes[#writes + 1] = { path = path, data = data }
    end,
    encode = json.encode,
    world = 'w',
    session = 42,
    max_bytes = 110,
  })
  out:emit({ type = 'a', tick = 42 })
  out:emit({ type = 'b', tick = 43 })
  eq(#writes, 0, 'nothing written before a flush')
  out:flush()
  eq(#writes, 1, 'one write for everything buffered')
  eq(writes[1].path, 'factorio-stats/w/000000000042-0001.jsonl')
  local first = lines(writes[1].data)
  eq(first[1].type, 'segment')
  eq(first[1].protocol, output.PROTOCOL)
  eq({ first[2].type, first[3].type }, { 'a', 'b' })
  -- Header + two records exceed 110 bytes, so the next record starts segment 2.
  out:emit({ type = 'c', tick = 44 })
  out:flush()
  eq(#writes, 2)
  eq(writes[2].path, 'factorio-stats/w/000000000042-0002.jsonl')
  local second = lines(writes[2].data)
  eq({ second[1].type, second[2].type }, { 'segment', 'c' })
  out:flush()
  eq(#writes, 2, 'flushing an empty buffer writes nothing')
end)

test('json: round-trips through the game parser', function()
  local cases = {
    { type = 'flow', tick = 7, full = false, input = { normal = { ['iron-plate'] = 5, water = 0.5 } }, output = {} },
    { list = { 1, -3, 0.1, 1 / 3, 2 ^ 53, 1e20 }, nested = { { a = true }, { b = false } } },
    { s = 'quote " backslash \\ newline \n tab \t control \1 utf-8 é' },
  }
  for _, case in ipairs(cases) do
    eq(helpers.json_to_table(json.encode(case)), case)
  end
end)

test('json: empty tables are objects, like table_to_json', function()
  eq(json.encode({}), helpers.table_to_json({}))
  eq(json.encode({ a = {} }), '{"a":{}}')
end)

test('backfill: reads input then output within the budget, resuming across calls', function()
  local calls = {}
  local function get(category, i)
    calls[#calls + 1] = category .. i
    return category == 'input' and i or 10 * i
  end
  local read, used, done = backfill.read_entry(nil, 720, 3, 4, get)
  eq({ used, done }, { 4, false })
  read, used, done = backfill.read_entry(read, 720, 3, 4, get)
  eq({ used, done }, { 2, true })
  eq(read.input, { 1, 2, 3 })
  eq(read.output, { 10, 20, 30 })
  eq(calls, { 'input1', 'input2', 'input3', 'output1', 'output2', 'output3' })
end)

test('backfill: a sample closing part way restarts the prototype', function()
  local read = backfill.read_entry(nil, 720, 3, 4, function()
    return 1
  end)
  local used, done
  read, used, done = backfill.read_entry(read, 1440, 3, 100, function()
    return 2
  end)
  eq({ used, done, read.anchor }, { 6, true, 1440 })
  eq(read.input, { 2, 2, 2 })
  eq(read.output, { 2, 2, 2 })
end)

test('backfill: anchor is the last closed sample boundary', function()
  eq(backfill.anchor(7200, 720), 6480)
  eq(backfill.anchor(7201, 720), 7200)
  eq(backfill.anchor(0, 720), 0)
end)

test('collect: a cycle drains to exactly zero pending tasks', function()
  collect.reset()
  collect.start_session({ world = 'unit-test', interval = 3600 })
  local queued = collect.pending()
  harness.ok(queued > 4, 'session start queues a cycle, got ' .. queued)
  eq(collect.queue_cycle(), false, 'refuses a second cycle while one is pending')
  collect.step(2)
  eq(collect.pending(), queued - 2)
  collect.step(1000)
  eq(collect.pending(), 0)
  collect.step(1) -- no-op when empty
  eq(collect.pending(), 0)
  eq(collect.queue_cycle(), true)
  eq(collect.pending(), queued)
end)

test('collect: switching sink restarts the session and drops unwritten records', function()
  collect.reset()
  collect.start_session({ world = 'unit-test', interval = 3600 })
  eq(collect.started(), true)
  eq(collect.set_sink('stdout'), true)
  eq(collect.sink(), 'stdout')
  eq(collect.started(), false, 'the next record starts a new session on stdout')
  eq(collect.pending(), 0)
  eq(collect.set_sink('stdout'), false, 'already there')
  eq(collect.set_sink('file'), true)
  eq(pcall(collect.set_sink, 'carrier-pigeon'), false)
  eq(collect.sink(), 'file')
end)

script.on_event(defines.events.on_tick, function()
  script.on_event(defines.events.on_tick, nil)
  script.finish_test(harness.run())
end)
