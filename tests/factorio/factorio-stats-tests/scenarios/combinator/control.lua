-- Web combinator tests in the real game: inputs summed per channel, outputs set from the web through the
-- decider, blueprint tags, removal. The circuit network updates a tick after a change, so the test is a sequence
-- of steps on later ticks.

local harness = require('__factorio-stats-tests__.lib.harness')

local eq, ok = harness.eq, harness.ok
local w = defines.wire_connector_id
local NAME = 'fctl-web-combinator'

local function surface()
  return game.surfaces[1]
end

local function make(name, position, extra)
  local spec = { name = name, position = position, force = 'player', raise_built = true }
  for k, v in pairs(extra or {}) do
    spec[k] = v
  end
  return assert(surface().create_entity(spec), 'could not create ' .. name)
end

local function constant(position, signal, count)
  local cc = make('constant-combinator', position)
  cc.get_or_create_control_behavior().add_section().set_slot(1, { value = signal, min = count })
  return cc
end

local function wire(a, a_id, b, b_id)
  assert(a.get_wire_connector(a_id, true).connect_to(b.get_wire_connector(b_id, true), false))
end

--- Signals on a network, as { [name] = count }.
local function read(entity, connector)
  local out = {}
  for _, s in pairs(entity.get_signals(connector) or {}) do
    out[s.signal.name .. (s.signal.quality and s.signal.quality ~= 'normal' and ('@' .. s.signal.quality) or '')] =
      s.count
  end
  return out
end

local function batch(...)
  local reply = remote.call(
    'factorio-control',
    'handle_batch',
    helpers.table_to_json({ v = 1, batch = { ... } })
  )
  return reply.acks
end

local seq = 0
local function req(action, args, role)
  seq = seq + 1
  return { id = 'c' .. seq, action = action, args = args, actor = { principal = 'web', role = role or 'interact' } }
end

local function set_outputs(channel, signals, role)
  return batch(req('fctl.signals.set', { channel = channel, signals = signals }, role))[1]
end

local function get_channel(channel, role)
  return batch(req('fctl.signals.get', { channel = channel }, role))[1]
end

local e = {}

