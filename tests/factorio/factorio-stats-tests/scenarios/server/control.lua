-- An idle map for tests that run a real headless server (--start-server-load-scenario) and talk to it over RCON.

commands.add_command('test-echo', 'Replies with the tick and the parameter.', function(command)
  rcon.print(string.format('tick=%d %s', command.tick, command.parameter or ''))
end)

-- Deliberately desync-prone: game state written from a plain Lua local, which a peer that loaded the save (or
-- heavy mode's reload) has reset to 0. Positive control for the desync tests.
local counter = 0
commands.add_command('test-desync', 'Writes a Lua local into game state (desyncs).', function()
  counter = counter + 1
  storage.counter = counter
  rcon.print('counter=' .. counter)
end)
