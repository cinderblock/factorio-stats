//! A fixed set of read-only SQLite connections shared by request handlers. In WAL mode they all read
//! concurrently while the ingest thread writes.

use std::ops::Deref;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Result, ensure};
use rusqlite::Connection;
use tokio::sync::Semaphore;

pub struct ReadPool {
    idle: Mutex<Vec<Connection>>,
    permits: Arc<Semaphore>,
}

impl ReadPool {
    pub fn open(path: &Path, size: usize) -> Result<Self> {
        ensure!(size > 0, "the read pool needs at least one connection");
        let conns = (0..size).map(|_| crate::db::open_reader(path)).collect::<Result<Vec<_>>>()?;
        Ok(ReadPool { idle: Mutex::new(conns), permits: Arc::new(Semaphore::new(size)) })
    }

    /// Run `f` on an idle connection on the blocking thread pool, waiting for one if all are busy.
    pub async fn read<T, F>(self: &Arc<Self>, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> Result<T> + Send + 'static,
    {
        let permit = self.permits.clone().acquire_owned().await?;
        let pool = self.clone();
        tokio::task::spawn_blocking(move || {
            // Dropped in reverse order: the connection goes back before the permit is released.
            let _permit = permit;
            let conn = Lease { pool: &pool, conn: Some(pool.take()) };
            f(&conn)
        })
        .await?
    }

    fn take(&self) -> Connection {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner).pop().expect("an idle connection for every permit")
    }
}

/// Returns its connection to the pool when dropped, even if the query panicked.
struct Lease<'a> {
    pool: &'a ReadPool,
    conn: Option<Connection>,
}

impl Deref for Lease<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn.as_ref().expect("held until drop")
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            self.pool.idle.lock().unwrap_or_else(PoisonError::into_inner).push(conn);
        }
    }
}
