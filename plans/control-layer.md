# Control layer: web → game

## Goal

A Factorio 2.1 mod plus daemon support that lets things on the web act inside the game, as a generic layer
other mods build on: chat, circuit signals both ways through a web combinator, custom events, and admin-level
actions (spawning enemies, disasters). It behaves like an extra "player" with admin rights that can also act as
real players, with authorization, rate limits and an audit log.

## Environment

- Worktree `C:\Users\camer\.t3\worktrees\factorio-stats\control-layer-2fdeb542baedf3bc`, branch
  `control-layer`, based on local `master` (6 commits ahead of origin, not pushed). Other threads share the repo:
  commit by path only. Not pushed; ask before pushing.
- Game: standalone Factorio 2.1.24 at `~/Downloads/Factorio_2.1.24/bin/x64/factorio.exe`; API docs at
  `~/Downloads/Factorio_2.1.24/doc-html/runtime-api.json`.
- Experiments (throwaway): `C:\Users\camer\AppData\Local\Temp\claude\e40e043dc6a1801a\23f7e2b1-6115-456b-bfd7-4b2a02e9ea6c\scratchpad\exp\driver.py`
  and its `mods/fc-probe/scenarios/probe/control.lua`. Run a headless server in an isolated data dir with RCON
  and Lua UDP, no window, ports 27100–27102 and 34297.

## Decisions already made (from the brief)

- Generic layer, companion to factorio-stats but not dependent on it.
- Every game-state change happens in deterministic handlers.
- Rust 2024 + clippy `-D warnings`; Bun + React 19 + Vite; prettier singleQuote, printWidth 120. No dev
  servers on 3000 or 5173.
- Tests reuse `daemon/tests/factorio.rs` (isolated temp data dir, never the real Factorio data dir).
- Ask before implementing anything big.

Answered 2026-12-14 (design approved):

1. Control is a module in the existing daemon binary, off unless RCON is configured, with its own SQLite file.
2. Names: mod `factorio-control`, command and action prefix `fctl`, entity `fctl-web-combinator`.
3. Web sign-in in v1 is bearer tokens only; OIDC later.
4. Spawning and disasters ship in a separate example mod, `factorio-control-chaos`, built only on the public API.
5. Combinator power is a startup mod setting, default: needs electricity like vanilla.
6. Add a two-process desync test (server + client, `game.force_crc()`) with the mod skeleton.
7. Paused server: hold requests instead of stepping the game. The hold is configurable, default 60 s.

## Design (approved 2026-12-14)

### 1. Transport

Measured on 2.1.24 (see Findings):

| Path           | Direction | Result                                                                                                             |
| -------------- | --------- | ------------------------------------------------------------------------------------------------------------------ |
| RCON command   | in        | Reliable TCP, synchronous reply in the same tick, 50 pipelined commands ran in one tick, 1 MB parameter OK.        |
| stdin console  | in        | **Unusable on Windows**: the server doesn't read a piped stdin. Also needs the daemon to own the process.          |
| Lua UDP        | in + out  | 31–48 ms round trip, but needs `--enable-lua-udp`, is lossy, dropped a 4096-byte datagram, and stops while paused. |
| `print` stdout | out       | Works, but only if the daemon supervises the server (restarting the daemon restarts the game).                     |
| `write_file`   | out       | Line visible on disk 15–21 ms after the command (about one tick). Durable across daemon downtime.                  |
| `rcon.print`   | out       | Only as a reply to a command; streaming through it means polling, the v1 lag problem.                              |

**Choice: RCON in, files out.**

- Ingress is intent only: one `/fctl <json>` command per request batch, sent when someone acts on the web, never
  polled. The reply is a synchronous ack (`queued`/`rejected` + reason + tick).
- Egress is the same JSON-lines segment format the stats mod already uses, under
  `script-output/factorio-control/<world>/…`. Results, signal changes, events, registry and heartbeats all go
  there. Measured latency is one tick, so UDP buys nothing and costs reliability.
