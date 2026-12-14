# Factorio Stats

A live statistics dashboard for a Factorio 2.x server: production and consumption of every item, fluid,
building, kill and pollution source, per planet and platform, with history going back to before you installed
it. Also shows players, evolution, research and rockets.

It has three parts:

- **`mod/`**: a Factorio mod that runs on the server and writes statistics to files.
- **`daemon/`**: a Rust service that follows those files, stores them in SQLite and serves an API and the
  dashboard.
- **`web/`**: the dashboard (React).

## Why a mod and not RCON

v1 polled the server over RCON every few seconds. Every RCON command is processed as part of a game tick,
even while the game is paused, and frequent polling visibly lagged the game. v2 turns this around:

- The mod is the only thing that talks to the game. Every game second it reads the statistics and writes
  only the counters that changed, spreading the work evenly over the ticks of that second.
- While the server is paused (for example `auto_pause` with nobody online) no ticks run, so the mod does
  nothing and adds no load. Nothing is lost: counters are cumulative.
- The daemon only reads files. It needs no RCON password and never sends anything to the game.
- When the mod is added to an existing save, it **backfills** the game's own built-in history (the data
  behind the in-game production graphs, up to 1000 hours) slowly in the background, so charts start
  long before the mod was installed.

## Setup

### 1. Mod

Copy (or symlink) `mod/` into the server's `mods` directory as `factorio-stats`, and enable it in
`mod-list.json`. Everyone joining must have it too; Factorio offers to sync it. The mod adds no prototypes,
so it can be added to and removed from existing saves safely.

Runtime settings (map settings, changeable in game by admins):

| Setting                     | Default | Meaning                                                                      |
| --------------------------- | ------- | ---------------------------------------------------------------------------- |
| Enable stats export         | on      |                                                                              |
| Collection interval (ticks) | 60      | One game second. Work is spread over the interval; only changes are written. |
| Backfill reads per tick     | 100     | History samples read per tick while backfilling (about 0.5 ms).              |

Admin console command: `/factorio-stats status`, `/factorio-stats backfill` (re-export history) and
`/factorio-stats cycle` (collect now).

#### What it costs the game

Measured with Factorio's own `--benchmark` on synthetic Space Age loads (25 surfaces with every item at every
quality and every fluid, about 38,500 counters; see `ups_cost` in `daemon/tests/factorio.rs`). Extra script
time per tick compared with the mod disabled, mean (99th percentile):

| Load                                       | 1 s interval (default) | 1 min interval | Backfill running |
| ------------------------------------------ | ---------------------- | -------------- | ---------------- |
| Large: one counter in ten changing every s | 1.0 ms (4 ms)          | 0.06 ms        | +0.4 ms          |
| Extreme: every counter changing every s    | 3.7 ms (14 ms)         | 0.10 ms        | +0.6 ms          |

Measured on one desktop machine; a tick at 60 UPS has 16.7 ms. The cost grows with the number of non-zero
counters (all are read each cycle) and with how many change (only those are written). Both loads are busier
than most real bases. On a megabase that is short on UPS, raise the interval (300 = every 5 seconds).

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
  --listen 127.0.0.1:34190
```

It must run on the same machine as the server (or see its `script-output` directory). Every flag also has
an environment variable; see `factorio-stats --help`. By default it deletes output files once read; use
`--keep-files` to keep them.

Retention is measured in game time: 1-minute buckets for 7 days, 10-minute buckets for 90 days, hourly
forever (`--keep-minutes-hours`, `--keep-ten-minutes-hours`).

`GET /health` answers 200 with the number of worlds and open live streams, or 503 while reading the mod's
output is failing.

### 3. Reverse proxy (optional)

The live stream is server-sent events, so turn off proxy buffering for it:

```nginx
location / {
    proxy_pass http://127.0.0.1:34190;
}
location /api/stream {
    proxy_pass http://127.0.0.1:34190;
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
- **Live resolution.** The last ten minutes are also kept at one-second resolution, in memory, for the
  live charts and the 5-second and 1-minute production windows. After a daemon restart that view refills
  as the game runs; minute and coarser history is in the database.
- **Many viewers.** Each world update is serialized once and the same bytes go to every open dashboard.
  The live-edge queries every dashboard makes after an update run once and are shared until the next one.

## Development

Requirements: Rust (see `rust-version` in `Cargo.toml`), Bun, and for game tests a Factorio 2.1 install
(the standalone zip works).

```sh
bun install
bun run test     # web unit tests + daemon tests
bun run check    # formatting, types, clippy
bun run dev      # dashboard dev server, on :34191, proxies /api to a daemon on :34190

# Tests against the real game: Lua unit tests in-game, then game → files → daemon end to end.
FACTORIO_BIN=/path/to/factorio/bin/x64/factorio cargo test --test factorio
```

The game tests use their own temporary data directory and never touch your saves or settings. They take
about 5 seconds.

The file format between the mod and the daemon is documented in [docs/protocol.md](docs/protocol.md).
