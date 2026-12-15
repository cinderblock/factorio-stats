-- Web combinators and their channels.
--
-- Each web combinator has a channel name and a direction. Combinators sharing a channel act as one: their inputs
-- are summed into the channel's inputs, which go to the web, and the channel's outputs (set from the web) appear
-- on every member's output. Outputs work through the decider itself: an always-true condition with one constant
-- output per signal, so the game does the rest.
--
-- storage.combinators[unit_number] = { entity, channel, mode }
-- storage.channels[name] = { members = { [unit_number] = true }, outputs = { {signal, count} }, inputs = { [key] =
--   {signal, count} }, read_role, write_role }
-- storage.combinator_registrations[registration_number] = unit_number

local emit = require('scripts.emit')
local params = require('scripts.params')
local roles = require('scripts.roles')

local combinators = {}

combinators.NAME = 'fctl-web-combinator'
combinators.MODES = { ['in'] = true, out = true, both = true }
combinators.MAX_SIGNALS = 1000
combinators.MAX_CHANNEL = 100

local INT32_MIN, INT32_MAX = -2147483648, 2147483647
local ALWAYS = { comparator = '=', constant = 0 } -- no first signal: compares 0 = 0
local w = defines.wire_connector_id

-- Channels whose full inputs were written in this session (process-local: only decides what is written to the
-- daemon, never game state).
local announced = {}

function combinators.init_storage()
  storage.combinators = storage.combinators or {}
  storage.channels = storage.channels or {}
  storage.combinator_registrations = storage.combinator_registrations or {}
end

local function key(signal)
  return (signal.type or 'item') .. '/' .. signal.name .. '/' .. (signal.quality or 'normal')
end

local function wrap32(n)
  return (n + 2147483648) % 4294967296 - 2147483648
end

local function get_channel(name)
  local ch = storage.channels[name]
  if not ch then
    ch = { members = {}, outputs = {}, inputs = {}, read_role = 'observe', write_role = 'interact' }
    storage.channels[name] = ch
  end
  return ch
end

local function sends(mode)
  return mode == 'in' or mode == 'both'
end

local function receives(mode)
  return mode == 'out' or mode == 'both'
end

