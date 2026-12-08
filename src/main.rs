use std::collections::HashMap;
use std::time::Duration;

use futures_util::StreamExt;
use sqlx::PgPool;
use tokio::time::timeout;
use tokio_tungstenite::{connect_async, tungstenite::Message};

mod backfill;
mod binance;
mod candle;
mod db;

use candle::CandleBuilder;

/// The pairs to collect. Add or remove symbols here.
const SYMBOLS: &[&str] = &["btcusdt", "ethusdt", "solusdt", "bnbusdt", "xrpusdt"];

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Connect to TimescaleDB (Docker, port 5433)
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:secret@localhost:5433/tickstream".to_string());
    let pool = PgPool::connect(&db_url).await?;
    println!("connected to database");

    // One candle builder per symbol ("BTCUSDT" → its builder, "ETHUSDT" → its builder, ...)
    // Kept outside the connection so they survive reconnects.
    // One HTTP client for all REST calls (it reuses connections, like the PgPool)
    let http = reqwest::Client::new();

    let mut builders: HashMap<String, CandleBuilder> = HashMap::new();
    let mut backoff = Duration::from_secs(1);

    // Run forever: if the connection ends or fails, wait and connect again
    loop {
        match run_stream(&pool, &http, &mut builders, &mut backoff).await {
            Ok(()) => println!("connection closed by server"),
            Err(e) => eprintln!("connection error: {e}"),
        }
        println!("reconnecting in {}s ...", backoff.as_secs());
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

/// Connect once and read messages until the connection ends or fails.
async fn run_stream(
    pool: &PgPool,
    http: &reqwest::Client,
    builders: &mut HashMap<String, CandleBuilder>,
    backoff: &mut Duration,
) -> anyhow::Result<()> {
    let url = binance::combined_url(SYMBOLS);
    let (mut ws, _response) = connect_async(url.as_str()).await?;
    println!(
        "connected to {} symbols: {}",
        SYMBOLS.len(),
        SYMBOLS.join(", ")
    );
    *backoff = Duration::from_secs(1); // connected fine, so reset the wait time

    // Fill the hole since our last saved candle with REAL data from the REST API.
    // Live trades wait in the connection's buffer meanwhile, so nothing is lost.
    for s in SYMBOLS {
        let symbol = s.to_uppercase();
        match backfill::backfill_symbol(http, pool, &symbol).await {
            Ok(n) => println!("backfilled {n} candles for {symbol}"),
            Err(e) => eprintln!("backfill failed for {symbol}: {e}"),
        }
    }

    loop {
        // Wait at most 30s for the next message; silence means the connection is dead
        let msg = match timeout(Duration::from_secs(30), ws.next()).await {
            Ok(Some(msg)) => msg?,     // got a message (or a read error)
            Ok(None) => return Ok(()), // stream ended
            Err(_) => anyhow::bail!("no message for 30s"),
        };

        match msg {
            Message::Text(text) => match serde_json::from_str::<binance::StreamMessage>(&text) {
                Ok(msg) => {
                    let trade = msg.data;
                    // Find this symbol's builder, or create one the first time we see the symbol
                    let builder = builders
                        .entry(trade.symbol.clone())
                        .or_insert_with(CandleBuilder::new);

                    for c in builder.push(&trade) {
                        match db::save_candle(pool, "binance", &trade.symbol, &c).await {
                            Ok(()) => println!(
                                "saved {} second={} C={} V={} trades={}",
                                trade.symbol,
                                c.second,
                                c.close.normalize(),
                                c.volume.normalize(),
                                c.trades
                            ),
                            Err(e) => eprintln!("could not save candle: {e}"),
                        }
                    }
                }
                Err(e) => eprintln!("could not parse: {e}"),
            },
            Message::Close(frame) => {
                println!("server closed connection: {frame:?}");
                return Ok(());
            }
            _ => {}
        }
    }
}
