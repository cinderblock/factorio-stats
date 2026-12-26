//! Receives records from a running server over UDP, and from the mod's files whenever UDP is not in use.
//!
//! The mod writes files until a daemon greets it on the port the server was given with `--enable-lua-udp`.
//! Then it sends numbered batches, keeps each until this side confirms having stored it, and goes back to
//! files if the confirmations stop. Batch numbers are stored in the same transaction as the records (see
//! [`Ingestor::cursor`]), so repeats are skipped wherever they turn up. See `docs/protocol.md`.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use socket2::SockRef;
use tracing::{debug, error, info, warn};

use crate::ingest::{Cursor, Ingestor, Source};
use crate::protocol::{self, Packet, Record};
use crate::tail::{Tailer, parse_lines};
use crate::transport::Transport;

/// Asked of the operating system, which may give less. Room for the bursts of a full snapshot.
const RECEIVE_BUFFER: usize = 8 * 1024 * 1024;
/// Datagrams waiting for the ingest thread before the rest wait in the operating system's buffer.
const QUEUE: usize = 256;
/// Most datagrams taken in before storing what they completed.
const MAX_BATCH: usize = 256;
/// Batches this far ahead of the next one wanted are dropped; the mod sends them again.
const WINDOW: u64 = 1024;

/// How often to greet the game while it seems to be running without a stream to us.
const GREET_FAST: Duration = Duration::from_millis(500);
/// And otherwise. The game only takes messages in while it runs, and takes in everything queued during a
/// pause at once, so greetings to a paused server must be few.
const GREET_SLOW: Duration = Duration::from_secs(60);
/// The game counts as running this long after we start and after a file changes.
const ACTIVE: Duration = Duration::from_secs(5);
/// Files still growing after this long and this many greetings: the game is not listening.
const UNANSWERED: Duration = Duration::from_secs(10);
const UNANSWERED_GREETINGS: u32 = 8;

pub struct UdpLink {
    tailer: Tailer,
    socket: Arc<UdpSocket>,
    port: u16,
    incoming: Receiver<Vec<u8>>,
    stop: Arc<AtomicBool>,
    assembly: Option<Assembly>,
    files_read: Option<Instant>,
    active: Instant,
    greeted: Option<Instant>,
    /// First greeting since the game was last heard, and how many since.
    unanswered: Option<(Instant, u32)>,
    warning: Option<String>,
}

/// Batches of one stream that are not stored yet.
struct Assembly {
    world: String,
    stream: String,
    batches: BTreeMap<u64, Batch>,
}

/// A batch's header and its parts, which may arrive in any order.
struct Batch {
    header: Packet,
    parts: Vec<Option<Vec<u8>>>,
}

impl Batch {
    fn complete(&self) -> bool {
        self.parts.iter().all(Option::is_some)
    }

    fn records(self) -> Vec<Record> {
        let text = self.parts.into_iter().flatten().flatten().collect::<Vec<u8>>();
        let lines: Vec<String> = String::from_utf8_lossy(&text).lines().map(str::to_owned).collect();
        let mut records = parse_lines("udp", &lines);
        records.insert(0, Record::Packet(self.header));
        records
    }
}

/// Split a datagram into its header line and its share of the batch's records.
fn split(datagram: &[u8]) -> Option<(Packet, &[u8])> {
    let end = datagram.iter().position(|&b| b == b'\n')?;
    match protocol::parse(std::str::from_utf8(&datagram[..end]).ok()?) {
        Ok(Record::Packet(p)) if p.seq > 0 && p.part > 0 && p.part <= p.parts && p.parts <= 10_000 => {
            Some((p, &datagram[end + 1..]))
        }
        _ => None,
    }
}

