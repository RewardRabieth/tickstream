//! Reading market data from TimescaleDB. Each function answers one API endpoint.
//!
//! Seconds without trades are not stored, so the answers are filled here:
//! flat candles for quiet seconds, last price carried forward for spreads and sparklines.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use tickstream_types::{
    Candle, CvdPoint, EXCHANGES, LargeTrade, MarketRow, Markets, Spark, SpreadPoint, Timeframe,
};

/// At most this many candles per answer.
pub const MAX_CANDLES: usize = 120;

/// CVD: one point per 10 seconds, over the last 30 minutes.
pub const CVD_STEP: i64 = 10;
pub const CVD_WINDOW: i64 = 30 * 60;

/// The newest candles of one market, oldest first, quiet periods filled with flat candles.
pub async fn candles(
    pool: &PgPool,
    exchange: &str,
    symbol: &str,
    tf: Timeframe,
) -> sqlx::Result<Vec<Candle>> {
    let bucket = tf.seconds() as f64;

    // ::float8 turns NUMERIC into f64. Column names must match the Candle fields (FromRow).
    let mut rows: Vec<Candle> = if tf == Timeframe::S1 {
        sqlx::query_as(
            "SELECT ts, open::float8, high::float8, low::float8, close::float8,
                    volume::float8, buy_volume::float8, trades::int8
             FROM candles_1s
             WHERE exchange = $1 AND symbol = $2 AND ts > now() - INTERVAL '120 seconds'
             ORDER BY ts DESC",
        )
        .bind(exchange)
        .bind(symbol)
        .fetch_all(pool)
        .await?
    } else if tf.seconds() < 60 {
        // 5s / 15s: group our own 1-second candles
        sqlx::query_as(
            "SELECT time_bucket(make_interval(secs => $3), ts) AS ts,
                    first(open, ts)::float8 AS open, max(high)::float8 AS high,
                    min(low)::float8 AS low, last(close, ts)::float8 AS close,
                    sum(volume)::float8 AS volume, sum(buy_volume)::float8 AS buy_volume,
                    sum(trades)::int8 AS trades
             FROM candles_1s
             WHERE exchange = $1 AND symbol = $2
               AND ts > now() - make_interval(secs => $3 * 121)
             GROUP BY 1
             ORDER BY 1 DESC
             LIMIT 120",
        )
        .bind(exchange)
        .bind(symbol)
        .bind(bucket)
        .fetch_all(pool)
        .await?
    } else {
        // Two sources of 1-minute candles:
        //   live    = built from our own 1-second candles (recent, exact, with buy volume)
        //   history = klines_1m downloaded from the exchange (days back)
        // For each minute keep the one with MORE volume (a complete minute beats a partial
        // one), then group the minutes into the chosen timeframe.
        sqlx::query_as(
            "WITH live AS (
                 SELECT time_bucket('1 minute', ts) AS minute,
                        first(open, ts) AS open, max(high) AS high, min(low) AS low,
                        last(close, ts) AS close, sum(volume) AS volume,
                        sum(buy_volume) AS buy_volume, sum(trades)::int8 AS trades
                 FROM candles_1s
                 WHERE exchange = $1 AND symbol = $2 AND ts > now() - INTERVAL '2 hours'
                 GROUP BY minute
             ),
             history AS (
                 SELECT ts AS minute, open, high, low, close, volume,
                        buy_volume, trades::int8 AS trades
                 FROM klines_1m
                 WHERE exchange = $1 AND symbol = $2
                   AND ts > now() - make_interval(secs => $3 * 121)
             ),
             minutes AS (
                 -- Each minute can come from both sources. Prefer the one that knows the
                 -- buy volume, unless it's missing trades (5%+ less volume than the other).
                 SELECT DISTINCT ON (minute) minute, open, high, low, close, volume, buy_volume, trades
                 FROM (SELECT *, max(volume) OVER (PARTITION BY minute) AS best_volume
                       FROM (SELECT * FROM live UNION ALL SELECT * FROM history) both_sources) s
                 ORDER BY minute,
                          (buy_volume IS NOT NULL AND volume >= 0.95 * best_volume) DESC,
                          volume DESC
             )
             SELECT time_bucket(make_interval(secs => $3), minute) AS ts,
                    first(open, minute)::float8 AS open, max(high)::float8 AS high,
                    min(low)::float8 AS low, last(close, minute)::float8 AS close,
                    sum(volume)::float8 AS volume,
                    -- buy volume only if EVERY minute has it (history minutes don't);
                    -- a partial sum would make the delta wrong
                    CASE WHEN count(*) = count(buy_volume)
                         THEN sum(buy_volume)::float8 END AS buy_volume,
                    sum(trades)::int8 AS trades
             FROM minutes
             WHERE minute > now() - make_interval(secs => $3 * 121)
             GROUP BY 1
             ORDER BY 1 DESC
             LIMIT 120",
        )
        .bind(exchange)
        .bind(symbol)
        .bind(bucket)
        .fetch_all(pool)
        .await?
    };

    rows.reverse(); // newest first from the database → oldest first for charts
    let step = tf.seconds();
    let now_bucket = Utc::now().timestamp().div_euclid(step) * step;
    let mut candles = fill_gaps(rows, step, now_bucket);
    if candles.len() > MAX_CANDLES {
        candles.drain(..candles.len() - MAX_CANDLES);
    }
    Ok(candles)
}

