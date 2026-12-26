//! The logic, with no capability calls and no generated bindings, so
//! `cargo test` runs it natively: settings, the sidecar's JSON, the tile's
//! status line, the widget's route and rows, the toasts and the requests to send.

use serde_json::{Value, json};

// ---------------------------------------------------------------- ids

/// The tile's switches.
pub const TUNNEL: &str = "tunnel";
pub const KILL: &str = "kill_switch";
/// The tile's buttons.
pub const SERVER: &str = "server";
pub const BEST: &str = "best";
pub const IMPORT: &str = "import";

pub const TITLE: &str = "WireGuard";
pub const OFFLINE: &str = "sidecar offline";
pub const DASH: &str = "—";
pub const FAILED_TOAST: &str = "Microsoft blocked: tunnel down";

// ---------------------------------------------------------------- settings

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The sidecar's base URL. Its host:port must be in `[http] allow`.
    pub url: String,
    /// How often to ask for `/status`.
    pub poll_ms: u32,
    /// The deadline of each request, `/up` and `/best` included.
    pub timeout_ms: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            url: "http://127.0.0.1:8810".into(),
            poll_ms: 500,
            timeout_ms: 5000,
        }
    }
}

impl Settings {
    /// Reads the settings JSON from `init`. Missing or wrong values keep
    /// their defaults.
    pub fn from_json(config: &str) -> Self {
        let mut settings = Self::default();
        let Ok(value) = serde_json::from_str::<Value>(config) else {
            return settings;
        };
        if let Some(url) = value["url"].as_str() {
            settings.url = url.trim_end_matches('/').into();
        }
        if let Some(ms) = value["poll_ms"].as_u64() {
            settings.poll_ms = ms.clamp(100, 3_600_000) as u32;
        }
        if let Some(ms) = value["timeout_ms"].as_u64() {
            settings.timeout_ms = ms.clamp(100, 300_000) as u32;
        }
        settings
    }
}

// ---------------------------------------------------------------- answers

/// The body of a sidecar answer as JSON, or why not. Errors are a status of
/// 400 or more with the reason as plain text.
pub fn json_of(status: u16, body: &[u8]) -> Result<Value, String> {
    let text = String::from_utf8_lossy(body);
    let text = text.trim();
    if status >= 400 {
        return Err(if text.is_empty() {
            format!("HTTP {status}")
        } else {
            clip(text, 200)
        });
    }
    serde_json::from_str(text).map_err(|e| format!("bad JSON: {e}"))
}

/// At most `max` characters, with "…" when cut.
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tunnel {
    Up,
    Down,
    Connecting,
    Failed,
}

/// `GET /status`, and the answer of `POST /up` and `POST /down`.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    /// True when the sidecar was asked to keep the tunnel up.
    pub wanted_up: bool,
    pub state: Tunnel,
    pub server: Option<String>,
    pub routes: Option<String>,
    /// Unix seconds the tunnel came up.
    pub since: Option<i64>,
    pub ping_ms: Option<f64>,
    pub ms_ok: Option<bool>,
    pub ms_ms: Option<f64>,
    pub error: Option<String>,
    /// The kill switch setting, and whether its firewall rules are loaded now.
    pub kill_switch: bool,
    pub blocking: bool,
    /// Ranges the app watcher pinned to the tunnel since the sidecar started,
    /// and the last one as "Teams → 4.150.223.96/27".
    pub caught: u64,
    pub last_catch: Option<String>,
    /// Average speed since the tunnel came up, in bits per second, from
    /// WireGuard's byte counters (reading them sends nothing).
    pub avg_down_bps: Option<f64>,
    pub avg_up_bps: Option<f64>,
}