- **Paused servers**: while auto-paused, every RCON command steps the game one tick (proven: tick 0→1→2 per
  command). So the daemon only sends while heartbeats are fresh (game running) and otherwise holds requests until
  a TTL (`--control-paused-hold`, default 60 s), then fails them with `game_paused`. Nobody is in the game then anyway.

**Seam (daemon side).** One trait, one real backend (`daemon/src/control/link.rs`):

```rust
/// Moves one console command and its reply; knows nothing of the protocol on top. Never retries by itself:
/// only the caller, with request ids the mod deduplicates, knows whether resending is safe.
pub trait GameLink: Send + Sync {
    fn send(&self, command: &str) -> impl Future<Output = Result<String, LinkError>> + Send;
}

pub struct RconLink { /* own Source RCON client (control/rcon.rs), lazy connect, timeout, drop on error */ }
```

Egress keeps the existing file seam: `Tailer` becomes generic over a record handler so it tails both
`factorio-stats/` and `factorio-control/`.

**Sharing with the factorio-stats daemon.** Same binary, new `control` module, off unless `--rcon-addr` and
`--rcon-password-file` are given. One axum router: stats routes stay public and read-only, `/api/control/*`
requires auth. Control data (tokens, audit, channel state) lives in its own SQLite file so stats rollbacks and
backfills never touch the audit log.

### 2. Wire protocol

Ingress, one RCON command per batch:

```json
/fctl {"v":1,"batch":[{"id":"01JF…","actor":{"principal":"twitch-bot","role":"interact","player":null},
        "action":"fctl.chat","args":{"text":"The factory must grow!"},"expires":1234567}]}
```

- The mod parses with `helpers.json_to_table`, validates each request against the registry (deterministic),
  checks in-game policy, then runs it or queues it within a per-tick budget.
- `id` is a ULID from the daemon. The mod keeps a bounded set of recent ids in `storage`, so a resend after an
  RCON reconnect never applies twice.
- `expires` is a game tick; stale requests are dropped with `expired`.

Egress records (new types, same envelope as `docs/protocol.md`): `segment`, `session`, `heartbeat` (every 60
ticks), `registry`, `result` (`id`, `ok`, `result`/`error`, `tick`), `signals` (channel input deltas), `event`
(published by mods), `link` (player account links).

### 3. Security and authorization

- **Principals** are per-caller API tokens (one scoped token per caller), created with
  `factorio-stats control token create --name … --role … [--actions glob,…]`, stored as SHA-256 hashes. Humans
  in v1 use a token too; OIDC later.
- **Roles**, ordered: `observe` (read signals/events), `interact` (chat, public signal channels, web events),
  `player` (act as a linked player), `admin` (spawn, disasters, anything that changes the map). Each action
  declares its minimum role; a token can be narrowed further to an allowlist of actions/channels.
- **Acting as a player** needs a link the player made in game: the web asks for a code, the player types
  `/fctl link <code>`. Links live in mod storage (deterministic) and are mirrored to the daemon. `/fctl unlink`
  revokes. Admin tokens may act as any player.
- **In-game consent (defense in depth)**: map settings default admin actions **off**; in-game admins can toggle
  categories and `/fctl lockdown` rejects everything but `observe`. Honest limit: anyone with the RCON password
  already has `/sc`, so the real gate is the daemon; the password never leaves it and RCON binds to 127.0.0.1.
- **Rate limits**: token buckets per principal × action in the daemon (defaults come from the action's
  declaration, e.g. chat 1/s burst 5, admin 1 per 10 s); a global ingress cap; signal writes coalesced
  latest-wins at ≤10 Hz per channel. In the mod: a per-tick execution budget and a max queue (`busy`).
- **Audit**: append-only `audit` table in the daemon (UTC time, principal, client IP, action, args, decision
  with reason, request id), joined to the mod's `result` record (game tick, outcome). Admin actions are announced
  in game chat (`[Web] alice: spawned 20 small biters near …`), configurable.
