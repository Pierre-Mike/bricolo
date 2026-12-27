//! The logic, with no capability calls and no generated bindings, so
//! `cargo test` runs it natively.

use std::collections::{HashMap, VecDeque};

const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// The settings from `init`, with defaults for missing keys.
#[derive(Debug, PartialEq)]
pub struct Settings {
    pub every_ms: u32,
}

impl Settings {
    pub fn from_json(config: &str) -> Self {
        let every_ms = serde_json::from_str::<serde_json::Value>(config)
            .ok()
            .and_then(|c| c["every_ms"].as_u64())
            .and_then(|ms| u32::try_from(ms).ok())
            .unwrap_or(1_000)
            .max(500);
        Settings { every_ms }
    }
}

/// Samples kept for each graph: two minutes at one a second.
pub const HISTORY: usize = 120;

/// The last [`HISTORY`] samples of one value, 0 to 100, oldest first.
#[derive(Debug, Default)]
pub struct History(VecDeque<u8>);

impl History {
    pub fn push(&mut self, value: u8) {
        if self.0.len() == HISTORY {
            self.0.pop_front();
        }
        self.0.push_back(value.min(100));
    }

    pub fn values(&self) -> Vec<u8> {
        self.0.iter().copied().collect()
    }
}

/// "Battery 87%, on power"; none with no battery.
pub fn battery(battery: Option<u8>, plugged_in: bool) -> Option<String> {
    let detail = if plugged_in { "on power" } else { "on battery" };
    battery.map(|b| format!("Battery {b}%, {detail}"))
}

/// Used and total memory in bytes, from vm_stat's output and hw.memsize.
/// Used memory is Activity Monitor's "Memory Used": app memory, wired and
/// compressed.
pub fn memory_bytes(vm_stat: &str, memsize: &str) -> Option<(f64, f64)> {
    let total = memsize.trim().parse::<f64>().ok().filter(|t| *t > 0.0)?;
    let mut page = 4096.0;
    let mut v = HashMap::new();
    for l in vm_stat.lines() {
        if let Some(size) = page_size(l) {
            page = size;
        }
        if let Some((key, n)) = counter(l) {
            v.insert(key, n);
        }
    }
    let get = |k: &str| v.get(k).copied().unwrap_or(0.0);
    let app = (get("Anonymous pages") - get("Pages purgeable")).max(0.0);
    let used =
        ((app + get("Pages wired down") + get("Pages occupied by compressor")) * page).min(total);
    Some((used, total))
}

/// `part` of `whole` as a whole percent, 0 to 100.
pub fn percent(part: f64, whole: f64) -> u8 {
    if whole <= 0.0 {
        return 0;
    }
    (100.0 * part / whole + 0.5).floor().clamp(0.0, 100.0) as u8
}

/// Whole-machine CPU use, 0 to 100, from each process's percent of one
/// core and the number of cores.
pub fn cpu_total(per_process: &[f32], cores: u32) -> u8 {
    let sum: f64 = per_process.iter().map(|c| f64::from(c.max(0.0))).sum();
    percent(sum, 100.0 * f64::from(cores.max(1)))
}

/// GPU use, 0 to 100, from `ioreg -r -d 1 -c IOAccelerator`: the highest
/// `"Device Utilization %"=N` it lists; none when it lists no GPU.
pub fn gpu(ioreg: &str) -> Option<u8> {
    const KEY: &str = "\"Device Utilization %\"=";
    ioreg
        .match_indices(KEY)
        .filter_map(|(i, _)| {
            let digits: String = ioreg[i + KEY.len()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse::<u32>().ok()
        })
        .max()
        .map(|n| n.min(100) as u8)
}

/// A process as the widget and the kill list show it.
#[derive(Debug, Clone, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub name: String,
    pub cpu: f32,
    pub memory: u64,
}

/// Process lists averaged for the widget and the kill list: 30 seconds at
/// one a second.
pub const PROC_SAMPLES: usize = 30;

/// The last [`PROC_SAMPLES`] process lists, oldest first.
#[derive(Debug, Default)]
pub struct ProcHistory(VecDeque<Vec<Proc>>);

