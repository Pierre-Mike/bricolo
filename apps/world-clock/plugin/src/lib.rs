//! world-clock: the time in other cities, in a widget on the hub, with each
//! city's work hours drawn on your own day. The
//! switches in its card pick the cities; the choice survives reloads in kv.
//!
//! A port of the world_clock.lua script. `domain.rs` holds the logic as
//! plain functions, tested with `cargo test`. This file is the adapter: it
//! calls the capabilities and passes their results to the domain.
//!
//! Build:   cargo build --target wasm32-wasip2 --release
//! Check:   bricolo check .
//! Install: bricolo install . -y

// The generated `event` bindings take more than seven arguments.
#![allow(clippy::too_many_arguments)]

mod domain;

use std::sync::OnceLock;

wit_bindgen::generate!({
    path: "wit",
    world: "bricolo:stdlib/plugin",
});

use bricolo::stdlib::log::{self, Level};
use bricolo::stdlib::types::UiEvent;
use bricolo::stdlib::{kv, shell, timer, ui};

struct Plugin;

static EVERY_MS: OnceLock<u32> = OnceLock::new();

fn setting() -> String {
    kv::get("cities").unwrap_or_else(|| domain::DEFAULT.into())
}

/// What the clock shows in `zone`, or here with none.
async fn clock(zone: Option<&str>) -> Option<domain::Clock> {
    let env = zone.map(|z| ("TZ".to_string(), z.to_string()));
    let format = "+%H:%M:%S %z".to_string();
    match shell::run("/bin/date".into(), vec![format], env.into_iter().collect()).await {
        Ok(r) if r.code == Some(0) => domain::clock(&r.stdout),
        Ok(r) => {
            log::write(
                Level::Warn,
                &format!(
                    "cannot read the time in {}: {}",
                    zone.unwrap_or("this zone"),
                    r.stderr.trim()
                ),
            );
            None
        }
        Err(e) => {
            log::write(Level::Warn, &format!("cannot read the time: {e:?}"));
            None
        }
    }
}

/// Draws the card and answers the local time it drew.
async fn draw() -> Option<domain::Clock> {
    let picked = domain::parse(&setting());
    let mut times = Vec::with_capacity(picked.len());
    for (_, zone) in &picked {
        times.push(clock(Some(zone)).await);
    }
    // Last, so that the wait for the next minute starts from it.
    let here = clock(None).await;
    let tracks = domain::tracks(&picked, &times, here.as_ref());
    let title = "World clock".to_string();
    let shown = match &here {
        _ if tracks.is_empty() => ui::clear_widget(),
        Some(here) => ui::set_day_widget(&ui::DayWidget {
            title,
            day: ui::Day {
                now: here.minutes,
                tracks: tracks
                    .into_iter()
                    .map(|t| ui::DayTrack {
                        label: t.name,
                        value: t.time,
                        start: t.start,
                        end: t.end,
                    })
                    .collect(),
                note: "Blocks are 9:00 to 17:00 in each city".into(),
            },
            rows: vec![],
        }),
        None => ui::set_widget(&ui::Widget {
            title,
            rows: tracks
                .into_iter()
                .map(|t| ui::WidgetRow {
                    label: t.name,
                    value: t.time,
                })
                .collect(),
        }),
    };
    if let Err(e) = shown {
        log::write(Level::Warn, &format!("cannot set the widget: {e:?}"));
    }
    let switches = domain::CITIES
        .iter()
        .map(|(name, _)| ui::Switch {
            id: name.to_string(),
            label: name.to_string(),
            on: picked.iter().any(|(p, _)| p == name),
        })
        .collect();
    let tile = ui::Tile {
        title: "Cities".into(),
        status_text: String::new(),
        switches,
        buttons: vec![],
    };
    if let Err(e) = ui::set_tile(&tile) {
        log::write(Level::Warn, &format!("cannot set the tile: {e:?}"));
    }
    here
}

/// Draws, then sets the timer for the next time.
async fn tick() {
    let here = draw().await;
    let every_ms = EVERY_MS.get().copied().unwrap_or(30_000);
    timer::after(domain::wait_ms(every_ms, here.as_ref()));
}

impl Guest for Plugin {
    /// `config` is this plugin's settings as JSON.
    async fn init(config: String) -> Result<(), String> {
        let _ = EVERY_MS.set(domain::Settings::from_json(&config).every_ms);
        tick().await;
        log::write(Level::Info, &format!("showing {}", setting()));
        Ok(())
    }

    async fn on_event(event: Event) {
        match event {
            Event::Timer(_) => tick().await,
            Event::Ui(UiEvent::Switch(s)) => {
                if let Err(e) = kv::set("cities", &domain::toggled(&setting(), &s.id, s.on)) {
                    log::write(Level::Warn, &format!("cannot save the cities: {e:?}"));
                }
                draw().await;
            }
            _ => {}
        }
    }

    async fn dispose() {}
}

export!(Plugin);
