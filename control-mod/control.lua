local builtins = require('scripts.builtins')
local combinators = require('scripts.combinators')
local emit = require('scripts.emit')
local gui = require('scripts.gui')
local links = require('scripts.links')
local registry = require('scripts.registry')
local requests = require('scripts.requests')

-- Generated in the main chunk, in the same order on every peer, so ids match everywhere.
local events = { on_web_event = script.generate_event_name() }

builtins.register(events)

-- Cached runtime settings; nil means "re-read on next use" (on_tick runs every tick).
local config

local function cfg()
  if not config then
    config = {
      heartbeat = settings.global['fctl-heartbeat-interval'].value,
      signals = settings.global['fctl-signal-interval'].value,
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
  storage.lockdown = storage.lockdown or false
  links.init_storage()
  requests.init_storage()
  combinators.init_storage()
end

local function emit_registry()
  local reg = registry.get()
  emit.record({ type = 'registry', actions = reg.actions, events = reg.events, errors = reg.errors })
end

local function emit_lockdown()
  emit.record({ type = 'lockdown', on = storage.lockdown })
end

emit.on_session = function()
  emit_registry()
  links.emit_all()
  emit_lockdown()
  combinators.emit_channels()
end

local function rebuild()
  registry.rebuild()
  if emit.started() then
    emit_registry()
  end
end

--- Make sure storage is set up. A scenario's or another mod's on_init can run before ours and already call our
--- remote interface or build web combinators, so every entry point calls this first.
local function ready()
  if not storage.world_id then
    init_storage()
    registry.rebuild()
  end
end

script.on_init(function()
  init_storage()
  registry.rebuild()
  combinators.adopt_all()
end)

script.on_configuration_changed(function()
  init_storage()
  rebuild()
  combinators.adopt_all()
end)

script.on_event(defines.events.on_runtime_mod_setting_changed, function(event)
  if event.setting:sub(1, 5) == 'fctl-' then
    config = nil
  end
end)

script.on_event(defines.events.on_tick, function(event)
  ready()
  if not emit.started() then
    emit.start_session()
  end
  if event.tick % cfg().heartbeat == 0 then
    emit.record({
      type = 'heartbeat',
      ticks_played = game.ticks_played,
      players_online = #game.connected_players,
      queued = requests.queued(),
      interval = cfg().heartbeat,
    })
  end
  if requests.queued() > 0 then
    requests.drain()
  end
  if event.tick % cfg().signals == 0 then
    combinators.scan()
  end
end)

-- Web combinators --------------------------------------------------------------------------------------------

local FILTER = { { filter = 'name', name = combinators.NAME } }

--- Channel settings travel in blueprint tags.
local function config_from_tags(tags)
  return tags and { channel = tags.fctl_channel, mode = tags.fctl_mode }
end

local function on_built(event)
  ready()
  local entity = event.entity or event.destination
  if entity and entity.valid and entity.name == combinators.NAME then
    combinators.register(entity, config_from_tags(event.tags))
  end
end

for _, id in pairs({
  defines.events.on_built_entity,
  defines.events.on_robot_built_entity,
  defines.events.on_space_platform_built_entity,
  defines.events.script_raised_built,
  defines.events.script_raised_revive,
}) do
  script.on_event(id, on_built, FILTER)
end

script.on_event(defines.events.on_entity_cloned, function(event)
  ready()
  local source = combinators.get(event.source.unit_number)
  combinators.register(event.destination, source and { channel = source.channel, mode = source.mode })
end, FILTER)

script.on_event(defines.events.on_object_destroyed, function(event)
  combinators.destroyed(event.registration_number)
end)

script.on_event(defines.events.on_entity_settings_pasted, function(event)
  local source, destination = event.source, event.destination
  if source.name == combinators.NAME and destination.name == combinators.NAME then
    local rec = combinators.get(source.unit_number)
    if rec then
      combinators.configure(destination.unit_number, rec.channel, rec.mode)
    end
  end
end)

script.on_event(defines.events.on_player_setup_blueprint, function(event)
  local player = game.get_player(event.player_index)
  local blueprint = event.stack
  if not (blueprint and blueprint.valid_for_read and blueprint.is_blueprint) then
    blueprint = player and player.blueprint_to_setup
  end
  if not (blueprint and blueprint.valid_for_read and blueprint.is_blueprint) then
    return
  end
  for index, entity in pairs(event.mapping.get()) do
    if entity.valid and entity.name == combinators.NAME then
      local rec = combinators.get(entity.unit_number)
      if rec then
        blueprint.set_blueprint_entity_tag(index, 'fctl_channel', rec.channel)
        blueprint.set_blueprint_entity_tag(index, 'fctl_mode', rec.mode)
      end
    end
  end
end)

script.on_event(defines.events.on_gui_opened, function(event)
  local entity = event.entity
  if entity and entity.valid and entity.name == combinators.NAME then
    gui.open(game.get_player(event.player_index), entity)
  end
end)

script.on_event(defines.events.on_gui_closed, function(event)
  gui.closed(game.get_player(event.player_index), event.element)
end)

script.on_event(defines.events.on_gui_confirmed, function(event)
  gui.confirmed(event.element)
end)

script.on_event(defines.events.on_gui_checked_state_changed, function(event)
  gui.checked(event.element)
end)

local function status()
  local actions, evs, errors = registry.counts()
  return {
    world = storage.world_id,
    lockdown = storage.lockdown,
    queued = requests.queued(),
    actions = actions,
    events = evs,
    errors = errors,
  }
end

local function set_lockdown(on)
  storage.lockdown = on
  emit_lockdown()
  game.print({ on and 'factorio-control.lockdown-on' or 'factorio-control.lockdown-off' })
end

local api = {
  --- Ids of this mod's custom events; subscribe in on_init and on_load.
  event_ids = function()
    return events
  end,
  --- Send an event to the web. The topic must be declared in a manifest (`<interface>.<topic>`).
  publish = function(topic, data)
    if not registry.event(topic) then
      error('factorio-control: undeclared event topic ' .. tostring(topic))
    end
    emit.record({ type = 'event', topic = topic, data = data })
  end,
  --- Rebuild the registry, e.g. after a scenario added its interface.
  refresh = rebuild,
  status = status,
  --- Handle a request batch as if it arrived over RCON (for in-game bridges and tests). Returns the reply.
  handle_batch = function(json)
    return requests.handle_batch(json)
  end,
  is_linked = function(principal, player_index)
    local players = storage.links[principal]
    return players ~= nil and players[player_index] == true
  end,
  lockdown = set_lockdown,
  --- A channel's inputs, outputs, member count and roles.
  get_channel = function(name)
    return combinators.state(name)
  end,
  --- Set a channel's outputs: `[{ signal = {type?, name, quality?}, count }]`.
  set_outputs = function(name, signals)
    local checked, err = combinators.check_signals(signals)
    if not checked then
      error('factorio-control: ' .. err)
    end
    combinators.set_outputs(name, checked)
  end,
  --- Set a web combinator's channel and direction (`in`, `out` or `both`).
  configure = function(unit_number, channel, mode)
    local ok, err = combinators.configure(unit_number, channel, mode)
    if not ok then
      error('factorio-control: ' .. err)
    end
  end,
  --- This mod's whole `storage` as a string with sorted keys. Desync tests write a hash of it into the map,
  --- because multiplayer CRC checks cover the map but not mod storage.
  state_digest = function()
    return serpent.line(storage, { comment = false, sortkeys = true })
  end,
}
local interface = {}
for name, fn in pairs(api) do
  interface[name] = function(...)
    ready()
    return fn(...)
  end
end
remote.add_interface('factorio-control', interface)

commands.add_command('fctl', { 'factorio-control.command-help' }, function(command)
  ready()
  local player = command.player_index and game.get_player(command.player_index)
  local parameter = command.parameter or ''

  -- Request batches only come from the server console or RCON, never from a player.
  if not player and parameter:sub(1, 1) == '{' then
    rcon.print(helpers.table_to_json(requests.handle_batch(parameter)))
    return
  end

  local function reply(message)
    if player then
      player.print(message)
    else
      rcon.print(message)
    end
  end
  local function is_admin()
    if player and not player.admin then
      reply({ 'factorio-control.admin-only' })
      return false
    end
    return true
  end

  local sub, rest = parameter:match('^(%S*)%s*(.-)%s*$')
  if sub == 'link' then
    if not player then
      return reply({ 'factorio-control.link-usage' })
    end
    if rest == '' then
      return reply({ 'factorio-control.link-usage' })
    end
    local principal, err = links.claim(player, rest:upper())
    reply(principal and { 'factorio-control.linked', principal } or { 'factorio-control.' .. err })
  elseif sub == 'unlink' then
    if player then
      reply({ 'factorio-control.unlinked', links.unlink(player, rest ~= '' and rest or nil) })
    end
  elseif sub == 'links' then
    if player then
      local list = links.principals_of(player)
      reply(#list > 0 and { 'factorio-control.links', table.concat(list, ', ') } or { 'factorio-control.links-none' })
    end
  elseif sub == 'lockdown' then
    if is_admin() then
      set_lockdown(rest ~= 'off')
    end
  elseif sub == 'channel' then
    if is_admin() then
      local name = rest:match('^(%S+)')
      if not name then
        return reply({ 'factorio-control.channel-usage' })
      end
      local ok, err = combinators.set_roles(name, rest:match('read=(%S+)'), rest:match('write=(%S+)'))
      if not ok then
        return reply(err)
      end
      local ch = combinators.state(name)
      reply({ 'factorio-control.channel-set', name, ch.read_role, ch.write_role })
    end
  elseif sub == 'refresh' then
    if is_admin() then
      rebuild()
      local actions, evs, errors = registry.counts()
      reply({ 'factorio-control.refreshed', actions, evs, errors })
    end
  elseif sub == 'status' or sub == '' then
    if is_admin() then
      local s = status()
      reply({ 'factorio-control.status', s.world, tostring(s.lockdown), s.queued, s.actions, s.events, s.errors })
    end
  else
    reply({ 'factorio-control.unknown-subcommand', sub })
  end
end)