/// Every collected pair, plus the latest numbers per exchange + pair.
pub async fn markets(pool: &PgPool) -> sqlx::Result<Markets> {
    let symbols: Vec<String> = sqlx::query_scalar("SELECT symbol FROM markets ORDER BY rank")
        .fetch_all(pool)
        .await?;

    let rows: Vec<MarketRow> = sqlx::query_as(
        "SELECT exchange, symbol,
                last(close, ts)::float8  AS last,
                first(close, ts)::float8 AS first,
                EXTRACT(EPOCH FROM now() - max(ts))::float8 AS age_secs,
                COALESCE(sum(volume) FILTER (WHERE ts > now() - INTERVAL '1 minute'), 0)::float8 AS volume_1m,
                COALESCE(sum(trades) FILTER (WHERE ts > now() - INTERVAL '1 minute'), 0)::int8 AS trades_1m
         FROM candles_1s
         WHERE ts > now() - INTERVAL '5 minutes'
         GROUP BY exchange, symbol",
    )
    .fetch_all(pool)
    .await?;

    Ok(Markets { symbols, rows })
}

/// The last 3 minutes of every pair on one exchange, one close per second.
pub async fn sparks(pool: &PgPool, exchange: &str) -> sqlx::Result<Vec<Spark>> {
    let rows: Vec<(String, i64, f64)> = sqlx::query_as(
        "SELECT symbol, EXTRACT(EPOCH FROM ts)::int8, close::float8
         FROM candles_1s
         WHERE exchange = $1 AND ts > now() - INTERVAL '3 minutes'
         ORDER BY symbol, ts",
    )
    .bind(exchange)
    .fetch_all(pool)
    .await?;

    let (from, to) = last_seconds(180);
    let mut grouped: Vec<(String, Vec<(i64, f64)>)> = Vec::new();
    for (symbol, second, close) in rows {
        match grouped.last_mut() {
            Some((s, points)) if *s == symbol => points.push((second, close)),
            _ => grouped.push((symbol, vec![(second, close)])),
        }
    }
    Ok(grouped
        .into_iter()
        .map(|(symbol, points)| Spark {
            symbol,
            closes: carry_forward(&points, from, to)
                .into_iter()
                .skip_while(|v| v.is_nan())
                .collect(),
        })
        .collect())
}

