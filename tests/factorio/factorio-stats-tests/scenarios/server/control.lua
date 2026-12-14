-- An idle map for tests that run a real headless server (--start-server-load-scenario) and talk to it over RCON.

commands.add_command('test-echo', 'Replies with the tick and the parameter.', function(command)
  rcon.print(string.format('tick=%d %s', command.tick, command.parameter or ''))
end)
