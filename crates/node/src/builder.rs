//! Apps the user asks for in the hub. An AI writes a draft: a script and
//! the `<name>.toml` that limits it. The node checks the draft, shows what
//! it may reach, installs it when the user says yes, and can put back what
//! was there before. The AI never installs anything ([`agent`]), and the
//! limits it wrote are the ones the node enforces.
//!
//! Each request is `<data>/builds/<id>.json`, and its draft is the folder
//! `<data>/builds/<id>/`, the only one the AI sees. See docs/ask.md.

mod agent;
pub mod check;
#[cfg(all(test, unix))]
mod tests;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bricolo_lua::{Scripts, State as ScriptState, caller_name, limits_file};
use bricolo_providers::log::Level;
use bricolo_runtime::node_config::BuilderConfig;
use bricolo_runtime::{Paths, Runtime};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Notify, watch};

use agent::{Progress, Turn};
use check::{Access, Files};

/// The longest request or reply.
const MAX_TEXT: usize = 4000;
/// Requests the AI may work on at once.
const MAX_WORKING: usize = 2;
/// How often the AI may fix one draft before the user is told it failed.
const MAX_FIXES: u32 = 3;
/// How long a new app must run before it counts as added.
const TRIAL: Duration = Duration::from_millis(1500);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// The AI is writing.
    Working,
    /// The AI asked something, or said why it can't build this.
    Asking,
    /// A checked draft waits for the user's yes.
    Ready,
    /// Being installed.
    Adding,
    /// Installed.
    Added,
    Failed,
    /// Undone back to nothing.
    Removed,
}

/// A checked draft.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Draft {
    name: String,
    description: String,
    access: Vec<Access>,
    files: Files,
    /// The installed app the AI started from, `None` for a new one. The
    /// draft installs only while that is still what is on disk.
    base: Option<Files>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Build {
    id: String,
    /// What the user first asked for.
    request: String,
    state: State,
    /// What the AI is doing now.
    step: String,
    /// The AI's last words, or what went wrong.
    message: String,
    /// The Claude Code session to go on with.
    session: Option<String>,
    /// Counts drafts, so a yes is for the one the user saw.
    rev: u32,
    draft: Option<Draft>,
    /// The installed app's name and files.
    app: Option<(String, Files)>,
    /// What each install replaced, newest last.
    previous: Vec<Option<Files>>,
    fixes: u32,
    /// Off Home; kept because its app is installed.
    closed: bool,
    started: u64,
    updated: u64,
}

impl Build {
    /// What the hub draws. The code stays out: `ask-code` answers it.
    fn view(&self) -> Value {
        let had: Vec<String> = self
            .app
            .iter()
            .filter_map(|(name, files)| check::parse(Some(name), &files.manifest).ok())
            .flat_map(|m| m.requested())
            .collect();
        let draft = self.draft.as_ref().map(|d| {
            let access: Vec<Value> = d
                .access
                .iter()
                .map(|a| {
                    json!({
                        "text": a.text,
                        "care": a.care,
                        "new": self.app.is_some() && !had.contains(&a.grant),
                    })
                })
                .collect();
            json!({ "name": d.name, "description": d.description, "access": access })
        });
        json!({
            "id": self.id,
            "request": self.request,
            "state": self.state,
            "step": self.step,
            "message": self.message,
            "rev": self.rev,
            "draft": draft,
            "app": self.app.as_ref().map(|(name, _)| name),
            "can_undo": self.app.is_some() && !self.previous.is_empty(),
            "closed": self.closed,
            "started": self.started,
            "updated": self.updated,
        })
    }
}

pub struct Builder {
    paths: Paths,
    config: BuilderConfig,
    program: PathBuf,
    builds: Mutex<BTreeMap<String, Build>>,
    /// Wakes the task of a working build to stop it.
    running: Mutex<BTreeMap<String, Arc<Notify>>>,
    /// One install or undo at a time.
    installing: tokio::sync::Mutex<()>,
    changed: watch::Sender<u64>,
}

fn now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

