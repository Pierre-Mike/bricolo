//! The logic, with no capability calls and no generated bindings, so
//! `cargo test` runs it natively.

/// West to east, which is also the order the tile shows them in.
pub const CITIES: &[(&str, &str)] = &[
    ("Honolulu", "Pacific/Honolulu"),
    ("Seattle", "America/Los_Angeles"),
    ("Denver", "America/Denver"),
    ("Chicago", "America/Chicago"),
    ("New York", "America/New_York"),
    ("São Paulo", "America/Sao_Paulo"),
    ("London", "Europe/London"),
    ("Paris", "Europe/Paris"),
    ("Dubai", "Asia/Dubai"),
    ("Mumbai", "Asia/Kolkata"),
    ("Singapore", "Asia/Singapore"),
    ("Tokyo", "Asia/Tokyo"),
    ("Sydney", "Australia/Sydney"),
];

pub const DEFAULT: &str = "Seattle,New York,Paris";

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
            .unwrap_or(30_000)
            .max(1_000);
        Settings { every_ms }
    }
}

/// The cities named in `s` ("Seattle,Paris"), in list order.
pub fn parse(s: &str) -> Vec<(&'static str, &'static str)> {
    let picked: Vec<&str> = s.split(',').map(str::trim).collect();
    CITIES
        .iter()
        .copied()
        .filter(|(name, _)| picked.contains(name))
        .collect()
}

/// `s` with `name` switched on or off.
pub fn toggled(s: &str, name: &str, on: bool) -> String {
    let was = parse(s);
    CITIES
        .iter()
        .filter(|(c, _)| {
            if *c == name {
                on
            } else {
                was.iter().any(|(p, _)| p == c)
            }
        })
        .map(|(c, _)| *c)
        .collect::<Vec<_>>()
        .join(",")
}

/// Minutes in a day.
const DAY: i32 = 1440;
/// Work hours in each city, in minutes after its midnight.
const WORK: (i32, i32) = (9 * 60, 17 * 60);

/// What `date '+%H:%M:%S %z'` prints for one zone.
#[derive(Debug, Clone, PartialEq)]
pub struct Clock {
    /// "05:12".
    pub time: String,
    /// Minutes after midnight there.
    pub minutes: u16,
    pub seconds: u32,
    /// Minutes east of UTC.
    pub offset: i32,
}

/// `date`'s "05:12:33 +0900"; none when it is anything else.
pub fn clock(out: &str) -> Option<Clock> {
    let (time, zone) = out.trim().split_once(' ')?;
    let parts: Vec<u16> = time
        .split(':')
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let &[h, m, s] = parts.as_slice() else {
        return None;
    };
    let sign = match zone.get(..1)? {
        "+" => 1,
        "-" => -1,
        _ => return None,
    };
    let hours: i32 = zone.get(1..3)?.parse().ok()?;
    let mins: i32 = zone.get(3..5)?.parse().ok()?;
    (h < 24 && m < 60).then(|| Clock {
        time: format!("{h:02}:{m:02}"),
        minutes: h * 60 + m,
        seconds: u32::from(s),
        offset: sign * (hours * 60 + mins),
    })
}

/// One city: its name, its time (`?` when it could not be read) and its
/// work hours as minutes of the local day. The hours of a city far away run
/// past midnight here, with the end before the start. Both are 0 when they
/// are not known.
#[derive(Debug, PartialEq)]
pub struct Track {
    pub name: String,
    pub time: String,
    pub start: u16,
    pub end: u16,
}

pub fn tracks(
    cities: &[(&str, &str)],
    times: &[Option<Clock>],
    here: Option<&Clock>,
) -> Vec<Track> {
    cities
        .iter()
        .enumerate()
        .map(|(i, (name, _))| {
            let there = times.get(i).and_then(Option::as_ref);
            let local = |minute: i32| match (there, here) {
                (Some(t), Some(h)) => (minute - (t.offset - h.offset)).rem_euclid(DAY) as u16,
                _ => 0,
            };
            Track {
                name: name.to_string(),
                time: there.map_or_else(|| "?".into(), |t| t.time.clone()),
                start: local(WORK.0),
                end: local(WORK.1),
            }
        })
        .collect()
}

