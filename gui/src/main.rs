//! tickstream terminal: live candles from the tickstream database.
//! Run the collector first (in the main folder: `cargo run`), then here: `cargo run --release`.

mod data;
mod format;
mod palette;

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Local;
use gpui_kit::component::chart::{BarChart, CandlestickChart, LineChart};
use gpui_kit::component::{ActiveTheme, Theme, ThemeMode, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use data::{
    ChartCandle, CvdPoint, EXCHANGES, LargeTrade, PINNED, Selection, Shared, Snapshot, SpreadPoint,
    Timeframe,
};
use palette::{Palette, alpha, palette};

/// How the screener is ordered.
#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Volume, // most traded (in USDT, last minute) first
    Change, // biggest move (up or down) in 5 minutes first
    Name,
}

impl Sort {
    const ALL: [Sort; 3] = [Sort::Volume, Sort::Change, Sort::Name];

    fn label(self) -> &'static str {
        match self {
            Sort::Volume => "Vol",
            Sort::Change => "Move",
            Sort::Name => "A–Z",
        }
    }
}

/// The whole window.
struct Terminal {
    sort: Sort,
    shared: Arc<Mutex<Shared>>, // talks to the database thread
    wake: Sender<()>,           // "refresh now!"
    selection: Selection,
    snapshot: Option<Snapshot>,
    error: Option<String>,
    seen_version: u64,
    _poll: Task<()>, // keeps the polling loop alive as long as the window lives
}

