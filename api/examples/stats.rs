//! A quick summary of the business and the system, for you (not for customers):
//!
//!   cargo run -q -p tickstream-api --example stats
//!
//! It only reads the database. Counts and totals only: no individual users are listed.

use sqlx::PgPool;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let db_url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:secret@localhost:5433/tickstream".to_string());
    let pool = PgPool::connect(&db_url).await?;

    // ---- users
    let (total, pro, today, week, logged_in): (i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT count(*),
                count(*) FILTER (WHERE plan = 'pro'),
                count(*) FILTER (WHERE created_at > date_trunc('day', now())),
                count(*) FILTER (WHERE created_at > now() - INTERVAL '7 days'),
                (SELECT count(DISTINCT user_id) FROM sessions WHERE expires_at > now())
         FROM users",
    )
    .fetch_one(&pool)
    .await?;

    println!();
    println!("Users");
    println!(
        "  total        {total:>6}   (Pro {pro} · Free {})",
        total - pro
    );
    println!("  new today    {today:>6}");
    println!("  new 7 days   {week:>6}");
    println!("  logged in    {logged_in:>6}   (with an active session)");

    // ---- data, per exchange
    let rows: Vec<(String, i64, Option<f64>, i64)> = sqlx::query_as(
        "SELECT e.exchange,
                (SELECT count(DISTINCT symbol) FROM candles_1s
                  WHERE exchange = e.exchange AND ts > now() - INTERVAL '1 minute')::int8,
                (SELECT EXTRACT(EPOCH FROM now() - max(ts))::float8 FROM candles_1s
                  WHERE exchange = e.exchange AND ts > now() - INTERVAL '10 minutes'),
                (SELECT COALESCE(sum(trades), 0) FROM candles_1s
                  WHERE exchange = e.exchange AND ts > now() - INTERVAL '1 minute')::int8
         FROM (VALUES ('binance'), ('bybit'), ('okx')) AS e(exchange)",
    )
    .fetch_all(&pool)
    .await?;

    println!();
    println!("Data (last minute)");
    for (exchange, pairs, age, trades) in rows {
        let (last, status) = match age {
            Some(a) if a <= 30.0 => (format!("{a:.0}s ago"), "OK"),
            Some(a) => (format!("{:.0}s ago", a), "STALE"),
            None => ("over 10m ago".to_string(), "DOWN"),
        };
        println!(
            "  {exchange:<8} {pairs:>3} pairs  {trades:>6} trades   last candle {last:<12} {status}"
        );
    }

    let (large, db_size): (i64, String) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM large_trades WHERE ts > now() - INTERVAL '24 hours'),
                pg_size_pretty(pg_database_size(current_database()))",
    )
    .fetch_one(&pool)
    .await?;
    println!("  large trades {large:>6}   in 24 hours");
    println!("  database     {db_size:>6}");
    println!();
    Ok(())
}
