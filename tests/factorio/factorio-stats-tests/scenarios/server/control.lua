-- An idle map for tests that run a real headless server (--start-server-load-scenario) and talk to it over RCON,
-- with helpers for the multiplayer desync tests.

commands.add_command('test-echo', 'Replies with the tick and the parameter.', function(command)
  rcon.print(string.format('tick=%d %s', command.tick, command.parameter or ''))
end)

-- Deliberately desync-prone: game state written from a plain Lua local, which a peer that loaded the save (or
-- heavy mode's reload) has reset to 0. Positive control for the desync tests.
local counter = 0
commands.add_command('test-desync', 'Writes a Lua local into game state (desyncs).', function()
  counter = counter + 1
  storage.counter = counter
  -- Map state, so the multiplayer CRC check (which doesn't cover storage) sees the difference.
  game.surfaces[1].create_entity({ name = 'wooden-chest', position = { counter * 2, 20 }, force = 'player' })
  rcon.print('counter=' .. counter)
end)

-- A mod using the control layer's extension API, so desync tests also exercise external actions.
remote.add_interface('fctl-test', {
  factorio_control_manifest = function()
    return {
      actions = {
        place = { role = 'interact', params = { position = { type = 'position' } } },
      },
    }
  end,
  factorio_control_action = function(action, args)
    if action == 'place' then
      local chest = game.surfaces[1].create_entity({ name = 'wooden-chest', position = args.position, force = 'player' })
      return { placed = chest ~= nil }
    end
  end,
})

local function hash(s)
  local h = 5381
  for i = 1, #s do
    h = (h * 33 + s:byte(i)) % 2147483647
  end
  return h
end

-- Write a hash of factorio-control's storage into the map, so a CRC check catches storage that diverged.
commands.add_command('test-fingerprint', 'Writes a hash of the control mod state into the map.', function()
  local h = hash(remote.call('factorio-control', 'state_digest'))
  storage.fingerprints = (storage.fingerprints or 0) + 1
  local placed = game.surfaces[1].create_entity({
    name = 'wooden-chest',
    position = { h % 200 - 100, -30 - storage.fingerprints },
    force = 'player',
  })
  rcon.print(string.format('fingerprint=%d placed=%s', h, tostring(placed ~= nil)))
end)

commands.add_command('test-crc', 'Forces a multiplayer CRC check.', function()
  game.force_crc()
  rcon.print('crc at ' .. game.tick)
end)

-- A powered web combinator on channel "desync", reading a constant combinator, so the desync tests cover channel
-- outputs and input scans on real entities.
script.on_init(function()
  local surface = game.surfaces[1]
  surface.request_to_generate_chunks({ 0, 0 }, 2)
  surface.force_generate_chunk_requests()
  local function make(name, position)
    return assert(surface.create_entity({ name = name, position = position, force = 'player', raise_built = true }))
  end
  make('electric-energy-interface', { 40, 12 })
  make('substation', { 40, 9 })
  local web = make('fctl-web-combinator', { 40, 6 })
  remote.call('factorio-control', 'configure', web.unit_number, 'desync', 'both')
  local source = make('constant-combinator', { 40, 3 })
  source.get_or_create_control_behavior().add_section().set_slot(1, { value = { type = 'item', name = 'iron-plate', quality = 'normal' }, min = 5 })
  source.get_wire_connector(defines.wire_connector_id.circuit_green, true).connect_to(
    web.get_wire_connector(defines.wire_connector_id.combinator_input_green, true),
    false
  )
end)

