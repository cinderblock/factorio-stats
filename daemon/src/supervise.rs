//! Runs the Factorio server as a child process and reads the mod's records from its standard output.
//!
//! Factorio closes its standard input when that is a pipe (on Windows), so commands go over RCON instead:
//! every start gets `--rcon-bind 127.0.0.1:<free port>` and a fresh random password, and once the server is
//! up the daemon sends `/factorio-stats stdout` (records then go to standard output, prefixed, instead of
//! files) and, to stop, `/quit` (which saves the map). Those are the only commands sent, once per run.
//!
//! The server is tied to the daemon's lifetime (a job object on Windows, the parent-death signal on Linux),
//! so it never keeps running unsupervised. All other server output goes to the daemon's log.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use process_wrap::std::{ChildWrapper, CommandWrap};
use tracing::{debug, info, warn};

use crate::ingest::{Ingestor, Source};
use crate::protocol::{self, Record};
use crate::rcon::Rcon;
use crate::transport::{Stopped, Transport};

/// What the mod puts before each record on standard output, followed by the world id and a space.
pub const PREFIX: &str = "factorio-stats ";
/// Arguments the supervisor sets itself.
const OWNED_ARGS: [&str; 3] = ["--rcon-port", "--rcon-bind", "--rcon-password"];
/// How long the server may take to load its map and open RCON.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(600);
/// How long saving and quitting may take.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(300);
/// Most records applied in one transaction.
const MAX_BATCH: usize = 10_000;

/// One record line: world id and JSON.
type Line = (String, String);

pub struct Supervisor {
    child: Box<dyn ChildWrapper>,
    lines: Receiver<Line>,
    rcon_addr: SocketAddr,
    password: String,
    rcon: Option<Rcon>,
    started: Instant,
}

/// Split a line of server output into a record (world, JSON), or None for the game's own output.
pub fn record_line(line: &str) -> Option<(&str, &str)> {
    line.strip_prefix(PREFIX)?.split_once(' ')
}

fn free_port() -> Result<u16> {
    // Bind to port 0 to have the OS choose, then hand the port to the server. Another process could take it
    // in between; the server would then fail to start, loudly.
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?.local_addr()?.port())
}

fn random_password() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("generating the RCON password: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Forward a stream line by line: records to `records`, everything else to the log.
fn forward(stream: impl Read, records: Option<Sender<Line>>) {
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => return,
            Ok(_) => {}
            Err(e) => {
                warn!(error = %e, "reading server output failed");
                return;
            }
        }
        let line = String::from_utf8_lossy(&buf);
        let line = line.trim_end();
        match (record_line(line), &records) {
            (Some((world, json)), Some(tx)) => {
                if tx.send((world.to_owned(), json.to_owned())).is_err() {
                    return;
                }
            }
            _ if records.is_some() => info!(target: "factorio", "{}", line.trim_start()),
            _ => warn!(target: "factorio", "{}", line.trim_start()),
        }
    }
}

impl Supervisor {
    /// Start `exe` with `args` (for example `--start-server-load-latest --server-settings ...`). Call from
    /// the thread that will poll: on Linux the server is stopped if that thread exits.
    pub fn spawn(exe: &Path, args: &[String]) -> Result<Supervisor> {
        if let Some(arg) = args.iter().find(|a| OWNED_ARGS.contains(&a.split('=').next().unwrap_or(""))) {
            bail!("{arg} is set by the daemon; remove it from the server arguments");
        }
        let port = free_port()?;
        let password = random_password()?;
        let mut command = Command::new(exe);
        command
            .args(args)
            .arg("--rcon-bind")
            .arg(format!("127.0.0.1:{port}"))
            .arg("--rcon-password")
            .arg(&password)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut wrap = CommandWrap::from(command);
        #[cfg(windows)]
        wrap.wrap(process_wrap::std::JobObject).wrap(process_wrap::std::KillOnDrop);
        #[cfg(target_os = "linux")]
        wrap.wrap(process_wrap::std::PropagateThreadDeath::default());
        let mut child = wrap.spawn().with_context(|| format!("starting {}", exe.display()))?;
        let stdout = child.stdout().take().expect("piped");
        let stderr = child.stderr().take().expect("piped");
        let (tx, lines) = mpsc::channel();
        std::thread::Builder::new().name("factorio-stdout".into()).spawn(move || forward(stdout, Some(tx)))?;
        std::thread::Builder::new().name("factorio-stderr".into()).spawn(move || forward(stderr, None))?;
        info!(pid = child.id(), rcon_port = port, "started the Factorio server");
        Ok(Supervisor {
            child,
            lines,
            rcon_addr: (Ipv4Addr::LOCALHOST, port).into(),
            password,
            rcon: None,
            started: Instant::now(),
        })
    }

