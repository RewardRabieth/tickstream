use futures_util::StreamExt;
use tokio_tungstenite::{connect_async, tungstenite::Message};
mod binance;
mod candle;

use candle::Candle;
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let url = "wss://stream.binance.com:9443/ws/btcusdt@aggTrade";

    let (mut ws, _response) = connect_async(url).await?;
    println!("connected to {url}");

    //the candle being built right now, None= no trades yet
    let mut current: Option<Candle> = None;
    let mut last_id: u64 = 0;
    //a websocket stream of messages; read them one by one
    while let Some(msg) = ws.next().await {
        match msg? {
            Message::Text(text) => match serde_json::from_str::<binance::Aggtrade>(&text) {
                Ok(trade) => {
                    if trade.agg_id <= last_id {
                        eprintln!("skipped duplicate trade id={}", trade.agg_id);
                        continue;
                    }
                    last_id = trade.agg_id;
                    let second = trade.trade_time / 1000;

                    match &mut current {
                        Some(candle) if candle.second == second => candle.update(&trade),

                        _ => {
                            if let Some(done) = current.take() {
                                println!(
                                    "{} second={} O={} H={} L={} C={} V={} trades={} ",
                                    trade.symbol,
                                    done.second,
                                    done.open.normalize(),
                                    done.high.normalize(),
                                    done.low.normalize(),
                                    done.close.normalize(),
                                    done.volume.normalize(),
                                    done.trades
                                );
                                let mut missing = done.second + 1;
                                while missing < second {
                                    let filler = Candle::empty(missing, done.close);
                                    println!(
                                        "{} second={} O={} H={} L={} C={} V={} trades={} (filled)",
                                        trade.symbol,
                                        filler.second,
                                        filler.open.normalize(),
                                        filler.high.normalize(),
                                        filler.low.normalize(),
                                        filler.close.normalize(),
                                        filler.volume.normalize(),
                                        filler.trades
                                    );
                                    missing += 1
                                }
                            }
                            current = Some(Candle::new(second, &trade))
                        }
                    }
                }
                Err(e) => eprintln!("could not parse: {e}"),
            },
            Message::Close(frame) => {
                println!("server closed connection: {frame:?}");
                break;
            }

            _ => {}
        }
    }
    Ok(())
}
