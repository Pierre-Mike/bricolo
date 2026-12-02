//! `bricolo sidecar add|list|remove|reload|restart|stop|start|logs`: edits the
//! `[sidecars.<name>]` sections of node.toml and tells a running node.
//! `stop` and `start` turn a sidecar off and on in `state.toml`, as the
//! hub's switch does; node.toml stays as it is.
//!
//! node.toml is a file you edit by hand, so the edits go through
//! `toml_edit`: comments, order and formatting outside the section stay as
//! they were. Each edit is checked as a whole `NodeConfig` before the file
//! is replaced, so `bricolo run` never meets a node.toml that `bricolo sidecar` broke.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use bricolo_providers::sidecar::SidecarConfig;
use bricolo_runtime::Paths;
use bricolo_runtime::manifest::valid_name;
use bricolo_runtime::node_config::NodeConfig;
use clap::{Args, Subcommand};
use serde::Serialize;
use serde_json::{Value, json};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, value};

use crate::NOT_RUNNING;
use crate::state::NodeState;

/// A peer counts as a user of a sidecar while its last call to a
/// capability the sidecar serves is this recent.
pub const RECENT_SECS: u64 = 24 * 60 * 60;

/// What depends on one sidecar: the `used_by` of each sidecar in the
/// status. Turning a plugin off never stops a sidecar, because peers may
/// still call it; this is what the hub shows before the user does.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Users {
    /// `speech` or `tts`, when `[speech]` or `[tts]` names this sidecar.
    pub capabilities: Vec<String>,
    /// Plugins whose `[http] allow` reaches its port on this machine.
    pub plugins: Vec<String>,
    /// Peers that called one of `capabilities` here in the last
    /// [`RECENT_SECS`].
    pub peers: Vec<String>,
}

/// Works out [`Users`] from `node.toml` as read at start, each plugin's
/// `[http] allow`, and when each peer last called each capability.
pub fn users(
    name: &str,
    port: u16,
    node: &NodeConfig,
    http: &BTreeMap<String, Vec<String>>,
    peers: &[(String, BTreeMap<String, u64>)],
    now: u64,
) -> Users {
    let mut capabilities = Vec::new();
    if node.speech.sidecar.as_deref() == Some(name) {
        capabilities.push("speech".to_string());
    }
    if node.tts.sidecar.as_deref() == Some(name) {
        capabilities.push("tts".to_string());
    }
    let plugins = http
        .iter()
        .filter(|(_, allow)| allow.iter().any(|a| local_port(a) == Some(port)))
        .map(|(plugin, _)| plugin.clone())
        .collect();
    let peers = peers
        .iter()
        .filter(|(_, served)| {
            capabilities.iter().any(|c| {
                served
                    .get(c)
                    .is_some_and(|t| now.saturating_sub(*t) <= RECENT_SECS)
            })
        })
        .map(|(peer, _)| peer.clone())
        .collect();
    Users {
        capabilities,
        plugins,
        peers,
    }
}

/// The port of an `[http] allow` entry on this machine, like
/// `127.0.0.1:3080` or `localhost:3080`.
fn local_port(entry: &str) -> Option<u16> {
    let (host, port) = entry.rsplit_once(':')?;
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
        .then(|| port.parse().ok())
        .flatten()
}

#[derive(Subcommand)]
pub enum SidecarCommand {
    /// Add or replace [sidecars.<name>] in node.toml; a running node
    /// starts it at once.
    Add(AddArgs),
    /// The sidecars in node.toml and, if a node runs, their state.
    List,
    /// Remove [sidecars.<name>] from node.toml; a running node stops it.
    Remove { name: String },
    /// Make the running node reread the sidecars in node.toml.
    Reload,
    /// Stop a running sidecar and start it again.
    Restart { name: String },
    /// Turn a sidecar off: stop it and keep it stopped, across restarts,
    /// until `bricolo sidecar start`. node.toml keeps its section.
    Stop { name: String },
    /// Turn a sidecar back on, or start one waiting to restart at once.
    Start { name: String },
    /// Wake a sleeping sidecar before a call needs it.
    Wake { name: String },
    /// Put a sidecar to sleep now: stop its process until the next call
    /// through the node, or `bricolo sidecar wake`. Unlike stop, it stays
    /// on, and a node restart starts it again.
    Sleep { name: String },
    /// Print the end of a sidecar's output: <data>/logs/sidecar-<name>.log.
    Logs {
        name: String,
        #[arg(long, short = 'n', default_value_t = 50)]
        lines: usize,
    },
}

