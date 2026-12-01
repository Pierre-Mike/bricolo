//! mic-say: speaks what you type into a virtual microphone, so the people
//! on a call hear it. ctrl+alt+cmd+m opens a text box; ↩ speaks the text
//! with `say -a "BlackHole 2ch"`, esc cancels. ctrl+alt+cmd+shift+m, or the
//! card's Output button, picks the device the speech goes into: one
//! device, the system output, or all devices at once. Pick that device as
//! the microphone in the call app.
//!
//! `domain.rs` holds the logic as plain functions, tested with
//! `cargo test`. This file is the adapter: it calls the capabilities and
//! passes their results to the domain.
//!
//! Build:   cargo build --target wasm32-wasip2 --release
//! Check:   bricolo check .
//! Install: bricolo install . -y
//! Try it:  bricolo fire mic-say type
//!          bricolo fire mic-say devices

// The generated `event` bindings take more than seven arguments.
#![allow(clippy::too_many_arguments)]

mod domain;

use std::future::{Future, poll_fn};
use std::pin::Pin;
use std::sync::{Mutex, OnceLock};
use std::task::Poll;

wit_bindgen::generate!({
    path: "wit",
    world: "bricolo:stdlib/plugin",
});

use bricolo::stdlib::log::{self, Level};
use bricolo::stdlib::types::{CallError, UiEvent};
use bricolo::stdlib::{hotkey, kv, shell, ui};

/// The binding ids. `bricolo fire mic-say type` sends them too.
const TYPE: &str = "type";
const DEVICES: &str = "devices";
const LAST_KEY: &str = "last";
/// The device picked in the hub, which replaces the `device` setting.
const DEVICE_KEY: &str = "device";

static SETTINGS: OnceLock<domain::Settings> = OnceLock::new();
/// What the tile's status line says.
static STATUS: Mutex<String> = Mutex::new(String::new());
/// The `device` value behind each entry of the device list on screen.
static PICK: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Plugin;

fn settings() -> &'static domain::Settings {
    SETTINGS.get_or_init(domain::Settings::default)
}

/// The device the speech goes into: the one picked in the hub, else the
/// setting.
fn device() -> String {
    kv::get(DEVICE_KEY).unwrap_or_else(|| settings().device.clone())
}

fn err(e: &CallError) -> String {
    match e {
        CallError::Unavailable => "unavailable".into(),
        CallError::Timeout => "timeout".into(),
        CallError::Denied => "denied".into(),
        CallError::Failed(m) => format!("failed: {m}"),
    }
}

fn panel(kind: ui::PanelKind, title: &str, text: &str, choices: Vec<String>) {
    let panel = ui::Panel {
        kind,
        title: title.into(),
        text: text.into(),
        choices,
        timeout_ms: None,
    };
    if let Err(e) = ui::show_panel(&panel) {
        log::write(Level::Warn, &format!("cannot show a panel: {}", err(&e)));
    }
}

fn toast(text: &str) {
    panel(ui::PanelKind::Toast, "", text, vec![]);
}

fn draw(status: Option<String>) {
    let s = settings();
    let target = domain::describe(&device());
    let line = {
        let mut current = STATUS.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(status) = status {
            *current = status;
        }
        if current.is_empty() {
            *current = format!("Press {} and type; it speaks into {target}", s.chord);
        }
        current.clone()
    };
    let button = |id: &str, label: String| ui::Button {
        id: id.into(),
        label,
    };
    let tile = ui::Tile {
        title: "Say to mic".into(),
        status_text: line,
        switches: vec![],
        buttons: vec![
            button(TYPE, format!("Type to say ({})", s.chord)),
            button(DEVICES, format!("Output: {target}")),
            button("again", "Say the last one again".into()),
        ],
    };
    if let Err(e) = ui::set_tile(&tile) {
        log::write(Level::Warn, &format!("cannot set the tile: {}", err(&e)));
    }
}

/// Opens the text box. The answer arrives as `ui(review(..))`.
fn ask() {
    panel(
        ui::PanelKind::Review,
        &format!("Say into {}", domain::describe(&device())),
        "",
        vec![],
    );
}

/// The output devices `say -a '?'` lists.
async fn known_devices() -> Result<Vec<String>, String> {
    match shell::run(domain::SAY.into(), vec!["-a".into(), "?".into()], vec![]).await {
        Ok(out) if out.code == Some(0) => Ok(domain::parse_devices(&out.stdout)),
        Ok(out) => Err(out.stderr.trim().to_string()),
        Err(e) => Err(err(&e)),
    }
}

/// Opens the device list. The pick arrives as `ui(choice(..))`.
async fn pick_device() {
    let known = match known_devices().await {
        Ok(known) => known,
        Err(why) => {
            log::write(Level::Warn, &format!("mic-say: cannot list devices: {why}"));
            Vec::new()
        }
    };
    let (labels, values) = domain::choices(&known, &device());
    *PICK.lock().unwrap_or_else(|p| p.into_inner()) = values;
    panel(ui::PanelKind::ChoiceList, "Speak into", "", labels);
}