/// Writes through a temporary file, so a reader never sees half of one.
fn write(path: &Path, text: &str) -> Result<(), String> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn remove(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("cannot remove {}: {e}", path.display()))
        }
        _ => Ok(()),
    }
}

/// A plain file's text, `None` when there is none.
fn read(path: &Path) -> Result<Option<String>, String> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        Ok(m) if !m.is_file() => return Err(format!("{} is not a file", path.display())),
        Ok(_) => {}
    }
    std::fs::read_to_string(path)
        .map(Some)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// What the AI should know about this computer, from the node's status.
pub fn facts(status: &Value) -> String {
    let mut out = format!("System: {}\n", std::env::consts::OS);
    let list = |key: &str| status[key].as_array().cloned().unwrap_or_default();
    let mut names = Vec::new();
    let mut chords = Vec::new();
    for a in list("plugins").into_iter().chain(list("scripts")) {
        names.extend(a["name"].as_str().map(str::to_string));
        for c in a["hotkeys"]
            .as_object()
            .into_iter()
            .flat_map(|h| h.values())
        {
            chords.extend(c.as_str().map(str::to_string));
        }
    }
    let or_none = |l: Vec<String>| match l.is_empty() {
        true => "none".to_string(),
        false => l.join(", "),
    };
    out += &format!("App names already taken: {}\n", or_none(names));
    out += &format!("Keyboard shortcuts already used: {}\n", or_none(chords));
    let sidecars = list("sidecars")
        .iter()
        .filter(|s| ["ready", "asleep"].contains(&s["state"].as_str().unwrap_or_default()))
        .map(|s| {
            format!(
                "{} on 127.0.0.1:{}",
                s["name"].as_str().unwrap_or("?"),
                s["port"]
            )
        })
        .collect();
    out += &format!("Sidecars ready to call: {}", or_none(sidecars));
    out
}

fn checked_text(text: &str) -> Result<&str, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Say what you want first.".into());
    }
    if text.chars().count() > MAX_TEXT {
        return Err(format!(
            "That is over {MAX_TEXT} characters. Say it shorter."
        ));
    }
    Ok(text)
}

