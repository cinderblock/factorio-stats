-- Pure helpers for the nested counter tables returned by LuaFlowStatistics::*_quality_counts:
--   { [quality_name] = { [prototype_name] = count } }
-- No game API use here, so this module is unit tested directly.

local counts = {}

--- Entries of `cur` that differ from `prev`. Counters are cumulative and never decrease within one game,
--- so an entry missing from `cur` is not a change. Returns nil when nothing changed.
--- @param prev table|nil
--- @param cur table
--- @return table|nil
function counts.diff(prev, cur)
  local out
  for quality, names in pairs(cur) do
    local prev_names = prev and prev[quality]
    local changed
    for name, value in pairs(names) do
      if not prev_names or prev_names[name] ~= value then
        changed = changed or {}
        changed[name] = value
      end
    end
    if changed then
      out = out or {}
      out[quality] = changed
    end
  end
  return out
end

--- Every { name, quality } pair with a non-zero count in either table, sorted for a stable order.
--- @param input table
--- @param output table
--- @return { name: string, quality: string }[]
function counts.entries(input, output)
  local seen, list = {}, {}
  for _, tbl in ipairs({ input, output }) do
    for quality, names in pairs(tbl) do
      for name, value in pairs(names) do
        local key = quality .. '\0' .. name
        if value ~= 0 and not seen[key] then
          seen[key] = true
          list[#list + 1] = { name = name, quality = quality }
        end
      end
    end
  end
  table.sort(list, function(a, b)
    if a.name ~= b.name then
      return a.name < b.name
    end
    return a.quality < b.quality
  end)
  return list
end

--- Drop trailing zeros so sparse history arrays stay small. Index 1 is the newest sample.
--- @param samples number[]
--- @return number[]
function counts.trim(samples)
  local n = #samples
  while n > 0 and samples[n] == 0 do
    samples[n] = nil
    n = n - 1
  end
  return samples
end

return counts
