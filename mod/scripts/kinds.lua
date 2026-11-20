-- The flow statistics this mod exports, and how to read each one for a force and surface.

local kinds = {}

--- Ordered list so cycles and backfills run in a stable order.
kinds.list = {
  {
    name = 'item',
    quality = true,
    get = function(force, surface)
      return force.get_item_production_statistics(surface)
    end,
  },
  {
    name = 'fluid',
    quality = false,
    get = function(force, surface)
      return force.get_fluid_production_statistics(surface)
    end,
  },
  {
    name = 'build',
    quality = true,
    get = function(force, surface)
      return force.get_entity_build_count_statistics(surface)
    end,
  },
  {
    name = 'kill',
    quality = true,
    get = function(force, surface)
      return force.get_kill_count_statistics(surface)
    end,
  },
  {
    name = 'pollution',
    quality = false,
    get = function(_, surface)
      return surface.pollution_statistics
    end,
  },
}

kinds.by_name = {}
for _, kind in ipairs(kinds.list) do
  kinds.by_name[kind.name] = kind
end

--- The FlowStatisticsID for a prototype in this kind of statistics.
function kinds.id(kind, name, quality)
  if kind.quality then
    return { name = name, quality = quality }
  end
  return name
end

--- Precisions read during backfill, finest first. `span` is ticks per sample (each precision holds 300 samples).
kinds.precisions = {
  { name = 'one_hour', span = 720 },
  { name = 'ten_hours', span = 7200 },
  { name = 'fifty_hours', span = 36000 },
  { name = 'two_hundred_fifty_hours', span = 180000 },
  { name = 'one_thousand_hours', span = 720000 },
}
kinds.SAMPLES = 300

--- Which precisions are worth reading for a game that is `age` ticks old. A coarser precision only adds
--- information when the finer one before it does not already reach back to the start of the game.
--- @param age integer
--- @return { name: string, span: integer }[]
function kinds.useful_precisions(age)
  local out = {}
  for i, p in ipairs(kinds.precisions) do
    if i == 1 or kinds.precisions[i - 1].span * kinds.SAMPLES < age then
      out[#out + 1] = p
    end
  end
  return out
end

return kinds
