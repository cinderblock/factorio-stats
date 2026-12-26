use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use clap::Parser;
use tracing::{error, info, warn};

use factorio_stats::ingest::{Ingestor, Retention};
use factorio_stats::planets::{self, Planets};
use factorio_stats::tail::Tailer;
use factorio_stats::tiers::TICKS_PER_HOUR;
use factorio_stats::transport::Transport;
use factorio_stats::udp::UdpLink;
use factorio_stats::{api, db};

/// Serve Factorio statistics written by the factorio-stats mod.
///
/// Runs next to the Factorio server. It follows the files the mod writes, or, with --udp, receives records
/// directly, which spares the game a file write every second.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Args {
    /// The game's script-output directory (the mod writes into its factorio-stats subdirectory).
    #[arg(long, env = "FACTORIO_STATS_SCRIPT_OUTPUT")]
    script_output: PathBuf,

    /// Receive records over UDP: the port the server was started with, as in --enable-lua-udp <PORT>. The mod
    /// still writes files while the daemon is not running, so --script-output is needed too.
    #[arg(long, env = "FACTORIO_STATS_UDP", value_name = "PORT", value_parser = clap::value_parser!(u16).range(1..))]
    udp: Option<u16>,

    /// SQLite database file.
    #[arg(long, env = "FACTORIO_STATS_DB", default_value = "factorio-stats.db")]
    db: PathBuf,

    /// Address to serve the API (and the dashboard, with --web-dir) on.
    #[arg(long, env = "FACTORIO_STATS_LISTEN", default_value = "127.0.0.1:34190")]
    listen: SocketAddr,

    /// Built dashboard to serve (web/dist).
    #[arg(long, env = "FACTORIO_STATS_WEB_DIR")]
    web_dir: Option<PathBuf>,

    /// Factorio's data directory, for the dashboard's planet pictures. Found near
    /// --script-output when not given.
    #[arg(long, env = "FACTORIO_STATS_FACTORIO_DATA")]
    factorio_data: Option<PathBuf>,

    /// How often to check for new files, in milliseconds. Records over UDP are read as they come.
    #[arg(long, env = "FACTORIO_STATS_POLL_MS", default_value_t = 1000)]
    poll_ms: u64,

    /// Game hours of 1-minute buckets to keep.
    #[arg(long, default_value_t = 7 * 24)]
    keep_minutes_hours: u64,

    /// Game hours of 10-minute buckets to keep. Hourly buckets are kept forever.
    #[arg(long, default_value_t = 90 * 24)]
    keep_ten_minutes_hours: u64,

    /// Keep output files after reading them instead of deleting them.
    #[arg(long)]
    keep_files: bool,

    /// Database connections for answering API requests.
    #[arg(long, env = "FACTORIO_STATS_READERS", default_value_t = 4)]
    readers: usize,
}

const PRUNE_EVERY: Duration = Duration::from_secs(600);

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,tower_http=warn".into()),
        )
        .init();
    let args = Args::parse();

    let writer = db::open_and_migrate(&args.db)?;
    let ingestor = Ingestor::new(
        writer,
        Retention {
            minute_ticks: args.keep_minutes_hours * TICKS_PER_HOUR,
            ten_minute_ticks: args.keep_ten_minutes_hours * TICKS_PER_HOUR,
        },
    );
    let state = api::AppState::open(&args.db, args.readers, ingestor.fine())?;
    let planets = Arc::new(Planets::new(factorio_data(&args)?));
    let root = args.script_output.join("factorio-stats");
    info!(root = %root.display(), db = %args.db.display(), udp = args.udp, "waiting for the mod's records");
    let tailer = Tailer { root, delete_consumed: !args.keep_files };
    let mut transport: Box<dyn Transport> = match args.udp {
        Some(port) => Box::new(UdpLink::open(port, tailer)?),
        None => Box::new(tailer),
    };

    let stop = Arc::new(AtomicBool::new(false));
    // Dropped, not sent: tells the server when the ingest thread ends, which before `stop` is only by a panic.
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
    let ingest = {
        let hub = state.hub().clone();
        let stop = stop.clone();
        let poll = Duration::from_millis(args.poll_ms);
        std::thread::Builder::new().name("ingest".into()).spawn(move || {
            let _done = done_tx;
            run_ingest(transport.as_mut(), ingestor, &hub, &stop, poll);
        })?
    };
    tokio::spawn(api::refresh_statuses(state.hub().clone()));

    let app = api::router(state, planets, args.web_dir);
    let listener =
        tokio::net::TcpListener::bind(args.listen).await.with_context(|| format!("listening on {}", args.listen))?;
    info!("serving on http://{}", args.listen);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            tokio::select! {
                () = shutdown_signal() => info!("shutting down"),
                _ = done_rx => {}
            }
        })
        .await?;
    stop.store(true, Ordering::Relaxed);
    ingest.join().map_err(|_| anyhow::anyhow!("ingest thread panicked"))
}

/// Factorio's data directory: as given, or found near the server's script-output.
fn factorio_data(args: &Args) -> Result<Option<PathBuf>> {
    if let Some(dir) = &args.factorio_data {
        anyhow::ensure!(
            planets::is_data_dir(dir),
            "--factorio-data {}: not Factorio's data directory (no base/info.json)",
            dir.display()
        );
        return Ok(Some(dir.clone()));
    }
    let start = &args.script_output;
    let found = planets::find_data_dir(start);
    match &found {
        Some(dir) => info!(data = %dir.display(), "planet pictures from Factorio's data directory"),
        None => warn!(
            near = %start.display(),
            "Factorio's data directory not found, so the dashboard shows no planet pictures; pass --factorio-data"
        ),
    }
    Ok(found)
}

/// Ctrl+C, or SIGTERM (a service manager stopping the daemon).
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut term =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("installing SIGTERM");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = tokio::signal::ctrl_c().await;
}

/// Ingest until asked to stop.
fn run_ingest(
    transport: &mut dyn Transport,
    mut ingestor: Ingestor,
    hub: &api::Hub,
    stop: &AtomicBool,
    poll: Duration,
) {
    let mut last_prune = Instant::now() - PRUNE_EVERY;
    while !stop.load(Ordering::Relaxed) {
        match transport.poll(&mut ingestor, poll) {
            Ok(changed) => {
                hub.ingest_ok(transport.warning());
                for world in changed {
                    match ingestor.state(&world) {
                        Ok(state) => hub.publish(state.clone()),
                        Err(e) => error!(world, error = %format!("{e:#}"), "reading world state failed"),
                    }
                }
            }
            Err(e) => {
                let e = format!("{e:#}");
                error!(error = %e, "ingest failed; retrying");
                hub.ingest_failed(e);
                std::thread::sleep(poll);
            }
        }
        if last_prune.elapsed() >= PRUNE_EVERY {
            if let Err(e) = ingestor.prune() {
                error!(error = %format!("{e:#}"), "pruning failed");
            }
            last_prune = Instant::now();
        }
    }
}
