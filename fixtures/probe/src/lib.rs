//! Test fixture driven by `hotkey(id)` events:
//! - `spin` loops forever, to hit the deadline;
//! - `trap` traps;
//! - `read:<path>` reads a file through `disk` and logs the outcome;
//! - `alloc:<n>` takes and keeps `n` MiB of memory, then logs it.

// The generated `event` bindings take more than seven arguments.
#![allow(clippy::too_many_arguments)]

wit_bindgen::generate!({
    path: "../../wit",
    world: "bricolo:stdlib/plugin",
});

use bricolo::stdlib::disk;
use bricolo::stdlib::log::{self, Level};

struct Probe;

impl Guest for Probe {
    async fn init(_config: String) -> Result<(), String> {
        log::write(Level::Info, "init");
        Ok(())
    }

    async fn on_event(event: Event) {
        let Event::Hotkey(id) = event else {
            return;
        };
        if id == "spin" {
            let mut n: u64 = 0;
            loop {
                n = std::hint::black_box(n.wrapping_add(1));
            }
        } else if id == "trap" {
            std::process::abort();
        } else if let Some(path) = id.strip_prefix("read:") {
            let outcome = match disk::read(path.to_string()).await {
                Ok(bytes) => format!("{} bytes", bytes.len()),
                Err(e) => format!("{e:?}"),
            };
            log::write(Level::Info, &format!("read {path}: {outcome}"));
        } else if let Some(mb) = id.strip_prefix("alloc:") {
            let mb: usize = mb.parse().unwrap_or(0);
            // Written to, so the pages are real, and leaked, so they stay.
            let block = vec![1u8; mb << 20];
            std::hint::black_box(Box::leak(block.into_boxed_slice()));
            log::write(Level::Info, &format!("allocated {mb} MiB"));
        }
    }

    async fn dispose() {}
}

export!(Probe);
