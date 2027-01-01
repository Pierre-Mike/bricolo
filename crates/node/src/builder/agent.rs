//! One turn of the AI that writes a draft: the `claude` CLI, headless, in
//! the draft's folder. `--restricted` takes away every tool that runs
//! commands and keeps the file tools inside that folder;
//! `--strict-mcp-config` leaves out the user's MCP servers, bricolo's own
//! among them. So the AI can write the two files and nothing else.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use bricolo_providers::disk::expand;
use bricolo_runtime::node_config::BuilderConfig;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

const GUIDE: &str = include_str!("guide.md");
/// How long one turn may take.
const TURN: Duration = Duration::from_secs(15 * 60);
const TOOLS: &str = "Read,Write,Edit,Glob,Grep";

/// How a turn ended.
#[derive(Debug, PartialEq)]
pub enum Turn {
    /// The AI finished, with its last words.
    Done(String),
    Failed(String),
}

/// What a running turn reports.
pub enum Progress {
    Session(String),
    Step(&'static str),
}

pub fn program(config: &BuilderConfig, fallback: Option<&str>) -> PathBuf {
    let command = config.command.as_deref().or(fallback).unwrap_or("claude");
    bricolo_runtime::paths::home_dir()
        .filter(|_| command.starts_with('~'))
        .and_then(|home| expand(command, &home))
        .unwrap_or_else(|| PathBuf::from(command))
}

fn args(config: &BuilderConfig, session: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--restricted",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--permission-mode",
        "acceptEdits",
        "--tools",
        TOOLS,
        "--append-system-prompt",
        GUIDE,
    ]
    .map(String::from)
    .to_vec();
    if let Some(model) = &config.model {
        args.extend(["--model".into(), model.clone()]);
    }
    args.extend([
        "--max-budget-usd".into(),
        format!("{}", config.max_budget_usd),
    ]);
    if let Some(id) = session {
        args.extend(["--resume".into(), id.into()]);
    }
    args
}

/// What the AI is doing, for the person waiting.
fn step(tool: &str, input: &Value) -> &'static str {
    let file = input["file_path"].as_str().unwrap_or_default();
    match tool {
        "Write" | "Edit" if file.ends_with("app.toml") => "Listing what the app needs",
        "Write" | "Edit" => "Writing the app",
        "Read" | "Grep" | "Glob" => "Reading how bricolo works",
        _ => "Working",
    }
}

/// Runs one turn on `prompt`. Dropping the future kills the program.
pub async fn run(
    program: &Path,
    config: &BuilderConfig,
    dir: &Path,
    session: Option<&str>,
    prompt: &str,
    mut progress: impl FnMut(Progress),
) -> Turn {
    let child = Command::new(program)
        .args(args(config, session))
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    let mut child = match child {
        Ok(child) => child,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Turn::Failed("Claude Code is not installed on this computer.".into());
        }
        Err(e) => return Turn::Failed(format!("Cannot start Claude Code: {e}")),
    };
    let (Some(mut stdin), Some(stdout), Some(mut stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Turn::Failed("Cannot talk to Claude Code.".into());
    };
    let work = async {
        let feed = async {
            let _ = stdin.write_all(prompt.as_bytes()).await;
            drop(stdin);
        };
        let complain = async {
            let mut text = Vec::new();
            let _ = stderr.read_to_end(&mut text).await;
            String::from_utf8_lossy(&text).trim().to_string()
        };
        let read = async {
            let mut end = None;
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(event) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                match event["type"].as_str() {
                    Some("system") if event["subtype"] == json!("init") => {
                        if let Some(id) = event["session_id"].as_str() {
                            progress(Progress::Session(id.into()));
                        }
                    }
                    Some("assistant") => {
                        for part in event["message"]["content"].as_array().into_iter().flatten() {
                            if part["type"] == json!("tool_use") {
                                let tool = part["name"].as_str().unwrap_or_default();
                                progress(Progress::Step(step(tool, &part["input"])));
                            }
                        }
                    }
                    Some("result") => end = Some(turn_end(&event)),
                    _ => {}
                }
            }
            end
        };
        let ((), complaint, end) = tokio::join!(feed, complain, read);
        let _ = child.wait().await;
        end.unwrap_or_else(|| {
            let last = complaint.lines().last().unwrap_or_default();
            Turn::Failed(if complaint.contains("unknown option") {
                "This Claude Code is too old. Run `claude update`, then try again.".into()
            } else if last.is_empty() {
                "Claude Code stopped without an answer.".into()
            } else {
                format!("Claude Code stopped: {last}")
            })
        })
    };
    tokio::time::timeout(TURN, work)
        .await
        .unwrap_or_else(|_| Turn::Failed("That took too long, so bricolo stopped it.".into()))
}

