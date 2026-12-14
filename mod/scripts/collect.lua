-- Periodic collection. Each cycle is split into small tasks (one per surface and statistic) that control.lua
-- spreads evenly over the interval, so no single tick does all the work. Flow statistics are diffed against what this session already wrote and only changed
-- counters are emitted.
--
-- All state here is process-local on purpose (see output.lua). On every load the first records of a session
-- are full snapshots, which is how the daemon detects restarts and save rollbacks.

local counts = require('scripts.counts')
local kinds = require('scripts.kinds')
local json = require('scripts.json')
local output = require('scripts.output')

local collect = {}

local state

function collect.reset()
  state = {
    out = nil,
    -- Tasks live at queue[head..tail]; consumed slots are set to nil, so never use #queue.
    queue = {},
    head = 1,
    tail = 0,
    queued_at = 0,
    last_flow = {},
    surfaces_sig = nil,
    research_sig = nil,
  }
end
collect.reset()

-- Where records go. 'file': script-output/factorio-stats, the default. 'stdout': printed, each line prefixed
-- with STDOUT_PREFIX and the world id, for a daemon that runs the server and reads its output. Process-local
-- on purpose: the daemon asks for stdout every time it starts the server, and nothing else ever sees it.
local sink = 'file'
collect.STDOUT_PREFIX = 'factorio-stats '

local writers = {
  file = function(path, data)
    -- In multiplayer only the server writes (player index 0). In single player the local game is the "server".
    helpers.write_file(path, data, true, game.is_multiplayer() and 0 or nil)
  end,
  stdout = function(_, data)
    -- One print for everything buffered; drop the final newline print adds back.
    print(data:sub(1, -2))
  end,
}

-- How often buffered records are written, per sink. A helpers.write_file call costs milliseconds however little
-- it writes (it opens and closes the file; measured about 4 ms on Windows), and the daemon looks for new
-- files once a second anyway. A print to the daemon's pipe is cheap, so records can leave sooner.
local FLUSH_TICKS = { file = 60, stdout = 10 }

--- Ticks between writes of buffered records for the current sink.
--- @return integer
function collect.flush_ticks()
  return FLUSH_TICKS[sink]
end

function collect.started()
  return state.out ~= nil
end

--- Write out buffered records.
function collect.flush()
  if state.out then
    state.out:flush()
  end
end

--- Switch where records go ('file' or 'stdout'). Records not yet written are dropped and a new session (full
--- snapshots, which restate every counter) starts on the new sink, so a reader of only the new sink gets a
--- complete stream and nothing is split between the two.
--- @param name string
--- @return boolean switched
function collect.set_sink(name)
  if not writers[name] then
    error('unknown sink ' .. tostring(name))
  end
  if name == sink then
    return false
  end
  sink = name
  collect.reset()
  return true
end

function collect.sink()
  return sink
end

--- Pending task count, for status reporting.
function collect.pending()
  return state.tail - state.head + 1
end

--- Ticks since the current cycle was queued.
function collect.cycle_age()
  return game.tick - state.queued_at
end

local function force()
  return game.forces.player
end

local function seed()
  local surface = game.surfaces.nauvis or game.surfaces[1]
  return surface and surface.map_gen_settings.seed or 0
end

--- Write a record, starting the session first if needed.
--- @param record table
function collect.emit(record)
  if not state.out then
    collect.start_session()
  end
  record.tick = record.tick or game.tick
  state.out:emit(record)
end

local function players_record()
  local list = {}
  for _, p in pairs(game.players) do
    list[#list + 1] = {
      name = p.name,
      index = p.index,
      online = p.connected,
      online_time = p.online_time,
      last_online = p.last_online,
      admin = p.admin,
    }
  end
  return { type = 'players', players = list }
end

function collect.emit_players()
  collect.emit(players_record())
end