#[derive(Args, Clone, Debug, Default)]
pub struct AddArgs {
    /// The name, like "ocr": lowercase letters, digits and dashes.
    pub name: String,
    /// The program, like python3 or ~/ocr/.venv/bin/python. A relative
    /// path with a slash becomes absolute.
    #[arg(long)]
    pub command: String,
    /// Arguments; repeat the flag, or put them after `--`.
    #[arg(long = "args", num_args = 1..)]
    pub args: Vec<String>,
    #[arg(last = true)]
    pub trailing: Vec<String>,
    /// The working folder; a relative path becomes absolute.
    #[arg(long)]
    pub cwd: Option<String>,
    /// The port it listens on, on 127.0.0.1.
    #[arg(long)]
    pub port: u16,
    /// Default http://127.0.0.1:<port>/health.
    #[arg(long)]
    pub health_url: Option<String>,
    /// How long it may take to become ready before the status shows an
    /// error. Default 120.
    #[arg(long)]
    pub startup_secs: Option<u64>,
    /// Sleep after this many seconds without a call through the node,
    /// and wake on the next one. Default: always on.
    #[arg(long)]
    pub idle_secs: Option<u64>,
    /// An environment variable, KEY=VALUE. Repeatable.
    #[arg(long = "env")]
    pub env: Vec<String>,
    /// Replace a sidecar of the same name.
    #[arg(long)]
    pub force: bool,
}

