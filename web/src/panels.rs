//! The order-flow panels around the chart: CVD, cross-exchange spread, tape, large trades.

use std::future::Future;

use chrono::Local;
use leptos::prelude::*;
use leptos::task::spawn_local;
use tickstream_types::{Candle, CvdPoint, LargeTrade, Markets, SpreadPoint, Timeframe, free};

use crate::{api, exchange_name, format, sleep_ms, split_symbol};

const BINANCE: &str = "#8B7CFF";
const BYBIT: &str = "#F5B841";
const OKX: &str = "#5AA9FF";

/// Keep `target` filled with `fetch(symbol)`, refreshed every `every_ms`.
/// When the user picks another pair, the old data is cleared and the new pair loads at once.
fn poll<T, F, Fut>(symbol: RwSignal<String>, target: RwSignal<Option<T>>, every_ms: u32, fetch: F)
where
    T: Send + Sync + 'static,
    F: Fn(String) -> Fut + 'static,
    Fut: Future<Output = Result<T, String>> + 'static,
{
    spawn_local(async move {
        loop {
            let sym = symbol.get_untracked();
            if let Ok(data) = fetch(sym.clone()).await
                && symbol.get_untracked() == sym
            {
                target.set(Some(data));
            }
            // Wait in short steps so a change of pair is noticed within 200 ms
            let mut waited = 0;
            while waited < every_ms && symbol.get_untracked() == sym {
                sleep_ms(200).await;
                waited += 200;
            }
            if symbol.get_untracked() != sym {
                target.set(None); // show "loading" instead of the previous pair's numbers
            }
        }
    });
}

/// Several lines on one shared scale as SVG, with a dashed zero line if 0 is in range.
fn lines(series: Vec<(Vec<f64>, &'static str)>) -> impl IntoView {
    const W: f64 = 600.0;
    const H: f64 = 120.0;
    let values = series.iter().flat_map(|(v, _)| v.iter().copied());
    let (mut min, mut max) = values.fold((0.0f64, 0.0f64), |(lo, hi), v| (lo.min(v), hi.max(v)));
    if max - min < 1e-12 {
        (min, max) = (min - 1.0, max + 1.0);
    }
    let pad = (max - min) * 0.08;
    let (min, max) = (min - pad, max + pad);
    let y = move |v: f64| H - (v - min) / (max - min) * H;

    let polylines = series
        .into_iter()
        .filter(|(v, _)| v.len() >= 2)
        .map(|(v, color)| {
            let n = (v.len() - 1) as f64;
            let points = v
                .iter()
                .enumerate()
                .map(|(i, val)| format!("{:.1},{:.1}", i as f64 / n * W, y(*val)))
                .collect::<Vec<_>>()
                .join(" ");
            view! {
                <polyline points=points fill="none" stroke=color stroke-width="1.6"
                    vector-effect="non-scaling-stroke" stroke-linejoin="round"></polyline>
            }
        })
        .collect_view();
    let zero = format!("{:.1}", y(0.0));
    view! {
        <svg class="lines" viewBox="0 0 600 120" preserveAspectRatio="none">
            <line x1="0" x2="600" y1=zero.clone() y2=zero stroke="#2A323E" stroke-dasharray="4 4"
                vector-effect="non-scaling-stroke"></line>
            {polylines}
        </svg>
    }
}

fn signed(v: f64, decimals: usize) -> String {
    format!("{v:+.decimals$}").replace('-', "−")
}

fn up_down(v: f64) -> &'static str {
    if v >= 0.0 { "up" } else { "down" }
}

// ------------------------------------------------------------------ CVD

/// Free users: order flow only for the Free pairs, and 15 minutes late.
fn allowed(pro: Signal<bool>, symbol: &str) -> bool {
    pro.get_untracked() || free::symbol(symbol)
}

