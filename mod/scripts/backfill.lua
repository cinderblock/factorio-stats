-- Export the game's built-in statistics history, the 300 samples kept at each precision level, so the
-- daemon can show production from before this mod was added. Reading is spread across ticks with a fixed
-- budget of get_flow_count calls. Job state lives in `storage` so it resumes after a save and load.
--
-- All 600 reads for one prototype happen in the same tick, so every sample in a record shares one time
-- reference: sample i covers ticks [tick - i * span, tick - (i - 1) * span).

local counts = require('scripts.counts')
local kinds = require('scripts.kinds')
local collect = require('scripts.collect')

local backfill = {}

local READS_PER_ENTRY = 2 * kinds.SAMPLES

--- Whether a backfill is running or waiting to start.
function backfill.running()
  return storage.backfill ~= nil or storage.backfill_pending == true
end

--- Plan and start a backfill, replacing any running one. Returns the number of planned steps.
--- @return integer
function backfill.start()
  local plan = {}
  local precisions = kinds.useful_precisions(game.tick)
  for _, surface in pairs(game.surfaces) do
    for _, kind in ipairs(kinds.list) do
      for _, precision in ipairs(precisions) do
        plan[#plan + 1] = { surface = surface.name, kind = kind.name, precision = precision.name, span = precision.span }
      end
    end
  end
  storage.backfill_id = (storage.backfill_id or 0) + 1
  storage.backfill = { id = storage.backfill_id, plan = plan, i = 1, entries = nil, j = 1 }
  collect.emit({ type = 'backfill_start', id = storage.backfill_id, steps = #plan })
  return #plan
end

local function read_samples(stats, id, category, precision_index)
  local samples = {}
  for i = 1, kinds.SAMPLES do
    samples[i] = stats.get_flow_count({
      name = id,
      category = category,
      precision_index = precision_index,
      sample_index = i,
      count = true,
    })
  end
  return counts.trim(samples)
end

local function stats_for(step)
  local surface = game.surfaces[step.surface]
  if not (surface and surface.valid) then
    return nil
  end
  return kinds.by_name[step.kind].get(game.forces.player, surface)
end

--- Do up to `budget` reads of backfill work.
--- @param budget integer
function backfill.step(budget)
  local job = storage.backfill
  if not job then
    return
  end
  local reads = 0
  while reads + READS_PER_ENTRY <= budget do
    local step = job.plan[job.i]
    if not step then
      collect.emit({ type = 'backfill_done', id = job.id })
      storage.backfill = nil
      return
    end
    local stats = stats_for(step)
    if stats and not job.entries then
      job.entries = counts.entries(stats.input_quality_counts, stats.output_quality_counts)
      job.j = 1
    end
    local entry = stats and job.entries[job.j]
    if not entry then
      job.i = job.i + 1
      job.entries = nil
    else
      local kind = kinds.by_name[step.kind]
      local id = kinds.id(kind, entry.name, entry.quality)
      local precision_index = defines.flow_precision_index[step.precision]
      collect.emit({
        type = 'backfill',
        id = job.id,
        surface = step.surface,
        kind = step.kind,
        precision = step.precision,
        span = step.span,
        name = entry.name,
        quality = entry.quality,
        input = read_samples(stats, id, 'input', precision_index),
        output = read_samples(stats, id, 'output', precision_index),
      })
      reads = reads + READS_PER_ENTRY
      job.j = job.j + 1
    end
  end
end

return backfill
