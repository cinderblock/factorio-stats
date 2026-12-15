//! Follows a mod's output: `<root>/<world>/<session>-<index>.jsonl`, where root is the game's
//! `script-output/<mod>` (`factorio-stats` or `factorio-control`, which share this layout). Files only ever grow,
//! and only the newest file of a world is still being written, so older files can be deleted once fully read.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use tracing::{debug, info, warn};

/// Read at most this much per batch, so a large backlog becomes several bounded transactions.
const MAX_BATCH_BYTES: u64 = 4 * 1024 * 1024;

/// A file modified this recently means the game is writing to it now.
const LIVE_WINDOW: Duration = Duration::from_secs(30);

/// Where a batch of records came from.
pub struct Source<'a> {
    /// File path relative to the output root, as stored in the sink's `files` table.
    pub path: &'a str,
    /// Offset to store once the batch is applied.
    pub offset: u64,
    /// Whether the file was written to recently, i.e. the game is running.
    pub live: bool,
    /// When the file was last written.
    pub modified: SystemTime,
}

/// Where records go. Each sink keeps its own read offsets, stored atomically with what it applies.
pub trait Sink {
    type Record;

    /// Parse one line. `Ok(None)` for record types this sink doesn't use.
    fn parse(line: &str) -> Result<Option<Self::Record>>;

    /// Stored read offset for a file (0 if unknown).
    fn offset(&self, path: &str) -> Result<u64>;

    /// Drop the stored offset of a deleted file.
    fn forget_file(&self, path: &str) -> Result<()>;

    /// Apply a batch from one world, storing `source.offset` with it. Returns whether anything visible changed.
    fn apply(&mut self, world: &str, records: &[Self::Record], source: Source) -> Result<bool>;
}

#[derive(Debug, Clone)]
pub struct OutputFile {
    pub world: String,
    pub path: PathBuf,
    /// Path relative to the root with `/` separators; the key in the `files` table.
    pub rel: String,
    pub len: u64,
    pub modified: SystemTime,
}

/// Every output file, grouped by world, oldest first. Order is by modification time, then name: after a
/// rollback the new session's files have lower tick-based names than the abandoned ones but are written
/// later, and within a session a file is never written again once the next one starts.
pub fn scan(root: &Path) -> Result<Vec<Vec<OutputFile>>> {
    let mut worlds = Vec::new();
    let entries = match fs::read_dir(root) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(worlds),
        Err(e) => return Err(e).with_context(|| format!("reading {}", root.display())),
    };
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let world = entry.file_name().to_string_lossy().into_owned();
        let mut files = Vec::new();
        for file in fs::read_dir(entry.path())? {
            let file = file?;
            let name = file.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".jsonl") {
                continue;
            }
            let meta = file.metadata()?;
            files.push(OutputFile {
                rel: format!("{world}/{name}"),
                world: world.clone(),
                path: file.path(),
                len: meta.len(),
                modified: meta.modified()?,
            });
        }
        files.sort_by(|a, b| a.modified.cmp(&b.modified).then_with(|| a.rel.cmp(&b.rel)));
        if !files.is_empty() {
            worlds.push(files);
        }
    }
    worlds.sort_by(|a, b| a[0].world.cmp(&b[0].world));
    Ok(worlds)
}

/// Complete lines from `offset`, up to `max` bytes. Returns the lines and the offset after the last one.
/// A trailing partial line (the game is mid-write) is left for next time.
pub fn read_lines(path: &Path, offset: u64, max: u64) -> Result<(Vec<String>, u64)> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = Vec::new();
    file.take(max).read_to_end(&mut buf)?;
    let Some(end) = buf.iter().rposition(|&b| b == b'\n') else {
        if buf.len() as u64 >= max {
            // One line longer than a whole batch; never produced by the mod. Skip it rather than stall.
            warn!(path = %path.display(), offset, "line longer than {max} bytes skipped");
            return Ok((Vec::new(), offset + buf.len() as u64));
        }
        return Ok((Vec::new(), offset));
    };
    let lines =
        String::from_utf8_lossy(&buf[..end]).lines().filter(|l| !l.trim().is_empty()).map(str::to_owned).collect();
    Ok((lines, offset + end as u64 + 1))
}

pub struct Tailer {
    pub root: PathBuf,
    pub delete_consumed: bool,
}

