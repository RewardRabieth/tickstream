use rust_decimal::Decimal;
use serde::Deserialize;

use crate::exchange::{Exchange, Side, Trade};

/// OKX spot market. Docs: https://www.okx.com/docs-v5/en/#public-data-websocket-trades-channel
pub struct Okx;

/// Every OKX message. Only trade messages have `data`;
/// others ("subscribe" confirmations) don't, so `default` gives an empty list.
#[derive(Debug, Deserialize)]
struct OkxMessage {
    #[serde(default)]
    data: Vec<OkxTrade>,
}

/// One trade, as OKX sends it. Note: OKX sends EVERYTHING as text, even numbers.
#[derive(Debug, Deserialize)]
struct OkxTrade {
    #[serde(rename = "instId")]
    inst_id: String, // "BTC-USDT"
    #[serde(rename = "tradeId")]
    trade_id: String, // "1103260638"
    px: Decimal, // price
    sz: Decimal, // size = quantity
    ts: String,  // "1796717532289" (milliseconds, as text)
    side: Side,  // "buy" or "sell" = the aggressor
}

/// Our symbol → OKX's: "BTCUSDT" → "BTC-USDT"
fn to_okx_symbol(symbol: &str) -> String {
    let upper = symbol.to_uppercase();
    match upper.strip_suffix("USDT") {
        Some(base) => format!("{base}-USDT"),
        None => upper, // not a USDT pair: leave it alone
    }
}

/// OKX's symbol → ours: "BTC-USDT" → "BTCUSDT", so all exchanges share the same names in the database
fn from_okx_symbol(inst_id: &str) -> String {
    inst_id.replace('-', "")
}

impl Exchange for Okx {
    fn name(&self) -> &'static str {
        "okx"
    }

    fn ws_url(&self, _symbols: &[&str]) -> String {
        "wss://ws.okx.com:8443/ws/v5/public".to_string()
    }

    /// {"op":"subscribe","args":[{"channel":"trades","instId":"BTC-USDT"}, ...]}
    /// Sent in chunks of 10 too, to keep each message small.
    fn subscribe_messages(&self, symbols: &[&str]) -> Vec<String> {
        symbols
            .chunks(10)
            .map(|chunk| {
                let args: Vec<serde_json::Value> = chunk
                    .iter()
                    .map(|s| serde_json::json!({ "channel": "trades", "instId": to_okx_symbol(s) }))
                    .collect();
                serde_json::json!({ "op": "subscribe", "args": args }).to_string()
            })
            .collect()
    }

    /// OKX closes connections after 30s without traffic; its ping is the plain word "ping".
    fn ping_message(&self) -> Option<String> {
        Some("ping".to_string())
    }

    fn parse(&self, text: &str) -> anyhow::Result<Vec<Trade>> {
        // The answer to "ping" is the plain word "pong", which is not JSON
        if text == "pong" {
            return Ok(Vec::new());
        }

        let msg: OkxMessage = serde_json::from_str(text)?;
        let mut trades = Vec::new();
        for t in msg.data {
            trades.push(Trade {
                symbol: from_okx_symbol(&t.inst_id),
                id: t.trade_id.parse()?,
                price: t.px,
                qty: t.sz,
                time_ms: t.ts.parse()?, // text → number
                side: t.side,
            });
        }
        // Make sure they're oldest first, like for Bybit
        trades.sort_by_key(|t| t.id);
        Ok(trades)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_symbols_both_ways() {
        assert_eq!(to_okx_symbol("btcusdt"), "BTC-USDT");
        assert_eq!(from_okx_symbol("BTC-USDT"), "BTCUSDT");
    }

    #[test]
    fn parses_trade_message() {
        let json = r#"{"arg":{"channel":"trades","instId":"BTC-USDT"},"data":[
            {"instId":"BTC-USDT","tradeId":"1103260638","px":"47517.3","sz":"0.00005542","side":"sell","ts":"1796717532289","count":"1","source":"0"},
            {"instId":"BTC-USDT","tradeId":"1103260637","px":"47517.4","sz":"0.00002121","side":"sell","ts":"1796717531371","count":"1","source":"0"}]}"#;
        let trades = Okx.parse(json).unwrap();
        assert_eq!(trades.len(), 2);
        assert_eq!(trades[0].id, 1103260637); // sorted oldest first
        assert_eq!(trades[0].symbol, "BTCUSDT");
        assert_eq!(trades[0].time_ms, 1796717531371);
        assert_eq!(trades[1].price.to_string(), "47517.3");
        assert_eq!(trades[0].side, Side::Sell);
    }

    #[test]
    fn ignores_pong_and_subscribe_messages() {
        assert!(Okx.parse("pong").unwrap().is_empty());
        let json = r#"{"event":"subscribe","arg":{"channel":"trades","instId":"BTC-USDT"},"connId":"a4d3ae55"}"#;
        assert!(Okx.parse(json).unwrap().is_empty());
    }
}