--- Set one combinator's decider to output the channel's signals, or nothing.
local function apply(rec)
  local entity = rec.entity
  if not entity.valid then
    return
  end
  local cb = entity.get_or_create_control_behavior()
  local ch = rec.channel ~= '' and storage.channels[rec.channel]
  if not (ch and receives(rec.mode) and #ch.outputs > 0) then
    cb.parameters = nil
    return
  end
  local outputs = {}
  for i, o in ipairs(ch.outputs) do
    outputs[i] = { signal = o.signal, copy_count_from_input = false, constant = o.count }
  end
  cb.parameters = { conditions = { ALWAYS }, outputs = outputs }
end

local function join(unit, rec)
  if rec.channel ~= '' then
    get_channel(rec.channel).members[unit] = true
  end
end

local function leave(unit, rec)
  local ch = rec.channel ~= '' and storage.channels[rec.channel]
  if ch then
    ch.members[unit] = nil
  end
end

local function valid_config(channel, mode)
  if type(channel) ~= 'string' or #channel > combinators.MAX_CHANNEL then
    return nil, 'channel must be a string of at most ' .. combinators.MAX_CHANNEL .. ' bytes'
  end
  if not combinators.MODES[mode] then
    return nil, 'mode must be in, out or both'
  end
  return true
end

--- A web combinator was built (or revived, or cloned). `config` comes from blueprint tags or the clone source.
--- @param entity LuaEntity
--- @param config { channel?: string, mode?: string }?
function combinators.register(entity, config)
  config = config or {}
  local channel, mode = config.channel or '', config.mode or 'both'
  if not valid_config(channel, mode) then
    channel, mode = '', 'both'
  end
  local unit = entity.unit_number
  local rec = { entity = entity, channel = channel, mode = mode }
  storage.combinators[unit] = rec
  storage.combinator_registrations[script.register_on_object_destroyed(entity)] = unit
  join(unit, rec)
  apply(rec)
end

--- on_object_destroyed
function combinators.destroyed(registration_number)
  local unit = storage.combinator_registrations[registration_number]
  if not unit then
    return
  end
  storage.combinator_registrations[registration_number] = nil
  local rec = storage.combinators[unit]
  if rec then
    leave(unit, rec)
    storage.combinators[unit] = nil
  end
end

function combinators.get(unit)
  return storage.combinators[unit]
end

--- Register web combinators that exist but aren't known: built before this mod's on_init ran (events aren't
--- delivered to a mod before then), or while it was removed.
function combinators.adopt_all()
  for _, surface in pairs(game.surfaces) do
    for _, entity in pairs(surface.find_entities_filtered({ name = combinators.NAME })) do
      if not storage.combinators[entity.unit_number] then
        combinators.register(entity)
      end
    end
  end
end

--- Change a combinator's channel and direction. Returns true, or nil and an error.
function combinators.configure(unit, channel, mode)
  local rec = storage.combinators[unit]
  if not rec then
    local entity = type(unit) == 'number' and game.get_entity_by_unit_number(unit)
    if not (entity and entity.name == combinators.NAME) then
      return nil, 'not a web combinator: ' .. tostring(unit)
    end
    combinators.register(entity)
    rec = storage.combinators[unit]
  end
  local ok, err = valid_config(channel, mode)
  if not ok then
    return nil, err
  end
  leave(unit, rec)
  rec.channel, rec.mode = channel, mode
  join(unit, rec)
  apply(rec)
  return true
end

--- Validate a signal list from the web: `[{ signal = {type?, name, quality?}, count }]`. Counts for the same
--- signal are added; zero counts are dropped. Returns the list, or nil and an error.
function combinators.check_signals(list)
  if type(list) ~= 'table' then
    return nil, 'signals must be a list'
  end
  local by_key, order = {}, {}
  for i, entry in ipairs(list) do
    if type(entry) ~= 'table' then
      return nil, 'signal ' .. i .. ' must be an object'
    end
    local signal, err = params.convert('signal', entry.signal)
    if not signal then
      return nil, 'signal ' .. i .. ' ' .. err
    end
    local count = entry.count
    if type(count) ~= 'number' or count ~= math.floor(count) or count < INT32_MIN or count > INT32_MAX then
      return nil, 'signal ' .. i .. ' count must be a 32-bit integer'
    end
    local k = key(signal)
    if not by_key[k] then
      by_key[k] = { signal = signal, count = 0 }
      order[#order + 1] = k
    end
    by_key[k].count = wrap32(by_key[k].count + count)
  end
  local out = {}
  for _, k in ipairs(order) do
    if by_key[k].count ~= 0 then
      out[#out + 1] = by_key[k]
    end
  end
  if #out > combinators.MAX_SIGNALS then
    return nil, 'at most ' .. combinators.MAX_SIGNALS .. ' signals'
  end
  return out
end

--- Replace a channel's outputs (already checked) and apply them to its members.
function combinators.set_outputs(name, signals)
  local ch = get_channel(name)
  ch.outputs = signals
  for unit in pairs(ch.members) do
    local rec = storage.combinators[unit]
    if rec then
      apply(rec)
    end
  end
  emit.record({ type = 'outputs', channel = name, outputs = signals })
end

--- Current summed inputs of a channel's sending members, by signal key.
local function read_inputs(ch)
  local sum = {}
  for unit in pairs(ch.members) do
    local rec = storage.combinators[unit]
    if rec and sends(rec.mode) and rec.entity.valid then
      for _, s in pairs(rec.entity.get_signals(w.combinator_input_red, w.combinator_input_green) or {}) do
        local k = key(s.signal)
        local cur = sum[k]
        if cur then
          cur.count = wrap32(cur.count + s.count)
        else
          sum[k] = { signal = { type = s.signal.type or 'item', name = s.signal.name, quality = s.signal.quality }, count = s.count }
        end
      end
    end
  end
  return sum
end

local function as_list(by_key)
  local keys = {}
  for k in pairs(by_key) do
    keys[#keys + 1] = k
  end
  table.sort(keys)
  local list = {}
  for i, k in ipairs(keys) do
    list[i] = by_key[k]
  end
  return list
end

--- Read every channel's inputs; write the channels whose inputs changed (all of them, once per session).
function combinators.scan()
  for name, ch in pairs(storage.channels) do
    local cur = read_inputs(ch)
    local changed = {}
    for k, s in pairs(cur) do
      local prev = ch.inputs[k]
      if not prev or prev.count ~= s.count then
        changed[k] = s
      end
    end
    for k, s in pairs(ch.inputs) do
      if not cur[k] then
        changed[k] = { signal = s.signal, count = 0 }
      end
    end
    ch.inputs = cur
    if not announced[name] then
      announced[name] = true
      emit.record({ type = 'signals', channel = name, full = true, inputs = as_list(cur) })
    elseif next(changed) then
      emit.record({ type = 'signals', channel = name, full = false, inputs = as_list(changed) })
    end
  end
end

--- The channel's state for the web and for other mods.
function combinators.state(name)
  local ch = storage.channels[name]
  if not ch then
    return { inputs = {}, outputs = {}, members = 0 }
  end
  local members = 0
  for _ in pairs(ch.members) do
    members = members + 1
  end
  return {
    inputs = as_list(ch.inputs),
    outputs = ch.outputs,
    members = members,
    read_role = ch.read_role,
    write_role = ch.write_role,
  }
end

local function emit_channel(name, ch)
  emit.record({
    type = 'channel',
    channel = name,
    read_role = ch.read_role,
    write_role = ch.write_role,
    outputs = ch.outputs,
  })
end

--- Set who may read and write a channel (in-game admins). Returns true, or nil and an error.
function combinators.set_roles(name, read_role, write_role)
  if (read_role and not roles.valid(read_role)) or (write_role and not roles.valid(write_role)) then
    return nil, 'roles are observe, interact, player and admin'
  end
  local ch = get_channel(name)
  ch.read_role = read_role or ch.read_role
  ch.write_role = write_role or ch.write_role
  emit_channel(name, ch)
  return true
end

--- Every channel's roles and outputs, for the session start.
function combinators.emit_channels()
  for name, ch in pairs(storage.channels) do
    emit_channel(name, ch)
  end
end

return combinators
