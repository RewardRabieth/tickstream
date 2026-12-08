//! The math behind tickstream's charts — everything except the actual drawing.
//!
//! The web app (canvas) and later the desktop app use the same functions, so zooming,
//! axis labels and live updates behave identically everywhere, and all of it is testable
//! without a browser.

use tickstream_types::Candle;

pub mod drawings;

/// Empty space (in candles) kept right of the newest candle, so it isn't glued to the axis.
pub const RIGHT_PAD: f64 = 3.0;
/// Never show fewer than this many candles (zoomed in all the way).
pub const MIN_VISIBLE: f64 = 12.0;

// ------------------------------------------------------------------ viewport

/// Which candles are on screen, in candle-index units (fractions allowed while panning).
/// `end` is the right edge; the visible candles are `end - count .. end`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub end: f64,
    pub count: f64,
    /// Stick to the newest candle as new ones arrive (true until the user pans away).
    pub follow: bool,
}

impl Viewport {
    /// Show the newest `count` candles of a series of `len`.
    pub fn latest(len: usize, count: f64) -> Self {
        let mut v = Viewport {
            end: 0.0,
            count,
            follow: true,
        };
        v.clamp(len);
        v
    }

    /// First visible index (may be fractional).
    pub fn first(&self) -> f64 {
        self.end - self.count
    }

    /// Indexes of the candles that are at least partly visible.
    pub fn visible(&self, len: usize) -> std::ops::Range<usize> {
        let start = self.first().floor().max(0.0) as usize;
        let end = (self.end.ceil().max(0.0) as usize).min(len);
        start.min(end)..end
    }

    /// Zoom by `factor` (>1 = zoom out, show more) keeping the point under the mouse fixed.
    /// `anchor` is the mouse position across the plot: 0.0 = left edge, 1.0 = right edge.
    pub fn zoom_at(&mut self, factor: f64, anchor: f64, len: usize) {
        let anchor = anchor.clamp(0.0, 1.0);
        let pinned = self.first() + anchor * self.count; // candle index under the mouse
        self.count *= factor;
        self.end = pinned + (1.0 - anchor) * self.count;
        self.follow = false;
        self.clamp(len);
    }

    /// Move by `candles` (positive = towards newer candles).
    pub fn pan(&mut self, candles: f64, len: usize) {
        self.end += candles;
        self.follow = false;
        self.clamp(len);
    }

    /// New data arrived (or the window opened): keep everything in bounds, follow if asked.
    pub fn clamp(&mut self, len: usize) {
        if len == 0 {
            return; // no data yet: keep the wanted zoom for when it arrives
        }
        let len = len as f64;
        let max_count = (len + RIGHT_PAD).max(MIN_VISIBLE);
        self.count = self.count.clamp(MIN_VISIBLE, max_count);
        let newest = len + RIGHT_PAD;
        if self.follow || self.end >= newest - 0.5 {
            self.end = newest; // at the right edge: keep following
            self.follow = true;
        }
        // Don't scroll past the oldest candle
        self.end = self.end.max(self.count.min(newest)).min(newest);
    }
}

// ------------------------------------------------------------------ scales

/// Maps a value range (domain) to a pixel range, e.g. prices 47,000..48,000 → y 400..20.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scale {
    pub d0: f64,
    pub d1: f64,
    pub r0: f64,
    pub r1: f64,
}

impl Scale {
    pub fn new(domain: (f64, f64), range: (f64, f64)) -> Self {
        Scale {
            d0: domain.0,
            d1: domain.1,
            r0: range.0,
            r1: range.1,
        }
    }

    pub fn map(&self, v: f64) -> f64 {
        let span = self.d1 - self.d0;
        if span == 0.0 {
            return (self.r0 + self.r1) / 2.0;
        }
        self.r0 + (v - self.d0) / span * (self.r1 - self.r0)
    }

