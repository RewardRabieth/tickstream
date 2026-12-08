use rust_decimal::Decimal;

/// One trade, in OUR format. Every exchange turns its own JSON into this,
/// so the candle code never needs to know which exchange a trade came from.
#[derive(Debug, Clone)]
pub struct Trade {
    pub symbol: String, // always upper case, e.g. "BTCUSDT"
    pub id: u64,        // increases with every trade (per symbol), used to skip duplicates
    pub price: Decimal,
    pub qty: Decimal,
    pub time_ms: i64, // trade time in milliseconds since 1970
    pub side: Side,   // who started the trade (the "aggressor")
}

/// Which side started a trade: an aggressive buyer (market buy) or seller (market sell).
/// Deserialize: Bybit sends "Buy"/"Sell" (matches the variant names), OKX "buy"/"sell" (the aliases).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
pub enum Side {
    #[serde(alias = "buy")]
    Buy,
    #[serde(alias = "sell")]
    Sell,
}

impl Side {
    pub fn as_str(self) -> &'static str {
        match self {
            Side::Buy => "buy",
            Side::Sell => "sell",
        }
    }
}

/// What every exchange must be able to do.
/// A trait is a contract: "if you want to be an Exchange, you must have these functions".
pub trait Exchange: Send + Sync + 'static {
    /// Name stored in the `exchange` column, e.g. "binance".
    fn name(&self) -> &'static str;

    /// The WebSocket URL to connect to.
    fn ws_url(&self, symbols: &[&str]) -> String;

    /// Messages to send right after connecting.
    /// Default: none (Binance puts the symbols in the URL instead).
    fn subscribe_messages(&self, _symbols: &[&str]) -> Vec<String> {
        Vec::new()
    }

    /// A keep-alive message to send every 20 seconds, if the exchange wants one.
    /// Default: none.
    fn ping_message(&self) -> Option<String> {
        None
    }

    /// Turn one text message into trades. Not every message is a trade
    /// (e.g. "subscribed OK" or "pong"), so the list can be empty.
    fn parse(&self, text: &str) -> anyhow::Result<Vec<Trade>>;

    /// Can we download 1-second candles from this exchange's REST API (for backfill)?
    /// Default: no.
    fn has_1s_history(&self) -> bool {
        false
    }
}
