A live statistics dashboard for your Factorio server, in the browser: production and consumption of every item, fluid, and pollution source, plus buildings and kills, per planet, platform, and quality. It also shows players, evolution, research, and rockets.

This mod is the part that runs in the game; it has no in-game UI of its own. It writes statistics for the separate factorio-stats daemon, which stores them and serves the dashboard. Get the daemon and setup instructions from [GitHub](https://github.com/cinderblock/factorio-stats).

## Low UPS impact

- No RCON polling. The mod reads the flow statistics every game second and sends only the counters that changed to the daemon over UDP, or writes them to files in script-output.
- Its work is spread across ticks. On a busy test base, it adds about 0.5 ms per tick (a tick at 60 UPS has 16.7 ms).
- While the game is paused, it does nothing.

## History from before you installed it

Add it to an existing save and it slowly backfills the game's own statistics history, up to 1000 hours, so your charts begin long before the mod did.

## Safe to add and remove

It adds no prototypes and doesn't change gameplay. Admins can change its three map settings in game without a restart and run the `/factorio-stats` command.
