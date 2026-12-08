//! Reading the database. Runs on its own thread with its own tokio runtime,
//! because sqlx needs tokio and gpui has its own async executor.

use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::PgPool;

/// Always shown as tabs in the top bar. The full list comes from the `markets` table.
pub const PINNED: &[&str] = &["BTCUSDT", "ETHUSDT", "SOLUSDT", "BNBUSDT", "XRPUSDT"];
pub const EXCHANGES: &[&str] = &["binance", "bybit", "okx"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Timeframe {
    S1,
    S5,
    S15,
    M1,
    M5,
    M15,
    H1,
}

impl Timeframe {
    /// Every timeframe, in the order the buttons show them.
    pub const ALL: [Timeframe; 7] = [
        Timeframe::S1,
        Timeframe::S5,
        Timeframe::S15,
        Timeframe::M1,
        Timeframe::M5,
        Timeframe::M15,
        Timeframe::H1,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Timeframe::S1 => "1s",
            Timeframe::S5 => "5s",
            Timeframe::S15 => "15s",
            Timeframe::M1 => "1m",
            Timeframe::M5 => "5m",
            Timeframe::M15 => "15m",
            Timeframe::H1 => "1h",
        }
    }

    /// How many seconds one candle covers.
    pub fn seconds(self) -> i64 {
        match self {
            Timeframe::S1 => 1,
            Timeframe::S5 => 5,
            Timeframe::S15 => 15,
            Timeframe::M1 => 60,
            Timeframe::M5 => 300,
            Timeframe::M15 => 900,
            Timeframe::H1 => 3600,
        }
    }

    /// How to write a candle's time on the x axis.
    pub fn time_format(self) -> &'static str {
        match self {
            Timeframe::S1 | Timeframe::S5 | Timeframe::S15 => "%H:%M:%S",
            Timeframe::M1 | Timeframe::M5 | Timeframe::M15 => "%H:%M",
            Timeframe::H1 => "%d %b %H:%M",
        }
    }
}

/// What the user is looking at. The GUI changes it; the database thread reads it.
#[derive(Clone, PartialEq, Debug)]
pub struct Selection {
    pub symbol: String,
    pub exchange: String,
    pub timeframe: Timeframe,
}

/// One candle for the chart (f64 is what the chart draws with).
#[derive(Clone, Debug)]
pub struct ChartCandle {
    pub ts: DateTime<Utc>,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
    pub trades: i64,
}

/// Latest numbers for one exchange + symbol.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct MarketRow {
    pub exchange: String,
    pub symbol: String,
    pub last: f64,      // newest close
    pub first: f64,     // close 5 minutes ago (for the % change)
    pub age_secs: f64,  // how old the newest candle is
    pub volume_1m: f64, // volume in the last minute
    pub trades_1m: i64, // trades in the last minute
}

impl MarketRow {
    pub fn change_pct(&self) -> f64 {
        if self.first == 0.0 {
            0.0
        } else {
            (self.last - self.first) / self.first * 100.0
        }
    }
}

/// Price difference to Binance at one second (for the spread chart).
#[derive(Clone, Debug)]
pub struct SpreadPoint {
    pub ts: DateTime<Utc>,
    pub bybit: f64, // Bybit close − Binance close
    pub okx: f64,   // OKX close − Binance close
}

/// Cumulative volume delta (buy − sell, added up) per exchange at one moment.
#[derive(Clone, Debug)]
pub struct CvdPoint {
    pub ts: DateTime<Utc>,
    pub binance: f64,
    pub bybit: f64,
    pub okx: f64,
}

/// How many seconds one CVD point covers, and how far back the CVD panel looks.
pub const CVD_STEP: i64 = 10;
pub const CVD_WINDOW: i64 = 30 * 60;

/// One big single trade.
#[derive(Clone, Debug, sqlx::FromRow)]
pub struct LargeTrade {
    pub exchange: String,
    pub ts: DateTime<Utc>,
    pub price: f64,
    pub qty: f64,
    pub side: String, // "buy" or "sell"
}

