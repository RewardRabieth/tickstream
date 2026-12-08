//! The candlestick chart: drawn by hand on an HTML canvas, using tickstream-chart for the math.
//!
//! Mouse: wheel = zoom (around the mouse), drag = pan, double-click = back to live.
//! Drawing tools (toolbar on the left): click to place, drag a drawing or its handles to
//! change it, Delete removes the selected drawing, Esc cancels. Drawings are saved per pair.

use chrono::Local;
use leptos::prelude::*;
use tickstream_chart::drawings::{
    Drawing, Frame, Grab, Point, Side, Tool, fib_prices, new_position, pct, risk_reward,
};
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
const ACCENT: &str = "#8B7CFF";
const UP_ZONE: &str = "rgba(25,195,160,0.16)";
const DOWN_ZONE: &str = "rgba(240,80,110,0.16)";
const ACCENT_ZONE: &str = "rgba(139,124,255,0.10)";

// Layout in CSS pixels
const AXIS_W: f64 = 76.0; // price labels on the right
const AXIS_H: f64 = 22.0; // time labels at the bottom
const VOLUME_SHARE: f64 = 0.18; // bottom part of the plot used for volume bars

/// A drawing being dragged: which one, which part, how it looked, where the drag began.
#[derive(Clone)]
struct Edit {
    index: usize,
    grab: Grab,
    original: Drawing,
    from: Point,
}

