-- Built-in actions (namespace `fctl.`).

local combinators = require('scripts.combinators')
local links = require('scripts.links')
local registry = require('scripts.registry')
local roles = require('scripts.roles')

local builtins = {}

local MAX_CHAT = 500

--- Register the built-ins. Main chunk only.
--- @param events { on_web_event: integer }
function builtins.register(events)
  registry.builtin('fctl.ping', {
    description = 'Check the game is reachable. Returns the current tick.',
    role = 'observe',
  }, function()
    return { tick = game.tick }
  end)

  registry.builtin('fctl.chat', {
    description = 'Print a message in game chat, marked as coming from the web.',
    role = 'interact',
    params = { text = { type = 'string', rich_text = true, max_length = MAX_CHAT } },
    rate = { per_minute = 30, burst = 5 },
  }, function(args, ctx)
    game.print({ 'factorio-control.web-chat', ctx.actor.principal, args.text })
  end)

  registry.builtin('fctl.say', {
    description = 'Say something in chat as the linked player.',
    role = 'player',
    as_player = true,
    params = { text = { type = 'string', rich_text = true, max_length = MAX_CHAT } },
    rate = { per_minute = 30, burst = 5 },
  }, function(args, ctx)
    game.print({ 'factorio-control.web-say', ctx.player.name, args.text }, { color = ctx.player.chat_color })
  end)

  registry.builtin('fctl.raise', {
    description = 'Raise the on_web_event custom event for mods listening to it.',
    role = 'interact',
    params = {
      topic = { type = 'string', max_length = 100 },
      data = { type = 'json', optional = true },
    },
    rate = { per_minute = 600, burst = 60 },
  }, function(args, ctx)
    script.raise_event(events.on_web_event, {
      topic = args.topic,
      data = args.data,
      principal = ctx.actor.principal,
      request_id = ctx.id,
    })
  end)

  registry.builtin('fctl.link_offer', {
    description = 'Offer a link to a player; it takes effect when they type /fctl link <code> in game.',
    role = 'interact',
    params = {
      player = { type = 'player' },
      code = { type = 'string', max_length = 32 },
    },
    rate = { per_minute = 10, burst = 3 },
  }, function(args, ctx)
    if not args.code:match('^[A-Z0-9]+$') or #args.code < 6 then
      error('code must be 6-32 of A-Z, 0-9', 0)
    end
    return links.offer(args.code, ctx.actor.principal, args.player)
  end)

  registry.builtin('fctl.signals.set', {
    description = 'Set the signals every web combinator on a channel outputs. Replaces the previous set.',
    role = 'interact',
    params = {
      channel = { type = 'string', max_length = combinators.MAX_CHANNEL },
      signals = { type = 'json', description = '[{ signal = {type?, name, quality?}, count }]' },
    },
    rate = { per_minute = 600, burst = 60 },
  }, function(args, ctx)
    local ch = combinators.state(args.channel)
    if ch.write_role and not roles.at_least(ctx.actor.role, ch.write_role) then
      error('channel ' .. args.channel .. ' needs role ' .. ch.write_role .. ' to write', 0)
    end
    local signals, err = combinators.check_signals(args.signals)
    if not signals then
      error(err, 0)
    end
    combinators.set_outputs(args.channel, signals)
    return { count = #signals }
  end)

  registry.builtin('fctl.signals.get', {
    description = 'Read a channel: summed inputs of its combinators, and the outputs set from the web.',
    role = 'observe',
    params = { channel = { type = 'string', max_length = combinators.MAX_CHANNEL } },
  }, function(args, ctx)
    local ch = combinators.state(args.channel)
    if ch.read_role and not roles.at_least(ctx.actor.role, ch.read_role) then
      error('channel ' .. args.channel .. ' needs role ' .. ch.read_role .. ' to read', 0)
    end
    return ch
  end)

  registry.builtin('fctl.unlink', {
    description = 'Remove this principal\'s link to a player.',
    role = 'interact',
    params = { player = { type = 'player' } },
  }, function(args, ctx)
    return { removed = links.unlink(args.player, ctx.actor.principal) }
  end)
end

return builtins
