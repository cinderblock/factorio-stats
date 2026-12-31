# Factorio Stats

A live statistics dashboard for a Factorio 2.1 server: production and consumption of every item, fluid,
building, kill, and pollution source, per planet and platform, with history going back to before you installed
it. Also shows players, evolution, research, and rockets.

It has three parts:

- **`mod/`**: a Factorio mod that runs on the server and sends statistics to the daemon, or writes them to files
  while the daemon isn't listening.
- **`daemon/`**: a Rust service next to the server that stores the statistics in SQLite and serves an API and the
  dashboard.
- **`web/`**: the dashboard (React).

```mermaid
flowchart TB
  subgraph machine["Server machine"]
    game["Factorio's own<br/>statistics"] -->|"read every game second"| mod["Mod"]
    mod ==>|"changes<br/>over UDP"| daemon["Daemon, with a<br/>SQLite database"]
    mod -.->|"if UDP is off or<br/>no daemon listens"| files["Files in<br/>script-output"]
    files -.->|"read, then deleted<br/>by default"| daemon
  end
  daemon ==>|"history and live updates"| browser["Dashboard in<br/>your browser"]
```

## Why a mod and not RCON

The usual way to get statistics out of a server is to poll it over RCON. Every RCON command is processed as
part of a game tick, even while the game is paused. In our early prototype, frequent polling visibly lagged the
game. This project works the other way around:

- The mod runs inside the game. Every game second it reads the statistics and writes
  only the counters that changed, spreading the work evenly over the ticks of that second.
- While the server is paused (for example `auto_pause` with nobody online) no ticks run, so the mod does
  nothing and adds no load. Nothing is lost: counters are cumulative.
- The daemon never polls the game. Over UDP it only confirms what it has stored; when it follows files, it
  sends nothing.
- When the mod is added to an existing save, it **backfills** the game's own built-in history (the data
  behind the in-game production graphs, up to 1000 hours) slowly in the background, so charts start
  long before the mod was installed.

## Setup

### 1. Mod

Install [Factorio Stats Exporter](https://mods.factorio.com/mod/factorio-stats) from the Mod Portal on the
server. Everyone joining needs it too; Factorio offers to download it when they join. To run unreleased
changes instead, copy (or symlink) `mod/` into the server's `mods` directory as `factorio-stats`. The mod adds no prototypes,
so it can be added to and removed from existing saves safely.

Runtime settings (map settings, changeable in game by admins):

| Setting                     | Default | Meaning                                                                      |
| --------------------------- | ------- | ---------------------------------------------------------------------------- |
| Enable stats export         | on      |                                                                              |
| Collection interval (ticks) | 60      | One game second. Work is spread over the interval; only changes are written. |
| Backfill reads per tick     | 100     | History samples read per tick while backfilling (about 0.5 ms).              |

Admin console command: `/factorio-stats status`, `/factorio-stats backfill` (re-export history), and
`/factorio-stats cycle` (collect now).

#### What it costs the game

Measured with Factorio's own `--benchmark` on synthetic Space Age loads (25 surfaces with every item at every
quality and every fluid, about 38,500 counters; see `ups_cost` in `daemon/tests/factorio.rs`). Extra script
time per tick compared with the mod disabled, mean (99th percentile of script time):

| Load                                       | 1 s, UDP         | 1 s, files       | 1 min, files | Backfill running |
| ------------------------------------------ | ---------------- | ---------------- | ------------ | ---------------- |
| Large: one counter in ten changing every s | 0.45 ms (1.6 ms) | 0.45 ms (2.6 ms) | 0.07 ms      | +0.3 ms          |
| Extreme: every counter changing every s    | 2.6 ms (8 ms)    | 2.2 ms (8 ms)    | under 0.1 ms | +0.4 ms          |

