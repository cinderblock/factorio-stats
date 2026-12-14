-- Parameter specs for actions, and validation of request arguments against them.
--
-- A spec is a table of name -> { type, optional?, default?, description?, ...type options }. Validation turns
-- JSON-decoded arguments into the values handlers receive: game objects are resolved (a `surface` argument
-- arrives as a LuaSurface), and anything unexpected is an error. Everything here is deterministic.

local text = require('scripts.text')

local params = {}

local DEFAULT_MAX_LENGTH = 1000
local MAX_JSON_BYTES = 16 * 1024
local MAX_COORDINATE = 1000000

local SIGNAL_TYPES = {
  item = 'item',
  fluid = 'fluid',
  virtual = 'virtual_signal',
  entity = 'entity',
  recipe = 'recipe',
  ['space-location'] = 'space_location',
  ['asteroid-chunk'] = 'asteroid_chunk',
  quality = 'quality',
}

local function is_integer(v)
  return type(v) == 'number' and v == math.floor(v) and v >= -2 ^ 53 and v <= 2 ^ 53
end

local function check_range(v, spec)
  if spec.min and v < spec.min then
    return nil, 'must be at least ' .. spec.min
  end
  if spec.max and v > spec.max then
    return nil, 'must be at most ' .. spec.max
  end
  return v
end

local function name_or_index(v)
  return type(v) == 'string' or is_integer(v)
end

-- Each converter returns the value for the handler, or nil and an error message.
local types = {}

function types.string(v, spec)
  if type(v) ~= 'string' then
    return nil, 'must be a string'
  end
  local max = spec.max_length or DEFAULT_MAX_LENGTH
  if spec.rich_text then
    return text.sanitize(v, max)
  end
  if #v > max then
    return nil, 'must be at most ' .. max .. ' bytes'
  end
  return v
end

function types.integer(v, spec)
  if not is_integer(v) then
    return nil, 'must be an integer'
  end
  return check_range(v, spec)
end

function types.number(v, spec)
  if type(v) ~= 'number' or v ~= v or v == math.huge or v == -math.huge then
    return nil, 'must be a number'
  end
  return check_range(v, spec)
end

function types.boolean(v)
  if type(v) ~= 'boolean' then
    return nil, 'must be true or false'
  end
  return v
end

function types.enum(v, spec)
  for _, allowed in pairs(spec.values) do
    if v == allowed then
      return v
    end
  end
  return nil, 'must be one of ' .. table.concat(spec.values, ', ')
end

function types.signal(v)
  if type(v) ~= 'table' or type(v.name) ~= 'string' then
    return nil, 'must be a signal {type?, name, quality?}'
  end
  local kind = v.type or 'item'
  local registry = SIGNAL_TYPES[kind]
  if not registry then
    return nil, 'unknown signal type ' .. tostring(kind)
  end
  if not prototypes[registry][v.name] then
    return nil, 'unknown ' .. kind .. ' ' .. v.name
  end
  if v.quality ~= nil and (type(v.quality) ~= 'string' or not prototypes.quality[v.quality]) then
    return nil, 'unknown quality ' .. tostring(v.quality)
  end
  return { type = kind, name = v.name, quality = v.quality }
end

function types.position(v)
  if type(v) ~= 'table' then
    return nil, 'must be a position {x, y}'
  end
  local x, y = v.x or v[1], v.y or v[2]
  if type(x) ~= 'number' or type(y) ~= 'number' or x ~= x or y ~= y then
    return nil, 'must be a position {x, y}'
  end
  if math.abs(x) > MAX_COORDINATE or math.abs(y) > MAX_COORDINATE then
    return nil, 'is outside the map'
  end
  return { x = x, y = y }
end

function types.surface(v)
  local surface = name_or_index(v) and game.get_surface(v)
  if not surface then
    return nil, 'unknown surface ' .. tostring(v)
  end
  return surface
end

function types.player(v)
  local player = name_or_index(v) and game.get_player(v)
  if not player then
    return nil, 'unknown player ' .. tostring(v)
  end
  return player
end

function types.force(v)
  local force = name_or_index(v) and game.forces[v]
  if not force then
    return nil, 'unknown force ' .. tostring(v)
  end
  return force
end

types['entity-prototype'] = function(v)
  if type(v) ~= 'string' or not prototypes.entity[v] then
    return nil, 'unknown entity ' .. tostring(v)
  end
  return v
end

function types.item(v)
  if type(v) ~= 'string' or not prototypes.item[v] then
    return nil, 'unknown item ' .. tostring(v)
  end
  return v
end

function types.json(v)
  local ok, encoded = pcall(helpers.table_to_json, { v = v })
  if not ok or #encoded > MAX_JSON_BYTES then
    return nil, 'must be JSON of at most ' .. MAX_JSON_BYTES .. ' bytes'
  end
  return v
end

--- Convert one value of a parameter type (e.g. 'signal'). Returns the value, or nil and an error.
function params.convert(type_name, v, spec)
  return types[type_name](v, spec or {})
end

params.TYPES = {}
for name in pairs(types) do
  params.TYPES[#params.TYPES + 1] = name
end
table.sort(params.TYPES)

--- Check a spec from a manifest. Returns a normalized copy, or nil and an error.
--- @param spec table?
function params.check_spec(spec)
  if spec == nil then
    return {}
  end
  if type(spec) ~= 'table' then
    return nil, 'params must be a table'
  end
  local out = {}
  for name, p in pairs(spec) do
    if type(name) ~= 'string' or not name:match('^[%w_%-]+$') then
      return nil, 'bad param name ' .. tostring(name)
    end
    if type(p) ~= 'table' or not types[p.type] then
      return nil, 'param ' .. name .. ': type must be one of ' .. table.concat(params.TYPES, ', ')
    end
    if p.type == 'enum' and (type(p.values) ~= 'table' or next(p.values) == nil) then
      return nil, 'param ' .. name .. ': enum needs values'
    end
    out[name] = {
      type = p.type,
      optional = p.optional == true,
      default = p.default,
      description = type(p.description) == 'string' and p.description or nil,
      min = type(p.min) == 'number' and p.min or nil,
      max = type(p.max) == 'number' and p.max or nil,
      max_length = is_integer(p.max_length) and p.max_length or nil,
      rich_text = p.rich_text == true,
      values = p.type == 'enum' and p.values or nil,
    }
  end
  return out
end

--- Validate request arguments against a checked spec. Returns the converted arguments, or nil and an error.
--- @param spec table
--- @param args table?
function params.validate(spec, args)
  if args == nil then
    args = {}
  end
  if type(args) ~= 'table' then
    return nil, 'args must be an object'
  end
  for name in pairs(args) do
    if not spec[name] then
      return nil, 'unexpected argument ' .. tostring(name)
    end
  end
  local out = {}
  for name, p in pairs(spec) do
    local v = args[name]
    if v == nil then
      v = p.default
    end
    if v == nil then
      if not p.optional then
        return nil, 'missing argument ' .. name
      end
    else
      local converted, err = types[p.type](v, p)
      if converted == nil then
        return nil, name .. ' ' .. err
      end
      out[name] = converted
    end
  end
  return out
end

return params
