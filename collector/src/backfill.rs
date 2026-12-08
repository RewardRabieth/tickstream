use chrono::Utc;
use rust_decimal::Decimal;
use serde::de::IgnoredAny;
use sqlx::PgPool;

use crate::candle::Candle;
use crate::db;

const KLINES_URL: &str = "https://api.binance.com/api/v3/klines";

/// Never go back further than this (1 hour). Keeps startup quick.
const MAX_BACKFILL_SECS: i64 = 3600;

/// One row from Binance /api/v3/klines. It's a JSON array, not an object:
/// [open_time, open, high, low, close, volume, close_time, quote_volume, trades, ...3 more]
/// IgnoredAny = "there's a value here, but skip it".
type KlineRow = (
    i64,        // 0 open time in ms
    Decimal,    // 1 open
    Decimal,    // 2 high
    Decimal,    // 3 low
    Decimal,    // 4 close
    Decimal,    // 5 volume
    IgnoredAny, // 6 close time
    IgnoredAny, // 7 quote volume
    u32,        // 8 number of trades
    Decimal,    // 9 taker buy volume (= aggressive buyers)
    IgnoredAny, // 10
    IgnoredAny, // 11
);

/// Turn one Binance kline row into our Candle.
fn kline_to_candle(row: KlineRow) -> Candle {
    let (open_time, open, high, low, close, volume, _, _, trades, buy_volume, ..) = row;
    Candle {
        second: open_time / 1000,
        open,
        high,
        low,
        close,
        volume,
        buy_volume,
        trades,
    }
}

/// Binance only. Download the 1-second candles we missed for one symbol (e.g. "BTCUSDT")
/// and save them. Returns how many candles were saved.
pub async fn backfill_symbol(
    http: &reqwest::Client,
    pool: &PgPool,
    symbol: &str,
) -> anyhow::Result<usize> {
    let now = Utc::now().timestamp();
    let oldest_allowed = now - MAX_BACKFILL_SECS;

    // Start from the newest second already in the database (or 1 hour ago if we have nothing)
    let start = match db::latest_second(pool, "binance", symbol).await? {
        Some(latest) => latest.max(oldest_allowed),
        None => oldest_allowed,
    };

    backfill_range(http, pool, symbol, start, now).await
}

/// Binance only. Download and save the 1-second candles from `start` to `end`
/// (both in seconds, both included). Returns how many candles were saved.
pub async fn backfill_range(
    http: &reqwest::Client,
    pool: &PgPool,
    symbol: &str,
    mut start: i64,
    end: i64,
) -> anyhow::Result<usize> {
    let mut saved = 0;
    // Binance returns at most 1000 candles per request, so ask page by page
    while start <= end {
        let url = format!(
            "{KLINES_URL}?symbol={symbol}&interval=1s&startTime={}&endTime={}&limit=1000",
            start * 1000,
            end * 1000
        );
        let rows: Vec<KlineRow> = http
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        if rows.is_empty() {
            break;
        }

        let candles: Vec<Candle> = rows.into_iter().map(kline_to_candle).collect();
        let last_second = candles.last().map_or(end, |c| c.second);

        // Seconds without trades are not stored (same as live data), then save the page at once
        let page: Vec<db::CandleRow> = candles
            .into_iter()
            .filter(|c| c.trades > 0)
            .map(|candle| db::CandleRow {
                exchange: "binance",
                symbol: symbol.to_string(),
                candle,
            })
            .collect();
        saved += page.len();
        db::save_candles(pool, &page).await?;
        start = last_second + 1; // next page starts after the last candle we got
    }
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_binance_kline_row() {
        let json = r#"[[1796715864000,"47560.66","47560.67","47560.11","47560.11","0.07732",1796715864999,"3677.38",42,"0.057","2721.89","0"]]"#;
        let rows: Vec<KlineRow> = serde_json::from_str(json).unwrap();
        let c = kline_to_candle(rows.into_iter().next().unwrap());
        assert_eq!(c.second, 1796715864);
        assert_eq!(c.open.to_string(), "47560.66");
        assert_eq!(c.high.to_string(), "47560.67");
        assert_eq!(c.trades, 42);
    }
}
