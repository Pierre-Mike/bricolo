//! The logic, with no capability calls and no generated bindings, so
//! `cargo test` runs it natively.

use serde_json::Value;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

/// The settings from `init`, with defaults for missing keys.
#[derive(Debug, PartialEq)]
pub struct Settings {
    pub every_ms: u32,
}

impl Settings {
    /// At least 30 s between calls: the endpoint is rate limited.
    pub fn from_json(config: &str) -> Self {
        let every_ms = serde_json::from_str::<Value>(config)
            .ok()
            .and_then(|c| c["every_ms"].as_u64())
            .and_then(|ms| u32::try_from(ms).ok())
            .unwrap_or(120_000)
            .max(30_000);
        Settings { every_ms }
    }
}

/// The access token in the Keychain item Claude Code writes:
/// `{"claudeAiOauth": {"accessToken": "..."}}`.
pub fn token(keychain: &str) -> Option<String> {
    let v: Value = serde_json::from_str(keychain.trim()).ok()?;
    let t = v["claudeAiOauth"]["accessToken"].as_str()?;
    (!t.is_empty()).then(|| t.to_string())
}

/// When the access token expires, in Unix seconds, from `expiresAt`
/// (milliseconds) in the same item.
pub fn expires_at(keychain: &str) -> Option<i64> {
    let v: Value = serde_json::from_str(keychain.trim()).ok()?;
    v["claudeAiOauth"]["expiresAt"].as_i64().map(|ms| ms / 1000)
}

/// The Keychain item Claude Code keeps its sign-in in.
pub const SERVICE: &str = "Claude Code-credentials";

/// Claude Code's OAuth client, the one its sign-in belongs to.
const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";

/// The scopes Claude Code asks for when the item lists none.
const SCOPES: &str =
    "user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload";

