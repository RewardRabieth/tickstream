//! tickstream server: the public website, the web app and the API in one program.
//! Every app — web, desktop, mobile — talks to the API, never to the database.
//!
//!   GET /                                              home page (server-rendered HTML)
//!   GET /app/                                          the web app (files built by trunk)
//!   GET/POST /register, /login · POST /logout          accounts (HTML forms)
//!   GET /api/me                                        the logged-in user, or 401
//!
//!   GET /api/health                                    200 if all exchanges send data, else 503
//!   GET /api/markets                                   pairs + latest numbers
//!   GET /api/candles?exchange=binance&symbol=BTCUSDT&tf=15m
//!   GET /api/sparks?exchange=binance                   3-minute price lines
//!   GET /api/spread?symbol=BTCUSDT                     Bybit/OKX minus Binance
//!   GET /api/cvd?symbol=BTCUSDT                        cumulative volume delta
//!   GET /api/large-trades?symbol=BTCUSDT
//!   WS  /api/live?exchange=binance&symbol=BTCUSDT      new 1-second candles (both optional)

mod auth;
mod health;
mod home;
mod limit;
mod live;
mod queries;

use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::CookieJar;
use serde::Deserialize;
use sqlx::PgPool;
use tickstream_types::{
    Candle, CvdPoint, EXCHANGES, LargeTrade, Markets, Spark, SpreadPoint, Timeframe, free,
};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};

/// Shared by every request. Clone is cheap: PgPool and the broadcast Sender are handles.
#[derive(Clone)]
struct AppState {
    pool: PgPool,
    feed: live::Feed,
    /// Send the session cookie over https only. On in production (TICKSTREAM_SECURE_COOKIES=1).
    secure_cookies: bool,
    /// Login / sign-up attempt limits (shared by all requests).
    limits: std::sync::Arc<limit::Limits>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:secret@localhost:5433/tickstream".to_string());
    // Default: only this computer can connect. In Docker / on a server set 0.0.0.0:8080.
    let addr =
        std::env::var("TICKSTREAM_API_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".to_string());

    let pool = PgPool::connect(&db_url).await?;
    auth::init(&pool).await?;
    auth::start_session_cleanup(pool.clone());
    // Set TICKSTREAM_TRUST_PROXY=1 only behind our own proxy (Caddy), which sets X-Forwarded-For
    let limits = std::sync::Arc::new(limit::Limits::new(
        std::env::var("TICKSTREAM_TRUST_PROXY").is_ok_and(|v| v == "1"),
    ));
    limit::Limits::start_sweeper(limits.clone());
    let state = AppState {
        secure_cookies: std::env::var("TICKSTREAM_SECURE_COOKIES").is_ok_and(|v| v == "1"),
        limits,
        feed: live::start(pool.clone()),
        pool,
    };

    // The web app's files, built with: cd web && trunk build --release
    let web_dir = std::env::var("TICKSTREAM_WEB_DIR").unwrap_or_else(|_| "web/dist".to_string());
    let web_app = ServeDir::new(&web_dir).fallback(ServeFile::new(format!("{web_dir}/index.html")));

    let app = Router::new()
        .route("/", get(home::page))
        .route("/static/home.css", get(home::css))
        .route("/static/terminal.jpg", get(home::screenshot))
        .route("/terms", get(home::terms))
        .route("/privacy", get(home::privacy))
        .route("/register", get(auth::register_page).post(auth::register))
        .route("/login", get(auth::login_page).post(auth::login))
        .route("/logout", post(auth::logout))
        .route("/api/me", get(auth::me))
        .nest_service("/app", web_app)
        .route("/api/health", get(health::check))
        .route("/api/markets", get(markets))
        .route("/api/candles", get(candles))
        .route("/api/sparks", get(sparks))
        .route("/api/spread", get(spread))
        .route("/api/cvd", get(cvd))
        .route("/api/large-trades", get(large_trades))
        .route("/api/live", get(live_feed))
        // Lets a web app on another port/domain call us. Wide open for development;
        // restricted to our own domain before launch.
        .layer(CorsLayer::permissive())
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    println!("tickstream API listening on http://{addr}");
    // with_connect_info: handlers can see the visitor's address (for the attempt limits)
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}

// ------------------------------------------------------------------ handlers
// Each handler: read the query parameters, check them, ask the database, answer with JSON.

#[derive(Deserialize)]
struct CandleParams {
    exchange: String,
    symbol: String,
    tf: Option<String>,
}

async fn candles(
    State(s): State<AppState>,
    jar: CookieJar,
    Query(p): Query<CandleParams>,
) -> Result<Json<Vec<Candle>>, ApiError> {
    let exchange = check_exchange(&p.exchange)?;
    let symbol = check_symbol(&p.symbol)?;
    let tf: Timeframe =
        p.tf.as_deref()
            .unwrap_or("1m")
            .parse()
            .map_err(ApiError::BadRequest)?;
    // Check the plan only when needed (it costs a database lookup)
    let in_free_plan = free::symbol(symbol) && free::timeframe(tf);
    if !in_free_plan && !is_pro(&s, &jar).await {
        return Err(ApiError::ProRequired(
            "this pair or timeframe needs Pro (Free: BTC, ETH, SOL, BNB, XRP on 1m and up)",
        ));
    }
    Ok(Json(queries::candles(&s.pool, exchange, symbol, tf).await?))
}