fn picked(index: Option<u32>) {
    let values = std::mem::take(&mut *PICK.lock().unwrap_or_else(|p| p.into_inner()));
    let Some(value) = index.and_then(|i| values.get(i as usize)) else {
        return;
    };
    if let Err(e) = kv::set(DEVICE_KEY, value) {
        log::write(
            Level::Warn,
            &format!("mic-say: cannot keep the device: {}", err(&e)),
        );
    }
    let target = domain::describe(value);
    log::write(Level::Info, &format!("mic-say: speaking into {target}"));
    toast(&format!("Speaking into {target}"));
    draw(Some(format!("Speaks into {target}")));
}

/// Runs every future at once and returns their outputs in order.
async fn join_all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut futures: Vec<Pin<Box<F>>> = futures.into_iter().map(Box::pin).collect();
    let mut outputs: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    poll_fn(|cx| {
        let mut pending = false;
        for (future, output) in futures.iter_mut().zip(outputs.iter_mut()) {
            if output.is_none() {
                match future.as_mut().poll(cx) {
                    Poll::Ready(v) => *output = Some(v),
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    outputs.into_iter().flatten().collect()
}

/// One `say` run into `target` (`None`: the system output).
async fn say_once(target: Option<String>, text: String) -> Result<(), String> {
    let args = domain::say_args(settings(), target.as_deref(), &text);
    let name = domain::describe(target.as_deref().unwrap_or(""));
    match shell::run(domain::SAY.into(), args, vec![]).await {
        Ok(out) if out.code == Some(0) => Ok(()),
        Ok(out) => {
            let why = out.stderr.trim();
            Err(if why.is_empty() {
                format!("say failed on {name}")
            } else {
                why.to_string()
            })
        }
        Err(e) => Err(format!("cannot run say: {}", err(&e))),
    }
}

/// Speaks `text` piece by piece, so no single `say` run nears the node's
/// 60-second limit. With all devices picked, each piece plays on every
/// device at once.
async fn say(text: String) {
    let s = settings();
    let device = device();
    let known = if device == domain::ALL {
        known_devices().await.unwrap_or_default()
    } else {
        Vec::new()
    };
    let targets = domain::targets(&device, &known);
    let _ = kv::set(LAST_KEY, &text);
    draw(Some(format!("Speaking: {}", domain::preview(&text, 60))));
    for piece in domain::chunks(&text, s.chunk_chars) {
        let runs = targets
            .iter()
            .map(|t| say_once(t.clone(), piece.clone()))
            .collect();
        let failures: Vec<String> = join_all(runs)
            .await
            .into_iter()
            .filter_map(Result::err)
            .collect();
        for why in &failures {
            log::write(Level::Warn, &format!("mic-say: {why}"));
        }
        // Stop only when nothing played; with all devices, one device that
        // can't play shouldn't silence the others.
        if failures.len() == targets.len() {
            let why = &failures[0];
            toast(&format!("Cannot speak: {why}"));
            draw(Some(format!("Failed: {why}")));
            return;
        }
    }
    log::write(
        Level::Info,
        &format!(
            "mic-say: said {} characters into {}",
            text.chars().count(),
            domain::describe(&device)
        ),
    );
    draw(Some(format!("Said: {}", domain::preview(&text, 60))));
}

impl Guest for Plugin {
    async fn init(config: String) -> Result<(), String> {
        let s = SETTINGS.get_or_init(|| domain::Settings::from_json(&config));
        // A chord another program holds fails to bind. Log it and keep
        // running, so the tile and `bricolo fire` still work.
        for (id, chord) in [(TYPE, &s.chord), (DEVICES, &s.devices_chord)] {
            if let Err(e) = hotkey::bind(id.into(), chord.clone()).await {
                log::write(
                    Level::Warn,
                    &format!("mic-say: cannot bind {chord}: {}", err(&e)),
                );
            }
        }
        log::write(
            Level::Info,
            &format!(
                "mic-say: press {} to type, {} to pick the device; speaking into {}",
                s.chord,
                s.devices_chord,
                domain::describe(&device())
            ),
        );
        draw(None);
        Ok(())
    }

    async fn on_event(event: Event) {
        match event {
            Event::Hotkey(id) | Event::Ui(UiEvent::Button(id)) if id == TYPE => ask(),
            Event::Hotkey(id) | Event::Ui(UiEvent::Button(id)) if id == DEVICES => {
                pick_device().await
            }
            Event::Ui(UiEvent::Button(id)) if id == "again" => match kv::get(LAST_KEY) {
                Some(text) if !text.is_empty() => say(text).await,
                _ => toast("Nothing said yet"),
            },
            Event::Ui(UiEvent::Choice(c)) => picked(c.index),
            Event::Ui(UiEvent::Review(r)) => {
                if let Some(text) = domain::accepted(r.accepted, &r.text) {
                    say(text).await;
                }
            }
            _ => {}
        }
    }

    async fn dispose() {}
}

export!(Plugin);