/// The JSON body that trades the item's refresh token for a new access
/// token, the request Claude Code sends when its token runs out. None
/// when the item has no refresh token.
pub fn refresh_request(keychain: &str) -> Option<String> {
    let v: Value = serde_json::from_str(keychain.trim()).ok()?;
    let o = &v["claudeAiOauth"];
    let refresh = o["refreshToken"].as_str().filter(|t| !t.is_empty())?;
    let scope = o["scopes"]
        .as_array()
        .map(|s| {
            s.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| SCOPES.to_string());
    Some(
        serde_json::json!({
            "grant_type": "refresh_token",
            "refresh_token": refresh,
            "client_id": CLIENT_ID,
            "scope": scope,
        })
        .to_string(),
    )
}

/// The Keychain item with the token endpoint's answer folded in: the new
/// access token, the new refresh token (the old one stops working), and
/// their expiry in milliseconds from `now_ms`. Every other key is kept.
pub fn refreshed(keychain: &str, answer: &str, now_ms: i64) -> Result<String, String> {
    let mut v: Value =
        serde_json::from_str(keychain.trim()).map_err(|_| "the Keychain item is not JSON")?;
    let a: Value =
        serde_json::from_str(answer).map_err(|_| "the token endpoint did not answer JSON")?;
    let access = a["access_token"]
        .as_str()
        .filter(|t| !t.is_empty())
        .ok_or("the token endpoint gave no access token")?;
    let expires_in = a["expires_in"]
        .as_i64()
        .ok_or("the token endpoint gave no expiry")?;
    let o = v
        .get_mut("claudeAiOauth")
        .and_then(Value::as_object_mut)
        .ok_or("the Keychain item has no claudeAiOauth")?;
    o.insert("accessToken".into(), access.into());
    o.insert("expiresAt".into(), (now_ms + expires_in * 1000).into());
    if let Some(r) = a["refresh_token"].as_str().filter(|t| !t.is_empty()) {
        o.insert("refreshToken".into(), r.into());
    }
    if let Some(s) = a["refresh_token_expires_in"].as_i64() {
        o.insert("refreshTokenExpiresAt".into(), (now_ms + s * 1000).into());
    }
    if let Some(s) = a["scope"].as_str() {
        let scopes: Vec<Value> = s
            .split(' ')
            .filter(|s| !s.is_empty())
            .map(Value::from)
            .collect();
        if !scopes.is_empty() {
            o.insert("scopes".into(), scopes.into());
        }
    }
    Ok(v.to_string())
}

/// The account of the Keychain item, from the attributes
/// `security find-generic-password` prints: `"acct"<blob>="me"`.
pub fn account(attributes: &str) -> Option<String> {
    let line = attributes
        .lines()
        .find(|l| l.trim_start().starts_with("\"acct\"<blob>="))?;
    let value = line.split_once("<blob>=")?.1.trim();
    let name = value.strip_prefix('"')?.strip_suffix('"')?;
    (!name.is_empty() && !name.contains(['"', '\\'])).then(|| name.to_string())
}

/// The `security` arguments that write `json` to the item, as Claude Code
/// writes an item this size: hex with `-X`, non-ASCII as `\uXXXX`. The
/// item also holds MCP sign-ins and runs past the `security -i` line
/// limit, so Claude Code passes it in argv too.
pub fn keychain_write(account: &str, json: &str) -> Vec<String> {
    let mut ascii = String::with_capacity(json.len());
    for c in json.chars() {
        if c.is_ascii() {
            ascii.push(c);
        } else {
            let mut units = [0u16; 2];
            for u in c.encode_utf16(&mut units) {
                ascii.push_str(&format!("\\u{u:04x}"));
            }
        }
    }
    let hex: String = ascii.bytes().map(|b| format!("{b:02x}")).collect();
    [
        "add-generic-password",
        "-U",
        "-a",
        account,
        "-s",
        SERVICE,
        "-X",
        &hex,
    ]
    .iter()
    .map(|a| a.to_string())
    .collect()
}

/// One rate-limit window: percent used and when it resets, in Unix seconds.
/// `resets_at` is none while the window has not started.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub used: f64,
    pub resets_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Usage {
    pub session: Option<Window>,
    pub week: Option<Window>,
}

/// The body of `GET /api/oauth/usage`.
pub fn usage(body: &str) -> Result<Usage, String> {
    let v: Value = serde_json::from_str(body).map_err(|e| format!("not JSON: {e}"))?;
    let window = |key: &str| {
        let w = &v[key];
        let used = w["utilization"].as_f64()?;
        Some(Window {
            used: used.clamp(0.0, 100.0),
            resets_at: w["resets_at"].as_str().and_then(rfc3339),
        })
    };
    Ok(Usage {
        session: window("five_hour"),
        week: window("seven_day"),
    })
}

/// Unix seconds from an RFC 3339 time such as `2026-11-26T17:40:00.123+00:00`
/// or `...Z`. Fractions are dropped.
pub fn rfc3339(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (h, mi, sec) = (n(11..13)?, n(14..16)?, n(17..19)?);
    let mut rest = &s[19..];
    if let Some(frac) = rest.strip_prefix('.') {
        rest = frac.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let offset = match rest {
        "Z" | "z" => 0,
        _ => {
            let sign = match rest.as_bytes().first()? {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let oh = rest.get(1..3)?.parse::<i64>().ok()?;
            let om = rest.get(4..6)?.parse::<i64>().ok()?;
            sign * (oh * HOUR + om * 60)
        }
    };
    Some(days_from_civil(y, mo, d) * DAY + h * HOUR + mi * 60 + sec - offset)
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// "in 2 h 10 min", "in 3 d 4 h", "in 12 min", "now".
pub fn until(secs: i64) -> String {
    if secs <= 0 {
        return "now".into();
    }
    let mins = (secs + 59) / 60;
    let (d, h, m) = (mins / 1440, mins % 1440 / 60, mins % 60);
    match (d, h) {
        (0, 0) => format!("in {m} min"),
        (0, _) if m == 0 => format!("in {h} h"),
        (0, _) => format!("in {h} h {m} min"),
        (_, 0) => format!("in {d} d"),
        _ => format!("in {d} d {h} h"),
    }
}

/// One bar of the widget, as `ui.set-gauge-widget` takes it.
#[derive(Debug, PartialEq)]
pub struct Gauge {
    pub label: String,
    pub value: String,
    pub fill: u8,
    pub marks: u8,
    pub now: Option<u8>,
    pub note: String,
}

/// The gauge for one window: filled to the percent used, one segment per
/// `unit`, a line at the share of the window gone, the time to the reset
/// under it. The hub turns the fill amber when it passes the line.
fn window_gauge(name: &str, w: &Window, unit: i64, units: u8, now: i64) -> Gauge {
    let length = unit * i64::from(units);
    let (gone, note) = match w.resets_at {
        Some(at) => {
            let left = (at - now).clamp(0, length);
            let pct = (100 * (length - left) + length / 2) / length;
            (Some(pct as u8), format!("Resets {}", until(at - now)))
        }
        None => (None, "Starts at your next message".into()),
    };
    Gauge {
        label: name.into(),
        value: format!("{:.0}%", w.used),
        fill: w.used.round().clamp(0.0, 100.0) as u8,
        marks: units,
        now: gone,
        note,
    }
}

/// The widget's gauges: the 5-hour session in hours, the week in days.
pub fn gauges(u: &Usage, now: i64) -> Vec<Gauge> {
    let mut out = Vec::new();
    if let Some(w) = &u.session {
        out.push(window_gauge("Session", w, HOUR, 5, now));
    }
    if let Some(w) = &u.week {
        out.push(window_gauge("Week", w, DAY, 7, now));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_and_floor() {
        assert_eq!(Settings::from_json("{}").every_ms, 120_000);
        assert_eq!(Settings::from_json(r#"{"every_ms":1000}"#).every_ms, 30_000);
        assert_eq!(
            Settings::from_json(r#"{"every_ms":60000}"#).every_ms,
            60_000
        );
    }

    #[test]
    fn reads_the_token() {
        let k = r#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-x","refreshToken":"r"}}"#;
        assert_eq!(token(k).as_deref(), Some("sk-ant-oat01-x"));
        assert_eq!(token("{}"), None);
        assert_eq!(token("junk"), None);
    }

    #[test]
    fn reads_the_expiry() {
        let k = r#"{"claudeAiOauth":{"accessToken":"t","expiresAt":9000}}"#;
        assert_eq!(expires_at(k), Some(9));
        assert_eq!(expires_at("{}"), None);
    }

    const ITEM: &str = r#"{"mcpOAuth":{"a":1},"claudeAiOauth":{"accessToken":"old","refreshToken":"r1","expiresAt":1000,"scopes":["user:profile","user:inference"],"subscriptionType":"max"}}"#;

    #[test]
    fn asks_for_a_refresh_with_the_item_scopes() {
        let body: Value = serde_json::from_str(&refresh_request(ITEM).unwrap()).unwrap();
        assert_eq!(body["grant_type"], "refresh_token");
        assert_eq!(body["refresh_token"], "r1");
        assert_eq!(body["client_id"], CLIENT_ID);
        assert_eq!(body["scope"], "user:profile user:inference");
        let bare = r#"{"claudeAiOauth":{"refreshToken":"r"}}"#;
        let body: Value = serde_json::from_str(&refresh_request(bare).unwrap()).unwrap();
        assert_eq!(body["scope"], SCOPES);
        assert_eq!(
            refresh_request(r#"{"claudeAiOauth":{"accessToken":"t"}}"#),
            None
        );
    }

    #[test]
    fn folds_the_answer_into_the_item() {
        let answer = r#"{"access_token":"new","refresh_token":"r2","expires_in":28800,"refresh_token_expires_in":100,"scope":"user:profile user:inference"}"#;
        let v: Value = serde_json::from_str(&refreshed(ITEM, answer, 5_000).unwrap()).unwrap();
        let o = &v["claudeAiOauth"];
        assert_eq!(o["accessToken"], "new");
        assert_eq!(o["refreshToken"], "r2");
        assert_eq!(o["expiresAt"], 5_000 + 28_800_000);
        assert_eq!(o["refreshTokenExpiresAt"], 105_000);
        assert_eq!(o["subscriptionType"], "max");
        assert_eq!(v["mcpOAuth"]["a"], 1);
    }

    #[test]
    fn keeps_the_refresh_token_when_none_comes_back() {
        let answer = r#"{"access_token":"new","expires_in":60}"#;
        let v: Value = serde_json::from_str(&refreshed(ITEM, answer, 0).unwrap()).unwrap();
        assert_eq!(v["claudeAiOauth"]["refreshToken"], "r1");
        assert!(refreshed(ITEM, r#"{"error":"invalid_grant"}"#, 0).is_err());
    }

    #[test]
    fn reads_the_account() {
        let attrs = "keychain: \"/Users/me/Library/Keychains/login.keychain-db\"\nattributes:\n    \"acct\"<blob>=\"me\"\n    \"svce\"<blob>=\"Claude Code-credentials\"\n";
        assert_eq!(account(attrs).as_deref(), Some("me"));
        assert_eq!(account("    \"acct\"<blob>=<NULL>\n"), None);
        assert_eq!(account("    \"acct\"<blob>=\"a\\\"b\"\n"), None);
    }

    #[test]
    fn writes_hex_with_non_ascii_escaped() {
        let args = keychain_write("me", "{\"n\":\"é\"}");
        let hex: String = "{\"n\":\"\\u00e9\"}"
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            args,
            [
                "add-generic-password",
                "-U",
                "-a",
                "me",
                "-s",
                "Claude Code-credentials",
                "-X",
                &hex
            ]
        );
    }

    #[test]
    fn parses_times() {
        assert_eq!(rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(rfc3339("2026-11-26T17:40:00Z"), Some(1_795_714_800));
        assert_eq!(
            rfc3339("2026-11-26T17:40:00.123456+00:00"),
            Some(1_795_714_800)
        );
        assert_eq!(rfc3339("2026-11-26T18:40:00+01:00"), Some(1_795_714_800));
        assert_eq!(rfc3339("yesterday"), None);
    }

    #[test]
    fn parses_usage() {
        let body = r#"{"five_hour":{"utilization":42.0,"resets_at":"2026-11-26T17:40:00Z"},
            "seven_day":{"utilization":18,"resets_at":null},"seven_day_opus":null}"#;
        let u = usage(body).unwrap();
        assert_eq!(
            u.session,
            Some(Window {
                used: 42.0,
                resets_at: Some(1_795_714_800)
            })
        );
        assert_eq!(
            u.week,
            Some(Window {
                used: 18.0,
                resets_at: None
            })
        );
        assert!(usage("<html>").is_err());
    }

    #[test]
    fn time_left() {
        assert_eq!(until(-5), "now");
        assert_eq!(until(30), "in 1 min");
        assert_eq!(until(2 * HOUR + 600), "in 2 h 10 min");
        assert_eq!(until(3 * HOUR), "in 3 h");
        assert_eq!(until(3 * DAY + 4 * HOUR), "in 3 d 4 h");
        assert_eq!(until(2 * DAY), "in 2 d");
    }

    #[test]
    fn gauges_mark_hours_and_days() {
        let now = 1_000_000;
        let u = Usage {
            session: Some(Window {
                used: 5.4,
                resets_at: Some(now + 2 * HOUR + 48 * 60),
            }),
            week: Some(Window {
                used: 25.0,
                resets_at: None,
            }),
        };
        let g = gauges(&u, now);
        assert_eq!(
            g[0],
            Gauge {
                label: "Session".into(),
                value: "5%".into(),
                fill: 5,
                marks: 5,
                // 2 h 12 min of 5 h gone.
                now: Some(44),
                note: "Resets in 2 h 48 min".into(),
            }
        );
        assert_eq!(g[1].marks, 7);
        assert_eq!(g[1].now, None);
        assert_eq!(g[1].note, "Starts at your next message");
        let none = Usage {
            session: None,
            week: None,
        };
        assert!(gauges(&none, now).is_empty());
    }

    #[test]
    fn a_reset_in_the_past_fills_the_window() {
        let w = Window {
            used: 100.0,
            resets_at: Some(10),
        };
        let g = window_gauge("Week", &w, DAY, 7, 1_000);
        assert_eq!((g.fill, g.now), (100, Some(100)));
        assert_eq!(g.note, "Resets now");
    }
}
