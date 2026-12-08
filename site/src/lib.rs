//! The public website, written in Rust as Leptos components.
//!
//! The server calls `render_home()` and sends the result as plain HTML: it loads instantly,
//! search engines can read it, and it needs no WebAssembly. The trading terminal (/app) is
//! the separate Leptos web app that runs in the browser.

use leptos::prelude::*;

mod legal;
pub use legal::{BUSINESS, render_privacy, render_terms};

/// The page's styles (browsers only understand CSS for styling), and the screenshot.
pub const CSS: &str = include_str!("../assets/home.css");
pub const SCREENSHOT_JPG: &[u8] = include_bytes!("../assets/terminal.jpg");

/// A short fingerprint of a file's contents, e.g. "9f3a1c0b". Put in the URL
/// (`home.css?v=…`) so browsers fetch the file again whenever it changes, but can
/// keep it cached for as long as it doesn't. (FNV-1a: tiny, and stable between builds.)
pub fn fingerprint(bytes: &[u8]) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for &b in bytes {
        hash = (hash ^ b as u32).wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

// ------------------------------------------------------------------ content (edit here)

/// One pricing plan. The pricing section is built from `PLANS`.
pub struct Plan {
    pub name: &'static str,
    pub price: &'static str,
    pub period: &'static str,
    pub tagline: &'static str,
    pub features: &'static [&'static str],
    pub cta: &'static str,
    pub highlighted: bool,
}

/// Prices are NOT final yet: the page shows a "draft" label while this is true.
pub const PRICES_ARE_DRAFT: bool = true;

pub const PLANS: &[Plan] = &[
    Plan {
        name: "Free",
        price: "$0",
        period: "forever",
        tagline: "See how it works on the biggest markets.",
        features: &[
            "BTC, ETH, SOL, BNB and XRP",
            "1-minute to 1-hour charts",
            "Binance, Bybit and OKX",
            "CVD and large trades, 15-minute delay",
        ],
        cta: "Sign up free",
        highlighted: false,
    },
    Plan {
        name: "Pro",
        price: "$19",
        period: "/ month",
        tagline: "Everything live, every pair, every second.",
        features: &[
            "All collected pairs, picked daily",
            "Live 1-second candles",
            "Live CVD on three exchanges",
            "Large trades the moment they print",
            "Cross-exchange spread in basis points",
            "Full history and the desktop app",
        ],
        cta: "Start with Pro",
        highlighted: true,
    },
];

const FEATURES: &[(&str, &str, &str)] = &[
    (
        "Δ",
        "CVD on every exchange",
        "Aggressive buying minus selling, added up — for Binance, Bybit and OKX side by side. See when one venue buys while the others sell.",
    ),
    (
        "$",
        "Large trades",
        "Every single trade of $50,000 or more, with its side and size, the moment it prints.",
    ),
    (
        "⇄",
        "Cross-exchange spread",
        "Bybit and OKX against Binance, in dollars and basis points, every second.",
    ),
    (
        "1s",
        "1-second candles",
        "Built from every trade, not sampled. Zoom from one second to one hour.",
    ),
    (
        "◎",
        "The pairs that matter",
        "The most-traded pairs listed on all three exchanges, picked automatically every day. No stablecoins, no leveraged tokens.",
    ),
    (
        "⚡",
        "Built for speed",
        "Written end to end in Rust — from the exchange feeds to the chart in your browser.",
    ),
];

const RELIABILITY: &[(&str, &str)] = &[
    (
        "Connection drops",
        "Reconnects automatically within seconds and keeps the candle it was building.",
    ),
    (
        "Missed data",
        "Fills gaps with real data downloaded from the exchange, not guesses.",
    ),
    (
        "Duplicate trades",
        "Recognised by trade ID and counted once.",
    ),
    (
        "Busy markets",
        "Saving never slows down reading: a separate writer stores data in batches.",
    ),
];

