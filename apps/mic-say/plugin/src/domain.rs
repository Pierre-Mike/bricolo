//! The logic, with no capability calls and no generated bindings, so
//! `cargo test` runs it natively.

pub const SAY: &str = "/usr/bin/say";
/// The `device` value that speaks into every output device at once.
pub const ALL: &str = "*";

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Opens the text box.
    pub chord: String,
    /// Opens the list of output devices to pick from.
    pub devices_chord: String,
    /// The output device `say -a` plays into: a virtual mic such as
    /// BlackHole. Empty means the system output; `*` means every device.
    /// A device picked in the hub replaces it until you pick again.
    pub device: String,
    /// A `say -v` voice; empty means the system voice.
    pub voice: String,
    /// Words per minute for `say -r`; 0 keeps the voice's own rate.
    pub rate: u32,
    /// The longest piece handed to one `say` run. The node kills a program
    /// after 60 seconds, so long text is spoken in pieces.
    pub chunk_chars: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            chord: "ctrl+alt+cmd+m".into(),
            devices_chord: "ctrl+alt+cmd+shift+m".into(),
            device: "BlackHole 2ch".into(),
            voice: String::new(),
            rate: 0,
            chunk_chars: 400,
        }
    }
}

impl Settings {
    /// Reads the settings JSON from `init`. Missing or wrong values keep
    /// their defaults.
    pub fn from_json(config: &str) -> Self {
        let mut s = Self::default();
        let Ok(v) = serde_json::from_str::<serde_json::Value>(config) else {
            return s;
        };
        let chord = |key: &str| {
            v[key]
                .as_str()
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .map(String::from)
        };
        if let Some(c) = chord("chord") {
            s.chord = c;
        }
        if let Some(c) = chord("devices_chord") {
            s.devices_chord = c;
        }
        if let Some(device) = v["device"].as_str() {
            s.device = device.trim().into();
        }
        if let Some(voice) = v["voice"].as_str() {
            s.voice = voice.trim().into();
        }
        if let Some(rate) = v["rate"].as_u64() {
            s.rate = rate.min(1000) as u32;
        }
        if let Some(n) = v["chunk_chars"].as_u64() {
            s.chunk_chars = (n as usize).clamp(50, 2000);
        }
        s
    }
}

/// How a `device` value reads in the tile and the panel title.
pub fn describe(device: &str) -> String {
    match device {
        "" => "the system output".into(),
        ALL => "all devices".into(),
        name => name.into(),
    }
}

/// The device names in `say -a '?'` output, whose lines look like
/// `   88 BlackHole 2ch`. Duplicates are dropped, order kept.
pub fn parse_devices(output: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        let name = match line.split_once(char::is_whitespace) {
            Some((id, rest)) if id.chars().all(|c| c.is_ascii_digit()) => rest.trim(),
            _ => line,
        };
        if !name.is_empty() && !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    names
}

/// The devices one piece of speech goes to: `None` is the system output.
/// `*` means every device in `known`; with none known it falls back to
/// the system output.
pub fn targets(device: &str, known: &[String]) -> Vec<Option<String>> {
    match device {
        "" => vec![None],
        ALL if known.is_empty() => vec![None],
        ALL => known.iter().cloned().map(Some).collect(),
        name => vec![Some(name.to_string())],
    }
}

/// The entries of the device list and the `device` value each one picks.
/// The current one is marked with a dot.
pub fn choices(known: &[String], current: &str) -> (Vec<String>, Vec<String>) {
    let mut values: Vec<String> = known.to_vec();
    if !current.is_empty() && current != ALL && !values.iter().any(|v| v == current) {
        // A device that is gone, or that `say` doesn't list: keep it so
        // the list shows what is picked.
        values.insert(0, current.to_string());
    }
    values.push(String::new());
    values.push(ALL.into());
    let labels = values
        .iter()
        .map(|v| {
            let name = match v.as_str() {
                "" => "System output (follows macOS)".to_string(),
                ALL => "All devices at once".to_string(),
                name => name.to_string(),
            };
            if v == current {
                format!("● {name}")
            } else {
                name
            }
        })
        .collect();
    (labels, values)
}

/// The text to speak from a review answer: none when cancelled or blank.
pub fn accepted(accepted: bool, text: &str) -> Option<String> {
    let text = text.trim();
    (accepted && !text.is_empty()).then(|| text.to_string())
}

/// Splits text into pieces of at most `max` characters, at sentence ends
/// when it can, else at spaces, else anywhere.
pub fn chunks(text: &str, max: usize) -> Vec<String> {
    let max = max.max(1);
    let mut out = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        if rest.chars().count() <= max {
            out.push(rest.to_string());
            break;
        }
        // Byte index just past the first `max` characters.
        let limit = rest.char_indices().nth(max).map_or(rest.len(), |(i, _)| i);
        let head = &rest[..limit];
        let cut = head
            .rfind(['.', '!', '?', '\n'])
            .map(|i| i + 1)
            .or_else(|| head.rfind(' '))
            .filter(|&i| i > 0)
            .unwrap_or(limit);
        let piece = rest[..cut].trim();
        if !piece.is_empty() {
            out.push(piece.to_string());
        }
        rest = rest[cut..].trim_start();
    }
    out
}

