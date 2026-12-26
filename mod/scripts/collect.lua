-- Periodic collection. Each cycle is split into small tasks (one per surface and statistic) that control.lua
-- spreads evenly over the interval, so no single tick does all the work. Flow statistics are diffed against what this session already wrote and only changed
-- counters are emitted.
--
-- All state here is process-local on purpose (see output.lua). On every load the first records of a session
-- are full snapshots, which is how the daemon detects restarts and save rollbacks. Nothing here may write to
-- `storage` or the game: whether a stream is running can differ between the server and the players.

local counts = require('scripts.counts')
local kinds = require('scripts.kinds')
local json = require('scripts.json')
local link = require('scripts.link')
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

-- The UDP stream to a daemon that is listening, or nil while records go to files. Process-local like
-- everything here: the daemon's next message after a load starts a new stream.
local stream

--- Only the server reads and writes in multiplayer (player index 0). In single player the local game does.
local function server()
  return game.is_multiplayer() and 0 or nil
end

local writers = {
  file = function(path, data)
    helpers.write_file(path, data, true, server())
  end,
  udp = function(_, data)
    stream:push(data, game.tick)
  end,
}

-- How often buffered records are written, per sink. Neither call's cost depends much on how much it writes
-- (measured on Windows: 2.6 to 4 ms for a file, 0.35 ms for a datagram), so records are collected first.
local FLUSH_TICKS = { file = 60, udp = 30 }

--- Where records go: 'file' (script-output/factorio-stats, whenever no daemon is listening) or 'udp'.
function collect.sink()
  return stream and 'udp' or 'file'
end

--- Whether to write buffered records this tick. `hold` keeps them out of files, not off a stream.
--- @param tick integer
--- @param hold boolean
--- @return boolean
function collect.flush_due(tick, hold)
  if not stream and hold then
    return false
  end
  return tick % FLUSH_TICKS[collect.sink()] == 0
    -- A full datagram gains nothing by waiting.
    or (stream ~= nil and state.out ~= nil and state.out.buffered >= link.MAX_PAYLOAD)
end

function collect.started()
  return state.out ~= nil
end

--- Write out buffered records, and look after the stream.
function collect.flush()
  if state.out then
    state.out:flush()
  end
  if not stream then
    return
  end
  stream:resend(game.tick)
  if stream:lost(game.tick) then
    -- Continue in files, so a daemon that is restarting misses nothing. What it has not confirmed goes first,
    -- in a file of its own that sorts before the new session's; then a new session, so the files make sense
    -- without the stream.
    local path = string.format('%s/%s/%012d-0000.jsonl', output.ROOT, stream.world, game.tick)
    local data = stream:to_file(game.tick)
    log('factorio-stats: the daemon stopped answering; writing to files')
    stream = nil
    writers.file(path, data)
    collect.reset()
  end
end

--- Start a stream with a new session (full snapshots, which restate every counter). Records not yet written or
--- confirmed go ahead of it. The next emit or tick starts the session.
local function start_stream(id, port)
  local waiting = stream and stream:unconfirmed() or ''
  if state.out then
    waiting = waiting .. state.out:take()
  end
  stream = link.new({
    send = function(to, data)
      helpers.send_udp(to, data, server())
    end,
    world = collect.session_opts().world,
    stream = id,
    port = port,
  })
  if waiting ~= '' then
    stream:push(waiting, game.tick)
  end
  collect.reset()
  log('factorio-stats: a daemon is listening on UDP port ' .. port)
end

--- Ask the game for messages from a daemon; they arrive as events in a later tick. Does nothing unless the
--- game was started with --enable-lua-udp.
function collect.poll_daemon()
  helpers.recv_udp(server())
end

--- Handle a message from a daemon: a greeting, a confirmation, or a request to start over.
--- @param port integer
--- @param payload string
--- @param may_start boolean
function collect.receive(port, payload, may_start)
  local message = helpers.json_to_table(payload)
  -- The greeting becomes the id of a new stream and is written into JSON as is.
  if type(message) ~= 'table' or type(message.hello) ~= 'string' or not message.hello:find('^%x+$') then
    return
  end
  if not stream then
    if may_start then
      start_stream(message.hello, port)
    end
  elseif message.reset == stream.stream then
    start_stream(message.hello, port)
  else
    -- A restarted daemon has a new port and carries on with the same stream.
    stream.port = port
    if message.stream == stream.stream and type(message.ack) == 'number' then
      stream:confirm(message.ack)
    end
  end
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
    write = writers[collect.sink()],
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
