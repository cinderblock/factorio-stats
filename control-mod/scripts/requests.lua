-- Requests from the daemon: envelope parsing, authorization, deduplication, rate limits and execution.
--
-- A batch arrives as the parameter of `/fctl` over RCON. Console commands are input actions, so the handler
-- runs in the same tick on every peer and may change game state. Each request is acknowledged synchronously
-- (the RCON reply) and its outcome is also written as a `result` record, which is the durable log.

local emit = require('scripts.emit')
local params = require('scripts.params')
local registry = require('scripts.registry')
local roles = require('scripts.roles')

local requests = {}

requests.PROTOCOL = 1
local MAX_ID = 64
local MAX_PRINCIPAL = 64
local SEEN_CAP = 10000
local QUEUE_CAP = 1000

-- Ring buffers keep explicit head/tail counters: consumed slots are nil, so `#t` is meaningless.
local function ring()
  return { items = {}, head = 1, tail = 0 }
end

function requests.init_storage()
  storage.seen = storage.seen or {}
  storage.seen_order = storage.seen_order or ring()
  storage.queue = storage.queue or ring()
  storage.buckets = storage.buckets or {}
  storage.budget = storage.budget or { tick = -1, used = 0 }
end

local function setting(name)
  return settings.global[name].value
end

local function remember(id)
  storage.seen[id] = game.tick
  local order = storage.seen_order
  order.tail = order.tail + 1
  order.items[order.tail] = id
  while order.tail - order.head + 1 > SEEN_CAP do
    storage.seen[order.items[order.head]] = nil
    order.items[order.head] = nil
    order.head = order.head + 1
  end
end

function requests.queued()
  return storage.queue.tail - storage.queue.head + 1
end

--- Token bucket per action, in game ticks. Returns true if a token was taken.
local function take_token(name, rate)
  if not rate then
    return true
  end
  local b = storage.buckets[name]
  if not b then
    b = { tokens = rate.burst, tick = game.tick }
    storage.buckets[name] = b
  end
  b.tokens = math.min(rate.burst, b.tokens + (game.tick - b.tick) * rate.per_minute / 3600)
  b.tick = game.tick
  if b.tokens < 1 then
    return false
  end
  b.tokens = b.tokens - 1
  return true
end

local function check_shape(req)
  if type(req) ~= 'table' then
    return 'request must be an object'
  end
  if type(req.id) ~= 'string' or #req.id == 0 or #req.id > MAX_ID then
    return 'id must be a string of 1-' .. MAX_ID .. ' bytes'
  end
  if type(req.action) ~= 'string' then
    return 'action must be a string'
  end
  local actor = req.actor
  if type(actor) ~= 'table' or type(actor.principal) ~= 'string' or #actor.principal == 0 then
    return 'actor.principal must be a string'
  end
  if #actor.principal > MAX_PRINCIPAL or not actor.principal:match('^[%w_%-%.@:]+$') then
    return 'actor.principal must be at most ' .. MAX_PRINCIPAL .. ' of [A-Za-z0-9_-.@:]'
  end
  if not roles.valid(actor.role) then
    return 'actor.role must be observe, interact, player or admin'
  end
  if req.expires ~= nil and type(req.expires) ~= 'number' then
    return 'expires must be a tick'
  end
end

--- Everything that can reject a request, checked at arrival and again right before it runs. Returns the
--- action definition, validated arguments and the player acted as; or nil, an error code and a message.
local function authorize(req)
  if req.expires and req.expires < game.tick then
    return nil, 'expired', 'expired at tick ' .. req.expires
  end
  local def = registry.action(req.action)
  if not def then
    return nil, 'unknown_action', req.action
  end
  local actor = req.actor
  if storage.lockdown and def.role ~= 'observe' then
    return nil, 'lockdown', 'an in-game admin locked web control down'
  end
  if not roles.at_least(actor.role, def.role) then
    return nil, 'forbidden', req.action .. ' needs role ' .. def.role
  end
  local gate = roles.SETTING[def.role]
  if gate and not setting(gate) then
    return nil, 'disabled_in_game', gate .. ' is off'
  end
  local player
  if def.as_player then
    player = actor.player ~= nil and (type(actor.player) == 'string' or type(actor.player) == 'number')
      and game.get_player(actor.player)
    if not player then
      return nil, 'invalid_args', 'actor.player must name a player'
    end
    local links = storage.links[actor.principal]
    if actor.role ~= 'admin' and not (links and links[player.index]) then
      return nil, 'not_linked', player.name .. ' has not linked ' .. actor.principal .. ' (/fctl link)'
    end
  end
  local args, err = params.validate(def.params, req.args)
  if not args then
    return nil, 'invalid_args', err
  end
  return def, args, player
