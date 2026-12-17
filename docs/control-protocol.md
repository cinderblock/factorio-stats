# Web control (factorio-control)

The `factorio-control` mod (`control-mod/`) lets authorized web clients act in the game: chat, custom events,
circuit signals through the web combinator, and actions that other mods register. Requests go web → daemon →
RCON → mod; results and game state come back through files the daemon tails, the same way the stats do
([protocol.md](protocol.md)).

```
web client ──HTTP──▶ daemon ──RCON /fctl {…}──▶ factorio-control ──▶ handler (built-in or another mod)
     ▲                 │  ▲                            │
     └──SSE────────────┘  └── script-output/factorio-control/*.jsonl
```

## Setup

1. Install `factorio-control` on the server (and, for the examples, `factorio-control-chaos`).
2. Start the server with RCON on loopback: `--rcon-bind 127.0.0.1:27015 --rcon-password <password>`.
3. Run the daemon with `--rcon-addr 127.0.0.1:27015 --rcon-password-file <file> --control-db <path>`.
4. Give each caller its own token: `factorio-stats control token create --name <name> --role <role>`.

The dashboard's **Control** tab (`/?view=control`, [`web/src/control/`](../web/src/control/)) is a ready-made
client: sign in with a token, run any action you may call from a form generated from its schema, edit channel
outputs, and follow results and events on the stream. The token is kept in the browser's `localStorage` until
you sign out.

Anyone with the RCON password can run any Lua on the server, so the password stays in a file only the daemon can
read, and RCON stays on loopback. The daemon is the real gate; the mod's own checks are defense in depth.

## Security

**Roles**, weakest first. Each action declares the least role that may call it.

| role       | may                                                                        |
| ---------- | -------------------------------------------------------------------------- |
| `observe`  | read status, signals and events; `fctl.ping`                               |
| `interact` | chat, raise web events, write channels open to it                          |
| `player`   | act as a player who linked this principal in game                          |
| `admin`    | everything, including map-changing actions, and act as any player unlinked |

- **Tokens.** `fctl_` + 64 hex digits from the OS random generator; the control DB keeps only SHA-256 hashes.
  `--actions a,b,prefix*` narrows a token to some actions. `control token revoke <name>` revokes; creating the
  same name again rotates the token and keeps the audit trail.
- **In-game consent.** Map settings: _Allow web chat and events_ (on), _Allow web actions as linked players_
  (on), _Allow web admin actions_ (**off**), _Announce web admin actions_ (on). `/fctl lockdown on` refuses
  everything but `observe` actions until `/fctl lockdown off`.
- **Player links.** A `player` action needs the player's consent: the web calls `fctl.link_offer {player, code}`
  with a code it shows its user (6-32 of `A-Z 0-9`, valid ten game minutes), and the player types
  `/fctl link <code>`. `/fctl unlink` removes a player's links; `fctl.unlink` removes one from the web side.
- **Rate limits.** Per principal × action in the daemon (the action's `rate`, else by role: observe 120/min
  burst 20, interact 60/min burst 5, player 30/min burst 5, admin 6/min burst 2), plus 3000/min across everyone.
  The mod adds per-action limits in game ticks, a per-tick budget (`fctl-requests-per-tick`) and a queue of 1000.