    /// Pixel → value (for the crosshair label).
    pub fn invert(&self, px: f64) -> f64 {
        let span = self.r1 - self.r0;
        if span == 0.0 {
            return self.d0;
        }
        self.d0 + (px - self.r0) / span * (self.d1 - self.d0)
    }
}

/// Lowest low and highest high of these candles, with a little room above and below.
pub fn price_range(candles: &[Candle]) -> Option<(f64, f64)> {
    let lo = candles.iter().map(|c| c.low).fold(f64::INFINITY, f64::min);
    let hi = candles
        .iter()
        .map(|c| c.high)
        .fold(f64::NEG_INFINITY, f64::max);
    if !lo.is_finite() || !hi.is_finite() {
        return None;
    }
    // A completely flat market still needs some height
    let pad = ((hi - lo) * 0.08).max(hi.abs() * 0.0005).max(1e-12);
    Some((lo - pad, hi + pad))
}

/// "Nice" axis values between min and max: steps of 1, 2 or 5 × 10ⁿ, about `target` of them.
pub fn ticks(min: f64, max: f64, target: usize) -> Vec<f64> {
    if max <= min || max.is_nan() || min.is_nan() || target == 0 {
        return Vec::new();
    }
    let step = nice_step((max - min) / target as f64);
    let mut v = (min / step).ceil() * step;
    let mut out = Vec::new();
    while v <= max + step * 1e-9 {
        out.push(v);
        v += step;
    }
    out
}

/// Round a rough step up to 1, 2 or 5 × 10ⁿ.
pub fn nice_step(rough: f64) -> f64 {
    let exp = rough.log10().floor();
    let base = 10f64.powf(exp);
    let f = rough / base;
    let nice = if f <= 1.0 {
        1.0
    } else if f <= 2.0 {
        2.0
    } else if f <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * base
}

/// How many decimals labels need for this tick step (0.5 → 1, 0.01 → 2, 100 → 0).
pub fn decimals_for(step: f64) -> usize {
    if step >= 1.0 {
        0
    } else {
        (-step.log10().floor()) as usize
    }
}

// ------------------------------------------------------------------ live updates

/// Add a live 1-second candle to a series of `step`-second candles.
/// Same bucket → update the last candle; newer bucket → start a new candle (with flat
/// candles for any empty buckets in between); older → ignore.
/// Returns true if the series changed.
pub fn merge_live(series: &mut Vec<Candle>, live: &Candle, step: i64) -> bool {
    let second = live.ts.timestamp();
    let bucket = second.div_euclid(step) * step;

    let Some(last) = series.last_mut() else {
        series.push(Candle {
            ts: at(bucket, live),
            ..live.clone()
        });
        return true;
    };
    let last_bucket = last.ts.timestamp();

    if bucket == last_bucket {
        if step == 1 {
            *last = live.clone(); // the finished second replaces whatever we had
        } else {
            last.high = last.high.max(live.high);
            last.low = last.low.min(live.low);
            last.close = live.close;
            last.volume += live.volume;
            last.buy_volume = match (last.buy_volume, live.buy_volume) {
                (Some(a), Some(b)) => Some(a + b),
                _ => None, // unknown stays unknown
            };
            last.trades += live.trades;
        }
        true
    } else if bucket > last_bucket {
        let prev_close = last.close;
        let mut t = last_bucket + step;
        while t < bucket {
            series.push(Candle {
                ts: at(t, live),
                open: prev_close,
                high: prev_close,
                low: prev_close,
                close: prev_close,
                volume: 0.0,
                buy_volume: Some(0.0),
                trades: 0,
            });
            t += step;
        }
        series.push(Candle {
            ts: at(bucket, live),
            ..live.clone()
        });
        true
    } else {
        false // older than what we show: the next full reload will include it
    }
}

fn at(second: i64, fallback: &Candle) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::from_timestamp(second, 0).unwrap_or(fallback.ts)
}

// chrono comes in through tickstream-types
use tickstream_types::chrono;

#[cfg(test)]
mod tests {
    use super::*;

