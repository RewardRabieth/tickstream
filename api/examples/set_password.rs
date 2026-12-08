//! Admin tool: give an account a new password (until "forgot password" exists).
//!
//!   cargo run -q -p tickstream-api --example set_password -- you@example.com
//!   cargo run -q -p tickstream-api --example set_password -- you@example.com --generate
//!
//! --generate makes up a strong random password and prints it once (change it later).
//!
//! The password is typed without being shown, stored only as an Argon2 hash, and
//! every session of that account is ended (all devices have to log in again).

use argon2::Argon2;
use argon2::password_hash::rand_core::RngCore;
use argon2::password_hash::{PasswordHasher, SaltString, rand_core::OsRng};
use sqlx::PgPool;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let email = std::env::args()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("usage: --example set_password -- <email>"))?
        .trim()
        .to_lowercase();

    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:secret@localhost:5433/tickstream".to_string());
    let pool = PgPool::connect(&db_url).await?;

    let user_id: Option<i64> = sqlx::query_scalar("SELECT id FROM users WHERE email = $1")
        .bind(&email)
        .fetch_optional(&pool)
        .await?;
    let Some(user_id) = user_id else {
        anyhow::bail!("no account with the email {email}");
    };

    let generate = std::env::args().any(|a| a == "--generate");
    let password = if generate {
        random_password()
    } else {
        let password = rpassword::prompt_password("New password (at least 10 characters): ")?;
        if password.chars().count() < 10 || password.chars().count() > 128 {
            anyhow::bail!("the password must be 10 to 128 characters");
        }
        if rpassword::prompt_password("Type it again: ")? != password {
            anyhow::bail!("the two passwords are different, nothing was changed");
        }
        password
    };

    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow::anyhow!("hashing failed: {e}"))?
        .to_string();

    sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
        .bind(&hash)
        .bind(user_id)
        .execute(&pool)
        .await?;
    let ended = sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(user_id)
        .execute(&pool)
        .await?
        .rows_affected();

    println!("Password changed for {email}. Ended {ended} session(s). You can log in now.");
    if generate {
        println!("New password: {password}");
    }
    Ok(())
}

/// 16 characters from an alphabet without look-alikes (no 0/O, 1/l/I): about 93 bits.
fn random_password() -> String {
    const ALPHABET: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    // 256 isn't a multiple of 56, so the first few letters come up very slightly more
    // often; for a 16-character password that makes no practical difference.
    bytes
        .iter()
        .map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char)
        .collect()
}
