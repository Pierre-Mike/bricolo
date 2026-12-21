//! mac-status: a live view of this Mac in the hub, refreshed every second.
//!
//! The widget shows CPU, GPU and memory as gauges, each with a graph of
//! its last two minutes that scrolls as samples come in, like Activity
//! Monitor or Stats. Then battery, free
//! disk and the busiest processes. The tile repeats CPU, GPU and memory on
//! its status line and has two buttons: "Quit a process…" (SIGTERM, so the
//! app can save) and "Force kill…" (SIGKILL). Each opens a choice list of
//! the busiest processes; picking one stops or kills it.
//!
//! The process list and both choice lists use each process's average over
//! the last 30 seconds, and the list is redrawn every 5, so it can be read.
//!
//! CPU is the sum of every process's share of one core, over the number of
//! cores. GPU is `ioreg`'s "Device Utilization %", which needs no root.
//! Memory is Activity Monitor's "Memory Used": app memory, wired and
//! compressed.
//!
//! `domain.rs` holds the logic as plain functions, tested with `cargo
//! test`. This file is the adapter: it calls the capabilities and passes
//! their results to the domain.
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

use std::cell::RefCell;

use bricolo::stdlib::log::{self, Level};
use bricolo::stdlib::types::UiEvent;
use bricolo::stdlib::{process, shell, system, timer, ui};
use domain::{History, Proc, ProcHistory};

/// Processes listed in the widget.
const WIDGET_PROCS: usize = 8;
/// Processes offered in the kill list.
const CHOICE_PROCS: usize = 15;
/// Battery and disk change slowly: read them every this many ticks.
const SLOW_EVERY: u32 = 30;
/// Redraw the process rows every this many ticks, so they hold still long
/// enough to read.
const PROCS_EVERY: u32 = 5;

const QUIT: &str = "quit";
const KILL: &str = "kill";

