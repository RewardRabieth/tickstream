//! 1-minute history ("klines") from the exchanges' REST APIs.
//! The live collector only has data since it started; this fills in the days before,
//! so charts on 5m / 15m / 1h have enough candles to show structure.

use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde_json::Value;
use sqlx::{PgPool, QueryBuilder};

const MINUTE_MS: i64 = 60_000;

/// How far back to re-download Binance minutes that are missing the buy volume.
const REFILL_DAYS: i64 = 7;

/// One 1-minute candle from a REST API.
#[derive(Debug, Clone)]
pub struct Kline {
    pub time_ms: i64,
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub close: Decimal,
    pub volume: Decimal,
    pub trades: i32, // only Binance sends this; 0 for the others
    /// Volume from aggressive buyers (for delta / CVD). Only Binance sends this.
    pub buy_volume: Option<Decimal>,
}

/// Download what's missing (up to `days` back) for every exchange and symbol.
pub async fn sync(
    pool: &PgPool,
    http: &reqwest::Client,
    symbols: &[&str],
    days: i64,
) -> anyhow::Result<()> {
    for exchange in ["binance", "bybit", "okx"] {
        for symbol in symbols {
            match sync_one(pool, http, exchange, symbol, days).await {
                Ok(0) => {}
                Ok(n) => println!("[history] {exchange} {symbol}: saved {n} 1-minute candles"),
                Err(e) => eprintln!("[history] {exchange} {symbol} failed: {e}"),
            }
        }
    }
    Ok(())
}

/// Run `sync` now, then every 10 minutes, forever. Started in the background by main.
pub async fn sync_forever(
    pool: PgPool,
    http: reqwest::Client,
    symbols: &'static [&'static str],
    days: i64,
) {
    loop {
        if let Err(e) = sync(&pool, &http, symbols, days).await {
            eprintln!("[history] {e}");
        }
        tokio::time::sleep(Duration::from_secs(600)).await;
    }
}

async fn sync_one(
    pool: &PgPool,
    http: &reqwest::Client,
    exchange: &str,
    symbol: &str,
    days: i64,
) -> anyhow::Result<usize> {
    let now = Utc::now().timestamp_millis();
    let oldest = now - days * 24 * 60 * MINUTE_MS;

    // Start at the newest minute we already have (re-fetch it, it may have been unfinished)
    let latest: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT max(ts) FROM klines_1m WHERE exchange = $1 AND symbol = $2")
            .bind(exchange)
            .bind(symbol)
            .fetch_one(pool)
            .await?;
    let mut start = latest
        .map(|t| t.timestamp_millis())
        .unwrap_or(oldest)
        .max(oldest);

    // Binance minutes saved before buy volume was stored: download the last week again once
    if exchange == "binance" {
        let refill_from = now - REFILL_DAYS * 24 * 60 * MINUTE_MS;
        let missing: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT min(ts) FROM klines_1m
             WHERE exchange = 'binance' AND symbol = $1 AND buy_volume IS NULL AND ts >= $2",
        )
        .bind(symbol)
        .bind(DateTime::from_timestamp_millis(refill_from))
        .fetch_one(pool)
        .await?;
        if let Some(t) = missing {
            start = start.min(t.timestamp_millis());
        }
    }

    let klines = match exchange {
        "binance" => fetch_binance(http, symbol, start, now).await?,
        "bybit" => fetch_bybit(http, symbol, start, now).await?,
        "okx" => fetch_okx(http, symbol, start, now).await?,
        other => anyhow::bail!("unknown exchange {other}"),
    };

    // Save 1000 at a time (one INSERT per batch is much faster than one per row)
    for chunk in klines.chunks(1000) {
        save(pool, exchange, symbol, chunk).await?;
    }
    Ok(klines.len())
}

/// Binance: oldest first, up to 1000 per request.
async fn fetch_binance(
    http: &reqwest::Client,
    symbol: &str,
    mut start: i64,
    end: i64,
) -> anyhow::Result<Vec<Kline>> {
    let mut all = Vec::new();
    while start <= end {
        let url = format!(
            "https://api.binance.com/api/v3/klines?symbol={symbol}&interval=1m&startTime={start}&endTime={end}&limit=1000"
        );
        let rows: Vec<Vec<Value>> = http
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        if rows.is_empty() {
            break;
        }
        for row in &rows {
            all.push(Kline {
                time_ms: int(&row[0])?,
                open: dec(&row[1])?,
                high: dec(&row[2])?,
                low: dec(&row[3])?,
                close: dec(&row[4])?,
                volume: dec(&row[5])?,
                trades: int(&row[8])? as i32,
                buy_volume: Some(dec(&row[9])?), // "taker buy base asset volume"
            });
        }
        start = all.last().map(|k| k.time_ms + MINUTE_MS).unwrap_or(end + 1);
    }
    Ok(all)
}

