//! Accounts: register, log in, log out, "who am I".
//!
//! - Passwords are never stored: only an Argon2 hash (slow on purpose, salted per user).
//! - A login creates a session: a random 32-byte token in a cookie the browser's JavaScript
//!   can't read (HttpOnly). The database keeps only the token's SHA-256 hash, so a leaked
//!   database doesn't leak working sessions.
//! - The forms are plain HTML (pages from the `site` crate), so password managers work.

use argon2::Argon2;
use argon2::password_hash::rand_core::{OsRng, RngCore};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use axum::Form;
use axum::Json;
use std::net::SocketAddr;

use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum_extra::extract::CookieJar;
use axum_extra::extract::cookie::{Cookie, SameSite};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tickstream_site::AuthPage;
use tickstream_types::Me;

use crate::AppState;
use crate::limit::retry_message;

const COOKIE: &str = "ts_session";
const SESSION_DAYS: i64 = 30;
const MIN_PASSWORD: usize = 10;
const MAX_PASSWORD: usize = 128;

/// Create the account tables if they don't exist yet (called at startup).
pub async fn init(pool: &PgPool) -> sqlx::Result<()> {
    sqlx::raw_sql(
        "CREATE TABLE IF NOT EXISTS users (
            id            BIGSERIAL   PRIMARY KEY,
            email         TEXT        NOT NULL UNIQUE,  -- stored lower-case
            password_hash TEXT        NOT NULL,         -- Argon2, never the password
            plan          TEXT        NOT NULL DEFAULT 'free',
            created_at    TIMESTAMPTZ NOT NULL DEFAULT now()
        );
        CREATE TABLE IF NOT EXISTS sessions (
            token_hash BYTEA       PRIMARY KEY,         -- SHA-256 of the cookie value
            user_id    BIGINT      NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            expires_at TIMESTAMPTZ NOT NULL
        );
        CREATE INDEX IF NOT EXISTS sessions_user ON sessions (user_id);",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Every hour, delete sessions that have expired (the Privacy Policy promises this).
pub fn start_session_cleanup(pool: PgPool) {
    tokio::spawn(async move {
        let mut every = tokio::time::interval(std::time::Duration::from_secs(60 * 60));
        loop {
            every.tick().await;
            if let Err(e) = sqlx::query("DELETE FROM sessions WHERE expires_at < now()")
                .execute(&pool)
                .await
            {
                eprintln!("[auth] session cleanup failed: {e}");
            }
        }
    });
}

// ------------------------------------------------------------------ who is logged in

/// The logged-in user, if the request carries a valid session cookie.
pub async fn current_user(pool: &PgPool, jar: &CookieJar) -> Option<Me> {
    let token = jar.get(COOKIE)?.value().to_string();
    let hash = token_hash(&token)?;
    sqlx::query_as::<_, (String, String)>(
        "SELECT u.email, u.plan FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = $1 AND s.expires_at > now()",
    )
    .bind(hash)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
    .map(|(email, plan)| Me { email, plan })
}

/// GET /api/me → {"email": ..., "plan": ...} or 401
pub async fn me(State(s): State<AppState>, jar: CookieJar) -> Response {
    match current_user(&s.pool, &jar).await {
        Some(me) => Json(me).into_response(),
        None => StatusCode::UNAUTHORIZED.into_response(),
    }
}

// ------------------------------------------------------------------ pages

pub async fn register_page(State(s): State<AppState>, jar: CookieJar) -> Response {
    if current_user(&s.pool, &jar).await.is_some() {
        return Redirect::to("/app/").into_response(); // already logged in
    }
    Html(tickstream_site::render_auth(AuthPage::Register, None, "")).into_response()
}

pub async fn login_page(State(s): State<AppState>, jar: CookieJar) -> Response {
    if current_user(&s.pool, &jar).await.is_some() {
        return Redirect::to("/app/").into_response();
    }
    Html(tickstream_site::render_auth(AuthPage::Login, None, "")).into_response()
}

/// Show the form again with an error message (keeping the typed email, never the password).
fn form_error(page: AuthPage, status: StatusCode, message: &str, email: &str) -> Response {
    (
        status,
        Html(tickstream_site::render_auth(page, Some(message), email)),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct Credentials {
    email: String,
    password: String,
}

// ------------------------------------------------------------------ register

pub async fn register(
    State(s): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    jar: CookieJar,
    Form(c): Form<Credentials>,
) -> Response {
    let email = normalize_email(&c.email);

    // At most a few sign-ups per address per hour (stops bots creating accounts in bulk)
    let ip = s.limits.client_ip(peer, &headers).to_string();
    if let Err(wait) = s.limits.register_ip.check(&ip) {
        return form_error(
            AuthPage::Register,
            StatusCode::TOO_MANY_REQUESTS,
            &retry_message(wait),
            &email,
        );
    }
    s.limits.register_ip.hit(&ip);

    if let Err(problem) = check_email(&email).and(check_password(&c.password)) {
        return form_error(AuthPage::Register, StatusCode::BAD_REQUEST, problem, &email);
    }

    // Argon2 takes ~50 ms of CPU on purpose; run it off the async threads
    let password = c.password.clone();
    let Ok(Ok(hash)) = tokio::task::spawn_blocking(move || hash_password(&password)).await else {
        return form_error(
            AuthPage::Register,
            StatusCode::INTERNAL_SERVER_ERROR,
            "Something went wrong, please try again.",
            &email,
        );
    };

    let inserted: Result<i64, sqlx::Error> =
        sqlx::query_scalar("INSERT INTO users (email, password_hash) VALUES ($1, $2) RETURNING id")
            .bind(&email)
            .bind(&hash)
            .fetch_one(&s.pool)
            .await;
    let user_id = match inserted {
        Ok(id) => id,
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            return form_error(
                AuthPage::Register,
                StatusCode::CONFLICT,
                "An account with this email already exists. Log in instead?",
                &email,
            );
        }
        Err(e) => {
            eprintln!("[auth] register failed: {e}");
            return form_error(
                AuthPage::Register,
                StatusCode::INTERNAL_SERVER_ERROR,
                "Something went wrong, please try again.",
                &email,
            );
        }
    };
    println!("[auth] new account #{user_id}");
    start_session(&s, jar, user_id).await
}

// ------------------------------------------------------------------ log in / out

pub async fn login(
    State(s): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    jar: CookieJar,
    Form(c): Form<Credentials>,
) -> Response {
    let email = normalize_email(&c.email);

    // Too many wrong passwords from this address, or for this account? Stop before checking.
    let ip = s.limits.client_ip(peer, &headers).to_string();
    let blocked = s
        .limits
        .login_ip
        .check(&ip)
        .and(s.limits.login_email.check(&email));
    if let Err(wait) = blocked {
        return form_error(
            AuthPage::Login,
            StatusCode::TOO_MANY_REQUESTS,
            &retry_message(wait),
            &email,
        );
    }

    let user: Option<(i64, String)> =
        sqlx::query_as("SELECT id, password_hash FROM users WHERE email = $1")
            .bind(&email)
            .fetch_optional(&s.pool)
            .await
            .unwrap_or(None);

    // Check the password even when the email is unknown (against a dummy hash), so the
    // answer takes equally long either way and doesn't reveal which emails have accounts.
    let (user_id, stored) = match user {
        Some((id, hash)) => (Some(id), hash),
        None => (None, DUMMY_HASH.to_string()),
    };
    let password = c.password;
    let ok = tokio::task::spawn_blocking(move || verify_password(&password, &stored))
        .await
        .unwrap_or(false);

    match (user_id, ok) {
        (Some(id), true) => {
            s.limits.login_email.reset(&email);
            start_session(&s, jar, id).await
        }
        _ => {
            s.limits.login_ip.hit(&ip);
            s.limits.login_email.hit(&email);
            form_error(
                AuthPage::Login,
                StatusCode::UNAUTHORIZED,
                "Wrong email or password.",
                &email,
            )
        }
    }
}

pub async fn logout(State(s): State<AppState>, jar: CookieJar) -> Response {
    if let Some(hash) = jar.get(COOKIE).and_then(|c| token_hash(c.value())) {
        let _ = sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
            .bind(hash)
            .execute(&s.pool)
            .await;
    }
    let jar = jar.remove(Cookie::build(COOKIE).path("/"));
    (jar, Redirect::to("/")).into_response()
}

/// Create a session for this user, set the cookie, go to the terminal.
async fn start_session(s: &AppState, jar: CookieJar, user_id: i64) -> Response {
    let token = new_token();
    let Some(hash) = token_hash(&token) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let saved = sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at)
         VALUES ($1, $2, now() + make_interval(days => $3))",
    )
    .bind(hash)
    .bind(user_id)
    .bind(SESSION_DAYS as i32)
    .execute(&s.pool)
    .await;
    if let Err(e) = saved {
        eprintln!("[auth] could not create session: {e}");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    // Tidy up this user's expired sessions while we're here
    let _ = sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND expires_at < now()")
        .bind(user_id)
        .execute(&s.pool)
        .await;

    let cookie = Cookie::build((COOKIE, token))
        .path("/")
        .http_only(true) // page scripts can't read it
        .same_site(SameSite::Lax) // not sent with forms posted from other sites
        .secure(s.secure_cookies) // https only (in production)
        .max_age(cookie::time::Duration::days(SESSION_DAYS));
    (jar.add(cookie), Redirect::to("/app/")).into_response()
}

// ------------------------------------------------------------------ helpers (pure, tested)

fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

fn check_email(email: &str) -> Result<(), &'static str> {
    let valid = email.len() <= 254
        && email.split_once('@').is_some_and(|(user, domain)| {
            !user.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
        })
        && !email.contains(char::is_whitespace);
    if valid {
        Ok(())
    } else {
        Err("Please enter a valid email address.")
    }
}

