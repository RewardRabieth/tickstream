use std::time::Duration;

use futures_util::StreamExt;
use sqlx::PgPool;
use tokio::time::timeout;
use tokio_tungstenite::{connect_async, tungstenite::Message};

mod binance;
mod candle;
mod db;

use candle::CandleBuilder;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Connect to TimescaleDB (Docker, port 5433)
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:secret@localhost:5433/tickstream".to_string());
    let pool = PgPool::connect(&db_url).await?;
    println!("connected to database");

    let mut builder = CandleBuilder::new();
    let mut backoff = Duration::from_secs(1);

    // Run forever: if the connection ends or fails, wait and connect again
    loop {
        match run_stream(&pool, &mut builder, &mut backoff).await {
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
    builder: &mut CandleBuilder,
    backoff: &mut Duration,
) -> anyhow::Result<()> {
    let url = "wss://stream.binance.com:9443/ws/btcusdt@aggTrade";
    let (mut ws, _response) = connect_async(url).await?;
    println!("connected to {url}");
    *backoff = Duration::from_secs(1); // connected fine, so reset the wait time

    loop {
        // Wait at most 30s for the next message; silence means the connection is dead
        let msg = match timeout(Duration::from_secs(30), ws.next()).await {
            Ok(Some(msg)) => msg?,                 // got a message (or a read error)
            Ok(None) => return Ok(()),             // stream ended
            Err(_) => anyhow::bail!("no message for 30s"),
        };

        match msg {
            Message::Text(text) => match serde_json::from_str::<binance::Aggtrade>(&text) {
                Ok(trade) => {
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