/// Bybit: ask in windows of 1000 minutes; each answer comes newest first.
async fn fetch_bybit(
    http: &reqwest::Client,
    symbol: &str,
    mut start: i64,
    end: i64,
) -> anyhow::Result<Vec<Kline>> {
    let mut all = Vec::new();
    while start <= end {
        let window_end = (start + 999 * MINUTE_MS).min(end);
        let url = format!(
            "https://api.bybit.com/v5/market/kline?category=spot&symbol={symbol}&interval=1&start={start}&end={window_end}&limit=1000"
        );
        let body: Value = http
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let rows = body["result"]["list"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for row in &rows {
            all.push(Kline {
                time_ms: int(&row[0])?,
                open: dec(&row[1])?,
                high: dec(&row[2])?,
                low: dec(&row[3])?,
                close: dec(&row[4])?,
                volume: dec(&row[5])?,
                trades: 0,
                buy_volume: None,
            });
        }
        start = window_end + MINUTE_MS;
    }
    all.sort_by_key(|k| k.time_ms);
    all.dedup_by_key(|k| k.time_ms);
    Ok(all)
}

/// OKX: walks BACKWARDS from now, 100 per request ("give me candles older than X").
async fn fetch_okx(
    http: &reqwest::Client,
    symbol: &str,
    start: i64,
    end: i64,
) -> anyhow::Result<Vec<Kline>> {
    let inst_id = match symbol.strip_suffix("USDT") {
        Some(base) => format!("{base}-USDT"),
        None => symbol.to_string(),
    };
    let mut all = Vec::new();
    let mut older_than = end + MINUTE_MS;
    loop {
        let url = format!(
            "https://www.okx.com/api/v5/market/history-candles?instId={inst_id}&bar=1m&after={older_than}&limit=100"
        );
        let body: Value = http
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let rows = body["data"].as_array().cloned().unwrap_or_default();
        if rows.is_empty() {
            break;
        }
        for row in &rows {
            let time_ms = int(&row[0])?;
            if time_ms >= start {
                all.push(Kline {
                    time_ms,
                    open: dec(&row[1])?,
                    high: dec(&row[2])?,
                    low: dec(&row[3])?,
                    close: dec(&row[4])?,
                    volume: dec(&row[5])?,
                    trades: 0,
                    buy_volume: None,
                });
            }
        }
        let oldest = int(&rows[rows.len() - 1][0])?;
        if oldest <= start {
            break;
        }
        older_than = oldest;
        // OKX allows 20 requests per 2 seconds for this endpoint
        tokio::time::sleep(Duration::from_millis(120)).await;
    }
    all.sort_by_key(|k| k.time_ms);
    Ok(all)
}

/// Insert many klines in ONE statement. A minute that already exists is replaced only
/// if the new one has more volume (a finished minute beats an unfinished one).
async fn save(pool: &PgPool, exchange: &str, symbol: &str, klines: &[Kline]) -> anyhow::Result<()> {
    if klines.is_empty() {
        return Ok(());
    }
    let mut query = QueryBuilder::new(
        "INSERT INTO klines_1m (exchange, symbol, ts, open, high, low, close, volume, trades, buy_volume) ",
    );
    query.push_values(klines, |mut row, k| {
        row.push_bind(exchange)
            .push_bind(symbol)
            .push_bind(DateTime::from_timestamp_millis(k.time_ms))
            .push_bind(k.open)
            .push_bind(k.high)
            .push_bind(k.low)
            .push_bind(k.close)
            .push_bind(k.volume)
            .push_bind(k.trades)
            .push_bind(k.buy_volume);
    });
    query.push(
        " ON CONFLICT (exchange, symbol, ts) DO UPDATE SET
            open = EXCLUDED.open, high = EXCLUDED.high, low = EXCLUDED.low,
            close = EXCLUDED.close, volume = EXCLUDED.volume, trades = EXCLUDED.trades,
            buy_volume = EXCLUDED.buy_volume
          WHERE EXCLUDED.volume > klines_1m.volume
             OR (klines_1m.buy_volume IS NULL AND EXCLUDED.buy_volume IS NOT NULL
                 AND EXCLUDED.volume >= klines_1m.volume)",
    );
    query.build().execute(pool).await?;
    Ok(())
}

/// A JSON value that is a number or a number-in-text → i64
fn int(v: &Value) -> anyhow::Result<i64> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .ok_or_else(|| anyhow::anyhow!("not an integer: {n}")),
        Value::String(s) => Ok(s.parse()?),
        other => anyhow::bail!("expected a number, got {other}"),
    }
}

/// A JSON value that is a price in text ("47756.17") or a number → Decimal
fn dec(v: &Value) -> anyhow::Result<Decimal> {
    match v {
        Value::String(s) => Ok(Decimal::from_str(s)?),
        Value::Number(n) => Ok(Decimal::from_str(&n.to_string())?),
        other => anyhow::bail!("expected a price, got {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_numbers_and_text() {
        assert_eq!(
            int(&serde_json::json!(1796721120000_i64)).unwrap(),
            1796721120000
        );
        assert_eq!(
            int(&serde_json::json!("1796721120000")).unwrap(),
            1796721120000
        );
        assert_eq!(
            dec(&serde_json::json!("47756.17")).unwrap().to_string(),
            "47756.17"
        );
    }
}