impl Terminal {
    fn new(cx: &mut Context<Self>) -> Self {
        let url = std::env::var("DATABASE_URL")
            .unwrap_or_else(|_| "postgres://postgres:secret@localhost:5433/tickstream".to_string());

        let selection = Selection {
            symbol: "BTCUSDT".to_string(),
            exchange: "binance".to_string(),
            timeframe: Timeframe::M15,
        };
        let shared = Arc::new(Mutex::new(Shared {
            selection: selection.clone(),
            snapshot: None,
            error: None,
            version: 0,
        }));
        let wake = data::start(shared.clone(), url);

        // 4 times a second: did the database thread bring new data? Then redraw.
        let poll = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                if this.update(cx, |view, cx| view.pull(cx)).is_err() {
                    break; // window closed
                }
            }
        });

        Self {
            sort: Sort::Volume,
            shared,
            wake,
            selection,
            snapshot: None,
            error: None,
            seen_version: 0,
            _poll: poll,
        }
    }

    /// Copy new data from the database thread, if there is any.
    fn pull(&mut self, cx: &mut Context<Self>) {
        let shared = self.shared.lock().unwrap();
        if shared.version == self.seen_version {
            return;
        }
        self.seen_version = shared.version;
        self.snapshot = shared.snapshot.clone();
        self.error = shared.error.clone();
        drop(shared);
        cx.notify(); // ask gpui to call render() again
    }

    /// Change what we look at, and tell the database thread right away.
    fn select(&mut self, change: impl FnOnce(&mut Selection), cx: &mut Context<Self>) {
        change(&mut self.selection);
        self.shared.lock().unwrap().selection = self.selection.clone();
        let _ = self.wake.send(());
        cx.notify();
    }

    /// The snapshot, but only if it belongs to what's selected now.
    fn current(&self) -> Option<&Snapshot> {
        self.snapshot
            .as_ref()
            .filter(|s| s.selection == self.selection)
    }

    fn snap(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }

    fn candles(&self) -> Vec<ChartCandle> {
        self.current()
            .map(|s| s.candles.clone())
            .unwrap_or_default()
    }

    // ------------------------------------------------------------ top bar

    fn top_bar(&self, p: Palette, mono: &SharedString, cx: &mut Context<Self>) -> impl IntoElement {
        // One tab per symbol, with its live price
        let mut tabs = h_flex().h_full().gap_1();
        for &symbol in PINNED {
            let selected = symbol == self.selection.symbol;
            let row = self
                .snap()
                .and_then(|s| s.market(&self.selection.exchange, symbol));
            let (base, _) = split_symbol(symbol);

            tabs = tabs.child(
                h_flex()
                    .id(SharedString::from(format!("tab-{symbol}")))
                    .h_full()
                    .px_3()
                    .gap_2()
                    .cursor_pointer()
                    .border_b_2()
                    .border_color(if selected {
                        p.accent
                    } else {
                        alpha(p.accent, 0.0)
                    })
                    .hover(|d| d.bg(p.hover))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if selected { p.text } else { p.muted })
                            .child(base.to_string()),
                    )
                    .when_some(row, |d, r| {
                        d.child(
                            div()
                                .text_xs()
                                .font_family(mono.clone())
                                .text_color(p.trend(r.change_pct()))
                                .child(format::price(r.last)),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select(|s| s.symbol = symbol.to_string(), cx)
                    })),
            );
        }

        let exchange_ix = EXCHANGES
            .iter()
            .position(|e| *e == self.selection.exchange)
            .unwrap_or(0);
        let tf_ix = Timeframe::ALL
            .iter()
            .position(|tf| *tf == self.selection.timeframe)
            .unwrap_or(0);
        let tf_labels: Vec<&'static str> = Timeframe::ALL.iter().map(|tf| tf.label()).collect();

        h_flex()
            .h(px(40.))
            .flex_none()
            .px_3()
            .gap_4()
            .bg(p.panel)
            .border_b_1()
            .border_color(p.border)
            .child(
                h_flex()
                    .gap_2()
                    .child(div().size(px(10.)).rounded(px(2.)).bg(p.accent))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .child("tickstream"),
                    ),
            )
            .child(div().w(px(1.)).h(px(18.)).bg(p.border))
            .child(tabs)
            .child(div().flex_1())
            .child(self.segments(
                "exchange",
                &["Binance", "Bybit", "OKX"],
                exchange_ix,
                p,
                cx,
                |this, i, cx| this.select(|s| s.exchange = EXCHANGES[i].to_string(), cx),
            ))
            .child(
                self.segments("timeframe", &tf_labels, tf_ix, p, cx, |this, i, cx| {
                    this.select(|s| s.timeframe = Timeframe::ALL[i], cx)
                }),
            )
            .child(
                div()
                    .text_xs()
                    .font_family(mono.clone())
                    .text_color(p.muted)
                    .child(Local::now().format("%H:%M:%S").to_string()),
            )
    }

    /// A row of buttons where exactly one is selected.
    fn segments(
        &self,
        id: &'static str,
        labels: &[&'static str],
        selected: usize,
        p: Palette,
        cx: &mut Context<Self>,
        on_pick: impl Fn(&mut Self, usize, &mut Context<Self>) + Clone + 'static,
    ) -> impl IntoElement {
        let mut row = h_flex()
            .p(px(2.))
            .gap(px(2.))
            .rounded_md()
            .bg(p.background)
            .border_1()
            .border_color(p.border);
        for (i, label) in labels.iter().enumerate() {
            let on_pick = on_pick.clone();
            row = row.child(
                div()
                    .id(SharedString::from(format!("{id}-{i}")))
                    .px_2()
                    .py(px(2.))
                    .rounded_sm()
                    .text_xs()
                    .cursor_pointer()
                    .when(i == selected, |d| d.bg(p.selected).text_color(p.text))
                    .when(i != selected, |d| {
                        d.text_color(p.muted).hover(|d| d.text_color(p.text))
                    })
                    .child(*label)
                    .on_click(cx.listener(move |this, _, _, cx| on_pick(this, i, cx))),
            );
        }
        row
    }

    // ------------------------------------------------------------ widgets

    /// The pairs in screener order.
    fn sorted_symbols(&self) -> Vec<String> {
        let Some(snap) = self.snap() else {
            return PINNED.iter().map(|s| s.to_string()).collect();
        };
        let exchange = &self.selection.exchange;
        let mut symbols = snap.symbols.clone();
        // A number to sort by (bigger first); pairs without data go last
        let key = |symbol: &str| -> f64 {
            match snap.market(exchange, symbol) {
                Some(r) => match self.sort {
                    Sort::Volume => r.volume_1m * r.last,
                    Sort::Change => r.change_pct().abs(),
                    Sort::Name => 0.0,
                },
                None => -1.0,
            }
        };
        match self.sort {
            Sort::Name => symbols.sort(),
            _ => symbols.sort_by(|a, b| key(b).total_cmp(&key(a))),
        }
        symbols
    }

    /// Left: every pair with a sparkline. Scrolls; sorted by volume, move or name.
    fn screener(
        &self,
        p: Palette,
        mono: &SharedString,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let symbols = self.sorted_symbols();
        let count = symbols.len();
        let mut rows = v_flex();
        for symbol in symbols {
            let symbol = symbol.as_str();
            let symbol_owned = symbol.to_string();
            let selected = symbol == self.selection.symbol;
            let row = self
                .snap()
                .and_then(|s| s.market(&self.selection.exchange, symbol));
            let spark: Vec<f64> = self
                .snap()
                .map(|s| s.spark(symbol).to_vec())
                .unwrap_or_default();
            let change = row.map(|r| r.change_pct()).unwrap_or(0.0);
            let (base, quote) = split_symbol(symbol);

            rows =
                rows.child(
                    h_flex()
                        .id(SharedString::from(format!("scr-{symbol}")))
                        .px_3()
                        .py_2()
                        .gap_3()
                        .cursor_pointer()
                        .border_b_1()
                        .border_color(p.border)
                        .when(selected, |d| d.bg(p.selected))
                        .hover(|d| d.bg(p.hover))
                        .child(
                            v_flex()
                                .w(px(64.))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(base.to_string()),
                                )
                                .child(
                                    div().text_xs().text_color(p.faint).child(quote.to_string()),
                                ),
                        )
                        .child(div().w(px(84.)).h(px(28.)).child(sparkline(
                            symbol,
                            spark,
                            p.trend(change),
                        )))
                        .child(
                            v_flex()
                                .flex_1()
                                .items_end()
                                .font_family(mono.clone())
                                .child(div().text_sm().child(
                                    row.map(|r| format::price(r.last)).unwrap_or("—".into()),
                                ))
                                .child(div().text_xs().text_color(p.trend(change)).child(
                                    row.map(|_| format::percent(change)).unwrap_or_default(),
                                )),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let symbol = symbol_owned.clone();
                            this.select(|s| s.symbol = symbol, cx)
                        })),
                );
        }

        let sort_ix = Sort::ALL.iter().position(|s| *s == self.sort).unwrap_or(0);
        let sort_labels: Vec<&'static str> = Sort::ALL.iter().map(|s| s.label()).collect();

        widget(
            "Screener",
            format!(
                "{count} pairs · {}",
                exchange_name(&self.selection.exchange)
            ),
            p,
        )
        .flex_1()
        .min_h_0()
        .child(
            h_flex()
                .px_3()
                .py_1()
                .justify_between()
                .border_b_1()
                .border_color(p.border)
                .child(div().text_xs().text_color(p.faint).child("SORT"))
                .child(
                    self.segments("sort", &sort_labels, sort_ix, p, cx, |this, i, cx| {
                        this.sort = Sort::ALL[i];
                        cx.notify();
                    }),
                ),
        )
        .child(
            // id() + overflow_y_scroll(): the list scrolls with the mouse wheel / trackpad
            div()
                .id("screener-rows")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(rows),
        )
    }

    /// Centre: candles + volume.
    fn chart(&self, p: Palette, mono: &SharedString) -> impl IntoElement {
        let candles = self.candles();
        let (base, quote) = split_symbol(&self.selection.symbol);
        let last = candles.last().cloned();

        // Header line: pair, exchange, big price, OHLC of the newest candle
        let stat = |label: &'static str, value: String, color: Hsla| {
            h_flex()
                .gap_1()
                .child(div().text_color(p.faint).child(label))
                .child(div().text_color(color).child(value))
        };
        let header = h_flex()
            .px_3()
            .py_2()
            .gap_4()
            .border_b_1()
            .border_color(p.border)
            .child(
                h_flex()
                    .gap_2()
                    .items_baseline()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .child(format!("{base}/{quote}")),
                    )
                    .child(
                        div()
                            .px_1()
                            .rounded_sm()
                            .bg(alpha(p.accent, 0.15))
                            .text_color(p.accent)
                            .text_xs()
                            .child(format!(
                                "{} · {}",
                                exchange_name(&self.selection.exchange).to_uppercase(),
                                self.selection.timeframe.label()
                            )),
                    ),
            )
            .when_some(last.clone(), |d, k| {
                d.child(
                    div()
                        .text_lg()
                        .font_family(mono.clone())
                        .text_color(p.trend(k.close - k.open))
                        .child(format::price(k.close)),
                )
                .child(
                    h_flex()
                        .gap_3()
                        .text_xs()
                        .font_family(mono.clone())
                        .child(stat("O", format::price(k.open), p.text))
                        .child(stat("H", format::price(k.high), p.up))
                        .child(stat("L", format::price(k.low), p.down))
                        .child(stat("C", format::price(k.close), p.text))
                        .child(stat("V", format::volume(k.volume), p.text)),
                )
            });

        let body: AnyElement = if candles.is_empty() {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(p.muted)
                .child(if self.snapshot.is_none() {
                    "Loading…"
                } else {
                    "No candles yet. Is the collector running?"
                })
                .into_any_element()
        } else {
            let time_format = time_format(self.selection.timeframe);
            let tick_margin = (candles.len() / 8).max(1);
            let (up, down) = (p.up, p.down);

            v_flex()
                .flex_1()
                .min_h_0()
                .px_3()
                .pt_3()
                .child(
                    div().flex_1().min_h_0().child(
                        CandlestickChart::new(candles.clone())
                            .id("candles")
                            .appear(false)
                            .x(move |k: &ChartCandle| time_label(k, time_format))
                            .open(|k| k.open)
                            .high(|k| k.high)
                            .low(|k| k.low)
                            .close(|k| k.close)
                            .tick_margin(tick_margin)
                            .bullish(up)
                            .bearish(down),
                    ),
                )
                .child(
                    div()
                        .h(px(70.))
                        .flex_none()
                        .border_t_1()
                        .border_color(p.border)
                        .child(
                            BarChart::new(candles)
                                .id("volume")
                                .appear(false)
                                .band(move |k: &ChartCandle| time_label(k, time_format))
                                .value(|k| k.volume)
                                .fill(move |k: &ChartCandle, _, _, _| {
                                    alpha(if k.close >= k.open { up } else { down }, 0.55)
                                })
                                .label_axis(false)
                                .value_axis(false)
                                .grid(false)
                                .padding_inner(0.2),
                        ),
                )
                .into_any_element()
        };

        widget_plain(p).flex_1().min_h_0().child(header).child(body)
    }

    /// Right: the newest candles as a scrolling list ("tape").
    fn tape(&self, p: Palette, mono: &SharedString) -> impl IntoElement {
        let candles = self.candles();
        let recent: Vec<&ChartCandle> = candles.iter().rev().take(40).collect();
        let max_volume = recent.iter().map(|k| k.volume).fold(0.0_f64, f64::max);
        // The tape is narrow: never show the date, only the time
        let time_format = if self.selection.timeframe.seconds() < 60 {
            "%H:%M:%S"
        } else {
            "%H:%M"
        };

        let head = h_flex()
            .px_3()
            .py_1()
            .text_xs()
            .text_color(p.faint)
            .child(div().w(px(70.)).child("TIME"))
            .child(div().flex_1().text_right().child("PRICE"))
            .child(div().w(px(70.)).text_right().child("VOL"))
            .child(div().w(px(48.)).text_right().child("#"));

        let mut list = v_flex().font_family(mono.clone()).text_xs();
        for k in recent {
            let color = p.trend(k.close - k.open);
            let fill = if max_volume > 0.0 {
                (k.volume / max_volume) as f32
            } else {
                0.0
            };
            list =
                list.child(
                    div()
                        .relative()
                        .child(
                            // Volume bar behind the row
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .right_0()
                                .w(relative(fill))
                                .bg(alpha(color, 0.10)),
                        )
                        .child(
                            h_flex()
                                .px_3()
                                .py(px(3.))
                                .whitespace_nowrap()
                                .child(div().w(px(70.)).text_color(p.muted).child(
                                    k.ts.with_timezone(&Local).format(time_format).to_string(),
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .text_right()
                                        .text_color(color)
                                        .child(format::price(k.close)),
                                )
                                .child(
                                    div()
                                        .w(px(70.))
                                        .text_right()
                                        .child(format::volume(k.volume)),
                                )
                                .child(
                                    div()
                                        .w(px(48.))
                                        .text_right()
                                        .text_color(if k.trades == 0 { p.faint } else { p.muted })
                                        .child(if k.trades == 0 {
                                            // flat filler, or history without a trade count (OKX)
                                            "—".to_string()
                                        } else {
                                            k.trades.to_string()
                                        }),
                                ),
                        ),
                );
        }

        widget(
            "Tape",
            format!("last {}", self.selection.timeframe.label()),
            p,
        )
        .flex_1()
        .min_h_0()
        .child(head)
        .child(div().flex_1().min_h_0().overflow_hidden().child(list))
    }

    /// Bottom left: Bybit and OKX minus Binance, over time.
    fn spread(&self, p: Palette, mono: &SharedString) -> impl IntoElement {
        let points: Vec<SpreadPoint> = self.current().map(|s| s.spread.clone()).unwrap_or_default();
        let price = self
            .snap()
            .and_then(|s| s.market("binance", &self.selection.symbol))
            .map(|r| r.last);
        let last = points.last().cloned();

        // Spread in basis points (1 bp = 0.01%) — comparable across coins
        let bps = |d: f64| price.map(|pr| d / pr * 10_000.0).unwrap_or(0.0);

        let legend = |name: &'static str, color: Hsla, value: Option<f64>| {
            h_flex()
                .gap_2()
                .child(div().size(px(8.)).rounded_full().bg(color))
                .child(div().text_color(p.muted).child(name))
                .when_some(value, |d, v| {
                    d.child(
                        div()
                            .font_family(mono.clone())
                            .text_color(p.trend(v))
                            .child(format!("{} ({:+.1} bp)", format::diff(v), bps(v))),
                    )
                })
        };

        let body: AnyElement = if points.len() < 2 {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(p.muted)
                .child("Waiting for all three exchanges…")
                .into_any_element()
        } else {
            // Both lines share one y range, so they line up when drawn on top of each other
            let min = points
                .iter()
                .flat_map(|s| [s.bybit, s.okx])
                .fold(0.0_f64, f64::min);
            let max = points
                .iter()
                .flat_map(|s| [s.bybit, s.okx])
                .fold(0.0_f64, f64::max);
            let pad = ((max - min) * 0.1).max(0.01);
            let (min, max) = (min - pad, max + pad);

            let line =
                |id: &'static str, color: Hsla, pick: fn(&SpreadPoint) -> f64, axes: bool| {
                    LineChart::new(points.clone())
                        .id(id)
                        .appear(false)
                        .interactive(false)
                        .x(|s: &SpreadPoint| {
                            SharedString::from(
                                s.ts.with_timezone(&Local).format("%H:%M:%S").to_string(),
                            )
                        })
                        .y(pick)
                        .y_domain(min, max)
                        .stroke(color)
                        .linear()
                        .x_axis(axes)
                        .grid(axes)
                        .tick_margin((points.len() / 4).max(1))
                        .reference_line(0.0)
                };

            div()
                .flex_1()
                .min_h_0()
                .relative()
                .mx_3()
                .mb_2()
                .child(div().absolute().inset_0().child(line(
                    "spread-bybit",
                    p.bybit,
                    |s| s.bybit,
                    true,
                )))
                .child(div().absolute().inset_0().child(line(
                    "spread-okx",
                    p.okx,
                    |s| s.okx,
                    false,
                )))
                .into_any_element()
        };

        widget("Spread vs Binance", "last 3m".to_string(), p)
            .h(px(250.))
            .flex_none()
            .child(
                v_flex()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .text_xs()
                    .child(legend("Bybit", p.bybit, last.as_ref().map(|s| s.bybit)))
                    .child(legend("OKX", p.okx, last.as_ref().map(|s| s.okx))),
            )
            .child(body)
    }

    /// Centre, under the chart: CVD on all three exchanges for the selected pair.
    fn cvd(&self, p: Palette, mono: &SharedString) -> impl IntoElement {
        let points: Vec<CvdPoint> = self.current().map(|s| s.cvd.clone()).unwrap_or_default();
        let last = points.last().cloned();
        let (base, _) = split_symbol(&self.selection.symbol);
        let base = base.to_string();

        let legend = |name: &'static str, color: Hsla, value: Option<f64>| {
            h_flex()
                .gap_2()
                .child(div().size(px(8.)).rounded_full().bg(color))
                .child(div().text_color(p.muted).child(name))
                .when_some(value, |d, v| {
                    d.child(
                        div()
                            .font_family(mono.clone())
                            .text_color(p.trend(v))
                            .child(format!("{v:+.2} {base}")),
                    )
                })
        };

        let body: AnyElement = if points.len() < 2 {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .text_color(p.muted)
                .child("Collecting buy/sell volume…")
                .into_any_element()
        } else {
            // All three lines share one y range so they can be compared
            let values = || points.iter().flat_map(|c| [c.binance, c.bybit, c.okx]);
            let min = values().fold(0.0_f64, f64::min);
            let max = values().fold(0.0_f64, f64::max);
            let pad = ((max - min) * 0.1).max(1e-9);
            let (min, max) = (min - pad, max + pad);

            let line = |id: &'static str, color: Hsla, pick: fn(&CvdPoint) -> f64, axes: bool| {
                LineChart::new(points.clone())
                    .id(id)
                    .appear(false)
                    .interactive(false)
                    .x(|c: &CvdPoint| {
                        SharedString::from(c.ts.with_timezone(&Local).format("%H:%M").to_string())
                    })
                    .y(pick)
                    .y_domain(min, max)
                    .stroke(color)
                    .linear()
                    .x_axis(axes)
                    .grid(axes)
                    .tick_margin((points.len() / 6).max(1))
                    .reference_line(0.0)
            };
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .mx_3()
                .mb_2()
                .child(div().absolute().inset_0().child(line(
                    "cvd-binance",
                    p.accent,
                    |c| c.binance,
                    true,
                )))
                .child(div().absolute().inset_0().child(line(
                    "cvd-bybit",
                    p.bybit,
                    |c| c.bybit,
                    false,
                )))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(line("cvd-okx", p.okx, |c| c.okx, false)),
                )
                .into_any_element()
        };

        widget(
            "CVD · buy − sell volume",
            "last 30m · 10s steps".to_string(),
            p,
        )
        .h(px(210.))
        .flex_none()
        .child(
            h_flex()
                .px_3()
                .py_2()
                .gap_4()
                .text_xs()
                .child(legend(
                    "Binance",
                    p.accent,
                    last.as_ref().map(|c| c.binance),
                ))
                .child(legend("Bybit", p.bybit, last.as_ref().map(|c| c.bybit)))
                .child(legend("OKX", p.okx, last.as_ref().map(|c| c.okx))),
        )
        .child(body)
    }

    /// Right, under the tape: single trades worth $50k or more.
    fn large_trades(&self, p: Palette, mono: &SharedString) -> impl IntoElement {
        let trades: Vec<LargeTrade> = self.current().map(|s| s.large.clone()).unwrap_or_default();
        let biggest = trades
            .iter()
            .map(|t| t.price * t.qty)
            .fold(0.0_f64, f64::max);

        let mut list = v_flex().font_family(mono.clone()).text_xs();
        if trades.is_empty() {
            list = list.child(
                div()
                    .p_3()
                    .text_color(p.muted)
                    .font_family(SharedString::from(".SystemUIFont"))
                    .child("No trades ≥ $50k in the last 24h"),
            );
        }
        for t in trades {
            let usd = t.price * t.qty;
            let color = if t.side == "buy" { p.up } else { p.down };
            let dot = match t.exchange.as_str() {
                "bybit" => p.bybit,
                "okx" => p.okx,
                _ => p.accent,
            };
            // Bar width = size compared with the biggest trade in the list
            let share = if biggest > 0.0 {
                (usd / biggest) as f32
            } else {
                0.0
            };
            list = list.child(
                h_flex()
                    .relative()
                    .px_3()
                    .py(px(3.))
                    .gap_2()
                    .child(
                        div()
                            .absolute()
                            .right_0()
                            .top_0()
                            .bottom_0()
                            .w(relative(share * 0.6))
                            .bg(alpha(color, 0.12)),
                    )
                    .child(div().size(px(6.)).rounded_full().bg(dot))
                    .child(
                        div()
                            .w(px(58.))
                            .text_color(p.muted)
                            .child(t.ts.with_timezone(&Local).format("%H:%M:%S").to_string()),
                    )
                    .child(
                        div()
                            .w(px(32.))
                            .text_color(color)
                            .child(if t.side == "buy" { "BUY" } else { "SELL" }),
                    )
                    .child(div().flex_1().text_right().child(format::price(t.price)))
                    .child(
                        div()
                            .w(px(64.))
                            .text_right()
                            .text_color(color)
                            .child(format!("${}", format::volume(usd))),
                    ),
            );
        }

        widget("Large trades", "≥ $50k · 24h".to_string(), p)
            .h(px(300.))
            .flex_none()
            .child(
                div()
                    .id("large-rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(list),
            )
    }

    /// Bottom: the selected pair on every exchange.
    fn venues(&self, p: Palette, mono: &SharedString, cx: &mut Context<Self>) -> impl IntoElement {
        let symbol = &self.selection.symbol;
        let reference = self
            .snap()
            .and_then(|s| s.market("binance", symbol))
            .map(|r| r.last);

        let columns: [(&str, f32); 7] = [
            ("VENUE", 110.),
            ("LAST", 120.),
            ("VS BINANCE", 110.),
            ("5M", 80.),
            ("VOL 1M", 90.),
            ("TRADES 1M", 90.),
            ("UPDATED", 80.),
        ];
        let header = h_flex()
            .px_3()
            .py_1()
            .text_xs()
            .text_color(p.faint)
            .children(columns.iter().map(|(t, w)| div().w(px(*w)).child(*t)));

        let mut table = v_flex().child(header);
        for &exchange in EXCHANGES {
            let row = self.snap().and_then(|s| s.market(exchange, symbol));
            let selected = exchange == self.selection.exchange;
            let cell = |i: usize| div().w(px(columns[i].1));
            let dot = match exchange {
                "bybit" => p.bybit,
                "okx" => p.okx,
                _ => p.accent,
            };

            let mut line = h_flex()
                .id(SharedString::from(format!("venue-{exchange}")))
                .px_3()
                .py(px(5.))
                .border_t_1()
                .border_color(p.border)
                .cursor_pointer()
                .text_xs()
                .when(selected, |d| d.bg(p.selected))
                .hover(|d| d.bg(p.hover))
                .child(
                    cell(0).child(
                        h_flex()
                            .gap_2()
                            .child(div().size(px(6.)).rounded_full().bg(dot))
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(exchange_name(exchange)),
                            ),
                    ),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.select(|s| s.exchange = exchange.to_string(), cx)
                }));

            line = match row {
                Some(r) => {
                    let vs = reference
                        .filter(|_| exchange != "binance")
                        .map(|b| r.last - b);
                    line.font_family(mono.clone())
                        .child(cell(1).child(format::price(r.last)))
                        .child(
                            cell(2)
                                .text_color(vs.map(|d| p.trend(d)).unwrap_or(p.faint))
                                .child(vs.map(format::diff).unwrap_or("—".into())),
                        )
                        .child(
                            cell(3)
                                .text_color(p.trend(r.change_pct()))
                                .child(format::percent(r.change_pct())),
                        )
                        .child(cell(4).child(format::volume(r.volume_1m)))
                        .child(cell(5).child(r.trades_1m.to_string()))
                        .child(
                            cell(6)
                                .text_color(if r.age_secs < 3.0 { p.up } else { p.muted })
                                .child(format::age(r.age_secs)),
                        )
                }
                None => line.child(
                    div()
                        .text_color(p.faint)
                        .whitespace_nowrap()
                        .child("no data"),
                ),
            };
            table = table.child(line);
        }

        widget("Venues", symbol.clone(), p).flex_none().child(table)
    }

    fn status_bar(&self, p: Palette) -> impl IntoElement {
        let newest = self
            .snap()
            .and_then(|s| s.markets.iter().map(|m| m.age_secs).reduce(f64::min));
        let markets = self.snap().map(|s| s.markets.len()).unwrap_or(0);

        let (dot, text) = match (&self.error, newest) {
            (Some(e), _) => (p.down, e.clone()),
            (None, Some(age)) if age < 5.0 => (p.up, format!("LIVE · {markets} markets")),
            (None, Some(age)) => (
                p.down,
                format!("Collector stopped? newest candle {}", format::age(age)),
            ),
            (None, None) => (p.muted, "Connecting to database…".to_string()),
        };

        h_flex()
            .h(px(24.))
            .flex_none()
            .px_3()
            .justify_between()
            .bg(p.panel)
            .border_t_1()
            .border_color(p.border)
            .text_xs()
            .text_color(p.muted)
            .child(
                h_flex()
                    .gap_2()
                    .child(div().size(px(6.)).rounded_full().bg(dot))
                    .child(text),
            )
            .child("TimescaleDB · localhost:5433 · binance · bybit · okx")
    }
}

