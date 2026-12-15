-- Tests for factorio-control, run inside the real game's Lua: pure modules directly, and the request path
-- through the mod's own remote interface (the same code RCON batches run).

local harness = require('__factorio-stats-tests__.lib.harness')
local text = require('__factorio-control__.scripts.text')
local params = require('__factorio-control__.scripts.params')
local links = require('__factorio-control__.scripts.links')

local test, eq, ok = harness.test, harness.eq, harness.ok

-- A mod using the extension API.
local calls = {}
remote.add_interface('fctl-test', {
  factorio_control_manifest = function()
    return {
      actions = {
        echo = { role = 'interact', params = { n = { type = 'integer', min = 1, max = 10 } } },
        boom = { role = 'interact' },
        nuke = { description = 'admin only', role = 'admin' },
        as_me = { role = 'player', as_player = true },
        limited = { role = 'interact', rate = { per_minute = 1, burst = 1 } },
        defaulted = {}, -- no role: admin
      },
      events = { hello = { description = 'greeting' } },
    }
  end,
  factorio_control_action = function(action, args, ctx)
    calls[#calls + 1] = { action = action, args = args, ctx = ctx }
    if action == 'boom' then
      error('kaboom')
    end
    if action == 'as_me' then
      return { player = ctx.player.name }
    end
    return { n = args.n, principal = ctx.actor.principal, tick = ctx.tick }
  end,
})
remote.add_interface('fctl-bad', {
  factorio_control_manifest = function()
    return { actions = { x = { role = 'superuser' } }, events = { ['bad name!'] = {} } }
  end,
  factorio_control_action = function() end,
})
remote.add_interface('fctl-no-handler', {
  factorio_control_manifest = function()
    return { actions = { x = { role = 'interact' } } }
  end,
})

local web_events = {}
local function subscribe()
  local ids = remote.call('factorio-control', 'event_ids')
  script.on_event(ids.on_web_event, function(e)
    web_events[#web_events + 1] = e
  end)
end
script.on_init(subscribe)
script.on_load(subscribe)

local seq = 0
local function req(action, args, actor)
  seq = seq + 1
  return {
    id = 'r' .. seq,
    action = action,
    args = args,
    actor = actor or { principal = 'tester', role = 'interact' },
  }
end

--- Send a batch through the mod and return the acks.
local function send(...)
  local reply = remote.call('factorio-control', 'handle_batch', helpers.table_to_json({ v = 1, batch = { ... } }))
  ok(reply.acks, 'reply has acks: ' .. serpent.line(reply))
  return reply.acks
end

local function one(r)
  return send(r)[1]
end

-- text ------------------------------------------------------------------------------------------------------

test('text: control characters become spaces', function()
  eq(text.sanitize('a\nb\tc', 100), 'a b c')
end)

test('text: only display-only rich text tags survive', function()
  eq(text.sanitize('[item=iron-plate] [font=default-large-bold]big[/font] [img=x] [gps=1,2]', 100), '[item=iron-plate] big  [gps=1,2]')
end)

test('text: truncation never splits a character', function()
  eq(text.truncate('aé', 2), 'a') -- é is two bytes
  eq(text.truncate('aé', 3), 'aé')
  eq(text.truncate('abc', 10), 'abc')
end)

-- params ----------------------------------------------------------------------------------------------------

local spec = assert(params.check_spec({
  n = { type = 'integer', min = 1, max = 5 },
  kind = { type = 'enum', values = { 'a', 'b' }, optional = true },
  where = { type = 'surface', default = 'nauvis' },
  sig = { type = 'signal', optional = true },
  flag = { type = 'boolean', optional = true },
}))

test('params: converts and fills defaults', function()
  local args = assert(params.validate(spec, { n = 3, flag = false, sig = { name = 'iron-plate' } }))
  eq(args.n, 3)
  eq(args.flag, false)
  eq(args.where.name, 'nauvis')
  eq(args.sig, { type = 'item', name = 'iron-plate' })
end)

test('params: rejects bad input with a reason', function()
  local function err(args)
    local v, e = params.validate(spec, args)
    eq(v, nil)
    return e
  end
  eq(err({}), 'missing argument n')
  eq(err({ n = 6 }), 'n must be at most 5')
  eq(err({ n = 1.5 }), 'n must be an integer')
  eq(err({ n = 1, extra = 1 }), 'unexpected argument extra')
  eq(err({ n = 1, kind = 'c' }), 'kind must be one of a, b')
  eq(err({ n = 1, where = 'nowhere' }), 'where unknown surface nowhere')
  eq(err({ n = 1, sig = { name = 'no-such-item' } }), 'sig unknown item no-such-item')
  eq(err({ n = 1, sig = { type = 'virtual', name = 'signal-A', quality = 'mythic' } }), 'sig unknown quality mythic')
  eq(select(2, params.validate(spec, 'nope')), 'args must be an object')
end)

test('params: spec checks', function()
  ok(select(2, params.check_spec({ a = { type = 'teapot' } })):find('^param a: type must be one of '))
  eq(select(2, params.check_spec({ a = { type = 'enum' } })), 'param a: enum needs values')
  eq(select(2, params.check_spec({ ['a b'] = { type = 'string' } })), 'bad param name a b')
end)

-- links (module logic, in this scenario's own storage) ------------------------------------------------------

test('links: a code links only its player, once', function()
  storage.world_id = 'control-unit'
  links.init_storage()
  local p = game.get_player(1)
  links.offer('ABC123', 'web-user', p)
  eq(links.claim(p, 'NOPE00'), nil)
  eq(links.claim(p, 'ABC123'), 'web-user')
  eq(storage.links['web-user'][p.index], true)
  eq(select(2, links.claim(p, 'ABC123')), 'link-unknown', 'codes are single use')
  eq(links.principals_of(p), { 'web-user' })
  eq(links.unlink(p), 1)
  eq(storage.links['web-user'], nil)
end)

test('links: expired codes are refused', function()
  local p = game.get_player(1)
  links.offer('OLD000', 'web-user', p)
  storage.link_codes.OLD000.expires = game.tick - 1
  eq(select(2, links.claim(p, 'OLD000')), 'link-unknown')
end)

-- registry and requests, through the mod ----------------------------------------------------------------------

test('registry: discovers manifests and reports bad ones', function()
  remote.call('factorio-control', 'refresh')
  local s = remote.call('factorio-control', 'status')
  -- 8 built-ins + 6 from fctl-test + 2 from the chaos example
  eq(s.actions, 16)
  eq(s.events, 3)
  eq(s.errors, 3, 'superuser role, bad event name, actions without a handler')
end)

test('requests: run, deduplicate, and report the result', function()
  local ack = one(req('fctl-test.echo', { n = 3 }))
  eq(ack.status, 'done')
  eq(ack.result.n, 3)
  eq(ack.result.principal, 'tester')
  local again = one({ id = ack.id, action = 'fctl-test.echo', args = { n = 3 }, actor = { principal = 'tester', role = 'interact' } })
  eq(again.status, 'duplicate')
  eq(#calls, 1, 'a duplicate never runs')
end)

test('requests: rejections carry a code', function()
  local function code(r)
    local ack = one(r)
    eq(ack.status, 'rejected', serpent.line(ack))
    return ack.code
  end
  eq(code(req('fctl-test.echo', { n = 11 })), 'invalid_args')
  eq(code(req('fctl-test.nothing')), 'unknown_action')
  eq(code(req('fctl-test.echo', { n = 1 }, { principal = 'viewer', role = 'observe' })), 'forbidden')
  eq(code(req('fctl-test.nuke', nil, { principal = 'boss', role = 'admin' })), 'disabled_in_game')
  eq(code(req('fctl-test.defaulted', nil, { principal = 'tester', role = 'player' })), 'forbidden')
  eq(code(req('fctl-test.as_me', nil, { principal = 'tester', role = 'player', player = 1 })), 'not_linked')
  eq(code({ id = 'x', action = 'fctl.ping', actor = { principal = 'bad name', role = 'observe' } }), 'bad_request')
  eq(code({ id = 'y', action = 'fctl.ping', actor = { principal = 'p', role = 'root' } }), 'bad_request')
  local expired = req('fctl.ping', nil, { principal = 'p', role = 'observe' })
  expired.expires = game.tick - 1
  eq(code(expired), 'expired')
end)

test('requests: handler errors are reported, not raised', function()
  local ack = one(req('fctl-test.boom'))
  eq(ack.status, 'failed')
  ok(ack.error:find('kaboom'), ack.error)
end)

test('requests: admins may act as any player', function()
  local ack = one(req('fctl-test.as_me', nil, { principal = 'boss', role = 'admin', player = 1 }))
  eq(ack.status, 'done', serpent.line(ack))
  eq(ack.result.player, game.get_player(1).name)
end)

test('requests: per-action rate limit', function()
  eq(one(req('fctl-test.limited')).status, 'done')
  eq(one(req('fctl-test.limited')).code, 'rate_limited')
end)

test('requests: lockdown leaves only observe actions', function()
  remote.call('factorio-control', 'lockdown', true)
  eq(one(req('fctl-test.echo', { n = 1 })).code, 'lockdown')
  eq(one(req('fctl.ping', nil, { principal = 'p', role = 'observe' })).status, 'done')
  remote.call('factorio-control', 'lockdown', false)
  eq(one(req('fctl-test.echo', { n = 1 })).status, 'done')
end)

test('requests: bad envelopes', function()
  local function call(json)
    return remote.call('factorio-control', 'handle_batch', json)
  end
  eq(call('not json').error, 'bad_json')
  eq(call('{"v":2,"batch":[]}').error, 'unsupported_version')
  eq(call('{"v":1}').error, 'batch must be a list')
end)

test('built-ins: chat sanitizes, raise reaches subscribers', function()
  eq(one(req('fctl.chat', { text = 'hi [font=x]there[/font]' })).status, 'done')
  eq(one(req('fctl.raise', { topic = 'greet', data = { a = 1 } })).status, 'done')
  local e = web_events[#web_events]
  eq(e.topic, 'greet')
  eq(e.data, { a = 1 })
  eq(e.principal, 'tester')
end)

test('built-ins: chat text too long is cut, not rejected', function()
  eq(one(req('fctl.chat', { text = string.rep('x', 600) })).status, 'done')
end)

test('publish: only declared topics', function()
  remote.call('factorio-control', 'publish', 'fctl-test.hello', { who = 'world' })
  local okay = pcall(remote.call, 'factorio-control', 'publish', 'fctl-test.undeclared', {})
  eq(okay, false)
end)

test('requests: over the per-tick budget waits in the queue', function()
  local batch = {}
  for i = 1, 25 do
    batch[i] = req('fctl.ping', nil, { principal = 'p', role = 'observe' })
  end
  local acks = send(table.unpack(batch))
  local queued = 0
  for _, a in pairs(acks) do
    if a.status == 'queued' then
      queued = queued + 1
    end
  end
  -- Earlier tests used up part of this tick's budget of 10, so at least 15 wait.
  ok(queued >= 15, 'queued ' .. queued)
  eq(remote.call('factorio-control', 'status').queued, queued)
end)

local finish_at
script.on_event(defines.events.on_tick, function(e)
  if not finish_at then
    finish_at = e.tick + 4
    local passed = harness.run()
    if not passed then
      script.finish_test(false)
    end
  elseif e.tick >= finish_at then
    -- At most 25 pings at 10 per tick: drained within three ticks. The scenario's on_tick runs before the mod's,
    -- so after four of ours the mod has drained three times.
    local queued = remote.call('factorio-control', 'status').queued
    print('TEST ' .. (queued == 0 and 'PASS' or 'FAIL') .. ' requests: queue drains in later ticks (' .. queued .. ' left)')
    script.finish_test(queued == 0)
  end
end)
