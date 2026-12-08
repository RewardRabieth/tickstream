use std::collections::HashMap;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use sqlx::PgPool;
use tokio_tungstenite::{connect_async, tungstenite::Message};

mod backfill;
mod binance;
mod bybit;
mod candle;
mod db;
mod exchange;
mod gaps;
mod history;
mod markets;
mod okx;
mod writer;

use binance::Binance;
use bybit::Bybit;
use candle::CandleBuilder;
use exchange::Exchange;
use okx::Okx;
use writer::{Record, Writer};

/// A single trade worth at least this many USDT is saved as a "large trade".
/// Change with TICKSTREAM_LARGE_USD.
const LARGE_TRADE_USD: i64 = 50_000;

/// No message at all for this long = the connection is dead, reconnect.
const SILENCE_LIMIT: Duration = Duration::from_secs(30);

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

    let command = std::env::args().nth(1);

    // These two don't need the pair list
    match command.as_deref() {
        Some("gaps") => return gaps::report(&pool, 24).await,
        Some("repair") => return gaps::repair(&pool, &http, 24).await,
        _ => {}
    }

    // Which pairs? Ask the exchanges (TICKSTREAM_PAIRS = how many, default 20)
    let symbols = choose_symbols(&pool, &http).await?;
    println!("[markets] {} pairs: {}", symbols.len(), symbols.join(", "));

    match command.as_deref() {
        // `cargo run -- markets` → just show the list and stop
        Some("markets") => return Ok(()),
        Some("history") => {
            // `cargo run -- history 30` → 30 days of 1-minute candles (default 7)
            let days = std::env::args()
                .nth(2)
                .and_then(|d| d.parse().ok())
                .unwrap_or(7);
            return history::sync(&pool, &http, symbols, days).await;
        }
        Some(other) => {
            anyhow::bail!(
                "unknown command '{other}' (use: gaps, repair, markets, history, or nothing)"
            )
        }
        None => {}
    }

    // Each exchange runs as its own task, at the same time.
    // .clone() on PgPool / reqwest::Client is cheap: it's a new handle to the same pool.
    // In the background: keep 7 days of 1-minute history up to date (for 5m/15m/1h charts)
    tokio::spawn(history::sync_forever(
        pool.clone(),
        http.clone(),
        symbols,
        7,
    ));

    // One writer task saves the candles of all exchanges in batches
    let writer = writer::start(pool.clone());

    let binance = tokio::spawn(collect(
        Binance,
        pool.clone(),
        http.clone(),
        writer.clone(),
        symbols,
    ));
    let bybit = tokio::spawn(collect(
        Bybit,
        pool.clone(),
        http.clone(),
        writer.clone(),
        symbols,
    ));
    let okx = tokio::spawn(collect(
        Okx,
        pool.clone(),
        http.clone(),
        writer.clone(),
        symbols,
    ));

    // collect() never returns, so this waits forever (until ctrl-c)
    let _ = tokio::join!(binance, bybit, okx);
    Ok(())
}

