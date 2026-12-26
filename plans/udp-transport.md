# UDP transport

## Goal

Get records from a server the daemon does not run, without the cost of a file write every second. The owner chose UDP (2026-12-25: "udp sounds best").

## Decisions

- UDP is the live path for a server someone else runs. Files stay as what the mod uses when no daemon is listening.
- Open, see below: whether this replaces the mode where the daemon runs the server.

## Proposed design (not approved yet)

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
- Without the launch flag, `send_udp` and `recv_udp` do nothing and raise no error.
- Sending to a port nobody listens on is silent and costs the same.
- The socket binds to 127.0.0.1 only. Received packets become game events sent to every player, another reason to keep them small.

## Steps

- [x] Check the API and measure it.
- [ ] Owner: approve the design and answer the question below.
- [ ] `docs/protocol.md`: datagram header, `hello`, acknowledgements, handover.
- [ ] Mod: UDP sink, resend buffer, handover to files; in-game unit tests.
- [ ] Daemon: `udp.rs` transport, `--udp`, health; unit tests with dropped, repeated, and reordered datagrams.
- [ ] Real-game tests: live over UDP, daemon killed and restarted without loss, flag missing. Add UDP to `ups_cost`.
- [ ] README, changelog, dashboard diagram if one is added.

## Open questions

1. Does UDP replace the mode where the daemon runs the server? Recommendation: yes, remove it. Its only advantage left is about 0.35 ms on the ticks that send, and it ties the game's lifetime to the daemon's.
