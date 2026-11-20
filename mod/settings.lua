data:extend({
  {
    type = 'bool-setting',
    name = 'factorio-stats-enabled',
    setting_type = 'runtime-global',
    default_value = true,
    order = 'a',
  },
  {
    -- How often (in game ticks) a full collection cycle starts. 3600 = one game minute.
    type = 'int-setting',
    name = 'factorio-stats-interval',
    setting_type = 'runtime-global',
    default_value = 3600,
    minimum_value = 60,
    maximum_value = 216000,
    order = 'b',
  },
  {
    -- Collection work is split into small tasks, run this many per tick until the cycle is done.
    type = 'int-setting',
    name = 'factorio-stats-tasks-per-tick',
    setting_type = 'runtime-global',
    default_value = 1,
    minimum_value = 1,
    maximum_value = 100,
    order = 'c',
  },
  {
    -- Upper bound on LuaFlowStatistics::get_flow_count calls per tick while backfilling history.
    type = 'int-setting',
    name = 'factorio-stats-backfill-budget',
    setting_type = 'runtime-global',
    default_value = 600,
    minimum_value = 600,
    maximum_value = 60000,
    order = 'd',
  },
})
