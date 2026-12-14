# Mod → daemon protocol (version 1)

The mod writes JSON lines to one of two sinks, chosen per process with `/factorio-stats file` (the default)
or `/factorio-stats stdout`.

**file**: `helpers.write_file` (append mode, server only) to:

```
script-output/factorio-stats/<world>/<session tick, 12 digits>-<index, 4 digits>.jsonl
```

**stdout**: `print`, one record per line, each prefixed so it can be told apart from the game's own log:

```
factorio-stats <world> <json>
```

Switching sinks drops records not yet written and starts a new session (full snapshots) on the new sink, so
a reader of one sink alone gets a complete stream. Nothing is written for the first 60 ticks after each load,
so a daemon that starts the server and switches it to stdout right away finds nothing in files.
`segment` records still mark the same 4 MiB boundaries on stdout; a reader can ignore them.

- **world**: `<map seed in hex>-<tick the mod was added>`, fixed for the life of a save (stored in `storage`).
- **session**: the game tick at which this process loaded the game. Every load starts a new session.
- **index**: segments roll over at 4 MiB. Only the newest file of a world is ever appended to.

A rollback can reuse a session tick, so its file name may already exist. The mod then appends to it, or
recreates it if the daemon deleted it; both are fine. The daemon orders files by modification time, then
name.

Every record has `type` and `tick` (game tick when written). Unknown types must be ignored. An empty Lua
table encodes as `{}`, so a list field may arrive as `{}`.

## Records

| type                | when                             | fields                                                                                                     |
| ------------------- | -------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| `segment`           | first line of every file         | `protocol`, `world`, `session`, `index`                                                                    |
| `session`           | session start                    | `world`, `ticks_played`, `game_version`, `mod_version`, `mods`, `seed`, `multiplayer`, `interval`, `speed` |
| `players`           | session start, every join/leave  | `players`: `[{name, index, online, online_time, last_online, admin}]`                                      |
| `player`            | join/leave                       | `event` (`joined`/`left`), `name`, `reason` (a `defines.disconnect_reason` name, on leave)                 |
| `heartbeat`         | every cycle                      | `ticks_played`, `speed`, `paused`, `players_online`, `rockets_launched`                                    |
| `surfaces`          | session start, on change         | `surfaces`: `[{name, index, planet?, platform?}]`                                                          |
| `evolution`         | every cycle                      | `surfaces`: `{name: {factor, time, pollution, spawners}}` (planets only)                                   |
| `research`          | on change, checked every cycle   | `current?`, `progress`, `queue`, `researched`, `total`                                                     |
| `research_finished` | event                            | `name`, `level`                                                                                            |
| `rocket_launched`   | event                            | `surface?`                                                                                                 |
| `flow`              | every cycle, if anything changed | `surface`, `kind`, `full`, `input`, `output`                                                               |
| `backfill_start`    | backfill begins                  | `id`, `steps`                                                                                              |
| `backfill`          | per prototype and precision      | `id`, `surface`, `kind`, `precision`, `span`, `name`, `quality`, `input`, `output`                         |
| `backfill_done`     | backfill finished                | `id`                                                                                                       |

### `flow`

`kind` is one of `item`, `fluid`, `build`, `kill`, `pollution`. `input` and `output` are **cumulative**
counters from `LuaFlowStatistics::input_quality_counts` / `output_quality_counts`:
`{quality: {prototype: count}}` (fluids and pollution use quality `normal`).

The first `flow` per (surface, kind) in a session has `full: true` and contains every counter, possibly
none. After that, `full: false` records contain only counters that changed since the previous record of the
same stream, and a stream with no changes writes nothing. Each stream is checked once per interval, so a
change in a record happened within the last `interval` ticks. (The first cycle of a session starts between
interval boundaries and may run past the next one, which is then skipped; that one gap is up to two
intervals.)

The mod buffers records and writes them every 60 ticks to files, or every 10 ticks to stdout, so a reader may see
several ticks' records arrive at once. Records within a file are always in tick order.

Daemon rules:

1. A counter in a stream with a full snapshot since the last rollback (an **established** stream) yields
   `delta = value - previous` (previous is 0 for a counter never seen). The delta is spread evenly over
   `[max(previous record tick, tick - interval), tick)`.
2. Anything else only sets the baseline: first contact with a world, or the first snapshot after a rollback.
3. A `session` whose tick is lower than the latest tick seen is a **rollback**. Data after that tick is
   discarded and all streams become non-established.

### `backfill`

The game keeps 300 samples per precision level. The mod reads `one_hour` (720-tick samples) and coarser
levels, but only those whose time window is needed for the game's age. `input`/`output` are sample counts
(`count = true`). Index 0 (Lua index 1) is the newest **closed** sample. Trailing zero samples are trimmed.

Samples close on multiples of `span` at the end of a tick, after scripts run. So the newest closed sample
ends at `anchor = floor((tick - 1) / span) * span`, and index `i` covers
`[anchor - (i + 1) * span, anchor - i * span)`.

The mod starts a backfill 721 ticks after live collection starts, so the sample containing that moment has
closed. The daemon uses only sample time before the first live session (splitting a straddling sample
proportionally), and from a coarser level only time older than the next finer level's 300-sample window.
Each `backfill_start` replaces all previously backfilled data for the world.