/// The panel's corner note: the window it shows, or the Free delay.
fn window_note(pro: Signal<bool>, live: &'static str) -> impl Fn() -> &'static str {
    move || {
        if pro.get() {
            live
        } else {
            "15 min delayed · live with Pro"
        }
    }
}

fn pro_only(text: &'static str) -> impl IntoView {
    view! {
        <div class="panel-empty locked-note">
            <span><span class="pro-tag">"PRO"</span>" "{text}" "<a href="/#pricing">"See Pro"</a></span>
        </div>
    }
}

#[component]
pub fn CvdPanel(symbol: RwSignal<String>, pro: Signal<bool>) -> impl IntoView {
    let data = RwSignal::new(None::<Vec<CvdPoint>>);
    poll(symbol, data, 10_000, move |sym| async move {
        if !allowed(pro, &sym) {
            return Err("pro".to_string());
        }
        api::cvd(&sym).await
    });

    let body = move || {
        let sym = symbol.get();
        if !pro.get() && !free::symbol(&sym) {
            return pro_only("Order flow for this pair is in Pro.").into_any();
        }
        let base = split_symbol(&sym).0.to_string();
        match data.get() {
            None => view! { <div class="panel-empty">"Loading…"</div> }.into_any(),
            Some(points) if points.len() < 2 => {
                view! { <div class="panel-empty">"Not enough trades yet"</div> }.into_any()
            }
            Some(points) => {
                let last = points.last().cloned().expect("checked above");
                let legend = [
                    ("Binance", last.binance, BINANCE),
                    ("Bybit", last.bybit, BYBIT),
                    ("OKX", last.okx, OKX),
                ]
                .into_iter()
                .map(|(name, v, color)| {
                    view! {
                        <span>
                            <i style=format!("background:{color}")></i>
                            {name}" "
                            <b class=up_down(v)>{format!("{} {base}", signed(v, 2))}</b>
                        </span>
                    }
                })
                .collect_view();
                let chart = lines(vec![
                    (points.iter().map(|p| p.binance).collect(), BINANCE),
                    (points.iter().map(|p| p.bybit).collect(), BYBIT),
                    (points.iter().map(|p| p.okx).collect(), OKX),
                ]);
                view! { <div class="legend">{legend}</div>{chart} }.into_any()
            }
        }
    };

    view! {
        <div class="panel cvd">
            <div class="panel-title"><b>"CVD · buy − sell volume"</b><span>{window_note(pro, "last 30m · 10s steps")}</span></div>
            <div class="panel-body">{body}</div>
        </div>
    }
}

// ------------------------------------------------------------------ spread

#[component]
pub fn SpreadPanel(
    symbol: RwSignal<String>,
    markets: RwSignal<Option<Markets>>,
    pro: Signal<bool>,
) -> impl IntoView {
    let data = RwSignal::new(None::<Vec<SpreadPoint>>);
    poll(symbol, data, 2_000, move |sym| async move {
        if !pro.get_untracked() {
            return Err("pro".to_string());
        }
        api::spread(&sym).await
    });

    // Binance's price, to express the spread in basis points (1 bp = 0.01%)
    let binance_price = move || {
        let sym = symbol.get();
        markets.get().and_then(|m| {
            m.rows
                .iter()
                .find(|r| r.exchange == "binance" && r.symbol == sym)
                .map(|r| r.last)
        })
    };

    let body = move || match (data.get(), binance_price()) {
        _ if !pro.get() => pro_only("The live cross-exchange spread is in Pro.").into_any(),
        (Some(points), Some(price)) if points.len() >= 2 && price > 0.0 => {
            let bps = |dollars: f64| dollars / price * 10_000.0;
            let last = points.last().cloned().expect("checked above");
            let row = |name: &'static str, dollars: f64, color: &'static str| {
                view! {
                    <div class="spread-row">
                        <span><i style=format!("background:{color}")></i>{name}</span>
                        <b class=up_down(dollars)>{format!("{} bp", signed(bps(dollars), 1))}</b>
                        <small>{format!("{} $", signed(dollars, if price < 10.0 { 5 } else { 2 }))}</small>
                    </div>
                }
            };
            let chart = lines(vec![
                (points.iter().map(|p| bps(p.bybit)).collect(), BYBIT),
                (points.iter().map(|p| bps(p.okx)).collect(), OKX),
            ]);
            view! {
                {row("Bybit", last.bybit, BYBIT)}
                {row("OKX", last.okx, OKX)}
                {chart}
            }
            .into_any()
        }
        (Some(_), _) => {
            view! { <div class="panel-empty">"Waiting for all three exchanges…"</div> }.into_any()
        }
        (None, _) => view! { <div class="panel-empty">"Loading…"</div> }.into_any(),
    };

    view! {
        <div class="panel spread">
            <div class="panel-title"><b>"Spread vs Binance"</b><span>"last 3m · 1s"</span></div>
            <div class="panel-body">{body}</div>
        </div>
    }
}

// ------------------------------------------------------------------ tape

/// The newest candles of the chart as a table, newest first.
#[component]
pub fn TapePanel(candles: RwSignal<Vec<Candle>>, timeframe: RwSignal<Timeframe>) -> impl IntoView {
    let rows = move || {
        let tf = timeframe.get();
        let fmt = if tf.seconds() < 60 {
            "%H:%M:%S"
        } else {
            "%H:%M"
        };
        candles.with(|cs| {
            cs.iter()
                .rev()
                .take(40)
                .map(|c| {
                    let delta = c.delta();
                    view! {
                        <tr>
                            <td class="faint">{c.ts.with_timezone(&Local).format(fmt).to_string()}</td>
                            <td class={if c.close >= c.open { "up" } else { "down" }}>{format::price(c.close)}</td>
                            <td>{format::volume(c.volume)}</td>
                            <td class=delta.map(up_down).unwrap_or("faint")>
                                {delta.map(|d| signed(d, if d.abs() >= 100.0 { 0 } else { 2 })).unwrap_or("—".into())}
                            </td>
                            <td class="faint">{if c.trades > 0 { c.trades.to_string() } else { "—".into() }}</td>
                        </tr>
                    }
                })
                .collect_view()
        })
    };
    view! {
        <div class="panel tape">
            <div class="panel-title"><b>"Tape"</b><span>{move || format!("{} candles", timeframe.get())}</span></div>
            <div class="table-scroll">
                <table>
                    <thead><tr><th>"Time"</th><th>"Price"</th><th>"Vol"</th><th>"Δ"</th><th>"#"</th></tr></thead>
                    <tbody>{rows}</tbody>
                </table>
            </div>
        </div>
    }
}

// ------------------------------------------------------------------ large trades

#[component]
pub fn LargeTradesPanel(symbol: RwSignal<String>, pro: Signal<bool>) -> impl IntoView {
    let data = RwSignal::new(None::<Vec<LargeTrade>>);
    poll(symbol, data, 3_000, move |sym| async move {
        if !allowed(pro, &sym) {
            return Err("pro".to_string());
        }
        api::large_trades(&sym).await
    });

    let rows = move || {
        match data.get() {
        _ if !pro.get() && !free::symbol(&symbol.get()) => view! {
            <tr><td colspan="5" class="faint">
                <span class="pro-tag">"PRO"</span>" Large trades for this pair are in Pro."
            </td></tr>
        }
        .into_any(),
        None => view! { <tr><td colspan="5" class="faint">"Loading…"</td></tr> }.into_any(),
        Some(trades) if trades.is_empty() => {
            view! { <tr><td colspan="5" class="faint">"No trades of $50k+ in 24 hours"</td></tr> }.into_any()
        }
        Some(trades) => trades
            .into_iter()
            .map(|t| {
                let usd = t.price * t.qty;
                let color = match t.exchange.as_str() {
                    "bybit" => BYBIT,
                    "okx" => OKX,
                    _ => BINANCE,
                };
                let side = if t.side == "buy" { "up" } else { "down" };
                view! {
                    <tr>
                        <td class="faint">{t.ts.with_timezone(&Local).format("%H:%M:%S").to_string()}</td>
                        <td><i class="ex" style=format!("background:{color}")></i>{exchange_name(&t.exchange)}</td>
                        <td class=side>{if t.side == "buy" { "BUY" } else { "SELL" }}</td>
                        <td>{format::price(t.price)}</td>
                        <td class=side><b>{dollars(usd)}</b></td>
                    </tr>
                }
            })
            .collect_view()
            .into_any(),
    }
    };
    view! {
        <div class="panel large">
            <div class="panel-title"><b>"Large trades"</b><span>{window_note(pro, "≥ $50k · 24h")}</span></div>
            <div class="table-scroll">
                <table>
                    <thead><tr><th>"Time"</th><th>"Venue"</th><th>"Side"</th><th>"Price"</th><th>"Size"</th></tr></thead>
                    <tbody>{rows}</tbody>
                </table>
            </div>
        </div>
    }
}

/// 52_310 → "$52k", 1_250_000 → "$1.25M"
fn dollars(usd: f64) -> String {
    if usd >= 1_000_000.0 {
        format!("${:.2}M", usd / 1_000_000.0)
    } else {
        format!("${:.0}k", usd / 1_000.0)
    }
}