/// Everything the window needs to draw one frame.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub selection: Selection,
    /// Every pair the collector is collecting (from the `markets` table), biggest first
    pub symbols: Vec<String>,
    pub candles: Vec<ChartCandle>,
    pub markets: Vec<MarketRow>,
    /// Last 3 minutes of closes per symbol on the selected exchange (for sparklines)
    pub sparks: Vec<(String, Vec<f64>)>,
    /// Last 3 minutes of Bybit/OKX minus Binance for the selected symbol
    pub spread: Vec<SpreadPoint>,
    /// Last 30 minutes of CVD for the selected symbol, all three exchanges
    pub cvd: Vec<CvdPoint>,
    /// Newest big trades for the selected symbol
    pub large: Vec<LargeTrade>,
}

impl Snapshot {
    pub fn spark(&self, symbol: &str) -> &[f64] {
        self.sparks
            .iter()
            .find(|(s, _)| s == symbol)
            .map(|(_, v)| v.as_slice())
            .unwrap_or(&[])
    }

    pub fn market(&self, exchange: &str, symbol: &str) -> Option<&MarketRow> {
        self.markets
            .iter()
            .find(|m| m.exchange == exchange && m.symbol == symbol)
    }
}

/// Shared between the GUI thread and the database thread.
pub struct Shared {
    pub selection: Selection,
    pub snapshot: Option<Snapshot>,
    pub error: Option<String>,
    pub version: u64, // goes up every time `snapshot` or `error` changes
}

/// Start the database thread. Send `()` on the returned channel to make it refresh right away.
pub fn start(shared: Arc<Mutex<Shared>>, database_url: String) -> Sender<()> {
    let (wake_tx, wake_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        runtime.block_on(run(shared, database_url, wake_rx));
    });
    wake_tx
}

