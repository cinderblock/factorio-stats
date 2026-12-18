# Factorio Stats

A live statistics dashboard for a Factorio 2.x server: production and consumption of every item, fluid,
building, kill and pollution source, per planet and platform, with history going back to before you installed
it. Also shows players, evolution, research and rockets.

It has three parts:

- **`mod/`**: a Factorio mod that runs on the server and writes statistics to files.
- **`daemon/`**: a Rust service that follows those files, stores them in SQLite and serves an API and the
  dashboard.
- **`web/`**: the dashboard (React).

Optionally, web clients can also act in the game: chat, custom events, circuit signals through a web
combinator, and actions other mods register. That is **`control-mod/`** (the `factorio-control` mod) plus the
daemon's `/api/control`; **`chaos-mod/`** is an example add-on (enemy attacks, meteors). See
[docs/control-protocol.md](docs/control-protocol.md).

## Why a mod and not RCON

v1 polled the server over RCON every few seconds. Every RCON command is processed as part of a game tick,
even while the game is paused, and frequent polling visibly lagged the game. v2 turns this around:

- The mod is the only thing that talks to the game. Every game minute it reads the statistics and writes
  only the counters that changed, spreading the work over several ticks.
- While the server is paused (for example `auto_pause` with nobody online) no ticks run, so the mod does
  nothing and adds no load. Nothing is lost: counters are cumulative.
- For statistics the daemon only reads files: no RCON, nothing sent to the game. (The optional web control
  uses RCON only to deliver requests, and holds them while the server is paused.)
- When the mod is added to an existing save, it **backfills** the game's own built-in history (the data
  behind the in-game production graphs, up to 1000 hours) slowly in the background, so charts start
  long before the mod was installed.

## Setup

### 1. Mod

Copy (or symlink) `mod/` into the server's `mods` directory as `factorio-stats`, and enable it in
`mod-list.json`. Everyone joining must have it too; Factorio offers to sync it. The mod adds no prototypes,
so it can be added to and removed from existing saves safely.

Runtime settings (map settings, changeable in game by admins):

| Setting                     | Default | Meaning                                                                    |
| --------------------------- | ------- | -------------------------------------------------------------------------- |
| Enable stats export         | on      |                                                                            |
| Collection interval (ticks) | 3600    | One game minute. Only changed counters are written.                        |
| Collection tasks per tick   | 1       | Each cycle is one task per surface and statistic, run this many per tick.  |
| Backfill reads per tick     | 600     | History samples read per tick while backfilling (600 = one item per tick). |

Admin console command: `/factorio-stats status`, `/factorio-stats backfill` (re-export history) and
`/factorio-stats cycle` (collect now).

Output goes to `script-output/factorio-stats/` in the server's
[user data directory](https://wiki.factorio.com/User_data_directory). Only the server writes it, never
clients.

### 2. Daemon

```sh
cargo build --release
cd web && bun install && bun run build && cd ..

./target/release/factorio-stats \
  --script-output /opt/factorio/script-output \
  --db /var/lib/factorio-stats/stats.db \
  --web-dir web/dist \
  --listen 127.0.0.1:27180
```

It must run on the same machine as the server (or see its `script-output` directory). Every flag also has
an environment variable; see `factorio-stats --help`. By default it deletes output files once read; use
`--keep-files` to keep them.

Retention is measured in game time: 1-minute buckets for 7 days, 10-minute buckets for 90 days, hourly
forever (`--keep-minutes-hours`, `--keep-ten-minutes-hours`).

**Web control (optional).** With the `factorio-control` mod (`control-mod/`) on the server, the daemon can also
let authorized web clients act in the game over RCON. Start the server with `--rcon-bind 127.0.0.1:<port>
--rcon-password <password>`, put the password in a file only the daemon can read, and add:

```sh
  --rcon-addr 127.0.0.1:27015 \
  --rcon-password-file /etc/factorio-stats/rcon-password \
  --control-db /var/lib/factorio-stats/control.db
```

Each caller gets its own token: `factorio-stats control token create --name twitch-bot --role interact` prints
it once (roles: `observe`, `interact`, `player`, `admin`; `--actions fctl.chat,chaos.*` narrows it further).
`control token list`, `control token revoke <name>` and `control audit` manage the rest. The API is under
`/api/control/` and every route needs `Authorization: Bearer <token>`.

The dashboard's **Control** tab (`/?view=control`) is a panel for it: paste a token once (it stays in that
browser until you sign out), then run actions from forms built from their argument schemas, edit channel outputs,
and watch results and mod events live.

### 3. Reverse proxy (optional)

The live stream is server-sent events, so turn off proxy buffering for it:

```nginx
location / {
    proxy_pass http://127.0.0.1:27180;
}
location /api/stream {
    proxy_pass http://127.0.0.1:27180;
    proxy_buffering off;
    proxy_read_timeout 1h;
}
location /api/control/stream {
    proxy_pass http://127.0.0.1:27180;
    proxy_buffering off;
    proxy_read_timeout 1h;
}
```

## How it handles real servers

- **Restarts.** Each server start begins a new session that opens with full snapshots. Production during
  downtime (between the last write and the save) is attributed correctly.
- **Rollbacks.** If a server comes back from an older save (a crash recovered from an autosave), the daemon
  sees time go backwards. It discards everything recorded after that point and continues from the reloaded
  state, without double counting.
- **Daemon downtime.** Files wait in `script-output` until the daemon catches up. Each batch is applied
  atomically together with its read position, so a crash never applies a record twice.
- **Caching.** Finished history is served with `Cache-Control: immutable` under a data version that changes
  only on rollbacks or a new backfill, so browsers fetch history once and then only the live edge.

## Development

Requirements: Rust (see `rust-version` in `Cargo.toml`), Bun, and for game tests a Factorio 2.1 install
(the standalone zip works).

```sh
bun install
bun run test     # web unit tests + daemon tests
bun run check    # formatting, types, clippy
bun run dev      # dashboard dev server on :27181, proxies /api to a daemon on :27180

# Tests against the real game: Lua unit tests in-game, a headless server over RCON, game → files → daemon
# end to end, the dashboard in a headless browser, and (Windows) a two-peer multiplayer desync test.
bun run --cwd web e2e:install   # once: Playwright's headless Chromium
bun run --cwd web build         # the browser test serves this build
FACTORIO_BIN=/path/to/factorio/bin/x64/factorio cargo test --test factorio
```

The game tests use their own temporary data directory and never touch your saves or settings. They take
about a minute. The desync test starts a real game client on a hidden Windows desktop, so nothing appears on
screen.

The file format between the mod and the daemon is documented in [docs/protocol.md](docs/protocol.md); web
control in [docs/control-protocol.md](docs/control-protocol.md).
