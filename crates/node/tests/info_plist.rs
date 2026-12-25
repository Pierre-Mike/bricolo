//! macOS denies a permission without asking when the program's Info.plist has
//! no usage string for it. The hub's and the node's plists have to name the
//! same permissions, because either can be the program macOS asks for.

use std::path::Path;

/// The keys that hold a usage string, sorted.
fn usage_keys(plist: &str) -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(plist);
    let text = std::fs::read_to_string(path).unwrap();
    let mut keys: Vec<String> = text
        .split("<key>")
        .filter_map(|part| part.split("</key>").next())
        .filter(|key| key.ends_with("UsageDescription"))
        .map(str::to_owned)
        .collect();
    keys.sort();
    keys
}

#[test]
fn both_plists_name_the_same_permissions() {
    let node = usage_keys("node/Info.plist");
    assert_eq!(node, usage_keys("ui/Info.plist"));
    assert_eq!(
        node,
        [
            "NSAppleEventsUsageDescription",
            "NSAudioCaptureUsageDescription",
            "NSCameraUsageDescription",
            "NSMicrophoneUsageDescription",
        ]
    );
}
