//! Minimal Source RCON client, as spoken by Factorio's `--rcon-port`/`--rcon-bind`.
//!
//! Packet: `i32 length | i32 id | i32 type | body | 0 0`, little endian, where length counts everything after
//! itself. Factorio answers each command with exactly one response packet, however long, so no end-marker
//! trick is needed (or wanted: an extra empty command would cost another game tick).

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, ToSocketAddrs};

const SERVERDATA_AUTH: i32 = 3;
const SERVERDATA_AUTH_RESPONSE: i32 = 2;
const SERVERDATA_EXECCOMMAND: i32 = 2;
const SERVERDATA_RESPONSE_VALUE: i32 = 0;

/// id + type + two terminating nulls.
const HEADER: usize = 10;

/// Largest response accepted. Replies from the control mod are short acks; anything near this is a bug.
pub const MAX_RESPONSE: usize = 4 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum RconError {
    #[error("RCON authentication failed (wrong password)")]
    Auth,
    #[error("RCON protocol error: {0}")]
    Protocol(String),
    #[error("RCON I/O: {0}")]
    Io(#[from] std::io::Error),
}

pub struct Rcon {
    stream: TcpStream,
    next_id: i32,
}

struct Packet {
    id: i32,
    kind: i32,
    body: Vec<u8>,
}

impl Rcon {
    pub async fn connect(addr: impl ToSocketAddrs, password: &str) -> Result<Self, RconError> {
        let stream = TcpStream::connect(addr).await?;
        stream.set_nodelay(true)?;
        let mut rcon = Rcon { stream, next_id: 1 };
        let id = rcon.send(SERVERDATA_AUTH, password).await?;
        loop {
            // Some servers send an empty RESPONSE_VALUE before the auth response; skip anything else.
            let p = rcon.receive().await?;
            if p.kind == SERVERDATA_AUTH_RESPONSE {
                return match p.id {
                    -1 => Err(RconError::Auth),
                    got if got == id => Ok(rcon),
                    got => Err(RconError::Protocol(format!("auth response for id {got}, expected {id}"))),
                };
            }
        }
    }

    /// Run one console command and return the text the game printed back (`rcon.print`, or the command's own
    /// output). Cancelling this future mid-way leaves the connection out of step: drop the connection then.
    pub async fn command(&mut self, command: &str) -> Result<String, RconError> {
        let id = self.send(SERVERDATA_EXECCOMMAND, command).await?;
        loop {
            let p = self.receive().await?;
            if p.kind == SERVERDATA_RESPONSE_VALUE && p.id == id {
                return Ok(String::from_utf8_lossy(&p.body).into_owned());
            }
            if p.id > id {
                return Err(RconError::Protocol(format!("response for future id {}, waiting for {id}", p.id)));
            }
            // A late reply to an earlier command: ignore.
        }
    }

    async fn send(&mut self, kind: i32, body: &str) -> Result<i32, RconError> {
        let id = self.next_id;
        self.next_id = if id == i32::MAX { 1 } else { id + 1 };
        let length = i32::try_from(body.len() + HEADER)
            .map_err(|_| RconError::Protocol(format!("command of {} bytes is too long", body.len())))?;
        let mut buf = Vec::with_capacity(body.len() + HEADER + 4);
        buf.extend_from_slice(&length.to_le_bytes());
        buf.extend_from_slice(&id.to_le_bytes());
        buf.extend_from_slice(&kind.to_le_bytes());
        buf.extend_from_slice(body.as_bytes());
        buf.extend_from_slice(&[0, 0]);
        self.stream.write_all(&buf).await?;
        Ok(id)
    }

    async fn receive(&mut self) -> Result<Packet, RconError> {
        let length = self.stream.read_i32_le().await?;
        let length = usize::try_from(length)
            .ok()
            .filter(|&l| (HEADER..=MAX_RESPONSE + HEADER).contains(&l))
            .ok_or_else(|| RconError::Protocol(format!("bad packet length {length}")))?;
        let id = self.stream.read_i32_le().await?;
        let kind = self.stream.read_i32_le().await?;
        let mut body = vec![0; length - 8];
        self.stream.read_exact(&mut body).await?;
        // Body is followed by two nulls; Factorio sends them, but tolerate a server that sends only one.
        while body.last() == Some(&0) {
            body.pop();
        }
        Ok(Packet { id, kind, body })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    async fn read_packet(s: &mut TcpStream) -> (i32, i32, String) {
        let len = s.read_i32_le().await.unwrap() as usize;
        let id = s.read_i32_le().await.unwrap();
        let kind = s.read_i32_le().await.unwrap();
        let mut body = vec![0; len - 8];
        s.read_exact(&mut body).await.unwrap();
        body.truncate(len - 10);
        (id, kind, String::from_utf8(body).unwrap())
    }

    async fn write_packet(s: &mut TcpStream, id: i32, kind: i32, body: &str) {
        let mut buf = Vec::new();
        buf.extend_from_slice(&((body.len() + 10) as i32).to_le_bytes());
        buf.extend_from_slice(&id.to_le_bytes());
        buf.extend_from_slice(&kind.to_le_bytes());
        buf.extend_from_slice(body.as_bytes());
        buf.extend_from_slice(&[0, 0]);
        s.write_all(&buf).await.unwrap();
    }

    /// A fake server: checks the password, answers commands by echoing them, after first replaying a stale
    /// reply to a previous id.
    async fn fake_server(password: &'static str) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let (id, kind, body) = read_packet(&mut s).await;
            assert_eq!(kind, SERVERDATA_AUTH);
            write_packet(&mut s, id, SERVERDATA_RESPONSE_VALUE, "").await;
            let ok = body == password;
            write_packet(&mut s, if ok { id } else { -1 }, SERVERDATA_AUTH_RESPONSE, "").await;
            if !ok {
                return;
            }
            loop {
                let (id, kind, body) = read_packet(&mut s).await;
                assert_eq!(kind, SERVERDATA_EXECCOMMAND);
                write_packet(&mut s, id - 1, SERVERDATA_RESPONSE_VALUE, "stale").await;
                write_packet(&mut s, id, SERVERDATA_RESPONSE_VALUE, &format!("echo {body}")).await;
            }
        });
        addr
    }

    #[tokio::test]
    async fn authenticates_and_matches_replies_by_id() {
        let addr = fake_server("pw").await;
        let mut rcon = Rcon::connect(addr, "pw").await.unwrap();
        assert_eq!(rcon.command("/one").await.unwrap(), "echo /one");
        assert_eq!(rcon.command("/two ünïcode").await.unwrap(), "echo /two ünïcode");
    }

    #[tokio::test]
    async fn wrong_password_is_an_auth_error() {
        let addr = fake_server("pw").await;
        assert!(matches!(Rcon::connect(addr, "nope").await, Err(RconError::Auth)));
    }

    #[tokio::test]
    async fn oversized_packet_is_rejected_without_allocating() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            read_packet(&mut s).await;
            s.write_all(&i32::MAX.to_le_bytes()).await.unwrap();
            // Keep the socket open so the client fails on the length, not on EOF.
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        });
        match Rcon::connect(addr, "pw").await {
            Err(RconError::Protocol(m)) => assert!(m.contains("bad packet length"), "{m}"),
            other => panic!("expected a protocol error, got {:?}", other.err()),
        }
    }
}
