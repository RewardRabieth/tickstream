//! The candlestick chart: drawn by hand on an HTML canvas, using tickstream-chart for the math.
//!
//! Mouse: wheel = zoom (around the mouse), drag = pan, double-click = back to live.

use chrono::Local;
use leptos::prelude::*;
use tickstream_chart::{Scale, Viewport, decimals_for, nice_step, price_range, ticks};
use tickstream_types::{Candle, Timeframe};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

use crate::format;

// Colours (same as style.css)
const BG: &str = "#0D1117";
const GRID: &str = "#1B222C";
const TEXT: &str = "#8B95A5";
const FAINT: &str = "#5A6472";
const UP: &str = "#19C3A0";
const DOWN: &str = "#F0506E";
const CROSS: &str = "#5A6472";

// Layout in CSS pixels
const AXIS_W: f64 = 76.0; // price labels on the right
const AXIS_H: f64 = 22.0; // time labels at the bottom
const VOLUME_SHARE: f64 = 0.18; // bottom part of the plot used for volume bars

#[component]
pub fn Chart(
    candles: RwSignal<Vec<Candle>>,
    viewport: RwSignal<Viewport>,
    #[prop(into)] timeframe: Signal<Timeframe>,
    #[prop(into)] title: Signal<String>,
    #[prop(into)] badge: Signal<String>,
) -> impl IntoView {
    let canvas_ref = NodeRef::<leptos::html::Canvas>::new();
    let hover = RwSignal::new(None::<(f64, f64)>); // mouse position in the canvas
    let drag = StoredValue::new(None::<(f64, f64)>); // (mouse x at start, viewport end at start)
    let size_tick = RwSignal::new(0u32); // bumped on window resize → redraw

    // Redraw when the window size changes (and once shortly after the first layout)
    let _resize = window_event_listener(leptos::ev::resize, move |_| size_tick.update(|n| *n += 1));
    leptos::task::spawn_local(async move {
        gloo_timers::future::TimeoutFuture::new(30).await;
        size_tick.update(|n| *n += 1);
    });

    // Draw whenever something we read here changes
    Effect::new(move |_| {
        size_tick.track();
        let tf = timeframe.get();
        let mouse = hover.get();
        let mut v = viewport.get();
        candles.with(|cs| {
            v.clamp(cs.len()); // new candles: keep the view in bounds / following
            viewport.update_untracked(|old| *old = v);
            if let Some(canvas) = canvas_ref.get() {
                draw(&canvas, cs, &v, tf, mouse);
            }
        });
    });

    // Header: the hovered candle (or the newest) with its OHLC + volume
    let shown = move || {
        candles.with(|cs| {
            let v = viewport.get();
            let idx = hover
                .get()
                .and_then(|(x, _)| index_at(x, plot_width(&canvas_ref), &v))
                .filter(|i| *i < cs.len())
                .or(cs.len().checked_sub(1));
            idx.map(|i| cs[i].clone())
        })
    };

    let x_of = |ev: &web_sys::MouseEvent| (ev.offset_x() as f64, ev.offset_y() as f64);

    view! {
        <div class="panel chart">
            <div class="chart-head">
                <span class="pair">{move || title.get()}</span>
                <span class="badge">{move || badge.get()}</span>
                {move || shown().map(|c| {
                    let cls = if c.close >= c.open { "last up" } else { "last down" };
                    view! {
                        <span class=cls>{format::price(c.close)}</span>
                        <span class="ohlc">
                            <span><i>"O"</i>{format::price(c.open)}</span>
                            <span><i>"H"</i>{format::price(c.high)}</span>
                            <span><i>"L"</i>{format::price(c.low)}</span>
                            <span><i>"C"</i>{format::price(c.close)}</span>
                            <span><i>"V"</i>{format::volume(c.volume)}</span>
                            {c.delta().map(|d| view! {
                                <span class={if d >= 0.0 { "up" } else { "down" }}><i>"Δ"</i>{format!("{d:+.3}")}</span>
                            })}
                        </span>
                    }
                })}
            </div>
            <div
                class="chart-area"
                class:dragging=move || drag.with_value(|d| d.is_some())
                on:wheel=move |ev: web_sys::WheelEvent| {
                    ev.prevent_default();
                    let width = plot_width(&canvas_ref);
                    if width <= 0.0 { return; }
                    let anchor = ev.offset_x() as f64 / width;
                    let factor = if ev.delta_y() > 0.0 { 1.12 } else { 1.0 / 1.12 };
                    let len = candles.with_untracked(|c| c.len());
                    viewport.update(|v| v.zoom_at(factor, anchor, len));
                }
                on:mousedown=move |ev: web_sys::MouseEvent| {
                    let end = viewport.get_untracked().end;
                    drag.set_value(Some((ev.offset_x() as f64, end)));
                }
                on:mousemove=move |ev: web_sys::MouseEvent| {
                    let (x, y) = x_of(&ev);
                    if let Some((start_x, start_end)) = drag.get_value() {
                        // dragging right shows older candles
                        let v = viewport.get_untracked();
                        let per_candle = plot_width(&canvas_ref) / v.count;
                        if per_candle > 0.0 {
                            let len = candles.with_untracked(|c| c.len());
                            let target = start_end - (x - start_x) / per_candle;
                            viewport.update(|v| v.pan(target - v.end, len));
                        }
                    }
                    hover.set(Some((x, y)));
                }
                on:mouseup=move |_| drag.set_value(None)
                on:mouseleave=move |_| { drag.set_value(None); hover.set(None); }
                on:dblclick=move |_| {
                    let len = candles.with_untracked(|c| c.len());
                    viewport.set(Viewport::latest(len, viewport.get_untracked().count));
                }
            >
                <canvas node_ref=canvas_ref></canvas>
                <Show when=move || candles.with(|c| c.is_empty())>
                    <div class="empty">"Loading candles…"</div>
                </Show>
                <Show when=move || !viewport.get().follow>
                    <div class="hint">"Double-click to go back to live"</div>
                </Show>
            </div>
        </div>
    }
}

