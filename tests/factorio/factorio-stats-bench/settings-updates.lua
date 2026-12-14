-- The benchmark runner writes config.lua next to this file for each configuration it measures. Only the
-- owning mod can change runtime settings, but any mod can change their defaults.
local config = require('config')

data.raw['bool-setting']['factorio-stats-enabled'].default_value = config.enabled
data.raw['int-setting']['factorio-stats-interval'].default_value = config.interval
