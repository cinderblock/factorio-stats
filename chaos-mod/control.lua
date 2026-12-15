-- Example for Factorio Control: admin actions from the web that send enemy attacks and drop meteors.
--
-- This mod uses only Factorio Control's public API, so it doubles as a template for your own:
--
--   1. A remote interface with `factorio_control_manifest` (what actions and events exist, who may use them and
--      what arguments they take) and `factorio_control_action` (run one, with arguments already validated).
--   2. `remote.call('factorio-control', 'publish', topic, data)` to tell the web something happened.
--
-- Actions are named `<interface>.<action>`, so these are `fctl-chaos.attack` and `fctl-chaos.meteor`. Both are
-- admin actions, which in-game admins must allow first (map setting "Allow web admin actions", off by default).
-- Handlers run in the game's deterministic update on every peer: use storage and the game's RNG, never anything
-- local to one machine.

local INTERFACE = 'fctl-chaos'

local SIZES = { 'small', 'medium', 'big', 'behemoth' }
local KINDS = { 'biter', 'spitter' }

-- Where an action happens: a position, or near a player; on the given surface, the player's, or nauvis.
local TARGET_PARAMS = {
  surface = { type = 'surface', optional = true, description = 'Default: the player\'s surface, else nauvis' },
  position = { type = 'position', optional = true, description = 'Where; or give a player' },
  player = { type = 'player', optional = true, description = 'Near this player' },
}

local function with_target(extra)
  local spec = {}
  for k, v in pairs(TARGET_PARAMS) do
    spec[k] = v
  end
  for k, v in pairs(extra) do
    spec[k] = v
  end
  return spec
end

local function manifest()
  return {
    actions = {
      attack = {
        description = 'Spawn a group of enemies some distance away and send them to attack a spot.',
        role = 'admin',
        params = with_target({
          size = { type = 'enum', values = SIZES, default = 'small' },
          kind = { type = 'enum', values = KINDS, default = 'biter' },
          count = { type = 'integer', min = 1, max = 50, default = 10 },
          distance = { type = 'integer', min = 10, max = 200, default = 40, description = 'Spawn this far away' },
        }),
        rate = { per_minute = 2, burst = 1 },
      },
      meteor = {
        description = 'Drop a meteor: explosions, damage around the impact, and a huge rock left behind.',
        role = 'admin',
        params = with_target({
          size = { type = 'integer', min = 1, max = 10, default = 3 },
        }),
        rate = { per_minute = 2, burst = 1 },
      },
    },
    events = {
      attack = { description = 'Enemies were sent to attack', role = 'observe' },
      ['meteor-landed'] = { description = 'A meteor hit', role = 'observe' },
    },
  }
end

local function rng()
  storage.rng = storage.rng or game.create_random_generator()
  return storage.rng
end

--- The surface and position an action targets, from its arguments.
local function target(args)
  local position = args.position or (args.player and args.player.position)
  if not position then
    error('give a position or a player', 0)
  end
  local surface = args.surface or (args.player and args.player.surface) or game.surfaces.nauvis
  return surface, { x = position.x, y = position.y }
end

local function announce(key, surface, position)
  game.print({ key, position.x, position.y, surface.name })
end

local actions = {}

function actions.attack(args)
  local surface, goal = target(args)
  local angle = rng()() * 2 * math.pi
  local start = { x = goal.x + math.cos(angle) * args.distance, y = goal.y + math.sin(angle) * args.distance }
  local name = args.size .. '-' .. args.kind
  local group = surface.create_unit_group({ position = start, force = 'enemy' })
  local spawned = 0
  for _ = 1, args.count do
    local position = surface.find_non_colliding_position(name, start, 20, 0.5)
    local unit = position and surface.create_entity({ name = name, position = position, force = 'enemy' })
    if unit then
      group.add_member(unit)
      spawned = spawned + 1
    end
  end
  if spawned == 0 then
    group.destroy()
    error('no room for ' .. name .. ' near ' .. math.floor(start.x) .. ', ' .. math.floor(start.y), 0)
  end
  group.set_command({ type = defines.command.attack_area, destination = goal, radius = 16 })
  announce('fctl-chaos.attack', surface, goal)
  local result = { surface = surface.name, from = start, target = goal, enemy = name, spawned = spawned }
  remote.call('factorio-control', 'publish', INTERFACE .. '.attack', result)
  return result
end

function actions.meteor(args)
  local surface, impact = target(args)
  local size = args.size
  local radius = 2 + size
  local r = rng()
  surface.create_entity({ name = size >= 7 and 'massive-explosion' or 'big-explosion', position = impact })
  for _ = 1, size do
    local at = { x = impact.x + (r() * 2 - 1) * radius, y = impact.y + (r() * 2 - 1) * radius }
    surface.create_entity({ name = 'medium-explosion', position = at })
  end
  local hit = 0
  for _, entity in pairs(surface.find_entities_filtered({ position = impact, radius = radius })) do
    if entity.valid and entity.is_entity_with_health and entity.destructible then
      entity.damage(40 * size, 'neutral', 'explosion')
      hit = hit + 1
    end
  end
  local rock = surface.find_non_colliding_position('huge-rock', impact, radius, 1)
  if rock then
    surface.create_entity({ name = 'huge-rock', position = rock })
  end
  announce('fctl-chaos.meteor', surface, impact)
  local result = { surface = surface.name, position = impact, size = size, hit = hit, rock = rock ~= nil }
  remote.call('factorio-control', 'publish', INTERFACE .. '.meteor-landed', result)
  return result
end

remote.add_interface(INTERFACE, {
  factorio_control_manifest = manifest,
  factorio_control_action = function(action, args, ctx)
    local run = actions[action]
    if not run then
      error('unknown action ' .. tostring(action), 0)
    end
    return run(args, ctx)
  end,
})
