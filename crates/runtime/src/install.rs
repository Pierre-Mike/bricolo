//! `bricolo install`, `bricolo check` and `bricolo uninstall`: validate a plugin or a set
//! of scripts, then copy it under `plugins/` or `scripts/` and record its
//! source and hash (and, for a plugin, its grants).
//!
//! A source is a built plugin folder, a `.lua` file, a folder of scripts,
//! a bundle file from `bricolo pack`, or a GitHub release (see [`resolve`]).

use std::path::{Path, PathBuf};

use bricolo_providers::kv::write_atomic;
use serde::Serialize;

use crate::bundle::{self, Files, PLUGIN_SUFFIX, SCRIPTS_SUFFIX};
use crate::engine::WasmEngine;
use crate::error::{Error, Result};
use crate::github::{GitHub, Release};
use crate::lock::{Lock, LockEntry, ScriptEntry, sha256_hex};
use crate::manifest::Manifest;
use crate::paths::Paths;
use crate::permissions::Permissions;
use crate::source::{GitHubRef, Source};

/// A checked plugin, ready to install.
#[derive(Debug, Serialize)]
pub struct Plan {
    pub name: String,
    pub version: String,
    pub source: String,
    pub sha256: String,
    /// Capabilities to approve: imports, then extra permissions.
    pub requested: Vec<String>,
    /// What the component actually imports.
    pub imports: Vec<String>,
    #[serde(skip)]
    pub manifest: Manifest,
    #[serde(skip)]
    pub wasm: Vec<u8>,
}

/// Scripts to copy into `scripts/`: one `.lua` file or a bundle.
#[derive(Debug, Serialize)]
pub struct ScriptPlan {
    /// The lock key: the file's or the bundle's name.
    pub name: String,
    pub version: String,
    pub source: String,
    pub sha256: String,
    /// The scripts that run: the `.lua` files at the bundle root.
    pub scripts: Vec<String>,
    #[serde(skip)]
    pub files: Files,
}

/// One thing a source holds. A command handles a few at most, so the
/// size difference between the variants doesn't matter.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Package {
    Plugin(Plan),
    Scripts(ScriptPlan),
}

impl Package {
    pub fn name(&self) -> &str {
        match self {
            Package::Plugin(p) => &p.name,
            Package::Scripts(s) => &s.name,
        }
    }

    pub fn sha256(&self) -> &str {
        match self {
            Package::Plugin(p) => &p.sha256,
            Package::Scripts(s) => &s.sha256,
        }
    }
}

/// What a source resolved to. A GitHub source carries the release tag.
#[derive(Debug)]
pub struct Resolved {
    pub source: Source,
    pub packages: Vec<Package>,
}

/// Finds the component: the manifest's `wasm` path (a fresh build), else
/// `plugin.wasm` in the folder (a prebuilt release).
pub fn wasm_path(src: &Path, manifest: &Manifest) -> Result<PathBuf> {
    let built = manifest.wasm.as_ref().map(|rel| src.join(rel));
    let candidates = built.iter().cloned().chain([src.join("plugin.wasm")]);
    if let Some(found) = candidates.into_iter().find(|p| p.is_file()) {
        return Ok(found);
    }
    Err(Error::Invalid(match built {
        Some(path) => format!(
            "{} does not exist; build the plugin first \
             (cargo build --target wasm32-wasip2 --release)",
            path.display()
        ),
        None => format!(
            "{} has no plugin.wasm and plugin.toml sets no wasm path",
            src.display()
        ),
    }))
}

/// Reads and checks the plugin in `src` without changing anything.
pub fn plan(engine: &WasmEngine, src: &Path) -> Result<Plan> {
    let manifest = Manifest::load(&src.join("plugin.toml"))?;
    let path = wasm_path(src, &manifest)?;
    let wasm = std::fs::read(&path).map_err(|e| Error::io(&path, e))?;
    let source = src.canonicalize().unwrap_or_else(|_| src.to_path_buf());
    plan_parts(engine, manifest, wasm, format!("path:{}", source.display()))
}

