-- Built-in actions (namespace `fctl.`).

local links = require('scripts.links')
local registry = require('scripts.registry')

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
      error('code must be 6-32 of A-Z, 0-9')
    end
    return links.offer(args.code, ctx.actor.principal, args.player)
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
