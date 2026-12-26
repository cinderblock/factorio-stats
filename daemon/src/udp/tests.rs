use super::*;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use tempfile::TempDir;

const WAIT: Duration = Duration::from_millis(20);

/// The game's side of the socket, a daemon's side, and the directory they share.
struct Rig {
    dir: TempDir,
    game: UdpSocket,
    link: UdpLink,
    ing: Ingestor,
}

fn ingestor(dir: &Path, db: &str) -> Ingestor {
    Ingestor::new(crate::db::open_and_migrate(&dir.join(db)).unwrap(), Default::default())
}

fn link(dir: &Path, game: &UdpSocket) -> UdpLink {
    let tailer = Tailer { root: dir.join("out"), delete_consumed: true };
    UdpLink::open(game.local_addr().unwrap().port(), tailer).unwrap()
}

impl Rig {
    fn new() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let game = UdpSocket::bind("127.0.0.1:0").unwrap();
        game.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let (link, ing) = (link(dir.path(), &game), ingestor(dir.path(), "t.db"));
        let mut rig = Rig { dir, game, link, ing };
        rig.link.poll(&mut rig.ing, WAIT).unwrap();
        let hello = rig.hear();
        assert!(hello["hello"].as_str().is_some_and(|h| h.len() == 16) && hello["ack"].is_null(), "{hello}");
        rig
    }

    /// The daemon process is replaced; the database is too if `db` is a new name.
    fn restart(&mut self, db: &str) {
        self.link = link(self.dir.path(), &self.game);
        self.ing = ingestor(self.dir.path(), db);
        self.link.poll(&mut self.ing, WAIT).unwrap();
        assert!(self.hear()["ack"].is_null(), "a greeting");
    }

    /// The daemon's next message.
    fn hear(&self) -> Value {
        let mut buf = [0; 4095];
        let n = self.game.recv(&mut buf).expect("a message from the daemon");
        serde_json::from_slice(&buf[..n]).unwrap()
    }

    /// The last batch confirmed, skipping greetings.
    fn ack(&self) -> u64 {
        loop {
            let message = self.hear();
            if let Some(ack) = message["ack"].as_u64() {
                return ack;
            }
            assert!(message["reset"].is_null(), "{message}");
        }
    }

    fn send(&self, datagram: &str) {
        self.game.send_to(datagram.as_bytes(), self.link.socket.local_addr().unwrap()).unwrap();
    }

    fn poll(&mut self) {
        // Let the receiving thread queue what was sent.
        std::thread::sleep(Duration::from_millis(50));
        self.link.poll(&mut self.ing, WAIT).unwrap();
    }

    fn rockets(&mut self) -> u64 {
        self.ing.state("w").unwrap().rockets_launched
    }

    fn events(&self) -> i64 {
        self.ing.connection().query_row("SELECT count(*) FROM events", [], |r| r.get(0)).unwrap()
    }

    fn file(&self, name: &str) -> PathBuf {
        fs::create_dir_all(self.dir.path().join("out/w")).unwrap();
        self.dir.path().join("out/w").join(name)
    }
}

fn header(stream: &str, seq: u64, from: u64, part: u32, parts: u32) -> String {
    format!(
        r#"{{"type":"packet","tick":{seq},"world":"w","stream":"{stream}","seq":{seq},"from":{from},"part":{part},"parts":{parts}}}"#
    ) + "\n"
}

/// A batch with one event and one heartbeat, so a batch applied twice shows in the event count.
fn records(n: u64) -> String {
    format!(
        "{{\"type\":\"rocket_launched\",\"tick\":{n}}}\n{{\"type\":\"heartbeat\",\"tick\":{n},\"ticks_played\":{n},\"speed\":1,\"paused\":false,\"players_online\":0,\"rockets_launched\":{n}}}\n"
    )
}

fn batch(stream: &str, seq: u64, from: u64) -> String {
    header(stream, seq, from, 1, 1) + &records(seq)
}

#[test]
fn stores_and_confirms() {
    let mut rig = Rig::new();
    rig.send(&batch("a", 1, 1));
    rig.send(&batch("a", 2, 1));
    rig.poll();
    assert_eq!((rig.ack(), rig.rockets(), rig.events()), (2, 2, 2));
}