/// Checks a manifest and its component, from a folder or a bundle.
pub fn plan_parts(
    engine: &WasmEngine,
    manifest: Manifest,
    wasm: Vec<u8>,
    source: String,
) -> Result<Plan> {
    let checked = engine
        .check(&manifest, &wasm)
        .map_err(|e| Error::Invalid(format!("{}: {e}", manifest.name)))?;
    Ok(Plan {
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        source,
        sha256: sha256_hex(&wasm),
        requested: manifest.requested(),
        imports: checked.imports,
        manifest,
        wasm,
    })
}

pub fn script_plan(name: &str, version: &str, source: String, files: Files) -> Result<ScriptPlan> {
    if !bundle::valid_script_name(name) {
        return Err(Error::Invalid(format!(
            "{name:?} must be letters, digits, dashes and underscores"
        )));
    }
    let scripts = bundle::script_names(&files)?;
    Ok(ScriptPlan {
        name: name.to_string(),
        version: version.to_string(),
        source,
        sha256: bundle::content_hash(&files),
        scripts,
        files,
    })
}

/// Reads and checks everything `source` holds, without installing it.
/// `only` keeps the plugin or script bundle with that name.
///
/// - A folder with `plugin.toml` is a built plugin.
/// - Another folder is a scripts bundle named after the folder.
/// - `<name>.lua`, `<name>.rhplugin.tar.gz` and `<name>.rhscripts.tar.gz`
///   are a script, a plugin bundle and a scripts bundle.
/// - `github:owner/repo[@tag]` is every bundle in that release (the latest
///   without a tag). A release with plain `plugin.toml` and `plugin.wasm`
///   assets is one plugin.
pub fn resolve(
    engine: &WasmEngine,
    github: &GitHub,
    source: &Source,
    only: Option<&str>,
) -> Result<Resolved> {
    match source {
        Source::Path(path) => {
            let packages = resolve_path(engine, path)?
                .into_iter()
                .filter(|p| only.is_none_or(|o| p.name() == o))
                .collect::<Vec<_>>();
            if packages.is_empty() {
                return Err(Error::Invalid(format!(
                    "{} does not hold {}",
                    path.display(),
                    only.unwrap_or("anything to install")
                )));
            }
            let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
            Ok(Resolved {
                source: Source::Path(canonical),
                packages,
            })
        }
        Source::GitHub(repo) => {
            let release = github.release(repo)?;
            resolve_release(engine, github, repo, &release, only)
        }
        Source::Peer { .. } => Err(Error::Invalid(format!(
            "{source} comes from another node; `bricolo install {source}` fetches it \
             through the running node's mesh"
        ))),
    }
}

fn resolve_path(engine: &WasmEngine, path: &Path) -> Result<Vec<Package>> {
    let canonical = path.canonicalize().map_err(|e| Error::io(path, e))?;
    let source = format!("path:{}", canonical.display());
    let file_name = canonical
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if canonical.is_dir() {
        if canonical.join("plugin.toml").is_file() {
            return Ok(vec![Package::Plugin(plan(engine, &canonical)?)]);
        }
        let files = bundle::read_scripts_dir(&canonical)?;
        if files.is_empty() {
            return Err(Error::Invalid(format!(
                "{} has no plugin.toml and no .lua files",
                path.display()
            )));
        }
        let plan = script_plan(&file_name, "local", source, files)?;
        return Ok(vec![Package::Scripts(plan)]);
    }
    let read = || std::fs::read(&canonical).map_err(|e| Error::io(&canonical, e));
    if file_name.ends_with(PLUGIN_SUFFIX) {
        let (manifest, wasm) = bundle::plugin_parts(&bundle::unpack(&read()?)?)?;
        return Ok(vec![Package::Plugin(plan_parts(
            engine, manifest, wasm, source,
        )?)]);
    }
    if let Some(name) = file_name.strip_suffix(SCRIPTS_SUFFIX) {
        let files = bundle::unpack(&read()?)?;
        return Ok(vec![Package::Scripts(script_plan(
            name, "local", source, files,
        )?)]);
    }
    if let Some(name) = file_name.strip_suffix(".lua") {
        let files = Files::from([(file_name.clone(), read()?)]);
        return Ok(vec![Package::Scripts(script_plan(
            name, "local", source, files,
        )?)]);
    }
    Err(Error::Invalid(format!(
        "{} is not a plugin folder, a scripts folder, a .lua file or a bundle \
         ({PLUGIN_SUFFIX}, {SCRIPTS_SUFFIX})",
        path.display()
    )))
}

