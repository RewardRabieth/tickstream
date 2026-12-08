//! tickstream web app (Leptos, compiled to WebAssembly).
//! Run: `trunk serve` in web/ (with the API running), then open http://127.0.0.1:8081

mod api;
mod chart;
mod format;
mod panels;

use std::cell::Cell;
use std::rc::Rc;

use futures::StreamExt;
use leptos::prelude::*;
use leptos::task::spawn_local;
use tickstream_chart::{Viewport, merge_live};
use tickstream_types::{Candle, EXCHANGES, Markets, Me, Spark, Timeframe, free};

use chart::Chart;

fn main() {
    console_error_panic_hook::set_once(); // Rust panics show up in the browser console
    leptos::mount::mount_to_body(App);
}

/// How long to wait between polls.
async fn sleep_ms(ms: u32) {
    gloo_timers::future::TimeoutFuture::new(ms).await;
}

#[component]
fn App() -> impl IntoView {
    // ---- what the user looks at
    let exchange = RwSignal::new("binance".to_string());
    let symbol = RwSignal::new("BTCUSDT".to_string());
    let timeframe = RwSignal::new(Timeframe::M15);

    // ---- data from the API
    let markets = RwSignal::new(None::<Markets>);
    let sparks = RwSignal::new(Vec::<Spark>::new());
    let candles = RwSignal::new(Vec::<Candle>::new());
    let viewport = RwSignal::new(Viewport::latest(0, 90.0));
    let live = RwSignal::new(false); // is the WebSocket connected?
    let error = RwSignal::new(None::<String>);

    // ---- who is using it, and what their plan includes
    let me = RwSignal::new(None::<Me>); // None = not logged in (or not known yet)
    spawn_local(async move { me.set(api::me().await) });
    let pro = Signal::derive(move || me.with(|m| m.as_ref().is_some_and(Me::is_pro)));
    // Is the chosen pair + timeframe outside the user's plan?
    let locked = Memo::new(move |_| {
        let in_free_plan = free::symbol(&symbol.get()) && free::timeframe(timeframe.get());
        !in_free_plan && !pro.get()
    });

    // Markets (prices, % change) every 2 seconds, sparklines every 5
    spawn_local(async move {
        loop {
            match api::markets().await {
                Ok(m) => {
                    markets.set(Some(m));
                    error.set(None);
                }
                Err(e) => error.set(Some(e)),
            }
            sleep_ms(2_000).await;
        }
    });
    spawn_local(async move {
        loop {
            let ex = exchange.get_untracked();
            if let Ok(s) = api::sparks(&ex).await {
                sparks.set(s);
            }
            sleep_ms(5_000).await;
        }
    });

    // Candles: whenever exchange / symbol / timeframe change, load history and then follow
    // the live feed. A "generation" number lets an old loop notice it has been replaced.
    let generation = Rc::new(Cell::new(0u64));
    Effect::new(move |_| {
        let (ex, sym, tf) = (exchange.get(), symbol.get(), timeframe.get());
        let is_locked = locked.get();
        let my_gen = generation.get() + 1;
        generation.set(my_gen);
        let current = {
            let generation = generation.clone();
            move || generation.get() == my_gen
        };

        candles.set(Vec::new());
        viewport.set(Viewport::latest(0, viewport.get_untracked().count));
        live.set(false);
        if is_locked {
            return; // not in the plan: the upgrade card is shown instead, nothing to load
        }

        // 1) history, reloaded every 30 s to correct anything the live merge missed
        {
            let (ex, sym, current) = (ex.clone(), sym.clone(), current.clone());
            spawn_local(async move {
                while current() {
                    if let Ok(cs) = api::candles(&ex, &sym, tf).await
                        && current()
                    {
                        candles.set(cs);
                    }
                    sleep_ms(30_000).await;
                }
            });
        }

        // 2) live 1-second candles merged into the series; reconnect if the feed drops
        spawn_local(async move {
            while current() {
                match api::live(&ex, &sym) {
                    Ok(mut feed) => {
                        live.set(true);
                        while let Some(c) = feed.next().await {
                            if !current() {
                                return; // the user picked something else: stop
                            }
                            candles.update(|series| {
                                merge_live(series, &c, tf.seconds());
                            });
                        }
                        live.set(false);
                    }
                    Err(e) => error.set(Some(e)),
                }
                sleep_ms(2_000).await; // wait a moment before reconnecting
            }
        });
    });

    let title = Signal::derive(move || {
        let s = symbol.get();
        let (base, quote) = split_symbol(&s);
        format!("{base}/{quote}")
    });
    let badge = Signal::derive(move || {
        format!(
            "{} · {}",
            exchange_name(&exchange.get()).to_uppercase(),
            timeframe.get()
        )
    });

    view! {
        <div class="app">
            <TopBar exchange timeframe live error me pro />
            <div class="main">
                <div class="col-left">
                    <Screener exchange symbol markets sparks pro />
                </div>
                <div class="col-center">
                    <Show when=move || !locked.get() fallback=move || view! { <Upgrade symbol timeframe me /> }>
                        <Chart candles viewport timeframe title badge symbol />
                    </Show>
                    <div class="bottom">
                        <panels::CvdPanel symbol pro />
                        <panels::SpreadPanel symbol markets pro />
                    </div>
                </div>
                <div class="col-right">
                    <panels::TapePanel candles timeframe />
                    <panels::LargeTradesPanel symbol pro />
                </div>
            </div>
        </div>
    }
}

