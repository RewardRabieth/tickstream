use std::collections::HashMap;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use sqlx::PgPool;
use tokio::time::timeout;
use tokio_tungstenite::{connect_async, tungstenite::Message};

mod backfill;
mod binance;
mod bybit;
mod candle;
mod db;
mod exchange;
mod gaps;
mod history;
mod okx;

use binance::Binance;
use bybit::Bybit;
use candle::CandleBuilder;
use exchange::Exchange;
use okx::Okx;

/// The pairs to collect on every exchange. Add or remove symbols here.
const SYMBOLS: &[&str] = &["BTCUSDT", "ETHUSDT", "SOLUSDT", "BNBUSDT", "XRPUSDT"];

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Connect to TimescaleDB (Docker, port 5433)
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:secret@localhost:5433/tickstream".to_string());
    let pool = PgPool::connect(&db_url).await?;
    println!("connected to database");

    // Create the table / hypertable / 1-minute view if this is a fresh database
    db::init(&pool).await?;

    // One HTTP client for all REST calls (it reuses connections, like the PgPool)
    let http = reqwest::Client::new();

    // Commands: `cargo run -- gaps` / `cargo run -- repair` do one job and stop.
    // No command → collect forever.
    match std::env::args().nth(1).as_deref() {
        Some("gaps") => return gaps::report(&pool, 24).await,
        Some("repair") => return gaps::repair(&pool, &http, 24).await,
        Some("history") => {
            // `cargo run -- history 30` → 30 days of 1-minute candles (default 7)
            let days = std::env::args().nth(2).and_then(|d| d.parse().ok()).unwrap_or(7);
            return history::sync(&pool, &http, SYMBOLS, days).await;
        }
        Some(other) => anyhow::bail!("unknown command '{other}' (use: gaps, repair, history, or nothing)"),
        None => {}
    }

    // Each exchange runs as its own task, at the same time.
    // .clone() on PgPool / reqwest::Client is cheap: it's a new handle to the same pool.
    // In the background: keep 7 days of 1-minute history up to date (for 5m/15m/1h charts)
    tokio::spawn(history::sync_forever(pool.clone(), http.clone(), SYMBOLS, 7));

    let binance = tokio::spawn(collect(Binance, pool.clone(), http.clone()));
    let bybit = tokio::spawn(collect(Bybit, pool.clone(), http.clone()));
    let okx = tokio::spawn(collect(Okx, pool.clone(), http.clone()));

    // collect() never returns, so this waits forever (until ctrl-c)
    let _ = tokio::join!(binance, bybit, okx);
    Ok(())
}

/// Collect candles from one exchange forever, reconnecting when needed.
/// `E: Exchange` means "works for ANY type that implements the Exchange trait".
async fn collect<E: Exchange>(exchange: E, pool: PgPool, http: reqwest::Client) {
    let name = exchange.name();
    // One candle builder per symbol. Kept outside the connection so they survive reconnects.
    let mut builders: HashMap<String, CandleBuilder> = HashMap::new();
    let mut backoff = Duration::from_secs(1);

    loop {
        match run_stream(&exchange, &pool, &http, &mut builders, &mut backoff).await {
            Ok(()) => println!("[{name}] connection closed by server"),
            Err(e) => eprintln!("[{name}] connection error: {e}"),
        }
        println!("[{name}] reconnecting in {}s ...", backoff.as_secs());
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}

/// Connect once and read messages until the connection ends or fails.
async fn run_stream<E: Exchange>(
    exchange: &E,
    pool: &PgPool,
    http: &reqwest::Client,
    builders: &mut HashMap<String, CandleBuilder>,
    backoff: &mut Duration,
) -> anyhow::Result<()> {
    let name = exchange.name();
    let url = exchange.ws_url(SYMBOLS);
    let (mut ws, _response) = connect_async(url.as_str()).await?;

    // Some exchanges (Bybit) need us to say which symbols we want
    for m in exchange.subscribe_messages(SYMBOLS) {
        ws.send(Message::Text(m.into())).await?;
    }
    println!(
        "[{name}] connected, {} symbols: {}",
        SYMBOLS.len(),
        SYMBOLS.join(", ")
    );
    *backoff = Duration::from_secs(1); // connected fine, so reset the wait time

    // Fill the hole since our last saved candle with REAL data (only where the exchange offers it).
    // Live trades wait in the connection's buffer meanwhile, so nothing is lost.
    if exchange.has_1s_history() {
        for symbol in SYMBOLS {
            match backfill::backfill_symbol(http, pool, symbol).await {
                Ok(n) => println!("[{name}] backfilled {n} candles for {symbol}"),
                Err(e) => eprintln!("[{name}] backfill failed for {symbol}: {e}"),
            }
        }
    }

    let mut ping_timer = tokio::time::interval(Duration::from_secs(20));

    loop {
        // select! = wait for whichever happens FIRST: the ping timer, or the next message
        tokio::select! {
            _ = ping_timer.tick() => {
                if let Some(ping) = exchange.ping_message() {
                    ws.send(Message::Text(ping.into())).await?;
                }
            }

            next = timeout(Duration::from_secs(30), ws.next()) => {
                // Wait at most 30s for the next message; silence means the connection is dead
                let msg = match next {
                    Ok(Some(msg)) => msg?,     // got a message (or a read error)
                    Ok(None) => return Ok(()), // stream ended
                    Err(_) => anyhow::bail!("no message for 30s"),
                };

                match msg {
                    Message::Text(text) => match exchange.parse(&text) {
                        Ok(trades) => {
                            for trade in trades {
                                // Find this symbol's builder, or create one the first time we see the symbol
                                let builder = builders
                                    .entry(trade.symbol.clone())
                                    .or_insert_with(CandleBuilder::new);

                                for c in builder.push(&trade) {
                                    match db::save_candle(pool, name, &trade.symbol, &c).await {
                                        Ok(()) => println!(
                                            "[{name}] saved {} second={} C={} V={} trades={}",
                                            trade.symbol,
                                            c.second,
                                            c.close.normalize(),
                                            c.volume.normalize(),
                                            c.trades
                                        ),
                                        Err(e) => eprintln!("[{name}] could not save candle: {e}"),
                                    }
                                }
                            }
                        }
                        Err(e) => eprintln!("[{name}] could not parse: {e}"),
                    },
                    Message::Close(frame) => {
                        println!("[{name}] server closed connection: {frame:?}");
                        return Ok(());
                    }
                    _ => {}
                }
            }
        }
    }
}
