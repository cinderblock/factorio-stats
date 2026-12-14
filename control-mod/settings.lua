data:extend({
  {
    -- Chat, public signal channels and web events.
    type = 'bool-setting',
    name = 'fctl-allow-interact',
    setting_type = 'runtime-global',
    default_value = true,
    order = 'a',
  },
  {
    -- Actions that act as a player who linked their web account with /fctl link.
    type = 'bool-setting',
    name = 'fctl-allow-player',
    setting_type = 'runtime-global',
    default_value = true,
    order = 'b',
  },
  {
    -- Actions that change the map: spawning enemies, disasters. Off until an in-game admin turns it on.
    type = 'bool-setting',
    name = 'fctl-allow-admin',
    setting_type = 'runtime-global',
    default_value = false,
    order = 'c',
  },
  {
    type = 'bool-setting',
    name = 'fctl-announce-admin',
    setting_type = 'runtime-global',
    default_value = true,
    order = 'd',
  },
  {
    -- Requests executed per tick; the rest wait in a queue.
    type = 'int-setting',
    name = 'fctl-requests-per-tick',
    setting_type = 'runtime-global',
    default_value = 10,
    minimum_value = 1,
    maximum_value = 1000,
    order = 'e',
  },
  {
    -- The daemon treats a missing heartbeat as "game paused or stopped" and holds requests.
    type = 'int-setting',
    name = 'fctl-heartbeat-interval',
    setting_type = 'runtime-global',
    default_value = 60,
    minimum_value = 10,
    maximum_value = 3600,
    order = 'f',
  },
  {
    -- How often web combinator inputs are read and changes sent to the web.
    type = 'int-setting',
    name = 'fctl-signal-interval',
    setting_type = 'runtime-global',
    default_value = 10,
    minimum_value = 1,
    maximum_value = 3600,
    order = 'g',
  },
  {
    -- Off: web combinators work without electricity.
    type = 'bool-setting',
    name = 'fctl-web-combinator-needs-power',
    setting_type = 'startup',
    default_value = true,
    order = 'a',
  },
})