impl Builder {
    pub fn load(paths: &Paths, runtime: &Runtime, changed: watch::Sender<u64>) -> Arc<Self> {
        let node = runtime.node_config();
        let mut builds = BTreeMap::new();
        for entry in std::fs::read_dir(paths.builds_dir())
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let build = std::fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|b| serde_json::from_slice::<Build>(&b).map_err(|e| e.to_string()));
            match build {
                Ok(mut b) => {
                    if matches!(b.state, State::Working | State::Adding) {
                        b.state = State::Failed;
                        b.message = "bricolo restarted while this was running.".into();
                    }
                    builds.insert(b.id.clone(), b);
                }
                Err(e) => tracing::warn!("skipping {}: {e}", path.display()),
            }
        }
        Arc::new(Self {
            paths: paths.clone(),
            config: node.builder.clone(),
            program: agent::program(&node.builder, node.claude_code.command.as_deref()),
            builds: Mutex::new(builds),
            running: Mutex::default(),
            installing: tokio::sync::Mutex::default(),
            changed,
        })
    }

    /// Every request, the newest first.
    pub fn view(&self) -> Value {
        let builds = self.builds.lock().unwrap();
        builds.values().rev().map(Build::view).collect()
    }

    pub async fn ai(&self) -> Value {
        agent::ready(&self.program).await
    }

    fn file(&self, id: &str) -> PathBuf {
        self.paths.builds_dir().join(format!("{id}.json"))
    }

    /// The draft's folder, the only one the AI sees.
    fn folder(&self, id: &str) -> PathBuf {
        self.paths.builds_dir().join(id)
    }

    fn get(&self, id: &str) -> Result<Build, String> {
        let builds = self.builds.lock().unwrap();
        builds
            .get(id)
            .cloned()
            .ok_or_else(|| "That request is gone.".into())
    }

    /// Changes one build, saves it and tells the hub.
    fn update<T>(
        &self,
        id: &str,
        change: impl FnOnce(&mut Build) -> Result<T, String>,
    ) -> Result<T, String> {
        let done = {
            let mut builds = self.builds.lock().unwrap();
            let build = builds.get_mut(id).ok_or("That request is gone.")?;
            let done = change(build)?;
            build.updated = now().as_secs();
            let saved = serde_json::to_string_pretty(build)
                .map_err(|e| e.to_string())
                .and_then(|text| write(&self.file(id), &text));
            if let Err(e) = saved {
                tracing::error!("{e}");
            }
            done
        };
        self.changed.send_modify(|v| *v += 1);
        Ok(done)
    }

    fn set(&self, id: &str, change: impl FnOnce(&mut Build)) {
        let _ = self.update(id, |b| {
            change(b);
            Ok(())
        });
    }

    /// The app's files in `scripts/`. An app of this kind has both.
    fn on_disk(&self, name: &str) -> Result<Option<Files>, String> {
        let dir = self.paths.scripts_dir();
        let source = read(&dir.join(caller_name(name)))?;
        let manifest = read(&limits_file(&dir, name))?;
        match (source, manifest) {
            (None, None) => Ok(None),
            (Some(source), Some(manifest)) => Ok(Some(Files { manifest, source })),
            _ => Err(format!("There is already an app named {name}.")),
        }
    }

    /// Makes `scripts/` hold `files` for `name`. The limits go in before
    /// the script and come out after it, so the script is never there
    /// without them, which would mean trusted.
    fn put(&self, name: &str, files: Option<&Files>) -> Result<(), String> {
        let dir = self.paths.scripts_dir();
        let (script, limits) = (dir.join(caller_name(name)), limits_file(&dir, name));
        match files {
            Some(f) => {
                write(&limits, &f.manifest)?;
                write(&script, &f.source)
            }
            None => {
                remove(&script)?;
                remove(&limits)
            }
        }
    }

    async fn restart(&self, scripts: &Scripts, name: &str, files: Option<&Files>) {
        match files {
            Some(_) => scripts.reload(name).await,
            None => scripts.remove(name).await,
        }
    }

    // Asking

    pub fn ask(self: &Arc<Self>, text: &str, facts: String) -> Result<Value, String> {
        let text = checked_text(text)?;
        self.room()?;
        let t = now();
        let id = format!("b{}", t.as_micros());
        let folder = self.folder(&id);
        write_reference(&folder).map_err(|e| format!("cannot write {}: {e}", folder.display()))?;
        let build = Build {
            id: id.clone(),
            request: text.into(),
            state: State::Asking,
            step: String::new(),
            message: String::new(),
            session: None,
            rev: 0,
            draft: None,
            app: None,
            previous: Vec::new(),
            fixes: 0,
            closed: false,
            started: t.as_secs(),
            updated: t.as_secs(),
        };
        self.builds.lock().unwrap().insert(id.clone(), build);
        self.begin(&id, format!("{facts}\n\nBuild this app:\n{text}"), 0)?;
        Ok(json!({ "id": id }))
    }

    pub fn reply(self: &Arc<Self>, id: &str, text: &str, facts: String) -> Result<Value, String> {
        let text = checked_text(text)?;
        self.room()?;
        let build = self.get(id)?;
        let folder = self.folder(id);
        write_reference(&folder).map_err(|e| format!("cannot write {}: {e}", folder.display()))?;
        let mut prompt = format!("{facts}\n\n");
        if let Some((name, _)) = &build.app {
            prompt += &format!(
                "The app is installed as {name}. app.lua and app.toml hold what runs now. Keep the name.\n\n"
            );
            // A draft that waits for a yes is what the user sees; else
            // start from the installed app, with the user's own edits.
            if build.state != State::Ready {
                let files = self
                    .on_disk(name)?
                    .ok_or_else(|| format!("{name} is no longer installed."))?;
                self.write_draft(id, &files)?;
            }
        }
        self.begin(id, format!("{prompt}The user says:\n{text}"), 0)?;
        Ok(json!({ "id": id }))
    }

    fn room(&self) -> Result<(), String> {
        if self.running.lock().unwrap().len() >= MAX_WORKING {
            return Err("Claude is already busy with two requests. Wait for one to finish.".into());
        }
        Ok(())
    }

    fn read_draft(&self, id: &str) -> Result<Option<Files>, String> {
        let folder = self.folder(id);
        let source = read(&folder.join("app.lua"))?;
        let manifest = read(&folder.join("app.toml"))?;
        match (source, manifest) {
            (None, None) => Ok(None),
            (Some(source), Some(manifest)) => Ok(Some(Files { manifest, source })),
            (None, _) => Err("app.lua is missing".into()),
            (_, None) => Err("app.toml is missing".into()),
        }
    }

    fn write_draft(&self, id: &str, files: &Files) -> Result<(), String> {
        let folder = self.folder(id);
        write(&folder.join("app.lua"), &files.source)?;
        write(&folder.join("app.toml"), &files.manifest)
    }

    /// Starts the AI on `prompt`, unless it already works on this.
    fn begin(self: &Arc<Self>, id: &str, prompt: String, fixes: u32) -> Result<(), String> {
        self.update(id, |b| {
            if matches!(b.state, State::Working | State::Adding) {
                return Err("Claude is still working on this.".into());
            }
            b.state = State::Working;
            b.step = "Starting Claude".into();
            b.message.clear();
            b.fixes = fixes;
            b.closed = false;
            Ok(())
        })?;
        let stop = Arc::new(Notify::new());
        self.running.lock().unwrap().insert(id.into(), stop.clone());
        let (me, id) = (self.clone(), id.to_string());
        tokio::spawn(async move {
            tokio::select! {
                () = me.work(&id, prompt) => {}
                () = stop.notified() => me.set(&id, |b| {
                    b.state = State::Failed;
                    b.message = "Stopped.".into();
                }),
            }
            // A newer run may have started since this one reported its end.
            let mut running = me.running.lock().unwrap();
            if running.get(&id).is_some_and(|s| Arc::ptr_eq(s, &stop)) {
                running.remove(&id);
            }
        });
        Ok(())
    }

    /// Turns until the draft passes the checks, the AI asks something, or
    /// it runs out of tries.
    async fn work(&self, id: &str, mut prompt: String) {
        let folder = self.folder(id);
        let before = self.read_draft(id).ok().flatten();
        loop {
            let session = self.get(id).ok().and_then(|b| b.session);
            let turn = agent::run(
                &self.program,
                &self.config,
                &folder,
                session.as_deref(),
                &prompt,
                |p| match p {
                    Progress::Session(s) => self.set(id, |b| b.session = Some(s)),
                    Progress::Step(s) => {
                        if self.get(id).is_ok_and(|b| b.step != s) {
                            self.set(id, |b| b.step = s.into());
                        }
                    }
                },
            )
            .await;
            let words = match turn {
                Turn::Done(words) => words,
                Turn::Failed(why) => {
                    self.set(id, |b| {
                        b.state = State::Failed;
                        b.message = why;
                    });
                    return;
                }
            };
            let problem = match self.read_draft(id) {
                // Nothing new to show: the AI has something to say instead.
                Ok(files) if files == before => {
                    self.set(id, |b| {
                        b.state = match b.draft {
                            // The draft the user was shown still stands.
                            Some(_) => State::Ready,
                            None => State::Asking,
                        };
                        b.message = words;
                    });
                    return;
                }
                Ok(None) => "app.lua and app.toml are gone".into(),
                Ok(Some(files)) => match self.draft(id, files) {
                    Ok(draft) => {
                        self.set(id, |b| {
                            b.state = State::Ready;
                            b.message = words;
                            b.rev += 1;
                            b.draft = Some(draft);
                        });
                        return;
                    }
                    Err(e) => e,
                },
                Err(e) => e,
            };
            tracing::info!(build = id, "draft refused: {problem}");
            let fixes = self
                .update(id, |b| {
                    b.fixes += 1;
                    b.step = "Fixing a problem bricolo found".into();
                    Ok(b.fixes)
                })
                .unwrap_or(u32::MAX);
            if fixes > MAX_FIXES {
                self.set(id, |b| {
                    b.state = State::Failed;
                    b.message = format!("Claude could not get this right: {problem}");
                });
                return;
            }
            prompt = format!(
                "bricolo checked the draft and refused it:\n{problem}\n\nFix the files, then say again what the app does."
            );
        }
    }

    /// Checks the AI's files and says what they may reach.
    fn draft(&self, id: &str, files: Files) -> Result<Draft, String> {
        let m = check::check(&files, &self.paths)?;
        let build = self.get(id)?;
        let base = self.on_disk(&m.name);
        let base = match &build.app {
            Some((name, _)) if *name != m.name => {
                return Err(format!("app.toml: keep the name {name:?}"));
            }
            Some(_) => base?,
            None if matches!(base, Ok(None)) => None,
            None => {
                return Err(format!(
                    "app.toml: the name {:?} is taken; pick another",
                    m.name
                ));
            }
        };
        Ok(Draft {
            access: check::access(&m),
            description: m.description.trim().into(),
            name: m.name,
            files,
            base,
        })
    }

    // After the user's answer

    /// Installs the draft the user saw, and watches it start. One that
    /// fails is taken out again and goes back to the AI; its next draft
    /// needs a yes of its own.
    pub async fn add(
        self: &Arc<Self>,
        scripts: &Scripts,
        runtime: &Runtime,
        id: &str,
        rev: u32,
    ) -> Result<Value, String> {
        let _one = self.installing.lock().await;
        let draft = self.update(id, |b| match (&b.draft, b.state) {
            (Some(d), State::Ready) if b.rev == rev => {
                let draft = d.clone();
                b.state = State::Adding;
                Ok(draft)
            }
            _ => Err("This changed since you looked. Check it again.".into()),
        })?;
        let name = draft.name.clone();
        let failed = |why: String| {
            self.set(id, |b| {
                b.state = State::Ready;
                b.message = why.clone();
            });
            why
        };
        // Checked again: a grant's folder may be a link by now.
        check::check(&draft.files, &self.paths).map_err(failed)?;
        if self.on_disk(&name).map_err(failed)? != draft.base {
            return Err(failed(format!(
                "{name} changed on disk since Claude wrote this. Ask for the change again."
            )));
        }
        let since = now().as_millis() as u64;
        if let Err(e) = self.put(&name, Some(&draft.files)) {
            let _ = self.put(&name, draft.base.as_ref());
            return Err(failed(e));
        }
        self.restart(scripts, &name, Some(&draft.files)).await;
        tokio::time::sleep(TRIAL).await;
        let info = scripts.script_status(&name).await;
        let problem = match &info {
            Some(i) if i.state == ScriptState::Disabled => None,
            Some(i) if i.state == ScriptState::Running && i.restarts == 0 => i.error.clone(),
            Some(i) => Some(i.error.clone().unwrap_or_else(|| "it stopped".into())),
            None => Some("it did not start".into()),
        };
        let Some(problem) = problem else {
            self.set(id, |b| {
                b.state = State::Added;
                b.previous.push(draft.base.clone());
                b.app = Some((name.clone(), draft.files.clone()));
                b.draft = None;
            });
            tracing::info!(build = id, app = %name, "added");
            return Ok(json!({ "added": name }));
        };
        tracing::warn!(build = id, app = %name, "taken out again: {problem}");
        if let Err(e) = self.put(&name, draft.base.as_ref()) {
            tracing::error!("{e}");
        }
        self.restart(scripts, &name, draft.base.as_ref()).await;
        let logs: Vec<String> = runtime
            .recent_logs(Some(&caller_name(&name)), 30)
            .into_iter()
            .filter(|l| l.ts_ms >= since && matches!(l.level, Level::Warn | Level::Error))
            .map(|l| l.message)
            .collect();
        let fixes = self.get(id)?.fixes + 1;
        self.set(id, |b| {
            b.state = State::Failed;
            b.draft = None;
            b.message = format!("It did not start, so bricolo took it out again: {problem}");
        });
        if fixes <= MAX_FIXES && self.room().is_ok() {
            let prompt = format!(
                "The app failed when it started, so it was taken out again:\n{problem}\n{}\n\nFix the files, then say again what the app does.",
                logs.join("\n")
            );
            self.begin(id, prompt, fixes)?;
            return Ok(json!({ "fixing": name }));
        }
        Err(problem)
    }

    pub async fn undo(&self, scripts: &Scripts, id: &str) -> Result<Value, String> {
        let _one = self.installing.lock().await;
        let build = self.get(id)?;
        let Some((name, files)) = build.app else {
            return Err("There is nothing to undo.".into());
        };
        let Some(before) = build.previous.last().cloned() else {
            return Err("There is nothing to undo.".into());
        };
        if matches!(build.state, State::Working | State::Adding) {
            return Err("Claude is still working on this.".into());
        }
        match self.on_disk(&name)? {
            Some(now) if now != files => {
                return Err(format!(
                    "You changed {name} by hand since. Undo would lose that, so bricolo left it alone."
                ));
            }
            _ => {}
        }
        self.put(&name, before.as_ref())?;
        self.restart(scripts, &name, before.as_ref()).await;
        self.set(id, |b| {
            b.previous.pop();
            b.draft = None;
            b.fixes = 0;
            b.message.clear();
            match before {
                Some(files) => {
                    b.state = State::Added;
                    b.app = Some((name.clone(), files));
                    b.message = "Back to the version before.".into();
                }
                None => {
                    b.state = State::Removed;
                    b.app = None;
                }
            }
        });
        tracing::info!(build = id, app = %name, "undone");
        Ok(json!({ "undone": name }))
    }

    pub fn stop(&self, id: &str) -> Result<Value, String> {
        match self.running.lock().unwrap().get(id) {
            Some(stop) => {
                stop.notify_one();
                Ok(json!({ "stopping": id }))
            }
            None => Err("Claude is not working on this.".into()),
        }
    }

    /// Takes a request off Home. Without an app it is deleted; with one it
    /// stays, so the app can still be changed or undone.
    pub fn close(&self, id: &str) -> Result<Value, String> {
        let build = self.get(id)?;
        if matches!(build.state, State::Working | State::Adding) {
            return Err("Claude is still working on this. Stop it first.".into());
        }
        if build.app.is_some() {
            self.set(id, |b| {
                b.closed = true;
                b.draft = None;
                b.state = State::Added;
            });
            return Ok(json!({ "closed": id }));
        }
        self.builds.lock().unwrap().remove(id);
        remove(&self.file(id))?;
        let _ = std::fs::remove_dir_all(self.folder(id));
        self.changed.send_modify(|v| *v += 1);
        Ok(json!({ "closed": id }))
    }

    pub fn code(&self, id: &str) -> Result<Value, String> {
        let build = self.get(id)?;
        let files = build
            .draft
            .map(|d| d.files)
            .or(build.app.map(|(_, files)| files))
            .ok_or("There is no code yet.")?;
        Ok(json!({ "source": files.source, "limits": files.manifest }))
    }

    /// Stops the AI everywhere, for the node's shutdown.
    pub fn shutdown(&self) {
        for stop in self.running.lock().unwrap().values() {
            stop.notify_one();
        }
    }
}

/// What the AI reads: the parts of the create-bricolo-app skill about
/// scripts. Written before each turn the user starts, so an updated node
/// brings its new version.
fn write_reference(folder: &Path) -> std::io::Result<()> {
    let to = folder.join("reference");
    std::fs::create_dir_all(to.join("examples"))?;
    for (rel, text) in crate::skill::files() {
        let name = match rel.strip_prefix("references/") {
            Some(n) if n == "scripts-lua.md" || n == "capabilities.md" => n,
            Some(_) => continue,
            None if rel.starts_with("examples/") => rel,
            None => continue,
        };
        std::fs::write(to.join(name), text)?;
    }
    Ok(())
}
