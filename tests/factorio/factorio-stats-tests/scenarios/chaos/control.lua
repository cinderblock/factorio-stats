-- Tests for the factorio-control-chaos example: its manifest passes factorio-control's checks, its actions are
-- gated as admin actions, and its handlers do what they say on a real map.
--
-- Web admin actions are off by default and only factorio-control can change its own settings, so the handlers
-- are called directly here, with arguments validated by factorio-control's own code (as a request would be).

local harness = require('__factorio-stats-tests__.lib.harness')
local params = require('__factorio-control__.scripts.params')

local test, eq, ok = harness.test, harness.eq, harness.ok

local INTERFACE = 'fctl-chaos'

local function manifest()
  return remote.call(INTERFACE, 'factorio_control_manifest')
end

--- Validate args against the action's declared params, then run it, as factorio-control would.
local function run(action, args)
  local spec = assert(params.check_spec(manifest().actions[action].params))
  local checked = assert(params.validate(spec, args))
  return remote.call(INTERFACE, 'factorio_control_action', action, checked, { actor = { principal = 'test', role = 'admin' } })
end

local function ack(action, role)
  local batch = { v = 1, batch = { { id = action .. role, action = action, args = {}, actor = { principal = 'test', role = role } } } }
  return remote.call('factorio-control', 'handle_batch', helpers.table_to_json(batch)).acks[1]
end

test('chaos: registered without errors', function()
  local s = remote.call('factorio-control', 'status')
  eq(s.errors, 0)
  eq(s.actions, 10, '8 built-ins + attack + meteor')
  eq(s.events, 2)
end)

test('chaos: admin only, and off until in-game admins allow it', function()
  for _, action in ipairs({ 'fctl-chaos.attack', 'fctl-chaos.meteor' }) do
    eq(ack(action, 'player').code, 'forbidden', action)
    eq(ack(action, 'admin').code, 'disabled_in_game', action)
  end
end)

test('chaos: arguments are checked before the handler runs', function()
  local spec = assert(params.check_spec(manifest().actions.attack.params))
  local _, err = params.validate(spec, { count = 51, position = { 0, 0 } })
  ok(err and err:find('count'), tostring(err))
  _, err = params.validate(spec, { size = 'huge', position = { 0, 0 } })
  ok(err and err:find('size'), tostring(err))
  local okay, message = pcall(run, 'attack', {})
  eq(okay, false)
  ok(tostring(message):find('give a position or a player'), tostring(message))
end)

test('chaos: attack spawns a group of enemies and sends it', function()
  local surface = game.surfaces.nauvis
  local before = surface.count_entities_filtered({ force = 'enemy', type = 'unit' })
  local r = run('attack', { position = { x = 0, y = 0 }, count = 5, distance = 30, kind = 'spitter' })
  eq(r.spawned, 5)
  eq(r.enemy, 'small-spitter')
  eq(surface.count_entities_filtered({ force = 'enemy', name = 'small-spitter' }) - before, 5)
  local distance = math.sqrt(r.from.x ^ 2 + r.from.y ^ 2)
  ok(math.abs(distance - 30) < 0.01, 'spawned 30 tiles away, got ' .. distance)
  local unit = surface.find_entities_filtered({ force = 'enemy', name = 'small-spitter', limit = 1 })[1]
  local group = unit.commandable.parent_group
  ok(group, 'in a unit group')
  eq(group.command.type, defines.command.attack_area)
end)

test('chaos: meteor damages what it hits and leaves a rock', function()
  local surface = game.surfaces.nauvis
  local chest = assert(surface.create_entity({ name = 'wooden-chest', position = { 60, 60 }, force = 'player' }))
  local wall = assert(surface.create_entity({ name = 'stone-wall', position = { 61, 60 }, force = 'player' }))
  local wall_health = wall.health
  local r = run('meteor', { position = { x = 60, y = 60 }, size = 5 })
  ok(r.hit >= 2, 'hit ' .. r.hit)
  eq(r.rock, true)
  ok(not chest.valid, 'the wooden chest (100 HP) is destroyed by 200 damage')
  ok(wall.valid and wall.health < wall_health, 'the wall is damaged')
  eq(surface.count_entities_filtered({ name = 'huge-rock', position = { 60, 60 }, radius = 8 }), 1)
end)

script.on_init(function()
  local surface = game.surfaces.nauvis
  surface.request_to_generate_chunks({ 0, 0 }, 4)
  surface.force_generate_chunk_requests()
end)

script.on_event(defines.events.on_tick, function()
  script.finish_test(harness.run())
end)