impl ProcHistory {
    pub fn push(&mut self, procs: Vec<Proc>) {
        // A failed read lists nothing; keep the last good ones.
        if procs.is_empty() {
            return;
        }
        if self.0.len() == PROC_SAMPLES {
            self.0.pop_front();
        }
        self.0.push_back(procs);
    }

    /// The processes still running, each with its average CPU and memory.
    /// CPU counts the samples before a process started as 0, so a new one
    /// does not jump to the top on one busy second. Memory averages only
    /// the samples that have the process, so it is not understated.
    pub fn average(&self) -> Vec<Proc> {
        let Some(latest) = self.0.back() else {
            return Vec::new();
        };
        // By pid and name, since the system reuses pids.
        let mut sums: HashMap<(u32, &str), (f64, f64, f64)> = HashMap::new();
        for p in self.0.iter().flatten() {
            let s = sums.entry((p.pid, &p.name)).or_default();
            s.0 += f64::from(p.cpu);
            s.1 += p.memory as f64;
            s.2 += 1.0;
        }
        latest
            .iter()
            .map(|p| {
                let (cpu, memory, seen) = sums[&(p.pid, p.name.as_str())];
                Proc {
                    cpu: (cpu / self.0.len() as f64) as f32,
                    memory: (memory / seen) as u64,
                    ..p.clone()
                }
            })
            .collect()
    }
}

/// "1.2 GB" or "340 MB".
pub fn bytes(n: u64) -> String {
    let n = n as f64;
    if n >= GB {
        format!("{:.1} GB", n / GB)
    } else {
        format!("{:.0} MB", n / (1024.0 * 1024.0))
    }
}

/// The busiest `n` processes, by CPU then memory.
pub fn top(procs: &[Proc], n: usize) -> Vec<Proc> {
    let mut v = procs.to_vec();
    v.sort_by(|a, b| {
        b.cpu
            .total_cmp(&a.cpu)
            .then(b.memory.cmp(&a.memory))
            .then(a.pid.cmp(&b.pid))
    });
    v.truncate(n);
    v
}

/// A widget row: the name, and "45% · 1.2 GB".
pub fn proc_row(p: &Proc) -> (String, String) {
    (
        p.name.clone(),
        format!("{:.0}% · {}", p.cpu, bytes(p.memory)),
    )
}

/// The processes on the Home card, each as its name, "45%", "1.2 GB" and
/// how much of the bar it fills. CPU is a share of one core, so a process
/// on several cores fills the bar.
pub fn proc_bar(p: &Proc) -> (String, String, String, u8) {
    (
        p.name.clone(),
        format!("{:.0}%", p.cpu),
        bytes(p.memory),
        percent(f64::from(p.cpu), 100.0),
    )
}

/// From here a reading stands out on the card.
pub const HIGH: u8 = 90;

/// A choice-list entry: "Safari  45% · 1.2 GB  (pid 812)".
pub fn proc_choice(p: &Proc) -> String {
    format!(
        "{}  {:.0}% · {}  (pid {})",
        p.name,
        p.cpu,
        bytes(p.memory),
        p.pid
    )
}

/// The tile's status line.
pub fn status_line(cpu: u8, gpu: Option<u8>, mem: Option<u8>) -> String {
    let mut parts = vec![format!("CPU {cpu}%")];
    if let Some(g) = gpu {
        parts.push(format!("GPU {g}%"));
    }
    if let Some(m) = mem {
        parts.push(format!("Memory {m}%"));
    }
    parts.join(" · ")
}

