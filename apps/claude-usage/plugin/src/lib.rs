//! claude-usage: Claude plan usage in a widget on the hub. One gauge per
//! window, filled to the percent used: the 5-hour session in hour
//! segments, the week in day segments, each with a line at the time gone.
//!
//! It reads Claude Code's sign-in from the login Keychain with
//! `security`, then asks the same endpoint Claude Code's `/usage` asks.
//! The token stays in memory for one refresh and is never logged.
//!
//! `domain.rs` holds the logic as plain functions, tested with
//! `cargo test`. This file is the adapter.
//!
//! Build:   cargo build --target wasm32-wasip2 --release
//! Check:   bricolo check .
//! Install: bricolo install . -y

// The generated `event` bindings take more than seven arguments.
#![allow(clippy::too_many_arguments)]

mod domain;

wit_bindgen::generate!({
    path: "wit",
    world: "bricolo:stdlib/plugin",
});

use bricolo::stdlib::log::{self, Level};
use bricolo::stdlib::{http, shell, timer, ui};

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";

struct Plugin;

/// Where Claude Code trades a refresh token for a new access token.
const TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";

async fn security(args: Vec<String>) -> Result<shell::Output, String> {
    shell::run("/usr/bin/security".into(), args, vec![])
        .await
        .map_err(|e| format!("security: {e:?}"))
}

/// The JSON in the first "Claude Code-credentials" item. With several
/// items of that name, `security` may return an old one: delete the stale
/// ones in Keychain Access.
async fn read_item() -> Result<String, String> {
    let args = ["find-generic-password", "-s", domain::SERVICE, "-w"];
    let out = security(args.iter().map(|a| a.to_string()).collect()).await?;
    if out.code != Some(0) {
        return Err("no Claude Code sign-in in the Keychain".into());
    }
    Ok(out.stdout)
}

/// The access token, refreshed first when it has run out. Claude Code
/// refreshes its own token only while it runs, so a node left alone
/// overnight finds the one in the Keychain expired.
async fn token() -> Result<String, String> {
    let mut item = read_item().await?;
    if let Some(at) = domain::expires_at(&item) {
        let left = at - now();
        log::write(
            Level::Debug,
            &format!("Keychain token expires {}", domain::until(left)),
        );
        if left <= 0 {
            item = refresh(&item).await.map_err(|e| {
                format!("the Keychain sign-in expired and could not be refreshed ({e}); run Claude Code once")
            })?;
        }
    }
    domain::token(&item).ok_or_else(|| "the Keychain item has no access token".into())
}

/// Refreshes the sign-in the way Claude Code does and saves it back to
/// the Keychain, so Claude Code picks up the new refresh token: the old
/// one stops working once used. Only called on an expired token, when no
/// running Claude Code is keeping it fresh.
async fn refresh(item: &str) -> Result<String, String> {
    let body = domain::refresh_request(item).ok_or("the Keychain item has no refresh token")?;
    let req = http::Request {
        method: "POST".into(),
        url: TOKEN_URL.into(),
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.into_bytes(),
        timeout_ms: Some(15_000),
    };
    let res = http::send(req).await.map_err(|e| format!("{e:?}"))?;
    if res.status != 200 {
        // Error answers carry no token, so the start of one is safe to log.
        let short: String = String::from_utf8_lossy(&res.body)
            .chars()
            .take(300)
            .collect();
        log::write(
            Level::Warn,
            &format!("token refresh answered {}: {short}", res.status),
        );
        return Err(format!("HTTP {}", res.status));
    }
    let fresh = domain::refreshed(item, &String::from_utf8_lossy(&res.body), now() * 1000)?;

    // Claude Code may have refreshed while we asked. Its item wins then,
    // and ours is dropped rather than written over it.
    let current = read_item().await?;
    if domain::token(&current) != domain::token(item) {
        log::write(
            Level::Info,
            "Claude Code refreshed the sign-in first; using its token",
        );
        return Ok(current);
    }
    let args = ["find-generic-password", "-s", domain::SERVICE];
    let attrs = security(args.iter().map(|a| a.to_string()).collect()).await?;
    let account = domain::account(&attrs.stdout).ok_or("the Keychain item has no account")?;
    let out = security(domain::keychain_write(&account, &fresh)).await?;
    let saved = out.code == Some(0)
        && domain::token(&read_item().await.unwrap_or_default()) == domain::token(&fresh);
    if saved {
        log::write(
            Level::Info,
            "refreshed the Claude Code sign-in in the Keychain",
        );
    } else {
        log::write(
            Level::Error,
            &format!(
                "refreshed the sign-in but could not save it to the Keychain ({}); Claude Code will ask you to sign in again",
                out.stderr.trim()
            ),
        );
    }
    Ok(fresh)
}