/// The packages in one release. Each bundle is downloaded and checked.
pub fn resolve_release(
    engine: &WasmEngine,
    github: &GitHub,
    repo: &GitHubRef,
    release: &Release,
    only: Option<&str>,
) -> Result<Resolved> {
    let pinned = repo.at(&release.tag_name);
    let source = pinned.to_string();
    let wanted = |name: &str| only.is_none_or(|o| o == name);
    let mut packages = Vec::new();
    for asset in &release.assets {
        if let Some(name) = asset.name.strip_suffix(PLUGIN_SUFFIX) {
            if !wanted(name) {
                continue;
            }
            let files = bundle::unpack(&github.download(asset)?)?;
            let (manifest, wasm) = bundle::plugin_parts(&files)?;
            if manifest.name != name {
                return Err(Error::Invalid(format!(
                    "{} holds plugin {:?}; the asset must be named {}{PLUGIN_SUFFIX}",
                    asset.name, manifest.name, manifest.name
                )));
            }
            let plan = plan_parts(engine, manifest, wasm, source.clone())?;
            packages.push(Package::Plugin(plan));
        } else if let Some(name) = asset.name.strip_suffix(SCRIPTS_SUFFIX) {
            if !wanted(name) {
                continue;
            }
            let files = bundle::unpack(&github.download(asset)?)?;
            let plan = script_plan(name, &release.tag_name, source.clone(), files)?;
            packages.push(Package::Scripts(plan));
        }
    }
    if packages.is_empty()
        && let (Some(toml), Some(wasm)) =
            (release.asset("plugin.toml"), release.asset("plugin.wasm"))
    {
        let text = String::from_utf8(github.download(toml)?)
            .map_err(|_| Error::Invalid("plugin.toml is not UTF-8".into()))?;
        let manifest =
            Manifest::parse(&text).map_err(|e| Error::Invalid(format!("plugin.toml: {e}")))?;
        if wanted(&manifest.name) {
            let plan = plan_parts(engine, manifest, github.download(wasm)?, source.clone())?;
            packages.push(Package::Plugin(plan));
        }
    }
    if packages.is_empty() {
        let names: Vec<&str> = release.assets.iter().map(|a| a.name.as_str()).collect();
        let what = match only {
            Some(name) => format!("{name}{PLUGIN_SUFFIX} or {name}{SCRIPTS_SUFFIX}"),
            None => format!("a {PLUGIN_SUFFIX} or {SCRIPTS_SUFFIX} asset"),
        };
        return Err(Error::Fetch(format!(
            "{source} has no {what}; its assets: {}",
            if names.is_empty() {
                "none".into()
            } else {
                names.join(", ")
            }
        )));
    }
    Ok(Resolved {
        source: Source::GitHub(pinned),
        packages,
    })
}

/// Capabilities in `plan` that `permissions.toml` does not grant yet.
pub fn new_requests(paths: &Paths, plan: &Plan) -> Result<Vec<String>> {
    Ok(Permissions::load(&paths.permissions_toml())?.missing(&plan.manifest))
}

/// Records the hash and grants, then writes the plugin files. The lock goes
/// first, so a running node that sees the new `plugin.wasm` finds its hash.
pub fn apply(paths: &Paths, plan: &Plan) -> Result<PathBuf> {
    write_plugin(paths, plan, true)
}

/// Like [`apply`], but leaves `permissions.toml` alone. A plugin that asks
/// for something not granted yet is refused at start until you approve it.
pub fn apply_ungranted(paths: &Paths, plan: &Plan) -> Result<PathBuf> {
    write_plugin(paths, plan, false)
}

