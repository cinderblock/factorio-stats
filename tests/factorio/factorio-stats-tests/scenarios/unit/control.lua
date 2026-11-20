-- Unit tests for the pure modules of factorio-stats, run inside the real game's Lua.

local harness = require('__factorio-stats-tests__.lib.harness')
local counts = require('__factorio-stats__.scripts.counts')
local kinds = require('__factorio-stats__.scripts.kinds')
local output = require('__factorio-stats__.scripts.output')
local collect = require('__factorio-stats__.scripts.collect')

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

test('entries: union of non-zero, sorted', function()
  local list = counts.entries({ normal = { b = 1, z = 0 }, rare = { a = 2 } }, { normal = { a = 1, b = 4 } })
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

test('output: segment header first, then records, rolled by size', function()
  local writes = {}
  local out = output.new({
    write = function(path, data)
      writes[#writes + 1] = { path = path, data = data }
    end,
    encode = helpers.table_to_json,
    world = 'w',
    session = 42,
    max_bytes = 110,
  })
  out:emit({ type = 'a', tick = 42 })
  out:emit({ type = 'b', tick = 43 })
  eq(writes[1].path, 'factorio-stats/w/000000000042-0001.jsonl')
  eq(helpers.json_to_table(writes[1].data).type, 'segment')
  eq(helpers.json_to_table(writes[1].data).protocol, output.PROTOCOL)
  eq(helpers.json_to_table(writes[2].data).type, 'a')
  -- Header + two records exceed 110 bytes, so the next record starts segment 2.
  out:emit({ type = 'c', tick = 44 })
  local last = writes[#writes]
  eq(last.path, 'factorio-stats/w/000000000042-0002.jsonl')
  eq(helpers.json_to_table(writes[#writes - 1].data).type, 'segment')
  eq(helpers.json_to_table(last.data).type, 'c')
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

script.on_event(defines.events.on_tick, function()
  script.on_event(defines.events.on_tick, nil)
  script.finish_test(harness.run())
end)
