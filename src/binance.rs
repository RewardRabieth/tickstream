use rust_decimal::Decimal;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Aggtrade {
    #[serde(rename = "s")]
    pub symbol: String,
    #[serde(rename = "a")]
    pub agg_id: u64,
    #[serde(rename = "p")]
    pub price: Decimal,
    #[serde(rename = "q")]
    pub qty: Decimal,
    #[serde(rename = "T")]
    pub trade_time: i64,
}

/// A message from a combined stream: {"stream":"btcusdt@aggTrade","data":{...trade...}}
#[derive(Debug, Deserialize)]
pub struct StreamMessage {
    #[allow(dead_code)] // kept for logging/debugging later
    pub stream: String,
    pub data: Aggtrade,
}

/// Build the combined-stream URL for a list of symbols,
/// e.g. ["btcusdt", "ethusdt"] → .../stream?streams=btcusdt@aggTrade/ethusdt@aggTrade
pub fn combined_url(symbols: &[&str]) -> String {
    let streams: Vec<String> = symbols
        .iter()
        .map(|s| format!("{}@aggTrade", s.to_lowercase()))
        .collect();
    format!(
        "wss://stream.binance.com:9443/stream?streams={}",
        streams.join("/")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combined_url_joins_symbols() {
        assert_eq!(
            combined_url(&["BTCUSDT", "ethusdt"]),
            "wss://stream.binance.com:9443/stream?streams=btcusdt@aggTrade/ethusdt@aggTrade"
        );
    }

    #[test]
    fn parses_combined_stream_message() {
        let json = r#"{"stream":"ethusdt@aggTrade","data":{"e":"aggTrade","E":1,"s":"ETHUSDT","a":42,"p":"3000.5","q":"0.1","f":1,"l":1,"T":1700000000123,"m":true}}"#;
        let msg: StreamMessage = serde_json::from_str(json).unwrap();
        assert_eq!(msg.data.symbol, "ETHUSDT");
        assert_eq!(msg.data.agg_id, 42);
        assert_eq!(msg.data.trade_time, 1700000000123);
    }
}
