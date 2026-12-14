# factorio-stats v2

## Goal

A web dashboard that rivals the in-game production statistics of any server, fed live without lagging the game.

## Environment

- Factorio 2.1.24 standalone: `~/Downloads/Factorio_2.1.24/bin/x64/factorio.exe` (`FACTORIO_BIN` for `cargo test --test factorio`).
- Layout: `mod/` (exporter), `daemon/` (Rust, SQLite, axum + SSE), `web/` (Bun + Vite + React 19), `tests/factorio/` (in-game test mod).

## Decisions already made

- No polling over RCON. Occasional commands that express intent ("stream me data since tick N") are fine (user, 2026-12-14).
- Web→game control (chat, circuits, events, admin actions) is a separate companion layer, designed in its own thread.

## Findings / gotchas

- Only the owning mod may change its runtime settings: "Settings can only be changed by the owning player or the mod that made the setting." Hence `remote.call('factorio-stats', 'pause'|'resume')`.
- `game.auto_save` writes nothing under `--test-scenario`, and `--start-server` ignores `--until-tick`.
- Flow statistics report only closed history samples. Samples close at the end of ticks that are multiples of `span`, so a read at tick 7200 sees 9 one_hour samples and a read at 7201 sees 10.
- `#queue` on a table with nil-ed slots is unreliable; the mod tracks an explicit tail index.
- `helpers.write_file(..., for_player=0)` writes nothing in `--benchmark` / single player; `nil` writes locally. Confirmed `0` writes on a real dedicated server.
- `LuaFlowStatistics::input_counts` sums qualities; `*_quality_counts` gives the per-quality breakdown, with fluids and pollution under `normal`.
- `ticks_played` advances even while the game is tick-paused.
- Series/rates read the world state and the data in one SQLite read transaction, so a response never pairs new data with an old data version (which an immutable response would otherwise pin in browsers forever).

## Progress

- [x] Mod, daemon, web, docs, CI committed (`eb5728e`..`62ee005`), not pushed.
- [x] 4. Many viewers: the ingest thread publishes its in-memory world state to a hub that serializes it once and broadcasts it; live-edge series/rates are computed once per world revision (single-flight) and shared; read-connection pool (`--readers`, `query_only`); `/health` (503 while ingest fails). Default ports moved to 34190 (daemon) / 34191 (vite).
- [ ] **Current:** 2. Measure UPS cost of 1 s collection (synthetic heavy save, `--benchmark`), then make it the default if cheap.
- [ ] 3. Fine tier for the live edge.
- [ ] 1. Supervised stdio transport behind a `Transport` seam (file backend kept).

User approved the recommendations for questions 1–4 on 2026-12-14 ("i trust your recommendation. do it").

## Open questions

1. **Transport.** Files work. The lower-latency option without disk is for the daemon to supervise the server process, reading mod `print()` output on stdout and sending commands on stdin, behind a `Transport` trait with the file backend kept. Recommend: do it once 1 s updates land, since that's where the file poll latency starts to matter.
2. **1-second updates.** Feasible to try: the interval is already a setting (60 ticks). Needs a UPS measurement on a big save (`--benchmark` with and without the mod) and a 1 s (or 5 s) tier with short retention in the daemon. Recommend: measure first.
3. **Finer than 1 minute in storage.** Add a 1 s tier kept for about 1 hour, plus 5 s for about 1 day, to match the in-game 5s/1m/10m windows. Recommend yes, together with 2.
4. **Many viewers.** The SSE handler re-reads the world from SQLite once per viewer per update through a single reader mutex, and each viewer re-queries rates every cycle. Fine for tens of viewers. Recommend: build each update's JSON once and broadcast it, and cache rates per (data version, cycle). Small change.