/// Bybit and OKX minus Binance for one pair, second by second, last 3 minutes.
pub async fn spread(pool: &PgPool, symbol: &str) -> sqlx::Result<Vec<SpreadPoint>> {
    let rows: Vec<(String, i64, f64)> = sqlx::query_as(
        "SELECT exchange, EXTRACT(EPOCH FROM ts)::int8, close::float8
         FROM candles_1s
         WHERE symbol = $1 AND ts > now() - INTERVAL '4 minutes'
         ORDER BY ts",
    )
    .bind(symbol)
    .fetch_all(pool)
    .await?;

    let (from, to) = last_seconds(180);
    // An exchange without a trade in some second still has its last price
    let series = |exchange: &str| -> Vec<f64> {
        let points: Vec<(i64, f64)> = rows
            .iter()
            .filter(|(e, _, _)| e == exchange)
            .map(|(_, second, close)| (*second, *close))
            .collect();
        carry_forward(&points, from, to)
    };
    let (binance, bybit, okx) = (series("binance"), series("bybit"), series("okx"));

    Ok((from..=to)
        .enumerate()
        .filter_map(|(i, second)| {
            let (b, y, o) = (binance[i], bybit[i], okx[i]);
            if b.is_nan() || y.is_nan() || o.is_nan() {
                return None; // not every exchange has a price yet
            }
            Some(SpreadPoint {
                ts: DateTime::from_timestamp(second, 0)?,
                bybit: y - b,
                okx: o - b,
            })
        })
        .collect())
}

/// CVD of one pair on all three exchanges, 30 minutes in 10-second steps,
/// ending `delay` seconds ago (0 = now; Free users see it 15 minutes late).
pub async fn cvd(pool: &PgPool, symbol: &str, delay: i64) -> sqlx::Result<Vec<CvdPoint>> {
    let rows: Vec<(String, i64, f64)> = sqlx::query_as(
        "SELECT exchange,
                EXTRACT(EPOCH FROM time_bucket(make_interval(secs => $2), ts))::int8 AS bucket,
                sum(2 * buy_volume - volume)::float8 AS delta
         FROM candles_1s
         WHERE symbol = $1 AND buy_volume IS NOT NULL
           AND ts > now() - make_interval(secs => $3)
           AND ts <= now() - make_interval(secs => $4)
         GROUP BY exchange, bucket",
    )
    .bind(symbol)
    .bind(CVD_STEP as f64)
    .bind((CVD_WINDOW + delay) as f64)
    .bind(delay as f64)
    .fetch_all(pool)
    .await?;

    let end = Utc::now().timestamp() - delay;
    Ok(cumulate(&rows, end - CVD_WINDOW, end, CVD_STEP))
}

/// The newest big trades of one pair (last 24 hours), at least `delay` seconds old.
pub async fn large_trades(
    pool: &PgPool,
    symbol: &str,
    delay: i64,
) -> sqlx::Result<Vec<LargeTrade>> {
    sqlx::query_as(
        "SELECT exchange, ts, price::float8 AS price, qty::float8 AS qty, side
         FROM large_trades
         WHERE symbol = $1 AND ts > now() - INTERVAL '24 hours'
           AND ts <= now() - make_interval(secs => $2)
         ORDER BY ts DESC
         LIMIT 40",
    )
    .bind(symbol)
    .bind(delay as f64)
    .fetch_all(pool)
    .await
}

// ------------------------------------------------------------------ helpers (pure, tested)

/// (from, to) covering the last `n` finished seconds.
fn last_seconds(n: i64) -> (i64, i64) {
    let now = Utc::now().timestamp();
    (now - n, now - 1)
}

/// Add a flat candle (no trades, price = previous close) for every bucket of `step` seconds
/// that has no candle, from the first candle up to `until` (the newest bucket).
pub fn fill_gaps(candles: Vec<Candle>, step: i64, until: i64) -> Vec<Candle> {
    let mut out: Vec<Candle> = Vec::with_capacity(candles.len());
    for k in candles {
        if let Some(prev) = out.last().cloned() {
            let mut t = prev.ts.timestamp() + step;
            while t < k.ts.timestamp() {
                out.push(flat(&prev, t));
                t += step;
            }
        }
        out.push(k);
    }
    if let Some(prev) = out.last().cloned() {
        let mut t = prev.ts.timestamp() + step;
        while t <= until {
            out.push(flat(&prev, t));
            t += step;
        }
    }
    out
}