/// The arguments for one `say` run into `device` (`None`: the system
/// output). `--` ends the options, so text that starts with a dash is
/// spoken, not read as a flag.
pub fn say_args(s: &Settings, device: Option<&str>, text: &str) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(device) = device {
        args.extend(["-a".to_string(), device.to_string()]);
    }
    if !s.voice.is_empty() {
        args.extend(["-v".to_string(), s.voice.clone()]);
    }
    if s.rate > 0 {
        args.extend(["-r".to_string(), s.rate.to_string()]);
    }
    args.push("--".into());
    args.push(text.into());
    args
}

/// A short form of the text for the tile's status line.
pub fn preview(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        line
    } else {
        let cut: String = line.chars().take(max.saturating_sub(1)).collect();
        format!("{}…", cut.trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn settings_defaults_and_overrides() {
        assert_eq!(Settings::from_json("not json"), Settings::default());
        let s = Settings::from_json(
            r#"{"chord":"cmd+alt+y","devices_chord":"cmd+alt+u","device":"*","voice":"Samantha","rate":180,"chunk_chars":5}"#,
        );
        assert_eq!(s.chord, "cmd+alt+y");
        assert_eq!(s.devices_chord, "cmd+alt+u");
        assert_eq!(s.device, ALL);
        assert_eq!(s.voice, "Samantha");
        assert_eq!(s.rate, 180);
        assert_eq!(s.chunk_chars, 50);
    }

    #[test]
    fn blank_chords_keep_defaults() {
        let s = Settings::from_json(r#"{"chord":"  ","devices_chord":""}"#);
        assert_eq!(s.chord, "ctrl+alt+cmd+m");
        assert_eq!(s.devices_chord, "ctrl+alt+cmd+shift+m");
    }

    #[test]
    fn describe_names_the_target() {
        assert_eq!(describe(""), "the system output");
        assert_eq!(describe(ALL), "all devices");
        assert_eq!(describe("BlackHole 2ch"), "BlackHole 2ch");
    }

    #[test]
    fn parse_devices_reads_say_output() {
        let out = "  117 Zone Wireless Plus\n   88 BlackHole 2ch\n\n   76 MacBook Pro Speakers\n   88 BlackHole 2ch\n";
        assert_eq!(
            parse_devices(out),
            names(&[
                "Zone Wireless Plus",
                "BlackHole 2ch",
                "MacBook Pro Speakers"
            ])
        );
        assert!(parse_devices("").is_empty());
    }

    #[test]
    fn targets_expand_all() {
        let known = names(&["A", "B"]);
        assert_eq!(targets("", &known), vec![None]);
        assert_eq!(targets("A", &known), vec![Some("A".into())]);
        assert_eq!(
            targets(ALL, &known),
            vec![Some("A".into()), Some("B".into())]
        );
        assert_eq!(targets(ALL, &[]), vec![None]);
    }

    #[test]
    fn choices_mark_the_current_device() {
        let known = names(&["A", "B"]);
        let (labels, values) = choices(&known, "B");
        assert_eq!(values, names(&["A", "B", "", ALL]));
        assert_eq!(
            labels,
            names(&[
                "A",
                "● B",
                "System output (follows macOS)",
                "All devices at once"
            ])
        );
        let (labels, _) = choices(&known, ALL);
        assert_eq!(labels[3], "● All devices at once");
    }

    #[test]
    fn choices_keep_a_missing_current_device() {
        let (labels, values) = choices(&names(&["A"]), "Gone");
        assert_eq!(values[0], "Gone");
        assert_eq!(labels[0], "● Gone");
    }

    #[test]
    fn accepted_needs_ok_and_text() {
        assert_eq!(accepted(true, "  hi \n"), Some("hi".into()));
        assert_eq!(accepted(false, "hi"), None);
        assert_eq!(accepted(true, "   "), None);
    }

    #[test]
    fn short_text_is_one_chunk() {
        assert_eq!(chunks("  Hello there.  ", 100), vec!["Hello there."]);
        assert!(chunks("   ", 100).is_empty());
    }

    #[test]
    fn chunks_cut_at_sentences_then_spaces() {
        assert_eq!(
            chunks("One two. Three four five six.", 12),
            vec!["One two.", "Three four", "five six."]
        );
        assert_eq!(chunks("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
    }

    #[test]
    fn chunks_respect_multibyte_text() {
        let pieces = chunks("été déjà là ici", 6);
        assert!(pieces.iter().all(|p| p.chars().count() <= 6));
        assert_eq!(pieces.join(" "), "été déjà là ici");
    }

    #[test]
    fn say_args_follow_settings() {
        let s = Settings::default();
        assert_eq!(
            say_args(&s, Some("BlackHole 2ch"), "-hi"),
            vec!["-a", "BlackHole 2ch", "--", "-hi"]
        );
        let s = Settings {
            voice: "Daniel".into(),
            rate: 200,
            ..Settings::default()
        };
        assert_eq!(
            say_args(&s, None, "hi"),
            vec!["-v", "Daniel", "-r", "200", "--", "hi"]
        );
    }

    #[test]
    fn preview_shortens_and_flattens() {
        assert_eq!(preview("a\n  b", 10), "a b");
        assert_eq!(preview("hello world", 6), "hello…");
    }
}