impl Tailer {
    /// Read and apply everything new. Returns the worlds that changed.
    pub fn poll<S: Sink>(&self, sink: &mut S) -> Result<Vec<String>> {
        let mut changed = Vec::new();
        let now = SystemTime::now();
        for files in scan(&self.root)? {
            let world = files[0].world.clone();
            let mut world_changed = false;
            let last = files.len() - 1;
            for (i, file) in files.iter().enumerate() {
                let live = now.duration_since(file.modified).map_or(true, |age| age < LIVE_WINDOW);
                let mut offset = sink.offset(&file.rel)?;
                if offset > file.len {
                    warn!(file = %file.rel, offset, len = file.len, "file shrank; reading it again from the start");
                    offset = 0;
                }
                while offset < file.len {
                    let (lines, next) = read_lines(&file.path, offset, MAX_BATCH_BYTES)?;
                    if next == offset {
                        break;
                    }
                    let records = parse_lines::<S>(&file.rel, &lines);
                    let source = Source { path: &file.rel, offset: next, live, modified: file.modified };
                    world_changed |= sink.apply(&world, &records, source)?;
                    debug!(file = %file.rel, records = records.len(), offset = next, "applied");
                    offset = next;
                }
                if self.delete_consumed && i < last && offset >= file.len {
                    match fs::remove_file(&file.path) {
                        Ok(()) => {
                            sink.forget_file(&file.rel)?;
                            info!(file = %file.rel, "deleted consumed output file");
                        }
                        Err(e) => warn!(file = %file.rel, error = %e, "could not delete consumed output file"),
                    }
                }
            }
            if world_changed {
                changed.push(world);
            }
        }
        Ok(changed)
    }
}

fn parse_lines<S: Sink>(file: &str, lines: &[String]) -> Vec<S::Record> {
    lines
        .iter()
        .filter_map(|line| match S::parse(line) {
            Ok(r) => r,
            Err(e) => {
                warn!(file, error = %e, line = %line.chars().take(200).collect::<String>(), "skipping unparseable record");
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::Ingestor;
    use std::io::Write;

    fn append(path: &Path, data: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::OpenOptions::new().create(true).append(true).open(path).unwrap().write_all(data.as_bytes()).unwrap();
    }

    #[test]
    fn partial_lines_wait_for_their_newline() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.jsonl");
        append(&p, "{\"a\":1}\n{\"b\":");
        let (lines, next) = read_lines(&p, 0, 1 << 20).unwrap();
        assert_eq!(lines, ["{\"a\":1}"]);
        assert_eq!(next, 8);
        let (lines, again) = read_lines(&p, next, 1 << 20).unwrap();
        assert!(lines.is_empty());
        assert_eq!(again, next);
        append(&p, "2}\n");
        let (lines, _) = read_lines(&p, next, 1 << 20).unwrap();
        assert_eq!(lines, ["{\"b\":2}"]);
    }

    #[test]
    fn batches_are_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.jsonl");
        append(&p, "aaaa\nbbbb\ncccc\n");
        let (lines, next) = read_lines(&p, 0, 12).unwrap();
        assert_eq!(lines, ["aaaa", "bbbb"]);
        assert_eq!(next, 10);
    }

    #[test]
    fn scan_orders_by_modification_then_name() {
        let dir = tempfile::tempdir().unwrap();
        let w = dir.path().join("world");
        append(&w.join("000000000500-0001.jsonl"), "x\n");
        std::thread::sleep(Duration::from_millis(50));
        // A rollback: lower name, written later.
        append(&w.join("000000000100-0001.jsonl"), "y\n");
        append(&w.join("notes.txt"), "ignored\n");
        let worlds = scan(dir.path()).unwrap();
        let names: Vec<&str> = worlds[0].iter().map(|f| f.rel.as_str()).collect();
        assert_eq!(names, ["world/000000000500-0001.jsonl", "world/000000000100-0001.jsonl"]);
    }

    #[test]
    fn missing_root_is_empty() {
        assert!(scan(Path::new("definitely/not/here")).unwrap().is_empty());
    }

    fn session_line(tick: u64) -> String {
        format!(
            "{{\"type\":\"session\",\"world\":\"w\",\"ticks_played\":{tick},\"game_version\":\"2.1.24\",\"mod_version\":\"2.0.0\",\"seed\":1,\"multiplayer\":true,\"interval\":3600,\"speed\":1,\"tick\":{tick}}}\n"
        )
    }

    #[test]
    fn poll_applies_resumes_and_deletes_consumed_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("out");
        let conn = crate::db::open_and_migrate(&dir.path().join("t.db")).unwrap();
        let mut ing = Ingestor::new(conn, Default::default());
        let tailer = Tailer { root: root.clone(), delete_consumed: true };

        let first = root.join("w/000000000000-0001.jsonl");
        append(&first, &session_line(0));
        append(&first, "garbage that is skipped\n");
        assert_eq!(tailer.poll(&mut ing).unwrap(), ["w"]);
        assert_eq!(tailer.poll(&mut ing).unwrap(), Vec::<String>::new(), "nothing new");
        assert!(first.exists(), "the newest file is still being written");

        std::thread::sleep(Duration::from_millis(50));
        let second = root.join("w/000000000000-0002.jsonl");
        append(
            &second,
            "{\"type\":\"heartbeat\",\"tick\":60,\"ticks_played\":60,\"speed\":1,\"paused\":false,\"players_online\":2,\"rockets_launched\":0}\n",
        );
        assert_eq!(tailer.poll(&mut ing).unwrap(), ["w"]);
        assert!(!first.exists(), "fully read and superseded");
        assert!(second.exists());
        assert_eq!(ing.state("w").unwrap().players_online, 2);
        assert_eq!(ing.offset("w/000000000000-0001.jsonl").unwrap(), 0, "forgotten after deletion");
    }
}
