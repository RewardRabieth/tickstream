//! Data types shared by the API server and the apps that show its data.
//!
//! Everything here is plain data + serde, so it compiles for the server, the desktop app
//! and the browser (WebAssembly) alike. With the `server` feature, the row types can also
//! be read straight from Postgres with sqlx (`FromRow`).

use std::fmt;
use std::str::FromStr;

pub use chrono; // so every app uses the same chrono version as these types
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// The exchanges tickstream collects, in display order.
pub const EXCHANGES: &[&str] = &["binance", "bybit", "okx"];

/// How much time one candle covers. In JSON and URLs it's written like "1s" or "15m".
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum Timeframe {
    #[serde(rename = "1s")]
    S1,
    #[serde(rename = "5s")]
    S5,
    #[serde(rename = "15s")]
    S15,
    #[serde(rename = "1m")]
    M1,
    #[serde(rename = "5m")]
    M5,
    #[serde(rename = "15m")]
    M15,
    #[serde(rename = "1h")]
    H1,
}

impl Timeframe {
    /// Every timeframe, shortest first.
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
}

impl fmt::Display for Timeframe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// "15m" → Timeframe::M15 (used for URL query parameters)
impl FromStr for Timeframe {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Timeframe::ALL
            .into_iter()
            .find(|tf| tf.label() == s)
            .ok_or_else(|| format!("unknown timeframe '{s}' (use 1s, 5s, 15s, 1m, 5m, 15m or 1h)"))
    }
}

/// One candle, ready to draw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "server", derive(sqlx::FromRow))]
pub struct Candle {
    pub ts: DateTime<Utc>,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
    /// Volume from aggressive buyers. None where unknown (old rows, some history).
    pub buy_volume: Option<f64>,
    pub trades: i64,
}

impl Candle {
    /// Buy volume minus sell volume, if the side is known.
    pub fn delta(&self) -> Option<f64> {
        self.buy_volume.map(|buy| 2.0 * buy - self.volume)
    }
}

/// Latest numbers for one exchange + symbol.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "server", derive(sqlx::FromRow))]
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

/// The answer to GET /api/markets
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Markets {
    /// Every pair being collected, most traded first
    pub symbols: Vec<String>,
    /// Latest numbers per exchange + symbol
    pub rows: Vec<MarketRow>,
}

/// Bybit and OKX minus Binance at one second.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpreadPoint {
    pub ts: DateTime<Utc>,
    pub bybit: f64,
    pub okx: f64,
}

/// Cumulative volume delta per exchange at one moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CvdPoint {
    pub ts: DateTime<Utc>,
    pub binance: f64,
    pub bybit: f64,
    pub okx: f64,
}

/// One big single trade.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "server", derive(sqlx::FromRow))]
pub struct LargeTrade {
    pub exchange: String,
    pub ts: DateTime<Utc>,
    pub price: f64,
    pub qty: f64,
    pub side: String, // "buy" or "sell"
}

/// The logged-in user (GET /api/me).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Me {
    pub email: String,
    pub plan: String, // "free" or "pro"
}

impl Me {
    pub fn is_pro(&self) -> bool {
        self.plan == "pro"
    }
}

/// What the Free plan includes (visitors without an account get the same).
/// The server enforces these rules; the apps use them to show what's locked.
pub mod free {
    use super::Timeframe;

    /// The pairs Free users can open.
    pub const SYMBOLS: [&str; 5] = ["BTCUSDT", "ETHUSDT", "SOLUSDT", "BNBUSDT", "XRPUSDT"];
    /// CVD and large trades reach Free users this many seconds late.
    pub const DELAY_SECS: i64 = 15 * 60;

    pub fn symbol(symbol: &str) -> bool {
        SYMBOLS.contains(&symbol)
    }

    /// 1-second to 15-second candles are Pro.
    pub fn timeframe(tf: Timeframe) -> bool {
        tf.seconds() >= 60
    }
}

/// The last 3 minutes of one pair's price, one value per second (for a sparkline).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Spark {
    pub symbol: String,
    pub closes: Vec<f64>,
}

/// Draw candles "gapless": each candle opens where the previous one closed, so the chart
/// reads as one continuous line. Only for display; the data keeps the real open.
pub fn make_gapless(candles: &mut [Candle]) {
    for i in 1..candles.len() {
        let prev_close = candles[i - 1].close;
        let k = &mut candles[i];
        k.open = prev_close;
        k.high = k.high.max(prev_close);
        k.low = k.low.min(prev_close);
    }
}

/// What the server sends over the live WebSocket.
/// `tag = "type"` → {"type":"candle", "exchange":"binance", ...}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    /// A finished 1-second candle.
    Candle {
        exchange: String,
        symbol: String,
        candle: Candle,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_plan() {
        assert!(free::symbol("BTCUSDT") && !free::symbol("PEPEUSDT"));
        assert!(free::timeframe(Timeframe::M1) && !free::timeframe(Timeframe::S15));
        let me = Me {
            email: "a@b.co".into(),
            plan: "pro".into(),
        };
        assert!(me.is_pro());
    }

    #[test]
    fn timeframe_reads_and_writes_labels() {
        assert_eq!("15m".parse::<Timeframe>(), Ok(Timeframe::M15));
        assert!("2m".parse::<Timeframe>().is_err());
        assert_eq!(serde_json::to_string(&Timeframe::S1).unwrap(), "\"1s\"");
        assert_eq!(Timeframe::H1.to_string(), "1h");
    }

    #[test]
    fn server_message_is_tagged_json() {
        let msg = ServerMessage::Candle {
            exchange: "okx".into(),
            symbol: "BTCUSDT".into(),
            candle: Candle {
                ts: DateTime::from_timestamp(0, 0).unwrap(),
                open: 1.0,
                high: 2.0,
                low: 0.5,
                close: 1.5,
                volume: 10.0,
                buy_volume: Some(7.0),
                trades: 3,
            },
        };
        let json = serde_json::to_string(&msg).unwrap();
        assert!(json.starts_with(r#"{"type":"candle","exchange":"okx""#));
        assert_eq!(serde_json::from_str::<ServerMessage>(&json).unwrap(), msg);
    }

    #[test]
    fn delta_is_buy_minus_sell() {
        let mut c = Candle {
            ts: DateTime::from_timestamp(0, 0).unwrap(),
            open: 1.0,
            high: 1.0,
            low: 1.0,
            close: 1.0,
            volume: 10.0,
            buy_volume: Some(7.0),
            trades: 1,
        };
        assert_eq!(c.delta(), Some(4.0)); // 7 bought − 3 sold
        c.buy_volume = None;
        assert_eq!(c.delta(), None);
    }
}