async fn markets(State(s): State<AppState>) -> Result<Json<Markets>, ApiError> {
    Ok(Json(queries::markets(&s.pool).await?))
}

#[derive(Deserialize)]
struct ExchangeParam {
    exchange: String,
}

async fn sparks(
    State(s): State<AppState>,
    Query(p): Query<ExchangeParam>,
) -> Result<Json<Vec<Spark>>, ApiError> {
    let exchange = check_exchange(&p.exchange)?;
    Ok(Json(queries::sparks(&s.pool, exchange).await?))
}

#[derive(Deserialize)]
struct SymbolParam {
    symbol: String,
}

async fn spread(
    State(s): State<AppState>,
    jar: CookieJar,
    Query(p): Query<SymbolParam>,
) -> Result<Json<Vec<SpreadPoint>>, ApiError> {
    let symbol = check_symbol(&p.symbol)?;
    if !is_pro(&s, &jar).await {
        return Err(ApiError::ProRequired("the cross-exchange spread needs Pro"));
    }
    Ok(Json(queries::spread(&s.pool, symbol).await?))
}

async fn cvd(
    State(s): State<AppState>,
    jar: CookieJar,
    Query(p): Query<SymbolParam>,
) -> Result<Json<Vec<CvdPoint>>, ApiError> {
    let symbol = check_symbol(&p.symbol)?;
    let delay = free_tier_check(&s, &jar, symbol).await?;
    Ok(Json(queries::cvd(&s.pool, symbol, delay).await?))
}

async fn large_trades(
    State(s): State<AppState>,
    jar: CookieJar,
    Query(p): Query<SymbolParam>,
) -> Result<Json<Vec<LargeTrade>>, ApiError> {
    let symbol = check_symbol(&p.symbol)?;
    let delay = free_tier_check(&s, &jar, symbol).await?;
    Ok(Json(queries::large_trades(&s.pool, symbol, delay).await?))
}

/// Upgrade the HTTP request to a WebSocket, then stream candles to it.
async fn live_feed(
    ws: WebSocketUpgrade,
    State(s): State<AppState>,
    jar: CookieJar,
    Query(filter): Query<live::Filter>,
) -> Result<Response, ApiError> {
    // Free: live candles only for the Free pairs (so a symbol must be given)
    let free_pair = filter.symbol.as_deref().is_some_and(free::symbol);
    if !free_pair && !is_pro(&s, &jar).await {
        return Err(ApiError::ProRequired("live data for this pair needs Pro"));
    }
    if let Some(e) = &filter.exchange {
        check_exchange(e)?;
    }
    if let Some(sym) = &filter.symbol {
        check_symbol(sym)?;
    }
    let feed = s.feed.subscribe();
    Ok(ws.on_upgrade(move |socket| live::client(socket, feed, filter)))
}

// ------------------------------------------------------------------ plans

/// Is the visitor logged in on the Pro plan? (Visitors without an account are Free.)
async fn is_pro(s: &AppState, jar: &CookieJar) -> bool {
    auth::current_user(&s.pool, jar)
        .await
        .is_some_and(|me| me.is_pro())
}

/// For order-flow data: Pro gets it live (delay 0); Free gets the Free pairs
/// 15 minutes late; other pairs need Pro.
async fn free_tier_check(s: &AppState, jar: &CookieJar, symbol: &str) -> Result<i64, ApiError> {
    if is_pro(s, jar).await {
        Ok(0)
    } else if free::symbol(symbol) {
        Ok(free::DELAY_SECS)
    } else {
        Err(ApiError::ProRequired("order flow for this pair needs Pro"))
    }
}

// ------------------------------------------------------------------ input checks

fn check_exchange(e: &str) -> Result<&str, ApiError> {
    if EXCHANGES.contains(&e) {
        Ok(e)
    } else {
        Err(ApiError::BadRequest(format!(
            "unknown exchange '{e}' (use binance, bybit or okx)"
        )))
    }
}

/// Symbols look like "BTCUSDT": 2–20 capital letters or digits.
fn check_symbol(s: &str) -> Result<&str, ApiError> {
    let ok = (2..=20).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
    if ok {
        Ok(s)
    } else {
        Err(ApiError::BadRequest(format!(
            "invalid symbol '{s}' (example: BTCUSDT)"
        )))
    }
}

// ------------------------------------------------------------------ errors

/// Everything a handler can fail with. `?` converts database errors into this
/// (thanks to the From impl), and IntoResponse turns it into an HTTP answer.
enum ApiError {
    BadRequest(String),
    /// The Free plan doesn't include this (403, with "pro_required": true for the apps).
    ProRequired(&'static str),
    Database(sqlx::Error),
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        ApiError::Database(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            ApiError::BadRequest(msg) => (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response(),
            ApiError::ProRequired(msg) => (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({ "error": msg, "pro_required": true })),
            )
                .into_response(),
            ApiError::Database(e) => {
                // Log the details for us; never show database internals to the public
                eprintln!("[api] database error: {e}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "error": "internal error" })),
                )
                    .into_response()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_inputs() {
        assert!(check_exchange("okx").is_ok());
        assert!(check_exchange("kraken").is_err());
        assert!(check_symbol("BTCUSDT").is_ok());
        assert!(check_symbol("btcusdt").is_err()); // lower case
        assert!(check_symbol("BTC'; DROP TABLE x;--").is_err());
        assert!(check_symbol("").is_err());
    }
}