/// Collect candles from one exchange forever, reconnecting when needed.
/// `E: Exchange` means "works for ANY type that implements the Exchange trait".
async fn collect<E: Exchange>(
    exchange: E,
    pool: PgPool,
    http: reqwest::Client,
    writer: Writer,
    symbols: &'static [&'static str],
) {
    let name = exchange.name();
    // One candle builder per symbol. Kept outside the connection so they survive reconnects.
    let mut builders: HashMap<String, CandleBuilder> = HashMap::new();
    let mut backoff = Duration::from_secs(1);

    loop {
        match run_stream(
            &exchange,
            &pool,
            &http,
            &writer,
            symbols,
            &mut builders,
            &mut backoff,
        )
        .await
        {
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
    writer: &Writer,
    symbols: &'static [&'static str],
    builders: &mut HashMap<String, CandleBuilder>,
    backoff: &mut Duration,
) -> anyhow::Result<()> {
    let name = exchange.name();
    let url = exchange.ws_url(symbols);
    let (mut ws, _response) = connect_async(url.as_str()).await?;

    // Some exchanges (Bybit) need us to say which symbols we want
    for m in exchange.subscribe_messages(symbols) {
        ws.send(Message::Text(m.into())).await?;
    }
    println!("[{name}] connected, {} symbols", symbols.len());
    *backoff = Duration::from_secs(1); // connected fine, so reset the wait time

    // Fill the hole since our last saved candle with REAL data (only where the exchange offers it).
    // In its own task, so reading live trades starts right away (if we stopped reading
    // for a minute, the exchange would disconnect us).
    if exchange.has_1s_history() {
        let (pool, http) = (pool.clone(), http.clone());
        tokio::spawn(async move {
            let mut total = 0;
            for symbol in symbols {
                match backfill::backfill_symbol(&http, &pool, symbol).await {
                    Ok(n) => total += n,
                    Err(e) => eprintln!("[{name}] backfill failed for {symbol}: {e}"),
                }
            }
            println!(
                "[{name}] backfill done: {total} candles for {} symbols",
                symbols.len()
            );
        });
    }

    let mut ping_timer = tokio::time::interval(Duration::from_secs(20));
    // Every second: finish candles whose second is over, even if no new trade came in
    let mut flush_timer = tokio::time::interval(Duration::from_secs(1));
    // Every minute: print a short summary instead of one line per candle
    let minute = Duration::from_secs(60);
    let mut stats_timer = tokio::time::interval_at(tokio::time::Instant::now() + minute, minute);
    let (mut trades_seen, mut candles_made) = (0u64, 0u64);
    let large_usd = rust_decimal::Decimal::from(
        std::env::var("TICKSTREAM_LARGE_USD")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(LARGE_TRADE_USD),
    );

    // When did the exchange last send anything? Checked every second (see flush_timer).
    // Note: a `timeout(…, ws.next())` inside select! would NOT work here — the other timers
    // fire every second, and each loop round would start a fresh 30-second timeout.
    let mut last_message = tokio::time::Instant::now();

    loop {
        // select! = wait for whichever happens FIRST: the ping timer, or the next message
        tokio::select! {
            _ = ping_timer.tick() => {
                if let Some(ping) = exchange.ping_message() {
                    ws.send(Message::Text(ping.into())).await?;
                }
            }

            _ = flush_timer.tick() => {
                // A connection can die silently (network change, sleep). Silence = dead.
                if last_message.elapsed() > SILENCE_LIMIT {
                    anyhow::bail!("no message for {}s", SILENCE_LIMIT.as_secs());
                }
                // Close candles that ended more than 1s ago (1s grace for trades still on their way)
                let before = chrono::Utc::now().timestamp() - 1;
                for (symbol, builder) in builders.iter_mut() {
                    if let Some(candle) = builder.flush(before) {
                        candles_made += 1;
                        writer.send(Record::Candle(db::CandleRow { exchange: name, symbol: symbol.clone(), candle })).await?;
                    }
                }
            }

            _ = stats_timer.tick() => {
                println!("[{name}] last minute: {trades_seen} trades → {candles_made} candles");
                (trades_seen, candles_made) = (0, 0);
            }

            next = ws.next() => {
                last_message = tokio::time::Instant::now();
                let msg = match next {
                    Some(msg) => msg?,      // got a message (or a read error)
                    None => return Ok(()), // stream ended
                };

                match msg {
                    Message::Text(text) => match exchange.parse(&text) {
                        Ok(trades) => {
                            for trade in trades {
                                // Find this symbol's builder, or create one the first time we see the symbol
                                let builder = builders
                                    .entry(trade.symbol.clone())
                                    .or_insert_with(CandleBuilder::new);

                                trades_seen += 1;

                                // A big single trade? Remember it (only the first time we see it)
                                if builder.is_new(&trade) && trade.price * trade.qty >= large_usd {
                                    writer.send(Record::LargeTrade(db::LargeTrade { exchange: name, trade: trade.clone() })).await?;
                                }

                                if let Some(candle) = builder.push(&trade) {
                                    candles_made += 1;
                                    // send() only waits if the writer's queue is full
                                    writer.send(Record::Candle(db::CandleRow { exchange: name, symbol: trade.symbol, candle })).await?;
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

/// Pick the pairs: ask the exchanges; if that fails, use last time's list; if there is none, the core 5.
/// Returns `&'static` so every task can share the list for the whole run.
async fn choose_symbols(
    pool: &PgPool,
    http: &reqwest::Client,
) -> anyhow::Result<&'static [&'static str]> {
    let top_n = std::env::var("TICKSTREAM_PAIRS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or(20);

    let list = match markets::discover(http, top_n).await {
        Ok(list) => {
            markets::save(pool, &list).await?;
            list
        }
        Err(e) => {
            eprintln!("[markets] could not ask the exchanges ({e}); using the saved list");
            let saved = markets::load(pool).await?;
            if saved.is_empty() {
                markets::CORE.iter().map(|s| s.to_string()).collect()
            } else {
                saved
            }
        }
    };

    // Box::leak: keep this data alive until the program ends and get a &'static to it.
    // Fine here because we do it exactly once at startup.
    let names: Vec<&'static str> = list
        .into_iter()
        .map(|s| &*Box::leak(s.into_boxed_str()))
        .collect();
    Ok(Box::leak(names.into_boxed_slice()))
}