local steps = {
  {
    'setup: powered combinators on channel alpha',
    function()
      surface().request_to_generate_chunks({ 0, 0 }, 2)
      surface().force_generate_chunk_requests()
      make('electric-energy-interface', { 0, 12 })
      make('substation', { 0, 9 })
      make('substation', { 8, 9 })
      -- web1: both directions, reads iron plates.
      e.web1 = make(NAME, { 0, 0 })
      remote.call('factorio-control', 'configure', e.web1.unit_number, 'alpha', 'both')
      e.src1 = constant({ 0, -3 }, { type = 'item', name = 'iron-plate', quality = 'normal' }, 3)
      wire(e.src1, w.circuit_green, e.web1, w.combinator_input_green)
      e.sink1 = make('medium-electric-pole', { 0, 3 })
      wire(e.web1, w.combinator_output_red, e.sink1, w.circuit_red)
      -- web2: from a blueprint ghost with tags, output only.
      local ghost = make('entity-ghost', { 3, 0 }, { inner_name = NAME, tags = { fctl_channel = 'alpha', fctl_mode = 'out' } })
      local _, revived = ghost.revive({ raise_revive = true })
      e.web2 = revived
      e.src2 = constant({ 3, -3 }, { type = 'item', name = 'iron-plate', quality = 'normal' }, 100)
      wire(e.src2, w.circuit_green, e.web2, w.combinator_input_green)
      e.sink2 = make('medium-electric-pole', { 3, 3 })
      wire(e.web2, w.combinator_output_red, e.sink2, w.circuit_red)
      -- web3: input only, on the same channel, reads copper.
      e.web3 = make(NAME, { 6, 0 })
      remote.call('factorio-control', 'configure', e.web3.unit_number, 'alpha', 'in')
      e.src3 = constant({ 6, -3 }, { type = 'item', name = 'copper-plate', quality = 'normal' }, 2)
      wire(e.src3, w.circuit_green, e.web3, w.combinator_input_green)
      e.sink3 = make('medium-electric-pole', { 6, 3 })
      wire(e.web3, w.combinator_output_red, e.sink3, w.circuit_red)
    end,
  },
  {
    'blueprint tags configure a revived combinator',
    function()
      -- The ghost's tags put web2 on alpha; later steps show it is output-only.
      eq(remote.call('factorio-control', 'get_channel', 'alpha').members, 3)
    end,
  },
  {
    'outputs set from the web appear on receiving members only',
    function()
      local ack = set_outputs('alpha', {
        { signal = { type = 'virtual', name = 'signal-A' }, count = 42 },
        { signal = { type = 'virtual', name = 'signal-B' }, count = -5 },
        { signal = { type = 'virtual', name = 'signal-A' }, count = 1 },
        { signal = { name = 'iron-plate', quality = 'rare' }, count = 7 },
        { signal = { type = 'virtual', name = 'signal-C' }, count = 0 },
      })
      eq(ack.status, 'done', serpent.line(ack))
      eq(ack.result.count, 3, 'duplicates merged, zeros dropped')
    end,
  },
  {
    'outputs on the networks',
    function()
      eq(read(e.sink1, w.circuit_red), { ['signal-A'] = 43, ['signal-B'] = -5, ['iron-plate@rare'] = 7 })
      eq(read(e.sink2, w.circuit_red), { ['signal-A'] = 43, ['signal-B'] = -5, ['iron-plate@rare'] = 7 })
      eq(read(e.sink3, w.circuit_red), {}, 'input-only member outputs nothing')
    end,
  },
  {
    'inputs are summed over sending members',
    function()
      local ack = get_channel('alpha', 'observe')
      eq(ack.status, 'done', serpent.line(ack))
      local inputs = {}
      for _, s in pairs(ack.result.inputs) do
        inputs[s.signal.name] = s.count
      end
      -- web2 is output-only, so its 100 plates don't count.
      eq(inputs, { ['iron-plate'] = 3, ['copper-plate'] = 2 })
    end,
  },
  {
    'bad signal lists are rejected',
    function()
      local function err(signals)
        local ack = set_outputs('alpha', signals)
        eq(ack.status, 'failed', serpent.line(ack))
        return ack.error
      end
      eq(err({ { signal = { name = 'no-such-item' }, count = 1 } }), 'signal 1 unknown item no-such-item')
      eq(err({ { signal = { type = 'virtual', name = 'signal-A' }, count = 2 ^ 31 } }), 'signal 1 count must be a 32-bit integer')
      eq(err('nope'), 'signals must be a list')
      eq(set_outputs('alpha', {}, 'observe').code, 'forbidden')
    end,
  },
  {
    'counts wrap like the circuit network',
    function()
      local ack = set_outputs('alpha', {
        { signal = { type = 'virtual', name = 'signal-A' }, count = 2147483647 },
        { signal = { type = 'virtual', name = 'signal-A' }, count = 1 },
      })
      eq(ack.status, 'done')
    end,
  },
  {
    'wrapped output',
    function()
      eq(read(e.sink1, w.circuit_red), { ['signal-A'] = -2147483648 })
    end,
  },
  {
    'changing direction and clearing outputs',
    function()
      remote.call('factorio-control', 'configure', e.web1.unit_number, 'alpha', 'in')
      eq(set_outputs('alpha', { { signal = { type = 'virtual', name = 'signal-D' }, count = 1 } }).status, 'done')
    end,
  },
  {
    'only receivers output',
    function()
      eq(read(e.sink1, w.circuit_red), {}, 'web1 is input-only now')
      eq(read(e.sink2, w.circuit_red), { ['signal-D'] = 1 })
      eq(set_outputs('alpha', {}).status, 'done')
    end,
  },
  {
    'cleared',
    function()
      eq(read(e.sink2, w.circuit_red), {})
      e.web3.destroy({ raise_destroy = true })
    end,
  },
  {
    'opening a web combinator shows its own GUI',
    function()
      local player = game.get_player(1)
      player.opened = e.web1
      local frame = player.gui.screen['fctl-web-combinator']
      ok(frame, 'custom frame open')
      eq(player.opened, frame, 'replaces the decider GUI')
      local field = frame.children[1]['fctl-channel']
      eq(field.text, 'alpha')
      field.text = 'beta'
      player.opened = nil -- closing saves the channel
      ok(not player.gui.screen['fctl-web-combinator'], 'closed')
      eq(remote.call('factorio-control', 'get_channel', 'beta').members, 1)
    end,
  },
  {
    'removed members leave their channel',
    function()
      -- on_object_destroyed is delivered at the end of the tick the entity was destroyed in.
      -- web1 moved to beta through the GUI and web3 is gone: only web2 is left.
      eq(remote.call('factorio-control', 'get_channel', 'alpha').members, 1)
    end,
  },
}

local step, failed = 0, 0
script.on_event(defines.events.on_tick, function(event)
  -- One step every 12 ticks: past the next circuit update and the default 10-tick input scan.
  if event.tick % 12 ~= 0 then
    return
  end
  step = step + 1
  local s = steps[step]
  if not s then
    print(string.format('TEST SUMMARY %d passed, %d failed', #steps - failed, failed))
    script.finish_test(failed == 0)
    return
  end
  local passed, err = pcall(s[2])
  if passed then
    print('TEST PASS ' .. s[1])
  else
    failed = failed + 1
    print('TEST FAIL ' .. s[1] .. ': ' .. tostring(err))
  end
end)
