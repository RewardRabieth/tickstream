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

/// Create the table, hypertable and 1-minute view if they don't exist yet.
/// Safe to run every time the program starts (everything is IF NOT EXISTS).
pub async fn init(pool: &PgPool) -> anyhow::Result<()> {
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS candles_1s (
            exchange TEXT        NOT NULL,
            symbol   TEXT        NOT NULL,
            ts       TIMESTAMPTZ NOT NULL,
            open     NUMERIC     NOT NULL,
            high     NUMERIC     NOT NULL,
            low      NUMERIC     NOT NULL,
            close    NUMERIC     NOT NULL,
            volume   NUMERIC     NOT NULL,
            trades   INTEGER     NOT NULL,
            PRIMARY KEY (exchange, symbol, ts)
        );

        SELECT create_hypertable('candles_1s', by_range('ts'), if_not_exists => TRUE);

        -- The pairs being collected (chosen at startup, see markets.rs). The dashboard reads this.
        CREATE TABLE IF NOT EXISTS markets (
            symbol     TEXT        PRIMARY KEY,
            rank       INTEGER     NOT NULL,
            updated_at TIMESTAMPTZ NOT NULL
        );

        -- 1-minute history downloaded from the exchanges' REST APIs (see history.rs)
        CREATE TABLE IF NOT EXISTS klines_1m (
            exchange TEXT        NOT NULL,
            symbol   TEXT        NOT NULL,
            ts       TIMESTAMPTZ NOT NULL,
            open     NUMERIC     NOT NULL,
            high     NUMERIC     NOT NULL,
            low      NUMERIC     NOT NULL,
            close    NUMERIC     NOT NULL,
            volume   NUMERIC     NOT NULL,
            trades   INTEGER     NOT NULL,
            PRIMARY KEY (exchange, symbol, ts)
        );
        SELECT create_hypertable('klines_1m', by_range('ts'), if_not_exists => TRUE);

        -- 1-minute candles, built automatically by TimescaleDB from the 1-second ones
        CREATE MATERIALIZED VIEW IF NOT EXISTS candles_1m
        WITH (timescaledb.continuous) AS
        SELECT exchange,
               symbol,
               time_bucket('1 minute', ts) AS ts,
               first(open, ts)             AS open,
               max(high)                   AS high,
               min(low)                    AS low,
               last(close, ts)             AS close,
               sum(volume)                 AS volume,
               sum(trades)                 AS trades
        FROM candles_1s
        GROUP BY exchange, symbol, time_bucket('1 minute', ts)
        WITH NO DATA;

        -- Every minute, refresh the 1-minute candles for the last 2 hours
        SELECT add_continuous_aggregate_policy('candles_1m',
            start_offset      => INTERVAL '2 hours',
            end_offset        => INTERVAL '1 minute',
            schedule_interval => INTERVAL '1 minute',
            if_not_exists     => TRUE);",
    )
    .execute(pool)
    .await?;
    Ok(())
}
