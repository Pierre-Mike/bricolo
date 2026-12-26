//! wireguard: the hub tile and widget for the WireGuard sidecar on
//! 127.0.0.1:8810. The tile switches the tunnel on and off, picks a server,
//! ranks the servers by ping and imports a .conf. The widget
//! draws the route from this Mac through the server to Microsoft, and where
//! it breaks.
//!
//! `domain.rs` holds the logic as plain functions, tested with
//! `cargo test`. This file is the adapter: it calls the capabilities and
//! passes their results to the domain.
//!
//! Build:   cargo build --target wasm32-wasip2 --release
//! Check:   bricolo check .
//! Install: bricolo install . -y

// The generated `event` bindings take more than seven arguments.
#![allow(clippy::too_many_arguments)]

mod domain;

use std::sync::{Mutex, MutexGuard, OnceLock};

wit_bindgen::generate!({
    path: "wit",
    world: "bricolo:stdlib/plugin",
});

use bricolo::stdlib::log::{self, Level};
use bricolo::stdlib::types::{CallError, UiEvent};
use bricolo::stdlib::{http, timer, ui};
use domain::{Call, Link, Notice, Route, TileView, Tone, Watch};
use serde_json::Value;

/// The widget's route, and the rows under it.
type WidgetView = (Route, Vec<(String, String)>);

static SETTINGS: OnceLock<domain::Settings> = OnceLock::new();

