use chrono::{DateTime, Utc};
use std::collections::HashMap;

use sqlx::{PgPool, QueryBuilder};

use crate::candle::Candle;
use crate::exchange::Trade;

/// A single big trade (worth at least the threshold in USDT), kept for the dashboard.
pub struct LargeTrade {
    pub exchange: &'static str,
    pub trade: Trade,
}

/// One candle plus where it came from, ready to be saved.
pub struct CandleRow {
    pub exchange: &'static str,
    pub symbol: String,
    pub candle: Candle,
}

/// Postgres allows 65,535 values per query; 10 per row → max ~6,500 rows. Stay well below.
const ROWS_PER_QUERY: usize = 5_000;

/// Save many candles with as few queries as possible (one INSERT per 5,000 rows).
/// If exchange + symbol + second already exists, replace it only if the new candle has
/// MORE trades (= more complete data), so a backfill never overwrites a better live candle.
pub async fn save_candles(pool: &PgPool, rows: &[CandleRow]) -> anyhow::Result<u64> {
    // One INSERT may not contain the same key twice ("cannot affect row a second time"),
    // so keep only the most complete candle per key.
    let mut best: HashMap<(&str, &str, i64), &CandleRow> = HashMap::new();
    for r in rows {
        best.entry((r.exchange, r.symbol.as_str(), r.candle.second))
            .and_modify(|b| {
                if r.candle.trades > b.candle.trades {
                    *b = r;
                }
            })
            .or_insert(r);
    }
    let unique: Vec<&CandleRow> = best.into_values().collect();

    let mut saved = 0;
    for chunk in unique.chunks(ROWS_PER_QUERY) {
        let mut query = QueryBuilder::new(
            "INSERT INTO candles_1s (exchange, symbol, ts, open, high, low, close, volume, buy_volume, trades) ",
        );
        query.push_values(chunk, |mut row, r| {
            let c = &r.candle;
            row.push_bind(r.exchange)
                .push_bind(&r.symbol)
                .push_bind(DateTime::<Utc>::from_timestamp(c.second, 0))
                .push_bind(c.open)
                .push_bind(c.high)
                .push_bind(c.low)
                .push_bind(c.close)
                .push_bind(c.volume)
                .push_bind(c.buy_volume)
                .push_bind(c.trades as i32);
        });
        query.push(
            " ON CONFLICT (exchange, symbol, ts) DO UPDATE SET
                 open = EXCLUDED.open, high = EXCLUDED.high, low = EXCLUDED.low,
                 close = EXCLUDED.close, volume = EXCLUDED.volume,
                 buy_volume = EXCLUDED.buy_volume, trades = EXCLUDED.trades
             WHERE EXCLUDED.trades > candles_1s.trades",
        );
        saved += query.build().execute(pool).await?.rows_affected();
    }
    Ok(saved)
}

/// Save big trades, many in one query.
pub async fn save_large_trades(pool: &PgPool, rows: &[LargeTrade]) -> anyhow::Result<u64> {
    let mut saved = 0;
    for chunk in rows.chunks(ROWS_PER_QUERY) {
        let mut query =
            QueryBuilder::new("INSERT INTO large_trades (exchange, symbol, ts, price, qty, side) ");
        query.push_values(chunk, |mut row, r| {
            let t = &r.trade;
            row.push_bind(r.exchange)
                .push_bind(&t.symbol)
                .push_bind(DateTime::<Utc>::from_timestamp_millis(t.time_ms))
                .push_bind(t.price)
                .push_bind(t.qty)
                .push_bind(t.side.as_str());
        });
        saved += query.build().execute(pool).await?.rows_affected();
    }
    Ok(saved)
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

        -- Order flow: volume from aggressive buyers (NULL for rows saved before this existed)
        ALTER TABLE candles_1s ADD COLUMN IF NOT EXISTS buy_volume NUMERIC;

        -- Single big trades (see LARGE_TRADE_USD in main.rs), kept 7 days
        CREATE TABLE IF NOT EXISTS large_trades (
            exchange TEXT        NOT NULL,
            symbol   TEXT        NOT NULL,
            ts       TIMESTAMPTZ NOT NULL,
            price    NUMERIC     NOT NULL,
            qty      NUMERIC     NOT NULL,
            side     TEXT        NOT NULL
        );
        SELECT create_hypertable('large_trades', by_range('ts', INTERVAL '1 day'), if_not_exists => TRUE);
        CREATE INDEX IF NOT EXISTS large_trades_symbol_ts ON large_trades (symbol, ts DESC);
        SELECT add_retention_policy('large_trades', INTERVAL '7 days', if_not_exists => TRUE);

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
        -- taker buy volume per minute (Binance only; added later, so NULL in older rows)
        ALTER TABLE klines_1m ADD COLUMN IF NOT EXISTS buy_volume NUMERIC;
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
            if_not_exists     => TRUE);

        -- Storage: new chunks of 1 day, compress data older than 1 day (~10x smaller),
        -- delete 1-second data after 7 days. 1-minute data is kept 30 days.
        SELECT set_chunk_time_interval('candles_1s', INTERVAL '1 day');
        DO $$
        BEGIN
            -- turning compression on twice is an error, so only do it the first time
            IF NOT (SELECT compression_enabled FROM timescaledb_information.hypertables
                    WHERE hypertable_name = 'candles_1s') THEN
                ALTER TABLE candles_1s SET (timescaledb.compress,
                    timescaledb.compress_segmentby = 'exchange, symbol',
                    timescaledb.compress_orderby   = 'ts DESC');
            END IF;
            IF NOT (SELECT compression_enabled FROM timescaledb_information.hypertables
                    WHERE hypertable_name = 'klines_1m') THEN
                ALTER TABLE klines_1m SET (timescaledb.compress,
                    timescaledb.compress_segmentby = 'exchange, symbol',
                    timescaledb.compress_orderby   = 'ts DESC');
            END IF;
        END $$;
        SELECT add_compression_policy('candles_1s', INTERVAL '1 day',   if_not_exists => TRUE);
        SELECT add_retention_policy  ('candles_1s', INTERVAL '7 days',  if_not_exists => TRUE);
        SELECT add_compression_policy('klines_1m',  INTERVAL '2 days',  if_not_exists => TRUE);
        SELECT add_retention_policy  ('klines_1m',  INTERVAL '30 days', if_not_exists => TRUE);
        SELECT add_retention_policy  ('candles_1m', INTERVAL '30 days', if_not_exists => TRUE);",
    )
    .execute(pool)
    .await?;
    Ok(())
}