    /// Once the server is up, switch the mod to standard output.
    fn connect(&mut self) -> Result<()> {
        let mut rcon = match Rcon::connect(self.rcon_addr, &self.password, Duration::from_millis(200)) {
            Ok(rcon) => rcon,
            Err(e) if self.started.elapsed() < STARTUP_TIMEOUT => {
                debug!(error = %format!("{e:#}"), "server not up yet");
                return Ok(());
            }
            Err(e) => {
                return Err(Stopped(format!("the server did not open RCON within {STARTUP_TIMEOUT:?}: {e:#}")).into());
            }
        };
        let reply = rcon.exec("/factorio-stats stdout")?;
        // The mod's reply names the sink whatever the locale; anything else is the game's own error.
        if !reply.contains("stdout") {
            return Err(Stopped(format!(
                "the server did not accept /factorio-stats stdout ({}); is the factorio-stats mod enabled?",
                reply.trim()
            ))
            .into());
        }
        info!("server is up; records now come over standard output");
        self.rcon = Some(rcon);
        Ok(())
    }

    /// Apply records that arrive within `wait`, in bounded batches per world, in order.
    fn drain(&mut self, ingestor: &mut Ingestor, wait: Duration) -> Result<Vec<String>> {
        let mut pending: VecDeque<Line> = VecDeque::new();
        match self.lines.recv_timeout(wait) {
            Ok(line) => pending.push_back(line),
            Err(RecvTimeoutError::Timeout) => return Ok(Vec::new()),
            Err(RecvTimeoutError::Disconnected) => {
                // Output closed; the server is exiting and the next poll sees it.
                std::thread::sleep(wait);
                return Ok(Vec::new());
            }
        }
        while pending.len() < MAX_BATCH {
            match self.lines.try_recv() {
                Ok(line) => pending.push_back(line),
                Err(_) => break,
            }
        }
        let mut changed: Vec<String> = Vec::new();
        while let Some((world, _)) = pending.front() {
            let world = world.clone();
            let mut records = Vec::new();
            while pending.front().is_some_and(|(w, _)| *w == world) {
                let (_, json) = pending.pop_front().expect("checked");
                match protocol::parse(&json) {
                    Ok(Record::Unknown) => {}
                    Ok(record) => records.push(record),
                    Err(e) => {
                        warn!(error = %e, line = %json.chars().take(200).collect::<String>(), "skipping unparseable record")
                    }
                }
            }
            if ingestor.apply(&world, &records, Some(Source { position: None, live: true }))?
                && !changed.contains(&world)
            {
                changed.push(world);
            }
        }
        Ok(changed)
    }
}

impl Transport for Supervisor {
    fn poll(&mut self, ingestor: &mut Ingestor, wait: Duration) -> Result<Vec<String>> {
        if let Some(status) = self.child.try_wait()? {
            // Keep what it printed last, then stop.
            self.drain(ingestor, Duration::from_millis(100))?;
            return Err(Stopped(format!("the Factorio server exited ({status})")).into());
        }
        if self.rcon.is_none() {
            self.connect()?;
            // Retry soon: the mod holds its first records briefly so the switch can arrive first.
            if self.rcon.is_none() {
                return self.drain(ingestor, wait.min(Duration::from_millis(50)));
            }
        }
        self.drain(ingestor, wait)
    }

    fn shutdown(&mut self, ingestor: &mut Ingestor) -> Result<()> {
        if self.child.try_wait()?.is_some() {
            return Ok(());
        }
        match self.rcon.as_mut() {
            Some(rcon) => {
                info!("asking the server to save and quit");
                // The server may close the connection before replying.
                if let Err(e) = rcon.exec("/quit") {
                    debug!(error = %format!("{e:#}"), "no reply to /quit");
                }
            }
            None => {
                warn!("server not reachable over RCON yet; stopping it without saving");
                self.child.start_kill()?;
            }
        }
        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        loop {
            if let Some(status) = self.child.try_wait()? {
                self.drain(ingestor, Duration::from_millis(100))?;
                info!(%status, "the Factorio server stopped");
                return Ok(());
            }
            if Instant::now() >= deadline {
                self.child.kill()?;
                bail!("the Factorio server did not quit within {SHUTDOWN_TIMEOUT:?}; killed it");
            }
            self.drain(ingestor, Duration::from_millis(200))?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_lines_are_told_apart_from_game_output() {
        assert_eq!(
            record_line(r#"factorio-stats 1a2b-0 {"type":"heartbeat"}"#),
            Some(("1a2b-0", r#"{"type":"heartbeat"}"#))
        );
        assert_eq!(record_line("   0.586 Hosting game at IP ADDR:({0.0.0.0:34197})"), None);
        assert_eq!(record_line("2026-12-14 02:14:51 [CHAT] cam: factorio-stats is neat"), None);
        assert_eq!(record_line("factorio-stats"), None);
    }

    #[test]
    fn forward_routes_records_and_survives_bad_utf8() {
        let (tx, rx) = mpsc::channel();
        let output =
            b"   1.0 Info hello\nfactorio-stats w {\"type\":\"heartbeat\"}\n\xff\xfe junk\nfactorio-stats w {}\n";
        forward(&output[..], Some(tx));
        let got: Vec<Line> = rx.iter().collect();
        assert_eq!(got, [("w".into(), r#"{"type":"heartbeat"}"#.into()), ("w".into(), "{}".into())]);
    }

    #[test]
    fn refuses_arguments_it_owns() {
        let err = Supervisor::spawn(Path::new("factorio"), &["--rcon-password=x".into()]).err().unwrap();
        assert!(err.to_string().contains("set by the daemon"), "{err:#}");
    }
}
