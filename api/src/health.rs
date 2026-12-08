//! GET /api/health — is everything working right now?
//!
//! Not just "the server is up": it also checks that every exchange has sent fresh data,
//! so a silently dead feed shows up as an error. Monitoring services (UptimeRobot,
//! Better Stack, …) call this every minute and alert on anything other than 200.
//!
//!   200 {"status":"ok","exchanges":{"binance":{"ok":true,"last_data_secs":1.2}, …}}
//!   503 {"status":"error","problems":["okx: no data for 2m"], …}

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use tickstream_types::EXCHANGES;

use crate::AppState;

/// An exchange with no new candle for longer than this is a problem. Busy pairs trade
/// every second, so even a quiet minute stays far below it.
const STALE_AFTER_SECS: f64 = 30.0;

#[derive(Serialize, Debug, PartialEq)]
pub struct ExchangeHealth {
    pub ok: bool,
    /// Seconds since the newest candle; None = nothing in the last 10 minutes.
    pub last_data_secs: Option<f64>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Health {
    pub status: &'static str, // "ok" or "error"
    pub exchanges: BTreeMap<&'static str, ExchangeHealth>,
    pub problems: Vec<String>,
}

pub async fn check(State(s): State<AppState>) -> Response {
    // Newest candle per exchange (only the last 10 minutes are looked at: fast)
    let rows: Result<Vec<(String, f64)>, sqlx::Error> = sqlx::query_as(
        "SELECT exchange, EXTRACT(EPOCH FROM now() - max(ts))::float8
         FROM candles_1s
         WHERE ts > now() - INTERVAL '10 minutes'
         GROUP BY exchange",
    )
    .fetch_all(&s.pool)
    .await;

    let health = match rows {
        Ok(rows) => evaluate(&rows),
        Err(e) => {
            eprintln!("[health] database error: {e}");
            Health {
                status: "error",
                exchanges: BTreeMap::new(),
                problems: vec!["database unreachable".to_string()],
            }
        }
    };
    let code = if health.status == "ok" {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (code, Json(health)).into_response()
}

/// The rules, separate from the database so they can be tested.
fn evaluate(rows: &[(String, f64)]) -> Health {
    let mut exchanges = BTreeMap::new();
    let mut problems = Vec::new();
    for &exchange in EXCHANGES {
        let age = rows
            .iter()
            .find(|(e, _)| e == exchange)
            .map(|(_, secs)| *secs);
        let ok = age.is_some_and(|a| a <= STALE_AFTER_SECS);
        if !ok {
            problems.push(match age {
                Some(a) => format!("{exchange}: no data for {}", duration(a)),
                None => format!("{exchange}: no data for over 10m"),
            });
        }
        exchanges.insert(
            exchange,
            ExchangeHealth {
                ok,
                last_data_secs: age.map(|a| (a * 10.0).round() / 10.0),
            },
        );
    }
    Health {
        status: if problems.is_empty() { "ok" } else { "error" },
        exchanges,
        problems,
    }
}

/// 45 → "45s", 130 → "2m"
fn duration(secs: f64) -> String {
    if secs < 60.0 {
        format!("{secs:.0}s")
    } else {
        format!("{:.0}m", (secs / 60.0).floor())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(list: &[(&str, f64)]) -> Vec<(String, f64)> {
        list.iter().map(|(e, s)| (e.to_string(), *s)).collect()
    }

    #[test]
    fn all_fresh_is_ok() {
        let h = evaluate(&rows(&[("binance", 1.0), ("bybit", 2.04), ("okx", 0.5)]));
        assert_eq!(h.status, "ok");
        assert!(h.problems.is_empty());
        assert_eq!(h.exchanges["bybit"].last_data_secs, Some(2.0));
    }

    #[test]
    fn a_silent_exchange_is_an_error() {
        let h = evaluate(&rows(&[("binance", 130.0), ("bybit", 2.0)]));
        assert_eq!(h.status, "error");
        assert_eq!(
            h.problems,
            vec!["binance: no data for 2m", "okx: no data for over 10m"]
        );
        assert!(!h.exchanges["okx"].ok && h.exchanges["okx"].last_data_secs.is_none());
        assert!(h.exchanges["bybit"].ok);
    }
}