fn receive(socket: &UdpSocket, queue: &SyncSender<Vec<u8>>, stop: &AtomicBool) {
    let mut buf = vec![0; 1 << 16];
    while !stop.load(Ordering::Relaxed) {
        match socket.recv(&mut buf) {
            Ok(n) => {
                if queue.send(buf[..n].to_vec()).is_err() {
                    return;
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            // An earlier message found nobody listening: the server is not up.
            Err(e) if matches!(e.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused) => {}
            Err(e) => {
                warn!(error = %e, "receiving from the game failed");
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

impl UdpLink {
    /// Listen to the game on this machine whose `--enable-lua-udp` port is `port`; `tailer` follows its files.
    pub fn open(port: u16, tailer: Tailer) -> Result<UdpLink> {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).context("opening a UDP socket")?;
        // Only datagrams from the game itself are received.
        socket.connect((Ipv4Addr::LOCALHOST, port))?;
        socket.set_read_timeout(Some(Duration::from_millis(200)))?;
        SockRef::from(&socket).set_recv_buffer_size(RECEIVE_BUFFER)?;
        let socket = Arc::new(socket);
        let stop = Arc::new(AtomicBool::new(false));
        let (queue, incoming) = mpsc::sync_channel(QUEUE);
        {
            let (socket, stop) = (socket.clone(), stop.clone());
            std::thread::Builder::new().name("udp".into()).spawn(move || receive(&socket, &queue, &stop))?;
        }
        Ok(UdpLink {
            tailer,
            socket,
            port,
            incoming,
            stop,
            assembly: None,
            files_read: None,
            active: Instant::now(),
            greeted: None,
            unanswered: None,
            warning: None,
        })
    }

    /// Send the game a message. Each carries a fresh id, which becomes the stream's if it starts one.
    fn say(&mut self, mut message: serde_json::Value) -> Result<()> {
        let mut id = [0u8; 8];
        getrandom::fill(&mut id).map_err(|e| anyhow::anyhow!("generating a stream id: {e}"))?;
        message["hello"] = id.iter().map(|b| format!("{b:02x}")).collect::<String>().into();
        match self.socket.send(message.to_string().as_bytes()) {
            Ok(_) => {}
            Err(e) if matches!(e.kind(), ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused) => {
                debug!("the game is not listening");
            }
            Err(e) => return Err(e).context("sending to the game"),
        }
        Ok(())
    }

    fn greet(&mut self) -> Result<()> {
        let every = if self.active.elapsed() < ACTIVE { GREET_FAST } else { GREET_SLOW };
        if self.greeted.is_none_or(|t| t.elapsed() >= every) {
            self.greeted = Some(Instant::now());
            let (_, count) = self.unanswered.get_or_insert((Instant::now(), 0));
            *count += 1;
            self.say(serde_json::json!({}))?;
        }
        Ok(())
    }

    fn read_files(&mut self, ingestor: &mut Ingestor, changed: &mut Vec<String>) -> Result<()> {
        let worlds = self.tailer.poll(ingestor)?;
        self.files_read = Some(Instant::now());
        if worlds.is_empty() {
            return Ok(());
        }
        self.active = Instant::now();
        for world in worlds {
            add(changed, world);
        }
        if self.warning.is_none()
            && self.unanswered.is_some_and(|(since, n)| since.elapsed() >= UNANSWERED && n >= UNANSWERED_GREETINGS)
        {
            let warning = format!(
                "the game does not answer on UDP port {0}, so records come from files; start the server with \
                 --enable-lua-udp {0}",
                self.port
            );
            error!("{warning}");
            self.warning = Some(warning);
        }
        Ok(())
    }

    /// Take in one datagram. Returns whether it belongs to a stream we should answer.
    fn accept(&mut self, ingestor: &mut Ingestor, datagram: &[u8]) -> Result<bool> {
        let Some((packet, payload)) = split(datagram) else {
            warn!(bytes = datagram.len(), "skipping an unreadable datagram");
            return Ok(false);
        };
        self.unanswered = None;
        if self.warning.take().is_some() {
            info!("the game answers over UDP now");
        }
        let next = next_wanted(ingestor.cursor(&packet.world)?.as_ref(), &packet.stream);
        if packet.from > next {
            // Batches we never stored were confirmed: to another daemon, or to this one before its database
            // was replaced. The mod starts over with full snapshots.
            info!(world = %packet.world, "joining a stream part way; asking the mod to start over");
            self.assembly = None;
            self.say(serde_json::json!({ "reset": packet.stream }))?;
            return Ok(false);
        }
        if self.assembly.as_ref().is_none_or(|a| a.stream != packet.stream || a.world != packet.world) {
            info!(world = %packet.world, stream = %packet.stream, "receiving records over UDP");
            self.assembly =
                Some(Assembly { world: packet.world.clone(), stream: packet.stream.clone(), batches: BTreeMap::new() });
        }
        if (next..next + WINDOW).contains(&packet.seq) {
            let (part, parts) = (packet.part as usize - 1, packet.parts as usize);
            let assembly = self.assembly.as_mut().expect("set above");
            let batch = assembly
                .batches
                .entry(packet.seq)
                .or_insert_with(|| Batch { header: packet, parts: vec![None; parts] });
            if let Some(slot) = batch.parts.get_mut(part) {
                *slot = Some(payload.to_vec());
            }
        }
        // Repeats are answered too: the confirmation may be what got lost.
        Ok(true)
    }

    /// Store the batches that are complete and next in line.
    fn store(&mut self, ingestor: &mut Ingestor, changed: &mut Vec<String>) -> Result<()> {
        let Some(assembly) = &self.assembly else { return Ok(()) };
        let (world, stream) = (assembly.world.clone(), assembly.stream.clone());
        let known = ingestor.cursor(&world)?.is_some_and(|c| c.stream == stream);
        let first = next_wanted(ingestor.cursor(&world)?.as_ref(), &stream);
        let ready = |a: &Assembly, seq| a.batches.get(&seq).is_some_and(Batch::complete);
        if !ready(assembly, first) {
            return Ok(());
        }
        if !known {
            // Whatever the mod wrote to files, it wrote before it started this stream.
            self.read_files(ingestor, changed)?;
        }
        let assembly = self.assembly.as_mut().expect("checked above");
        let mut records = Vec::new();
        let mut last = first;
        while ready(assembly, last) {
            records.extend(assembly.batches.remove(&last).expect("checked").records());
            last += 1;
        }
        // On failure the batches are gone from memory but not confirmed, so the mod sends them again.
        if ingestor.apply(&world, &records, Some(Source { position: None, live: true }))? {
            add(changed, world);
        }
        Ok(())
    }

    fn confirm(&mut self, ingestor: &mut Ingestor) -> Result<()> {
        let Some(assembly) = &self.assembly else { return Ok(()) };
        match ingestor.cursor(&assembly.world)? {
            Some(c) if c.stream == assembly.stream => self.say(serde_json::json!({ "stream": c.stream, "ack": c.seq })),
            _ => Ok(()),
        }
    }
}

/// The first batch of `stream` that is not stored.
fn next_wanted(cursor: Option<&Cursor>, stream: &str) -> u64 {
    cursor.filter(|c| c.stream == stream).map_or(1, |c| c.seq + 1)
}

fn add(worlds: &mut Vec<String>, world: String) {
    if !worlds.contains(&world) {
        worlds.push(world);
    }
}

impl Transport for UdpLink {
    fn poll(&mut self, ingestor: &mut Ingestor, wait: Duration) -> Result<Vec<String>> {
        let mut changed = Vec::new();
        if self.files_read.is_none_or(|t| t.elapsed() >= wait) {
            self.read_files(ingestor, &mut changed)?;
        }
        self.greet()?;
        let mut answer = false;
        if let Ok(first) = self.incoming.recv_timeout(wait.min(Duration::from_millis(100))) {
            answer |= self.accept(ingestor, &first)?;
            for _ in 1..MAX_BATCH {
                let Ok(datagram) = self.incoming.try_recv() else { break };
                answer |= self.accept(ingestor, &datagram)?;
            }
        }
        if answer {
            self.store(ingestor, &mut changed)?;
            self.confirm(ingestor)?;
        }
        Ok(changed)
    }

    fn warning(&self) -> Option<String> {
        self.warning.clone()
    }
}

impl Drop for UdpLink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests;