async fn fetch() -> Result<domain::Usage, String> {
    let token = token().await?;
    let req = http::Request {
        method: "GET".into(),
        url: USAGE_URL.into(),
        headers: vec![
            ("authorization".into(), format!("Bearer {token}")),
            ("anthropic-beta".into(), "oauth-2025-04-20".into()),
            ("accept".into(), "application/json".into()),
        ],
        body: vec![],
        timeout_ms: Some(15_000),
    };
    let res = http::send(req).await.map_err(|e| format!("{e:?}"))?;
    if res.status != 200 {
        let body = String::from_utf8_lossy(&res.body);
        let short: String = body.chars().take(300).collect();
        log::write(
            Level::Warn,
            &format!("usage answered {}: {short}", res.status),
        );
    }
    match res.status {
        200 => domain::usage(&String::from_utf8_lossy(&res.body)),
        401 => Err("sign-in expired; run Claude Code once to refresh it".into()),
        429 => Err("rate limited; raise every_ms".into()),
        s => Err(format!("HTTP {s}")),
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The last usage read, kept so a failed refresh (a rate limit, a
/// network blip) leaves the gauges up. Their `now` line still moves,
/// since it comes from the clock.
static LAST: std::sync::Mutex<Option<domain::Usage>> = std::sync::Mutex::new(None);

async fn draw() {
    let read = match fetch().await {
        Ok(u) => {
            *LAST.lock().unwrap() = Some(u.clone());
            Ok(u)
        }
        Err(e) => {
            log::write(Level::Warn, &format!("cannot read Claude usage: {e}"));
            LAST.lock().unwrap().clone().ok_or(e)
        }
    };
    let (gauges, rows) = match read {
        Ok(u) => {
            let gauges = domain::gauges(&u, now());
            let rows = if gauges.is_empty() {
                vec![("Usage".to_string(), "no data".to_string())]
            } else {
                vec![]
            };
            (gauges, rows)
        }
        Err(e) => (vec![], vec![("Usage".to_string(), e)]),
    };
    let widget = ui::GaugeWidget {
        title: "Claude usage".into(),
        gauges: gauges
            .into_iter()
            .map(|g| ui::Gauge {
                label: g.label,
                value: g.value,
                fill: g.fill,
                marks: g.marks,
                now: g.now,
                note: g.note,
            })
            .collect(),
        rows: rows
            .into_iter()
            .map(|(label, value)| ui::WidgetRow { label, value })
            .collect(),
    };
    if let Err(e) = ui::set_gauge_widget(&widget) {
        log::write(Level::Warn, &format!("cannot set the widget: {e:?}"));
    }
}

impl Guest for Plugin {
    /// `config` is this plugin's settings as JSON.
    async fn init(config: String) -> Result<(), String> {
        let settings = domain::Settings::from_json(&config);
        draw().await;
        timer::every(settings.every_ms);
        log::write(Level::Info, "widget ready");
        Ok(())
    }

    async fn on_event(event: Event) {
        if let Event::Timer(_) = event {
            draw().await;
        }
    }

    async fn dispose() {}
}

export!(Plugin);
