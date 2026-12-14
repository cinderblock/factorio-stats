# factorio-stats v2

## Goal

A web dashboard that rivals the in-game production statistics of any server, fed live without lagging the game.

## Environment

- Factorio 2.1.24 standalone: `~/Downloads/Factorio_2.1.24/bin/x64/factorio.exe` (`FACTORIO_BIN` for `cargo test --test factorio`).
- Layout: `mod/` (exporter), `daemon/` (Rust, SQLite, axum + SSE), `web/` (Bun + Vite + React 19), `tests/factorio/` (in-game test mods: `factorio-stats-tests` scenarios, `factorio-stats-bench` synthetic load).
- UPS measurement: `FACTORIO_BIN=... cargo test --release --test factorio ups_cost -- --ignored --nocapture` (about 3 minutes).

## Decisions already made

- No polling over RCON. Occasional commands that express intent ("stream me data since tick N") are fine (user, 2026-12-14).
- Web→game control (chat, circuits, events, admin actions) is a separate companion layer, designed in its own thread.
- User approved the recommendations for open questions 1–4 on 2026-12-14 ("i trust your recommendation. do it"): order 4, then 2 with 3, then 1.
- Default collection interval is 60 ticks (1 s), based on the measurements below.
- The 1 s tier lives in daemon memory (last 10 min), not SQLite: a row per changing counter per second is too much disk churn, and the minute tier carries the same totals.

## Findings / gotchas

- Only the owning mod may change its runtime settings: "Settings can only be changed by the owning player or the mod that made the setting." Hence `remote.call('factorio-stats', 'pause'|'resume')`.
- `game.auto_save` writes nothing under `--test-scenario`, and `--start-server` ignores `--until-tick`.
- Flow statistics report only closed history samples. Samples close at the end of ticks that are multiples of `span`, so a read at tick 7200 sees 9 one_hour samples and a read at 7201 sees 10.
- `#queue` on a table with nil-ed slots is unreliable; the mod tracks an explicit tail index.
- `helpers.write_file(..., for_player=0)` writes nothing in `--benchmark` / single player; `nil` writes locally. Confirmed `0` writes on a real dedicated server.
- `LuaFlowStatistics::input_counts` sums qualities; `*_quality_counts` gives the per-quality breakdown, with fluids and pollution under `normal`.
- `ticks_played` advances even while the game is tick-paused.
- Series/rates read the world state and the data in one SQLite read transaction, so a response never pairs new data with an old data version (which an immutable response would otherwise pin in browsers forever).
- `--create save.zip` runs mods' `on_init`, so a load mod can build a benchmark save; `--benchmark-verbose all` prints per-tick CSV in ns with a `scriptUpdate` column.
- 1 s collection cost breakdown (extreme load, before optimizing, +6.6 ms/tick): `helpers.table_to_json` 3.3 ms, `helpers.write_file` 2.6 ms (one call per record, each opens the file), reading counts 0.4 ms, diff 0.2 ms. Fixed with a plain-Lua JSON encoder and writes buffered to once per 10 ticks: +3.7 ms.
- `helpers.write_file` costs roughly 4 ms per 88 KB on this machine, so bytes written matter, not just call count.
- Backfill at 600 reads in one tick cost +3.2 ms/tick. Now reads are split across ticks (a prototype is re-read if a sample closes part way) and samples older than the map are skipped; default budget 100 reads: +0.4–0.6 ms.
- Sorting a few thousand backfill entries in Lua is a visible spike; dropped (order is stable in `storage` anyway).
- A one-off 1.26 s script spike in one benchmark run did not reproduce with profiling; likely antivirus or disk.
- The p99 spike at 1 s was every 10th tick: the buffered `helpers.write_file`, about 4 ms per call however small (large load, Windows). Not the per-surface reads: splitting reads into per-direction tasks (tried, reverted) changed nothing, because pacing already spreads tasks evenly, so finer tasks don't lower per-tick work. Printing to stdout instead: large 1 s p99 5.1 → 1.9 ms, mean 1.0 → 0.62 ms.
- On Windows, Factorio closes stdin when it is a pipe: console commands written to it fail with `EINVAL`. So the supervisor sends its two commands over RCON (localhost, free port, random password per launch) and gives the server a null stdin.
- RCON accepts connections only once the server is in game (after the map loads), so the supervisor retries connecting (startup timeout 10 min). `/quit` over RCON saves the map ("Saving map as") and exits 0.
- `print()` from the mod reaches a piped stdout promptly; the mod prints once per flush (every 10 ticks).
- Killing the daemon (even `taskkill /F`) kills the server via the job object; killing the server makes the daemon exit with "the Factorio server exited (exit code: 1)".

## Progress

- [x] Mod, daemon, web, docs, CI committed (`eb5728e`..`62ee005`); pushed through `f9b5880` (user approved 2026-12-14), CI green.
- [x] 4. Many viewers (`6690e8b`): hub serializes each world update once; live-edge series/rates computed once per world revision; read pool; `/health`. Default ports 34190 (daemon) / 34191 (vite) (`e51344a`).
- [x] 2. Measured (`ups_cost`, README table). Mod: cycles paced over the interval (`tasks-per-tick` removed), buffered writes, Lua JSON encoder, split backfill reads, default interval 1 s.
- [x] 3. Fine tier: daemon `fine.rs` (1 s buckets, 10 min, in memory, rollback-aware); `res=1s` series and `5s`/`1m` rate windows; dashboard 10m range and 5s/1m windows.
- [x] 1. Supervised stdio transport: `Transport` trait (`transport.rs`) with the file `Tailer` and the `Supervisor` (`supervise.rs`, `--factorio ... -- <server args>`); minimal RCON client (`rcon.rs`); mod `stdout`/`file` sinks; `supervised_server` game test.

## Open questions

1. ~~**Transport.**~~ Done: the daemon supervises the server and reads `print()` output; commands go over localhost RCON because Windows closes piped stdin.
2. ~~**p99 spike.**~~ User: fix now. It was the file write, not the reads (see findings). Files are now written once a second; stdout (supervised mode) every 10 ticks and far cheaper.
3. ~~**Native `<select>`s.**~~ User: do it now. React Aria `Choice`: chips up to 5 options, a `Select` beyond; `Segmented` on `ToggleButtonGroup`. `title=` tooltips removed too.
