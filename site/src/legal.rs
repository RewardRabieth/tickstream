//! Terms of Service and Privacy Policy.
//!
//! DRAFTS written from what the code actually does. They are not legal advice:
//! have them checked before taking payments. Fill in `BUSINESS` below; while any field
//! still starts with "[", both pages show a "draft" banner.

use leptos::prelude::*;

use super::{Footer, Nav, document};

/// Who runs tickstream. Edit these before launch.
pub struct Business {
    /// Your name or your company's registered name.
    pub operator: &'static str,
    /// Where people send privacy requests and questions.
    pub contact_email: &'static str,
    /// The country whose law governs the Terms (usually where you or your company are based).
    pub governing_law: &'static str,
    /// The payment company that sells Pro on your behalf (Paddle or Lemon Squeezy).
    pub payment_provider: &'static str,
    /// The company that runs the server.
    pub hosting_provider: &'static str,
    /// When the texts last changed.
    pub last_updated: &'static str,
}

pub const BUSINESS: Business = Business {
    operator: "[your name or company]",
    contact_email: "[contact email]",
    governing_law: "[country]",
    payment_provider: "[Paddle or Lemon Squeezy]",
    hosting_provider: "[hosting provider]",
    last_updated: "8 December 2026",
};

impl Business {
    /// True while placeholders remain.
    pub fn is_draft(&self) -> bool {
        [
            self.operator,
            self.contact_email,
            self.governing_law,
            self.payment_provider,
            self.hosting_provider,
        ]
        .iter()
        .any(|f| f.starts_with('['))
    }
}

pub fn render_terms(user: Option<String>) -> String {
    let body = Owner::new()
        .with(|| view! { <Page user=user title="Terms of Service"><TermsText /></Page> }.to_html());
    document("Terms of Service — tickstream", &body)
}

pub fn render_privacy(user: Option<String>) -> String {
    let body = Owner::new()
        .with(|| view! { <Page user=user title="Privacy Policy"><PrivacyText /></Page> }.to_html());
    document("Privacy Policy — tickstream", &body)
}

#[component]
fn Page(user: Option<String>, title: &'static str, children: Children) -> impl IntoView {
    view! {
        <Nav user=user />
        <main class="legal">
            <div class="wrap narrow">
                {BUSINESS.is_draft().then(|| view! {
                    <p class="draft">"Draft — not yet reviewed. Details in [brackets] are still to be filled in."</p>
                })}
                <h1>{title}</h1>
                <p class="updated">"Last updated: " {BUSINESS.last_updated}</p>
                {children()}
            </div>
        </main>
        <Footer />
    }
}

#[component]
fn TermsText() -> impl IntoView {
    let b = &BUSINESS;
    view! {
        <p>
            "These terms apply when you use tickstream — the website, the web terminal and the apps
            (together, \"the service\"). tickstream is run by " {b.operator} " (\"we\"). By creating an
            account or using the service you agree to these terms."
        </p>

        <h2>"1. What tickstream is"</h2>
        <p>
            "tickstream collects public trade data from cryptocurrency exchanges (currently Binance,
            Bybit and OKX) and shows it as charts and order-flow statistics such as candles, buy/sell
            delta, CVD, large trades and cross-exchange spreads."
        </p>

        <h2>"2. Not financial advice"</h2>
        <p>
            "tickstream is an analysis tool. Nothing in the service is investment, financial, legal or
            tax advice, or a recommendation to buy or sell anything. Trading cryptocurrencies is risky
            and you can lose money. You alone are responsible for your trading decisions."
        </p>

        <h2>"3. The data"</h2>
        <p>
            "The data comes from third-party exchanges and passes through our systems. It can be
            delayed, incomplete or wrong — for example when an exchange or a network connection fails.
            We work to keep it accurate and complete, but we do not guarantee that it is. Do not rely
            on tickstream as your only source of market information."
        </p>

        <h2>"4. Your account"</h2>
        <ul>
            <li>"You must be at least 18 years old and give a valid email address."</li>
            <li>"Keep your password secret. You are responsible for what happens under your account."</li>
            <li>"One account is for one person. Don't share your login."</li>
        </ul>

        <h2>"5. Free and Pro"</h2>
        <p>
            "The Free plan is free of charge and includes a limited set of pairs and features. Pro is a
            paid subscription. What each plan includes is shown on the pricing page and may change over
            time; if we reduce what a paid plan includes, we will tell you in advance."
        </p>
        <p>
            "Pro is sold through " {b.payment_provider} ", which acts as the seller (merchant of record):
            it takes the payment, charges any sales tax or VAT, and sends the receipts. Subscriptions
            renew automatically each billing period until you cancel. You can cancel at any time; Pro
            then stays active until the end of the period you have paid for. Refunds follow the
            payment provider's refund policy and any rights you have under consumer law."
        </p>

        <h2>"6. Fair use"</h2>
        <p>"When using tickstream, you agree not to:"</p>
        <ul>
            <li>"copy, resell, republish or redistribute the data, or build another data service from it;"</li>
            <li>"scrape the service or send automated requests beyond what the apps normally do;"</li>
            <li>"get around plan limits, login limits or other protections;"</li>
            <li>"attack, overload or try to break into the service or other people's accounts;"</li>
            <li>"use the service for anything illegal."</li>
        </ul>
        <p>"We may suspend or close accounts that break these rules."</p>

        <h2>"7. Availability and changes"</h2>
        <p>
            "We try to keep tickstream running at all times, but it may be interrupted for maintenance,
            by problems at the exchanges, or for other reasons. We may change, add or remove features."
        </p>

        <h2>"8. Ending your account"</h2>
        <p>
            "You can stop using tickstream at any time and ask us to delete your account (see the
            Privacy Policy). We may end or suspend the service, or your access to it, with notice where
            reasonable — or without notice if you seriously break these terms."
        </p>

        <h2>"9. Liability"</h2>
        <p>
            "The service is provided \"as is\". As far as the law allows, we are not liable for trading
            losses, lost profits, or indirect damages arising from using tickstream or from the data
            being delayed, incomplete or wrong. Where we are liable, our total liability is limited to
            the amount you paid us in the 12 months before the claim. Nothing in these terms limits
            rights that cannot be limited by law."
        </p>

        <h2>"10. Changes to these terms"</h2>
        <p>
            "We may update these terms. If a change matters, we will tell you by email or in the
            service before it applies. If you keep using tickstream after that, the new terms apply."
        </p>

        <h2>"11. Law"</h2>
        <p>"These terms are governed by the law of " {b.governing_law} "."</p>

        <h2>"12. Contact"</h2>
        <p>"Questions about these terms: " {b.contact_email} "."</p>
    }
}