end

local function result_record(req, ok, value)
  local record = { type = 'result', id = req.id, action = req.action, principal = req.actor.principal, ok = ok }
  if ok then
    -- Results must survive JSON encoding; drop anything that doesn't (LuaObjects, functions).
    if value ~= nil and pcall(helpers.table_to_json, { v = value }) then
      record.result = value
    end
  else
    record.error = value
  end
  return record
end

--- Run an authorized request now. Returns the ack.
local function execute(req)
  local def, args, player = authorize(req)
  if not def then
    local code, message = args, player
    emit.record(result_record(req, false, { code = code, message = message }))
    return { id = req.id, status = 'rejected', code = code, error = message }
  end
  if not take_token(req.action, def.rate) then
    emit.record(result_record(req, false, { code = 'rate_limited', message = req.action }))
    return { id = req.id, status = 'rejected', code = 'rate_limited', error = req.action }
  end
  local ctx = {
    id = req.id,
    action = req.action,
    actor = { principal = req.actor.principal, role = req.actor.role },
    player = player,
    tick = game.tick,
  }
  local ok, value = pcall(registry.call, req.action, def, args, ctx)
  if def.role == 'admin' and setting('fctl-announce-admin') then
    game.print({ 'factorio-control.announce', req.actor.principal, req.action })
  end
  if ok then
    local record = result_record(req, true, value)
    emit.record(record)
    return { id = req.id, status = 'done', result = record.result }
  end
  local message = tostring(value)
  emit.record(result_record(req, false, { code = 'failed', message = message }))
  return { id = req.id, status = 'failed', code = 'failed', error = message }
end

local function take_budget()
  local budget = storage.budget
  if budget.tick ~= game.tick then
    budget.tick, budget.used = game.tick, 0
  end
  if budget.used >= setting('fctl-requests-per-tick') then
    return false
  end
  budget.used = budget.used + 1
  return true
end

--- Handle one request from a batch. Returns its ack.
function requests.handle(req)
  local bad = check_shape(req)
  if bad then
    return { id = type(req) == 'table' and type(req.id) == 'string' and req.id or nil, status = 'rejected', code = 'bad_request', error = bad }
  end
  if storage.seen[req.id] then
    return { id = req.id, status = 'duplicate', tick = storage.seen[req.id] }
  end
  remember(req.id)
  local def, code, message = authorize(req)
  if not def then
    emit.record(result_record(req, false, { code = code, message = message }))
    return { id = req.id, status = 'rejected', code = code, error = message }
  end
  if take_budget() then
    return execute(req)
  end
  local queue = storage.queue
  if requests.queued() >= QUEUE_CAP then
    emit.record(result_record(req, false, { code = 'busy', message = 'queue full' }))
    return { id = req.id, status = 'rejected', code = 'busy', error = 'queue full' }
  end
  queue.tail = queue.tail + 1
  queue.items[queue.tail] = req
  return { id = req.id, status = 'queued' }
end

--- Handle a JSON batch `{ v, batch = [request...] }`. Returns the reply table.
--- @param json string
function requests.handle_batch(json)
  local data = helpers.json_to_table(json)
  if type(data) ~= 'table' then
    return { v = requests.PROTOCOL, tick = game.tick, error = 'bad_json' }
  end
  if data.v ~= requests.PROTOCOL then
    return { v = requests.PROTOCOL, tick = game.tick, error = 'unsupported_version' }
  end
  if type(data.batch) ~= 'table' then
    return { v = requests.PROTOCOL, tick = game.tick, error = 'batch must be a list' }
  end
  local acks = {}
  for i, req in ipairs(data.batch) do
    acks[i] = requests.handle(req)
  end
  return { v = requests.PROTOCOL, tick = game.tick, acks = acks }
end

--- Run queued requests within this tick's budget (on_tick).
function requests.drain()
  local queue = storage.queue
  while queue.head <= queue.tail and take_budget() do
    local req = queue.items[queue.head]
    queue.items[queue.head] = nil
    queue.head = queue.head + 1
    execute(req)
  end
end

return requests
