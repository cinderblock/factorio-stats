local collect = require('scripts.collect')
local backfill = require('scripts.backfill')
local kinds = require('scripts.kinds')

local BACKFILL_DELAY = kinds.precisions[1].span + 1
-- No file is written for this long after each load, so a daemon that is already listening gets everything
-- over UDP.
local STARTUP_HOLD_TICKS = 60
-- How often to look for messages from a daemon. Each look costs about 0.0025 ms.
local RECEIVE_TICKS = 5
-- First tick this process ran. Process-local, like the output state.
local first_tick

-- Cached runtime settings; nil means "re-read on next use". Reading settings is a call into the engine,
-- and on_tick runs every tick, so it is cached here.
local config

local function cfg()
  if not config then
    local g = settings.global
    config = {
      enabled = g['factorio-stats-enabled'].value,
      interval = g['factorio-stats-interval'].value,
      backfill_budget = g['factorio-stats-backfill-budget'].value,
    }
  end
  return config
end

local function make_world_id()
  local surface = game.surfaces.nauvis or game.surfaces[1]
  local seed = surface and surface.map_gen_settings.seed or 0
  -- The tick the mod was added keeps saves that share a map seed apart.
  return string.format('%08x-%d', seed, game.tick)
end

local function init_storage()
  storage.world_id = storage.world_id or make_world_id()
end

collect.session_opts = function()
  return { world = storage.world_id, interval = cfg().interval }
end

script.on_init(function()
  init_storage()
  -- Covers both new games (nothing to read yet, finishes at once) and adding the mod to an existing save.
  storage.backfill_pending = true
end)

script.on_configuration_changed(init_storage)

script.on_event(defines.events.on_runtime_mod_setting_changed, function(event)
  if event.setting:sub(1, #'factorio-stats-') == 'factorio-stats-' then
    config = nil
  end
end)

--- Whether the exporter should run: the setting is on and no script has paused it.
local function enabled()
  return cfg().enabled and not storage.paused
end

script.on_event(defines.events.on_tick, function(event)
  first_tick = first_tick or event.tick
  -- Before the enabled check, so records from just before a pause are still written.
  if collect.flush_due(event.tick, event.tick - first_tick < STARTUP_HOLD_TICKS) then
    collect.flush()
  end
  if event.tick % RECEIVE_TICKS == 0 then
    collect.poll_daemon()
  end
  local c = cfg()
  if not enabled() then
    return
  end
  if not collect.started() then
    collect.start_session()
  elseif event.tick % c.interval == 0 then
    collect.queue_cycle()
  end
  -- Spread each cycle evenly over one interval from when it was queued, so no single tick does much. A cycle
  -- queued between boundaries (at session start) may then overlap the next boundary, which is skipped.
  collect.step(math.ceil(collect.pending() / math.max(1, c.interval - collect.cycle_age())))
  if storage.backfill_pending then
    -- Wait one finest sample span after live collection starts, so the sample containing that moment has
    -- closed and the daemon can split it at the seam instead of losing it.
    storage.backfill_at = storage.backfill_at or (game.tick + BACKFILL_DELAY)
    if game.tick >= storage.backfill_at then
      storage.backfill_pending, storage.backfill_at = nil, nil
      backfill.start()
    end
  end
  backfill.step(c.backfill_budget)
end)

script.on_event(defines.events.on_udp_packet_received, function(event)
  -- In multiplayer, only what reached the server itself (0), never a player's own game.
  if event.player_index == 0 or not game.is_multiplayer() then
    collect.receive(event.source_port, event.payload, enabled())
  end
end)

local function emit_event(record)
  if enabled() then
    collect.emit(record)
  end
end

local function on_player_change(event, what)
  local player = game.get_player(event.player_index)
  local reason
  if event.reason then
    for name, value in pairs(defines.disconnect_reason) do
      if value == event.reason then
        reason = name
      end
    end
  end
  emit_event({ type = 'player', event = what, name = player and player.name, reason = reason })
  if enabled() then
    collect.emit_players()
  end
end

script.on_event(defines.events.on_player_joined_game, function(event)
  on_player_change(event, 'joined')
end)

script.on_event(defines.events.on_player_left_game, function(event)
  on_player_change(event, 'left')
end)

script.on_event(defines.events.on_research_finished, function(event)
  if event.research.force.name == 'player' then
    emit_event({ type = 'research_finished', name = event.research.name, level = event.research.level })
  end
end)

script.on_event(defines.events.on_rocket_launched, function(event)
  local silo = event.rocket_silo
  emit_event({
    type = 'rocket_launched',
    surface = silo and silo.valid and silo.surface.name or nil,
  })
end)

local function status()
  return {
    world = storage.world_id,
    enabled = enabled(),
    interval = cfg().interval,
    pending = collect.pending(),
    backfill = backfill.running(),
    sink = collect.sink(),
  }
end

local function queue_cycle()
  if not collect.started() then
    collect.start_session()
    return true
  end
  return collect.queue_cycle()
end

remote.add_interface('factorio-stats', {
  status = status,
  -- For scenarios: stop and restart exporting without touching the map setting (only this mod may change it).
  pause = function()
    storage.paused = true
  end,
  resume = function()
    storage.paused = nil
  end,
  backfill = function()
    return backfill.start()
  end,
  -- Write buffered records now instead of within the next few ticks.
  flush = collect.flush,
  -- Handle a daemon's message as if it had come over UDP; benchmarks, for one, take in no packets.
  receive = function(port, payload)
    collect.receive(port, payload, enabled())
  end,
  cycle = queue_cycle,
})

commands.add_command('factorio-stats', { 'factorio-stats.command-help' }, function(command)
  local player = command.player_index and game.get_player(command.player_index)
  local function reply(message)
    if player then
      player.print(message)
    else
      rcon.print(message)
      log(message)
    end
  end
  if player and not player.admin then
    reply({ 'factorio-stats.admin-only' })
    return
  end
  local sub = command.parameter or 'status'
  if sub == 'status' then
    local s = status()
    reply({
      'factorio-stats.status',
      s.world,
      tostring(s.enabled),
      s.interval,
      s.pending,
      s.backfill and 'running' or 'idle',
      s.sink == 'udp' and 'the daemon' or 'files',
    })
  elseif sub == 'backfill' then
    reply({ 'factorio-stats.backfill-started', backfill.start() })
  elseif sub == 'cycle' then
    queue_cycle()
    reply({ 'factorio-stats.cycle-queued' })
  else
    reply({ 'factorio-stats.unknown-subcommand', sub })
  end
end)