/// The page size in vm_stat's first line: "... (page size of 16384 bytes)".
fn page_size(l: &str) -> Option<f64> {
    let rest = &l[l.find("page size of ")? + "page size of ".len()..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if !rest[digits.len()..].starts_with(" bytes") {
        return None;
    }
    digits.parse().ok()
}

/// `"Pages wired down":   123456.` as ("Pages wired down", 123456).
fn counter(l: &str) -> Option<(&str, f64)> {
    let (key, value) = l.split_once(':')?;
    let key = key.strip_prefix('"').unwrap_or(key);
    let key = key.strip_suffix('"').unwrap_or(key);
    if key.is_empty() || key.contains('"') || !value.starts_with(char::is_whitespace) {
        return None;
    }
    let n = value.trim_start().strip_suffix('.')?;
    if n.is_empty() || !n.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((key, n.parse().ok()?))
}

/// "Disk 187 GB free" from `df -k`'s output: the fourth column of its
/// second line, in KiB.
pub fn disk(df: &str) -> Option<String> {
    let line = df.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    let numeric = |s: &&str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    if cols.len() < 4 || !cols[1..4].iter().all(numeric) {
        return None;
    }
    let available: f64 = cols[3].parse().ok()?;
    Some(format!("Disk {:.0} GB free", available * 1024.0 / 1e9))
}

/// The widget's rows from the parts that could be read: "Battery 87%, on
/// power" becomes the label "Battery" and the value "87%, on power". A Mac
/// with no battery gives no row there; the others still show.
pub fn rows(parts: &[Option<String>]) -> Vec<(String, String)> {
    parts
        .iter()
        .flatten()
        .map(|p| match p.split_once(' ') {
            Some((label, value)) => (label.to_string(), value.to_string()),
            None => (p.clone(), String::new()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const VM_STAT: &str = "Mach Virtual Memory Statistics: (page size of 16384 bytes)
Pages free:                               12345.
Pages wired down:                        200000.
Pages purgeable:                          10000.
\"Translation faults\":                  9999999.
Anonymous pages:                         900000.
Pages occupied by compressor:            100000.
";

    const DF: &str =
        "Filesystem     1024-blocks      Used Available Capacity iused ifree %iused  Mounted on
/dev/disk3s1s1   971350180  10855320 182617460     6%  412510 1826174600    0%   /
";

    #[test]
    fn battery_reads_power_and_skips_desktops() {
        assert_eq!(
            battery(Some(87), true).as_deref(),
            Some("Battery 87%, on power")
        );
        assert_eq!(
            battery(Some(5), false).as_deref(),
            Some("Battery 5%, on battery")
        );
        assert_eq!(battery(None, true), None);
    }

    #[test]
    fn memory_counts_app_wired_and_compressed() {
        // (900000 - 10000 + 200000 + 100000) * 16384 bytes, of 32 GiB.
        let total = 32u64 << 30;
        let (used, t) = memory_bytes(VM_STAT, &total.to_string()).unwrap();
        assert_eq!(used, 1_190_000.0 * 16384.0);
        assert_eq!(percent(used, t), 57);
    }

    #[test]
    fn memory_caps_used_at_total_and_needs_memsize() {
        let total = (8u64 << 30) as f64;
        assert_eq!(
            memory_bytes(VM_STAT, &total.to_string()),
            Some((total, total))
        );
        assert_eq!(memory_bytes(VM_STAT, ""), None);
        assert_eq!(memory_bytes(VM_STAT, "0"), None);
    }

    #[test]
    fn memory_defaults_to_4k_pages() {
        let vm = "Anonymous pages: 262144.\n";
        let (used, total) = memory_bytes(vm, &(4u64 << 30).to_string()).unwrap();
        assert_eq!(percent(used, total), 25);
    }

    #[test]
    fn parses_vm_stat_lines() {
        assert_eq!(
            counter("Pages free:   12345."),
            Some(("Pages free", 12345.0))
        );
        assert_eq!(
            counter("\"Translation faults\":   7."),
            Some(("Translation faults", 7.0))
        );
        assert_eq!(counter("Mach Virtual Memory Statistics: (page size"), None);
        assert_eq!(page_size("x (page size of 16384 bytes)"), Some(16384.0));
        assert_eq!(page_size("Pages free: 1."), None);
    }

    #[test]
    fn disk_reads_available_kib() {
        assert_eq!(disk(DF).as_deref(), Some("Disk 187 GB free"));
        assert_eq!(disk("Filesystem\n"), None);
        assert_eq!(disk(""), None);
    }

    #[test]
    fn rows_split_the_label_from_what_was_read() {
        let row = |l: &str, v: &str| (l.to_string(), v.to_string());
        assert_eq!(
            rows(&[
                None,
                Some("Memory 1%".into()),
                Some("Disk 2 GB free".into())
            ]),
            [row("Memory", "1%"), row("Disk", "2 GB free")]
        );
        assert!(rows(&[None, None, None]).is_empty());
    }

    fn p(pid: u32, name: &str, cpu: f32, mb: u64) -> Proc {
        Proc {
            pid,
            name: name.into(),
            cpu,
            memory: mb << 20,
        }
    }

    #[test]
    fn cpu_total_divides_by_cores_and_caps() {
        assert_eq!(cpu_total(&[50.0, 150.0], 4), 50);
        assert_eq!(cpu_total(&[900.0], 4), 100);
        assert_eq!(cpu_total(&[], 8), 0);
        assert_eq!(cpu_total(&[-3.0, 10.0], 0), 10);
    }

    #[test]
    fn gpu_reads_the_busiest_accelerator() {
        let one = r#"| "PerformanceStatistics" = {"Renderer Utilization %"=17,"Device Utilization %"=18,"Tiler Utilization %"=4}"#;
        assert_eq!(gpu(one), Some(18));
        let two = format!("{one}\n{}", one.replace("=18", "=63"));
        assert_eq!(gpu(&two), Some(63));
        assert_eq!(gpu("no gpu here"), None);
    }

    #[test]
    fn top_sorts_by_cpu_then_memory() {
        let v = [p(1, "a", 1.0, 10), p(2, "b", 30.0, 5), p(3, "c", 1.0, 900)];
        let t = top(&v, 2);
        assert_eq!(t.iter().map(|x| x.pid).collect::<Vec<_>>(), [2, 3]);
    }

    #[test]
    fn averages_processes_still_running() {
        let mut h = ProcHistory::default();
        assert!(h.average().is_empty());
        h.push(vec![p(1, "a", 10.0, 100), p(2, "gone", 90.0, 50)]);
        h.push(vec![p(1, "a", 30.0, 300), p(3, "new", 50.0, 80)]);
        h.push(vec![]);
        assert_eq!(h.average(), [p(1, "a", 20.0, 200), p(3, "new", 25.0, 80)]);
    }

    #[test]
    fn process_average_forgets_old_samples_and_reused_pids() {
        let mut h = ProcHistory::default();
        h.push(vec![p(1, "old", 100.0, 900)]);
        h.push(vec![p(1, "a", 100.0, 900)]);
        assert_eq!(h.average(), [p(1, "a", 50.0, 900)]);
        for _ in 0..PROC_SAMPLES {
            h.push(vec![p(1, "a", 4.0, 10)]);
        }
        assert_eq!(h.average(), [p(1, "a", 4.0, 10)]);
    }

    #[test]
    fn formats_processes() {
        assert_eq!(bytes(340 << 20), "340 MB");
        assert_eq!(bytes(1288 << 20), "1.3 GB");
        let x = p(812, "Safari", 45.4, 340);
        assert_eq!(proc_row(&x), ("Safari".into(), "45% · 340 MB".into()));
        assert_eq!(
            proc_bar(&x),
            ("Safari".into(), "45%".into(), "340 MB".into(), 45)
        );
        let busy = p(1, "rustc", 640.0, 1);
        assert_eq!(
            (proc_bar(&busy).1.as_str(), proc_bar(&busy).3),
            ("640%", 100)
        );
        assert_eq!(proc_choice(&x), "Safari  45% · 340 MB  (pid 812)");
    }

    #[test]
    fn status_line_skips_what_is_missing() {
        assert_eq!(
            status_line(23, Some(18), Some(62)),
            "CPU 23% · GPU 18% · Memory 62%"
        );
        assert_eq!(status_line(5, None, None), "CPU 5%");
    }

    #[test]
    fn settings_fall_back_to_defaults() {
        assert_eq!(Settings::from_json("{}").every_ms, 1_000);
        assert_eq!(
            Settings::from_json(r#"{"every_ms":60000}"#).every_ms,
            60_000
        );
        assert_eq!(Settings::from_json(r#"{"every_ms":5}"#).every_ms, 500);
        assert_eq!(Settings::from_json("junk").every_ms, 1_000);
    }

    #[test]
    fn history_keeps_the_last_samples_in_order() {
        let mut h = History::default();
        h.push(5);
        h.push(250);
        assert_eq!(h.values(), vec![5, 100]);
        for v in 0..HISTORY as u8 + 10 {
            h.push(v % 100);
        }
        let v = h.values();
        assert_eq!(v.len(), HISTORY);
        assert_eq!(v.first(), Some(&10));
        assert_eq!(v.last(), Some(&29));
    }
}
