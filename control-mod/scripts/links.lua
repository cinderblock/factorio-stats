-- Links between web principals and players. A principal may act as a player only after that player typed the
-- link code in game, so the player consents in a way the web side can't forge.
--
-- storage.links[principal][player_index] = true
-- storage.link_codes[code] = { principal, player_index, expires }

local emit = require('scripts.emit')

local links = {}

links.CODE_TTL = 10 * 60 * 60 -- ten game minutes

function links.init_storage()
  storage.links = storage.links or {}
  storage.link_codes = storage.link_codes or {}
end

--- All links, for the daemon: `[{ principal, player, index }]`.
function links.list()
  local list = {}
  for principal, players in pairs(storage.links) do
    for index in pairs(players) do
      local player = game.get_player(index)
      list[#list + 1] = { principal = principal, index = index, player = player and player.name }
    end
  end
  return list
end

function links.emit_all()
  emit.record({ type = 'links', links = links.list() })
end

local function prune_codes()
  for code, offer in pairs(storage.link_codes) do
    if offer.expires < game.tick then
      storage.link_codes[code] = nil
    end
  end
end

--- Offer a link: the daemon picked a random code and shows it to the web user.
function links.offer(code, principal, player)
  prune_codes()
  storage.link_codes[code] = { principal = principal, player_index = player.index, expires = game.tick + links.CODE_TTL }
  return { expires = game.tick + links.CODE_TTL }
end

--- A player typed `/fctl link <code>`. Returns the principal, or nil and a locale key.
function links.claim(player, code)
  prune_codes()
  local offer = storage.link_codes[code]
  if not offer then
    return nil, 'link-unknown'
  end
  if offer.player_index ~= player.index then
    return nil, 'link-wrong-player'
  end
  storage.link_codes[code] = nil
  storage.links[offer.principal] = storage.links[offer.principal] or {}
  storage.links[offer.principal][player.index] = true
  emit.record({ type = 'link', event = 'linked', principal = offer.principal, index = player.index, player = player.name })
  return offer.principal
end

--- Remove links of a player: all of them, or only to one principal. Returns how many were removed.
function links.unlink(player, principal)
  local removed = 0
  for p, players in pairs(storage.links) do
    if (principal == nil or p == principal) and players[player.index] then
      players[player.index] = nil
      if next(players) == nil then
        storage.links[p] = nil
      end
      removed = removed + 1
      emit.record({ type = 'link', event = 'unlinked', principal = p, index = player.index, player = player.name })
    end
  end
  return removed
end

function links.principals_of(player)
  local list = {}
  for principal, players in pairs(storage.links) do
    if players[player.index] then
      list[#list + 1] = principal
    end
  end
  table.sort(list)
  return list
end

return links