fn flat(prev: &Candle, second: i64) -> Candle {
    Candle {
        ts: DateTime::from_timestamp(second, 0).unwrap_or(prev.ts),
        open: prev.close,
        high: prev.close,
        low: prev.close,
        close: prev.close,
        volume: 0.0,
        buy_volume: Some(0.0),
        trades: 0,
    }
}

/// One value per second from `from` to `to`: the last known value at that second
/// (NaN before the first known value). `points` must be sorted by second.
pub fn carry_forward(points: &[(i64, f64)], from: i64, to: i64) -> Vec<f64> {
    let mut out = Vec::with_capacity((to - from + 1).max(0) as usize);
    let mut i = 0;
    let mut last = f64::NAN;
    for second in from..=to {
        while i < points.len() && points[i].0 <= second {
            last = points[i].1;
            i += 1;
        }
        out.push(last);
    }
    out
}

/// (exchange, bucket start, delta) rows → running totals per exchange, one point every
/// `step` seconds, starting at the first bucket with data. A bucket without trades adds 0.
pub fn cumulate(rows: &[(String, i64, f64)], from: i64, to: i64, step: i64) -> Vec<CvdPoint> {
    let deltas: HashMap<(&str, i64), f64> = rows
        .iter()
        .map(|(e, b, d)| ((e.as_str(), *b), *d))
        .collect();

    let mut totals = [0.0_f64; 3];
    let mut out = Vec::new();
    let first = rows.iter().map(|(_, b, _)| *b).min().unwrap_or(to);
    let mut bucket = from.max(first).div_euclid(step) * step;
    while bucket <= to {
        for (i, exchange) in EXCHANGES.iter().enumerate() {
            totals[i] += deltas.get(&(*exchange, bucket)).copied().unwrap_or(0.0);
        }
        if let Some(ts) = DateTime::from_timestamp(bucket, 0) {
            out.push(CvdPoint {
                ts,
                binance: totals[0],
                bybit: totals[1],
                okx: totals[2],
            });
        }
        bucket += step;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candle(second: i64, close: f64) -> Candle {
        Candle {
            ts: DateTime::from_timestamp(second, 0).unwrap(),
            open: close,
            high: close,
            low: close,
            close,
            volume: 1.0,
            buy_volume: Some(1.0),
            trades: 1,
        }
    }

    #[test]
    fn fills_missing_seconds_with_flat_candles() {
        let out = fill_gaps(vec![candle(10, 5.0), candle(13, 6.0)], 1, 15);
        let seconds: Vec<i64> = out.iter().map(|k| k.ts.timestamp()).collect();
        assert_eq!(seconds, vec![10, 11, 12, 13, 14, 15]);
        assert_eq!(out[1].close, 5.0);
        assert_eq!(out[1].trades, 0);
        assert_eq!(out[4].close, 6.0);
    }

    #[test]
    fn carries_last_value_forward() {
        let full = carry_forward(&[(11, 1.0), (13, 2.0)], 10, 14);
        assert!(full[0].is_nan());
        assert_eq!(&full[1..], &[1.0, 1.0, 2.0, 2.0]);
    }

    #[test]
    fn cvd_adds_up_deltas_per_exchange() {
        let rows = vec![
            ("binance".to_string(), 0, 3.0),
            ("binance".to_string(), 20, -1.0),
            ("okx".to_string(), 10, 2.0),
        ];
        let cvd = cumulate(&rows, -50, 20, 10);
        let binance: Vec<f64> = cvd.iter().map(|p| p.binance).collect();
        let okx: Vec<f64> = cvd.iter().map(|p| p.okx).collect();
        assert_eq!(binance, vec![3.0, 3.0, 2.0]);
        assert_eq!(okx, vec![0.0, 2.0, 2.0]);
    }
}