#[component]
fn PrivacyText() -> impl IntoView {
    let b = &BUSINESS;
    view! {
        <p>
            "This policy explains what personal data tickstream collects, why, and what you can do
            about it. tickstream is run by " {b.operator} ", who is responsible for your data."
        </p>

        <h2>"The short version"</h2>
        <ul>
            <li>"We store your email address and a scrambled form of your password — never the password itself."</li>
            <li>"We use one cookie, to keep you logged in. No advertising, no tracking, no analytics cookies."</li>
            <li>"We don't sell your data or share it for marketing."</li>
            <li>"Card details go to our payment provider; we never see them."</li>
        </ul>

        <h2>"What we collect"</h2>
        <h3>"When you create an account"</h3>
        <ul>
            <li><b>"Email address"</b>" — to identify your account and to contact you about it."</li>
            <li>
                <b>"Password"</b>" — stored only as an Argon2 hash, a one-way scrambled form. We cannot
                read your password, and nobody who obtained our database could either."
            </li>
            <li><b>"Your plan"</b>" (Free or Pro) and "<b>"when the account was created"</b>"."</li>
        </ul>
        <h3>"When you log in"</h3>
        <ul>
            <li>
                <b>"A login cookie"</b>" (called "<code>"ts_session"</code>") holding a random code, so you
                stay logged in. It lasts 30 days, or until you log out. We store only a scrambled form of
                that code. This cookie is strictly necessary for logging in, so it needs no consent."
            </li>
            <li>
                <b>"Your IP address"</b>", only in the server's memory, to stop password-guessing and bulk
                sign-ups (limits on attempts). It is forgotten after about an hour at most and never written to disk."
            </li>
        </ul>
        <h3>"When you buy Pro"</h3>
        <p>
            {b.payment_provider} " handles the payment as the seller. It collects your payment details,
            billing address and tax information under its own privacy policy. We receive what we need
            to run your subscription — such as your email, your plan and whether it is active — but
            never your card number."
        </p>
        <h3>"What we don't collect"</h3>
        <p>
            "No analytics or tracking scripts, no advertising, no fingerprinting. The market data
            tickstream shows is about trades on exchanges, not about you."
        </p>

        <h2>"Why we use it"</h2>
        <ul>
            <li>"To provide your account and the service you signed up for (performing our contract with you)."</li>
            <li>"To keep the service secure and stop abuse (our legitimate interest)."</li>
            <li>"To meet legal obligations, such as keeping records of sales."</li>
        </ul>

        <h2>"Who else handles it"</h2>
        <ul>
            <li><b>{b.hosting_provider}</b>" runs our servers and stores the database."</li>
            <li><b>{b.payment_provider}</b>" sells Pro and processes payments."</li>
        </ul>
        <p>"We don't share your data with anyone else, unless the law requires it."</p>

        <h2>"How long we keep it"</h2>
        <p>
            "Your account data is kept while your account exists. When you ask us to delete your
            account, we delete it within 30 days, except records we must keep by law (for example
            for tax). Login sessions are deleted when you log out or when they expire."
        </p>

        <h2>"Your rights"</h2>
        <p>
            "You can ask to see the data we hold about you, correct it, receive a copy, or have it
            deleted, and you can object to how we use it. Email " {b.contact_email} " and we will reply
            within 30 days. You can also complain to the data protection authority in your country."
        </p>

        <h2>"Security"</h2>
        <p>
            "Passwords and login codes are stored only in scrambled (hashed) form, the login cookie
            can't be read by scripts on the page, and connections to tickstream are encrypted (https).
            Logins are limited to stop password guessing."
        </p>

        <h2>"Children"</h2>
        <p>"tickstream is not meant for anyone under 18, and we don't knowingly collect their data."</p>

        <h2>"Changes"</h2>
        <p>"If we change this policy in a way that matters, we will tell you before it applies."</p>

        <h2>"Contact"</h2>
        <p>"Privacy questions and requests: " {b.contact_email} "."</p>
    }
}
