use rust_decimal::Decimal;

use crate::exchange::{Side, Trade};

#[derive(Debug)]
pub struct Candle {
    pub second: i64,
    pub open: Decimal,
    pub close: Decimal,
    pub volume: Decimal,
    /// Part of `volume` from aggressive buyers. Sell volume = volume − buy_volume,
    /// delta = buy − sell. Adding up deltas over time gives CVD.
    pub buy_volume: Decimal,
    pub trades: u32,
    pub high: Decimal,
    pub low: Decimal,
}

impl Candle {
    pub fn new(second: i64, trade: &Trade) -> Self {
        Candle {
            second,
            open: trade.price,
            high: trade.price,
            low: trade.price,
            close: trade.price,
            volume: trade.qty,
            buy_volume: buy_part(trade),
            trades: 1,
        }
    }

    pub fn update(&mut self, trade: &Trade) {
        if trade.price > self.high {
            self.high = trade.price;
        }
        if trade.price < self.low {
            self.low = trade.price;
        }

        self.close = trade.price;
        self.volume += trade.qty;
        self.buy_volume += buy_part(trade);

        self.trades += 1;
    }
}

/// Builds 1-second candles for ONE symbol from its trades.
/// Seconds without trades get no candle at all (the dashboard fills them when drawing).
/// The trade's quantity if a buyer started it, otherwise 0.
fn buy_part(trade: &Trade) -> Decimal {
    match trade.side {
        Side::Buy => trade.qty,
        Side::Sell => Decimal::ZERO,
    }
}

pub struct CandleBuilder {
    current: Option<Candle>,
    last_id: u64,
    /// Every second up to here is finished (sent to the database). Later trades for them are too late.
    closed_until: i64,
}

impl CandleBuilder {
    pub fn new() -> Self {
        CandleBuilder {
            current: None,
            last_id: 0,
            closed_until: i64::MIN,
        }
    }

    /// Would `push` use this trade? (false for a duplicate we've already seen)
    pub fn is_new(&self, trade: &Trade) -> bool {
        trade.id > self.last_id
    }

    /// Add one trade. Returns the previous candle if this trade starts a new second.
    pub fn push(&mut self, trade: &Trade) -> Option<Candle> {
        if trade.id <= self.last_id {
            return None; // duplicate (seen this trade already)
        }
        self.last_id = trade.id;

        let second = trade.time_ms / 1000;
        if second <= self.closed_until {
            return None; // that second is already finished and saved
        }

        match &mut self.current {
            Some(candle) if candle.second == second => {
                candle.update(trade);
                None
            }
            Some(candle) if second < candle.second => None, // arrived out of order: ignore
            _ => {
                let done = self.current.replace(Candle::new(second, trade));
                if let Some(d) = &done {
                    self.closed_until = d.second;
                }
                done
            }
        }
    }

    /// Finish the current candle if its second is before `before`.
    /// Called by a 1-second timer, so a quiet pair's candle doesn't wait for its next trade.
    pub fn flush(&mut self, before: i64) -> Option<Candle> {
        if self.current.as_ref().is_some_and(|c| c.second < before) {
            let done = self.current.take()?;
            self.closed_until = done.second;
            Some(done)
        } else {
            None
        }
    }
}

#[cfg(test)]

mod tests {
    use super::*;

    fn trade(id: u64, time_ms: i64, price: &str, qty: &str) -> Trade {
        Trade {
            symbol: "BTCUSDT".to_string(),
            id: id,
            price: price.parse().unwrap(),
            qty: qty.parse().unwrap(),
            time_ms: time_ms,
            side: Side::Buy,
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
        assert_eq!(c.buy_volume, d("7")); // all three were buys
    }

    #[test]
    fn counts_only_aggressive_buys_as_buy_volume() {
        let mut sell = trade(2, 1_100, "99", "3");
        sell.side = Side::Sell;
        let mut c = Candle::new(1, &trade(1, 1_000, "100", "2"));
        c.update(&sell);
        assert_eq!(c.volume, d("5"));
        assert_eq!(c.buy_volume, d("2")); // delta = 2 − 3 = −1
    }

    #[test]
    fn builder_closes_seconds_and_skips_duplicates() {
        let mut b = CandleBuilder::new();

        // first trade at second 1 → nothing finished yet
        assert!(b.push(&trade(1, 1_000, "100", "1")).is_none());
        // same trade again → skipped
        assert!(b.push(&trade(1, 1_000, "100", "1")).is_none());

        // trade at second 3 → second 1 finished; NO filler for second 2
        let done = b.push(&trade(2, 3_500, "101", "1")).unwrap();
        assert_eq!(done.second, 1);
        assert_eq!(done.volume, d("1")); // duplicate NOT counted
    }

    #[test]
    fn flush_closes_quiet_candles_and_rejects_late_trades() {
        let mut b = CandleBuilder::new();
        b.push(&trade(1, 5_000, "100", "1"));

        assert!(b.flush(5).is_none()); // second 5 is not before 5: still open
        assert_eq!(b.flush(6).unwrap().second, 5); // now it's finished
        assert!(b.flush(100).is_none()); // nothing open any more

        // a late trade for second 5 (already saved) is ignored
        assert!(b.push(&trade(2, 5_900, "99", "1")).is_none());
        assert!(b.flush(100).is_none());
    }
}
