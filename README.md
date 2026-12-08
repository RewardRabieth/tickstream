# tickstream

Collects live crypto trades from **Binance**, **Bybit** and **OKX**, turns them into
**1-second OHLCV candles**, and stores them in **TimescaleDB**.

Built step by step as a Rust learning project.

## How it works

```
Binance WebSocket ─┐                               ┌─ candles_1s (hypertable)
                   ├─ Trade ─ CandleBuilder ─ save ┤
Bybit WebSocket  ──┤
OKX WebSocket    ──┘  (one per symbol)             └─ candles_1m (continuous aggregate)
         ▲
Binance REST /klines ── backfill after every (re)connect
```

- **One task per exchange** (`tokio::spawn`), each with its own reconnect loop
  (backoff 1s → 2s → … → 60s; 30s of silence = dead connection).
- **One `CandleBuilder` per symbol**: skips duplicate/late trades (by trade id) and
  fills seconds without trades with a flat candle at the previous close.
- **Backfill** (Binance only — Bybit has no 1-second history): after each connect,
  download 1s klines from the newest saved candle up to now (max 1 hour).
- **Upsert rule**: a candle replaces an existing one only if it has *more trades*,
  so real data overwrites gap fillers, never the other way round.

## Code

| File | What |
|---|---|
| `collector/src/main.rs` | startup, one task per exchange, reconnect loop, read → build → save |
| `collector/src/exchange.rs` | common `Trade` struct and the `Exchange` trait |
| `collector/src/binance.rs` | Binance: combined stream URL, message parsing |
| `collector/src/bybit.rs` | Bybit: subscribe, ping, message parsing |
| `collector/src/okx.rs` | OKX: subscribe, plain-text ping, symbol format `BTC-USDT` |
| `collector/src/candle.rs` | `Candle` and `CandleBuilder` (gaps, duplicates) |
| `collector/src/backfill.rs` | Binance REST 1s klines, page by page |
| `collector/src/db.rs` | create tables, save candles, newest saved second |
| `collector/src/gaps.rs` | find missing seconds, repair them |
| `collector/src/history.rs` | 1-minute history from Binance, Bybit and OKX REST APIs |

## Run with Docker (database + collector)

```sh
docker compose up -d --build
docker compose logs -f collector
```

The database is on `localhost:5433` (user `postgres`, password `secret`,
database `tickstream`). Data is kept in the `tsdb-data` volume.

## Run locally (for development)

Start only the database, then run the collector with cargo:

```sh
docker compose up -d db
cargo run
```

## 1-minute history

The collector keeps 7 days of 1-minute candles from all exchanges in `klines_1m`
(downloaded on startup, then refreshed every 10 minutes). For more:

```sh
cargo run -- history 30   # 30 days
```

## Workspace layout

| Crate | What |
|---|---|
| `collector/` | reads the exchanges, writes TimescaleDB (binary `tickstream`) |
| `api/` | HTTP + WebSocket API for the apps (binary `tickstream-api`) |
| `types/` | data types shared by the API and every app (compiles to WebAssembly too) |
| `chart-core/` | chart math: scales, zoom/pan, axis ticks, live merge (tested, no drawing code) |
| `web/` | the web app: Leptos + WebAssembly, chart drawn on a canvas |
| `site/` | the public home page: Leptos components rendered to HTML by the server |
| `gui/` | native desktop dashboard (separate, needs a newer Rust) |

`cargo run` in the main folder still starts the collector.

## One server for everything

`tickstream-api` serves the whole product on one address:

| Path | What |
|---|---|
| `/` | home page (Rust components from `site/`, rendered on the server, with live numbers) |
| `/app/` | the web app (build it first: `cd web && trunk build --release`) |
| `/register`, `/login`, `/logout` | accounts: Argon2-hashed passwords, HttpOnly session cookie (set `TICKSTREAM_SECURE_COOKIES=1` behind https). Attempt limits: 5 failed logins per account and 10 per IP per 15 min, 5 sign-ups per IP per hour (set `TICKSTREAM_TRUST_PROXY=1` behind a proxy that sets `X-Forwarded-For`) |
| Plans | Free (and visitors): BTC, ETH, SOL, BNB, XRP on 1m–1h, CVD and large trades 15 min delayed. Pro: everything live. Rules in `types` (`free::`), enforced by the API (403 `pro_required`) |
| `/api/...` | the API below |

