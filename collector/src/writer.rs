//! The writer task: receives finished candles over a channel and saves them in batches.
//!
//! Why: the WebSocket readers must never wait for the database. If they did, a slow insert
//! would stop us reading, the exchange's buffer would fill up, and it would disconnect us.
//! With a channel, readers just drop candles in a queue and go back to reading.

use std::time::{Duration, Instant};

use sqlx::PgPool;
use tokio::sync::mpsc;

use crate::db::{self, CandleRow, LargeTrade};

/// Everything the readers can send to the writer. An enum with data in each variant:
/// one channel, two kinds of things, and `match` tells them apart.
pub enum Record {
    Candle(CandleRow),
    LargeTrade(LargeTrade),
}

/// Room for this many candles waiting to be saved. If it ever fills up, `send().await`
/// makes the readers wait (= backpressure) instead of using unlimited memory.
const QUEUE: usize = 50_000;

/// Save at least once a second, or sooner when this many candles are waiting.
const BATCH: usize = 5_000;

/// Handle used by the readers. Cheap to clone: every clone talks to the same writer.
pub type Writer = mpsc::Sender<Record>;

/// Start the writer in the background and return the handle to send candles to it.
pub fn start(pool: PgPool) -> Writer {
    let (tx, rx) = mpsc::channel(QUEUE);
    tokio::spawn(run(pool, rx));
    tx
}

async fn run(pool: PgPool, mut rx: mpsc::Receiver<Record>) {
    let mut batch: Vec<CandleRow> = Vec::with_capacity(BATCH);
    let mut large: Vec<LargeTrade> = Vec::new();
    let mut timer = tokio::time::interval(Duration::from_secs(1));
    let (mut saved, mut queries, mut since) = (0u64, 0u64, Instant::now());

    loop {
        tokio::select! {
            row = rx.recv() => match row {
                Some(Record::LargeTrade(t)) => {
                    large.push(t);
                    continue; // rare: saved together with the next batch of candles
                }
                Some(Record::Candle(row)) => {
                    batch.push(row);
                    if batch.len() < BATCH {
                        continue; // keep collecting until the batch is full or the timer ticks
                    }
                }
                None if batch.is_empty() && large.is_empty() => return, // every sender is gone: we're done
                None => {}
            },
            _ = timer.tick() => {}
        }

        if !batch.is_empty() {
            // take() leaves an empty Vec behind, so we can keep filling `batch` meanwhile
            let rows = std::mem::take(&mut batch);
            match db::save_candles(&pool, &rows).await {
                Ok(n) => {
                    saved += n;
                    queries += 1;
                }
                Err(e) => eprintln!("[writer] could not save {} candles: {e}", rows.len()),
            }
        }

        if !large.is_empty() {
            let rows = std::mem::take(&mut large);
            if let Err(e) = db::save_large_trades(&pool, &rows).await {
                eprintln!("[writer] could not save {} large trades: {e}", rows.len());
            }
        }

        if since.elapsed() >= Duration::from_secs(60) {
            println!(
                "[writer] last minute: saved {saved} candles in {queries} batches, {} waiting",
                rx.len()
            );
            (saved, queries, since) = (0, 0, Instant::now());
        }
    }
}
