local builtins = require('scripts.builtins')
local emit = require('scripts.emit')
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
    config = { heartbeat = settings.global['fctl-heartbeat-interval'].value }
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
end

local function rebuild()
  registry.rebuild()
  if emit.started() then
    emit_registry()
  end
end

script.on_init(function()
  init_storage()
  registry.rebuild()
end)

script.on_configuration_changed(function()
  init_storage()
  rebuild()
end)

script.on_event(defines.events.on_runtime_mod_setting_changed, function(event)
  if event.setting:sub(1, 5) == 'fctl-' then
    config = nil
  end
end)

script.on_event(defines.events.on_tick, function(event)
  if not emit.started() then
    emit.start_session()
  end
  if event.tick % cfg().heartbeat == 0 then
    emit.record({
      type = 'heartbeat',
      ticks_played = game.ticks_played,
      players_online = #game.connected_players,
      queued = requests.queued(),
    })
  end
  if requests.queued() > 0 then
    requests.drain()
  end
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

remote.add_interface('factorio-control', {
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
  --- This mod's whole `storage` as a string with sorted keys. Desync tests write a hash of it into the map,
  --- because multiplayer CRC checks cover the map but not mod storage.
  state_digest = function()
    return serpent.line(storage, { comment = false, sortkeys = true })
  end,
})

commands.add_command('fctl', { 'factorio-control.command-help' }, function(command)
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