fn turn_end(event: &Value) -> Turn {
    let text = event["result"].as_str().unwrap_or_default().trim();
    let subtype = event["subtype"].as_str().unwrap_or_default();
    if subtype == "error_max_budget_usd" {
        return Turn::Failed("This reached the spending limit for one request.".into());
    }
    if event["is_error"] == json!(true) || subtype != "success" {
        let why = if text.is_empty() { subtype } else { text };
        return Turn::Failed(format!("Claude Code reported: {why}"));
    }
    Turn::Done(text.into())
}

/// Whether the AI can be used: `{"ready": bool, "problem": string|null,
/// "fix": command|null}`.
pub async fn ready(program: &Path) -> Value {
    let run = |args: &'static [&'static str]| async move {
        let out = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output();
        tokio::time::timeout(Duration::from_secs(20), out)
            .await
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))?
    };
    let no = |problem: &str, fix: &str| json!({ "ready": false, "problem": problem, "fix": fix });
    let help = match run(&["--help"]).await {
        Ok(out) => out,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return no(
                "Claude Code is not installed on this computer.",
                "npm install -g @anthropic-ai/claude-code",
            );
        }
        Err(e) => {
            return json!({ "ready": false, "problem": format!("Claude Code does not answer: {e}"), "fix": null });
        }
    };
    if !String::from_utf8_lossy(&help.stdout).contains("--restricted") {
        return no("This Claude Code is too old.", "claude update");
    }
    let signed_in = match run(&["auth", "status"]).await {
        Ok(out) => {
            serde_json::from_slice::<Value>(&out.stdout).is_ok_and(|v| v["loggedIn"] == json!(true))
        }
        Err(_) => false,
    };
    if !signed_in {
        return no("Claude Code is not signed in.", "claude auth login");
    }
    json!({ "ready": true, "problem": null, "fix": null })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ai_gets_file_tools_only() {
        let args = args(&BuilderConfig::default(), Some("s1"));
        let after = |flag: &str| {
            let i = args.iter().position(|a| a == flag).unwrap();
            args[i + 1].as_str()
        };
        assert!(args.contains(&"--restricted".into()));
        assert!(args.contains(&"--strict-mcp-config".into()));
        assert_eq!(after("--tools"), "Read,Write,Edit,Glob,Grep");
        assert_eq!(after("--permission-mode"), "acceptEdits");
        assert_eq!(after("--resume"), "s1");
    }

    #[test]
    fn turns_end_in_words_or_a_reason() {
        let end = |v: Value| turn_end(&v);
        assert_eq!(
            end(json!({ "subtype": "success", "is_error": false, "result": " Done. " })),
            Turn::Done("Done.".into())
        );
        assert!(matches!(
            end(json!({ "subtype": "success", "is_error": true, "result": "no" })),
            Turn::Failed(_)
        ));
        assert!(matches!(
            end(json!({ "subtype": "error_max_budget_usd" })),
            Turn::Failed(why) if why.contains("spending limit")
        ));
    }
}
