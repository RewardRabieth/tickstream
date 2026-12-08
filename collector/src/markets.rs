//! Which pairs to collect. Asked from the exchanges at startup instead of hard-coded:
//! listed on ALL three exchanges, really traded on each, no stablecoins or leveraged tokens,
//! then the top N by combined volume.

use std::collections::HashMap;

use serde_json::Value;
use sqlx::PgPool;

/// Always collected, even if a filter would drop them.
pub const CORE: &[&str] = &["BTCUSDT", "ETHUSDT", "SOLUSDT", "BNBUSDT", "XRPUSDT"];

/// Minimum 24h trading volume (in USDT) required on EACH exchange.
pub const MIN_VOLUME_EACH: f64 = 500_000.0;

/// Base coins that are (or behave like) dollars, euros or gold: flat charts, useless spreads.
const EXCLUDED_BASES: &[&str] = &[
    "USDC", "FDUSD", "TUSD", "USDP", "DAI", "PYUSD", "USDE", "USD1", "RLUSD", "RWUSD", "EUR",
    "EURI", "AEUR", "XAUT", "PAXG",
];

/// 24h numbers for one coin on one exchange.
#[derive(Debug, Clone, Copy, Default)]
pub struct Ticker {
    pub volume: f64, // in USDT
    pub high: f64,
    pub low: f64,
    pub last: f64,
}

/// base coin ("BTC") → its 24h numbers, for one exchange
pub type Listing = HashMap<String, Ticker>;

/// Is this base coin something we never want?
fn excluded(base: &str) -> bool {
    if EXCLUDED_BASES.contains(&base) || base.contains("USD") {
        return true;
    }
    // Leveraged tokens: BTCUP, ETHDOWN, BTC3L, ETH3S ...
    let leveraged_updown = base.len() >= 5 && (base.ends_with("UP") || base.ends_with("DOWN"));
    let bytes = base.as_bytes();
    let leveraged_nx = bytes.len() >= 4
        && matches!(bytes[bytes.len() - 2], b'2'..=b'5')
        && matches!(bytes[bytes.len() - 1], b'L' | b'S');
    leveraged_updown || leveraged_nx
}

/// Price around $1 and almost no movement in 24h → behaves like a stablecoin.
fn looks_flat(t: &Ticker) -> bool {
    t.last > 0.97 && t.last < 1.03 && (t.high - t.low) / t.last < 0.003
}

/// The selection rule. Pure function (no internet), so it can be tested.
pub fn select(binance: &Listing, bybit: &Listing, okx: &Listing, top_n: usize) -> Vec<String> {
    let mut picked: Vec<(String, f64)> = Vec::new();

    for (base, b) in binance {
        let (Some(y), Some(o)) = (bybit.get(base), okx.get(base)) else {
            continue; // not on all three exchanges
        };
        if excluded(base) || looks_flat(b) {
            continue;
        }
        if b.volume < MIN_VOLUME_EACH || y.volume < MIN_VOLUME_EACH || o.volume < MIN_VOLUME_EACH {
            continue; // too quiet somewhere
        }
        picked.push((format!("{base}USDT"), b.volume + y.volume + o.volume));
    }

    // Biggest combined volume first
    picked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut symbols: Vec<String> = picked.into_iter().take(top_n).map(|(s, _)| s).collect();

    // The core pairs are always in (at the front, in their usual order)
    for core in CORE.iter().rev() {
        if let Some(i) = symbols.iter().position(|s| s == core) {
            symbols.remove(i);
        }
        symbols.insert(0, core.to_string());
    }
    symbols.truncate(top_n.max(CORE.len()));
    symbols
}

/// Ask all three exchanges and pick the pairs.
pub async fn discover(http: &reqwest::Client, top_n: usize) -> anyhow::Result<Vec<String>> {
    let (binance, bybit, okx) = tokio::try_join!(binance(http), bybit(http), okx(http))?;
    println!(
        "[markets] USDT pairs trading: binance {}, bybit {}, okx {}",
        binance.len(),
        bybit.len(),
        okx.len()
    );
    Ok(select(&binance, &bybit, &okx, top_n))
}

async fn get(http: &reqwest::Client, url: &str) -> anyhow::Result<Value> {
    Ok(http
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?)
}

/// Text or number → f64 (0 if missing)
fn num(v: &Value) -> f64 {
    match v {
        Value::String(s) => s.parse().unwrap_or(0.0),
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        _ => 0.0,
    }
}

async fn binance(http: &reqwest::Client) -> anyhow::Result<Listing> {
    let info = get(
        http,
        "https://api.binance.com/api/v3/exchangeInfo?permissions=SPOT",
    )
    .await?;
    let tickers = get(http, "https://api.binance.com/api/v3/ticker/24hr?type=FULL").await?;

    // symbol "BTCUSDT" → base "BTC", only for pairs that are trading against USDT
    let mut base_of: HashMap<String, String> = HashMap::new();
    for s in info["symbols"].as_array().into_iter().flatten() {
        if s["status"] == "TRADING" && s["quoteAsset"] == "USDT" {
            base_of.insert(
                s["symbol"].as_str().unwrap_or_default().to_string(),
                s["baseAsset"].as_str().unwrap_or_default().to_string(),
            );
        }
    }
    let mut out = Listing::new();
    for t in tickers.as_array().into_iter().flatten() {
        if let Some(base) = t["symbol"].as_str().and_then(|s| base_of.get(s)) {
            out.insert(
                base.clone(),
                Ticker {
                    volume: num(&t["quoteVolume"]),
                    high: num(&t["highPrice"]),
                    low: num(&t["lowPrice"]),
                    last: num(&t["lastPrice"]),
                },
            );
        }
    }
    Ok(out)
}

