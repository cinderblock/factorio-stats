-- The registry of actions and events: this mod's built-ins plus whatever other mods declare.
--
-- Other mods take part by adding a remote interface with two well-known functions:
--
--   factorio_control_manifest() -> { actions = { name = def }, events = { topic = def } }
--   factorio_control_action(action, args, ctx) -> result (JSON-able), or error('message')
--
-- Actions and events are namespaced by interface: action `meteor` of interface `my-mod` is `my-mod.meteor`.
-- The registry lives in `storage` and is rebuilt in on_init, on_configuration_changed and on request, never in
-- on_load, so every peer has the same one.

local params = require('scripts.params')
local roles = require('scripts.roles')

local registry = {}

registry.MANIFEST_FN = 'factorio_control_manifest'
registry.ACTION_FN = 'factorio_control_action'

local NAME_PATTERN = '^[%w_%-%.]+$'
local MAX_PER_MINUTE = 216000

-- name -> { def, handler }; filled by registry.builtin in the main chunk, identical on every peer.
local builtins = {}
local builtin_names = {}

local function check_rate(rate)
  if rate == nil then
    return nil
  end
  if type(rate) ~= 'table' or type(rate.per_minute) ~= 'number' or rate.per_minute <= 0 then
    return nil, 'rate must be { per_minute > 0, burst? }'
  end
  local per_minute = math.min(rate.per_minute, MAX_PER_MINUTE)
  local burst = type(rate.burst) == 'number' and rate.burst >= 1 and rate.burst or math.max(1, per_minute)
  return { per_minute = per_minute, burst = burst }
end

--- Normalize an action definition. Returns it, or nil and an error.
local function check_action(def)
  if type(def) ~= 'table' then
    return nil, 'action definition must be a table'
  end
  -- Admin unless stated: a mod that forgets to say gets the safest default.
  local role = def.role or 'admin'
  if not roles.valid(role) then
    return nil, 'unknown role ' .. tostring(role)
  end
  if def.as_player and role == 'observe' or def.as_player and role == 'interact' then
    return nil, 'actions that act as a player need role player or admin'
  end
  local spec, err = params.check_spec(def.params)
  if not spec then
    return nil, err
  end
  local rate
  rate, err = check_rate(def.rate)
  if err then
    return nil, err
  end
  return {
    description = type(def.description) == 'string' and def.description or '',
    role = role,
    params = spec,
    rate = rate,
    as_player = def.as_player == true,
  }
end

local function check_event(def)
  if type(def) ~= 'table' then
    return nil, 'event definition must be a table'
  end
  local role = def.role or 'observe'
  if not roles.valid(role) then
    return nil, 'unknown role ' .. tostring(role)
  end
  return { description = type(def.description) == 'string' and def.description or '', role = role }
end

--- Declare a built-in action (main chunk only).
--- @param name string full name, e.g. 'fctl.chat'
--- @param def table
--- @param handler fun(args: table, ctx: table): any
function registry.builtin(name, def, handler)
  local checked, err = check_action(def)
  assert(checked, err)
  builtins[name] = { def = checked, handler = handler }
  builtin_names[#builtin_names + 1] = name
end

local builtin_events = {}

--- Declare a built-in event topic (main chunk only).
function registry.builtin_event(topic, def)
  builtin_events[topic] = assert(check_event(def))
end

local function sorted_keys(t)
  local keys = {}
  for k in pairs(t) do
    keys[#keys + 1] = k
  end
  table.sort(keys, function(a, b)
    return tostring(a) < tostring(b)
  end)
  return keys
end

--- Rebuild the registry from built-ins and every remote interface with a manifest.
function registry.rebuild()
  local reg = { actions = {}, events = {}, errors = {} }
  local function fail(where, message)
    reg.errors[#reg.errors + 1] = { source = where, error = message }
    log('factorio-control: ' .. where .. ': ' .. message)
  end

  for _, name in ipairs(builtin_names) do
    local def = builtins[name].def
    reg.actions[name] = {
      description = def.description,
      role = def.role,
      params = def.params,
      rate = def.rate,
      as_player = def.as_player,
    }
  end
  for topic, def in pairs(builtin_events) do
    reg.events[topic] = def
  end

  for _, interface in ipairs(sorted_keys(remote.interfaces)) do
    local fns = remote.interfaces[interface]
    if fns[registry.MANIFEST_FN] then
      local ok, manifest = pcall(remote.call, interface, registry.MANIFEST_FN)
      if not ok then
        fail(interface, 'manifest failed: ' .. tostring(manifest))
      elseif type(manifest) ~= 'table' then
        fail(interface, 'manifest must return a table')
      else
        if manifest.actions and next(manifest.actions) and not fns[registry.ACTION_FN] then
          fail(interface, 'declares actions but has no ' .. registry.ACTION_FN .. ' function')
        else
          for _, name in ipairs(sorted_keys(manifest.actions or {})) do
            local full = interface .. '.' .. tostring(name)
            if type(name) ~= 'string' or not name:match(NAME_PATTERN) then
              fail(full, 'bad action name')
            elseif reg.actions[full] then
              fail(full, 'duplicate action')
            else
              local def, err = check_action(manifest.actions[name])
              if def then
                def.interface = interface
                def.name = name
                reg.actions[full] = def
              else
                fail(full, err)
              end
            end
          end
        end
        for _, topic in ipairs(sorted_keys(manifest.events or {})) do
          local full = interface .. '.' .. tostring(topic)
          if type(topic) ~= 'string' or not topic:match(NAME_PATTERN) then
            fail(full, 'bad event name')
          elseif reg.events[full] then
            fail(full, 'duplicate event')
          else
            local def, err = check_event(manifest.events[topic])
            if def then
              reg.events[full] = def
            else
              fail(full, err)
            end
          end
        end
      end
    end
  end
  storage.registry = reg
  return reg
end

function registry.get()
  return storage.registry
end

function registry.action(name)
  return storage.registry and storage.registry.actions[name]
end

function registry.event(topic)
  return storage.registry and storage.registry.events[topic]
end

--- Run an action's handler. Errors propagate to the caller (which runs this in pcall).
--- @param name string
--- @param def table registry entry
function registry.call(name, def, args, ctx)
  if def.interface then
    return remote.call(def.interface, registry.ACTION_FN, def.name, args, ctx)
  end
  return builtins[name].handler(args, ctx)
end

--- Counts for status output.
function registry.counts()
  local reg = storage.registry or { actions = {}, events = {}, errors = {} }
  local actions, events = 0, 0
  for _ in pairs(reg.actions) do
    actions = actions + 1
  end
  for _ in pairs(reg.events) do
    events = events + 1
  end
  return actions, events, #reg.errors
end

return registry
