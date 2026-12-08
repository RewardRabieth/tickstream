//! Watch the live feed in the terminal:
//!   cargo run -p tickstream-api --example live -- binance BTCUSDT
//! (start the API first: cargo run -p tickstream-api)

use futures_util::StreamExt;
use tickstream_types::ServerMessage;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let exchange = std::env::args().nth(1).unwrap_or_else(|| "binance".into());
    let symbol = std::env::args().nth(2).unwrap_or_else(|| "BTCUSDT".into());
    let url = format!("ws://127.0.0.1:8080/api/live?exchange={exchange}&symbol={symbol}");

    let (mut ws, _) = tokio_tungstenite::connect_async(url.as_str()).await?;
    println!("connected to {url}");

    while let Some(msg) = ws.next().await {
        let text = msg?.into_text()?;
        // The same type the server sent: no guessing about the JSON format
        match serde_json::from_str::<ServerMessage>(&text)? {
            ServerMessage::Candle {
                exchange,
                symbol,
                candle,
            } => println!(
                "{} {exchange:<8} {symbol:<9} close {:>12} vol {:>10.4} delta {:>+10.4}",
                candle.ts.format("%H:%M:%S"),
                candle.close,
                candle.volume,
                candle.delta().unwrap_or(0.0),
            ),
        }
    }
    Ok(())
}