#[test]
fn lost_repeated_and_reordered_batches() {
    let mut rig = Rig::new();
    rig.send(&batch("a", 1, 1));
    rig.poll();
    assert_eq!(rig.ack(), 1);
    // 2 is lost; 3 and 4 wait for it and are not confirmed.
    rig.send(&batch("a", 4, 2));
    rig.send(&batch("a", 3, 2));
    rig.poll();
    assert_eq!((rig.ack(), rig.events()), (1, 1));
    rig.send(&batch("a", 2, 2));
    rig.poll();
    assert_eq!((rig.ack(), rig.events(), rig.rockets()), (4, 4, 4));
    // That confirmation is lost, so everything comes again: answered, not stored.
    for seq in 2..=4 {
        rig.send(&batch("a", seq, 2));
    }
    rig.poll();
    assert_eq!((rig.ack(), rig.events()), (4, 4));
}

#[test]
fn large_batches_arrive_in_parts() {
    let mut rig = Rig::new();
    let text = records(1);
    // Not at a line end, and out of order.
    let (one, two) = text.split_at(30);
    rig.send(&(header("a", 1, 1, 2, 2) + two));
    rig.poll();
    assert_eq!(rig.events(), 0);
    rig.send(&(header("a", 1, 1, 1, 2) + one));
    rig.poll();
    assert_eq!((rig.ack(), rig.events(), rig.rockets()), (1, 1, 1));
}

#[test]
fn a_restarted_daemon_continues_the_stream() {
    let mut rig = Rig::new();
    rig.send(&batch("a", 1, 1));
    rig.poll();
    assert_eq!(rig.ack(), 1);
    rig.restart("t.db");
    rig.send(&batch("a", 1, 1));
    rig.send(&batch("a", 2, 1));
    rig.poll();
    assert_eq!((rig.ack(), rig.events()), (2, 2), "1 was stored before the restart");
}

#[test]
fn a_new_database_asks_for_a_new_stream() {
    let mut rig = Rig::new();
    rig.send(&batch("a", 1, 1));
    rig.poll();
    assert_eq!(rig.ack(), 1);
    rig.restart("other.db");
    rig.send(&batch("a", 2, 2));
    rig.poll();
    let message = rig.hear();
    assert_eq!(message["reset"], "a");
    assert_eq!(rig.events(), 0);
    let stream = message["hello"].as_str().unwrap();
    rig.send(&batch(stream, 1, 1));
    rig.poll();
    assert_eq!((rig.ack(), rig.events()), (1, 1));
}

#[test]
fn files_written_when_the_stream_broke_off_are_not_applied_twice() {
    let mut rig = Rig::new();
    rig.send(&batch("a", 1, 1));
    rig.send(&batch("a", 2, 1));
    rig.poll();
    assert_eq!(rig.ack(), 2);
    // The game never got that confirmation. It writes both, and one never sent, then plain records.
    let handover = batch("a", 1, 1) + &batch("a", 2, 1) + &batch("a", 3, 1);
    fs::write(rig.file("000000000300-0000.jsonl"), handover + "{\"type\":\"packets_end\",\"tick\":300}\n").unwrap();
    fs::write(rig.file("000000000301-0001.jsonl"), records(301)).unwrap();
    rig.poll();
    assert_eq!((rig.events(), rig.rockets()), (4, 301));
}

#[test]
fn files_are_read_before_the_stream_that_follows_them() {
    let mut rig = Rig::new();
    fs::write(rig.file("000000000001-0001.jsonl"), records(1)).unwrap();
    rig.send(&(header("a", 1, 1, 1, 1) + &records(2)));
    std::thread::sleep(Duration::from_millis(50));
    // Too soon for the regular look at the files.
    rig.link.poll(&mut rig.ing, Duration::from_secs(60)).unwrap();
    assert_eq!((rig.events(), rig.rockets()), (2, 2));
}

#[test]
fn warns_when_only_files_grow() {
    let mut rig = Rig::new();
    rig.link.unanswered = Some((Instant::now() - UNANSWERED, UNANSWERED_GREETINGS));
    assert_eq!(rig.link.warning(), None);
    fs::write(rig.file("000000000001-0001.jsonl"), records(1)).unwrap();
    rig.poll();
    assert!(rig.link.warning().unwrap().contains("--enable-lua-udp"));
    rig.send(&batch("a", 1, 1));
    rig.poll();
    assert_eq!(rig.link.warning(), None);
}

#[test]
fn junk_is_ignored() {
    let mut rig = Rig::new();
    for junk in ["", "hi", "{}\n{}\n", &records(1), &header("a", 0, 1, 1, 1), &header("a", 1, 1, 2, 1)] {
        rig.send(junk);
    }
    rig.poll();
    rig.send(&batch("a", 1, 1));
    rig.poll();
    assert_eq!((rig.ack(), rig.events()), (1, 1));
}