/// Width of the candle area (canvas width minus the price axis), in CSS pixels.
fn plot_width(canvas_ref: &NodeRef<leptos::html::Canvas>) -> f64 {
    canvas_ref
        .get_untracked()
        .map(|c| c.get_bounding_client_rect().width() - AXIS_W)
        .unwrap_or(0.0)
}

/// Which candle is under x (CSS pixels)?
fn index_at(x: f64, plot_w: f64, v: &Viewport) -> Option<usize> {
    if plot_w <= 0.0 || x < 0.0 || x > plot_w {
        return None;
    }
    let i = v.first() + x / plot_w * v.count;
    (i >= 0.0).then(|| i.floor() as usize)
}

/// Draw everything. Called from the Effect above.
fn draw(
    canvas: &HtmlCanvasElement,
    cs: &[Candle],
    v: &Viewport,
    tf: Timeframe,
    mouse: Option<(f64, f64)>,
) {
    // Size the drawing buffer to the element × screen density, so lines are sharp on Retina
    let rect = canvas.get_bounding_client_rect();
    let (w, h) = (rect.width(), rect.height());
    let dpr = web_sys::window()
        .map(|w| w.device_pixel_ratio())
        .unwrap_or(1.0);
    let (bw, bh) = ((w * dpr).round() as u32, (h * dpr).round() as u32);
    if canvas.width() != bw || canvas.height() != bh {
        canvas.set_width(bw);
        canvas.set_height(bh);
    }
    let Some(ctx) = canvas
        .get_context("2d")
        .ok()
        .flatten()
        .and_then(|c| c.dyn_into::<CanvasRenderingContext2d>().ok())
    else {
        return;
    };
    let _ = ctx.set_transform(dpr, 0.0, 0.0, dpr, 0.0, 0.0);

    ctx.set_fill_style_str(BG);
    ctx.fill_rect(0.0, 0.0, w, h);

    let plot_w = w - AXIS_W;
    let plot_h = h - AXIS_H;
    if plot_w <= 10.0 || plot_h <= 10.0 || cs.is_empty() {
        return;
    }
    let price_h = plot_h * (1.0 - VOLUME_SHARE);
    let vol_top = price_h + 4.0;

    let visible = v.visible(cs.len());
    let shown = &cs[visible.clone()];
    let Some((lo, hi)) = price_range(shown) else {
        return;
    };
    let y = Scale::new((lo, hi), (price_h - 6.0, 10.0));
    let max_vol = shown
        .iter()
        .map(|c| c.volume)
        .fold(0.0, f64::max)
        .max(1e-12);
    let vy = Scale::new((0.0, max_vol), (plot_h, vol_top));

    let per = plot_w / v.count; // pixels per candle
    let x_of = |i: usize| (i as f64 - v.first() + 0.5) * per; // centre of candle i

    // --- grid + price labels
    ctx.set_font("11px ui-monospace, SF Mono, Menlo, monospace");
    ctx.set_text_baseline("middle");
    ctx.set_text_align("left");
    let step = nice_step((hi - lo) / 6.0);
    let decimals = decimals_for(step);
    ctx.set_line_width(1.0);
    for t in ticks(lo, hi, 6) {
        let py = crisp(y.map(t));
        ctx.set_stroke_style_str(GRID);
        line(&ctx, 0.0, py, plot_w, py);
        ctx.set_fill_style_str(TEXT);
        let _ = ctx.fill_text(&format!("{t:.decimals$}"), plot_w + 8.0, py);
    }

    // --- time labels: one every ~110 px, on round candle positions
    let every = ((110.0 / per).ceil() as usize).max(1);
    ctx.set_text_align("center");
    ctx.set_text_baseline("top");
    let fmt = match tf {
        Timeframe::S1 | Timeframe::S5 | Timeframe::S15 => "%H:%M:%S",
        Timeframe::H1 => "%d %b %H:%M",
        _ => "%H:%M",
    };
    for i in visible.clone().filter(|i| i % every == 0) {
        let px = crisp(x_of(i));
        ctx.set_stroke_style_str(GRID);
        line(&ctx, px, 0.0, px, plot_h);
        ctx.set_fill_style_str(FAINT);
        let label = cs[i].ts.with_timezone(&Local).format(fmt).to_string();
        let _ = ctx.fill_text(&label, px, plot_h + 5.0);
    }

    // --- volume bars, then candles
    let body_w = (per * 0.7).clamp(1.0, 24.0);
    for i in visible.clone() {
        let c = &cs[i];
        let color = if c.close >= c.open { UP } else { DOWN };
        let cx = x_of(i);

        ctx.set_global_alpha(0.35);
        ctx.set_fill_style_str(color);
        let top = vy.map(c.volume);
        ctx.fill_rect(cx - body_w / 2.0, top, body_w, plot_h - top);
        ctx.set_global_alpha(1.0);

        // wick
        ctx.set_stroke_style_str(color);
        line(&ctx, crisp(cx), y.map(c.high), crisp(cx), y.map(c.low));
        // body (at least 1 px tall, so flat candles are visible)
        let (top, bottom) = (y.map(c.open.max(c.close)), y.map(c.open.min(c.close)));
        ctx.fill_rect(cx - body_w / 2.0, top, body_w, (bottom - top).max(1.0));
    }

    // --- price axis background line
    ctx.set_stroke_style_str(GRID);
    line(&ctx, crisp(plot_w), 0.0, crisp(plot_w), h);

    // --- last price: dashed line + label
    if let Some(last) = cs.last() {
        let color = if last.close >= last.open { UP } else { DOWN };
        let py = crisp(y.map(last.close));
        ctx.set_stroke_style_str(color);
        dashed(&ctx, &[3.0, 3.0]);
        line(&ctx, 0.0, py, plot_w, py);
        dashed(&ctx, &[]);
        axis_label(
            &ctx,
            &format::price(last.close),
            plot_w,
            py,
            AXIS_W,
            color,
            "#06110E",
        );
    }

    // --- crosshair
    if let Some((mx, my)) = mouse.filter(|(mx, my)| *mx <= plot_w && *my <= plot_h) {
        ctx.set_stroke_style_str(CROSS);
        dashed(&ctx, &[4.0, 4.0]);
        let snapped = index_at(mx, plot_w, v).filter(|i| *i < cs.len());
        let cx = snapped.map(x_of).unwrap_or(mx);
        line(&ctx, crisp(cx), 0.0, crisp(cx), plot_h);
        line(&ctx, 0.0, crisp(my), plot_w, crisp(my));
        dashed(&ctx, &[]);
        if my <= price_h {
            let price = y.invert(my);
            axis_label(
                &ctx,
                &format!("{price:.prec$}", prec = decimals + 1),
                plot_w,
                my,
                AXIS_W,
                "#2A3442",
                "#E6EAF0",
            );
        }
        if let Some(i) = snapped {
            let label = cs[i].ts.with_timezone(&Local).format(fmt).to_string();
            ctx.set_font("11px ui-monospace, SF Mono, Menlo, monospace");
            let tw = ctx.measure_text(&label).map(|m| m.width()).unwrap_or(60.0) + 12.0;
            ctx.set_fill_style_str("#2A3442");
            ctx.fill_rect(cx - tw / 2.0, plot_h + 1.0, tw, AXIS_H - 2.0);
            ctx.set_fill_style_str("#E6EAF0");
            ctx.set_text_align("center");
            ctx.set_text_baseline("top");
            let _ = ctx.fill_text(&label, cx, plot_h + 5.0);
        }
    }
}

/// A box on the price axis with text in it.
fn axis_label(
    ctx: &CanvasRenderingContext2d,
    text: &str,
    x: f64,
    y: f64,
    w: f64,
    bg: &str,
    fg: &str,
) {
    ctx.set_fill_style_str(bg);
    ctx.fill_rect(x, y - 9.0, w, 18.0);
    ctx.set_fill_style_str(fg);
    ctx.set_text_align("left");
    ctx.set_text_baseline("middle");
    let _ = ctx.fill_text(text, x + 8.0, y);
}

fn line(ctx: &CanvasRenderingContext2d, x0: f64, y0: f64, x1: f64, y1: f64) {
    ctx.begin_path();
    ctx.move_to(x0, y0);
    ctx.line_to(x1, y1);
    ctx.stroke();
}

fn dashed(ctx: &CanvasRenderingContext2d, pattern: &[f64]) {
    let arr = js_sys::Array::new();
    for p in pattern {
        arr.push(&JsValue::from_f64(*p));
    }
    let _ = ctx.set_line_dash(&arr);
}

/// 1-px lines look sharp only on half pixels.
fn crisp(v: f64) -> f64 {
    v.floor() + 0.5
}
