use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use clap::Parser;
use tokio::sync::broadcast;
use tracing::{error, info};

use factorio_stats::ingest::{Ingestor, Retention};
use factorio_stats::tail::Tailer;
use factorio_stats::tiers::TICKS_PER_HOUR;
use factorio_stats::{api, db};

/// Serve Factorio statistics written by the factorio-stats mod.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Args {
    /// The game's script-output directory (the mod writes into its factorio-stats subdirectory).
    #[arg(long, env = "FACTORIO_STATS_SCRIPT_OUTPUT")]
    script_output: PathBuf,

    /// SQLite database file.
    #[arg(long, env = "FACTORIO_STATS_DB", default_value = "factorio-stats.db")]
    db: PathBuf,

    /// Address to serve the API (and the dashboard, with --web-dir) on.
    #[arg(long, env = "FACTORIO_STATS_LISTEN", default_value = "127.0.0.1:34190")]
    listen: SocketAddr,

    /// Built dashboard to serve (web/dist).
    #[arg(long, env = "FACTORIO_STATS_WEB_DIR")]
    web_dir: Option<PathBuf>,

    /// How often to check for new records, in milliseconds.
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
    let reader = db::open(&args.db)?;
    let ingestor = Ingestor::new(
        writer,
        Retention {
            minute_ticks: args.keep_minutes_hours * TICKS_PER_HOUR,
            ten_minute_ticks: args.keep_ten_minutes_hours * TICKS_PER_HOUR,
        },
    );
    let root = args.script_output.join("factorio-stats");
    info!(root = %root.display(), db = %args.db.display(), "watching for mod output");
    let tailer = Tailer { root, delete_consumed: !args.keep_files };

    let (updates, _) = broadcast::channel(256);
    let stop = Arc::new(AtomicBool::new(false));
    let ingest = {
        let updates = updates.clone();
        let stop = stop.clone();
        let poll = Duration::from_millis(args.poll_ms);
        std::thread::Builder::new()
            .name("ingest".into())
            .spawn(move || ingest_loop(tailer, ingestor, updates, stop, poll))?
    };

    let app = api::router(api::AppState::new(reader, updates), args.web_dir);
    let listener =
        tokio::net::TcpListener::bind(args.listen).await.with_context(|| format!("listening on {}", args.listen))?;
    info!("serving on http://{}", args.listen);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            info!("shutting down");
        })
        .await?;
    stop.store(true, Ordering::Relaxed);
    ingest.join().map_err(|_| anyhow::anyhow!("ingest thread panicked"))?;
    Ok(())
}

fn ingest_loop(
    tailer: Tailer,
    mut ingestor: Ingestor,
    updates: broadcast::Sender<String>,
    stop: Arc<AtomicBool>,
    poll: Duration,
) {
    let mut last_prune = Instant::now() - PRUNE_EVERY;
    while !stop.load(Ordering::Relaxed) {
        match tailer.poll(&mut ingestor) {
            Ok(changed) => {
                for world in changed {
                    // No receivers is fine: nobody is watching the stream.
                    let _ = updates.send(world);
                }
            }
            Err(e) => error!(error = %format!("{e:#}"), "ingest failed; retrying"),
        }
        if last_prune.elapsed() >= PRUNE_EVERY {
            if let Err(e) = ingestor.prune() {
                error!(error = %format!("{e:#}"), "pruning failed");
            }
            last_prune = Instant::now();
        }
        std::thread::sleep(poll);
    }
}