#[component]
fn TopBar(
    exchange: RwSignal<String>,
    timeframe: RwSignal<Timeframe>,
    live: RwSignal<bool>,
    error: RwSignal<Option<String>>,
    me: RwSignal<Option<Me>>,
    pro: Signal<bool>,
) -> impl IntoView {
    let exchange_buttons = EXCHANGES
        .iter()
        .map(|&e| {
            view! {
                <button
                    class:active=move || exchange.get() == e
                    on:click=move |_| exchange.set(e.to_string())
                >
                    {exchange_name(e)}
                </button>
            }
        })
        .collect_view();
    let timeframe_buttons = Timeframe::ALL
        .into_iter()
        .map(|tf| {
            view! {
                <button
                    class:active=move || timeframe.get() == tf
                    class:locked=move || !pro.get() && !free::timeframe(tf)
                    title=move || (!pro.get() && !free::timeframe(tf)).then_some("Pro")
                    on:click=move |_| timeframe.set(tf)
                >
                    {tf.label()}
                </button>
            }
        })
        .collect_view();

    view! {
        <div class="topbar">
            <a class="logo" href="/"><i></i>"tickstream"</a>
            <div class="spacer"></div>
            <div class="seg">{exchange_buttons}</div>
            <div class="seg">{timeframe_buttons}</div>
            <div
                class="status"
                class:live=move || live.get() && error.get().is_none()
                class:down=move || error.get().is_some()
            >
                <i></i>
                {move || match (error.get(), live.get()) {
                    (Some(_), _) => "API unreachable".to_string(),
                    (None, true) => "Live".to_string(),
                    (None, false) => "Connecting…".to_string(),
                }}
            </div>
            <div class="account">
                {move || match me.get() {
                    Some(user) => view! {
                        <span class="plan">{user.plan.to_uppercase()}</span>
                        <span class="email">{user.email}</span>
                        <form method="post" action="/logout"><button>"Log out"</button></form>
                    }.into_any(),
                    None => view! {
                        <a href="/login">"Log in"</a>
                        <a class="signup" href="/register">"Sign up"</a>
                    }.into_any(),
                }}
            </div>
        </div>
    }
}

/// (symbol, Some((last price, % change)) if it has data, value traded in the last minute)
type ScreenerRow = (String, Option<(f64, f64)>, f64);

