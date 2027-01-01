//! What a draft app may be: the checks bricolo runs on `app.toml` and
//! `app.lua` before the user sees them, and what the app may reach in
//! words a person can judge.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use bricolo_lua::Limited;
use bricolo_providers::disk::DiskGrant;
use bricolo_runtime::Paths;
use bricolo_runtime::manifest::Manifest;
use serde::{Deserialize, Serialize};

/// The longest script a draft may hold.
const MAX_SOURCE: usize = 64 * 1024;
const MAX_DESCRIPTION: usize = 200;

/// An app's two files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Files {
    pub manifest: String,
    pub source: String,
}

/// One line of what an app may reach.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Access {
    /// The grant, as `Manifest::requested` writes it.
    pub grant: String,
    pub text: String,
    /// Worth a second look: it reads private things, or acts for the user.
    pub care: bool,
}

/// Parses the `<name>.toml` of a limited script: `plugin.toml`'s format
/// without the parts only a plugin has.
pub fn parse(name: Option<&str>, text: &str) -> Result<Manifest, String> {
    let m = Manifest::parse(text)?;
    if let Some(name) = name
        && m.name != name
    {
        return Err(format!("name is {:?}, but the script is {name:?}", m.name));
    }
    if m.wasm.is_some() || !m.settings.is_empty() || !m.settings_ui.is_empty() {
        return Err("a script has no wasm, [settings] or [settings_ui]".into());
    }
    if let Some(i) = m.imports.iter().find(|i| i.contains('/')) {
        return Err(format!("a script cannot import {i:?} from a plugin"));
    }
    Ok(m)
}

fn disk_grants(m: &Manifest) -> Result<Vec<DiskGrant>, String> {
    let home = bricolo_runtime::paths::home_dir().ok_or("there is no home folder")?;
    m.permissions
        .iter()
        .map(|p| DiskGrant::parse(p, &home).ok_or_else(|| format!("bad permission {p:?}")))
        .collect()
}

/// [`bricolo_lua::ReadLimits`] for the node.
pub fn read_limits(name: &str, text: &str) -> Result<Limited, String> {
    let m = parse(Some(name), text)?;
    Ok(Limited {
        capabilities: m.stdlib_imports().map(str::to_string).collect(),
        disk: disk_grants(&m)?,
        shell: m.shell_grant(),
        http: m.http_allow(),
    })
}

/// The real path of `path`, following links in the part that exists.
/// Lowercase, because macOS and Windows ignore case.
fn real(path: &Path) -> PathBuf {
    let found = path
        .ancestors()
        .find_map(|a| Some((a, a.canonicalize().ok()?)));
    let full = match found {
        Some((a, real)) => match path.strip_prefix(a) {
            Ok(rest) if !rest.as_os_str().is_empty() => real.join(rest),
            _ => real,
        },
        None => path.to_path_buf(),
    };
    PathBuf::from(full.to_string_lossy().to_lowercase())
}

/// Checks a draft. The error is written for the AI that has to fix it.
pub fn check(files: &Files, paths: &Paths) -> Result<Manifest, String> {
    let m = parse(None, &files.manifest).map_err(|e| format!("app.toml: {e}"))?;
    let description = m.description.trim();
    if description.is_empty() {
        return Err("app.toml: description is missing".into());
    }
    if description.chars().count() > MAX_DESCRIPTION || description.contains('\n') {
        return Err(format!(
            "app.toml: description must be one line of at most {MAX_DESCRIPTION} characters"
        ));
    }
    // An app that could write here could give itself any access, and the
    // data folder holds this node's keys.
    for grant in disk_grants(&m)? {
        let root = real(&grant.root);
        for own in [&paths.config, &paths.data] {
            let own = real(own);
            if root.starts_with(&own) || own.starts_with(&root) {
                return Err(format!(
                    "app.toml: disk access to {} would include bricolo's own files; ask for a smaller folder",
                    grant.root.display()
                ));
            }
        }
    }
    if files.source.len() > MAX_SOURCE {
        return Err(format!("app.lua is over {} KB", MAX_SOURCE / 1024));
    }
    bricolo_lua::check_syntax(files.source.as_bytes(), "app.lua")?;
    let used = used(&files.source);
    let known: BTreeSet<String> = bricolo_lua::capability_tables()
        .map(|t| t.replace('_', "-"))
        .collect();
    if let Some(u) = used.iter().find(|u| !known.contains(*u)) {
        return Err(format!("app.lua uses bricolo.{u}, which does not exist"));
    }
    let listed: BTreeSet<String> = m.stdlib_imports().map(str::to_string).collect();
    let missing: Vec<&str> = used
        .iter()
        .filter(|u| *u != "log" && !listed.contains(*u))
        .map(String::as_str)
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "app.lua calls {}, which app.toml does not list in imports",
            missing.join(", ")
        ));
    }
    let extra: Vec<&str> = listed
        .iter()
        // `files` watches only folders granted through `disk`.
        .filter(|l| *l != "log" && !(*l == "disk" && used.contains("files")))
        .filter(|l| !used.contains(*l))
        .map(String::as_str)
        .collect();
    if !extra.is_empty() {
        return Err(format!(
            "app.toml asks for {}, which app.lua never calls; remove it",
            extra.join(", ")
        ));
    }
    Ok(m)
}