- Chat text is length-capped and rich-text tags are stripped except a small allowlist (`[item]`, `[gps]`, …).

### 4. Extension API for other mods

Discovery, the established Informatron-style pattern: a mod adds a remote interface with two well-known
functions, and the control mod finds them by scanning `remote.interfaces`.

```lua
remote.add_interface('my-mod', {
  factorio_control_manifest = function()
    return {
      actions = {
        meteor = {
          description = 'Drop a meteor',
          role = 'admin',
          params = {
            surface = { type = 'surface' },
            position = { type = 'position', optional = true },
            size = { type = 'integer', min = 1, max = 10 },
          },
          rate = { per_minute = 2 },
        },
      },
      events = { ['meteor-landed'] = { description = 'A meteor hit', role = 'observe' } },
    }
  end,
  -- Called with validated args; return a JSON-able result or error('message').
  factorio_control_action = function(action, args, ctx) --[[ ctx = { id, actor, tick } ]] end,
})
```

- Actions are namespaced `<interface>.<action>`; built-ins are `fctl.*`.
- The registry is rebuilt into `storage` in `on_init` and `on_configuration_changed` (never `on_load`), plus a
  `refresh` remote call for scenarios. It is written as a `registry` record; the daemon serves it as JSON Schema at
  `/api/control/actions`, so the web UI generates forms instead of hard-coding them.
- Param types: `string`, `integer`, `number`, `boolean`, `enum`, `signal`, `position`, `surface`, `player`,
  `force`, `entity-prototype`, `item`. Validated in the mod before the handler runs.
- Game → web: `remote.call('factorio-control', 'publish', topic, data)` writes an `event` record; the daemon
  streams it over SSE to principals allowed to read that topic.
- Web → game broadcast: built-in `fctl.raise {topic, data}` raises the custom event `on_web_event`; mods get its
  id from `remote.call('factorio-control', 'event_ids')` in `on_init` and `on_load`.
- Signals: `remote.call('factorio-control', 'get_inputs', channel)` / `set_outputs(channel, signals)` for scripts.

The admin/disaster content (spawn waves, meteors, earthquakes) ships as a separate example mod,
`factorio-control-chaos`, built only on this API. It proves the API and keeps the core small.

### 5. Multiplayer determinism

- RCON commands are input actions replicated to every peer and run in the same tick, so the command handler and
  everything it calls may change game state. All other changes happen in `on_tick`/event handlers.
- Never branch on anything peer-local: `rcon.print` and `write_file` are output only (`for_player = 0`); no
  wall-clock time; no `game.player`; no file reads.
- Rate limits and budgets inside the mod count game ticks from `storage`, not wall time.
- Registry built in `on_init`/`on_configuration_changed` only.
- Tests: unit tests in `--test-scenario`, plus a real headless server over RCON (proven to work with
  `--start-server-load-scenario`), plus a two-peer desync test (server + client, `game.force_crc()`).

### 6. Web combinator

One entity, `fctl-web-combinator`, a re-skinned copy of the vanilla decider combinator. No compound entity.

- **Inputs → web**: the script reads `get_signals(combinator_input_red, combinator_input_green)`, spread over
  ticks like the stats collector, every N ticks (setting, default 10), and writes only changed signals.
- **Web → outputs**: the decider is set to an always-true condition (`{comparator = '=', constant = 0}`, no
  first signal, proven) with one constant output per signal (full int32 range proven). The game does the rest.
- **Channels**: each combinator has a channel name and direction (in, out, both). Combinators sharing a channel
  form one wireless group: inputs are summed across members, outputs go to all members. A new member gets the
  channel's current outputs at once.
- **GUI**: opening it shows a custom GUI (channel, direction, last update) instead of the decider GUI, so players
  can't edit the conditions. Channel settings travel in blueprint tags; outputs are not blueprinted.
- Lifecycle: all build events (player, robot, script, clone, space platform), `register_on_object_destroyed` for
  removal, copy-paste settings.