fn write_plugin(paths: &Paths, plan: &Plan, grant: bool) -> Result<PathBuf> {
    let mut lock = Lock::load(&paths.lock_file())?;
    lock.plugins.insert(
        plan.name.clone(),
        LockEntry {
            source: plan.source.clone(),
            version: plan.version.clone(),
            sha256: plan.sha256.clone(),
        },
    );
    lock.save(&paths.lock_file())?;
    if grant {
        grant_all(paths, &plan.manifest)?;
    }
    let dir = paths.plugin_dir(&plan.name);
    for (rel, bytes) in bundle::plugin_files(&plan.manifest, &plan.wasm)? {
        let path = dir.join(rel);
        write_atomic(&path, &bytes).map_err(|e| Error::io(&path, e))?;
    }
    Ok(dir)
}

/// Grants everything `manifest` asks for.
pub fn grant_all(paths: &Paths, manifest: &Manifest) -> Result<()> {
    let mut permissions = Permissions::load(&paths.permissions_toml())?;
    permissions.grant(manifest);
    permissions.save(&paths.permissions_toml())
}

/// Records the scripts in the lock, then writes them into `scripts/`,
/// replacing files with the same path that no other bundle installed.
/// Files an earlier version of the same bundle installed and this one
/// lacks are removed. Returns the paths written.
///
/// Refuses, before it writes anything, a path that fails
/// [`bundle::safe_path`] and a path another script bundle in the lock
/// installed: that bundle would lose its file now, or when this one is
/// uninstalled.
pub fn apply_scripts(paths: &Paths, plan: &ScriptPlan) -> Result<Vec<PathBuf>> {
    let dir = paths.scripts_dir();
    let mut lock = Lock::load(&paths.lock_file())?;
    for rel in plan.files.keys() {
        if !bundle::safe_path(rel) {
            return Err(bundle::unsafe_path(rel));
        }
        if let Some(owner) = owner_of(&lock, rel, &plan.name) {
            return Err(Error::Invalid(format!(
                "{rel} belongs to the scripts {owner}; run `bricolo uninstall {owner}` first, \
                 or rename the file"
            )));
        }
    }
    let old = lock.scripts.insert(
        plan.name.clone(),
        ScriptEntry {
            source: plan.source.clone(),
            version: plan.version.clone(),
            sha256: plan.sha256.clone(),
            files: plan.files.keys().cloned().collect(),
        },
    );
    lock.save(&paths.lock_file())?;
    for gone in old.iter().flat_map(|e| &e.files) {
        if !plan.files.keys().any(|kept| same_file(kept, gone))
            && bundle::safe_path(gone)
            && owner_of(&lock, gone, &plan.name).is_none()
        {
            let _ = std::fs::remove_file(dir.join(gone));
        }
    }
    let mut written = Vec::new();
    for (rel, bytes) in &plan.files {
        let path = dir.join(rel);
        write_atomic(&path, bytes).map_err(|e| Error::io(&path, e))?;
        written.push(path);
    }
    Ok(written)
}

/// Whether two paths in `scripts/` name one file. macOS and Windows ignore
/// case, and a bundle installs on any of them, so this does too.
fn same_file(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The script bundle other than `except` whose lock entry lists `rel`.
fn owner_of<'a>(lock: &'a Lock, rel: &str, except: &str) -> Option<&'a str> {
    lock.scripts
        .iter()
        .find(|(name, entry)| {
            name.as_str() != except && entry.files.iter().any(|f| same_file(f, rel))
        })
        .map(|(name, _)| name.as_str())
}

