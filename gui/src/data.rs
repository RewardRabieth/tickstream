//! Reading the database. Runs on its own thread with its own tokio runtime,
//! because sqlx needs tokio and gpui has its own async executor.

use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::PgPool;

pub const SYMBOLS: &[&str] = &["BTCUSDT", "ETHUSDT", "SOLUSDT", "BNBUSDT", "XRPUSDT"];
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
    pub last: f64,        // newest close
    pub first: f64,       // close 5 minutes ago (for the % change)
    pub age_secs: f64,    // how old the newest candle is
    pub volume_1m: f64,   // volume in the last minute
    pub trades_1m: i64,   // trades in the last minute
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

/// Everything the window needs to draw one frame.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub selection: Selection,
    pub candles: Vec<ChartCandle>,
    pub markets: Vec<MarketRow>,
    /// Last 3 minutes of closes per symbol on the selected exchange (for sparklines)
    pub sparks: Vec<(String, Vec<f64>)>,
    /// Last 3 minutes of Bybit/OKX minus Binance for the selected symbol
    pub spread: Vec<SpreadPoint>,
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
             WHERE exchange = $1 AND symbol = $2
             ORDER BY ts DESC
             LIMIT 120",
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
    let mut candles: Vec<ChartCandle> = rows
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

    // Sparklines: every symbol's closes on the selected exchange, oldest first
    let spark_rows: Vec<(String, f64)> = sqlx::query_as(
        "SELECT symbol, close::float8
         FROM candles_1s
         WHERE exchange = $1 AND ts > now() - INTERVAL '3 minutes'
         ORDER BY symbol, ts",
    )
    .bind(&sel.exchange)
    .fetch_all(pool)
    .await?;
    let mut sparks: Vec<(String, Vec<f64>)> = Vec::new();
    for (symbol, close) in spark_rows {
        match sparks.last_mut() {
            Some((s, closes)) if *s == symbol => closes.push(close),
            _ => sparks.push((symbol, vec![close])),
        }
    }

    // Spread: the same second on all three exchanges, joined together
    let spread_rows: Vec<(DateTime<Utc>, f64, f64)> = sqlx::query_as(
        "SELECT b.ts,
                (y.close - b.close)::float8,
                (o.close - b.close)::float8
         FROM candles_1s b
         JOIN candles_1s y ON y.ts = b.ts AND y.symbol = b.symbol AND y.exchange = 'bybit'
         JOIN candles_1s o ON o.ts = b.ts AND o.symbol = b.symbol AND o.exchange = 'okx'
         WHERE b.exchange = 'binance' AND b.symbol = $1 AND b.ts > now() - INTERVAL '3 minutes'
         ORDER BY b.ts",
    )
    .bind(&sel.symbol)
    .fetch_all(pool)
    .await?;
    let spread = spread_rows
        .into_iter()
        .map(|(ts, bybit, okx)| SpreadPoint { ts, bybit, okx })
        .collect();

    Ok(Snapshot {
        selection: sel.clone(),
        candles,
        markets,
        sparks,
        spread,
    })
}