pub fn main(paths: &Paths, command: SidecarCommand) -> Result<ExitCode> {
    let file = paths.node_toml();
    match command {
        SidecarCommand::Add(args) => {
            let cwd = std::env::current_dir()?;
            let config = to_config(&args, &cwd)?;
            let text = read(&file)?;
            let edited = add(&text, &args.name, &config, args.force)?;
            write(&file, &edited)?;
            println!(
                "added [sidecars.{}] to {}: {} on port {}",
                args.name,
                file.display(),
                config.command,
                config.port
            );
            Ok(tell_node(paths))
        }
        SidecarCommand::Remove { name } => {
            let edited = remove(&read(&file)?, &name)?;
            write(&file, &edited)?;
            println!("removed [sidecars.{name}] from {}", file.display());
            Ok(tell_node(paths))
        }
        SidecarCommand::List => {
            list(paths)?;
            Ok(ExitCode::SUCCESS)
        }
        SidecarCommand::Reload => match node_request(paths, json!({ "cmd": "reload-sidecars" })) {
            Some(answer) => Ok(report(&answer)),
            None => Ok(not_running(paths)),
        },
        SidecarCommand::Restart { name } => {
            let request = json!({ "cmd": "restart-sidecar", "sidecar": name });
            match node_request(paths, request) {
                Some(answer) if answer.get("error").is_none() => {
                    println!("restarting {name}");
                    Ok(ExitCode::SUCCESS)
                }
                Some(answer) => {
                    eprintln!("error: {}", answer["error"]);
                    Ok(ExitCode::FAILURE)
                }
                None => Ok(not_running(paths)),
            }
        }
        SidecarCommand::Wake { name } => doze(paths, &name, "wake-sidecar", "waking"),
        SidecarCommand::Sleep { name } => doze(paths, &name, "sleep-sidecar", "sleeping"),
        SidecarCommand::Stop { name } => switch(paths, &name, false),
        SidecarCommand::Start { name } => switch(paths, &name, true),
        SidecarCommand::Logs { name, lines } => {
            let log = paths.logs_dir().join(format!("sidecar-{name}.log"));
            let text = std::fs::read_to_string(&log)
                .with_context(|| format!("cannot read {}", log.display()))?;
            let all: Vec<&str> = text.lines().collect();
            for line in &all[all.len().saturating_sub(lines)..] {
                println!("{line}");
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// The section `bricolo sidecar add` writes, from its flags. Relative paths
/// become absolute against `cwd`, because the node starts the sidecar
/// from another folder.
pub fn to_config(args: &AddArgs, cwd: &Path) -> Result<SidecarConfig> {
    if !valid_name(&args.name) {
        bail!(
            "name {:?} must be lowercase letters, digits and dashes",
            args.name
        );
    }
    if args.port == 0 {
        bail!("--port must be a port number from 1 to 65535");
    }
    if args.idle_secs == Some(0) {
        bail!("--idle-secs must be at least 1");
    }
    let absolute = |s: &str| -> String {
        let path = Path::new(s);
        if path.is_relative() && !s.starts_with("~/") && s.contains('/') {
            let path = path.strip_prefix("./").unwrap_or(path);
            cwd.join(path).to_string_lossy().into_owned()
        } else {
            s.to_string()
        }
    };
    let mut env = BTreeMap::new();
    for pair in &args.env {
        let (key, val) = pair
            .split_once('=')
            .filter(|(k, _)| !k.is_empty())
            .with_context(|| format!("--env {pair:?} must be KEY=VALUE"))?;
        env.insert(key.to_string(), val.to_string());
    }
    let cwd_value = args.cwd.as_deref().map(|d| {
        if Path::new(d).is_relative() && !d.starts_with("~/") && d != "~" {
            cwd.join(d).to_string_lossy().into_owned()
        } else {
            d.to_string()
        }
    });
    Ok(SidecarConfig {
        command: absolute(&args.command),
        args: args.args.iter().chain(&args.trailing).cloned().collect(),
        cwd: cwd_value,
        env,
        port: args.port,
        health_url: args.health_url.clone(),
        startup_secs: args.startup_secs.unwrap_or(120),
        idle_secs: args.idle_secs,
    })
}

/// node.toml's text with `[sidecars.<name>]` set to `config`.
pub fn add(text: &str, name: &str, config: &SidecarConfig, force: bool) -> Result<String> {
    let mut doc: DocumentMut = text.parse().context("node.toml is not valid TOML")?;
    let current = parse(text)?;
    if current.sidecars.contains_key(name) && !force {
        bail!("[sidecars.{name}] already exists; add --force to replace it");
    }
    if let Some((other, _)) = current
        .sidecars
        .iter()
        .find(|(other, c)| *other != name && c.port == config.port)
    {
        bail!("port {} is already used by [sidecars.{other}]", config.port);
    }
    let sidecars = doc.entry("sidecars").or_insert_with(|| {
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    });
    let sidecars = sidecars
        .as_table_like_mut()
        .context("`sidecars` in node.toml must be a table")?;
    let mut table = Table::new();
    table.insert("command", value(&config.command));
    if !config.args.is_empty() {
        table.insert("args", value(config.args.iter().collect::<Array>()));
    }
    if let Some(cwd) = &config.cwd {
        table.insert("cwd", value(cwd));
    }
    table.insert("port", value(i64::from(config.port)));
    if let Some(url) = &config.health_url {
        table.insert("health_url", value(url));
    }
    if config.startup_secs != 120 {
        table.insert("startup_secs", value(config.startup_secs as i64));
    }
    if let Some(idle) = config.idle_secs {
        table.insert("idle_secs", value(idle as i64));
    }
    if !config.env.is_empty() {
        let mut env = InlineTable::new();
        for (k, v) in &config.env {
            env.insert(k, v.into());
        }
        table.insert("env", value(env));
    }
    sidecars.insert(name, Item::Table(table));
    let out = doc.to_string();
    parse(&out).context("node.toml would be invalid after the change")?;
    Ok(out)
}

/// node.toml's text without `[sidecars.<name>]`.
pub fn remove(text: &str, name: &str) -> Result<String> {
    let mut doc: DocumentMut = text.parse().context("node.toml is not valid TOML")?;
    let removed = doc
        .get_mut("sidecars")
        .and_then(Item::as_table_like_mut)
        .and_then(|t| t.remove(name));
    if removed.is_none() {
        bail!("there is no [sidecars.{name}] in node.toml");
    }
    let out = doc.to_string();
    parse(&out).with_context(|| format!("cannot remove [sidecars.{name}]"))?;
    Ok(out)
}

fn parse(text: &str) -> Result<NodeConfig> {
    let config: NodeConfig = toml::from_str(text)?;
    config.validate().map_err(anyhow::Error::msg)?;
    Ok(config)
}

pub(crate) fn read(file: &Path) -> Result<String> {
    match std::fs::read_to_string(file) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", file.display())),
    }
}

/// Through a temporary file and a rename, so a node rereading it never
/// sees half a file.
pub(crate) fn write(file: &Path, text: &str) -> Result<()> {
    let dir = file.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let tmp: PathBuf = dir.join(".node.toml.tmp");
    std::fs::write(&tmp, text).with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, file).with_context(|| format!("cannot replace {}", file.display()))
}

/// `bricolo sidecar wake` and `sleep`: only through a running node.
fn doze(paths: &Paths, name: &str, cmd: &str, verb: &str) -> Result<ExitCode> {
    match node_request(paths, json!({ "cmd": cmd, "sidecar": name })) {
        Some(answer) if answer.get("error").is_none() => {
            println!("{verb} {name}");
            Ok(ExitCode::SUCCESS)
        }
        Some(answer) => {
            eprintln!("error: {}", answer["error"].as_str().unwrap_or_default());
            Ok(ExitCode::FAILURE)
        }
        None => Ok(not_running(paths)),
    }
}

/// `bricolo sidecar stop` and `start`: through the running node, or in
/// `state.toml` for the next start.
fn switch(paths: &Paths, name: &str, on: bool) -> Result<ExitCode> {
    let cmd = if on { "enable" } else { "disable" };
    let verb = if on { "started" } else { "stopped" };
    match node_request(paths, json!({ "cmd": cmd, "sidecar": name })) {
        Some(answer) => {
            if let Some(error) = answer.get("error") {
                eprintln!("error: {}", error.as_str().unwrap_or_default());
                return Ok(ExitCode::FAILURE);
            }
            println!("{verb} {name}");
            if !on {
                warn_users(paths, name);
            }
            Ok(ExitCode::SUCCESS)
        }
        None => {
            let config = parse(&read(&paths.node_toml())?).context("cannot read node.toml")?;
            if !config.sidecars.contains_key(name) {
                bail!("no sidecar named {name} in {}", paths.node_toml().display());
            }
            let file = paths.state_toml();
            let mut state = NodeState::load(&file)?;
            if on {
                state.disabled_sidecars.remove(name);
            } else {
                state.disabled_sidecars.insert(name.to_string());
            }
            state.save(&file)?;
            let when = if on { "starts" } else { "stays off" };
            println!("no node is running; {name} {when} at the next `bricolo run`");
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// After a stop: who loses the sidecar.
fn warn_users(paths: &Paths, name: &str) {
    let Some(status) = node_request(paths, json!({ "cmd": "status" })) else {
        return;
    };
    let Some(s) = status["sidecars"]
        .as_array()
        .and_then(|a| a.iter().find(|s| s["name"] == name))
    else {
        return;
    };
    if let Some(line) = users_line(&s["used_by"]) {
        println!(
            "it was used by {line}; they get `unavailable` until `bricolo sidecar start {name}`"
        );
    }
}

/// "tts (this node, ipad); plugin dsh", or `None` when nothing uses it.
fn users_line(used_by: &Value) -> Option<String> {
    let list = |key: &str| -> Vec<String> {
        used_by[key]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let (caps, plugins, peers) = (list("capabilities"), list("plugins"), list("peers"));
    let mut parts = Vec::new();
    if !caps.is_empty() {
        let who: Vec<String> = std::iter::once("this node".to_string())
            .chain(peers)
            .collect();
        parts.push(format!("{} ({})", caps.join(", "), who.join(", ")));
    }
    if !plugins.is_empty() {
        let word = if plugins.len() > 1 {
            "plugins"
        } else {
            "plugin"
        };
        parts.push(format!("{word} {}", plugins.join(", ")));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

fn list(paths: &Paths) -> Result<()> {
    let text = read(&paths.node_toml())?;
    let config = parse(&text).context("cannot read node.toml")?;
    let states: BTreeMap<String, Value> = node_request(paths, json!({ "cmd": "status" }))
        .and_then(|s| s["sidecars"].as_array().cloned())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|s| Some((s["name"].as_str()?.to_string(), s)))
        .collect();
    if config.sidecars.is_empty() {
        println!("no sidecars in {}", paths.node_toml().display());
        return Ok(());
    }
    let off = NodeState::load(&paths.state_toml())
        .map(|s| s.disabled_sidecars)
        .unwrap_or_default();
    println!("{:<16} {:<6} {:<11} command", "name", "port", "state");
    for (name, c) in &config.sidecars {
        let state = match states.get(name) {
            Some(s) if s["disabled"] == json!(true) => "off".to_string(),
            Some(s) => s["state"].as_str().unwrap_or("?").to_string(),
            None if states.is_empty() && off.contains(name) => "off".into(),
            None if states.is_empty() => "-".into(),
            None => "not loaded".into(),
        };
        let mut command = c.command.clone();
        for a in &c.args {
            command.push(' ');
            command.push_str(a);
        }
        println!("{name:<16} {:<6} {state:<11} {command}", c.port);
        if let Some(error) = states.get(name).and_then(|s| s["error"].as_str()) {
            println!("{:<16} last error: {error}", "");
        }
        if let Some(line) = states.get(name).and_then(|s| users_line(&s["used_by"])) {
            println!("{:<16} used by: {line}", "");
        }
    }
    if states.is_empty() {
        println!("(no node is running)");
    }
    Ok(())
}

fn node_request(paths: &Paths, request: Value) -> Option<Value> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    runtime
        .block_on(crate::control::request(paths, &request))
        .ok()
}

/// After an edit: a running node applies it now; otherwise it reads the
/// file when it starts.
fn tell_node(paths: &Paths) -> ExitCode {
    match node_request(paths, json!({ "cmd": "reload-sidecars" })) {
        Some(answer) => report(&answer),
        None => {
            println!("no node is running; `bricolo run` starts the sidecars in node.toml");
            ExitCode::SUCCESS
        }
    }
}

fn report(answer: &Value) -> ExitCode {
    if let Some(error) = answer.get("error") {
        eprintln!("error: the running node refused node.toml: {error}");
        return ExitCode::FAILURE;
    }
    let s = &answer["sidecars"];
    let names = |key: &str| -> String {
        s[key]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
    };
    let mut parts = Vec::new();
    for (key, verb) in [
        ("added", "started"),
        ("restarted", "restarted"),
        ("removed", "stopped"),
    ] {
        let list = names(key);
        if !list.is_empty() {
            parts.push(format!("{verb} {list}"));
        }
    }
    if parts.is_empty() {
        println!("the running node has nothing to change");
    } else {
        println!(
            "the running node {}; `bricolo sidecar list` shows when it is ready",
            parts.join("; ")
        );
    }
    ExitCode::SUCCESS
}

fn not_running(paths: &Paths) -> ExitCode {
    eprintln!("no node answers on {}", paths.socket().display());
    ExitCode::from(NOT_RUNNING)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NODE_TOML: &str = "\
# My node.
name = \"mac\"

[sidecars.stt]   # speech to text
command = \"~/stt/bin/python\"
args = [\"~/stt/server.py\"]
port = 8765

[speech]
sidecar = \"stt\"
";

    fn args(name: &str, command: &str, port: u16) -> AddArgs {
        AddArgs {
            name: name.into(),
            command: command.into(),
            port,
            ..AddArgs::default()
        }
    }

    #[test]
    fn add_keeps_comments_and_other_sections() {
        let mut a = args("ocr", "./ocr/run", 8801);
        a.args = vec!["--model".into(), "small".into()];
        a.trailing = vec!["-v".into()];
        a.cwd = Some("ocr".into());
        a.env = vec!["MODEL=small".into(), "A=b=c".into()];
        a.startup_secs = Some(300);
        a.idle_secs = Some(600);
        let config = to_config(&a, Path::new("/work")).unwrap();
        // Joined like the code does, so the separators match on Windows.
        let work = Path::new("/work");
        assert_eq!(
            config.command,
            work.join("ocr/run").to_string_lossy().as_ref()
        );
        assert_eq!(config.args, ["--model", "small", "-v"]);
        assert_eq!(
            config.cwd.as_deref(),
            Some(work.join("ocr").to_string_lossy().as_ref())
        );
        assert_eq!(config.env["A"], "b=c");
        let out = add(NODE_TOML, "ocr", &config, false).unwrap();
        assert!(out.starts_with("# My node.\nname = \"mac\"\n"), "{out}");
        assert!(out.contains("[sidecars.stt]   # speech to text"), "{out}");
        // toml_edit picks the quoting (a literal string for `\` paths), so the
        // command is checked after parsing, below.
        assert!(out.contains("[sidecars.ocr]\ncommand = "), "{out}");
        assert!(out.contains("startup_secs = 300"), "{out}");
        assert!(out.contains("idle_secs = 600"), "{out}");
        assert!(!out.contains("\n[sidecars]\n"), "{out}");
        let parsed = parse(&out).unwrap();
        assert_eq!(parsed.sidecars["ocr"], config);
        assert_eq!(parsed.sidecars["stt"].port, 8765);
    }

    #[test]
    fn add_to_an_empty_file_and_replace_with_force() {
        let config = to_config(&args("echo", "python3", 8800), Path::new("/w")).unwrap();
        assert_eq!(config.command, "python3");
        let out = add("", "echo", &config, false).unwrap();
        assert_eq!(out, "[sidecars.echo]\ncommand = \"python3\"\nport = 8800\n");
        let err = add(&out, "echo", &config, false).unwrap_err();
        assert!(err.to_string().contains("--force"), "{err}");
        let moved = to_config(&args("echo", "python3", 8801), Path::new("/w")).unwrap();
        let out = add(&out, "echo", &moved, true).unwrap();
        assert_eq!(parse(&out).unwrap().sidecars["echo"].port, 8801);
    }

    #[test]
    fn add_refuses_bad_names_ports_and_env() {
        let cwd = Path::new("/w");
        assert!(to_config(&args("Bad_Name", "x", 1), cwd).is_err());
        assert!(to_config(&args("ok", "x", 0), cwd).is_err());
        let mut never = args("ok", "x", 8800);
        never.idle_secs = Some(0);
        assert!(to_config(&never, cwd).is_err());
        let mut a = args("ok", "x", 1);
        a.env = vec!["NOEQUALS".into()];
        assert!(to_config(&a, cwd).is_err());
        let taken = to_config(&args("other", "x", 8765), cwd).unwrap();
        let err = add(NODE_TOML, "other", &taken, false).unwrap_err();
        assert!(err.to_string().contains("[sidecars.stt]"), "{err}");
        assert!(add("not = [toml", "x", &taken, false).is_err());
    }

    #[test]
    fn remove_keeps_the_rest_and_refuses_a_sidecar_in_use() {
        let config = to_config(&args("ocr", "python3", 8801), Path::new("/w")).unwrap();
        let with = add(NODE_TOML, "ocr", &config, false).unwrap();
        let without = remove(&with, "ocr").unwrap();
        assert!(!without.contains("ocr"), "{without}");
        assert!(without.contains("[sidecars.stt]   # speech to text"));
        assert!(remove(&without, "ocr").is_err());
        // [speech] names stt.
        let err = remove(NODE_TOML, "stt").unwrap_err();
        assert!(format!("{err:#}").contains("[speech]"), "{err:#}");
    }

    #[test]
    fn users_come_from_speech_tts_http_allow_and_recent_peer_calls() {
        let node = parse(NODE_TOML).unwrap();
        let http = BTreeMap::from([
            ("dictate".to_string(), vec!["127.0.0.1:8765".to_string()]),
            ("dsh".to_string(), vec!["localhost:3080".to_string()]),
            ("web".to_string(), vec!["example.com:8765".to_string()]),
        ]);
        let now = 1_000_000;
        let peers = vec![
            (
                "ipad".to_string(),
                BTreeMap::from([("speech".to_string(), now - 60)]),
            ),
            (
                "old".to_string(),
                BTreeMap::from([("speech".to_string(), now - RECENT_SECS - 1)]),
            ),
            ("pi".to_string(), BTreeMap::from([("tts".to_string(), now)])),
        ];
        let stt = users("stt", 8765, &node, &http, &peers, now);
        assert_eq!(
            stt,
            Users {
                capabilities: vec!["speech".into()],
                plugins: vec!["dictate".into()],
                peers: vec!["ipad".into()],
            }
        );
        assert_eq!(
            users_line(&serde_json::to_value(&stt).unwrap()).as_deref(),
            Some("speech (this node, ipad); plugin dictate")
        );
        // A plain sidecar: only the plugin that reaches its port.
        let dsh = users("dsh", 3080, &node, &http, &peers, now);
        assert_eq!(dsh.plugins, ["dsh"]);
        assert!(dsh.capabilities.is_empty() && dsh.peers.is_empty());
        assert_eq!(users_line(&json!({})), None);
        assert_eq!(local_port("[::1]:9"), Some(9));
        assert_eq!(local_port("127.0.0.1"), None);
    }
}