- **Audit.** Every request leaves rows in the control DB's append-only `audit` table: `denied` (refused by the
  daemon, with the reason), `submitted` (with arguments and client IP), `ack` (the mod's answer), `failed` (not
  delivered) and `result` (from the mod's output, with the game tick). `factorio-stats control audit
[--principal …] [--request …]` prints them.
- **Text.** Chat is capped at 500 bytes; control characters become spaces and only display-only rich text tags
  (`[item]`, `[gps]`, …) survive.

## HTTP API

Every route needs `Authorization: Bearer <token>`. Errors are `{"code", "error"}`.

| route                                      | does                                                                                                               |
| ------------------------------------------ | ------------------------------------------------------------------------------------------------------------------ |
| `GET /api/control/status`                  | `world`, `tick`, `running`, `players_online`, `lockdown`, `registry_errors`, your `principal` and `linked_players` |
| `GET /api/control/actions`                 | every action: `name`, `description`, `role`, `as_player`, `rate`, `args` (JSON Schema), `allowed` (for you)        |
| `POST /api/control/actions/{name}`         | run an action. Body `{"args": {…}, "as_player": "name"}`, both optional                                            |
| `GET /api/control/channels`                | channels you may read: `name`, `inputs`, `outputs`, `read_role`, `write_role`                                      |
| `GET /api/control/channels/{name}`         | one channel                                                                                                        |
| `PUT /api/control/channels/{name}/outputs` | body `{"signals": [{"signal": {"type", "name", "quality"}, "count"}]}`; runs `fctl.signals.set`                    |
| `GET /api/control/requests/{id}`           | a request's audit trail and `result` (yours; admins see all)                                                       |
| `GET /api/control/stream`                  | server-sent events, below                                                                                          |

Running an action answers with the mod's ack, `{"id", "status", "code"?, "error"?, "result"?}`:

| HTTP | ack `status`          | meaning                                                                                                                                                                     |
| ---- | --------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 200  | `done`                | ran this tick; `result` is what the action returned                                                                                                                         |
| 202  | `queued`, `duplicate` | will run (or already did); the result arrives on the stream                                                                                                                 |
| 422  | `rejected`, `failed`  | the mod refused it (`code`: `forbidden`, `disabled_in_game`, `not_linked`, `invalid_args`, `lockdown`, `rate_limited`, `busy`, `expired`, …) or the handler raised an error |

Refusals from the daemon itself: 401 `unauthorized`, 403 (`forbidden`, `not_allowed`, `not_linked`,
`lockdown`), 404 `not_found` (unknown action), 400 `invalid_args`, 429 `rate_limited` with `Retry-After`, 503
`game_paused` or `no_game`, 502 `link_unavailable`.

**Paused games.** While a server is auto-paused (nobody online), every RCON command makes the game run one tick.
So the daemon sends nothing while heartbeats are stale: it holds requests for up to `--control-paused-hold`
seconds (default 60) and then fails them with `game_paused`.

**Delivery.** If RCON drops before the reply arrives, the daemon resends once with the same request id; the mod
remembers the last 10000 ids and answers a resend with `duplicate` instead of running it twice.

### Stream

`EventSource` can't send an `Authorization` header, so read the stream with `fetch` and a stream reader. Tokens
are never accepted in URLs.

| event     | data                                                   | who sees it                     |
| --------- | ------------------------------------------------------ | ------------------------------- |
| `status`  | `{running, lockdown, tick}`, first and on every change | everyone                        |
| `result`  | `{id, principal, action, ok, result?, error?}`         | the caller who sent it; admins  |
| `signals` | `{channel, inputs}`: the channel's current inputs      | roles that may read the channel |
| `outputs` | `{channel, outputs}`                                   | roles that may read the channel |
| `event`   | `{topic, data}`, published by a mod                    | the topic's declared role       |
| `lagged`  | number of missed events: refetch status and channels   | everyone                        |

## Built-in actions

| action             | role       | args                 | does                                          |
| ------------------ | ---------- | -------------------- | --------------------------------------------- |
| `fctl.ping`        | `observe`  |                      | returns `{tick}`                              |
| `fctl.chat`        | `interact` | `text`               | prints `[Web] <principal>: text`              |
| `fctl.say`         | `player`   | `text`, as a player  | prints as that player                         |
| `fctl.raise`       | `interact` | `topic`, `data`?     | raises `on_web_event` for mods                |
| `fctl.link_offer`  | `interact` | `player`, `code`     | offers a link the player claims in game       |
| `fctl.unlink`      | `interact` | `player`             | removes this principal's link                 |
| `fctl.signals.set` | `interact` | `channel`, `signals` | sets a channel's outputs (channel write role) |
| `fctl.signals.get` | `observe`  | `channel`            | reads a channel (channel read role)           |

## Web combinator

`fctl-web-combinator` (unlocked with circuit networks) belongs to a named channel and works in one of three
modes: `in` (its circuit inputs go to the web), `out` (it outputs the channel's signals set from the web) or
`both`. All combinators on a channel share it: inputs are summed (wrapping like the game's int32), outputs are
the same everywhere. It needs power unless the startup setting _Web combinators need power_ is off. Channel and
mode survive blueprints, copy-paste and cloning.

In-game admins set who may use a channel: `/fctl channel <name> read=<role> write=<role>` (default
`observe`/`interact`).

## Extending: actions and events from other mods

A mod adds a remote interface with two well-known functions; factorio-control finds it by scanning
`remote.interfaces` in `on_init`, `on_configuration_changed`, and on `remote.call('factorio-control', 'refresh')`.
[`chaos-mod/control.lua`](../chaos-mod/control.lua) is a complete example.

```lua
remote.add_interface('my-mod', {
  factorio_control_manifest = function()
    return {
      actions = {
        meteor = {
          description = 'Drop a meteor',
          role = 'admin', -- the default if left out
          params = {
            surface = { type = 'surface', optional = true },
            position = { type = 'position' },
            size = { type = 'integer', min = 1, max = 10, default = 3 },
          },
          rate = { per_minute = 2, burst = 1 },
        },
      },
      events = { ['meteor-landed'] = { description = 'A meteor hit', role = 'observe' } },
    }
  end,
  -- Arguments arrive validated and converted (a surface argument is a LuaSurface).
  -- Return a JSON-able result, or error('message', 0) to fail the request.
  factorio_control_action = function(action, args, ctx)
    -- ctx = { id, action, actor = { principal, role }, player = LuaPlayer?, tick }
  end,
})
```

- Names are `<interface>.<name>`: `my-mod.meteor`, `my-mod.meteor-landed`.
- `as_player = true` makes an action act as a player (role `player` or `admin`); `ctx.player` is that player.
- Param types: `string` (`max_length`, `rich_text`), `integer` and `number` (`min`, `max`), `boolean`, `enum`
  (`values`), `signal`, `position`, `surface`, `player`, `force`, `entity-prototype`, `item`, `json`. Each may
  have `optional`, `default` and `description`. The daemon serves them as JSON Schema.
- Handlers run in the deterministic game update on every peer: keep state in `storage`, use the game's random
  generators, and don't read anything local to one machine.
- Mistakes in a manifest don't break the game: the bad entries are skipped and listed in `registry_errors`
  (`/api/control/status`) and the server log; `/fctl status` counts them.

**Other remote functions** of the `factorio-control` interface:

| function                                | does                                                                                                             |
| --------------------------------------- | ---------------------------------------------------------------------------------------------------------------- |
| `publish(topic, data)`                  | send a declared event to the web                                                                                 |
| `event_ids()`                           | `{on_web_event}`; subscribe in `on_init` and `on_load`. Its event has `topic`, `data`, `principal`, `request_id` |
| `get_channel(name)`                     | `{inputs, outputs, members, read_role, write_role}`                                                              |
| `set_outputs(name, signals)`            | set a channel's outputs from a script                                                                            |
| `configure(unit_number, channel, mode)` | set a web combinator's channel and mode                                                                          |
| `is_linked(principal, player_index)`    | whether a player linked a principal                                                                              |
| `lockdown(on)`                          | lock or unlock web control                                                                                       |
| `status()`                              | `{world, lockdown, queued, actions, events, errors}`                                                             |
| `handle_batch(json)`                    | run a request batch as if it came over RCON (for in-game bridges, tests)                                         |

## Wire protocol

### Requests (daemon → mod)

One RCON command per batch, from the server console or RCON only (a player typing it is refused):

```
/fctl {"v":1,"batch":[{"id":"0193…","actor":{"principal":"web","role":"interact","player":null},
       "action":"fctl.chat","args":{"text":"The factory must grow!"},"expires":123456}]}
```

- `id` is unique per request (the daemon uses UUID v7). `expires` is a game tick; a request still queued then is
  dropped as `expired`.
- The mod checks the shape, drops duplicates, authorizes (role, in-game settings, lockdown, links, arguments) and
  runs the request at once or queues it within the per-tick budget. Every check runs again right before a queued
  request runs.
- The reply (printed to RCON) is `{"v":1,"tick":…,"acks":[{"id","status","code"?,"error"?,"result"?,"tick"?}]}`,
  or `{"v":1,"tick":…,"error":"bad_json"|"unsupported_version"|…}` for a broken batch.

### Records (mod → daemon)

Written like the stats mod's, to `script-output/factorio-control/<world>/<session tick>-<index>.jsonl`, server
only. Every session restates the registry, links, lockdown and channels, so the daemon never depends on older
files. Unknown types must be ignored; a list field may arrive as `{}`.

| type        | when                                                           | fields                                                                                     |
| ----------- | -------------------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| `segment`   | first line of every file                                       | `protocol`, `world`, `session`, `index`                                                    |
| `session`   | session start                                                  | `world`, `ticks_played`, `game_version`, `mod_version`, `multiplayer`                      |
| `registry`  | session start, on rebuild                                      | `actions`, `events`, `errors`                                                              |
| `links`     | session start                                                  | `links`: `[{principal, index, player}]`                                                    |
| `link`      | link or unlink                                                 | `event` (`linked`/`unlinked`), `principal`, `index`, `player`                              |
| `lockdown`  | session start, on change                                       | `on`                                                                                       |
| `channel`   | session start, on role change                                  | `channel`, `read_role`, `write_role`, `outputs`                                            |
| `heartbeat` | every `fctl-heartbeat-interval` ticks                          | `ticks_played`, `players_online`, `queued`, `interval`                                     |
| `result`    | every request that reached a handler or was refused by the mod | `id`, `action`, `principal`, `ok`, `result`/`error`                                        |
| `signals`   | channel inputs changed (all, once per session)                 | `channel`, `full`, `inputs`: `[{signal, count}]`; `count: 0` removes a signal from a delta |
| `outputs`   | outputs set                                                    | `channel`, `outputs`                                                                       |
| `event`     | a mod published                                                | `topic`, `data`                                                                            |

The daemon judges "running" from when the last heartbeat file was written: the game is paused or stopped once two
heartbeats are missing (never less than 3 s).

## Testing

`cargo test` with `FACTORIO_BIN` set runs, against the real game: the in-game Lua tests (`control-unit`,
`combinator`, `chaos` scenarios), RCON to a real headless server, the full daemon path
(`daemon_control_end_to_end`), and on Windows a two-peer desync test: a server and a real client (started on a
hidden desktop, so nothing appears on screen) run the same control workload, then a hash of the mod's `storage`
is written into the map and a CRC check forced. A positive control proves the test catches a deliberate desync.