/// The capabilities `source` names as `bricolo.<name>`, by WIT name. A
/// reading aid only: the node enforces the limits when the script runs.
fn used(source: &str) -> BTreeSet<String> {
    source
        .lines()
        .filter(|l| !l.trim_start().starts_with("--"))
        .flat_map(|l| l.split("bricolo.").skip(1))
        .map(|rest| {
            rest.chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect::<String>()
        })
        .filter(|n| !n.is_empty() && n != "script" && n != "os")
        .map(|n| n.replace('_', "-"))
        .collect()
}

/// What a capability lets an app do, and whether that deserves care.
fn sentence(capability: &str) -> Option<(&'static str, bool)> {
    Some(match capability {
        "timer" => ("Run at set times", false),
        "hotkey" => ("Use a keyboard shortcut", false),
        "kv" => ("Remember its own settings", false),
        "ui" => ("Show controls, values and messages", false),
        "notify" => ("Show notifications", false),
        "tts" => ("Speak out loud", false),
        "audio" => ("Play sounds", false),
        "system" => (
            "See the battery and how long you have been away, and keep this computer awake",
            false,
        ),
        "secrets" => ("Keep its own passwords in this computer's keychain", false),
        "app" => (
            "See which apps are open, open and quit them, and open web pages",
            true,
        ),
        "speech" => ("Turn recordings into text", false),
        "window" => ("See your windows' titles, and move them", true),
        "files" => ("Notice when files change", true),
        "clipboard" => ("Read and change your clipboard", true),
        "selection" => ("Read the text you have selected", true),
        "keyboard" => ("Type and press keys for you", true),
        "mouse" => ("Move and click the mouse for you", true),
        "screen" => ("Take pictures of your screen", true),
        "mic" => ("Record from the microphone", true),
        "camera" => ("Take pictures with the camera", true),
        "accessibility" => ("Read and control other apps' windows", true),
        "process" => ("See and stop running programs", true),
        "device" => (
            "Change the volume, brightness and Wi-Fi, and lock or sleep this computer",
            true,
        ),
        "scripting" => ("Run scripts that control other apps", true),
        "virtual-screen" => ("Run programs on a hidden screen", true),
        "claude-code" => ("Start Claude Code in the folders you allowed for it", true),
        // Shown by what they list, below.
        "disk" | "shell" | "http" | "log" => return None,
        _ => return Some(("Use a part of bricolo this version cannot describe", true)),
    })
}

