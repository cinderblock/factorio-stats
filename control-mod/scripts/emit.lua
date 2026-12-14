-- Records for the daemon, written to script-output/factorio-control/<world>/ (see docs/control-protocol.md).
--
-- The writer is process-local, like the stats mod's: every load starts a new session whose first records
-- restate everything the daemon needs (registry, links, lockdown), so it never depends on what came before.

local output = require('scripts.output')

local emit = {}

local out

--- Hook for control.lua: records that open every session.
emit.on_session = nil

local function write(path, data)
  -- In multiplayer only the server writes (player index 0). In single player the local game is the "server".
  helpers.write_file(path, data, true, game.is_multiplayer() and 0 or nil)
end

function emit.started()
  return out ~= nil
end

function emit.start_session()
  out = output.new({
    write = write,
    encode = helpers.table_to_json,
    world = storage.world_id,
    session = game.tick,
  })
  emit.record({
    type = 'session',
    world = storage.world_id,
    ticks_played = game.ticks_played,
    game_version = script.active_mods.base,
    mod_version = script.active_mods['factorio-control'],
    multiplayer = game.is_multiplayer(),
  })
  if emit.on_session then
    emit.on_session()
  end
end

--- Write a record, starting the session first if needed.
--- @param record table
function emit.record(record)
  if not out then
    emit.start_session()
  end
  record.tick = record.tick or game.tick
  out:emit(record)
end

return emit