- Power: startup setting `fctl-web-combinator-needs-power`, default on (vanilla electricity); off uses a void
  energy source.
- Channel permissions: each channel has a read role and a write role (default `observe`/`interact`), set by
  in-game admins.

### 7. Daemon API

- `GET /api/control/actions`: registry with JSON Schemas.
- `POST /api/control/actions/:name` `{args, as_player?}`: authorize, rate-limit, audit, submit; returns `{id,
status}`. Result arrives on the stream or `GET /api/control/requests/:id`.
- `GET /api/control/channels/:ch`, `PUT /api/control/channels/:ch/outputs`.
- `GET /api/control/stream`: SSE of results, signal changes and events the principal may read.
- CLI: `control token create|list|revoke`, `control audit`.

## Plan

1. ✅ **Design** (this document), approved.
2. ✅ `GameLink`/`RconLink` and a real-server test harness (`Sandbox::start_server`). The generic `Tailer` moved to
   step 5, where its second consumer appears.
3. ✅ Mod skeleton `factorio-control`: `/fctl` command, envelope, dedup, output writer, heartbeat, registry
   discovery; built-ins `fctl.chat`, `fctl.raise`, `fctl.link`. In-game unit tests.
4. ✅ Web combinator entity and channels, in-game tests (inputs read, outputs set, blueprint tags).
5. ✅ Generic `Tailer` (record handler trait). Daemon `control` module: tokens, roles, rate limits, audit, API, SSE, paused-hold logic.
6. ✅ `factorio-control-chaos` example mod (spawn enemies, a disaster or two) through the public API.
7. ✅ Web control panel in `web/`: a **Control** tab (`/?view=control`), approved 2026-12-17.
8. ✅ `docs/control-protocol.md`, README sections.
9. ✅ UI/UX overhaul of the whole dashboard (Stats and Control) by Gemini 4 Neon, requested 2026-12-17: dark
   "industrial telemetry" look, shared top bar, React Aria everywhere (world picker, production filters, search),
   action search and mod filter chips, Local/UTC toggles, next-step hints on refusals. Shared controls in
   `web/src/components/ui.tsx`. Browser check still 17/17 with no selector changes.

## Findings