local function surfaces_record()
  local list, sig = {}, {}
  for _, surface in pairs(game.surfaces) do
    local entry = {
      name = surface.name,
      index = surface.index,
      planet = surface.planet and surface.planet.name or nil,
      platform = surface.platform and surface.platform.name or nil,
    }
    list[#list + 1] = entry
    sig[#sig + 1] = table.concat({ entry.index, entry.name, entry.planet or '', entry.platform or '' }, '|')
  end
  return { type = 'surfaces', surfaces = list }, table.concat(sig, ';')
end

local function check_surfaces()
  local record, sig = surfaces_record()
  if sig ~= state.surfaces_sig then
    state.surfaces_sig = sig
    collect.emit(record)
  end
end

local function heartbeat()
  collect.emit({
    type = 'heartbeat',
    ticks_played = game.ticks_played,
    speed = game.speed,
    paused = game.tick_paused,
    players_online = #game.connected_players,
    rockets_launched = force().rockets_launched,
  })
end

local function evolution()
  local enemy = game.forces.enemy
  if not enemy then
    return
  end
  local surfaces, any = {}, false
  for _, surface in pairs(game.surfaces) do
    if surface.planet then
      any = true
      surfaces[surface.name] = {
        factor = enemy.get_evolution_factor(surface),
        time = enemy.get_evolution_factor_by_time(surface),
        pollution = enemy.get_evolution_factor_by_pollution(surface),
        spawners = enemy.get_evolution_factor_by_killing_spawners(surface),
      }
    end
  end
  if any then
    collect.emit({ type = 'evolution', surfaces = surfaces })
  end
end

local function research()
  local f = force()
  local researched, total = 0, 0
  for _, tech in pairs(f.technologies) do
    total = total + 1
    if tech.researched then
      researched = researched + 1
    end
  end
  local queue = {}
  for i, tech in ipairs(f.research_queue or {}) do
    queue[i] = tech.name
  end
  local current = f.current_research and f.current_research.name or nil
  local progress = f.research_progress
  local sig = table.concat({ current or '', progress, researched, table.concat(queue, ',') }, '|')
  if sig == state.research_sig then
    return
  end
  state.research_sig = sig
  collect.emit({
    type = 'research',
    current = current,
    progress = progress,
    queue = queue,
    researched = researched,
    total = total,
  })
end

local function flow(surface_name, kind)
  local surface = game.surfaces[surface_name]
  if not (surface and surface.valid) then
    return
  end
  local stats = kind.get(force(), surface)
  if not stats then
    return
  end
  local input, out = stats.input_quality_counts, stats.output_quality_counts
  local key = surface_name .. '/' .. kind.name
  local prev = state.last_flow[key]
  state.last_flow[key] = { input = input, output = out }
  if not prev then
    -- First read this session: a full snapshot, even when empty, so the daemon knows the baseline.
    collect.emit({ type = 'flow', surface = surface_name, kind = kind.name, full = true, input = input, output = out })
    return
  end
  local din, dout = counts.diff(prev.input, input), counts.diff(prev.output, out)
  if din or dout then
    collect.emit({
      type = 'flow',
      surface = surface_name,
      kind = kind.name,
      full = false,
      input = din or {},
      output = dout or {},
    })
  end
end

local function push(fn, ...)
  local args = { ... }
  state.tail = state.tail + 1
  state.queue[state.tail] = function()
    fn(table.unpack(args))
  end
end

--- Queue one collection cycle. Returns false if the previous cycle has not finished yet.
--- @return boolean
function collect.queue_cycle()
  if collect.pending() > 0 then
    return false
  end
  state.queue, state.head, state.tail, state.queued_at = {}, 1, 0, game.tick
  push(heartbeat)
  push(check_surfaces)
  push(evolution)
  push(research)
  for _, surface in pairs(game.surfaces) do
    for _, kind in ipairs(kinds.list) do
      push(flow, surface.name, kind)
    end
  end
  return true
end

--- Run up to `n` queued tasks.
--- @param n integer
function collect.step(n)
  local queue = state.queue
  for _ = 1, n do
    if state.head > state.tail then
      return
    end
    local task = queue[state.head]
    queue[state.head] = nil
    state.head = state.head + 1
    task()
  end
end

--- Start a new output session: header records, then an immediate cycle.
--- @param opts { world: string, interval: integer }
function collect.start_session(opts)
  opts = opts or collect.session_opts()
  state.out = output.new({
    write = writers[sink],
    prefix = sink == 'stdout' and (collect.STDOUT_PREFIX .. opts.world .. ' ') or nil,
    encode = json.encode,
    world = opts.world,
    session = game.tick,
  })
  local mods = {}
  for name, version in pairs(script.active_mods) do
    mods[name] = version
  end
  collect.emit({
    type = 'session',
    world = opts.world,
    ticks_played = game.ticks_played,
    game_version = script.active_mods.base,
    mod_version = script.active_mods['factorio-stats'],
    mods = mods,
    seed = seed(),
    multiplayer = game.is_multiplayer(),
    interval = opts.interval,
    speed = game.speed,
  })
  collect.emit_players()
  state.queue, state.head, state.tail = {}, 1, 0
  collect.queue_cycle()
end

--- Overridden by control.lua so lazily started sessions get the same options.
function collect.session_opts()
  return { world = storage.world_id, interval = 60 }
end

return collect
