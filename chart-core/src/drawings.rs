//! Drawing tools: lines, Fibonacci, zones and long/short positions on the chart.
//!
//! Drawings are stored in chart coordinates — time (unix seconds) and price — not pixels,
//! so they stay in place when you zoom, scroll or switch timeframe. `Frame` converts
//! between the two. Everything here is plain math: the web app does the actual painting.

use serde::{Deserialize, Serialize};

use crate::Scale;

/// A point on the chart: a moment and a price.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub t: f64, // unix seconds (fractions allowed: between candles)
    pub price: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Long,
    Short,
}

/// Something drawn on the chart.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Drawing {
    /// A price level across the whole chart.
    HLine { price: f64 },
    /// A straight line between two points.
    Trend { a: Point, b: Point },
    /// Fibonacci retracement: drawn from `a` (level 1) to `b` (level 0).
    Fib { a: Point, b: Point },
    /// A box between two corners (a zone).
    Rect { a: Point, b: Point },
    /// A planned trade: entry, stop-loss and take-profit, from `entry.t` to `end_t`.
    Position {
        side: Side,
        entry: Point,
        stop: f64,
        target: f64,
        end_t: f64,
    },
}

/// The tool picked in the toolbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Cursor,
    HLine,
    Trend,
    Fib,
    Rect,
    Long,
    Short,
}

impl Tool {
    /// Tools that need two clicks (start and end point).
    pub fn two_points(self) -> bool {
        matches!(self, Tool::Trend | Tool::Fib | Tool::Rect)
    }

    /// The drawing these two points make with this tool.
    pub fn make(self, a: Point, b: Point) -> Option<Drawing> {
        match self {
            Tool::Trend => Some(Drawing::Trend { a, b }),
            Tool::Fib => Some(Drawing::Fib { a, b }),
            Tool::Rect => Some(Drawing::Rect { a, b }),
            _ => None,
        }
    }
}

/// The standard retracement levels.
pub const FIB_LEVELS: [f64; 7] = [0.0, 0.236, 0.382, 0.5, 0.618, 0.786, 1.0];

/// (level, price) for a retracement drawn from `a` to `b`: level 0 at b, level 1 at a.
/// Drawn from a swing low up to a swing high, 0.618 is 61.8% of the way back down.
pub fn fib_prices(a: f64, b: f64) -> Vec<(f64, f64)> {
    FIB_LEVELS.iter().map(|&l| (l, b + (a - b) * l)).collect()
}

/// Reward divided by risk (2.0 = you aim to win twice what you risk). None if no risk.
pub fn risk_reward(entry: f64, stop: f64, target: f64) -> Option<f64> {
    let risk = (entry - stop).abs();
    (risk > 0.0).then(|| (target - entry).abs() / risk)
}

/// Percentage from `from` to `to`: 100 → 102 is +2.0.
pub fn pct(from: f64, to: f64) -> f64 {
    if from == 0.0 {
        0.0
    } else {
        (to - from) / from * 100.0
    }
}

/// A new position at `entry`: the stop `risk` away on the losing side, the target at
/// 2 × risk on the winning side, lasting `length` seconds.
pub fn new_position(side: Side, entry: Point, risk: f64, length: f64) -> Drawing {
    let dir = if side == Side::Long { 1.0 } else { -1.0 };
    Drawing::Position {
        side,
        entry,
        stop: entry.price - dir * risk,
        target: entry.price + dir * 2.0 * risk,
        end_t: entry.t + length,
    }
}

// ------------------------------------------------------------------ chart ↔ screen

/// How the chart currently maps time and price to pixels (CSS pixels, plot area).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// Time of candle 0 and seconds per candle.
    pub t0: f64,
    pub step: f64,
    /// First visible candle index (fractional) and pixels per candle.
    pub first: f64,
    pub per: f64,
    /// Price → y.
    pub y: Scale,
    /// Size of the plot area.
    pub width: f64,
    pub height: f64,
}

impl Frame {
    /// x of a moment: candle i's centre is at (i - first + 0.5) × per.
    pub fn x(&self, t: f64) -> f64 {
        ((t - self.t0) / self.step - self.first + 0.5) * self.per
    }

    pub fn t(&self, x: f64) -> f64 {
        self.t0 + (x / self.per + self.first - 0.5) * self.step
    }

    pub fn px(&self, p: Point) -> (f64, f64) {
        (self.x(p.t), self.y.map(p.price))
    }

    /// The chart point under the mouse, with the time snapped to the nearest candle.
    pub fn point(&self, x: f64, y: f64) -> Point {
        let t = self.t(x);
        let snapped = self.t0 + ((t - self.t0) / self.step).round() * self.step;
        Point {
            t: snapped,
            price: self.y.invert(y),
        }
    }
}

// ------------------------------------------------------------------ selecting & editing

