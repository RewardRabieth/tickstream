use chrono::{DateTime, Utc};
use sqlx::PgPool;

use crate::candle::Candle;

/// Save one candle. If that exchange + symbol + second already exists,
/// replace it only if the new candle has MORE trades (= more complete data).
/// So a real candle replaces a fake flat one (0 trades), but never the other way round.
pub async fn save_candle(
    pool: &PgPool,
    exchange: &str,
    symbol: &str,
    c: &Candle,
) -> anyhow::Result<()> {
    // second (e.g. 1795498745) → a real timestamp (2026-11-24 10:12:25 UTC)
    let ts = DateTime::from_timestamp(c.second, 0)
        .ok_or_else(|| anyhow::anyhow!("invalid second: {}", c.second))?;

    sqlx::query(
        "INSERT INTO candles_1s (exchange, symbol, ts, open, high, low, close, volume, trades)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT (exchange, symbol, ts) DO UPDATE SET
             open = EXCLUDED.open, high = EXCLUDED.high, low = EXCLUDED.low,
             close = EXCLUDED.close, volume = EXCLUDED.volume, trades = EXCLUDED.trades
         WHERE EXCLUDED.trades > candles_1s.trades",
    )
    .bind(exchange)
    .bind(symbol)
    .bind(ts)
    .bind(c.open)
    .bind(c.high)
    .bind(c.low)
    .bind(c.close)
    .bind(c.volume)
    .bind(c.trades as i32)
    .execute(pool)
    .await?;

    Ok(())
}

/// The newest second we have saved for this symbol, or None if we have nothing yet.
pub async fn latest_second(
    pool: &PgPool,
    exchange: &str,
    symbol: &str,
) -> anyhow::Result<Option<i64>> {
    let latest: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT max(ts) FROM candles_1s WHERE exchange = $1 AND symbol = $2")
            .bind(exchange)
            .bind(symbol)
            .fetch_one(pool)
            .await?;
    Ok(latest.map(|ts| ts.timestamp()))
}