const FAQ: &[(&str, &str)] = &[
    (
        "Where does the data come from?",
        "Directly from the public market-data feeds of Binance, Bybit and OKX. tickstream reads every trade and builds its own candles and order-flow numbers.",
    ),
    (
        "How live is it?",
        "A 1-second candle is published about one second after it closes and pushed straight to your browser. Large trades appear within about a second.",
    ),
    (
        "What is CVD?",
        "Cumulative volume delta: aggressive buying minus aggressive selling, added up over time. It shows which side is pushing — and tickstream shows it per exchange.",
    ),
    (
        "Is this trading advice?",
        "No. tickstream is an analysis tool. It shows what happened in the market; it does not tell you what to buy or sell.",
    ),
    (
        "Can I cancel any time?",
        "Yes. Pro will be a monthly subscription you can cancel whenever you like.",
    ),
];

// ------------------------------------------------------------------ live numbers

/// Numbers from the last minute, shown at the top to prove it's live.
#[derive(Clone, Debug)]
pub struct LiveStats {
    pub markets: i64,
    pub trades_per_min: i64,
    pub large_today: i64,
    pub btc: Option<f64>,
}

// ------------------------------------------------------------------ rendering

/// The whole home page as an HTML document. `user` = email of the logged-in visitor.
pub fn render_home(stats: Option<LiveStats>, user: Option<String>) -> String {
    // Components need an "owner" (Leptos' bookkeeping for reactive state), even on the server
    let body = Owner::new().with(|| view! { <Home stats=stats user=user /> }.to_html());
    document(
        "tickstream — live crypto order flow across Binance, Bybit and OKX",
        &body,
    )
}

/// Which account page to show.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AuthPage {
    Login,
    Register,
}

/// The log-in or sign-up page. `error` is shown above the form; `email` refills the field.
pub fn render_auth(page: AuthPage, error: Option<&str>, email: &str) -> String {
    let (error, email) = (error.map(str::to_string), email.to_string());
    let title = match page {
        AuthPage::Login => "Log in — tickstream",
        AuthPage::Register => "Create your account — tickstream",
    };
    let body = Owner::new().with(|| view! { <Auth page=page error=error email=email /> }.to_html());
    document(title, &body)
}

/// Wrap a page body in the HTML document with head, styles and meta tags.
fn document(title: &str, body: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<meta name="description" content="See who is really buying and selling. Live CVD, large trades and cross-exchange spreads for Binance, Bybit and OKX, second by second.">
<meta property="og:title" content="tickstream — live crypto order flow">
<meta property="og:image" content="/static/terminal.jpg?v={img}">
<link rel="stylesheet" href="/static/home.css?v={css}">
</head>
<body>{body}</body>
</html>"#,
        css = fingerprint(CSS.as_bytes()),
        img = fingerprint(SCREENSHOT_JPG),
    )
}

#[component]
fn Home(stats: Option<LiveStats>, user: Option<String>) -> impl IntoView {
    view! {
        <Nav user=user />
        <Hero stats=stats.clone() />
        <Features />
        <OrderFlow />
        <Reliability />
        <Pricing />
        <Faq />
        <Footer />
    }
}

#[component]
fn Nav(user: Option<String>) -> impl IntoView {
    // Logged in: show who, and a way out. Otherwise: log in / sign up.
    let account = match user {
        Some(email) => view! {
            <span class="who">{email}</span>
            <form method="post" action="/logout"><button class="btn ghost small">"Log out"</button></form>
            <a class="btn primary small" href="/app/">"Open terminal"</a>
        }
        .into_any(),
        None => view! {
            <a class="btn ghost small" href="/login">"Log in"</a>
            <a class="btn primary small" href="/register">"Sign up free"</a>
        }
        .into_any(),
    };
    view! {
        <nav>
            <div class="wrap">
                <a class="logo" href="/"><i></i>"tickstream"</a>
                <div class="links">
                    <a href="#features">"Features"</a>
                    <a href="#orderflow">"Order flow"</a>
                    <a href="#pricing">"Pricing"</a>
                    <a href="#faq">"FAQ"</a>
                </div>
                {account}
            </div>
        </nav>
    }
}

