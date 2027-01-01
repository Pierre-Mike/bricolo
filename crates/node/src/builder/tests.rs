//! The whole path from a request to an installed app, with a shell script
//! in the place of `claude`. Turn n runs `turn<n>.sh` in the draft folder.

use std::os::unix::fs::PermissionsExt;

use bricolo_runtime::Paths;

use super::*;
use crate::control::{Node, NodeOptions, handle};

struct Rig {
    dir: tempfile::TempDir,
    paths: Paths,
    node: Node,
}

const HELLO: &str = r#"cat > app.toml <<'T'
name = "hello"
version = "0.1.0"
description = "Says hello."
imports = ["kv"]
T
echo 'bricolo.kv.set("a", "1") bricolo.log.info("hello one")' > app.lua"#;

impl Rig {
    async fn new(turns: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for (i, t) in turns.iter().enumerate() {
            std::fs::write(root.join(format!("turn{}.sh", i + 1)), t).unwrap();
        }
        let claude = root.join("claude");
        std::fs::write(
            &claude,
            format!(
                r#"#!/bin/sh
root='{}'
n=$(($(cat "$root/n" 2>/dev/null || echo 0) + 1)); echo $n > "$root/n"
cat > "$root/prompt$n"; echo "$*" > "$root/args$n"
echo '{{"type":"system","subtype":"init","session_id":"s1"}}'
. "$root/turn$n.sh"
echo '{{"type":"result","subtype":"success","is_error":false,"result":"words '$n'"}}'
"#,
                root.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let paths = Paths::new(root.join("config"), root.join("data"));
        std::fs::create_dir_all(paths.scripts_dir()).unwrap();
        std::fs::write(
            paths.node_toml(),
            format!("[builder]\ncommand = \"{}\"", claude.display()),
        )
        .unwrap();
        let node = Node::start(&paths, NodeOptions::default()).await.unwrap();
        Self { dir, paths, node }
    }

    async fn send(&self, request: Value) -> Value {
        handle(&self.node, &request.to_string()).await
    }

    async fn ask(&self, text: &str) -> String {
        let answer = self.send(json!({ "cmd": "ask", "text": text })).await;
        answer["id"].as_str().expect("an id").to_string()
    }

    /// Waits until the AI stops working on the newest request.
    async fn settled(&self) -> Value {
        for _ in 0..500 {
            let build = self.node.builder.view()[0].clone();
            if build["state"] != "working" && self.node.builder.running.lock().unwrap().is_empty() {
                return build;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("still working: {}", self.node.builder.view());
    }

    fn text(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(name)).unwrap_or_default()
    }

    fn script(&self, name: &str) -> bool {
        self.paths.scripts_dir().join(name).exists()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn asks_adds_changes_and_undoes() {
    let change = "sed -i.bak 's/hello one/hello two/' app.lua
cat >> app.toml <<'T'
permissions = []
T
sed -i.bak 's/\"kv\"/\"kv\", \"notify\"/' app.toml
echo 'bricolo.notify.show(\"a\", \"b\")' >> app.lua";
    let rig = Rig::new(&[HELLO, change]).await;
    let id = rig.ask("say hello").await;
    let build = rig.settled().await;
    assert_eq!(build["state"], "ready", "{build}");
    assert_eq!(build["message"], "words 1");
    assert_eq!(build["draft"]["name"], "hello");
    assert_eq!(
        build["draft"]["access"],
        json!([{ "text": "Remember its own settings", "care": false, "new": false }])
    );
    assert!(rig.text("prompt1").contains("say hello"));
    // Nothing is installed before the yes, nor by a yes to another draft.
    assert!(!rig.script("hello.lua"));
    let stale = rig
        .send(json!({ "cmd": "ask-add", "id": id, "rev": 7 }))
        .await;
    assert!(stale["error"].is_string(), "{stale}");
    assert!(!rig.script("hello.lua"));

    let added = rig
        .send(json!({ "cmd": "ask-add", "id": id, "rev": 1 }))
        .await;
    assert_eq!(added, json!({ "added": "hello" }));
    assert!(rig.script("hello.lua") && rig.script("hello.toml"));

    rig.send(json!({ "cmd": "ask-reply", "id": id, "text": "say two" }))
        .await;
    let build = rig.settled().await;
    assert_eq!(build["state"], "ready", "{build}");
    assert_eq!(build["draft"]["access"][1]["new"], true, "{build}");
    assert!(rig.text("args2").contains("--resume s1"));
    let added = rig
        .send(json!({ "cmd": "ask-add", "id": id, "rev": 2 }))
        .await;
    assert_eq!(added, json!({ "added": "hello" }));

    let undo = json!({ "cmd": "ask-undo", "id": id });
    rig.send(undo.clone()).await;
    let source = std::fs::read_to_string(rig.paths.scripts_dir().join("hello.lua")).unwrap();
    assert!(source.contains("hello one"));
    // Edits by hand are never undone away.
    std::fs::write(rig.paths.scripts_dir().join("hello.lua"), "-- mine").unwrap();
    let refused = rig.send(undo.clone()).await;
    assert!(refused["error"].as_str().unwrap().contains("by hand"));
    std::fs::write(rig.paths.scripts_dir().join("hello.lua"), source).unwrap();
    rig.send(undo).await;
    assert!(!rig.script("hello.lua") && !rig.script("hello.toml"));
    assert_eq!(rig.node.builder.view()[0]["state"], "removed");
    rig.node.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_draft_goes_back_to_the_ai() {
    let bad = format!("{HELLO}\necho 'bricolo.shell.run(\"/bin/ls\")' >> app.lua");
    let rig = Rig::new(&[&bad, HELLO]).await;
    rig.ask("x").await;
    let build = rig.settled().await;
    assert_eq!(build["state"], "ready", "{build}");
    assert!(rig.text("prompt2").contains("calls shell"));
    rig.node.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_that_fails_to_start_is_taken_out_and_fixed() {
    let crash = format!("{HELLO}\necho 'error(\"boom\")' >> app.lua");
    let rig = Rig::new(&[&crash, HELLO]).await;
    let id = rig.ask("x").await;
    rig.settled().await;
    let answer = rig
        .send(json!({ "cmd": "ask-add", "id": id, "rev": 1 }))
        .await;
    assert_eq!(answer, json!({ "fixing": "hello" }));
    assert!(!rig.script("hello.lua") && !rig.script("hello.toml"));
    let build = rig.settled().await;
    // The fix waits for a yes of its own.
    assert_eq!(build["state"], "ready", "{build}");
    assert_eq!(build["rev"], 2);
    assert!(rig.text("prompt2").contains("boom"));
    assert!(!rig.script("hello.lua"));
    rig.node.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn questions_stops_and_taken_names() {
    let rig = Rig::new(&["true", "sleep 30", HELLO, HELLO, HELLO, HELLO]).await;
    let id = rig.ask("something vague").await;
    let build = rig.settled().await;
    assert_eq!(build["state"], "asking", "{build}");
    assert_eq!(build["message"], "words 1");

    rig.send(json!({ "cmd": "ask-reply", "id": id, "text": "more" }))
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let busy = rig.send(json!({ "cmd": "ask-close", "id": id })).await;
    assert!(busy["error"].is_string());
    rig.send(json!({ "cmd": "ask-stop", "id": id })).await;
    let build = rig.settled().await;
    assert_eq!(build["state"], "failed");
    assert_eq!(build["message"], "Stopped.");
    rig.send(json!({ "cmd": "ask-close", "id": id })).await;
    assert_eq!(rig.node.builder.view(), json!([]));

    // A script the user wrote is never replaced, and gives no edits to it.
    std::fs::write(rig.paths.scripts_dir().join("hello.lua"), "-- mine").unwrap();
    rig.ask("x").await;
    let build = rig.settled().await;
    assert_eq!(build["state"], "failed", "{build}");
    assert!(
        build["message"].as_str().unwrap().contains("taken"),
        "{build}"
    );
    rig.node.shutdown().await;
}