async fn bybit(http: &reqwest::Client) -> anyhow::Result<Listing> {
    let info = get(
        http,
        "https://api.bybit.com/v5/market/instruments-info?category=spot&limit=1000",
    )
    .await?;
    let tickers = get(
        http,
        "https://api.bybit.com/v5/market/tickers?category=spot",
    )
    .await?;

    let mut base_of: HashMap<String, String> = HashMap::new();
    for s in info["result"]["list"].as_array().into_iter().flatten() {
        if s["status"] == "Trading" && s["quoteCoin"] == "USDT" {
            base_of.insert(
                s["symbol"].as_str().unwrap_or_default().to_string(),
                s["baseCoin"].as_str().unwrap_or_default().to_string(),
            );
        }
    }
    let mut out = Listing::new();
    for t in tickers["result"]["list"].as_array().into_iter().flatten() {
        if let Some(base) = t["symbol"].as_str().and_then(|s| base_of.get(s)) {
            out.insert(
                base.clone(),
                Ticker {
                    volume: num(&t["turnover24h"]),
                    high: num(&t["highPrice24h"]),
                    low: num(&t["lowPrice24h"]),
                    last: num(&t["lastPrice"]),
                },
            );
        }
    }
    Ok(out)
}

async fn okx(http: &reqwest::Client) -> anyhow::Result<Listing> {
    let info = get(
        http,
        "https://www.okx.com/api/v5/public/instruments?instType=SPOT",
    )
    .await?;
    let tickers = get(
        http,
        "https://www.okx.com/api/v5/market/tickers?instType=SPOT",
    )
    .await?;

    let mut base_of: HashMap<String, String> = HashMap::new();
    for s in info["data"].as_array().into_iter().flatten() {
        if s["state"] == "live" && s["quoteCcy"] == "USDT" {
            base_of.insert(
                s["instId"].as_str().unwrap_or_default().to_string(),
                s["baseCcy"].as_str().unwrap_or_default().to_string(),
            );
        }
    }
    let mut out = Listing::new();
    for t in tickers["data"].as_array().into_iter().flatten() {
        if let Some(base) = t["instId"].as_str().and_then(|s| base_of.get(s)) {
            out.insert(
                base.clone(),
                Ticker {
                    volume: num(&t["volCcy24h"]), // for spot: volume in the quote currency (USDT)
                    high: num(&t["high24h"]),
                    low: num(&t["low24h"]),
                    last: num(&t["last"]),
                },
            );
        }
    }
    Ok(out)
}

/// Remember the chosen list, so the dashboard (and a restart without internet) can use it.
pub async fn save(pool: &PgPool, symbols: &[String]) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM markets").execute(&mut *tx).await?;
    for (rank, symbol) in symbols.iter().enumerate() {
        sqlx::query("INSERT INTO markets (symbol, rank, updated_at) VALUES ($1, $2, now())")
            .bind(symbol)
            .bind(rank as i32 + 1)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?; // all or nothing: the table is never half-written
    Ok(())
}

/// The list saved last time (empty if none).
pub async fn load(pool: &PgPool) -> anyhow::Result<Vec<String>> {
    Ok(
        sqlx::query_scalar("SELECT symbol FROM markets ORDER BY rank")
            .fetch_all(pool)
            .await?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(volume: f64, last: f64, high: f64, low: f64) -> Ticker {
        Ticker {
            volume,
            high,
            low,
            last,
        }
    }

    fn listing(items: &[(&str, Ticker)]) -> Listing {
        items.iter().map(|(b, t)| (b.to_string(), *t)).collect()
    }

    #[test]
    fn excludes_stables_and_leveraged_tokens() {
        assert!(excluded("USDC"));
        assert!(excluded("USD1"));
        assert!(excluded("BTCUP"));
        assert!(excluded("ETH3L"));
        assert!(!excluded("JUP")); // a real coin that ends in "UP"
        assert!(!excluded("BTC"));
        assert!(looks_flat(&t(1e9, 1.0001, 1.0004, 0.9998)));
        assert!(!looks_flat(&t(1e9, 1.0, 1.08, 0.95)));
    }

    #[test]
    fn needs_all_three_exchanges_and_enough_volume() {
        let big = t(5e6, 10.0, 11.0, 9.0);
        let small = t(1e5, 10.0, 11.0, 9.0);
        let binance = listing(&[("AAA", big), ("BBB", big), ("CCC", big)]);
        let bybit = listing(&[("AAA", big), ("BBB", big), ("CCC", small)]);
        let okx = listing(&[("AAA", big)]); // BBB missing on OKX
        let picked = select(&binance, &bybit, &okx, 20);
        assert!(picked.contains(&"AAAUSDT".to_string()));
        assert!(!picked.contains(&"BBBUSDT".to_string())); // not on all three
        assert!(!picked.contains(&"CCCUSDT".to_string())); // too quiet on Bybit
        assert_eq!(&picked[..5], CORE); // core pairs always first
    }
}