#[derive(Default)]
struct State {
    watch: Watch,
    /// What was drawn last, so unchanged content is not sent again.
    tile: Option<TileView>,
    widget: Option<WidgetView>,
    /// A request to the sidecar is running.
    in_flight: bool,
    /// The pending `/status` poll.
    poll_timer: Option<u64>,
    /// The server pick list on screen and the names behind its entries.
    server_panel: Option<String>,
    server_names: Vec<String>,
    /// The review panel asking for a .conf path.
    import_panel: Option<String>,
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();

fn state() -> MutexGuard<'static, State> {
    STATE
        .get_or_init(|| Mutex::new(State::default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn settings() -> &'static domain::Settings {
    SETTINGS.get_or_init(domain::Settings::default)
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn error_name(e: &CallError) -> String {
    match e {
        CallError::Unavailable => "unavailable".into(),
        CallError::Timeout => "timed out".into(),
        CallError::Denied => "denied".into(),
        CallError::Failed(msg) => msg.clone(),
    }
}

/// The sidecar's JSON answer, or why not. Marks the request in flight.
async fn send(call: &Call) -> Result<Value, String> {
    let s = settings();
    let headers = if call.body.is_empty() {
        vec![]
    } else {
        vec![("content-type".into(), "application/json".into())]
    };
    let request = http::Request {
        method: call.method.into(),
        url: format!("{}{}", s.url, call.path),
        headers,
        body: call.body.clone().into_bytes(),
        timeout_ms: Some(s.timeout_ms),
    };
    state().in_flight = true;
    let answer = http::send(request).await;
    state().in_flight = false;
    match answer {
        Ok(r) => domain::json_of(r.status, &r.body),
        Err(e) => Err(format!("{}: {}", domain::OFFLINE, error_name(&e))),
    }
}

fn toast(text: String) {
    let _ = ui::show_panel(&ui::Panel {
        kind: ui::PanelKind::Toast,
        title: domain::TITLE.into(),
        text,
        choices: Vec::new(),
        timeout_ms: None,
    });
}

/// Logs "what: why" as a warning and shows it in a toast.
fn report(what: &str, why: &str) {
    let line = domain::report_line(what, why);
    log::write(Level::Warn, &line);
    toast(line);
}

/// Takes a new view of the sidecar, reports transitions and redraws.
fn apply(link: Link) {
    let notices = state().watch.update(link);
    for n in notices {
        match n {
            Notice::Toast(text) => toast(text),
            Notice::Info(line) => log::write(Level::Info, &line),
            Notice::Warn(line) => log::write(Level::Warn, &line),
        }
    }
    draw(false);
}

/// Applies a status JSON answer from `/status`, `/up` or `/down`.
fn apply_status(answer: &Value) {
    match domain::Status::parse(answer) {
        Ok(s) => apply(Link::Online(s)),
        Err(why) => apply(Link::Offline(why)),
    }
}

fn ui_tone(tone: Tone) -> ui::Tone {
    match tone {
        Tone::Ok => ui::Tone::Ok,
        Tone::Warn => ui::Tone::Warn,
        Tone::Error => ui::Tone::Error,
        Tone::Idle => ui::Tone::Idle,
    }
}

fn ui_route(r: &Route) -> ui::Route {
    let stop = |icon, label: &str| ui::RouteStop {
        icon,
        label: label.into(),
    };
    ui::Route {
        stops: vec![
            stop(ui::RouteIcon::Computer, "Mac"),
            stop(ui::RouteIcon::Shield, &r.server),
            stop(ui::RouteIcon::Cloud, "Microsoft"),
        ],
        hops: r
            .hops
            .iter()
            .map(|(tone, value)| ui::RouteHop {
                tone: ui_tone(*tone),
                value: value.clone(),
            })
            .collect(),
        tone: ui_tone(r.tone),
        note: r.note.clone(),
        detail: r.detail.clone(),
        switch_id: Some(domain::TUNNEL.into()),
    }
}

/// Sends the tile and the widget when they changed, or the tile always with
/// `force` (after a switch click, so the switch snaps back to real state).
fn draw(force: bool) {
    let (tile, widget) = {
        let st = state();
        let link = &st.watch.link;
        let tile = domain::tile_view(link, now());
        let widget = (domain::route(link, now()), domain::widget_rows(link));
        let tile = (force || st.tile.as_ref() != Some(&tile)).then_some(tile);
        let widget = (st.widget.as_ref() != Some(&widget)).then_some(widget);
        (tile, widget)
    };
    if let Some(view) = tile {
        let drawn = ui::set_tile(&ui::Tile {
            title: domain::TITLE.into(),
            status_text: view.status.clone(),
            switches: vec![
                ui::Switch {
                    id: domain::TUNNEL.into(),
                    label: "Tunnel".into(),
                    on: view.on,
                },
                ui::Switch {
                    id: domain::KILL.into(),
                    label: "Kill switch".into(),
                    on: view.kill,
                },
            ],
            buttons: [
                (domain::SERVER, "Server…"),
                (domain::BEST, "Best now"),
                (domain::IMPORT, "Import…"),
            ]
            .into_iter()
            .map(|(id, label)| ui::Button {
                id: id.into(),
                label: label.into(),
            })
            .collect(),
        });
        match drawn {
            Ok(()) => state().tile = Some(view),
            Err(e) => log::write(
                Level::Warn,
                &format!("cannot set the tile: {}", error_name(&e)),
            ),
        }
    }
    if let Some((route, rows)) = widget {
        let drawn = ui::set_route_widget(&ui::RouteWidget {
            title: domain::TITLE.into(),
            route: ui_route(&route),
            rows: rows
                .iter()
                .map(|(label, value)| ui::WidgetRow {
                    label: label.clone(),
                    value: value.clone(),
                })
                .collect(),
        });
        match drawn {
            Ok(()) => state().widget = Some((route, rows)),
            Err(e) => log::write(
                Level::Warn,
                &format!("cannot set the widget: {}", error_name(&e)),
            ),
        }
    }
}

/// One `GET /status`, skipped while another request runs.
async fn poll() {
    if state().in_flight {
        return;
    }
    match send(&domain::status_call()).await {
        Ok(v) => apply_status(&v),
        Err(why) => apply(Link::Offline(why)),
    }
}

/// The next poll. A one-shot timer set after each poll, so polls never pile
/// up behind a slow request.
fn schedule() {
    let id = timer::after(settings().poll_ms);
    state().poll_timer = Some(id);
}

async fn switch(on: bool) {
    match send(&domain::switch_call(on)).await {
        Ok(v) => apply_status(&v),
        Err(why) => report(
            if on {
                "Could not turn the tunnel on"
            } else {
                "Could not turn the tunnel off"
            },
            &why,
        ),
    }
    // The hub flipped the switch on click; show the real state again.
    draw(true);
}

async fn kill_switch(on: bool) {
    match send(&domain::kill_call(on)).await {
        Ok(_) => poll().await,
        Err(why) => report(
            if on {
                "Could not turn the kill switch on"
            } else {
                "Could not turn the kill switch off"
            },
            &why,
        ),
    }
    draw(true);
}

async fn pick_list() {
    let servers = match send(&domain::servers_call()).await {
        Ok(v) => domain::parse_servers(&v),
        Err(why) => Err(why),
    };
    let servers = match servers {
        Ok(s) if s.is_empty() => {
            toast("No servers yet: import a .conf first".into());
            return;
        }
        Ok(s) => s,
        Err(why) => return report("Could not list the servers", &why),
    };
    let current = match &state().watch.link {
        Link::Online(s) => s.server.clone(),
        _ => None,
    };
    let panel = ui::show_panel(&ui::Panel {
        kind: ui::PanelKind::ChoiceList,
        title: "WireGuard server".into(),
        text: String::new(),
        choices: domain::server_choices(&servers, current.as_deref()),
        timeout_ms: None,
    });
    match panel {
        Ok(id) => {
            let mut st = state();
            st.server_panel = Some(id);
            st.server_names = servers.into_iter().map(|s| s.name).collect();
        }
        Err(e) => report("Could not show the servers", &error_name(&e)),
    }
}

async fn on_pick(panel: String, index: Option<u32>) {
    let (name, link) = {
        let mut st = state();
        if st.server_panel.as_deref() != Some(panel.as_str()) {
            return;
        }
        st.server_panel = None;
        let names = std::mem::take(&mut st.server_names);
        let Some(name) = domain::picked(&names, index).cloned() else {
            return;
        };
        (name, st.watch.link.clone())
    };
    let call = domain::pick_call(&link, &name);
    match send(&call).await {
        Ok(v) => {
            let text = domain::picked_text(&call, &name);
            log::write(Level::Info, &text);
            toast(text);
            if call.path == "/up" {
                apply_status(&v);
            }
        }
        Err(why) => report(&format!("Could not pick {name}"), &why),
    }
}

async fn best() {
    toast("Measuring the servers…".into());
    let ranked = match send(&domain::best_call()).await {
        Ok(v) => domain::parse_best(&v),
        Err(why) => Err(why),
    };
    match ranked {
        Ok(r) => toast(domain::top3(&r)),
        Err(why) => report("Could not rank the servers", &why),
    }
}

fn ask_import() {
    let panel = ui::show_panel(&ui::Panel {
        kind: ui::PanelKind::Review,
        title: "Full path of the WireGuard .conf to import".into(),
        text: String::new(),
        choices: Vec::new(),
        timeout_ms: None,
    });
    match panel {
        Ok(id) => state().import_panel = Some(id),
        Err(e) => report("Could not ask for the file", &error_name(&e)),
    }
}

async fn on_import(panel: String, accepted: bool, typed: String) {
    {
        let mut st = state();
        if st.import_panel.as_deref() != Some(panel.as_str()) {
            return;
        }
        st.import_panel = None;
    }
    if !accepted {
        return;
    }
    let call = match domain::import_call(&typed) {
        Ok(c) => c,
        Err(why) => return toast(why),
    };
    let imported = match send(&call).await {
        Ok(v) => domain::parse_imported(&v),
        Err(why) => Err(why),
    };
    match imported {
        Ok(name) => {
            log::write(Level::Info, &format!("imported {name}"));
            toast(format!("Imported {name}"));
        }
        Err(why) => report("Import failed", &why),
    }
}

struct Plugin;

impl Guest for Plugin {
    /// `config` is this plugin's settings as JSON. No request here: the
    /// first poll runs from a timer, so an offline sidecar never fails init.
    async fn init(config: String) -> Result<(), String> {
        let s = SETTINGS.get_or_init(|| domain::Settings::from_json(&config));
        draw(true);
        state().poll_timer = Some(timer::after(10));
        log::write(
            Level::Info,
            &format!(
                "tile ready, polling {}/status every {} ms",
                s.url, s.poll_ms
            ),
        );
        Ok(())
    }

    async fn on_event(event: Event) {
        match event {
            Event::Timer(id) => {
                if state().poll_timer == Some(id) {
                    poll().await;
                    schedule();
                }
            }
            Event::Ui(UiEvent::Switch(t)) if t.id == domain::TUNNEL => switch(t.on).await,
            Event::Ui(UiEvent::Switch(t)) if t.id == domain::KILL => kill_switch(t.on).await,
            Event::Ui(UiEvent::Button(id)) => match id.as_str() {
                domain::SERVER => pick_list().await,
                domain::BEST => best().await,
                domain::IMPORT => ask_import(),
                _ => {}
            },
            Event::Ui(UiEvent::Choice(c)) => on_pick(c.panel, c.index).await,
            Event::Ui(UiEvent::Review(r)) => on_import(r.panel, r.accepted, r.text).await,
            _ => {}
        }
    }

    async fn dispose() {
        if let Some(id) = state().poll_timer.take() {
            timer::cancel(id);
        }
    }
}

export!(Plugin);
