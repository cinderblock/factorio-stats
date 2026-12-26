# Mod → daemon protocol (version 1)

The mod writes records as JSON lines: over UDP while a daemon is listening, and to files otherwise.

**Files**: `helpers.write_file` (append mode, server only) to:

```
script-output/factorio-stats/<world>/<session tick, 12 digits>-<index, 4 digits>.jsonl
```

No file is written for the first 60 ticks after each load, so a daemon that is already listening gets
everything over UDP.

- **world**: `<map seed in hex>-<tick the mod was added>`, fixed for the life of a save (stored in `storage`).
- **session**: the game tick at which this process loaded the game. Every load starts a new session.
- **index**: segments roll over at 4 MiB. Only the newest file of a world is ever appended to.

A rollback can reuse a session tick, so its file name may already exist. The mod then appends to it, or
recreates it if the daemon deleted it; both are fine. The daemon orders files by modification time, then
name.

## UDP

The game must be started with `--enable-lua-udp <port>`. It then listens on that port on 127.0.0.1, and the mod
sends from it. Without the flag the game drops everything silently in both directions, which is why the daemon
warns if its greetings go unanswered while files keep growing.

**Daemon to mod**, one JSON object per datagram, well under 4096 bytes (the game loses datagrams of exactly 4096
and 8192 bytes, and passes each one on to every player):

| message                                         | meaning                                                             |
| ----------------------------------------------- | ------------------------------------------------------------------- |
| `{"hello": "<id>"}`                             | A daemon is listening on the port this came from.                   |
| `{"hello": "<id>", "stream": "<id>", "ack": n}` | Every batch of that stream up to `n` is stored.                     |
| `{"hello": "<id>", "reset": "<id>"}`            | The daemon lacks the start of that stream. Start a new one instead. |

`hello` is random hex, different in every message. A mod without a stream starts one named by it, with a new
session. A mod with a stream only takes the sender's port as the new destination, so a restarted daemon carries on
where the last one stopped.

**Mod to daemon**: records go in numbered batches, every 30 ticks or once 60,000 bytes are waiting. A datagram is
a header line, then record lines:

```
{"type":"packet","tick":t,"world":"…","stream":"…","seq":n,"from":m,"part":1,"parts":1}
```

- **seq** counts from 1. **from** is the oldest batch not yet confirmed. A daemon that needs one older than `from`
  can never get it, and sends `reset`.
- A batch over 60,000 bytes is sent in **parts**. They split at any character, so join them before reading lines.
- An unconfirmed batch is sent again every 60 ticks. The daemon stores batches in order, each in one transaction
  with its number, and confirms repeats without storing them.

**Going back to files**: when a batch has waited 300 ticks, or 4 MiB are waiting, the mod writes the unconfirmed
batches to a file (index 0000), each after its header line, and ends it with a `packets_end` record. Then it
starts a new session in files. The daemon may have stored some of those batches, so it checks the numbers there too.

A new stream also begins with a new session. Records waiting at that moment go first, so nothing is dropped. The
daemon reads all files before storing the first batch of a stream it does not know, because the mod wrote them
earlier.

## Records

Every record has `type` and `tick` (game tick when written). Unknown types must be ignored. An empty Lua
table encodes as `{}`, so a list field may arrive as `{}`.

| type                | when                             | fields                                                                                                     |
| ------------------- | -------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| `segment`           | start of a session, every 4 MiB  | `protocol`, `world`, `session`, `index`                                                                    |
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

The mod buffers records and writes them every 60 ticks to files, or every 30 ticks over UDP, so a reader sees
several ticks' records arrive at once. They are always in tick order.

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