    fn c(second: i64, o: f64, h: f64, l: f64, cl: f64, v: f64) -> Candle {
        Candle {
            ts: chrono::DateTime::from_timestamp(second, 0).unwrap(),
            open: o,
            high: h,
            low: l,
            close: cl,
            volume: v,
            buy_volume: Some(v / 2.0),
            trades: 1,
        }
    }

    #[test]
    fn scale_maps_and_inverts() {
        let s = Scale::new((100.0, 200.0), (400.0, 0.0)); // price up = pixel up
        assert_eq!(s.map(100.0), 400.0);
        assert_eq!(s.map(150.0), 200.0);
        assert_eq!(s.invert(0.0), 200.0);
    }

    #[test]
    fn nice_ticks() {
        assert_eq!(ticks(0.0, 10.0, 5), vec![0.0, 2.0, 4.0, 6.0, 8.0, 10.0]);
        let t = ticks(47_012.0, 47_388.0, 4);
        assert_eq!(t.first(), Some(&47_100.0));
        assert!(t.windows(2).all(|w| (w[1] - w[0] - 100.0).abs() < 1e-6));
        assert_eq!(decimals_for(0.05), 2);
        assert_eq!(decimals_for(100.0), 0);
    }

    #[test]
    fn price_range_pads_and_handles_flat() {
        let (lo, hi) = price_range(&[c(0, 10.0, 12.0, 9.0, 11.0, 1.0)]).unwrap();
        assert!(lo < 9.0 && hi > 12.0);
        let (lo, hi) = price_range(&[c(0, 5.0, 5.0, 5.0, 5.0, 1.0)]).unwrap();
        assert!(lo < 5.0 && hi > 5.0);
        assert_eq!(price_range(&[]), None);
    }

    #[test]
    fn viewport_follows_zooms_and_pans() {
        let mut v = Viewport::latest(100, 50.0);
        assert_eq!(v.end, 100.0 + RIGHT_PAD);
        assert_eq!(v.visible(100), 53..100);

        // zoom in at the right edge: the right edge stays put
        v.zoom_at(0.5, 1.0, 100);
        assert_eq!(v.count, 25.0);
        assert!(v.follow);

        // pan back in time: stops following
        v.pan(-10.0, 100);
        assert!(!v.follow);
        // a new candle doesn't move the view while not following
        let before = v.end;
        v.clamp(101);
        assert_eq!(v.end, before);

        // can't zoom out past all candles, can't scroll before the first
        v.zoom_at(100.0, 0.5, 101);
        assert_eq!(v.count, 101.0 + RIGHT_PAD);
        v.pan(-1_000.0, 101);
        assert!(v.first() >= 0.0);
    }

    #[test]
    fn empty_data_keeps_the_zoom() {
        let mut v = Viewport::latest(0, 90.0);
        assert_eq!(v.count, 90.0); // not squeezed while loading
        v.clamp(120);
        assert_eq!(v.count, 90.0);
        assert_eq!(v.visible(120), 33..120);
    }

    #[test]
    fn live_candles_merge_into_buckets() {
        let mut s = vec![c(60, 10.0, 11.0, 9.0, 10.5, 2.0)]; // 1-minute candle at 60s
        // a second inside the same minute: updates it
        assert!(merge_live(&mut s, &c(75, 10.5, 12.0, 10.4, 11.8, 1.0), 60));
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].high, s[0].close, s[0].volume), (12.0, 11.8, 3.0));
        assert_eq!(s[0].buy_volume, Some(1.5));
        // two minutes later: a flat filler minute, then the new one
        assert!(merge_live(&mut s, &c(185, 11.9, 12.1, 11.9, 12.0, 4.0), 60));
        assert_eq!(s.len(), 3);
        assert_eq!(s[1].ts.timestamp(), 120);
        assert_eq!(s[1].close, 11.8);
        assert_eq!(s[2].ts.timestamp(), 180);
        // an old second: ignored
        assert!(!merge_live(&mut s, &c(30, 1.0, 1.0, 1.0, 1.0, 1.0), 60));
    }
}
