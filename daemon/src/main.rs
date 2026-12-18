use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Args as ClapArgs, Parser, Subcommand};
use tokio::sync::broadcast;
use tracing::{error, info};

use factorio_stats::control::auth::{self, Role};
use factorio_stats::control::ingest::{ControlSink, load_view};
use factorio_stats::control::link::RconLink;
use factorio_stats::control::service::{Control, Settings};
use factorio_stats::control::view::Shared;
use factorio_stats::ingest::{Ingestor, Retention};
use factorio_stats::tail::{Sink, Tailer};
use factorio_stats::tiers::TICKS_PER_HOUR;
use factorio_stats::{api, control, db};

/// Serve Factorio statistics written by the factorio-stats mod, and (with --rcon-addr) let authorized web
/// clients act in the game through the factorio-control mod.
#[derive(Debug, Parser)]
#[command(version, about, subcommand_negates_reqs = true)]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,

    #[command(flatten)]
    serve: Serve,

    /// SQLite database for the control layer: API tokens, the audit log and the game's control state.
    #[arg(long, env = "FACTORIO_CONTROL_DB", default_value = "factorio-control.db", global = true)]
    control_db: PathBuf,
}

#[derive(Debug, ClapArgs)]
struct Serve {
    /// The game's script-output directory (the mods write into their own subdirectories of it).
    #[arg(long, env = "FACTORIO_STATS_SCRIPT_OUTPUT", required = true)]
    script_output: Option<PathBuf>,

    /// SQLite database file.
    #[arg(long, env = "FACTORIO_STATS_DB", default_value = "factorio-stats.db")]
    db: PathBuf,

    /// Address to serve the API (and the dashboard, with --web-dir) on.
    #[arg(long, env = "FACTORIO_STATS_LISTEN", default_value = "127.0.0.1:27180")]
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

    /// The game server's RCON address (its --rcon-port). Turns on the control layer (/api/control).
    #[arg(long, env = "FACTORIO_CONTROL_RCON_ADDR", requires = "rcon_password_file")]
    rcon_addr: Option<String>,

    /// File holding the RCON password (its --rcon-password).
    #[arg(long, env = "FACTORIO_CONTROL_RCON_PASSWORD_FILE", requires = "rcon_addr")]
    rcon_password_file: Option<PathBuf>,

    /// Seconds to hold control requests while the game is paused (no players online) before failing them.
    #[arg(long, env = "FACTORIO_CONTROL_PAUSED_HOLD", default_value_t = 60)]
    control_paused_hold: u64,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Manage the control layer.
    #[command(subcommand)]
    Control(ControlCommand),
}

#[derive(Debug, Subcommand)]
enum ControlCommand {
    /// API tokens: one per caller.
    #[command(subcommand)]
    Token(TokenCommand),
    /// Print audit rows (JSON lines, newest first).
    Audit {
        /// Only this principal's rows.
        #[arg(long)]
        principal: Option<String>,
        /// Only this request's rows.
        #[arg(long)]
        request: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: u32,
    },
}

#[derive(Debug, Subcommand)]
enum TokenCommand {
    /// Create a principal and print its token (shown only this once). Also rotates a revoked principal's token.
    Create {
        #[arg(long)]
        name: String,
        /// observe, interact, player or admin.
        #[arg(long)]
        role: Role,
        /// Only these actions (comma-separated; `prefix*` matches a prefix).
        #[arg(long, value_delimiter = ',')]
        actions: Option<Vec<String>>,
    },
    /// List principals (JSON lines).
    List,
    /// Revoke a principal's token.
    Revoke { name: String },
}

const PRUNE_EVERY: Duration = Duration::from_secs(600);
const CONTROL_POLL: Duration = Duration::from_millis(100);
const RCON_TIMEOUT: Duration = Duration::from_secs(10);

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,tower_http=warn".into()),
        )
        .init();
    let args = Args::parse();
    match args.command {
        Some(Command::Control(command)) => control_command(&args.control_db, command),
        None => serve(args.serve, &args.control_db).await,
    }
}