#[component]
fn Hero(stats: Option<LiveStats>) -> impl IntoView {
    view! {
        <header class="hero">
            <div class="wrap">
                <span class="pill"><b></b>"Binance · Bybit · OKX — live"</span>
                <h1>"Real-time crypto " <em>"order flow"</em> ","<br />"second by second"</h1>
                <p class="lead">
                    "See who is really buying and selling. tickstream streams every trade from three
                    exchanges and turns it into live candles, CVD, large-trade alerts and
                    cross-exchange spreads — in one fast terminal."
                </p>
                <div class="cta">
                    <a class="btn primary" href="/register">"Start free →"</a>
                    <a class="btn ghost" href="/app/">"Open the terminal"</a>
                </div>
                <div class="shot">
                    <img
                        src=format!("/static/terminal.jpg?v={}", fingerprint(SCREENSHOT_JPG))
                        width="1480"
                        height="900"
                        alt="The tickstream terminal: a screener of 20 crypto pairs, a live BTC/USDT candlestick chart, CVD for Binance, Bybit and OKX, the cross-exchange spread, the tape and large trades"
                    />
                </div>
                {stats.map(|s| view! { <StatsBand stats=s /> })}
            </div>
        </header>
    }
}

#[component]
fn StatsBand(stats: LiveStats) -> impl IntoView {
    let btc = stats
        .btc
        .map(|p| format!("${}", thousands(p.round() as i64)))
        .unwrap_or_else(|| "—".into());
    view! {
        <div class="stats">
            <div class="stat"><div class="n">{stats.markets}</div><div class="l">"live markets right now"</div></div>
            <div class="stat"><div class="n">{thousands(stats.trades_per_min)}</div><div class="l">"trades in the last minute"</div></div>
            <div class="stat"><div class="n">{stats.large_today}</div><div class="l">"large trades in 24 hours"</div></div>
            <div class="stat"><div class="n">{btc}</div><div class="l">"BTC on Binance, a second ago"</div></div>
        </div>
        <p class="note"><span class="dot"></span>"Live numbers from tickstream's own data, updated on every visit."</p>
    }
}

#[component]
fn Features() -> impl IntoView {
    view! {
        <section id="features">
            <div class="wrap">
                <div class="eyebrow">"What you get"</div>
                <h2>"Price tells you where. Order flow tells you who."</h2>
                <p class="sub">"Everything a trader needs to read the tape across the three biggest exchanges."</p>
                <div class="grid">
                    {FEATURES.iter().map(|(icon, title, text)| view! {
                        <div class="card">
                            <div class="ico">{*icon}</div>
                            <h3>{*title}</h3>
                            <p>{*text}</p>
                        </div>
                    }).collect_view()}
                </div>
            </div>
        </section>
    }
}

#[component]
fn OrderFlow() -> impl IntoView {
    view! {
        <section id="orderflow">
            <div class="wrap">
                <div class="eyebrow">"Order flow"</div>
                <h2>"See who is pushing — on every exchange"</h2>
                <p class="sub">"A candle shows where price went. Order flow shows which side was aggressive. Comparing venues shows where the pressure really comes from."</p>
                <div class="split">
                    <div class="cvd">
                        <div class="bar"><span>"CVD · BUY − SELL VOLUME"</span><span>"BTC/USDT · 30m"</span></div>
                        <div class="legend">
                            <span style="color:var(--accent)">"Binance +7.12 BTC"</span>
                            <span style="color:var(--bybit)">"Bybit −1.21 BTC"</span>
                            <span style="color:var(--okx)">"OKX −0.43 BTC"</span>
                        </div>
                        <svg viewBox="0 0 600 220" preserveAspectRatio="none">
                            <line x1="0" y1="150" x2="600" y2="150" stroke="#5A6472" stroke-dasharray="4 4"></line>
                            <polyline fill="none" stroke="#8B7CFF" stroke-width="2.2" points="0,150 40,148 80,140 120,143 160,128 200,131 240,118 280,121 320,104 360,96 400,101 440,80 480,62 520,70 560,44 600,38"></polyline>
                            <polyline fill="none" stroke="#F5B841" stroke-width="2" points="0,150 40,152 80,149 120,156 160,151 200,160 240,157 280,165 320,160 360,168 400,164 440,171 480,166 520,175 560,170 600,176"></polyline>
                            <polyline fill="none" stroke="#5AA9FF" stroke-width="2" points="0,150 40,149 80,153 120,150 160,155 200,152 240,158 280,154 320,157 360,155 400,160 440,157 480,161 520,158 560,162 600,160"></polyline>
                        </svg>
                    </div>
                    <ul class="checks">
                        <li><span><b>"Delta per candle"</b>" — aggressive buy volume minus aggressive sell volume."</span></li>
                        <li><span><b>"CVD"</b>" — the running total of delta, for Binance, Bybit and OKX on one scale."</span></li>
                        <li><span><b>"Large trades"</b>" — every single trade of $50k or more, with side and size."</span></li>
                        <li><span><b>"Cross-exchange spread"</b>" — Bybit and OKX minus Binance, second by second."</span></li>
                    </ul>
                </div>
            </div>
        </section>
    }
}

