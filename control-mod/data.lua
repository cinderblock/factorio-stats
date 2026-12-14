-- The web combinator: a decider combinator whose inputs are published to the web and whose outputs are set from
-- the web. The script sets its decider to an always-true condition with one constant output per signal.

local NAME = 'fctl-web-combinator'
local TINT = { r = 0.55, g = 0.8, b = 1 }
local ICON = '__base__/graphics/icons/decider-combinator.png'
local icons = { { icon = ICON, tint = TINT } }

local entity = table.deepcopy(data.raw['decider-combinator']['decider-combinator'])
entity.name = NAME
entity.icon = nil
entity.icons = icons
entity.minable = { mining_time = 0.1, result = NAME }
entity.fast_replaceable_group = nil
entity.next_upgrade = nil
-- So remote callers can configure one by unit number (game.get_entity_by_unit_number).
table.insert(entity.flags, 'get-by-unit-number')
if not settings.startup['fctl-web-combinator-needs-power'].value then
  entity.energy_source = { type = 'void' }
end

data:extend({
  entity,
  {
    type = 'item',
    name = NAME,
    icons = icons,
    subgroup = 'circuit-network',
    place_result = NAME,
    order = 'c[combinators]-z[web-combinator]',
    stack_size = 50,
  },
  {
    type = 'recipe',
    name = NAME,
    enabled = false,
    ingredients = {
      { type = 'item', name = 'decider-combinator', amount = 1 },
      { type = 'item', name = 'electronic-circuit', amount = 5 },
    },
    results = { { type = 'item', name = NAME, amount = 1 } },
  },
})

table.insert(data.raw.technology['circuit-network'].effects, { type = 'unlock-recipe', recipe = NAME })