#[derive(Default)]
struct State {
    cores: u32,
    tick: u32,
    /// Battery and disk rows from the last slow read.
    slow_rows: Vec<(String, String)>,
    /// Recent process lists, averaged for the rows and the kill list.
    procs: ProcHistory,
    /// Process rows from the last redraw.
    proc_rows: Vec<(String, String)>,
    cpu: History,
    gpu: History,
    memory: History,
    /// The open choice list: its panel id, the action, and the processes
    /// in the order shown.
    pending: Option<(String, &'static str, Vec<Proc>)>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

struct Plugin;

async fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let args = args.iter().map(|a| a.to_string()).collect();
    match shell::run(program.into(), args, vec![]).await {
        Ok(r) => Ok(r.stdout),
        Err(e) => Err(format!("{e:?}")),
    }
}

fn warn(msg: &str) {
    log::write(Level::Warn, msg);
}

async fn read_slow() -> Vec<(String, String)> {
    let power = system::power().await.ok();
    let df = run("/bin/df", &["-k", "/"]).await.ok();
    domain::rows(&[
        power.and_then(|p| domain::battery(p.battery, p.plugged_in)),
        df.as_deref().and_then(domain::disk),
    ])
}

async fn read_procs() -> Vec<Proc> {
    match process::list().await {
        Ok(list) => list
            .into_iter()
            .map(|p| Proc {
                pid: p.pid,
                name: p.name,
                cpu: p.cpu,
                memory: p.memory,
            })
            .collect(),
        Err(e) => {
            warn(&format!("cannot list processes: {e:?}"));
            Vec::new()
        }
    }
}

async fn draw() {
    let (cores, tick) = STATE.with_borrow_mut(|s| {
        s.tick = s.tick.wrapping_add(1);
        (s.cores, s.tick)
    });
    if tick == 1 || tick % SLOW_EVERY == 0 {
        let rows = read_slow().await;
        STATE.with_borrow_mut(|s| s.slow_rows = rows);
    }

    let procs = read_procs().await;
    let cpus: Vec<f32> = procs.iter().map(|p| p.cpu).collect();
    let cpu = domain::cpu_total(&cpus, cores);

    let gpu = match run("/usr/sbin/ioreg", &["-r", "-d", "1", "-c", "IOAccelerator"]).await {
        Ok(out) => domain::gpu(&out),
        Err(e) => {
            warn(&format!("cannot read the GPU: {e}"));
            None
        }
    };

    let vm = run("/usr/bin/vm_stat", &[]).await.ok();
    let memsize = run("/usr/sbin/sysctl", &["-n", "hw.memsize"]).await.ok();
    let mem = match (vm.as_deref(), memsize.as_deref()) {
        (Some(vm), Some(size)) => domain::memory_bytes(vm, size),
        _ => None,
    };
    let mem_pct = mem.map(|(used, total)| domain::percent(used, total));

    let (cpu_hist, gpu_hist, mem_hist) = STATE.with_borrow_mut(|s| {
        s.cpu.push(cpu);
        if let Some(g) = gpu {
            s.gpu.push(g);
        }
        if let Some(m) = mem_pct {
            s.memory.push(m);
        }
        (s.cpu.values(), s.gpu.values(), s.memory.values())
    });

    let mut graphs = vec![graph("CPU", cpu, format!("{cores} cores"), cpu_hist)];
    if let Some(g) = gpu {
        graphs.push(graph("GPU", g, String::new(), gpu_hist));
    }
    if let (Some((used, total)), Some(pct)) = (mem, mem_pct) {
        graphs.push(graph(
            "Memory",
            pct,
            format!(
                "{} of {}",
                domain::bytes(used as u64),
                domain::bytes(total as u64)
            ),
            mem_hist,
        ));
    }

    let mut rows = STATE.with_borrow_mut(|s| {
        s.procs.push(procs);
        if tick == 1 || tick % PROCS_EVERY == 0 {
            s.proc_rows = domain::top(&s.procs.average(), WIDGET_PROCS)
                .iter()
                .map(domain::proc_row)
                .collect();
        }
        let mut rows = s.slow_rows.clone();
        if !s.proc_rows.is_empty() {
            rows.push(("Busiest apps".into(), "CPU · memory, average".into()));
        }
        rows.extend(s.proc_rows.iter().cloned());
        rows
    });
    rows.truncate(16);

    let widget = ui::GraphWidget {
        title: "This Mac".into(),
        graphs,
        rows: rows
            .into_iter()
            .map(|(label, value)| ui::WidgetRow { label, value })
            .collect(),
    };
    if let Err(e) = ui::set_graph_widget(&widget) {
        warn(&format!("cannot set the widget: {e:?}"));
    }

    let tile = ui::Tile {
        title: "This Mac".into(),
        status_text: domain::status_line(cpu, gpu, mem_pct),
        switches: vec![],
        buttons: vec![
            ui::Button {
                id: QUIT.into(),
                label: "Quit a process…".into(),
            },
            ui::Button {
                id: KILL.into(),
                label: "Force kill…".into(),
            },
        ],
    };
    if let Err(e) = ui::set_tile(&tile) {
        warn(&format!("cannot set the tile: {e:?}"));
    }
}

fn graph(label: &str, fill: u8, note: String, history: Vec<u8>) -> ui::Graph {
    ui::Graph {
        gauge: ui::Gauge {
            label: label.into(),
            value: format!("{fill}%"),
            fill,
            marks: 20,
            now: None,
            note,
        },
        history,
    }
}

fn toast(text: String) {
    let panel = ui::Panel {
        kind: ui::PanelKind::Toast,
        title: "This Mac".into(),
        text,
        choices: vec![],
        timeout_ms: None,
    };
    if let Err(e) = ui::show_panel(&panel) {
        warn(&format!("cannot show a toast: {e:?}"));
    }
}

/// Opens the choice list of the busiest processes for `action`.
fn open_list(action: &'static str) {
    let procs = STATE.with_borrow(|s| domain::top(&s.procs.average(), CHOICE_PROCS));
    if procs.is_empty() {
        toast("No processes to show yet.".into());
        return;
    }
    let title = if action == KILL {
        "Force kill (unsaved work is lost)"
    } else {
        "Quit a process"
    };
    let panel = ui::Panel {
        kind: ui::PanelKind::ChoiceList,
        title: title.into(),
        text: String::new(),
        choices: procs.iter().map(domain::proc_choice).collect(),
        timeout_ms: Some(30_000),
    };
    match ui::show_panel(&panel) {
        Ok(id) => STATE.with_borrow_mut(|s| s.pending = Some((id, action, procs))),
        Err(e) => warn(&format!("cannot show the process list: {e:?}")),
    }
}

async fn picked(panel: String, index: Option<u32>) {
    let Some((id, action, procs)) = STATE.with_borrow_mut(|s| s.pending.take()) else {
        return;
    };
    if id != panel {
        return;
    }
    let Some(p) = index.and_then(|i| procs.get(i as usize)) else {
        return;
    };
    let result = if action == KILL {
        process::kill(p.pid).await
    } else {
        process::stop(p.pid).await
    };
    let verb = if action == KILL {
        "Killed"
    } else {
        "Asked to quit:"
    };
    match result {
        Ok(()) => {
            log::write(Level::Info, &format!("{verb} {} (pid {})", p.name, p.pid));
            toast(format!("{verb} {} (pid {})", p.name, p.pid));
        }
        Err(e) => {
            warn(&format!(
                "cannot {action} {} (pid {}): {e:?}",
                p.name, p.pid
            ));
            toast(format!("Could not {action} {}: {e:?}", p.name));
        }
    }
}

impl Guest for Plugin {
    /// `config` is this plugin's settings as JSON.
    async fn init(config: String) -> Result<(), String> {
        let settings = domain::Settings::from_json(&config);
        let cores = run("/usr/sbin/sysctl", &["-n", "hw.ncpu"])
            .await
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(1);
        STATE.with_borrow_mut(|s| s.cores = cores);
        draw().await;
        timer::every(settings.every_ms);
        log::write(Level::Info, &format!("widget ready, {cores} cores"));
        Ok(())
    }

    async fn on_event(event: Event) {
        match event {
            Event::Timer(_) => draw().await,
            Event::Ui(UiEvent::Button(id)) if id == QUIT => open_list(QUIT),
            Event::Ui(UiEvent::Button(id)) if id == KILL => open_list(KILL),
            Event::Ui(UiEvent::Choice(c)) => picked(c.panel, c.index).await,
            _ => {}
        }
    }

    async fn dispose() {}
}

export!(Plugin);