/// What `m` may reach, the lines that deserve care first.
pub fn access(m: &Manifest) -> Vec<Access> {
    let mut list: Vec<Access> = Vec::new();
    let mut add = |grant: String, text: String, care: bool| {
        if !list.iter().any(|a| a.grant == grant) {
            list.push(Access { grant, text, care });
        }
    };
    for p in &m.permissions {
        let text = match p.strip_prefix("disk:read:") {
            Some(path) => format!("Read what is in {path}"),
            None => format!(
                "Read and change what is in {}",
                p.strip_prefix("disk:").unwrap_or(p)
            ),
        };
        add(p.clone(), text, true);
    }
    if let Some(shell) = &m.shell {
        for p in &shell.allow {
            let text = format!("Run {p}, with any options and with your own access");
            add(format!("shell:{p}"), text, true);
        }
    }
    for e in m.http_allow() {
        let host = e.rsplit_once(':').map_or(e.as_str(), |(h, _)| h);
        let local = ["127.0.0.1", "localhost", "[::1]"].contains(&host);
        let text = if local {
            format!("Talk to {e}, a server on this computer")
        } else {
            format!("Send to and receive from {e} on the internet")
        };
        add(format!("http:{e}"), text, true);
    }
    for c in m.stdlib_imports() {
        if let Some((text, care)) = sentence(c) {
            add(c.to_string(), text.to_string(), care);
        }
    }
    list.sort_by_key(|a| !a.care);
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "name = \"demo\"\nversion = \"0.1.0\"\ndescription = \"Does a thing.\"\n";

    /// The drive an absolute path needs on Windows.
    const DRIVE: &str = if cfg!(windows) { "C:" } else { "" };

    fn run(toml: &str, source: &str) -> Result<Manifest, String> {
        let paths = Paths::new(
            format!("{DRIVE}/home/me/.config/bricolo"),
            format!("{DRIVE}/home/me/.local/share/bricolo"),
        );
        let files = Files {
            manifest: format!("{HEAD}{toml}"),
            source: source.into(),
        };
        check(&files, &paths)
    }

    #[test]
    fn imports_must_match_what_the_script_calls() {
        let ok = "bricolo.ui.toast('x') bricolo.log.info(bricolo.os())";
        assert!(run("imports = [\"ui\"]", ok).is_ok());
        let err = run("imports = []", ok).unwrap_err();
        assert!(err.contains("calls ui"), "{err}");
        let err = run("imports = [\"ui\", \"mic\"]", ok).unwrap_err();
        assert!(err.contains("asks for mic"), "{err}");
        let err = run("", "bricolo.teleport.go()").unwrap_err();
        assert!(err.contains("does not exist"), "{err}");
        assert!(run("", "-- bricolo.shell is not needed").is_ok());
        let ok = "bricolo.claude_code.list()";
        assert!(run("imports = [\"claude-code\"]", ok).is_ok());
        assert!(run("", "local x =").unwrap_err().contains("app.lua:1"));
    }

    #[test]
    fn a_draft_never_reaches_bricolos_own_files() {
        let read = "bricolo.disk.read('x')";
        for (kind, path) in [
            ("disk:", "/"),
            ("disk:read:", "/home/me"),
            ("disk:", "/home/me/.config"),
            ("disk:", "/home/me/.config/bricolo/scripts"),
            ("disk:", "/home/me/.Config/Bricolo/scripts"),
            ("disk:read:", "/home/me/Notes/../.local/share/bricolo"),
        ] {
            let toml = format!("imports = [\"disk\"]\npermissions = [\"{kind}{DRIVE}{path}\"]");
            let err = run(&toml, read).unwrap_err();
            assert!(err.contains("bricolo's own files"), "{path}: {err}");
        }
        let toml = format!("imports = [\"disk\"]\npermissions = [\"disk:{DRIVE}/home/me/Notes\"]");
        assert!(run(&toml, read).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn links_to_bricolos_own_files_are_seen_through() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        std::fs::create_dir_all(&config).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&config, &link).unwrap();
        let files = Files {
            manifest: format!(
                "{HEAD}imports = [\"disk\"]\npermissions = [\"disk:{}\"]",
                link.display()
            ),
            source: "bricolo.disk.read('x')".into(),
        };
        let paths = Paths::new(&config, dir.path().join("data"));
        assert!(check(&files, &paths).is_err());
    }

    #[test]
    fn scripts_have_no_plugin_parts_and_keep_their_name() {
        assert!(parse(Some("demo"), HEAD).is_ok());
        assert!(parse(Some("other"), HEAD).is_err());
        assert!(parse(None, &format!("{HEAD}[settings]\na = 1")).is_err());
        assert!(parse(None, &format!("{HEAD}imports = [\"voice/inbox\"]")).is_err());
    }

    #[test]
    fn every_capability_has_a_sentence() {
        for c in bricolo_providers::CAPABILITIES {
            if let Some((text, _)) = sentence(c) {
                assert!(!text.contains("cannot describe"), "{c}");
            }
        }
    }

    #[test]
    fn access_lists_the_careful_lines_first() {
        let m = parse(
            None,
            &format!(
                "{HEAD}imports = [\"timer\", \"http\", \"clipboard\"]\n[http]\nallow = [\"127.0.0.1:8801\", \"a.example:443\"]"
            ),
        )
        .unwrap();
        let list = access(&m);
        let texts: Vec<&str> = list.iter().map(|a| a.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "Talk to 127.0.0.1:8801, a server on this computer",
                "Send to and receive from a.example:443 on the internet",
                "Read and change your clipboard",
                "Run at set times",
            ]
        );
    }
}