fn control_command(path: &Path, command: ControlCommand) -> Result<()> {
    let conn = control::db::open_and_migrate(path)?;
    match command {
        ControlCommand::Token(TokenCommand::Create { name, role, actions }) => {
            let token = auth::create(&conn, &name, role, actions.as_deref())?;
            eprintln!("Created {name} ({role}). The token is shown only this once:");
            println!("{token}");
        }
        ControlCommand::Token(TokenCommand::List) => {
            for t in auth::list(&conn)? {
                println!("{}", serde_json::to_string(&t)?);
            }
        }
        ControlCommand::Token(TokenCommand::Revoke { name }) => {
            if !auth::revoke(&conn, &name)? {
                bail!("{name} has no active token");
            }
            eprintln!("Revoked {name}.");
        }
        ControlCommand::Audit { principal, request, limit } => {
            for row in control::db::audit_rows(&conn, principal.as_deref(), request.as_deref(), limit)? {
                println!("{}", serde_json::to_string(&row)?);
            }
        }
    }
    Ok(())
}

async fn serve(args: Serve, control_db: &Path) -> Result<()> {
    let script_output = args.script_output.expect("clap requires --script-output when serving");
    let writer = db::open_and_migrate(&args.db)?;
    let reader = db::open(&args.db)?;
    let ingestor = Ingestor::new(
        writer,
        Retention {
            minute_ticks: args.keep_minutes_hours * TICKS_PER_HOUR,
            ten_minute_ticks: args.keep_ten_minutes_hours * TICKS_PER_HOUR,
        },
    );
    let root = script_output.join("factorio-stats");
    info!(root = %root.display(), db = %args.db.display(), "watching for mod output");
    let tailer = Tailer { root, delete_consumed: !args.keep_files };

    let (updates, _) = broadcast::channel(256);
    let stop = Arc::new(AtomicBool::new(false));
    let mut threads = Vec::new();
    {
        let updates = updates.clone();
        let stop = stop.clone();
        let poll = Duration::from_millis(args.poll_ms);
        threads.push(
            std::thread::Builder::new()
                .name("ingest".into())
                .spawn(move || ingest_loop(tailer, ingestor, updates, stop, poll))?,
        );
    }

    let mut app = api::router(api::AppState::new(reader, updates), args.web_dir);

    if let (Some(addr), Some(password_file)) = (args.rcon_addr, args.rcon_password_file) {
        let password = std::fs::read_to_string(&password_file)
            .with_context(|| format!("reading the RCON password from {}", password_file.display()))?;
        let password = password.trim_end_matches(['\r', '\n']);
        if password.is_empty() {
            bail!("{} is empty", password_file.display());
        }
        let conn = control::db::open_and_migrate(control_db)?;
        let shared = Arc::new(Shared::new(load_view(&conn)?));
        let sink = ControlSink::new(conn, shared.clone());
        let tailer = Tailer { root: script_output.join("factorio-control"), delete_consumed: !args.keep_files };
        info!(root = %tailer.root.display(), db = %control_db.display(), rcon = %addr, "control layer on");
        {
            let stop = stop.clone();
            threads.push(
                std::thread::Builder::new()
                    .name("control-ingest".into())
                    .spawn(move || control_loop(tailer, sink, stop))?,
            );
        }
        let control = Arc::new(Control::new(
            RconLink::new(addr, password, RCON_TIMEOUT),
            shared,
            control::db::open(control_db)?,
            Settings { paused_hold: Duration::from_secs(args.control_paused_hold) },
        ));
        tokio::spawn(control.clone().watch_running());
        app = app.merge(control::api::router(control));
    }

    let listener =
        tokio::net::TcpListener::bind(args.listen).await.with_context(|| format!("listening on {}", args.listen))?;
    info!("serving on http://{}", args.listen);
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            info!("shutting down");
        })
        .await?;
    stop.store(true, Ordering::Relaxed);
    for thread in threads {
        thread.join().map_err(|_| anyhow::anyhow!("an ingest thread panicked"))?;
    }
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

/// The control mod's records drive request results and the running/paused state, so they're read often.
fn control_loop<S: Sink>(tailer: Tailer, mut sink: S, stop: Arc<AtomicBool>) {
    while !stop.load(Ordering::Relaxed) {
        if let Err(e) = tailer.poll(&mut sink) {
            error!(error = %format!("{e:#}"), "control ingest failed; retrying");
        }
        std::thread::sleep(CONTROL_POLL);
    }
}
