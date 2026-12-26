-- One UDP stream to a listening daemon: numbered batches of records, kept until the daemon confirms it has
-- stored them. See docs/protocol.md, "UDP".
--
-- Pure bookkeeping: the caller provides the send function and the tick, and decides what to do with the
-- batches when the daemon stops answering.

local link = {}
link.__index = link

-- Most record bytes per datagram. The most UDP can carry is 65,507 bytes, the batch header included, and a
-- datagram costs the same (about 0.35 ms) however full it is.
link.MAX_PAYLOAD = 60000
-- Send an unconfirmed batch again after this many ticks.
link.RESEND_TICKS = 60
-- Unconfirmed for this long, or this many bytes waiting: the daemon is gone.
link.GIVE_UP_TICKS = 300
link.MAX_WAITING = 4 * 1024 * 1024
-- Batches sent again per call of resend().
local RESEND_BATCHES = 3

--- @param opts { send: fun(port: integer, data: string), world: string, stream: string, port: integer }
function link.new(opts)
  return setmetatable({
    send = opts.send,
    world = opts.world,
    stream = opts.stream,
    port = opts.port,
    -- Unconfirmed batches are batches[first..last]; numbering starts at 1.
    batches = {},
    first = 1,
    last = 0,
    waiting = 0,
  }, link)
end

function link:header(batch, part, parts)
  return string.format(
    '{"type":"packet","tick":%d,"world":"%s","stream":"%s","seq":%d,"from":%d,"part":%d,"parts":%d}\n',
    batch.tick,
    self.world,
    self.stream,
    batch.seq,
    self.first,
    part,
    parts
  )
end

--- Split text into pieces of at most `max` bytes without cutting a UTF-8 character.
--- @return string[]
function link.split(text, max)
  local pieces, from = {}, 1
  while from <= #text do
    local to = math.min(from + max - 1, #text)
    while to < #text and to > from and text:byte(to + 1) >= 0x80 and text:byte(to + 1) < 0xC0 do
      to = to - 1
    end
    pieces[#pieces + 1] = text:sub(from, to)
    from = to + 1
  end
  return pieces
end

function link:transmit(batch, tick)
  batch.sent = tick
  local pieces = link.split(batch.text, link.MAX_PAYLOAD)
  for part, piece in ipairs(pieces) do
    self.send(self.port, self:header(batch, part, #pieces) .. piece)
  end
end

--- Send whole lines of records as the next batch.
function link:push(text, tick)
  self.last = self.last + 1
  local batch = { seq = self.last, text = text, tick = tick }
  self.batches[batch.seq] = batch
  self.waiting = self.waiting + #text
  self:transmit(batch, tick)
end

--- The daemon has stored every batch up to `seq`.
function link:confirm(seq)
  while self.first <= math.min(seq, self.last) do
    self.waiting = self.waiting - #self.batches[self.first].text
    self.batches[self.first] = nil
    self.first = self.first + 1
  end
end

--- Send the oldest unconfirmed batches again if they have waited long enough.
function link:resend(tick)
  for seq = self.first, math.min(self.last, self.first + RESEND_BATCHES - 1) do
    local batch = self.batches[seq]
    if tick - batch.sent >= link.RESEND_TICKS then
      self:transmit(batch, tick)
    end
  end
end

--- Whether the daemon has stopped confirming.
function link:lost(tick)
  local oldest = self.batches[self.first]
  return oldest ~= nil and (tick - oldest.tick >= link.GIVE_UP_TICKS or self.waiting > link.MAX_WAITING)
end

--- Unconfirmed records, without batch headers.
function link:unconfirmed()
  local texts = {}
  for seq = self.first, self.last do
    texts[#texts + 1] = self.batches[seq].text
  end
  return table.concat(texts)
end

--- Unconfirmed batches for a file. They keep their numbers, because the daemon may have stored some of them
--- without its confirmation arriving; it skips those.
function link:to_file(tick)
  local texts = {}
  for seq = self.first, self.last do
    local batch = self.batches[seq]
    texts[#texts + 1] = self:header(batch, 1, 1) .. batch.text
  end
  texts[#texts + 1] = string.format('{"type":"packets_end","tick":%d}\n', tick)
  return table.concat(texts)
end

return link
