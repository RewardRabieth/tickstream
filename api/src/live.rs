//! The live feed: new 1-second candles pushed to every connected client.
//!
//! One background task (the "hub") asks the database twice a second for candles it hasn't
//! sent yet and puts them on a `broadcast` channel. Every WebSocket connection has its own
//! receiver on that channel and forwards only the markets its client asked for.
//!
//!   TimescaleDB ──poll──▶ hub ──broadcast──▶ client 1 (binance BTCUSDT)
//!                                       ├──▶ client 2 (okx, all symbols)
//!                                       └──▶ client 3 ...

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use chrono::{DateTime, Utc};
use sqlx::PgPool;
use tickstream_types::{Candle, ServerMessage};
use tokio::sync::broadcast;

/// One new candle and where it's from. Arc: the hub makes it once, every client shares it.
#[derive(Clone, Debug)]
pub struct LiveCandle {
    pub exchange: String,
    pub symbol: String,
    pub candle: Candle,
}

pub type Feed = broadcast::Sender<Arc<LiveCandle>>;

/// Start the hub. The returned sender is kept in the app state; clients call `subscribe()`.
pub fn start(pool: PgPool) -> Feed {
    // If a slow client falls more than 4096 candles behind, it skips the oldest ones
    // (it gets `Lagged`) instead of slowing everyone else down.
    let (tx, _) = broadcast::channel(4096);
    tokio::spawn(hub(pool, tx.clone()));
    tx
}

#[derive(sqlx::FromRow)]
struct Row {
    exchange: String,
    symbol: String,
    #[sqlx(flatten)] // the remaining columns are a Candle
    candle: Candle,
}

async fn hub(pool: PgPool, tx: Feed) {
    // Newest candle already sent, per market
    let mut sent: HashMap<(String, String), DateTime<Utc>> = HashMap::new();
    let mut timer = tokio::time::interval(Duration::from_millis(500));

    loop {
        timer.tick().await;
        // Look a few seconds back: the collector saves candles in batches, so a candle
        // can appear a moment after newer ones of other markets.
        let rows: Vec<Row> = match sqlx::query_as(
            "SELECT exchange, symbol, ts, open::float8, high::float8, low::float8,
                    close::float8, volume::float8, buy_volume::float8, trades::int8
             FROM candles_1s
             WHERE ts > now() - INTERVAL '15 seconds'
             ORDER BY ts",
        )
        .fetch_all(&pool)
        .await
        {
            Ok(rows) => rows,
            Err(e) => {
                eprintln!("[live] query failed: {e}");
                continue;
            }
        };

        for row in rows {
            let key = (row.exchange.clone(), row.symbol.clone());
            if sent.get(&key).is_some_and(|last| row.candle.ts <= *last) {
                continue; // already sent
            }
            sent.insert(key, row.candle.ts);
            // send() only fails when nobody is listening, which is fine
            let _ = tx.send(Arc::new(LiveCandle {
                exchange: row.exchange,
                symbol: row.symbol,
                candle: row.candle,
            }));
        }
    }
}

/// What one client wants. None = everything (e.g. all symbols of one exchange for a screener).
#[derive(Clone, Debug, serde::Deserialize)]
pub struct Filter {
    pub exchange: Option<String>,
    pub symbol: Option<String>,
}

impl Filter {
    fn wants(&self, c: &LiveCandle) -> bool {
        self.exchange.as_ref().is_none_or(|e| *e == c.exchange)
            && self.symbol.as_ref().is_none_or(|s| *s == c.symbol)
    }
}

/// Serve one connected client until it disconnects.
pub async fn client(
    mut socket: WebSocket,
    mut feed: broadcast::Receiver<Arc<LiveCandle>>,
    filter: Filter,
) {
    loop {
        tokio::select! {
            next = feed.recv() => match next {
                Ok(c) if filter.wants(&c) => {
                    let msg = ServerMessage::Candle {
                        exchange: c.exchange.clone(),
                        symbol: c.symbol.clone(),
                        candle: c.candle.clone(),
                    };
                    let Ok(json) = serde_json::to_string(&msg) else { continue };
                    if socket.send(Message::Text(json.into())).await.is_err() {
                        return; // client is gone
                    }
                }
                Ok(_) => {} // a market this client didn't ask for
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    eprintln!("[live] slow client skipped {skipped} candles");
                }
                Err(broadcast::error::RecvError::Closed) => return,
            },

            // We don't expect messages from the client; this notices when it closes.
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(_)) => {}
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(exchange: &str, symbol: &str) -> LiveCandle {
        LiveCandle {
            exchange: exchange.into(),
            symbol: symbol.into(),
            candle: Candle {
                ts: DateTime::from_timestamp(0, 0).unwrap(),
                open: 1.0,
                high: 1.0,
                low: 1.0,
                close: 1.0,
                volume: 1.0,
                buy_volume: None,
                trades: 1,
            },
        }
    }

    #[test]
    fn filter_matches_exchange_and_symbol() {
        let all = Filter {
            exchange: None,
            symbol: None,
        };
        let okx = Filter {
            exchange: Some("okx".into()),
            symbol: None,
        };
        let btc_okx = Filter {
            exchange: Some("okx".into()),
            symbol: Some("BTCUSDT".into()),
        };

        assert!(all.wants(&live("binance", "ETHUSDT")));
        assert!(okx.wants(&live("okx", "ETHUSDT")));
        assert!(!okx.wants(&live("bybit", "ETHUSDT")));
        assert!(btc_okx.wants(&live("okx", "BTCUSDT")));
        assert!(!btc_okx.wants(&live("okx", "ETHUSDT")));
    }
}
