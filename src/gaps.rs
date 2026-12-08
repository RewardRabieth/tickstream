use chrono::{DateTime, Utc};
use sqlx::PgPool;

use crate::backfill;

/// One hole in the data: no candle between `after` and `before`.
#[derive(sqlx::FromRow)]
pub struct Gap {
    pub exchange: String,
    pub symbol: String,
    pub after: DateTime<Utc>,
    pub before: DateTime<Utc>,
    pub missing: i64,
}

/// Seconds without trades are not stored, so short holes are normal (a quiet market).
/// A hole at least this long on a liquid pair usually means we were disconnected.
const MIN_GAP_SECS: f64 = 60.0;

/// Find every hole of at least MIN_GAP_SECS in the last `hours` hours.
pub async fn find(pool: &PgPool, hours: i32) -> anyhow::Result<Vec<Gap>> {
    // lag(ts) = "the ts of the row before this one" (per exchange + symbol, in time order).
    // If two neighbouring rows are more than 1 second apart, the seconds between them are missing.
    let gaps: Vec<Gap> = sqlx::query_as(
        "SELECT exchange, symbol, prev_ts AS after, ts AS before,
                (EXTRACT(EPOCH FROM ts - prev_ts))::bigint - 1 AS missing
         FROM (
             SELECT exchange, symbol, ts,
                    lag(ts) OVER (PARTITION BY exchange, symbol ORDER BY ts) AS prev_ts
             FROM candles_1s
             WHERE ts > now() - make_interval(hours => $1)
         ) t
         WHERE ts - prev_ts >= make_interval(secs => $2)
         ORDER BY exchange, symbol, ts",
    )
    .bind(hours)
    .bind(MIN_GAP_SECS)
    .fetch_all(pool)
    .await?;
    Ok(gaps)
}

/// Print the gaps. Run with: cargo run -- gaps
pub async fn report(pool: &PgPool, hours: i32) -> anyhow::Result<()> {
    let gaps = find(pool, hours).await?;

    if gaps.is_empty() {
        println!("no gaps of {MIN_GAP_SECS}s or more in the last {hours}h");
        return Ok(());
    }

    println!("{} gaps in the last {hours}h:", gaps.len());
    for g in &gaps {
        println!(
            "  {:<8} {:<8} {} → {}  ({} seconds missing)",
            g.exchange,
            g.symbol,
            g.after.format("%H:%M:%S"),
            g.before.format("%H:%M:%S"),
            g.missing
        );
    }
    Ok(())
}

/// Fill every gap we can with real data from the exchange.
/// Run with: cargo run -- repair
pub async fn repair(pool: &PgPool, http: &reqwest::Client, hours: i32) -> anyhow::Result<()> {
    let gaps = find(pool, hours).await?;
    println!("found {} gaps in the last {hours}h", gaps.len());

    for g in &gaps {
        // The missing seconds are the ones strictly BETWEEN `after` and `before`
        let start = g.after.timestamp() + 1;
        let end = g.before.timestamp() - 1;
        let what = format!(
            "{} {} {} → {}",
            g.exchange,
            g.symbol,
            g.after.format("%H:%M:%S"),
            g.before.format("%H:%M:%S")
        );

        // match on a &str: only Binance has 1-second history to download
        match g.exchange.as_str() {
            "binance" => match backfill::backfill_range(http, pool, &g.symbol, start, end).await {
                Ok(n) => println!("  repaired {what}: {n} of {} seconds", g.missing),
                Err(e) => eprintln!("  failed {what}: {e}"),
            },
            other => println!("  skipped {what}: {other} has no 1-second history"),
        }
    }

    // Check again, so we can see what's left
    let left = find(pool, hours).await?;
    println!("{} gaps left", left.len());
    Ok(())
}
