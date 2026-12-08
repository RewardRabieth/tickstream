//! Talking to the tickstream API. Relative URLs: in development Trunk forwards /api to the
//! API server; in production both are served from the same domain.

use futures::StreamExt;
use futures::stream::LocalBoxStream;
use gloo_net::http::Request;
use gloo_net::websocket::{Message, futures::WebSocket};
use tickstream_types::{
    Candle, CvdPoint, LargeTrade, Markets, Me, ServerMessage, Spark, SpreadPoint, Timeframe,
};

/// GET a URL and turn the JSON answer into `T` (the same types the server used to write it).
async fn get<T: serde::de::DeserializeOwned>(url: &str) -> Result<T, String> {
    let response = Request::get(url).send().await.map_err(|e| e.to_string())?;
    if !response.ok() {
        return Err(format!("{url}: HTTP {}", response.status()));
    }
    response.json().await.map_err(|e| e.to_string())
}

/// Who is logged in? None = nobody (the server answered 401) or the server is unreachable.
/// The browser sends the session cookie automatically: same address as the page.
pub async fn me() -> Option<Me> {
    get("/api/me").await.ok()
}

pub async fn cvd(symbol: &str) -> Result<Vec<CvdPoint>, String> {
    get(&format!("/api/cvd?symbol={symbol}")).await
}

pub async fn spread(symbol: &str) -> Result<Vec<SpreadPoint>, String> {
    get(&format!("/api/spread?symbol={symbol}")).await
}

pub async fn large_trades(symbol: &str) -> Result<Vec<LargeTrade>, String> {
    get(&format!("/api/large-trades?symbol={symbol}")).await
}

pub async fn markets() -> Result<Markets, String> {
    get("/api/markets").await
}

pub async fn sparks(exchange: &str) -> Result<Vec<Spark>, String> {
    get(&format!("/api/sparks?exchange={exchange}")).await
}

pub async fn candles(exchange: &str, symbol: &str, tf: Timeframe) -> Result<Vec<Candle>, String> {
    get(&format!(
        "/api/candles?exchange={exchange}&symbol={symbol}&tf={tf}"
    ))
    .await
}

/// Open the live feed for one market. Each item is a finished 1-second candle.
/// The stream is boxed and pinned (`LocalBoxStream`): the async filter inside it may not move
/// in memory once started, and `.next()` needs to know it won't.
pub fn live(exchange: &str, symbol: &str) -> Result<LocalBoxStream<'static, Candle>, String> {
    // A WebSocket needs a full address: ws://host/... (or wss:// on https)
    let location = web_sys::window().ok_or("no window")?.location();
    let scheme = if location.protocol().unwrap_or_default() == "https:" {
        "wss"
    } else {
        "ws"
    };
    let host = location.host().map_err(|_| "no host")?;
    let url = format!("{scheme}://{host}/api/live?exchange={exchange}&symbol={symbol}");

    let ws = WebSocket::open(&url).map_err(|e| e.to_string())?;
    // Keep only text messages that are candles; stop at the first error (= connection lost)
    Ok(ws
        .take_while(|msg| futures::future::ready(msg.is_ok()))
        .filter_map(|msg| async move {
            match msg {
                Ok(Message::Text(text)) => match serde_json::from_str(&text) {
                    Ok(ServerMessage::Candle { candle, .. }) => Some(candle),
                    Err(_) => None,
                },
                _ => None,
            }
        })
        .boxed_local())
}
