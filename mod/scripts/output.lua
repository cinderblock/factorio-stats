-- Append-only JSON-lines output, split into segments.
--
-- Segments are named script-output/factorio-stats/<world>/<session tick>-<index>.jsonl; the `write` function
-- decides whether that is a real file or ignored (UDP). A new segment starts on every game load (a
-- "session") and whenever the current one reaches max_bytes, so the daemon can delete files it has finished
-- reading.
--
-- Records are buffered and written by flush(): every helpers.write_file call opens and closes the file, which
-- costs far more than the bytes written, so the caller flushes once every few ticks. Segment state is
-- deliberately not kept in `storage`: it describes this process's output, not the game, and must restart
-- after every load.

local output = {}
output.__index = output

output.ROOT = 'factorio-stats'
output.PROTOCOL = 1

--- @param opts { write: fun(path: string, data: string), encode: fun(t: table): string, world: string, session: integer, max_bytes?: integer }
function output.new(opts)
  return setmetatable({
    write = opts.write,
    encode = opts.encode,
    world = opts.world,
    session = opts.session,
    max_bytes = opts.max_bytes or 4 * 1024 * 1024,
    index = 0,
    path = nil,
    bytes = 0,
    buffer = {},
    buffered = 0,
  }, output)
end

function output:open_segment()
  self:flush()
  self.index = self.index + 1
  self.path = string.format('%s/%s/%012d-%04d.jsonl', output.ROOT, self.world, self.session, self.index)
  self.bytes = 0
  self:append({
    type = 'segment',
    tick = self.session,
    protocol = output.PROTOCOL,
    world = self.world,
    session = self.session,
    index = self.index,
  })
end

function output:append(record)
  local line = self.encode(record) .. '\n'
  self.buffer[#self.buffer + 1] = line
  self.bytes = self.bytes + #line
  self.buffered = self.buffered + #line
end

--- Take everything buffered so far, unwritten.
--- @return string
function output:take()
  local data = table.concat(self.buffer)
  self.buffer, self.buffered = {}, 0
  return data
end

--- Write everything buffered so far.
function output:flush()
  if self.buffer[1] then
    self.write(self.path, self:take())
  end
end

--- Write one record. `record.type` and `record.tick` must be set.
--- @param record table
function output:emit(record)
  if not self.path or self.bytes >= self.max_bytes then
    self:open_segment()
  end
  self:append(record)
end

return output