#[component]
pub fn Chart(
    candles: RwSignal<Vec<Candle>>,
    viewport: RwSignal<Viewport>,
    #[prop(into)] timeframe: Signal<Timeframe>,
    #[prop(into)] title: Signal<String>,
    #[prop(into)] badge: Signal<String>,
    /// The pair shown: drawings are saved per pair.
    #[prop(into)]
    symbol: Signal<String>,
) -> impl IntoView {
    let canvas_ref = NodeRef::<leptos::html::Canvas>::new();
    let hover = RwSignal::new(None::<(f64, f64)>); // mouse position in the canvas
    let drag = StoredValue::new(None::<(f64, f64)>); // panning: (mouse x at start, viewport end at start)
    let size_tick = RwSignal::new(0u32); // bumped on window resize → redraw

    // ---- drawing tools
    let tool = RwSignal::new(Tool::Cursor);
    let drawings = RwSignal::new(Vec::<Drawing>::new());
    let selected = RwSignal::new(None::<usize>);
    let pending = RwSignal::new(None::<(Point, (f64, f64))>); // first click of a 2-point tool
    let edit = StoredValue::new(None::<Edit>);
    let saved_for = StoredValue::new(String::new()); // the pair `drawings` belongs to

    // Load the pair's drawings when the pair changes; save whenever they change
    Effect::new(move |_| {
        let s = symbol.get();
        saved_for.set_value(s.clone());
        drawings.set(storage::load(&s));
        selected.set(None);
        pending.set(None);
    });
    Effect::new(move |_| {
        drawings.with(|d| storage::save(&saved_for.get_value(), d));
    });

    // Keyboard: Delete removes the selected drawing, Esc cancels / deselects
    let _keys = window_event_listener(leptos::ev::keydown, move |ev| match ev.key().as_str() {
        "Delete" | "Backspace" => {
            if let Some(i) = selected.get_untracked() {
                ev.prevent_default();
                drawings.update(|d| {
                    if i < d.len() {
                        d.remove(i);
                    }
                });
                selected.set(None);
            }
        }
        "Escape" => {
            pending.set(None);
            selected.set(None);
            tool.set(Tool::Cursor);
        }
        _ => {}
    });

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
        let sel = selected.get();
        let first_click = pending.get();
        let active_tool = tool.get();
        let mut v = viewport.get();
        candles.with(|cs| {
            v.clamp(cs.len()); // new candles: keep the view in bounds / following
            viewport.update_untracked(|old| *old = v);
            let Some(canvas) = canvas_ref.get() else {
                return;
            };
            drawings.with(|ds| {
                // The drawing being placed follows the mouse until the second click
                let preview = first_click.zip(mouse).and_then(|((a, _), (mx, my))| {
                    let f = frame(&canvas, cs, &v, tf)?;
                    active_tool.make(a, f.point(mx, my))
                });
                draw(&canvas, cs, &v, tf, mouse, ds, sel, preview.as_ref());
            });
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

    // The current pixel ↔ chart mapping (for mouse handling)
    let current_frame = move || {
        let canvas = canvas_ref.get_untracked()?;
        let v = viewport.get_untracked();
        let tf = timeframe.get_untracked();
        candles.with_untracked(|cs| frame(&canvas, cs, &v, tf))
    };

    // Add a drawing, select it, go back to the cursor
    let add = move |d: Drawing| {
        drawings.update(|ds| ds.push(d));
        selected.set(Some(drawings.with_untracked(|ds| ds.len() - 1)));
        tool.set(Tool::Cursor);
        pending.set(None);
    };

    let on_mousedown = move |ev: web_sys::MouseEvent| {
        let (x, y) = (ev.offset_x() as f64, ev.offset_y() as f64);
        let start_pan = move || drag.set_value(Some((x, viewport.get_untracked().end)));
        let Some(f) = current_frame().filter(|f| x <= f.width && y <= f.height) else {
            start_pan();
            return;
        };
        let here = f.point(x, y);
        match tool.get_untracked() {
            Tool::Cursor => {
                // Topmost drawing under the mouse (the last one drawn is on top)
                let hit = drawings.with_untracked(|ds| {
                    ds.iter()
                        .enumerate()
                        .rev()
                        .find_map(|(i, d)| d.hit(&f, x, y).map(|g| (i, g, d.clone())))
                });
                match hit {
                    Some((index, grab, original)) => {
                        selected.set(Some(index));
                        edit.set_value(Some(Edit {
                            index,
                            grab,
                            original,
                            from: here,
                        }));
                    }
                    None => {
                        selected.set(None);
                        start_pan();
                    }
                }
            }
            Tool::HLine => add(Drawing::HLine { price: here.price }),
            t @ (Tool::Long | Tool::Short) => {
                let side = if t == Tool::Long {
                    Side::Long
                } else {
                    Side::Short
                };
                let risk = (f.y.d1 - f.y.d0).abs() * 0.05; // 5% of the visible price range
                add(new_position(side, here, risk, 20.0 * f.step));
            }
            two_point => match pending.get_untracked() {
                // second click: finish
                Some((a, _)) => {
                    if let Some(d) = two_point.make(a, here) {
                        add(d);
                    }
                }
                // first click: remember where it started
                None => pending.set(Some((here, (x, y)))),
            },
        }
    };

    let on_mousemove = move |ev: web_sys::MouseEvent| {
        let (x, y) = (ev.offset_x() as f64, ev.offset_y() as f64);
        if let Some(e) = edit.get_value() {
            if let Some(f) = current_frame() {
                let to = f.point(x, y);
                drawings.update(|ds| {
                    if let Some(d) = ds.get_mut(e.index) {
                        d.drag(&e.original, e.grab, e.from, to);
                    }
                });
            }
        } else if let Some((start_x, start_end)) = drag.get_value() {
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
    };

    let on_mouseup = move |ev: web_sys::MouseEvent| {
        let (x, y) = (ev.offset_x() as f64, ev.offset_y() as f64);
        // Press-drag-release with a 2-point tool also works (not just click, click)
        if let Some((a, (sx, sy))) = pending.get_untracked()
            && (x - sx).hypot(y - sy) > 6.0
            && let Some(f) = current_frame()
            && let Some(d) = tool.get_untracked().make(a, f.point(x, y))
        {
            add(d);
        }
        edit.set_value(None);
        drag.set_value(None);
    };

    let clear_all = move |_| {
        let n = drawings.with_untracked(|d| d.len());
        if n == 0 {
            return;
        }
        let ok = web_sys::window()
            .and_then(|w| {
                w.confirm_with_message(&format!("Delete all {n} drawings on this pair?"))
                    .ok()
            })
            .unwrap_or(false);
        if ok {
            drawings.set(Vec::new());
            selected.set(None);
        }
    };

    let tool_button = move |t: Tool, label: &'static str, icon: AnyView| {
        view! {
            <button
                class:active=move || tool.get() == t
                title=label
                on:click=move |_| {
                    pending.set(None);
                    tool.set(if tool.get_untracked() == t { Tool::Cursor } else { t });
                }
            >
                {icon}
            </button>
        }
    };

    let hint = move || match (tool.get(), pending.get().is_some()) {
        (Tool::Cursor, _) => None,
        (Tool::HLine, _) => Some("Click to place a horizontal line · Esc to cancel"),
        (Tool::Long, _) => Some("Click at the entry price · drag the stop and target afterwards"),
        (Tool::Short, _) => Some("Click at the entry price · drag the stop and target afterwards"),
        (_, false) => Some("Click the first point · Esc to cancel"),
        (_, true) => Some("Click the second point · Esc to cancel"),
    };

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
            <div class="chart-body">
                <div class="toolbar">
                    {tool_button(Tool::Cursor, "Select and move (Esc)", icons::cursor())}
                    <div class="sep"></div>
                    {tool_button(Tool::HLine, "Horizontal line", icons::hline())}
                    {tool_button(Tool::Trend, "Trend line", icons::trend())}
                    {tool_button(Tool::Fib, "Fibonacci retracement", icons::fib())}
                    {tool_button(Tool::Rect, "Rectangle (zone)", icons::rect())}
                    <div class="sep"></div>
                    {tool_button(Tool::Long, "Long position", icons::long())}
                    {tool_button(Tool::Short, "Short position", icons::short())}
                    <div class="grow"></div>
                    <button title="Delete all drawings on this pair" on:click=clear_all>{icons::trash()}</button>
                </div>
                <div
                    class="chart-area"
                    class:dragging=move || drag.with_value(|d| d.is_some())
                    class:drawing=move || tool.get() != Tool::Cursor
                    on:wheel=move |ev: web_sys::WheelEvent| {
                        ev.prevent_default();
                        let width = plot_width(&canvas_ref);
                        if width <= 0.0 { return; }
                        let anchor = ev.offset_x() as f64 / width;
                        let factor = if ev.delta_y() > 0.0 { 1.12 } else { 1.0 / 1.12 };
                        let len = candles.with_untracked(|c| c.len());
                        viewport.update(|v| v.zoom_at(factor, anchor, len));
                    }
                    on:mousedown=on_mousedown
                    on:mousemove=on_mousemove
                    on:mouseup=on_mouseup
                    on:mouseleave=move |_| { drag.set_value(None); edit.set_value(None); hover.set(None); }
                    on:dblclick=move |_| {
                        if tool.get_untracked() != Tool::Cursor { return; }
                        let len = candles.with_untracked(|c| c.len());
                        viewport.set(Viewport::latest(len, viewport.get_untracked().count));
                    }
                >
                    <canvas node_ref=canvas_ref></canvas>
                    <Show when=move || candles.with(|c| c.is_empty())>
                        <div class="empty">"Loading candles…"</div>
                    </Show>
                    {move || match hint() {
                        Some(text) => view! { <div class="hint tool-hint">{text}</div> }.into_any(),
                        None => view! {
                            <Show when=move || !viewport.get().follow>
                                <div class="hint">"Double-click to go back to live"</div>
                            </Show>
                        }.into_any(),
                    }}
                </div>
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

/// How time and price map to pixels right now. `height` is the price area (without volume).
/// The candle series has no gaps, so candle i starts at t0 + i × step.
fn frame(canvas: &HtmlCanvasElement, cs: &[Candle], v: &Viewport, tf: Timeframe) -> Option<Frame> {
    let rect = canvas.get_bounding_client_rect();
    let plot_w = rect.width() - AXIS_W;
    let plot_h = rect.height() - AXIS_H;
    if plot_w <= 10.0 || plot_h <= 10.0 || cs.is_empty() {
        return None;
    }
    let price_h = plot_h * (1.0 - VOLUME_SHARE);
    let (lo, hi) = price_range(&cs[v.visible(cs.len())])?;
    Some(Frame {
        t0: cs[0].ts.timestamp() as f64,
        step: tf.seconds() as f64,
        first: v.first(),
        per: plot_w / v.count,
        y: Scale::new((lo, hi), (price_h - 6.0, 10.0)),
        width: plot_w,
        height: price_h,
    })
}

/// Draw everything. Called from the Effect above.
#[allow(clippy::too_many_arguments)]
fn draw(
    canvas: &HtmlCanvasElement,
    cs: &[Candle],
    v: &Viewport,
    tf: Timeframe,
    mouse: Option<(f64, f64)>,
    drawings: &[Drawing],
    selected: Option<usize>,
    preview: Option<&Drawing>,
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

    let Some(f) = frame(canvas, cs, v, tf) else {
        return;
    };
    let (plot_w, plot_h, price_h) = (f.width, h - AXIS_H, f.height);
    let vol_top = price_h + 4.0;

    let visible = v.visible(cs.len());
    let shown = &cs[visible.clone()];
    let (lo, hi) = (f.y.d0, f.y.d1);
    let y = f.y;
    let max_vol = shown
        .iter()
        .map(|c| c.volume)
        .fold(0.0, f64::max)
        .max(1e-12);
    let vy = Scale::new((0.0, max_vol), (plot_h, vol_top));

    let per = f.per; // pixels per candle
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

    // --- drawings (kept inside the price area)
    ctx.save();
    ctx.begin_path();
    ctx.rect(0.0, 0.0, plot_w, price_h);
    ctx.clip();
    for (i, d) in drawings.iter().enumerate() {
        paint(&ctx, &f, d, selected == Some(i));
    }
    if let Some(d) = preview {
        ctx.set_global_alpha(0.7);
        paint(&ctx, &f, d, false);
        ctx.set_global_alpha(1.0);
    }
    ctx.restore();
    // price labels of horizontal lines sit on the axis, outside the clip
    for d in drawings {
        if let Drawing::HLine { price } = d {
            let py = y.map(*price);
            if (0.0..=price_h).contains(&py) {
                axis_label(
                    &ctx,
                    &format::price(*price),
                    plot_w,
                    py,
                    AXIS_W,
                    ACCENT,
                    "#0B0A17",
                );
            }
        }
    }

    // --- crosshair
    if let Some((mx, my)) = mouse.filter(|(mx, my)| *mx <= plot_w && *my <= plot_h) {
        ctx.set_stroke_style_str(CROSS);
        ctx.set_line_width(1.0);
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

/// Paint one drawing; a selected one is thicker and shows its handles.
fn paint(ctx: &CanvasRenderingContext2d, f: &Frame, d: &Drawing, selected: bool) {
    ctx.set_line_width(if selected { 2.0 } else { 1.4 });
    ctx.set_stroke_style_str(ACCENT);
    ctx.set_font("11px ui-monospace, SF Mono, Menlo, monospace");
    ctx.set_text_baseline("bottom");
    ctx.set_text_align("left");

    match d {
        Drawing::HLine { price } => {
            let py = f.y.map(*price);
            line(ctx, 0.0, py, f.width, py);
        }
        Drawing::Trend { a, b } => {
            let ((x0, y0), (x1, y1)) = (f.px(*a), f.px(*b));
            line(ctx, x0, y0, x1, y1);
        }
        Drawing::Rect { a, b } => {
            let ((x0, y0), (x1, y1)) = (f.px(*a), f.px(*b));
            ctx.set_fill_style_str(ACCENT_ZONE);
            ctx.fill_rect(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs());
            ctx.stroke_rect(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs());
        }
        Drawing::Fib { a, b } => {
            let (x0, x1) = (f.x(a.t).min(f.x(b.t)), f.x(a.t).max(f.x(b.t)));
            // faint diagonal from start to end
            ctx.set_global_alpha(0.5);
            dashed(ctx, &[4.0, 4.0]);
            let ((ax, ay), (bx, by)) = (f.px(*a), f.px(*b));
            line(ctx, ax, ay, bx, by);
            dashed(ctx, &[]);
            ctx.set_global_alpha(1.0);
            let levels = fib_prices(a.price, b.price);
            // bands between levels, alternating
            for (i, pair) in levels.windows(2).enumerate() {
                let (ya, yb) = (f.y.map(pair[0].1), f.y.map(pair[1].1));
                ctx.set_fill_style_str(if i % 2 == 0 {
                    ACCENT_ZONE
                } else {
                    "rgba(90,169,255,0.07)"
                });
                ctx.fill_rect(x0, ya.min(yb), x1 - x0, (yb - ya).abs());
            }
            for (level, price) in levels {
                let py = f.y.map(price);
                line(ctx, x0, py, x1, py);
                ctx.set_fill_style_str(TEXT);
                let _ = ctx.fill_text(
                    &format!("{level}  {}", format::price(price)),
                    x0 + 4.0,
                    py - 2.0,
                );
            }
        }
        Drawing::Position {
            side,
            entry,
            stop,
            target,
            end_t,
        } => {
            let (x0, x1) = (f.x(entry.t), f.x(*end_t));
            let (ye, ys, yt) = (f.y.map(entry.price), f.y.map(*stop), f.y.map(*target));
            ctx.set_fill_style_str(UP_ZONE);
            ctx.fill_rect(x0, ye.min(yt), x1 - x0, (yt - ye).abs());
            ctx.set_fill_style_str(DOWN_ZONE);
            ctx.fill_rect(x0, ye.min(ys), x1 - x0, (ys - ye).abs());
            ctx.set_stroke_style_str(TEXT);
            line(ctx, x0, ye, x1, ye);

            // labels: target and stop with their distance, risk/reward on the entry line
            let label = |text: &str, py: f64, color: &str, above: bool| {
                ctx.set_fill_style_str(color);
                ctx.set_text_baseline(if above { "bottom" } else { "top" });
                let _ = ctx.fill_text(text, x0 + 6.0, if above { py - 3.0 } else { py + 3.0 });
            };
            let target_above = yt < ye;
            label(
                &format!(
                    "Target {}  {:+.2}%",
                    format::price(*target),
                    pct(entry.price, *target)
                ),
                yt,
                UP,
                target_above,
            );
            label(
                &format!(
                    "Stop {}  {:+.2}%",
                    format::price(*stop),
                    pct(entry.price, *stop)
                ),
                ys,
                DOWN,
                !target_above,
            );
            let side_name = if *side == Side::Long { "Long" } else { "Short" };
            let rr = risk_reward(entry.price, *stop, *target)
                .map(|r| format!("R:R {r:.2}"))
                .unwrap_or_default();
            label(
                &format!("{rr}  {side_name} {}", format::price(entry.price)),
                ye,
                "#E6EAF0",
                !target_above,
            );
        }
    }

    if selected {
        for (_, (hx, hy)) in d.handles(f) {
            ctx.set_fill_style_str("#E6EAF0");
            ctx.fill_rect(hx - 4.0, hy - 4.0, 8.0, 8.0);
            ctx.set_stroke_style_str(ACCENT);
            ctx.set_line_width(1.5);
            ctx.stroke_rect(hx - 4.0, hy - 4.0, 8.0, 8.0);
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

/// Drawings are kept in the browser (localStorage), one list per pair.
mod storage {
    use tickstream_chart::drawings::Drawing;

    fn key(symbol: &str) -> String {
        format!("tickstream.drawings.{symbol}")
    }

    fn local() -> Option<web_sys::Storage> {
        web_sys::window()?.local_storage().ok().flatten()
    }

    pub fn load(symbol: &str) -> Vec<Drawing> {
        local()
            .and_then(|s| s.get_item(&key(symbol)).ok().flatten())
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    pub fn save(symbol: &str, drawings: &[Drawing]) {
        if symbol.is_empty() {
            return;
        }
        let Some(storage) = local() else { return };
        if drawings.is_empty() {
            let _ = storage.remove_item(&key(symbol));
        } else if let Ok(json) = serde_json::to_string(drawings) {
            let _ = storage.set_item(&key(symbol), &json);
        }
    }
}

/// Toolbar icons (small SVGs).
mod icons {
    use leptos::prelude::*;

    fn svg(children: impl IntoView + 'static) -> AnyView {
        view! {
            <svg viewBox="0 0 20 20" width="18" height="18" fill="none" stroke="currentColor"
                stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">
                {children}
            </svg>
        }
        .into_any()
    }

    pub fn cursor() -> AnyView {
        svg(view! { <path d="M5 3l10 6.5-4.5 1 2.5 5-2 1-2.5-5L5 15z"></path> })
    }
    pub fn hline() -> AnyView {
        svg(
            view! { <line x1="2" y1="10" x2="18" y2="10"></line><circle cx="10" cy="10" r="1.6" fill="currentColor"></circle> },
        )
    }
    pub fn trend() -> AnyView {
        svg(
            view! { <line x1="4" y1="16" x2="16" y2="4"></line><circle cx="4" cy="16" r="1.8"></circle><circle cx="16" cy="4" r="1.8"></circle> },
        )
    }
    pub fn fib() -> AnyView {
        svg(view! {
            <line x1="3" y1="4" x2="17" y2="4"></line>
            <line x1="3" y1="8" x2="17" y2="8"></line>
            <line x1="3" y1="11" x2="17" y2="11"></line>
            <line x1="3" y1="16" x2="17" y2="16"></line>
        })
    }
    pub fn rect() -> AnyView {
        svg(view! { <rect x="3" y="5" width="14" height="10" rx="1"></rect> })
    }
    pub fn long() -> AnyView {
        svg(view! {
            <rect x="3" y="3" width="14" height="7" fill="rgba(25,195,160,.35)" stroke="none"></rect>
            <rect x="3" y="10" width="14" height="5" fill="rgba(240,80,110,.35)" stroke="none"></rect>
            <path d="M10 13V5M7 8l3-3 3 3"></path>
        })
    }
    pub fn short() -> AnyView {
        svg(view! {
            <rect x="3" y="5" width="14" height="5" fill="rgba(240,80,110,.35)" stroke="none"></rect>
            <rect x="3" y="10" width="14" height="7" fill="rgba(25,195,160,.35)" stroke="none"></rect>
            <path d="M10 7v8M7 12l3 3 3-3"></path>
        })
    }
    pub fn trash() -> AnyView {
        svg(view! { <path d="M4 6h12M8 6V4h4v2M6 6l1 10h6l1-10"></path> })
    }
}