## Admin tools

```
cargo run -q -p tickstream-api --example stats                        # users, data per exchange, database size
cargo run -q -p tickstream-api --example set_password -- you@mail.com  # new password (hidden typing; --generate for a random one)
```

## API (`api/`)

Every app (web, desktop, mobile) talks to the API, never to the database.

```sh
cargo run -p tickstream-api          # http://127.0.0.1:8080
# or with Docker: docker compose up -d  (starts db + collector + api)
```

| Endpoint | Answer |
|---|---|
| `GET /api/health` | 200 `{"status":"ok", …}` when every exchange sent data in the last 30 s, else 503 with the problems — for uptime monitors |
| `GET /api/markets` | collected pairs + latest numbers per exchange |
| `GET /api/candles?exchange=binance&symbol=BTCUSDT&tf=15m` | up to 120 candles (`tf`: 1s 5s 15s 1m 5m 15m 1h) |
| `GET /api/sparks?exchange=binance` | 3-minute price line per pair |
| `GET /api/spread?symbol=BTCUSDT` | Bybit / OKX minus Binance, per second |
| `GET /api/cvd?symbol=BTCUSDT` | cumulative volume delta, 3 exchanges, 30 minutes |
| `GET /api/large-trades?symbol=BTCUSDT` | trades ≥ $50k, last 24h |
| `WS /api/live?exchange=okx&symbol=BTCUSDT` | new 1-second candles as they happen (both filters optional) |

Watch the live feed in a terminal:

```sh
cargo run -p tickstream-api --example live -- okx BTCUSDT
```

## Web app (`web/`)

The browser version, written in Rust with [Leptos](https://leptos.dev) and compiled to
WebAssembly. The candlestick chart is drawn by hand on a canvas (wheel = zoom,
drag = pan, double-click = back to live) and updates from the live WebSocket.

```sh
brew install trunk                         # once: builds Rust web apps
rustup target add wasm32-unknown-unknown   # once
cargo run -p tickstream-api                # the API must be running
cd web && trunk serve                      # http://127.0.0.1:8081/app/
```

## Desktop dashboard (`gui/`)

A native app built with [gpui-kit](https://github.com/longbridge/gpui-kit): market list,
live candlestick chart (1s / 1m), and the same pair compared across exchanges.
It only reads the database, so run the collector at the same time.

```sh
cd gui
cargo run --release
```

`gui/rust-toolchain.toml` pins a newer Rust for this folder only (gpui-kit needs it).

## Check for and repair missing seconds

```sh
cargo run -- gaps      # list missing seconds (last 24h)
cargo run -- repair    # download the missing seconds from Binance and save them

# in Docker:
docker compose run --rm collector tickstream gaps
docker compose run --rm collector tickstream repair
```

## Useful queries

```sql
-- latest candles
SELECT * FROM candles_1s ORDER BY ts DESC LIMIT 10;

-- 1-minute candles (built automatically every minute)
SELECT * FROM candles_1m WHERE symbol = 'BTCUSDT' ORDER BY ts DESC LIMIT 10;

-- same second, two exchanges
SELECT b.ts, b.close AS binance, y.close AS bybit, b.close - y.close AS diff
FROM candles_1s b
JOIN candles_1s y ON y.ts = b.ts AND y.symbol = b.symbol AND y.exchange = 'bybit'
WHERE b.exchange = 'binance' AND b.symbol = 'BTCUSDT'
ORDER BY b.ts DESC LIMIT 10;
```

## Tests

```sh
cargo test
```

## Known limitations

- Automatic backfill only fills **from the newest saved candle forward**. Holes in the
  middle need `repair` (run it by hand, or on a schedule).
- Bybit and OKX gaps can't be backfilled (no 1-second REST history).
- The last candle of each symbol is saved only when the next trade arrives.