/// Which part of a drawing the mouse grabbed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grab {
    /// The whole drawing (moves everything).
    Body,
    A,
    B,
    Stop,
    Target,
    End,
}

/// Close enough to count as "on it", in pixels.
pub const HIT_PX: f64 = 6.0;

impl Drawing {
    /// Draggable points (handles) with their positions on screen.
    pub fn handles(&self, f: &Frame) -> Vec<(Grab, (f64, f64))> {
        match self {
            Drawing::HLine { .. } => vec![],
            Drawing::Trend { a, b } | Drawing::Fib { a, b } | Drawing::Rect { a, b } => {
                vec![(Grab::A, f.px(*a)), (Grab::B, f.px(*b))]
            }
            Drawing::Position {
                entry,
                stop,
                target,
                end_t,
                ..
            } => {
                let (x0, x1) = (f.x(entry.t), f.x(*end_t));
                vec![
                    (Grab::Stop, (x0, f.y.map(*stop))),
                    (Grab::Target, (x0, f.y.map(*target))),
                    (Grab::End, (x1, f.y.map(entry.price))),
                ]
            }
        }
    }

    /// What's under (x, y), if anything: a handle first, then the drawing itself.
    pub fn hit(&self, f: &Frame, x: f64, y: f64) -> Option<Grab> {
        let near = |(hx, hy): (f64, f64)| (hx - x).hypot(hy - y) <= HIT_PX + 2.0;
        if let Some((grab, _)) = self.handles(f).into_iter().find(|(_, p)| near(*p)) {
            return Some(grab);
        }
        let on = match self {
            Drawing::HLine { price } => (f.y.map(*price) - y).abs() <= HIT_PX,
            Drawing::Trend { a, b } => segment_distance((x, y), f.px(*a), f.px(*b)) <= HIT_PX,
            Drawing::Fib { a, b } => {
                let (x0, x1) = min_max(f.x(a.t), f.x(b.t));
                x >= x0 - HIT_PX
                    && x <= x1 + HIT_PX
                    && fib_prices(a.price, b.price)
                        .iter()
                        .any(|(_, p)| (f.y.map(*p) - y).abs() <= HIT_PX)
            }
            Drawing::Rect { a, b } => inside(f.px(*a), f.px(*b), (x, y), HIT_PX),
            Drawing::Position {
                entry,
                stop,
                target,
                end_t,
                ..
            } => {
                let top = f.y.map(stop.max(*target));
                let bottom = f.y.map(stop.min(*target));
                inside((f.x(entry.t), top), (f.x(*end_t), bottom), (x, y), 0.0)
            }
        };
        on.then_some(Grab::Body)
    }

    /// Move the grabbed part. `from`/`to` are the mouse positions (chart points) at the
    /// start and now; `original` is the drawing as it was when the drag started.
    pub fn drag(&mut self, original: &Drawing, grab: Grab, from: Point, to: Point) {
        let (dt, dp) = (to.t - from.t, to.price - from.price);
        let shift = |p: &Point| Point {
            t: p.t + dt,
            price: p.price + dp,
        };
        *self = original.clone();
        match (self, grab) {
            (Drawing::HLine { price }, _) => *price += dp,
            (Drawing::Trend { a, b } | Drawing::Fib { a, b } | Drawing::Rect { a, b }, g) => {
                match g {
                    Grab::A => *a = to,
                    Grab::B => *b = to,
                    _ => {
                        *a = shift(a);
                        *b = shift(b);
                    }
                }
            }
            (
                Drawing::Position {
                    entry,
                    stop,
                    target,
                    end_t,
                    ..
                },
                g,
            ) => match g {
                Grab::Stop => *stop = to.price,
                Grab::Target => *target = to.price,
                Grab::End => *end_t = to.t.max(entry.t + 1.0),
                _ => {
                    *entry = shift(entry);
                    *stop += dp;
                    *target += dp;
                    *end_t += dt;
                }
            },
        }
    }
}

fn min_max(a: f64, b: f64) -> (f64, f64) {
    if a <= b { (a, b) } else { (b, a) }
}

/// Is p inside the box with corners c0 and c1 (plus a margin)?
fn inside(c0: (f64, f64), c1: (f64, f64), p: (f64, f64), margin: f64) -> bool {
    let (x0, x1) = min_max(c0.0, c1.0);
    let (y0, y1) = min_max(c0.1, c1.1);
    p.0 >= x0 - margin && p.0 <= x1 + margin && p.1 >= y0 - margin && p.1 <= y1 + margin
}

