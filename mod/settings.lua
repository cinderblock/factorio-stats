data:extend({
  {
    type = 'bool-setting',
    name = 'factorio-stats-enabled',
    setting_type = 'runtime-global',
    default_value = true,
    order = 'a',
  },
  {
    -- How often (in game ticks) a full collection cycle starts. 60 = one game second.
    type = 'int-setting',
    name = 'factorio-stats-interval',
    setting_type = 'runtime-global',
    default_value = 60,
    minimum_value = 60,
    maximum_value = 216000,
    order = 'b',
  },
  {
    -- Upper bound on LuaFlowStatistics::get_flow_count calls per tick while backfilling history.
    type = 'int-setting',
    name = 'factorio-stats-backfill-budget',
    setting_type = 'runtime-global',
    default_value = 100,
    minimum_value = 1,
    maximum_value = 60000,
    order = 'd',
  },
})