- **RCON processes pipelined commands in one tick.** 50 commands sent back to back: `== burst 50 rcon: 0.018s,
distinct ticks=1 span=125..125`.
- **RCON accepts large parameters.** `== rcon payload 1000000: cmd tick=131 len=1000000`. (Still check the
  `rcon` crate's own request limit.)
- **On an auto-paused server, each RCON command runs exactly one tick.** With `auto_pause: true` and no players:
  `cmd tick=0`, `tick=1 ticks_played=1`, one second later `tick=2 ticks_played=2`. `game.tick` advances, not just
  `ticks_played`.
- **Piped stdin is not read on Windows.** Writing to the server's stdin fails at once:
  `== early stdin write failed: OSError(22, 'Invalid argument')`, and the command never ran.
- **Lua UDP works but is fragile.** Needs `--enable-lua-udp <port>`. `== udp 50 sent, 50 echoed; latency
min=31ms max=48ms; distinct ticks=1`. A datagram of exactly 4096 bytes was dropped (`== udp payload 4096:
ERROR TimeoutError('timed out')`) while 4000 and 4097 arrived; in an earlier run an 8000-byte one was dropped
  too. While auto-paused, nothing is received (`recv_udp` only runs in ticks): `== udp payload 1400: ERROR
TimeoutError('timed out')`.
- **File egress is about one tick.** `== file egress latency (cmd->visible) min=15ms max=21ms median=16ms`.
- **An always-true decider outputs constants.** Condition `{comparator = '=', constant = 0}` with no first signal:
  `PROBE signals d2-out-red 3: signal-B=7`; with `signal-dot = 0`: `signal-D=9,signal-E=-2147483648`. An empty
  `conditions` list outputs nothing (`d1-out-red 3:` empty).
- **Combinators must be powered to output.** Without power, all decider outputs read empty.
- **Script wires work** (`defines.wire_origin.script`): an arithmetic combinator's output connector read
  `signal-C=5` from a constant combinator wired by script. Kept as a fallback, not needed.
- **`--start-server-load-scenario <mod>/<scenario>` runs a real server with RCON** in an isolated data dir;
  `server-settings.json` must contain every key (`Key "description" not found in property tree`), so start from
  `data/server-settings.example.json`.

- **The `rcon` crate (0.6.0, 2023) was rejected.** It pulls the deprecated `err-derive` and syn 1, trusts the
  length field (a negative or huge length allocates whatever it says), and has no timeouts. Our client in
  `daemon/src/control/rcon.rs` is ~100 lines with bounds checks and a fake-server unit test.
- **`rcon_link_to_a_real_server` passes against 2.1.24**: echo reply, a 100 kB command round trip, wrong password →
  `LinkError::Config`, killed server → `LinkError::Unavailable`. A server boots and opens RCON in about 1 s.
- **`bun run check` failed on every file in a Windows checkout** (prettier `endOfLine` defaulted to `lf` against
  CRLF working copies: `Code style issues found in 24 files`). Fixed with `endOfLine: auto` and
  `.gitattributes` `* text=auto` in its own commit.

- **Layout**: the new mod lives in `control-mod/` (mirrors `mod/`); its tests are scenarios in the existing test
  mod `tests/factorio/factorio-stats-tests` (`control-unit`, `server`), which now depends on `factorio-control`.
- **Scenario `on_tick` runs before the mod's** in the same tick: the `control-unit` queue check had to wait one
  more tick (`TEST FAIL requests: queue drains in later ticks (5 left)` with a three-tick wait).
- **Heavy mode doesn't catch mod desyncs.** `/toggle-heavy-mode` over RCON works on a server (`Heavy mode - tick
4 finished` …), but a command that writes a Lua local into `storage` kept counting (`counter=1`, `2`, `3`) and
  nothing was reported. Not usable as the desync test.
- **A real client runs on a hidden Windows desktop** (`CreateDesktopW` + `STARTUPINFO.lpDesktop`,
  `--mp-connect 127.0.0.1:<port> --disable-audio`, own write-data dir with `player-data.json`
  `service-username`): `[JOIN] client1 joined the game` after about 9 s, nothing on screen.
- **CRC checks cover map state, not `storage`.** Diverging only `storage.counter` between server and client went
  undetected even after `game.force_crc()`. Placing an entity at a position from the diverged local was caught:
  client log `Multiplayer desynchronisation: crc test (normal) failed for crcTick(1162) serverCRC(831265444)
localCRC(3714638538)`, server log `received playerDesynced peer (1)`. So the desync test must write a digest of
  the mod's storage into the map before forcing a CRC check.
- **Positive control must diverge before the client joins**: a Lua local changed only after the join is changed
  identically on both peers and doesn't desync.
- **`game.force_crc()` via `/c` over RCON returns an empty reply** (and disables achievements); use a scenario
  command that calls it instead.

- **Another mod's `on_init` can run before ours and call our remote interface** (the scenario's did:
  `Error while running event level::on_init() … combinators.lua:142: attempt to index field 'combinators' (a nil
value)`). Every entry point (remote, commands, build events, `on_tick`) now runs `ready()`, which initializes
  storage if needed.
- **Events raised before a mod's `on_init` aren't delivered to it**: a web combinator built with `raise_built` in
  the scenario's `on_init` was never registered (`not a web combinator: 3`). Fixed by adopting unregistered web
  combinators in `on_init`/`on_configuration_changed`, and in `configure` by unit number.
- **`game.get_entity_by_unit_number` needs the prototype flag `get-by-unit-number`**; without it it returns nil
  (`not a web combinator: 10`).
- **Setting `player.opened` from a script fires `on_gui_opened`/`on_gui_closed`**, so the custom GUI is testable in
  `--test-scenario`.
- **Input scanning is all channels every `fctl-signal-interval` ticks (default 10)**, not spread over ticks.
  Fine for tens of channels; spread it like the stats collector if someone runs hundreds.

- **Step 5 shape** (`daemon/src/control/`): `protocol` (records), `view` (`GameView` + broadcast `Update`s),
  `ingest` (`ControlSink`: applies records, audits `result`s, saves the view JSON and the file offsets in one
  transaction, so a restart resumes), `auth` (tokens), `db` (schema, append-only `audit`), `limits` (token
  buckets per principal × action, role defaults when an action declares none, global cap 3000/min burst 100),
  `service` (`Control`: check → `denied` | `submitted` → hold while paused → send with one resend of the same id
  → `ack` | `failed`), `schema` (param spec → JSON Schema), `api` (`/api/control/*`).
- **"Running" is judged from the heartbeat file's modification time**, not the record's tick: replaying old files
  at startup must not count as running. Fresh = written within 3 s.
- **HTTP mapping**: mod `done` → 200, `queued`/`duplicate` → 202 (result on the stream), `rejected`/`failed` →
  422; daemon refusals 401/403/404/400/429 (`Retry-After`)/503 (`game_paused`, `no_game`)/502 (link). Bodies are
  always `{code, error}` or the ack.
- **EventSource can't send `Authorization`**, so web clients read `/api/control/stream` with `fetch` and a stream
  reader. Tokens are never accepted in query strings (they end up in logs).
- **Revoked principals can be re-created** with a new token (rotation keeps the name, so the audit trail
  continues). Active ones can't be overwritten.
- **The `channel` record now carries `outputs`**, so the daemon's view of outputs survives a session restart.
- **`daemon_control_end_to_end` passes on 2.1.24** (1.5 s): HTTP → auth/audit → RCON → mod → files → view; audit
  trail `["submitted", "ack", "result"]`; channel inputs `iron-plate=5` from the scenario; outputs set from the
  web; the view reloads from the DB.
- **The chaos actions can't run end to end in tests**: they are admin actions, `fctl-allow-admin` is off by
  default, and only factorio-control can change its own runtime settings (flipping the default in the test mod's
  `settings-updates.lua` would break the `disabled_in_game` test). The `chaos` scenario checks the gate through
  `handle_batch` and runs the handlers through the same `params.validate` + remote call that `registry.call`
  uses.
- **Not done in step 5**: latest-wins coalescing of signal writes (the plan's "≤10 Hz per channel"). Writes are
  rate-limited instead (`fctl.signals.set` declares 600/min, burst 60). Add coalescing if the panel's sliders
  need it.
- **Unknown `/api/*` paths returned the dashboard page** (200 HTML) when `--web-dir` is set, because the SPA
  fallback caught them; a client couldn't tell "control not enabled" from success. They are JSON 404s now.
- **React Aria fields default to native form validation**: once a field showed `isInvalid`, the browser blocked
  every later submit of that form (a second sign-in sent no request at all; only the first 401 reached the
  daemon). The panel validates itself, so its fields use `validationBehavior="aria"`.
- **The panel is a lazy chunk** (`ControlView-*.js`, 270 kB, 81 kB gzipped, mostly React Aria), so the stats
  page stays at its old size and Vite's chunk-size warning is gone.
- **Panel checked in headless Chromium against a real server and daemon** (Playwright script in the session
  scratchpad, not in the repo): sign-in errors, admin and interact tokens, grouped actions, required-field checks,
  `fctl.chat`, `fctl.ping`, `fctl-test.place` (`{"placed":true}`), meteor refused `disabled_in_game`, 429 shown
  inline, enum chips, channel inputs (`iron-plate 5`), outputs edited to `signal-A 42`, activity list, token kept
  across reload, 390 px layout with no sideways scroll. 17/17 steps pass.

- Neon overhaul moved React Aria into the Stats view, so the main bundle grew from 289 kB to 498 kB (161 kB gzip),
  just under Vite's 500 kB warning; the Control chunk shrank to 110 kB. Split further if it crosses the limit.

- Browser test in the repo: `web/e2e/control.e2e.ts` (`@playwright/test`, run under node by `bun run e2e`),
  started by `web_dashboard_in_a_browser` in `daemon/tests/factorio.rs` with the real daemon binary
  (`CARGO_BIN_EXE_factorio-stats`) and fresh tokens in `FACTORIO_E2E_*`. 18 tests in about 3 s. Playwright pins
  its own Chromium build: `@playwright/test` 1.66 wanted `chromium_headless_shell-1260`, not the 1259 the
  scratchpad copy had ("Executable doesn't exist at …chromium_headless_shell-1260…"); `bun run --cwd web e2e:install`.
  Test files are named `*.e2e.ts` because `bun test` would also pick up `*.spec.ts`.

## Progress

- [x] Read README, protocol, mod, daemon, tests
- [x] Transport, combinator and pause experiments on 2.1.24
- [x] Design written
- [x] Design approved
- [x] Step 2: RCON client + `GameLink` seam + real-server test
- [x] Step 3a: mod skeleton in `control-mod/` (envelope, dedup, roles + in-game gates, params, manifest discovery,
      built-ins ping/chat/say/raise/link_offer/unlink, `/fctl` player and admin subcommands, output records,
      heartbeat). 20 in-game tests (`control-unit`) + `control_over_rcon` on a real server.
- [x] Step 3b: two-peer desync tests (`desync::control_requests_keep_peers_in_sync` and the positive control
      `desync::desync_test_catches_a_desync`), Windows only, about 25 s. Client runs on a hidden desktop via the
      `test-support/hidden-desktop` crate (the workspace forbids `unsafe`, so the Win32 calls live there).
- [x] Step 4: web combinator (`fctl-web-combinator`, decider copy, `get-by-unit-number` flag), channels,
      `fctl.signals.set`/`get`, `/fctl channel` roles, custom GUI, blueprint tags, paste/clone, adoption of
      unregistered combinators, `signals`/`outputs`/`channel` records. `combinator` scenario (13 steps) and
      covered by the desync tests.
- [x] Step 5: daemon control module, CLI (`control token create|list|revoke`, `control audit`), flags
      (`--rcon-addr`, `--rcon-password-file`, `--control-db`, `--control-paused-hold`). 27 unit/API tests +
      `daemon_control_end_to_end` on a real server.
- [x] Step 6: `chaos-mod/` (`factorio-control-chaos`, interface `fctl-chaos`): `attack` (enemy group spawned
      `distance` away, sent with `attack_area`) and `meteor` (explosions, damage, huge rock), events `attack` and
      `meteor-landed`. Public API only. `chaos` scenario (5 tests); the test mod and every sandbox now load it.
- [x] Step 8: `docs/control-protocol.md` (setup, security, HTTP API, stream, built-ins, web combinator,
      extension API, wire protocol, records, testing); README parts list, setup and development notes.
- [x] Fix: heartbeats carry their interval; "running" = two heartbeats not missed (min 3 s). Was a fixed 3 s,
      which would have held every request with `fctl-heartbeat-interval` > 60.
- [x] Step 7: web control panel: `web/src/control/` (token sign-in, status, schema-built action forms with React
      Aria controls, channel inputs and outputs editor, live activity over `fetch` SSE with reconnect). 7 unit
      tests (SSE parser, schema → args, outcomes) + the headless browser check above.

## Open questions

None. Answered 2026-12-17: browser check goes in the repo (done), push `control-layer` (yes), and the daemon's
default port moves off 3000 (done: 27180, Vite dev on 27181).

## Things not to do

- Don't poll the game over RCON for data.
- Don't use stdin (Windows) or UDP (loss, size quirks, pause) as the primary transport.
- Don't use `/sc`/`/c` from the daemon: it disables achievements and bypasses the registry.
- Don't touch the user's real Factorio data dir.