#[component]
fn Screener(
    exchange: RwSignal<String>,
    symbol: RwSignal<String>,
    markets: RwSignal<Option<Markets>>,
    sparks: RwSignal<Vec<Spark>>,
    pro: Signal<bool>,
) -> impl IntoView {
    // Rows sorted by last-minute traded value on the selected exchange
    let rows = move || {
        let ex = exchange.get();
        markets.with(|m| {
            let Some(m) = m else { return Vec::new() };
            let mut rows: Vec<ScreenerRow> = m
                .symbols
                .iter()
                .map(|s| {
                    let row = m.rows.iter().find(|r| r.exchange == ex && r.symbol == *s);
                    let value = row.map(|r| r.volume_1m * r.last).unwrap_or(-1.0);
                    (s.clone(), row.map(|r| (r.last, r.change_pct())), value)
                })
                .collect();
            rows.sort_by(|a, b| b.2.total_cmp(&a.2));
            rows
        })
    };

    view! {
        <div class="panel screener">
            <div class="panel-title">
                <b>"Screener"</b>
                <span>{move || format!("{} pairs · {}",
                    markets.with(|m| m.as_ref().map(|m| m.symbols.len()).unwrap_or(0)),
                    exchange_name(&exchange.get()))}</span>
            </div>
            <div class="rows">
                <For
                    each=rows
                    key=|(s, numbers, _)| format!("{s}{numbers:?}")
                    children=move |(s, numbers, _)| {
                        let (base, quote) = split_symbol(&s);
                        let (base, quote) = (base.to_string(), quote.to_string());
                        let change = numbers.map(|n| n.1).unwrap_or(0.0);
                        let trend = if change >= 0.0 { "up" } else { "down" };
                        let click_symbol = s.clone();
                        let selected_symbol = s.clone();
                        let spark_symbol = s.clone();
                        let is_free = free::symbol(&s);
                        view! {
                            <div
                                class="row"
                                class:selected=move || symbol.get() == selected_symbol
                                on:click=move |_| symbol.set(click_symbol.clone())
                            >
                                <div class="name">
                                    <b>{base}{move || (!pro.get() && !is_free).then(|| view! { <span class="pro-tag">"PRO"</span> })}</b>
                                    <small>{quote}</small>
                                </div>
                                {move || sparkline(sparks.with(|sp| {
                                    sp.iter().find(|x| x.symbol == spark_symbol).map(|x| x.closes.clone()).unwrap_or_default()
                                }), change >= 0.0)}
                                <div class="px">
                                    <div>{numbers.map(|n| format::price(n.0)).unwrap_or_else(|| "—".into())}</div>
                                    <div class=trend>{numbers.map(|_| format::percent(change)).unwrap_or_default()}</div>
                                </div>
                            </div>
                        }
                    }
                />
            </div>
        </div>
    }
}

/// Shown instead of the chart when the pair or timeframe isn't in the user's plan.
#[component]
fn Upgrade(
    symbol: RwSignal<String>,
    timeframe: RwSignal<Timeframe>,
    me: RwSignal<Option<Me>>,
) -> impl IntoView {
    let heading = move || {
        let s = symbol.get();
        if !free::symbol(&s) {
            let (base, quote) = split_symbol(&s);
            format!("{base}/{quote} is a Pro pair")
        } else {
            format!("{} candles are a Pro feature", timeframe.get())
        }
    };
    view! {
        <div class="panel chart upgrade">
            <div class="upgrade-card">
                <span class="pro-tag big">"PRO"</span>
                <h2>{heading}</h2>
                <p>"Free includes BTC, ETH, SOL, BNB and XRP on 1-minute to 1-hour charts, with order flow 15 minutes delayed."</p>
                <p>"Pro unlocks every pair, live 1-second candles, live CVD and large trades, and the cross-exchange spread."</p>
                <div class="upgrade-actions">
                    <a class="primary" href="/#pricing">"See Pro"</a>
                    {move || me.get().is_none().then(|| view! { <a href="/register">"Sign up free"</a> })}
                    <button on:click=move |_| { symbol.set("BTCUSDT".into()); timeframe.set(Timeframe::M15); }>
                        "Back to BTC 15m"
                    </button>
                </div>
            </div>
        </div>
    }
}

/// A tiny price line as SVG (no axes), scaled to its own min/max.
fn sparkline(closes: Vec<f64>, up: bool) -> impl IntoView {
    let points = if closes.len() < 2 {
        String::new()
    } else {
        let min = closes.iter().copied().fold(f64::INFINITY, f64::min);
        let max = closes.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let span = (max - min).max(max.abs() * 1e-6).max(1e-12);
        let n = (closes.len() - 1) as f64;
        closes
            .iter()
            .enumerate()
            .map(|(i, c)| {
                format!(
                    "{:.1},{:.1}",
                    i as f64 / n * 100.0,
                    28.0 - (c - min) / span * 26.0
                )
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let color = if up { "#19C3A0" } else { "#F0506E" };
    view! {
        <svg viewBox="0 0 100 30" preserveAspectRatio="none">
            <polyline points=points fill="none" stroke=color stroke-width="1.4" vector-effect="non-scaling-stroke"></polyline>
        </svg>
    }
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
