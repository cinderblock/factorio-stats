//! A minimal client for Source RCON, the protocol behind Factorio's `--rcon-bind`: authenticate, run a
//! command, read its reply. The daemon only uses it to talk to a server it started itself, on localhost.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};

const AUTH: i32 = 3;
const AUTH_RESPONSE: i32 = 2;
const EXEC: i32 = 2;
const RESPONSE: i32 = 0;
/// Largest packet accepted. Factorio's replies are far smaller.
const MAX_PACKET: usize = 1 << 20;

pub struct Rcon {
    stream: TcpStream,
    next_id: i32,
}

impl Rcon {
    /// Connect and authenticate. `timeout` bounds the connection attempt; replies may take up to 30 s.
    pub fn connect(addr: SocketAddr, password: &str, timeout: Duration) -> Result<Rcon> {
        let stream = TcpStream::connect_timeout(&addr, timeout)?;
        stream.set_read_timeout(Some(Duration::from_secs(30)))?;
        stream.set_write_timeout(Some(Duration::from_secs(30)))?;
        let mut rcon = Rcon { stream, next_id: 1 };
        let id = rcon.send(AUTH, password)?;
        loop {
            // Some servers send an empty response before the auth result.
            let (reply_id, kind, _) = rcon.read().context("reading the RCON authentication reply")?;
            if kind == AUTH_RESPONSE {
                ensure!(reply_id == id, "RCON authentication failed");
                return Ok(rcon);
            }
        }
    }

    /// Run a console command and return its output.
    pub fn exec(&mut self, command: &str) -> Result<String> {
        let id = self.send(EXEC, command)?;
        loop {
            let (reply_id, kind, body) = self.read().with_context(|| format!("reading the reply to {command}"))?;
            if reply_id == id && kind == RESPONSE {
                return Ok(body);
            }
        }
    }

    fn send(&mut self, kind: i32, body: &str) -> Result<i32> {
        let id = self.next_id;
        self.next_id += 1;
        let len = i32::try_from(4 + 4 + body.len() + 2).context("RCON command too long")?;
        let mut packet = Vec::with_capacity(4 + len as usize);
        packet.extend_from_slice(&len.to_le_bytes());
        packet.extend_from_slice(&id.to_le_bytes());
        packet.extend_from_slice(&kind.to_le_bytes());
        packet.extend_from_slice(body.as_bytes());
        packet.extend_from_slice(&[0, 0]);
        self.stream.write_all(&packet)?;
        Ok(id)
    }

    fn read(&mut self) -> Result<(i32, i32, String)> {
        let mut len = [0; 4];
        self.stream.read_exact(&mut len)?;
        let len = i32::from_le_bytes(len);
        let Ok(len) = usize::try_from(len) else { bail!("bad RCON packet length {len}") };
        if !(10..=MAX_PACKET).contains(&len) {
            bail!("bad RCON packet length {len}");
        }
        let mut buf = vec![0; len];
        self.stream.read_exact(&mut buf)?;
        let id = i32::from_le_bytes(buf[0..4].try_into().expect("4 bytes"));
        let kind = i32::from_le_bytes(buf[4..8].try_into().expect("4 bytes"));
        let body = String::from_utf8_lossy(&buf[8..len - 2]).into_owned();
        Ok((id, kind, body))
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    /// A server that accepts `secret`, answers every command with "ran <command>", and closes after `/quit`.
    fn fake_server() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut s = stream.unwrap();
                fn reply(s: &mut TcpStream, id: i32, kind: i32, body: &str) {
                    let len = (10 + body.len()) as i32;
                    let mut p = len.to_le_bytes().to_vec();
                    p.extend(id.to_le_bytes());
                    p.extend(kind.to_le_bytes());
                    p.extend(body.as_bytes());
                    p.extend([0, 0]);
                    s.write_all(&p).unwrap();
                }
                loop {
                    let mut len = [0; 4];
                    if s.read_exact(&mut len).is_err() {
                        break;
                    }
                    let mut buf = vec![0; i32::from_le_bytes(len) as usize];
                    s.read_exact(&mut buf).unwrap();
                    let id = i32::from_le_bytes(buf[0..4].try_into().unwrap());
                    let kind = i32::from_le_bytes(buf[4..8].try_into().unwrap());
                    let body = String::from_utf8_lossy(&buf[8..buf.len() - 2]).into_owned();
                    if kind == AUTH {
                        reply(&mut s, id, RESPONSE, "");
                        reply(&mut s, if body == "secret" { id } else { -1 }, AUTH_RESPONSE, "");
                    } else {
                        reply(&mut s, id, RESPONSE, &format!("ran {body}"));
                    }
                }
            }
        });
        addr
    }

    #[test]
    fn authenticates_and_runs_commands() {
        let addr = fake_server();
        let mut rcon = Rcon::connect(addr, "secret", Duration::from_secs(5)).unwrap();
        assert_eq!(rcon.exec("/factorio-stats stdout").unwrap(), "ran /factorio-stats stdout");
        assert_eq!(rcon.exec("/version").unwrap(), "ran /version");
    }

    #[test]
    fn rejects_a_wrong_password() {
        let addr = fake_server();
        let err = Rcon::connect(addr, "guess", Duration::from_secs(5)).err().unwrap();
        assert!(err.to_string().contains("authentication failed"), "{err:#}");
    }
}