fn check_password(password: &str) -> Result<(), &'static str> {
    let n = password.chars().count();
    if n < MIN_PASSWORD {
        Err("Use at least 10 characters for your password.")
    } else if n > MAX_PASSWORD {
        Err("That password is too long (max 128 characters).")
    } else {
        Ok(())
    }
}

fn hash_password(password: &str) -> Result<String, argon2::password_hash::Error> {
    let salt = SaltString::generate(&mut OsRng);
    Ok(Argon2::default()
        .hash_password(password.as_bytes(), &salt)?
        .to_string())
}

fn verify_password(password: &str, stored: &str) -> bool {
    PasswordHash::new(stored)
        .map(|parsed| {
            Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .is_ok()
        })
        .unwrap_or(false)
}

/// A real Argon2 hash of a random password nobody knows, used for unknown emails.
const DUMMY_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHRzb21lc2FsdA$Hk9mEbVvGNPr1qY4wC6uUq0b6nIHbsl6oGIK7aFYQ6E";

/// 32 random bytes from the operating system, as 64 hex characters.
fn new_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// What the database stores for a token. None if the cookie value isn't a token of ours.
fn token_hash(token: &str) -> Option<Vec<u8>> {
    (token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| Sha256::digest(token.as_bytes()).to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emails() {
        assert_eq!(normalize_email("  Alice@Example.COM "), "alice@example.com");
        assert!(check_email("alice@example.com").is_ok());
        assert!(check_email("alice@example").is_err());
        assert!(check_email("@example.com").is_err());
        assert!(check_email("al ice@example.com").is_err());
    }

    #[test]
    fn passwords() {
        assert!(check_password("short").is_err());
        assert!(check_password("long enough pw").is_ok());
        let hash = hash_password("correct horse battery").unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(!hash.contains("correct horse")); // never the password itself
        assert!(verify_password("correct horse battery", &hash));
        assert!(!verify_password("wrong password!!", &hash));
        assert!(!verify_password("anything at all", DUMMY_HASH));
        assert!(PasswordHash::new(DUMMY_HASH).is_ok()); // the dummy is a valid hash
    }

    #[test]
    fn tokens() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert_eq!(token_hash(&a).unwrap().len(), 32);
        assert!(token_hash("not-a-token").is_none());
    }
}
