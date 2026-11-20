-- Faster cycles for tests. Only the owning mod can change runtime settings, but any mod can change defaults.
local function default(type, name, value)
  local setting = data.raw[type] and data.raw[type][name]
  if setting then
    setting.default_value = value
  end
end

default('int-setting', 'factorio-stats-interval', 1800)
default('int-setting', 'factorio-stats-tasks-per-tick', 10)