#[component]
fn Reliability() -> impl IntoView {
    view! {
        <section id="reliability">
            <div class="wrap">
                <div class="eyebrow">"Reliability"</div>
                <h2>"Built for markets that never sleep"</h2>
                <p class="sub">"Exchange feeds drop, stall and repeat themselves. tickstream is built to handle it, so your charts stay complete."</p>
                <table>
                    <tbody>
                        {RELIABILITY.iter().map(|(problem, answer)| view! {
                            <tr><td>{*problem}</td><td>{*answer}</td></tr>
                        }).collect_view()}
                    </tbody>
                </table>
            </div>
        </section>
    }
}

#[component]
fn Pricing() -> impl IntoView {
    view! {
        <section id="pricing">
            <div class="wrap">
                <div class="eyebrow">"Pricing"</div>
                <h2>"Start free. Go Pro when you need it live."</h2>
                {PRICES_ARE_DRAFT.then(|| view! { <p class="draft">"Draft pricing — not final yet."</p> })}
                <div class="plans">
                    {PLANS.iter().map(|plan| view! {
                        <div class="plan" class:highlighted=plan.highlighted>
                            {plan.highlighted.then(|| view! { <div class="ribbon">"Most popular"</div> })}
                            <h3>{plan.name}</h3>
                            <p class="tagline">{plan.tagline}</p>
                            <div class="price"><b>{plan.price}</b>" "<span>{plan.period}</span></div>
                            <ul>{plan.features.iter().map(|f| view! { <li>{*f}</li> }).collect_view()}</ul>
                            <a class=if plan.highlighted { "btn primary full" } else { "btn ghost full" } href="/register">{plan.cta}</a>
                        </div>
                    }).collect_view()}
                </div>
            </div>
        </section>
    }
}

#[component]
fn Faq() -> impl IntoView {
    view! {
        <section id="faq">
            <div class="wrap narrow">
                <div class="eyebrow">"FAQ"</div>
                <h2>"Questions"</h2>
                {FAQ.iter().map(|(q, a)| view! {
                    <details>
                        <summary>{*q}</summary>
                        <p>{*a}</p>
                    </details>
                }).collect_view()}
            </div>
        </section>
    }
}

#[component]
fn Footer() -> impl IntoView {
    view! {
        <footer>
            <div class="wrap">
                <span class="logo"><i></i>"tickstream"</span>
                <span class="links">
                    <a href="/app/">"Terminal"</a>
                    <a href="/#pricing">"Pricing"</a>
                    <a href="/terms">"Terms"</a>
                    <a href="/privacy">"Privacy"</a>
                </span>
                <span class="faint">"Market data from Binance, Bybit and OKX. Not financial advice."</span>
            </div>
        </footer>
    }
}

