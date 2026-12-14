-- Append-only JSON-lines output, split into segment files.
--
-- Files go to script-output/factorio-control/<world>/<session tick>-<index>.jsonl. A new segment starts on every
-- game load (a "session") and whenever the current one reaches max_bytes, so the daemon can delete files it
-- has finished reading. Segment state is deliberately not kept in `storage`: it describes this process's
-- files, not the game, and must restart after every load.

local output = {}
output.__index = output

output.ROOT = 'factorio-control'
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
  }, output)
end

function output:open_segment()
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
  self.write(self.path, line)
  self.bytes = self.bytes + #line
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