/// How long to wait before the next draw: `every_ms`, or less when the
/// minute turns before that, so the times are never late.
pub fn wait_ms(every_ms: u32, here: Option<&Clock>) -> u32 {
    here.map_or(every_ms, |c| {
        every_ms.min(60_u32.saturating_sub(c.seconds).max(1) * 1000)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_in_list_order_and_ignores_unknown_names() {
        let names: Vec<_> = parse(" Paris ,Seattle,Atlantis")
            .iter()
            .map(|c| c.0)
            .collect();
        assert_eq!(names, ["Seattle", "Paris"]);
        assert!(parse("").is_empty());
    }

    #[test]
    fn toggles_a_city_and_keeps_the_order() {
        assert_eq!(
            toggled(DEFAULT, "Tokyo", true),
            "Seattle,New York,Paris,Tokyo"
        );
        assert_eq!(toggled(DEFAULT, "New York", false), "Seattle,Paris");
        assert_eq!(toggled("", "London", true), "London");
        assert_eq!(toggled("London", "London", false), "");
    }

    fn at(out: &str) -> Option<Clock> {
        Some(clock(out).unwrap())
    }

    #[test]
    fn reads_what_date_prints() {
        let c = clock("05:12:33 +0900\n").unwrap();
        assert_eq!((c.time.as_str(), c.minutes, c.seconds), ("05:12", 312, 33));
        assert_eq!(c.offset, 540);
        assert_eq!(clock("12:00:00 -0330").unwrap().offset, -210);
        for bad in ["", "05:12", "05:12 +0900", "x:y:z +0900", "05:12:33 JST"] {
            assert_eq!(clock(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn work_hours_move_to_the_local_day() {
        let here = clock("12:12:00 -0800").unwrap();
        let cities = parse("Seattle,New York,Paris,Mumbai,Tokyo");
        let times = [
            at("12:12:00 -0800"),
            at("15:12:00 -0500"),
            at("21:12:00 +0100"),
            at("01:42:00 +0530"),
            at("05:12:00 +0900"),
        ];
        let hours: Vec<_> = tracks(&cities, &times, Some(&here))
            .iter()
            .map(|t| (t.start, t.end))
            .collect();
        assert_eq!(
            hours,
            [
                (9 * 60, 17 * 60),
                (6 * 60, 14 * 60),
                (0, 8 * 60),
                (19 * 60 + 30, 3 * 60 + 30), // past midnight
                (16 * 60, 0),
            ]
        );
    }

    #[test]
    fn a_time_that_cannot_be_read_has_no_hours() {
        let cities = parse("Seattle,Paris");
        let got = tracks(&cities, &[at("12:12:00 -0800"), None], None);
        assert_eq!(
            (got[0].time.as_str(), got[0].start, got[0].end),
            ("12:12", 0, 0)
        );
        assert_eq!(
            (got[1].time.as_str(), got[1].start, got[1].end),
            ("?", 0, 0)
        );
        assert!(tracks(&[], &[], None).is_empty());
    }

    #[test]
    fn draws_again_when_the_minute_turns() {
        let at = |s: u32| clock(&format!("12:00:{s:02} +0000"));
        assert_eq!(wait_ms(30_000, at(10).as_ref()), 30_000);
        assert_eq!(wait_ms(30_000, at(45).as_ref()), 15_000);
        assert_eq!(wait_ms(30_000, at(59).as_ref()), 1_000);
        assert_eq!(wait_ms(30_000, at(60).as_ref()), 1_000);
        assert_eq!(wait_ms(30_000, None), 30_000);
    }

    #[test]
    fn settings_fall_back_to_defaults() {
        assert_eq!(Settings::from_json("{}").every_ms, 30_000);
        assert_eq!(
            Settings::from_json(r#"{"every_ms":60000}"#).every_ms,
            60_000
        );
        assert_eq!(Settings::from_json(r#"{"every_ms":5}"#).every_ms, 1_000);
        assert_eq!(Settings::from_json("junk").every_ms, 30_000);
    }
}
