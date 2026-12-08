use rust_decimal::Decimal;

use crate::binance::Aggtrade;

#[derive(Debug)]
pub struct Candle {
    pub second: i64,
    pub open: Decimal,
    pub close: Decimal,
    pub volume: Decimal,
    pub trades: u32,
    pub high: Decimal,
    pub low: Decimal,
}

impl Candle {
    pub fn new(second: i64, trade: &Aggtrade) -> Self {
        Candle {
            second,
            open: trade.price,
            high: trade.price,
            low: trade.price,
            close: trade.price,
            volume: trade.qty,
            trades: 1,
        }
    }

    ///a candle for a second with no trades, price stays at previous close
    pub fn empty(second: i64, prev_close: Decimal) -> Self {
        Candle {
            second,
            open: prev_close,
            close: prev_close,
            volume: Decimal::ZERO,
            trades: 0,
            high: prev_close,
            low: prev_close,
        }
    }

    pub fn update(&mut self, trade: &Aggtrade) {
        if trade.price > self.high {
            self.high = trade.price;
        }
        if trade.price < self.low {
            self.low = trade.price;
        }

        self.close = trade.price;
        self.volume += trade.qty;

        self.trades += 1;
    }
}

pub struct CandleBuilder {
    current: Option<Candle>,
    last_id: u64,
}

impl CandleBuilder {
    pub fn new() -> Self {
        CandleBuilder {
            current: None,
            last_id: 0,
        }
    }

    pub fn push(&mut self, trade: &Aggtrade) -> Vec<Candle> {
        let mut finished = Vec::new();

        if trade.agg_id <= self.last_id {
            return finished;
        }
        self.last_id = trade.agg_id;

        let second = trade.trade_time / 1000;

        match &mut self.current {
            Some(candle) if candle.second == second => candle.update(trade),
            _ => {
                if let Some(done) = self.current.take() {
                    let prev_close = done.close;
                    let mut missing = done.second + 1;
                    finished.push(done);
                    while missing < second {
                        finished.push(Candle::empty(missing, prev_close));
                        missing += 1;
                    }
                }
                self.current = Some(Candle::new(second, trade))
            }
        }
        finished
    }
}

#[cfg(test)]

mod tests {
    use super::*;

    fn trade(id: u64, time_ms: i64, price: &str, qty: &str) -> Aggtrade {
        Aggtrade {
            symbol: "BTCUSDT".to_string(),
            agg_id: id,
            price: price.parse().unwrap(),
            qty: qty.parse().unwrap(),
            trade_time: time_ms,
        }
    }

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    #[test]
    fn update_tracks_high_low_close_and_volume() {
        let mut c = Candle::new(1, &trade(1, 1_000, "100", "2"));
        c.update(&trade(2, 1_200, "105", "1"));
        c.update(&trade(3, 1_500, "98", "4"));

        assert_eq!(c.open, d("100")); // first sale
        assert_eq!(c.high, d("105")); // most expensive
        assert_eq!(c.low, d("98")); // cheapest
        assert_eq!(c.close, d("98")); // last sale
        assert_eq!(c.volume, d("7")); // 2 + 1 + 4
        assert_eq!(c.trades, 3);
    }

    #[test]
    fn empty_candle_repeats_previous_close() {
        let c = Candle::empty(2, d("98"));

        assert_eq!(c.close, d("98"));
        assert_eq!(c.volume, Decimal::ZERO);
        assert_eq!(c.trades, 0);
    }

    #[test]
    fn builder_fills_gaps_and_skips_duplicates() {
        let mut b = CandleBuilder::new();

        // first trade at second 1 → nothing finished yet
        assert!(b.push(&trade(1, 1_000, "100", "1")).is_empty());
        // same trade again → skipped, nothing finished
        assert!(b.push(&trade(1, 1_000, "100", "1")).is_empty());

        // trade at second 3 → second 1 finished, second 2 filled
        let out = b.push(&trade(2, 3_500, "101", "1"));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].second, 1);
        assert_eq!(out[0].volume, d("1")); // duplicate NOT counted
        assert_eq!(out[1].second, 2);
        assert_eq!(out[1].trades, 0); // filler
        assert_eq!(out[1].close, d("100")); // repeats previous close
    }
}