async fn run(shared: Arc<Mutex<Shared>>, database_url: String, wake_rx: Receiver<()>) {
    // Keep trying until the database is reachable
    let pool = loop {
        match PgPool::connect(&database_url).await {
            Ok(pool) => break pool,
            Err(e) => {
                set_error(&shared, format!("database: {e}"));
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }
    };

    loop {
        let selection = shared.lock().unwrap().selection.clone();
        match fetch(&pool, &selection).await {
            Ok(snapshot) => {
                let mut s = shared.lock().unwrap();
                s.snapshot = Some(snapshot);
                s.error = None;
                s.version += 1;
            }
            Err(e) => set_error(&shared, format!("query: {e}")),
        }

        // Wait 1 second, or less if the GUI wakes us (user picked another symbol)
        if wake_rx.recv_timeout(Duration::from_secs(1)).is_ok() {
            while wake_rx.try_recv().is_ok() {} // drop extra wake-ups
        }
    }
}

fn set_error(shared: &Arc<Mutex<Shared>>, message: String) {
    let mut s = shared.lock().unwrap();
    s.error = Some(message);
    s.version += 1;
}

type CandleRow = (DateTime<Utc>, f64, f64, f64, f64, f64, i64);

async fn fetch(pool: &PgPool, sel: &Selection) -> anyhow::Result<Snapshot> {
    // ::float8 turns NUMERIC into a plain f64 for drawing.
    // Bigger timeframes are built from the 1-second candles on the fly with time_bucket,
    // so the newest (unfinished) candle is always included.
    let rows: Vec<CandleRow> = if sel.timeframe == Timeframe::S1 {
        sqlx::query_as(
            "SELECT ts, open::float8, high::float8, low::float8, close::float8,
                    volume::float8, trades::int8
             FROM candles_1s
             WHERE exchange = $1 AND symbol = $2 AND ts > now() - INTERVAL '120 seconds'
             ORDER BY ts DESC",
        )
        .bind(&sel.exchange)
        .bind(&sel.symbol)
        .fetch_all(pool)
        .await?
    } else if sel.timeframe.seconds() < 60 {
        // 5s / 15s: group our own 1-second candles
        let bucket = sel.timeframe.seconds() as f64;
        sqlx::query_as(
            "SELECT time_bucket(make_interval(secs => $3), ts) AS bucket,
                    first(open, ts)::float8, max(high)::float8, min(low)::float8,
                    last(close, ts)::float8, sum(volume)::float8, sum(trades)::int8
             FROM candles_1s
             WHERE exchange = $1 AND symbol = $2
               AND ts > now() - make_interval(secs => $3 * 121)
             GROUP BY bucket
             ORDER BY bucket DESC
             LIMIT 120",
        )
        .bind(&sel.exchange)
        .bind(&sel.symbol)
        .bind(bucket)
        .fetch_all(pool)
        .await?
    } else {
        let bucket = sel.timeframe.seconds() as f64;
        // Two sources of 1-minute candles:
        //   live    = built from our own 1-second candles (recent, exact)
        //   history = klines_1m downloaded from the exchange (days back)
        // For each minute keep the one with MORE volume (a complete minute beats a partial one),
        // then group the minutes into the chosen timeframe.
        sqlx::query_as(
            "WITH live AS (
                 SELECT time_bucket('1 minute', ts) AS minute,
                        first(open, ts) AS open, max(high) AS high, min(low) AS low,
                        last(close, ts) AS close, sum(volume) AS volume, sum(trades)::int8 AS trades
                 FROM candles_1s
                 WHERE exchange = $1 AND symbol = $2 AND ts > now() - INTERVAL '2 hours'
                 GROUP BY minute
             ),
             history AS (
                 SELECT ts AS minute, open, high, low, close, volume, trades::int8 AS trades
                 FROM klines_1m
                 WHERE exchange = $1 AND symbol = $2
                   AND ts > now() - make_interval(secs => $3 * 121)
             ),
             minutes AS (
                 SELECT DISTINCT ON (minute) *
                 FROM (SELECT * FROM live UNION ALL SELECT * FROM history) both_sources
                 ORDER BY minute, volume DESC
             )
             SELECT time_bucket(make_interval(secs => $3), minute) AS bucket,
                    first(open, minute)::float8, max(high)::float8, min(low)::float8,
                    last(close, minute)::float8, sum(volume)::float8, sum(trades)::int8
             FROM minutes
             WHERE minute > now() - make_interval(secs => $3 * 121)
             GROUP BY bucket
             ORDER BY bucket DESC
             LIMIT 120",
        )
        .bind(&sel.exchange)
        .bind(&sel.symbol)
        .bind(bucket)
        .fetch_all(pool)
        .await?
    };

    // Newest first from the database → oldest first for the chart
    let candles: Vec<ChartCandle> = rows
        .into_iter()
        .rev()
        .map(|(ts, open, high, low, close, volume, trades)| ChartCandle {
            ts,
            open,
            high,
            low,
            close,
            volume,
            trades,
        })
        .collect();

    // Seconds (or buckets) without trades are not stored: draw them as flat candles
    let step = sel.timeframe.seconds();
    let now_bucket = Utc::now().timestamp().div_euclid(step) * step;
    let mut candles = fill_gaps(candles, step, now_bucket);
    if candles.len() > 120 {
        candles.drain(..candles.len() - 120);
    }

    // "Gapless" display: each candle opens where the previous one closed,
    // so the chart reads as one continuous line. Only for drawing — the database keeps
    // the real open (the first trade of that second).
    for i in 1..candles.len() {
        let prev_close = candles[i - 1].close;
        let k = &mut candles[i];
        k.open = prev_close;
        k.high = k.high.max(prev_close);
        k.low = k.low.min(prev_close);
    }

    let markets: Vec<MarketRow> = sqlx::query_as(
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

    // Which pairs exist (chosen by the collector)
    let mut symbols: Vec<String> = sqlx::query_scalar("SELECT symbol FROM markets ORDER BY rank")
        .fetch_all(pool)
        .await?;
    if symbols.is_empty() {
        symbols = PINNED.iter().map(|s| s.to_string()).collect();
    }

    let now = Utc::now().timestamp();
    let window = (now - 180, now - 1); // the last 3 minutes, one point per second

    // Sparklines: every symbol's closes on the selected exchange
    let spark_rows: Vec<(String, i64, f64)> = sqlx::query_as(
        "SELECT symbol, EXTRACT(EPOCH FROM ts)::int8, close::float8
         FROM candles_1s
         WHERE exchange = $1 AND ts > now() - INTERVAL '3 minutes'
         ORDER BY symbol, ts",
    )
    .bind(&sel.exchange)
    .fetch_all(pool)
    .await?;
    let mut grouped: Vec<(String, Vec<(i64, f64)>)> = Vec::new();
    for (symbol, second, close) in spark_rows {
        match grouped.last_mut() {
            Some((s, points)) if *s == symbol => points.push((second, close)),
            _ => grouped.push((symbol, vec![(second, close)])),
        }
    }
    let sparks = grouped
        .into_iter()
        .map(|(symbol, points)| (symbol, carry_forward(&points, window.0, window.1)))
        .collect();

    // Spread: the selected pair's close on each exchange, carried forward second by second
    // (an exchange without a trade in some second still has its last price)
    let spread_rows: Vec<(String, i64, f64)> = sqlx::query_as(
        "SELECT exchange, EXTRACT(EPOCH FROM ts)::int8, close::float8
         FROM candles_1s
         WHERE symbol = $1 AND ts > now() - INTERVAL '4 minutes'
         ORDER BY ts",
    )
    .bind(&sel.symbol)
    .fetch_all(pool)
    .await?;
    let series = |exchange: &str| -> Vec<f64> {
        let points: Vec<(i64, f64)> = spread_rows
            .iter()
            .filter(|(e, _, _)| e == exchange)
            .map(|(_, second, close)| (*second, *close))
            .collect();
        carry_forward_full(&points, window.0, window.1)
    };
    let (binance, bybit, okx) = (series("binance"), series("bybit"), series("okx"));
    let spread = (window.0..=window.1)
        .zip(binance.iter().zip(bybit.iter().zip(okx.iter())))
        .filter(|(_, (b, (y, o)))| !b.is_nan() && !y.is_nan() && !o.is_nan())
        .filter_map(|(second, (b, (y, o)))| {
            Some(SpreadPoint {
                ts: DateTime::from_timestamp(second, 0)?,
                bybit: y - b,
                okx: o - b,
            })
        })
        .collect();

    // CVD: delta per 10 seconds per exchange, then added up over time
    let delta_rows: Vec<(String, i64, f64)> = sqlx::query_as(
        "SELECT exchange,
                EXTRACT(EPOCH FROM time_bucket(make_interval(secs => $2), ts))::int8 AS bucket,
                sum(2 * buy_volume - volume)::float8 AS delta
         FROM candles_1s
         WHERE symbol = $1 AND buy_volume IS NOT NULL
           AND ts > now() - make_interval(secs => $3)
         GROUP BY exchange, bucket",
    )
    .bind(&sel.symbol)
    .bind(CVD_STEP as f64)
    .bind(CVD_WINDOW as f64)
    .fetch_all(pool)
    .await?;
    let cvd = cumulate(&delta_rows, now - CVD_WINDOW, now, CVD_STEP);

    let large: Vec<LargeTrade> = sqlx::query_as(
        "SELECT exchange, ts, price::float8, qty::float8, side
         FROM large_trades
         WHERE symbol = $1 AND ts > now() - INTERVAL '24 hours'
         ORDER BY ts DESC
         LIMIT 40",
    )
    .bind(&sel.symbol)
    .fetch_all(pool)
    .await?;

    Ok(Snapshot {
        selection: sel.clone(),
        symbols,
        candles,
        markets,
        sparks,
        spread,
        cvd,
        large,
    })
}

/// Add a flat candle (no trades, price = previous close) for every bucket of `step` seconds
/// that has no candle, between the first candle and `until` (the newest bucket).
fn fill_gaps(candles: Vec<ChartCandle>, step: i64, until: i64) -> Vec<ChartCandle> {
    let mut out: Vec<ChartCandle> = Vec::with_capacity(candles.len());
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
    // Up to now, so a quiet market still "moves" along the time axis
    if let Some(prev) = out.last().cloned() {
        let mut t = prev.ts.timestamp() + step;
        while t <= until {
            out.push(flat(&prev, t));
            t += step;
        }
    }
    out
}

fn flat(prev: &ChartCandle, second: i64) -> ChartCandle {
    ChartCandle {
        ts: DateTime::from_timestamp(second, 0).unwrap_or(prev.ts),
        open: prev.close,
        high: prev.close,
        low: prev.close,
        close: prev.close,
        volume: 0.0,
        trades: 0,
    }
}

/// One value per second from `from` to `to`: the last known value at that second.
/// Seconds before the first known value are NaN.
fn carry_forward_full(points: &[(i64, f64)], from: i64, to: i64) -> Vec<f64> {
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

/// Like carry_forward_full, but starting at the first known value (for sparklines).
fn carry_forward(points: &[(i64, f64)], from: i64, to: i64) -> Vec<f64> {
    carry_forward_full(points, from, to)
        .into_iter()
        .skip_while(|v| v.is_nan())
        .collect()
}

/// Turn (exchange, bucket start, delta) rows into running totals per exchange,
/// one point every `step` seconds from `from` to `to`. A bucket without trades adds 0.
fn cumulate(rows: &[(String, i64, f64)], from: i64, to: i64, step: i64) -> Vec<CvdPoint> {
    use std::collections::HashMap;
    let deltas: HashMap<(&str, i64), f64> = rows
        .iter()
        .map(|(e, b, d)| ((e.as_str(), *b), *d))
        .collect();

    let mut totals = [0.0_f64; 3];
    let mut out = Vec::new();
    // Start at the first bucket that has data (no long flat line before buy volume existed)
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

    fn candle(second: i64, close: f64) -> ChartCandle {
        ChartCandle {
            ts: DateTime::from_timestamp(second, 0).unwrap(),
            open: close,
            high: close,
            low: close,
            close,
            volume: 1.0,
            trades: 1,
        }
    }

    #[test]
    fn fills_missing_seconds_with_flat_candles() {
        let out = fill_gaps(vec![candle(10, 5.0), candle(13, 6.0)], 1, 15);
        let seconds: Vec<i64> = out.iter().map(|k| k.ts.timestamp()).collect();
        assert_eq!(seconds, vec![10, 11, 12, 13, 14, 15]);
        assert_eq!(out[1].close, 5.0); // filler repeats the previous close
        assert_eq!(out[1].trades, 0);
        assert_eq!(out[4].close, 6.0); // filled up to `until`
    }

    #[test]
    fn cvd_adds_up_deltas_per_exchange() {
        let rows = vec![
            ("binance".to_string(), 0, 3.0),
            ("binance".to_string(), 20, -1.0),
            ("okx".to_string(), 10, 2.0),
        ];
        let cvd = cumulate(&rows, -50, 20, 10); // starts at 0, the first bucket with data
        let binance: Vec<f64> = cvd.iter().map(|p| p.binance).collect();
        let okx: Vec<f64> = cvd.iter().map(|p| p.okx).collect();
        assert_eq!(binance, vec![3.0, 3.0, 2.0]); // +3, +0, −1
        assert_eq!(okx, vec![0.0, 2.0, 2.0]);
        assert!(cvd.iter().all(|p| p.bybit == 0.0));
    }

    #[test]
    fn carries_last_value_forward() {
        let points = [(11, 1.0), (13, 2.0)];
        let full = carry_forward_full(&points, 10, 14);
        assert!(full[0].is_nan()); // nothing known yet at second 10
        assert_eq!(&full[1..], &[1.0, 1.0, 2.0, 2.0]);
        assert_eq!(carry_forward(&points, 10, 14), vec![1.0, 1.0, 2.0, 2.0]);
    }
}