/// Distance from p to the line segment a–b.
fn segment_distance(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 {
        0.0
    } else {
        (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    };
    let (cx, cy) = (a.0 + t * dx, a.1 + t * dy);
    (p.0 - cx).hypot(p.1 - cy)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 60-second candles from t=0; 10 px per candle; price 100..200 → y 400..0.
    fn frame() -> Frame {
        Frame {
            t0: 0.0,
            step: 60.0,
            first: 0.0,
            per: 10.0,
            y: Scale::new((100.0, 200.0), (400.0, 0.0)),
            width: 600.0,
            height: 400.0,
        }
    }

    fn p(t: f64, price: f64) -> Point {
        Point { t, price }
    }

    #[test]
    fn time_and_price_round_trip_through_pixels() {
        let f = frame();
        assert_eq!(f.x(0.0), 5.0); // centre of candle 0
        assert_eq!(f.px(p(120.0, 150.0)), (25.0, 200.0));
        // the mouse slightly off a candle centre snaps to it
        assert_eq!(f.point(27.0, 200.0), p(120.0, 150.0));
        // other timeframe, same moment: hourly candles from t=0, candle 2 = 7200 s
        let hourly = Frame { step: 3600.0, ..f };
        assert_eq!(hourly.x(7200.0), 25.0);
    }

    #[test]
    fn fibonacci_levels() {
        // drawn from a low of 100 up to a high of 200
        let levels = fib_prices(100.0, 200.0);
        assert_eq!(levels[0], (0.0, 200.0)); // 0 at the high
        assert_eq!(levels[6], (1.0, 100.0)); // 1 at the low
        let golden = levels.iter().find(|(l, _)| *l == 0.618).unwrap().1;
        assert!((golden - 138.2).abs() < 1e-9); // 61.8% of the way back down
    }

    #[test]
    fn positions_and_risk_reward() {
        let Drawing::Position { stop, target, .. } =
            new_position(Side::Long, p(0.0, 100.0), 2.0, 600.0)
        else {
            panic!()
        };
        assert_eq!((stop, target), (98.0, 104.0));
        assert_eq!(risk_reward(100.0, stop, target), Some(2.0));
        let Drawing::Position { stop, target, .. } =
            new_position(Side::Short, p(0.0, 100.0), 2.0, 600.0)
        else {
            panic!()
        };
        assert_eq!((stop, target), (102.0, 96.0)); // short: stop above, target below
        assert_eq!(risk_reward(100.0, 100.0, 105.0), None);
        assert_eq!(pct(100.0, 102.0), 2.0);
    }

    #[test]
    fn hit_testing() {
        let f = frame();
        let line = Drawing::HLine { price: 150.0 };
        assert_eq!(line.hit(&f, 300.0, 203.0), Some(Grab::Body));
        assert_eq!(line.hit(&f, 300.0, 220.0), None);

        let trend = Drawing::Trend {
            a: p(0.0, 100.0),
            b: p(600.0, 200.0),
        }; // (5,400) → (105,0)
        assert_eq!(trend.hit(&f, 55.0, 200.0), Some(Grab::Body)); // middle of the line
        assert_eq!(trend.hit(&f, 6.0, 399.0), Some(Grab::A)); // its start handle
        assert_eq!(trend.hit(&f, 300.0, 200.0), None); // far beyond its end

        let pos = new_position(Side::Long, p(0.0, 150.0), 10.0, 600.0);
        assert_eq!(pos.hit(&f, 50.0, 200.0), Some(Grab::Body));
        assert_eq!(pos.hit(&f, 5.0, f.y.map(140.0)), Some(Grab::Stop));
    }

    #[test]
    fn dragging_moves_the_right_part() {
        let original = Drawing::Rect {
            a: p(0.0, 100.0),
            b: p(60.0, 110.0),
        };
        let mut d = original.clone();
        d.drag(&original, Grab::Body, p(0.0, 100.0), p(120.0, 105.0));
        assert_eq!(
            d,
            Drawing::Rect {
                a: p(120.0, 105.0),
                b: p(180.0, 115.0)
            }
        );
        d.drag(&original, Grab::B, p(60.0, 110.0), p(240.0, 130.0));
        assert_eq!(
            d,
            Drawing::Rect {
                a: p(0.0, 100.0),
                b: p(240.0, 130.0)
            }
        );

        let original = new_position(Side::Long, p(0.0, 100.0), 2.0, 600.0);
        let mut d = original.clone();
        d.drag(&original, Grab::Target, p(0.0, 104.0), p(0.0, 110.0));
        let Drawing::Position { target, stop, .. } = d else {
            panic!()
        };
        assert_eq!((stop, target), (98.0, 110.0));
    }

    #[test]
    fn saved_as_json() {
        let d = Drawing::Fib {
            a: p(0.0, 1.0),
            b: p(60.0, 2.0),
        };
        let json = serde_json::to_string(&d).unwrap();
        assert!(json.contains(r#""kind":"fib""#));
        assert_eq!(serde_json::from_str::<Drawing>(&json).unwrap(), d);
    }
}
