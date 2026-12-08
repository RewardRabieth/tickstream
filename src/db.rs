use chrono::DateTime;
use sqlx::PgPool;

use crate::candle::Candle;

/// Save one finished candle. If that exchange + symbol + second already exists, do nothing.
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
         ON CONFLICT (exchange, symbol, ts) DO NOTHING",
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