#[component]
fn Auth(page: AuthPage, error: Option<String>, email: String) -> impl IntoView {
    let register = page == AuthPage::Register;
    view! {
        <Nav user=None />
        <main class="auth">
            <div class="auth-card">
                <a class="logo" href="/"><i></i>"tickstream"</a>
                <h1>{if register { "Create your account" } else { "Welcome back" }}</h1>
                <p class="sub">
                    {if register { "Free forever on the major pairs. No card needed." } else { "Log in to open your terminal." }}
                </p>
                {error.map(|e| view! { <p class="form-error" role="alert">{e}</p> })}
                <form method="post" action=if register { "/register" } else { "/login" }>
                    <label>
                        "Email"
                        <input type="email" name="email" value=email required autocomplete="email" autofocus />
                    </label>
                    <label>
                        "Password"
                        <input
                            type="password"
                            name="password"
                            required
                            minlength=if register { "10" } else { "1" }
                            maxlength="128"
                            autocomplete=if register { "new-password" } else { "current-password" }
                        />
                    </label>
                    {register.then(|| view! { <p class="hint">"At least 10 characters."</p> })}
                    <button class="btn primary full" type="submit">
                        {if register { "Create account" } else { "Log in" }}
                    </button>
                </form>
                {register.then(|| view! {
                    <p class="consent">
                        "By creating an account you agree to the "
                        <a href="/terms">"Terms of Service"</a>" and "<a href="/privacy">"Privacy Policy"</a>"."
                    </p>
                })}
                <p class="switch">
                    {if register {
                        view! { "Already have an account? " <a href="/login">"Log in"</a> }.into_any()
                    } else {
                        view! { "New to tickstream? " <a href="/register">"Create an account"</a> }.into_any()
                    }}
                </p>
            </div>
        </main>
    }
}

/// 1234567 → "1,234,567"
fn thousands(n: i64) -> String {
    let digits = n.abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if n < 0 { format!("-{out}") } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_pages() {
        let html = render_auth(AuthPage::Register, Some("Bad <email>"), "a@b.co");
        assert!(html.contains("Create your account") && html.contains("new-password"));
        assert!(html.contains("Bad &lt;email&gt;")); // text is escaped, never raw HTML
        assert!(html.contains(r#"value="a@b.co""#));
        let html = render_auth(AuthPage::Login, None, "");
        assert!(html.contains("current-password") && html.contains(r#"action="/login""#));
    }

    #[test]
    fn asset_urls_change_when_the_file_changes() {
        assert_eq!(fingerprint(b"a{}"), fingerprint(b"a{}"));
        assert_ne!(fingerprint(b"a{}"), fingerprint(b"a{ }"));
        let html = render_home(None, None);
        assert!(html.contains(&format!(
            "/static/home.css?v={}",
            fingerprint(CSS.as_bytes())
        )));
    }

    #[test]
    fn legal_pages() {
        let terms = render_terms(None);
        assert!(terms.contains("Terms of Service") && terms.contains("Not financial advice"));
        let privacy = render_privacy(Some("ann@example.com".into()));
        assert!(privacy.contains("ts_session") && privacy.contains("ann@example.com"));
        // the draft banner shows exactly while placeholders remain
        assert_eq!(
            privacy.contains("Draft — not yet reviewed"),
            BUSINESS.is_draft()
        );
        // sign-up links to both
        let register = render_auth(AuthPage::Register, None, "");
        assert!(register.contains(r#"href="/terms""#) && register.contains(r#"href="/privacy""#));
    }

    #[test]
    fn formats_thousands() {
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(thousands(12), "12");
    }

    #[test]
    fn renders_the_whole_page() {
        let html = render_home(None, None);
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("order flow"));
        assert!(html.contains("$19") && html.contains("Draft pricing"));
        assert!(html.contains("Can I cancel any time?"));
        assert!(!html.contains("trades in the last minute")); // no live band without numbers

        assert!(html.contains("Sign up free")); // logged out
        let html = render_home(
            Some(LiveStats {
                markets: 60,
                trades_per_min: 4021,
                large_today: 28,
                btc: Some(47_851.6),
            }),
            Some("ann@example.com".into()),
        );
        assert!(html.contains("ann@example.com") && html.contains("Log out"));
        assert!(html.contains("4,021") && html.contains("$47,852"));
    }
}