/// Removes the plugin folder, its lock entry and its grants. Its data
/// folder stays. Returns false if it was not installed.
pub fn uninstall(paths: &Paths, name: &str) -> Result<bool> {
    let dir = paths.plugin_dir(name);
    let existed = dir.exists();
    if existed {
        std::fs::remove_dir_all(&dir).map_err(|e| Error::io(&dir, e))?;
    }
    let mut lock = Lock::load(&paths.lock_file())?;
    let locked = lock.plugins.remove(name).is_some();
    if locked {
        lock.save(&paths.lock_file())?;
    }
    let mut permissions = Permissions::load(&paths.permissions_toml())?;
    if permissions.plugins.remove(name).is_some() {
        permissions.save(&paths.permissions_toml())?;
    }
    Ok(existed || locked)
}

/// Removes the files `bricolo install` wrote for the script bundle `name`, and
/// its lock entry. A file another bundle's entry lists too stays. Returns
/// the files removed, or None if no bundle has that name.
pub fn uninstall_scripts(paths: &Paths, name: &str) -> Result<Option<Vec<String>>> {
    let mut lock = Lock::load(&paths.lock_file())?;
    let Some(entry) = lock.scripts.remove(name) else {
        return Ok(None);
    };
    lock.save(&paths.lock_file())?;
    let dir = paths.scripts_dir();
    let removed = entry
        .files
        .into_iter()
        .filter(|rel| {
            bundle::safe_path(rel)
                && owner_of(&lock, rel, name).is_none()
                && std::fs::remove_file(dir.join(rel)).is_ok()
        })
        .collect();
    Ok(Some(removed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(name: &str, version: &str, files: &[(&str, &str)]) -> ScriptPlan {
        let files: Files = files
            .iter()
            .map(|(p, t)| (p.to_string(), t.as_bytes().to_vec()))
            .collect();
        ScriptPlan {
            name: name.into(),
            version: version.into(),
            source: format!("github:me/{name}@{version}"),
            sha256: bundle::content_hash(&files),
            scripts: bundle::script_names(&files).unwrap_or_default(),
            files,
        }
    }

    fn home() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path().join("config"), dir.path().join("data"));
        (dir, paths)
    }

    fn read(paths: &Paths, rel: &str) -> Option<String> {
        std::fs::read_to_string(paths.scripts_dir().join(rel)).ok()
    }

    #[test]
    fn a_bundle_cannot_take_a_file_of_another_bundle() {
        let (_dir, paths) = home();
        apply_scripts(
            &paths,
            &plan("a", "v1", &[("a.lua", "a"), ("lib/x.lua", "from a")]),
        )
        .unwrap();
        let before = std::fs::read_to_string(paths.lock_file()).unwrap();

        let b = plan("b", "v1", &[("b.lua", "b"), ("lib/x.lua", "from b")]);
        let err = apply_scripts(&paths, &b).unwrap_err();
        assert!(matches!(err, Error::Invalid(_)), "{err}");
        assert!(
            err.to_string()
                .contains("lib/x.lua belongs to the scripts a"),
            "{err}"
        );
        // Nothing of b was written, and the lock is as it was.
        assert_eq!(read(&paths, "lib/x.lua").as_deref(), Some("from a"));
        assert_eq!(read(&paths, "b.lua"), None);
        assert_eq!(std::fs::read_to_string(paths.lock_file()).unwrap(), before);
        assert!(uninstall_scripts(&paths, "b").unwrap().is_none());

        // The same file under another case is one file on macOS and Windows.
        let b = plan("b", "v1", &[("b.lua", "b"), ("Lib/X.lua", "from b")]);
        assert!(apply_scripts(&paths, &b).is_err());

        // Without the shared file b installs, and removing it leaves a whole.
        let b = plan("b", "v1", &[("b.lua", "b"), ("lib/y.lua", "from b")]);
        apply_scripts(&paths, &b).unwrap();
        let removed = uninstall_scripts(&paths, "b").unwrap().unwrap();
        assert_eq!(removed, ["b.lua", "lib/y.lua"]);
        assert_eq!(read(&paths, "a.lua").as_deref(), Some("a"));
        assert_eq!(read(&paths, "lib/x.lua").as_deref(), Some("from a"));
        assert_eq!(read(&paths, "b.lua"), None);
    }

    #[test]
    fn a_bundle_updates_over_itself_and_drops_old_files() {
        let (_dir, paths) = home();
        let v1 = plan(
            "a",
            "v1",
            &[("a.lua", "1"), ("lib/x.lua", "1"), ("lib/old.lua", "1")],
        );
        apply_scripts(&paths, &v1).unwrap();
        // The same version again, as `bricolo install` on an installed bundle does.
        apply_scripts(&paths, &v1).unwrap();
        let v2 = plan(
            "a",
            "v2",
            &[("a.lua", "2"), ("lib/x.lua", "2"), ("lib/new.lua", "2")],
        );
        apply_scripts(&paths, &v2).unwrap();
        assert_eq!(read(&paths, "a.lua").as_deref(), Some("2"));
        assert_eq!(read(&paths, "lib/x.lua").as_deref(), Some("2"));
        assert_eq!(read(&paths, "lib/new.lua").as_deref(), Some("2"));
        assert_eq!(read(&paths, "lib/old.lua"), None);
        let lock = Lock::load(&paths.lock_file()).unwrap();
        assert_eq!(lock.scripts["a"].version, "v2");
        assert_eq!(
            lock.scripts["a"].files,
            ["a.lua", "lib/new.lua", "lib/x.lua"]
        );
        // A file the old version dropped is free for another bundle.
        apply_scripts(
            &paths,
            &plan("b", "v1", &[("b.lua", "b"), ("lib/old.lua", "b")]),
        )
        .unwrap();
    }

    #[test]
    fn a_bundle_replaces_a_script_written_by_hand() {
        let (_dir, paths) = home();
        std::fs::create_dir_all(paths.scripts_dir()).unwrap();
        std::fs::write(paths.scripts_dir().join("a.lua"), "mine").unwrap();
        std::fs::write(paths.scripts_dir().join("own.lua"), "mine").unwrap();
        apply_scripts(&paths, &plan("a", "v1", &[("a.lua", "theirs")])).unwrap();
        assert_eq!(read(&paths, "a.lua").as_deref(), Some("theirs"));
        assert_eq!(uninstall_scripts(&paths, "a").unwrap().unwrap(), ["a.lua"]);
        assert_eq!(read(&paths, "own.lua").as_deref(), Some("mine"));
    }

    #[test]
    fn uninstall_keeps_a_file_two_lock_entries_list() {
        // A lock written before installs refused shared files.
        let (_dir, paths) = home();
        apply_scripts(
            &paths,
            &plan("a", "v1", &[("a.lua", "a"), ("lib/x.lua", "x")]),
        )
        .unwrap();
        let mut lock = Lock::load(&paths.lock_file()).unwrap();
        let mut b = lock.scripts["a"].clone();
        b.files = vec!["b.lua".into(), "lib/x.lua".into()];
        lock.scripts.insert("b".into(), b);
        lock.save(&paths.lock_file()).unwrap();
        std::fs::write(paths.scripts_dir().join("b.lua"), "b").unwrap();

        assert_eq!(uninstall_scripts(&paths, "b").unwrap().unwrap(), ["b.lua"]);
        assert_eq!(read(&paths, "lib/x.lua").as_deref(), Some("x"));
        // An update of a that drops the file may remove it now.
        apply_scripts(&paths, &plan("a", "v2", &[("a.lua", "a")])).unwrap();
        assert_eq!(read(&paths, "lib/x.lua"), None);
    }

    #[test]
    fn scripts_with_an_unsafe_path_are_refused() {
        let (dir, paths) = home();
        let outside = dir.path().join("evil.lua");
        for bad in [
            "../../evil.lua".to_string(),
            outside.to_string_lossy().into_owned(),
            "C:/Users/me/evil.lua".to_string(),
        ] {
            let mut p = plan("a", "v1", &[("a.lua", "a")]);
            p.files.insert(bad.clone(), b"x".to_vec());
            assert!(apply_scripts(&paths, &p).is_err(), "{bad}");
        }
        assert!(!outside.exists());
        assert_eq!(read(&paths, "a.lua"), None);
        assert!(!paths.lock_file().exists());
    }
}