Measured on one Windows desktop; a tick at 60 UPS has 16.7 ms. UDP and files cost about the same on average. The
difference is in the slowest ticks (see the large load): writing a file takes 2.5 to 4 ms however little is written, once a second, and
sending over UDP takes about 0.35 ms, twice a second. The cost grows with the number of non-zero counters (all are read
each cycle) and with how many change (only those are written). Both loads are busier than most real bases. On a
megabase that is short on UPS, raise the interval (300 = every 5 seconds).

While no daemon is listening over UDP, output goes to `script-output/factorio-stats/` in the server's
[user data directory](https://wiki.factorio.com/User_data_directory). Only the server writes it, never
clients.

### 2. Daemon

Download a build for your platform from [the releases](https://github.com/cinderblock/factorio-stats/releases).
It includes the dashboard in `web/`: in the examples below, run `./factorio-stats` with `--web-dir web`. Or build it:

```sh
cargo build --release
cd web && bun install && bun run build && cd ..
```

Run it on the same machine as the server, as your own user or a service, and point it at the server's
`script-output` directory:

```sh
./target/release/factorio-stats \
  --script-output /opt/factorio/script-output \
  --udp 34196 \
  --db /var/lib/factorio-stats/stats.db \
  --web-dir web/dist \
  --listen 127.0.0.1:34190
```

`--script-output` is needed with UDP too, for the files the mod writes while the daemon is away. The daemon needs
permission to delete files there, and the database's directory must exist. Then open <http://127.0.0.1:34190>.

Most flags also have an environment variable; see `factorio-stats --help`.

**UDP (recommended).** Start the Factorio server with one more argument, using any free port:

```sh
/opt/factorio/bin/x64/factorio --start-server-load-latest --enable-lua-udp 34196
```

Give the daemon the same port with `--udp`. Records then come straight from the game, without the few
milliseconds a file write takes out of one tick every second. The game opens that port on 127.0.0.1 only, and it can't be
the port players connect to. If the server runs in a container, the daemon must share its network and see its
`script-output` directory.

You can start, stop, and update the daemon at any time without touching the server. When it stops, the mod
notices after about five seconds and writes files, starting with anything the daemon hadn't confirmed. When the
daemon is back, it reads those and the mod returns to UDP.

**Files only.** Leave out `--udp`, and the server needs no extra argument. The mod appends to a file once a second. If
you pass `--udp` but the server was started without `--enable-lua-udp`, this is what happens too, and the daemon
says so in its log and in `/health`.

By default the daemon deletes output files once read; use `--keep-files` to keep them.

The dashboard's planet pictures come from the server's own Factorio install, because Factorio's terms don't
allow shipping its art outside a mod. The daemon finds the install's `data` directory near `--script-output` (it logs where, or that it found none); otherwise pass `--factorio-data /path/to/factorio/data`.

Retention is measured in game time: 1-minute buckets for 7 days, 10-minute buckets for 90 days, hourly
forever (`--keep-minutes-hours`, `--keep-ten-minutes-hours`).

`GET /health` answers 200 with the number of worlds and open live streams, or 503 while reading the mod's
output is failing. A `warning` there is something to fix although records still arrive.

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
- **Daemon downtime.** Records wait in `script-output` until the daemon catches up. Each batch is applied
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
about 40 seconds.

The file format between the mod and the daemon is documented in [docs/protocol.md](docs/protocol.md).

## Releasing

Releases come only from CI ([`release.yml`](.github/workflows/release.yml)). Set the version in
`mod/info.json`, `package.json`, and `Cargo.toml`, add a section for it at the top of `mod/changelog.txt`, and
push a tag `vX.Y.Z`. The workflow checks that these agree, runs CI, makes a GitHub release with the mod zip
and daemon builds (with build provenance), and uploads the mod to the Mod Portal. Running the workflow by hand
builds everything and publishes nothing.

The Mod Portal page's description is [docs/mod-portal.md](docs/mod-portal.md); it is sent with the first
release only. The thumbnail is drawn in [docs/thumbnail.svg](docs/thumbnail.svg) and exported to
`mod/thumbnail.png` at 144×144.

## License

[AGPL-3.0-or-later](LICENSE).
