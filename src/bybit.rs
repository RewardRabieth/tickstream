use rust_decimal::Decimal;
use serde::Deserialize;

use crate::exchange::{Exchange, Side, Trade};

/// Bybit spot market. Docs: https://bybit-exchange.github.io/docs/v5/websocket/public/trade
pub struct Bybit;

/// Every Bybit message. Only trade messages have `data`;
/// others ("subscribed", "pong") don't, so `default` gives an empty list.
#[derive(Debug, Deserialize)]
struct BybitMessage {
    #[serde(default)]
    data: Vec<BybitTrade>,
}

/// One trade, as Bybit sends it.
#[derive(Debug, Deserialize)]
struct BybitTrade {
    #[serde(rename = "s")]
    symbol: String,
    #[serde(rename = "i")]
    id: String, // a number, but sent as text: "2290000001299182280"
    #[serde(rename = "p")]
    price: Decimal,
    #[serde(rename = "v")]
    qty: Decimal,
    #[serde(rename = "T")]
    time_ms: i64,
    #[serde(rename = "S")]
    side: Side, // "Buy" or "Sell" = the aggressor
}

impl Exchange for Bybit {
    fn name(&self) -> &'static str {
        "bybit"
    }

    fn ws_url(&self, _symbols: &[&str]) -> String {
        "wss://stream.bybit.com/v5/public/spot".to_string()
    }

    /// Bybit wants us to ask for the symbols after connecting:
    /// {"op":"subscribe","args":["publicTrade.BTCUSDT","publicTrade.ETHUSDT"]}
    /// Bybit spot accepts at most 10 topics per message, so send them in chunks of 10.
    fn subscribe_messages(&self, symbols: &[&str]) -> Vec<String> {
        symbols
            .chunks(10)
            .map(|chunk| {
                let topics: Vec<String> = chunk
                    .iter()
                    .map(|s| format!("publicTrade.{}", s.to_uppercase()))
                    .collect();
                serde_json::json!({ "op": "subscribe", "args": topics }).to_string()
            })
            .collect()
    }

    /// Bybit closes connections that stay quiet, so we say "ping" every 20s.
    fn ping_message(&self) -> Option<String> {
        Some(r#"{"op":"ping"}"#.to_string())
    }

    fn parse(&self, text: &str) -> anyhow::Result<Vec<Trade>> {
        let msg: BybitMessage = serde_json::from_str(text)?;
        let mut trades = Vec::new();
        for t in msg.data {
            trades.push(Trade {
                symbol: t.symbol,
                id: t.id.parse()?, // "2290000001299182280" → 2290000001299182280
                price: t.price,
                qty: t.qty,
                time_ms: t.time_ms,
                side: t.side,
            });
        }
        // One message can hold many trades; make sure they're oldest first,
        // otherwise the duplicate check would throw away the older ones.
        trades.sort_by_key(|t| t.id);
        Ok(trades)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_trade_message_oldest_first() {
        let json = r#"{"topic":"publicTrade.BTCUSDT","type":"snapshot","ts":1,"data":[
            {"T":1700000000200,"s":"BTCUSDT","S":"Buy","v":"0.2","p":"100.5","L":"PlusTick","i":"12","BT":false},
            {"T":1700000000100,"s":"BTCUSDT","S":"Sell","v":"0.1","p":"100.4","L":"MinusTick","i":"11","BT":false}]}"#;
        let trades = Bybit.parse(json).unwrap();
        assert_eq!(trades.len(), 2);
        assert_eq!(trades[0].id, 11);
        assert_eq!(trades[1].id, 12);
        assert_eq!(trades[1].price.to_string(), "100.5");
        assert_eq!(trades[0].side, Side::Sell);
        assert_eq!(trades[1].side, Side::Buy);
    }

    #[test]
    fn subscribes_in_chunks_of_ten() {
        let symbols: Vec<String> = (0..25).map(|i| format!("C{i}USDT")).collect();
        let refs: Vec<&str> = symbols.iter().map(|s| s.as_str()).collect();
        let messages = Bybit.subscribe_messages(&refs);
        assert_eq!(messages.len(), 3); // 10 + 10 + 5
        assert!(messages[2].contains("publicTrade.C24USDT"));
    }

    #[test]
    fn ignores_non_trade_messages() {
        let json = r#"{"success":true,"ret_msg":"","conn_id":"abc","op":"subscribe"}"#;
        assert!(Bybit.parse(json).unwrap().is_empty());
    }
}
