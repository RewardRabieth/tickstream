//! The public home page at `/`. The page itself is Rust (Leptos components in the `site`
//! crate); here we just fetch the live numbers and send the rendered HTML.

use axum::extract::State;
use axum::http::header;
use axum::response::{Html, IntoResponse};
use axum_extra::extract::CookieJar;
use tickstream_site::LiveStats;

use crate::AppState;

pub async fn page(State(s): State<AppState>, jar: CookieJar) -> impl IntoResponse {
    // If the database is busy or down, the page still works, just without the live numbers
    let stats = live_stats(&s.pool).await.ok();
    let user = crate::auth::current_user(&s.pool, &jar)
        .await
        .map(|me| me.email);
    Html(tickstream_site::render_home(stats, user))
}

async fn live_stats(pool: &sqlx::PgPool) -> sqlx::Result<LiveStats> {
    let (markets, trades_per_min, large_today, btc): (i64, i64, i64, Option<f64>) = sqlx::query_as(
        "SELECT
            (SELECT count(DISTINCT (exchange, symbol)) FROM candles_1s
              WHERE ts > now() - INTERVAL '1 minute')::int8,
            (SELECT COALESCE(sum(trades), 0) FROM candles_1s
              WHERE ts > now() - INTERVAL '1 minute')::int8,
            (SELECT count(*) FROM large_trades WHERE ts > now() - INTERVAL '24 hours')::int8,
            (SELECT close::float8 FROM candles_1s
              WHERE exchange = 'binance' AND symbol = 'BTCUSDT'
              ORDER BY ts DESC LIMIT 1)",
    )
    .fetch_one(pool)
    .await?;
    Ok(LiveStats {
        markets,
        trades_per_min,
        large_today,
        btc,
    })
}

/// The URL contains the file's fingerprint (`?v=…`), so caching "forever" is safe:
/// a changed file gets a new URL.
/// GET /terms
pub async fn terms(State(s): State<AppState>, jar: CookieJar) -> impl IntoResponse {
    let user = crate::auth::current_user(&s.pool, &jar)
        .await
        .map(|me| me.email);
    Html(tickstream_site::render_terms(user))
}

/// GET /privacy
pub async fn privacy(State(s): State<AppState>, jar: CookieJar) -> impl IntoResponse {
    let user = crate::auth::current_user(&s.pool, &jar)
        .await
        .map(|me| me.email);
    Html(tickstream_site::render_privacy(user))
}

pub async fn css() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/css"),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        tickstream_site::CSS,
    )
}

pub async fn screenshot() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        tickstream_site::SCREENSHOT_JPG,
    )
}