impl Render for Terminal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = palette();
        let mono = cx.theme().mono_font_family.clone();

        v_flex()
            .size_full()
            .bg(p.background)
            .text_color(p.text)
            .child(self.top_bar(p, &mono, cx))
            .child(
                // flex() (not h_flex) so the columns stretch to full height
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .p_2()
                    .gap_2()
                    .child(
                        v_flex()
                            .w(px(320.))
                            .flex_none()
                            .h_full()
                            .gap_2()
                            .child(self.screener(p, &mono, cx))
                            .child(self.spread(p, &mono)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .gap_2()
                            .child(self.chart(p, &mono))
                            .child(self.cvd(p, &mono))
                            .child(self.venues(p, &mono, cx)),
                    )
                    .child(
                        v_flex()
                            .w(px(300.))
                            .flex_none()
                            .h_full()
                            .gap_2()
                            .child(self.tape(p, &mono))
                            .child(self.large_trades(p, &mono)),
                    ),
            )
            .child(self.status_bar(p))
    }
}

// ---------------------------------------------------------------- helpers

/// A panel with a small title bar: "SCREENER            Binance · 5m"
fn widget(title: &'static str, info: String, p: Palette) -> Div {
    widget_plain(p).child(
        h_flex()
            .h(px(28.))
            .flex_none()
            .px_3()
            .justify_between()
            .bg(p.header)
            .border_b_1()
            .border_color(p.border)
            .text_xs()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.muted)
                    .child(title.to_uppercase()),
            )
            .child(div().text_color(p.faint).child(info)),
    )
}

