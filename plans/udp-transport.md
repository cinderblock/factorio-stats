# UDP transport

## Goal

Get records from a server the daemon does not run, without the cost of a file write every second. The owner chose UDP (2026-12-25: "udp sounds best").

## Decisions

- UDP is the live path for a server someone else runs. Files stay as what the mod uses when no daemon is listening.
- UDP replaces the mode where the daemon ran the server; that code is removed (2026-12-25: "yes, build UDP and remove the wrapper").

## Design (approved 2026-12-25)

1. The server is started with `--enable-lua-udp <port>`; the daemon gets `--script-output <dir> --udp <port>`.
2. The mod starts on files, as today. The daemon sends a small `hello` to the port and repeats it as a keepalive. The mod answers to the packet's source port, so nothing is configured in game.
3. On `hello` the mod switches to UDP with a new session (full snapshots), as `set_sink` does today. The daemon finishes the files first.
4. Each datagram carries the session and a sequence number, and holds whole records. The daemon acknowledges what it has committed; the mod keeps unacknowledged datagrams in memory and resends them.
5. If acknowledgements stop for a few seconds of game time, the mod writes what is unacknowledged to files and carries on there, so a daemon restart loses nothing. A paused server runs no ticks, so it never times out.
6. In the daemon this is a third `Transport`. A missing launch flag shows up as an unanswered `hello`, which the daemon reports as an error in its log and in `/health`.

## Findings (2.1.24, Windows, real headless server, 2026-12-25)

- Sending costs 0.35 to 0.39 ms per datagram at any size from 100 to 65,507 bytes. In the same run: file append 2.6 ms, `print` 0.004 ms. So send one large datagram, not many small ones.
- 65,507 bytes is the maximum. Larger: "Sendto failed: Error code 10040", logged as a warning; Lua gets no error.
- No outbound loss: 20 of 20 at each of 21 sizes, 500 of 500 in a one-tick burst of 8000 bytes, and 901 in a row with no gap. The receiver had an 8 MB buffer. Loss is still possible, hence the acknowledgements.
- Inbound datagrams of 4096 and 8192 bytes never arrived; 4095, 4097, 8000, and 9000 did. An earlier 9000 one did not. Keep inbound packets tiny.
- Round trip daemon, mod, daemon: 33 ms. An idle `recv_udp` costs 0.0025 ms per tick.
- `ups_cost`, large load at 1 s, script time over the baseline: UDP 0.46 ms mean and 1.55 ms p99, files 0.47 and 2.64. Extreme load: 2.6 against 2.2 mean, same p99. So UDP lowers the slowest ticks, not the average.
- Without the launch flag, `send_udp` and `recv_udp` do nothing and raise no error.
- Sending to a port nobody listens on is silent and costs the same.
- `--benchmark` takes in no packets, though it sends them, so the benchmark mod passes the daemon's messages to the exporter itself (remote `receive`).
- A paused server queues messages and takes them all in at once when it resumes, so the daemon greets a quiet game only once a minute.
- The socket binds to 127.0.0.1 only. Received packets become game events sent to every player, another reason to keep them small.

## Steps

- [x] Check the API and measure it.
- [x] Protocol in `docs/protocol.md`.
- [x] Mod: `scripts/link.lua` (numbered batches, resending, handover to files), in-game unit tests.
- [x] Daemon: `udp.rs`, `--udp`, warning in `/health`; tests with lost, repeated, reordered, and split batches. Wrapper removed.
- [x] Real-game tests: `live_over_udp` (daemon killed and replaced, about 30,000 counters neither lose nor repeat anything) and `udp_without_the_launch_flag`.
- [x] The built daemon against a live server: UDP from the first tick, files after it was killed, UDP again after a restart.
- [x] README cost table from `ups_cost`.

## Not tested

- With players connected, and on Linux. The mod keeps all stream state outside the save, as it did for files.

## Open questions

None.
