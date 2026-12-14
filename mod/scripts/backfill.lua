-- Export the game's built-in statistics history, the 300 samples kept at each precision level, so the
-- daemon can show production from before this mod was added. Reading is spread across ticks with a fixed
-- budget of get_flow_count calls per tick. Job state lives in `storage` so it resumes after a save and load.
--
-- One prototype's samples may take several ticks to read. Sample indices only shift when a sample closes
-- (on multiples of `span`), so reads stay consistent as long as no sample closes part way; if one does, the
-- prototype is read again. Every sample in a record therefore shares one time reference: sample i covers
-- ticks [anchor - i * span, anchor - (i - 1) * span) with anchor = floor((tick - 1) / span) * span.

local counts = require('scripts.counts')
local kinds = require('scripts.kinds')
local collect = require('scripts.collect')

local backfill = {}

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

--- The newest closed sample boundary for a precision at `tick`.
--- @param tick integer
--- @param span integer
--- @return integer
function backfill.anchor(tick, span)
  return math.floor(math.max(tick - 1, 0) / span) * span
end

--- Continue reading one prototype's history: `n` samples of input, then `n` of output, at most `budget`
--- reads. Pass the previous partial read (or nil) and the current anchor; a changed anchor starts over.
--- Pure apart from `get(category, sample_index)`, so it is unit tested directly.
--- @param read table|nil
--- @param anchor integer
--- @param n integer
--- @param budget integer
--- @param get fun(category: string, index: integer): number
--- @return table read, integer used, boolean done
function backfill.read_entry(read, anchor, n, budget, get)
  if not read or read.anchor ~= anchor then
    read = { anchor = anchor, n = n, k = 0, input = {}, output = {} }
  end
  local used = 0
  while read.k < 2 * read.n and used < budget do
    if read.k < read.n then
      read.input[read.k + 1] = get('input', read.k + 1)
    else
      read.output[read.k - read.n + 1] = get('output', read.k - read.n + 1)
    end
    read.k = read.k + 1
    used = used + 1
  end
  return read, used, read.k >= 2 * read.n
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
  while reads < budget do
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
      job.entries, job.read = nil, nil
    else
      local id = kinds.id(kinds.by_name[step.kind], entry.name, entry.quality)
      local precision_index = defines.flow_precision_index[step.precision]
      local anchor = backfill.anchor(game.tick, step.span)
      -- Samples older than the game are all zero; skip reading them.
      local n = math.min(kinds.SAMPLES, anchor / step.span)
      local read, used, done = backfill.read_entry(job.read, anchor, n, budget - reads, function(category, index)
        return stats.get_flow_count({
          name = id,
          category = category,
          precision_index = precision_index,
          sample_index = index,
          count = true,
        })
      end)
      -- Count at least one, so a prototype with nothing to read still uses budget.
      reads = reads + math.max(used, 1)
      job.read = read
      if done then
        collect.emit({
          type = 'backfill',
          id = job.id,
          surface = step.surface,
          kind = step.kind,
          precision = step.precision,
          span = step.span,
          name = entry.name,
          quality = entry.quality,
          input = counts.trim(read.input),
          output = counts.trim(read.output),
        })
        job.read = nil
        job.j = job.j + 1
      end
    end
  end
end

return backfill