/// A panel without a title bar.
fn widget_plain(p: Palette) -> Div {
    v_flex()
        .bg(p.panel)
        .border_1()
        .border_color(p.border)
        .rounded_md()
        .overflow_hidden()
}

/// A tiny line chart without axes.
fn sparkline(symbol: &str, closes: Vec<f64>, color: Hsla) -> AnyElement {
    if closes.len() < 2 {
        return div().into_any_element();
    }
    // Scale to this coin's own range, otherwise a line at 47,000 looks flat
    let min = closes.iter().cloned().fold(f64::MAX, f64::min);
    let max = closes.iter().cloned().fold(f64::MIN, f64::max);
    let pad = ((max - min) * 0.1).max(max.abs() * 1e-6);
    let indexed: Vec<(usize, f64)> = closes.into_iter().enumerate().collect();
    LineChart::new(indexed)
        .y_domain(min - pad, max + pad)
        .id(SharedString::from(format!("spark-{symbol}")))
        .appear(false)
        .interactive(false)
        .x(|(i, _): &(usize, f64)| SharedString::from(i.to_string()))
        .y(|(_, close)| *close)
        .stroke(color)
        .linear()
        .x_axis(false)
        .grid(false)
        .into_any_element()
}

fn time_format(tf: Timeframe) -> &'static str {
    tf.time_format()
}

fn time_label(k: &ChartCandle, format: &'static str) -> SharedString {
    SharedString::from(k.ts.with_timezone(&Local).format(format).to_string())
}

/// "BTCUSDT" → ("BTC", "USDT")
fn split_symbol(symbol: &str) -> (&str, &str) {
    symbol.split_at(symbol.len().saturating_sub(4))
}

fn exchange_name(exchange: &str) -> &'static str {
    match exchange {
        "binance" => "Binance",
        "bybit" => "Bybit",
        "okx" => "OKX",
        _ => "?",
    }
}

fn main() {
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);

            let bounds = Bounds::centered(None, size(px(1480.), px(900.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("tickstream".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |_, cx| cx.new(Terminal::new))
                .detach_and_log_err(cx);

            // Come to the front when started from the terminal
            cx.activate(true);

            // Quit when the window is closed
            cx.on_window_closed(|cx, _| cx.quit()).detach();
        });
}