/// A non-empty string field, or none.
fn text(v: &Value, key: &str) -> Option<String> {
    v[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

impl Status {
    pub fn parse(v: &Value) -> Result<Status, String> {
        if !v.is_object() {
            return Err("status is not an object".into());
        }
        let state = match v["state"].as_str() {
            Some("up") => Tunnel::Up,
            Some("down") => Tunnel::Down,
            Some("connecting") => Tunnel::Connecting,
            Some("failed") => Tunnel::Failed,
            other => return Err(format!("unknown state {other:?}")),
        };
        Ok(Status {
            wanted_up: v["wanted"].as_str() == Some("up"),
            state,
            server: text(v, "server"),
            routes: text(v, "routes"),
            since: v["since"].as_i64(),
            ping_ms: v["ping_ms"].as_f64(),
            ms_ok: v["ms_ok"].as_bool(),
            ms_ms: v["ms_ms"].as_f64(),
            error: text(v, "error"),
            kill_switch: v["kill_switch"].as_bool().unwrap_or(false),
            blocking: v["blocking"].as_bool().unwrap_or(false),
            caught: v["caught"].as_u64().unwrap_or(0),
            last_catch: text(v, "last_catch"),
            avg_down_bps: v["avg_down_bps"].as_f64(),
            avg_up_bps: v["avg_up_bps"].as_f64(),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub name: String,
    pub endpoint: String,
}

/// The array under `key`, or why not.
fn list<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    v[key]
        .as_array()
        .ok_or_else(|| format!("no \"{key}\" list"))
}

/// `GET /servers`.
pub fn parse_servers(v: &Value) -> Result<Vec<Server>, String> {
    Ok(list(v, "servers")?
        .iter()
        .filter_map(|s| {
            Some(Server {
                name: text(s, "name")?,
                endpoint: text(s, "endpoint").unwrap_or_default(),
            })
        })
        .collect())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ranked {
    pub name: String,
    pub ping_ms: Option<f64>,
    pub loss: Option<f64>,
}

/// `GET /best`, fastest first.
pub fn parse_best(v: &Value) -> Result<Vec<Ranked>, String> {
    Ok(list(v, "ranked")?
        .iter()
        .filter_map(|r| {
            Some(Ranked {
                name: text(r, "name")?,
                ping_ms: r["ping_ms"].as_f64(),
                loss: r["loss"].as_f64(),
            })
        })
        .collect())
}

/// `POST /import`: the name of the imported server.
pub fn parse_imported(v: &Value) -> Result<String, String> {
    text(v, "name").ok_or_else(|| "no name in the answer".into())
}

// ---------------------------------------------------------------- formats

/// "45s", "12m", "2h 05m", "3d 04h".
pub fn duration(secs: i64) -> String {
    let s = secs.max(0);
    let (d, h, m) = (s / 86_400, s % 86_400 / 3600, s % 3600 / 60);
    if d > 0 {
        format!("{d}d {h:02}h")
    } else if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{s}s")
    }
}

/// "38 ms", rounded to the millisecond.
pub fn ms(v: f64) -> String {
    format!("{} ms", v.round() as i64)
}

/// Bits per second, short: "850 bit/s", "312 kbit/s", "4.2 Mbit/s", "1.1 Gbit/s".
pub fn bps(v: f64) -> String {
    let v = v.max(0.0);
    if v >= 1e9 {
        format!("{:.1} Gbit/s", v / 1e9)
    } else if v >= 1e7 {
        format!("{:.0} Mbit/s", v / 1e6)
    } else if v >= 1e6 {
        format!("{:.1} Mbit/s", v / 1e6)
    } else if v >= 1e3 {
        format!("{:.0} kbit/s", v / 1e3)
    } else {
        format!("{:.0} bit/s", v)
    }
}

/// What the plugin knows of the sidecar.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    /// No answer yet.
    Unknown,
    /// The last request failed, and why.
    Offline(String),
    Online(Status),
}

impl Link {
    fn status(&self) -> Option<&Status> {
        match self {
            Link::Online(s) => Some(s),
            _ => None,
        }
    }

    fn state(&self) -> Option<Tunnel> {
        self.status().map(|s| s.state)
    }
}

/// The tile's status line. `now` is unix seconds.
pub fn status_line(link: &Link, now: i64) -> String {
    let s = match link {
        Link::Unknown => return "Checking…".into(),
        Link::Offline(_) => return OFFLINE.into(),
        Link::Online(s) => s,
    };
    match s.state {
        Tunnel::Up => {
            let mut parts = vec!["Up".to_string()];
            parts.extend(s.server.clone());
            parts.extend(s.routes.clone());
            parts.extend(s.since.map(|t| duration(now - t)));
            parts.join(" · ")
        }
        Tunnel::Down => "Down".into(),
        Tunnel::Connecting => "Connecting…".into(),
        Tunnel::Failed => match &s.error {
            Some(e) => format!("FAILED: {e}"),
            None => "FAILED".into(),
        },
    }
}

/// The switch shows real state: on while the tunnel is up or connecting.
pub fn switch_on(link: &Link) -> bool {
    matches!(link.state(), Some(Tunnel::Up | Tunnel::Connecting))
}

/// The kill switch's toggle shows the setting.
pub fn kill_on(link: &Link) -> bool {
    link.status().is_some_and(|s| s.kill_switch)
}

/// Turn the kill switch setting on or off.
pub fn kill_call(on: bool) -> Call {
    Call {
        method: "PUT",
        path: "/settings",
        body: json!({ "kill_switch": on }).to_string(),
    }
}

/// How a hop or the whole route is doing, as `ui.tone`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tone {
    Ok,
    Warn,
    Error,
    Idle,
}

/// The widget's route: this Mac, the server, Microsoft.
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub server: String,
    /// Mac to server, and server to Microsoft, each with a value to show.
    pub hops: [(Tone, String); 2],
    pub tone: Tone,
    pub note: String,
    pub detail: String,
}

/// Why the tunnel failed, for the route's note. The server's name goes: the
/// route shows it. At most 60 characters; the tile's status has it all.
fn reason(error: Option<&str>, server: &str) -> String {
    let Some(error) = error else {
        return "Failed".into();
    };
    let why = error
        .strip_prefix(server)
        .and_then(|rest| rest.strip_prefix(": "))
        .unwrap_or(error);
    let mut chars = why.chars();
    match chars.next() {
        Some(first) if why != error => clip(&(first.to_uppercase().to_string() + chars.as_str()), 60),
        _ => clip(why, 60),
    }
}

/// "avg ↓ 4.2 ↑ 0.3 Mbit/s": both ways in the unit of the faster one.
pub fn average_short(down: f64, up: f64) -> String {
    let (down, up) = (down.max(0.0), up.max(0.0));
    let (unit, name) = match down.max(up) {
        v if v >= 1e9 => (1e9, "Gbit/s"),
        v if v >= 1e6 => (1e6, "Mbit/s"),
        _ => (1e3, "kbit/s"),
    };
    let short = |v: f64| {
        let v = v / unit;
        if v >= 10.0 { format!("{v:.0}") } else { format!("{v:.1}") }
    };
    format!("avg ↓ {} ↑ {} {name}", short(down), short(up))
}

/// The route for each state of the tunnel. `now` is unix seconds.
pub fn route(link: &Link, now: i64) -> Route {
    let idle = || (Tone::Idle, String::new());
    let blank = |tone, note: &str| Route {
        server: "Server".into(),
        hops: [idle(), idle()],
        tone,
        note: note.into(),
        detail: String::new(),
    };
    let s = match link {
        Link::Unknown => return blank(Tone::Idle, "Checking…"),
        Link::Offline(_) => return blank(Tone::Error, "Sidecar offline"),
        Link::Online(s) => s,
    };
    let server = s.server.clone().unwrap_or("Server".into());
    // The firewall rules are loaded: nothing goes around the tunnel.
    let held = |text: &str| if s.blocking { text.to_string() } else { String::new() };
    let (hops, tone, note, detail) = match s.state {
        Tunnel::Up => {
            let value = |v: Option<f64>| v.map(ms).unwrap_or_default();
            let microsoft = match s.ms_ok {
                Some(true) => (Tone::Ok, value(s.ms_ms)),
                Some(false) => (Tone::Error, String::new()),
                None => idle(),
            };
            let (tone, note) = match (s.ms_ok, s.since) {
                (Some(false), _) => (Tone::Warn, "Microsoft not answering".into()),
                (_, Some(t)) => (Tone::Ok, format!("Connected {}", duration(now - t))),
                (_, None) => (Tone::Ok, "Connected".into()),
            };
            let average = match (s.avg_down_bps, s.avg_up_bps) {
                (Some(d), Some(u)) => average_short(d, u),
                _ => String::new(),
            };
            ([(Tone::Ok, value(s.ping_ms)), microsoft], tone, note, average)
        }
        Tunnel::Connecting => (
            [(Tone::Warn, String::new()), idle()],
            Tone::Warn,
            "Connecting…".into(),
            held("Traffic held"),
        ),
        Tunnel::Down => ([idle(), idle()], Tone::Idle, "Off".into(), "Traffic goes direct".into()),
        Tunnel::Failed => (
            [(Tone::Error, String::new()), idle()],
            Tone::Error,
            reason(s.error.as_deref(), &server),
            held("Traffic blocked"),
        ),
    };
    Route { server, hops, tone, note, detail }
}

/// The rows under the route, in the app's drawer: Average, Kill switch, Pinned.
pub fn widget_rows(link: &Link) -> Vec<(String, String)> {
    let s = link.status();
    let average = match s.map(|s| (s.avg_down_bps, s.avg_up_bps)) {
        Some((Some(d), Some(u))) => format!("↓ {} ↑ {}", bps(d), bps(u)),
        _ => DASH.into(),
    };
    let kill = match s.map(|s| (s.kill_switch, s.blocking)) {
        Some((_, true)) => "blocking",
        Some((true, false)) => "on (idle)",
        Some((false, false)) => "off",
        None => DASH,
    };
    vec![
        ("Average".into(), average),
        ("Kill switch".into(), kill.into()),
        (
            "Pinned".into(),
            s.map(|s| s.caught.to_string()).unwrap_or(DASH.into()),
        ),
    ]
}

/// "1. US-NY-837 120 ms · 2. … · 3. …".
pub fn top3(ranked: &[Ranked]) -> String {
    if ranked.is_empty() {
        return "No server answered".into();
    }
    ranked
        .iter()
        .take(3)
        .enumerate()
        .map(|(i, r)| {
            let ping = r.ping_ms.map(ms).unwrap_or(DASH.into());
            format!("{}. {} {ping}", i + 1, r.name)
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The pick list entries, the current server marked.
pub fn server_choices(servers: &[Server], current: Option<&str>) -> Vec<String> {
    servers
        .iter()
        .map(|s| {
            if Some(s.name.as_str()) == current {
                format!("{} (current)", s.name)
            } else {
                s.name.clone()
            }
        })
        .collect()
}

/// The entry picked in a choice list, if any.
pub fn picked<T>(items: &[T], index: Option<u32>) -> Option<&T> {
    items.get(index? as usize)
}

/// "what: why", for a toast and the log.
pub fn report_line(what: &str, why: &str) -> String {
    format!("{what}: {why}")
}

// ---------------------------------------------------------------- requests

/// A request to the sidecar: method, path and JSON body (empty for none).
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    pub method: &'static str,
    pub path: &'static str,
    pub body: String,
}

fn get(path: &'static str) -> Call {
    Call {
        method: "GET",
        path,
        body: String::new(),
    }
}

pub fn status_call() -> Call {
    get("/status")
}

/// Switch on or off.
pub fn switch_call(on: bool) -> Call {
    Call {
        method: "POST",
        path: if on { "/up" } else { "/down" },
        body: "{}".into(),
    }
}

pub fn servers_call() -> Call {
    get("/servers")
}

pub fn best_call() -> Call {
    get("/best")
}

/// Picking a server: switch to it now if the tunnel is up or connecting,
/// else save it for the next time.
pub fn pick_call(link: &Link, name: &str) -> Call {
    let body = json!({ "server": name }).to_string();
    if switch_on(link) {
        Call {
            method: "POST",
            path: "/up",
            body,
        }
    } else {
        Call {
            method: "PUT",
            path: "/settings",
            body,
        }
    }
}

/// What to say once `pick_call` succeeded.
pub fn picked_text(call: &Call, name: &str) -> String {
    if call.path == "/up" {
        format!("Switching to {name}")
    } else {
        format!("Next server: {name}")
    }
}

/// `POST /import` for the path typed in the review panel, or why not.
pub fn import_call(typed: &str) -> Result<Call, String> {
    let mut path = typed.trim();
    for q in ['\'', '"'] {
        if path.len() >= 2 && path.starts_with(q) && path.ends_with(q) {
            path = &path[1..path.len() - 1];
        }
    }
    if path.is_empty() {
        return Err("No path given".into());
    }
    if !path.starts_with('/') {
        return Err("Give the full path, starting with /".into());
    }
    Ok(Call {
        method: "POST",
        path: "/import",
        body: json!({ "path": path }).to_string(),
    })
}

// ---------------------------------------------------------------- watch

/// What the adapter should do after a status change.
#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    Toast(String),
    Info(String),
    Warn(String),
}

/// Remembers the last link to report transitions once: the sidecar going
/// offline or coming back, the tunnel failing and recovering.
#[derive(Clone, Debug)]
pub struct Watch {
    pub link: Link,
    /// The tunnel failed and has not been up since.
    failed: bool,
}

impl Default for Watch {
    fn default() -> Self {
        Self {
            link: Link::Unknown,
            failed: false,
        }
    }
}

fn state_word(t: Tunnel) -> &'static str {
    match t {
        Tunnel::Up => "up",
        Tunnel::Down => "down",
        Tunnel::Connecting => "connecting",
        Tunnel::Failed => "failed",
    }
}

impl Watch {
    /// Takes the new link and returns what to report.
    pub fn update(&mut self, next: Link) -> Vec<Notice> {
        let mut out = Vec::new();
        let was_online = matches!(self.link, Link::Online(_));
        match &next {
            Link::Unknown => {}
            Link::Offline(why) => {
                if !matches!(self.link, Link::Offline(_)) {
                    out.push(Notice::Warn(format!("{OFFLINE}: {why}")));
                }
            }
            Link::Online(s) => {
                // The last state the plugin saw, across offline spells.
                let before = self.link.state();
                if let Some(prev) = self.link.status().map(|p| p.caught) {
                    if s.caught > prev {
                        let what = s.last_catch.as_deref().unwrap_or("a new range");
                        out.push(Notice::Info(format!("app watcher pinned {what}")));
                        out.push(Notice::Toast(format!("Pinned to tunnel: {what}")));
                    }
                }
                if !was_online {
                    out.push(Notice::Info(format!(
                        "sidecar answering, tunnel {}",
                        state_word(s.state)
                    )));
                }
                match s.state {
                    Tunnel::Failed if !self.failed => {
                        self.failed = true;
                        let why = s.error.as_deref().unwrap_or("no reason given");
                        out.push(Notice::Warn(format!("tunnel failed: {why}")));
                        out.push(Notice::Toast(FAILED_TOAST.into()));
                    }
                    Tunnel::Failed => {}
                    Tunnel::Up if self.failed => {
                        self.failed = false;
                        if was_online && before != Some(Tunnel::Up) {
                            out.push(Notice::Info("tunnel up".into()));
                        }
                        let text = match &s.server {
                            Some(name) => format!("Tunnel back up · {name}"),
                            None => "Tunnel back up".into(),
                        };
                        out.push(Notice::Toast(text));
                    }
                    state => {
                        if !s.wanted_up {
                            // Switched off on purpose: no recovery to report.
                            self.failed = false;
                        }
                        if was_online && before != Some(state) {
                            out.push(Notice::Info(format!("tunnel {}", state_word(state))));
                        }
                    }
                }
            }
        }
        self.link = next;
        out
    }
}

/// The tile, as data the adapter compares before drawing again.
#[derive(Clone, Debug, PartialEq)]
pub struct TileView {
    pub status: String,
    pub on: bool,
    pub kill: bool,
}

pub fn tile_view(link: &Link, now: i64) -> TileView {
    TileView {
        status: status_line(link, now),
        on: switch_on(link),
        kill: kill_on(link),
    }
}

// ---------------------------------------------------------------- tests

#[cfg(test)]
mod tests {
    use super::*;

    fn status(v: Value) -> Status {
        Status::parse(&v).unwrap()
    }

    fn up() -> Status {
        status(json!({
            "wanted": "up", "state": "up", "server": "US-MA-215",
            "routes": "microsoft", "since": 1_765_370_000, "ping_ms": 38.2,
            "ms_ok": true, "ms_ms": 210.5, "error": null
        }))
    }

    fn with_state(state: &str, error: Option<&str>) -> Link {
        Link::Online(status(json!({
            "wanted": "up", "state": state, "server": "US-MA-215",
            "routes": "microsoft", "since": null, "ping_ms": null,
            "ms_ok": null, "ms_ms": null, "error": error
        })))
    }

    // settings

    #[test]
    fn settings_default() {
        let s = Settings::from_json("{}");
        assert_eq!(s.url, "http://127.0.0.1:8810");
        assert_eq!(s.poll_ms, 500);
        assert_eq!(s.timeout_ms, 5000);
        assert_eq!(Settings::from_json("not json"), Settings::default());
    }

    #[test]
    fn settings_override_and_clamp() {
        let s = Settings::from_json(
            r#"{"url":"http://127.0.0.1:9000/","poll_ms":2000,"timeout_ms":1}"#,
        );
        assert_eq!(s.url, "http://127.0.0.1:9000", "trailing slash dropped");
        assert_eq!(s.poll_ms, 2000);
        assert_eq!(s.timeout_ms, 100);
        assert_eq!(Settings::from_json(r#"{"poll_ms":1}"#).poll_ms, 100);
        assert_eq!(Settings::from_json(r#"{"poll_ms":"x"}"#).poll_ms, 500);
    }

    // answers

    #[test]
    fn json_of_ok_and_errors() {
        assert_eq!(json_of(200, br#"{"a":1}"#).unwrap()["a"], 1);
        assert_eq!(
            json_of(409, b"no such server\n").unwrap_err(),
            "no such server"
        );
        assert_eq!(json_of(500, b"").unwrap_err(), "HTTP 500");
        assert!(json_of(200, b"<html>").unwrap_err().starts_with("bad JSON"));
    }

    #[test]
    fn status_parses_full() {
        let s = up();
        assert!(s.wanted_up);
        assert_eq!(s.state, Tunnel::Up);
        assert_eq!(s.server.as_deref(), Some("US-MA-215"));
        assert_eq!(s.routes.as_deref(), Some("microsoft"));
        assert_eq!(s.since, Some(1_765_370_000));
        assert_eq!(s.ping_ms, Some(38.2));
        assert_eq!(s.ms_ok, Some(true));
        assert_eq!(s.ms_ms, Some(210.5));
        assert_eq!(s.error, None);
    }

    #[test]
    fn status_parses_nulls_and_states() {
        let s = status(json!({"wanted":"down","state":"down","server":null}));
        assert!(!s.wanted_up);
        assert_eq!(s.state, Tunnel::Down);
        assert_eq!(s.server, None);
        assert_eq!(s.since, None);
        assert_eq!(s.ms_ok, None);
        assert_eq!(
            status(json!({"state":"connecting"})).state,
            Tunnel::Connecting
        );
        let f = status(json!({"state":"failed","error":"handshake timeout"}));
        assert_eq!(f.state, Tunnel::Failed);
        assert_eq!(f.error.as_deref(), Some("handshake timeout"));
        assert_eq!(status(json!({"state":"up","server":""})).server, None);
    }

    #[test]
    fn status_rejects_unknown_state() {
        assert!(Status::parse(&json!({"state":"sideways"})).is_err());
        assert!(Status::parse(&json!([])).is_err());
    }

    #[test]
    fn servers_parse() {
        let v = json!({"servers":[
            {"name":"US-MA-215","endpoint":"62.93.176.131"},
            {"name":"US-NY-837"},
            {"endpoint":"no name, skipped"}
        ]});
        assert_eq!(
            parse_servers(&v).unwrap(),
            vec![
                Server {
                    name: "US-MA-215".into(),
                    endpoint: "62.93.176.131".into()
                },
                Server {
                    name: "US-NY-837".into(),
                    endpoint: String::new()
                },
            ]
        );
        assert!(parse_servers(&json!({})).is_err());
    }

    #[test]
    fn best_parses() {
        let v = json!({"ranked":[
            {"name":"US-NY-837","ping_ms":120.1,"loss":0.0},
            {"name":"US-MA-215","ping_ms":null,"loss":1.0}
        ]});
        let r = parse_best(&v).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(
            r[0],
            Ranked {
                name: "US-NY-837".into(),
                ping_ms: Some(120.1),
                loss: Some(0.0)
            }
        );
        assert_eq!(r[1].ping_ms, None);
        assert!(parse_best(&json!({"servers":[]})).is_err());
    }

    #[test]
    fn imported_parses() {
        assert_eq!(
            parse_imported(&json!({"name":"US-XX-1"})).unwrap(),
            "US-XX-1"
        );
        assert!(parse_imported(&json!({})).is_err());
    }

    // formats

    #[test]
    fn durations() {
        assert_eq!(duration(-5), "0s");
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(45), "45s");
        assert_eq!(duration(60), "1m");
        assert_eq!(duration(12 * 60 + 59), "12m");
        assert_eq!(duration(3600), "1h 00m");
        assert_eq!(duration(2 * 3600 + 5 * 60 + 30), "2h 05m");
        assert_eq!(duration(86_400 * 3 + 4 * 3600 + 59), "3d 04h");
    }

    #[test]
    fn ms_rounds() {
        assert_eq!(ms(38.2), "38 ms");
        assert_eq!(ms(38.5), "39 ms");
        assert_eq!(ms(0.4), "0 ms");
        assert_eq!(ms(210.5), "211 ms");
    }

    #[test]
    fn status_lines() {
        let since = 1_765_370_000;
        let now = since + 2 * 3600 + 5 * 60;
        assert_eq!(
            status_line(&Link::Online(up()), now),
            "Up · US-MA-215 · microsoft · 2h 05m"
        );
        let mut bare = up();
        bare.routes = None;
        bare.since = None;
        assert_eq!(status_line(&Link::Online(bare), now), "Up · US-MA-215");
        assert_eq!(status_line(&with_state("down", None), now), "Down");
        assert_eq!(
            status_line(&with_state("connecting", None), now),
            "Connecting…"
        );
        assert_eq!(
            status_line(&with_state("failed", Some("Microsoft unreachable")), now),
            "FAILED: Microsoft unreachable"
        );
        assert_eq!(status_line(&with_state("failed", None), now), "FAILED");
        assert_eq!(
            status_line(&Link::Offline("unavailable".into()), now),
            OFFLINE
        );
        assert_eq!(status_line(&Link::Unknown, now), "Checking…");
    }

    #[test]
    fn switch_follows_state() {
        assert!(switch_on(&Link::Online(up())));
        assert!(switch_on(&with_state("connecting", None)));
        assert!(!switch_on(&with_state("down", None)));
        assert!(!switch_on(&with_state("failed", None)));
        assert!(!switch_on(&Link::Offline("x".into())));
        assert!(!switch_on(&Link::Unknown));
    }

    fn rows(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn widget_rows_up() {
        assert_eq!(
            widget_rows(&Link::Online(up())),
            rows(&[("Average", "—"), ("Kill switch", "off"), ("Pinned", "0")])
        );
        assert_eq!(
            widget_rows(&Link::Offline("x".into())),
            rows(&[("Average", "—"), ("Kill switch", "—"), ("Pinned", "—")])
        );
    }

    #[test]
    fn route_up() {
        let mut s = up();
        s.since = Some(1_000);
        let r = route(&Link::Online(s.clone()), 1_000 + 7_500);
        assert_eq!(r.server, "US-MA-215");
        assert_eq!(r.hops, [(Tone::Ok, "38 ms".into()), (Tone::Ok, "211 ms".into())]);
        assert_eq!((r.tone, r.note.as_str(), r.detail.as_str()), (Tone::Ok, "Connected 2h 05m", ""));
        s.avg_down_bps = Some(4_230_000.0);
        s.avg_up_bps = Some(312_400.0);
        assert_eq!(route(&Link::Online(s.clone()), 0).detail, "avg ↓ 4.2 ↑ 0.3 Mbit/s");
        // Not measured yet: the lines stay, without a number.
        s.ping_ms = None;
        s.ms_ok = None;
        let r = route(&Link::Online(s.clone()), 0);
        assert_eq!(r.hops, [(Tone::Ok, String::new()), (Tone::Idle, String::new())]);
        s.ms_ok = Some(true);
        s.ms_ms = None;
        assert_eq!(route(&Link::Online(s.clone()), 0).hops[1], (Tone::Ok, String::new()));
        // The tunnel is up and Microsoft is not: the second line breaks.
        s.ms_ok = Some(false);
        let r = route(&Link::Online(s), 0);
        assert_eq!(r.hops[1].0, Tone::Error);
        assert_eq!((r.tone, r.note.as_str()), (Tone::Warn, "Microsoft not answering"));
    }

    #[test]
    fn route_other_states() {
        let seen = |link: &Link| {
            let r = route(link, 0);
            (r.hops[0].0, r.hops[1].0, r.tone, r.note, r.detail)
        };
        let mut s = up();
        s.state = Tunnel::Connecting;
        assert_eq!(
            seen(&Link::Online(s.clone())),
            (Tone::Warn, Tone::Idle, Tone::Warn, "Connecting…".into(), String::new())
        );
        s.blocking = true;
        assert_eq!(seen(&Link::Online(s.clone())).4, "Traffic held");
        s.state = Tunnel::Failed;
        s.error = Some("US-MA-215: no answer from 10.2.0.1 through the tunnel".into());
        assert_eq!(
            seen(&Link::Online(s.clone())),
            (
                Tone::Error,
                Tone::Idle,
                Tone::Error,
                "No answer from 10.2.0.1 through the tunnel".into(),
                "Traffic blocked".into()
            )
        );
        s.blocking = false;
        s.state = Tunnel::Down;
        assert_eq!(
            seen(&Link::Online(s)),
            (Tone::Idle, Tone::Idle, Tone::Idle, "Off".into(), "Traffic goes direct".into())
        );
        assert_eq!(seen(&Link::Unknown).3, "Checking…");
        let r = route(&Link::Offline("x".into()), 0);
        assert_eq!((r.server.as_str(), r.tone, r.note.as_str()), ("Server", Tone::Error, "Sidecar offline"));
    }

    #[test]
    fn reasons() {
        assert_eq!(reason(None, "A"), "Failed");
        assert_eq!(reason(Some("A: é"), "A"), "É");
        assert_eq!(reason(Some("A and B do not answer"), "A"), "A and B do not answer");
        assert_eq!(reason(Some(&"x".repeat(500)), "A").chars().count(), 61);
    }

    #[test]
    fn average_short_shares_a_unit() {
        assert_eq!(average_short(48_700_000.0, 1_200_000.0), "avg ↓ 49 ↑ 1.2 Mbit/s");
        assert_eq!(average_short(0.0, 312_400.0), "avg ↓ 0.0 ↑ 312 kbit/s");
        assert_eq!(average_short(1_100_000_000.0, 0.0), "avg ↓ 1.1 ↑ 0.0 Gbit/s");
    }

    #[test]
    fn widget_rows_average() {
        let mut s = up();
        s.avg_down_bps = Some(4_230_000.0);
        s.avg_up_bps = Some(312_400.0);
        assert_eq!(widget_rows(&Link::Online(s))[0], ("Average".into(), "↓ 4.2 Mbit/s ↑ 312 kbit/s".into()));
        let s = status(json!({"state": "up", "avg_down_bps": 1200, "avg_up_bps": 80}));
        assert_eq!((s.avg_down_bps, s.avg_up_bps), (Some(1200.0), Some(80.0)));
    }

    #[test]
    fn bps_units() {
        assert_eq!(bps(850.0), "850 bit/s");
        assert_eq!(bps(312_400.0), "312 kbit/s");
        assert_eq!(bps(4_230_000.0), "4.2 Mbit/s");
        assert_eq!(bps(48_700_000.0), "49 Mbit/s");
        assert_eq!(bps(1_100_000_000.0), "1.1 Gbit/s");
    }

    #[test]
    fn pinned_toasts_only_on_new_catches() {
        let mut w = Watch::default();
        let mut s = up();
        s.caught = 2;
        let n = w.update(Link::Online(s.clone()));
        assert!(!n.iter().any(|x| matches!(x, Notice::Toast(_)))); // first sight: no toast
        s.caught = 3;
        s.last_catch = Some("Teams → 4.150.223.96/27".into());
        let n = w.update(Link::Online(s.clone()));
        assert!(n.contains(&Notice::Toast("Pinned to tunnel: Teams → 4.150.223.96/27".into())));
        assert!(w.update(Link::Online(s.clone())).is_empty());
        assert_eq!(widget_rows(&Link::Online(s))[2].1, "3");
    }

    #[test]
    fn kill_switch_states() {
        let mut s = up();
        assert!(!kill_on(&Link::Online(s.clone())));
        s.kill_switch = true;
        assert!(kill_on(&Link::Online(s.clone())));
        assert_eq!(widget_rows(&Link::Online(s.clone()))[1].1, "on (idle)");
        s.blocking = true;
        assert_eq!(widget_rows(&Link::Online(s.clone()))[1].1, "blocking");
        let parsed = status(json!({"state": "up", "kill_switch": true, "blocking": true}));
        assert!(parsed.kill_switch && parsed.blocking);
        assert!(!kill_on(&Link::Offline("x".into())));
        assert_eq!(
            kill_call(false),
            Call { method: "PUT", path: "/settings", body: r#"{"kill_switch":false}"#.into() }
        );
    }

    #[test]
    fn top3_text() {
        let r = |n: &str, p: Option<f64>| Ranked {
            name: n.into(),
            ping_ms: p,
            loss: Some(0.0),
        };
        let list = vec![
            r("US-NY-837", Some(120.1)),
            r("US-MA-215", Some(130.6)),
            r("US-CA-1", None),
            r("US-TX-9", Some(300.0)),
        ];
        assert_eq!(
            top3(&list),
            "1. US-NY-837 120 ms · 2. US-MA-215 131 ms · 3. US-CA-1 —"
        );
        assert_eq!(top3(&list[..1]), "1. US-NY-837 120 ms");
        assert_eq!(top3(&[]), "No server answered");
    }

    #[test]
    fn choices_mark_current() {
        let s = |n: &str| Server {
            name: n.into(),
            endpoint: "1.2.3.4".into(),
        };
        assert_eq!(
            server_choices(&[s("A"), s("B")], Some("B")),
            vec!["A".to_string(), "B (current)".to_string()]
        );
        assert_eq!(server_choices(&[s("A")], None), vec!["A".to_string()]);
    }

    #[test]
    fn picked_by_index() {
        let items = ["a", "b"];
        assert_eq!(picked(&items, Some(1)), Some(&"b"));
        assert_eq!(picked(&items, Some(2)), None);
        assert_eq!(picked(&items, None), None);
    }

    // requests

    #[test]
    fn calls() {
        assert_eq!(
            status_call(),
            Call {
                method: "GET",
                path: "/status",
                body: String::new()
            }
        );
        assert_eq!(
            switch_call(true),
            Call {
                method: "POST",
                path: "/up",
                body: "{}".into()
            }
        );
        assert_eq!(
            switch_call(false),
            Call {
                method: "POST",
                path: "/down",
                body: "{}".into()
            }
        );
        assert_eq!(servers_call().path, "/servers");
        assert_eq!(
            best_call(),
            Call {
                method: "GET",
                path: "/best",
                body: String::new()
            }
        );
    }

    #[test]
    fn pick_switches_when_up_saves_when_down() {
        let c = pick_call(&Link::Online(up()), "US-NY-837");
        assert_eq!((c.method, c.path), ("POST", "/up"));
        assert_eq!(
            serde_json::from_str::<Value>(&c.body).unwrap(),
            json!({"server":"US-NY-837"})
        );
        assert_eq!(picked_text(&c, "US-NY-837"), "Switching to US-NY-837");

        let c = pick_call(&with_state("connecting", None), "X");
        assert_eq!(c.path, "/up");

        for link in [
            with_state("down", None),
            with_state("failed", None),
            Link::Offline("x".into()),
        ] {
            let c = pick_call(&link, "US-NY-837");
            assert_eq!((c.method, c.path), ("PUT", "/settings"));
            assert_eq!(
                serde_json::from_str::<Value>(&c.body).unwrap(),
                json!({"server":"US-NY-837"})
            );
            assert_eq!(picked_text(&c, "US-NY-837"), "Next server: US-NY-837");
        }
    }

    #[test]
    fn import_paths() {
        let c = import_call("  /Users/me/wg/us.conf \n").unwrap();
        assert_eq!((c.method, c.path), ("POST", "/import"));
        assert_eq!(
            serde_json::from_str::<Value>(&c.body).unwrap(),
            json!({"path":"/Users/me/wg/us.conf"})
        );
        // Finder's "Copy as Pathname" and drag and drop may add quotes.
        let c = import_call("'/tmp/a \"b\".conf'").unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&c.body).unwrap(),
            json!({"path":"/tmp/a \"b\".conf"})
        );
        assert_eq!(import_call("   ").unwrap_err(), "No path given");
        assert_eq!(
            import_call("~/a.conf").unwrap_err(),
            "Give the full path, starting with /"
        );
    }

    // watch

    #[test]
    fn offline_logged_once_and_back() {
        let mut w = Watch::default();
        let n = w.update(Link::Offline("unavailable".into()));
        assert_eq!(n, vec![Notice::Warn("sidecar offline: unavailable".into())]);
        assert!(w.update(Link::Offline("timeout".into())).is_empty());
        let n = w.update(with_state("down", None));
        assert_eq!(
            n,
            vec![Notice::Info("sidecar answering, tunnel down".into())]
        );
        assert!(w.update(with_state("down", None)).is_empty());
    }

    #[test]
    fn first_answer_logged() {
        let mut w = Watch::default();
        assert_eq!(
            w.update(Link::Online(up())),
            vec![Notice::Info("sidecar answering, tunnel up".into())]
        );
    }

    #[test]
    fn state_changes_logged() {
        let mut w = Watch::default();
        w.update(with_state("down", None));
        assert_eq!(
            w.update(with_state("connecting", None)),
            vec![Notice::Info("tunnel connecting".into())]
        );
    }

    #[test]
    fn failed_toasts_once_then_recovery_once() {
        let mut w = Watch::default();
        w.update(Link::Online(up()));
        let n = w.update(with_state("failed", Some("ms down")));
        assert!(n.contains(&Notice::Toast(FAILED_TOAST.into())));
        assert!(n.contains(&Notice::Warn("tunnel failed: ms down".into())));
        assert!(w.update(with_state("failed", Some("ms down"))).is_empty());
        // Offline in between doesn't toast again.
        w.update(Link::Offline("x".into()));
        let n = w.update(with_state("failed", Some("ms down")));
        assert!(!n.contains(&Notice::Toast(FAILED_TOAST.into())));
        w.update(with_state("connecting", None));
        let n = w.update(Link::Online(up()));
        assert!(n.contains(&Notice::Toast("Tunnel back up · US-MA-215".into())));
        // Up again later: no second recovery toast.
        w.update(with_state("down", None));
        let n = w.update(Link::Online(up()));
        assert!(!n.iter().any(|x| matches!(x, Notice::Toast(_))));
    }

    #[test]
    fn switched_off_after_failure_forgets_it() {
        let mut w = Watch::default();
        w.update(with_state("failed", None));
        let mut off = up();
        off.wanted_up = false;
        off.state = Tunnel::Down;
        w.update(Link::Online(off));
        let n = w.update(Link::Online(up()));
        assert!(!n.iter().any(|x| matches!(x, Notice::Toast(_))));
    }

    #[test]
    fn first_answer_failed_toasts() {
        let mut w = Watch::default();
        let n = w.update(with_state("failed", None));
        assert!(n.contains(&Notice::Toast(FAILED_TOAST.into())));
    }

    #[test]
    fn tile_view_compares() {
        let a = tile_view(&Link::Online(up()), 1_765_370_000 + 60);
        let b = tile_view(&Link::Online(up()), 1_765_370_000 + 61);
        assert_eq!(a, b, "same minute, same tile");
        assert!(a.on);
        assert_ne!(a, tile_view(&Link::Online(up()), 1_765_370_000 + 3600));
    }
}
