//! The user's settings, read from `%APPDATA%\taskbaar\config.toml`.
//!
//! Only what such a file needs is understood: `[section]` lines, and
//! `key = value` lines whose value is a whole number, a decimal number,
//! `true` or `false`, with `#` comments. A file that can't be read, and
//! lines that can't be understood, are reported and otherwise left alone:
//! what they should have said stays as it was.
//!
//! The file is looked at again every so often, and a change in it takes effect
//! the next time the bar is arranged or the wheel turned: no restart needed.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

use windows::Win32::System::SystemInformation::GetTickCount64;

/// How often at most the settings file is looked at for a change.
const LOOK_EVERY_MILLIS: u64 = 1000;

/// The largest number of buttons one wheel notch may move.
const MOST_BUTTONS_PER_NOTCH: i32 = 20;

/// The longest a move of the window may take.
const LONGEST_ANIMATION_MS: u32 = 2000;

/// The longest pace between two notches.
const LONGEST_PACE_MS: u32 = 1000;

/// The speeds `[scroll] speed` names: how many buttons a notch moves, and the
/// least time between two notches. A setting of its own for either wins.
fn speed(name: &str) -> Option<(i32, u32)> {
    match name.trim_matches('"').to_lowercase().as_str() {
        "lenta" | "slow" => Some((1, 150)),
        "medium" | "media" | "média" | "normal" => Some((3, 80)),
        "rapida" | "rápida" | "fast" => Some((6, 40)),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Config {
    /// The running programs right after the Start button, the others behind them.
    pub running_first: bool,
    /// The active window's button is brought into view when the active window changes.
    pub follow_active: bool,
    /// A chevron at each end of the list where buttons are out of view, for
    /// as long as they are; a click on one goes straight to that end of the
    /// list (see `arrows`). Off unless the file turns them on: there is no
    /// other place to (André, 20/12/2026).
    pub overflow_arrows: bool,
    /// How many buttons one wheel notch moves the window.
    pub buttons_per_notch: i32,
    /// A notch down goes toward the Start button.
    pub invert: bool,
    /// How long a move of the window takes, in milliseconds: 0 for a jump.
    pub animation_ms: u32,
    /// The least time between two notches that move the window, in
    /// milliseconds: a wheel that sends more (smooth scrolling) moves no
    /// faster. 0 lets every notch through.
    pub pace_ms: u32,
    /// `mod.log` and `crash.log` are written. Off by default: every line is
    /// a write to the disk from explorer.exe. Turned on to look into a
    /// problem.
    pub log: bool,
}

impl Config {
    /// What applies when the user has said nothing.
    const DEFAULT: Self = Self {
        running_first: true,
        follow_active: true,
        overflow_arrows: false,
        buttons_per_notch: 3,
        invert: false,
        animation_ms: 0,
        pace_ms: 80,
        log: false,
    };

    fn describe(&self) -> String {
        format!(
            "running_first={} follow_active={} overflow_arrows={} buttons_per_notch={} invert={} animation_ms={} pace_ms={} log={}",
            self.running_first, self.follow_active, self.overflow_arrows, self.buttons_per_notch, self.invert, self.animation_ms, self.pace_ms,
            self.log
        )
    }
}

impl Default for Config {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The settings as last read, and when their file was last looked at.
struct Read {
    config: Config,
    /// When the file was last changed, as far as it is known. It starts
    /// before any file could have been made: the first look reads it.
    modified: Option<SystemTime>,
    looked: u64,
}

static READ: Mutex<Read> = Mutex::new(Read {
    config: Config::DEFAULT,
    modified: Some(SystemTime::UNIX_EPOCH),
    looked: 0,
});

/// The settings in effect. A dry run (the probe in another program) has
/// nothing for them to say: the defaults.
pub fn current() -> Config {
    if crate::host::is_dry_run() {
        return Config::DEFAULT;
    }
    let now = unsafe { GetTickCount64() };
    let mut read = crate::lock(&READ);
    if read.looked != 0 && now.saturating_sub(read.looked) < LOOK_EVERY_MILLIS {
        return read.config;
    }
    read.looked = now;
    let Some(path) = path() else {
        return read.config;
    };
    let modified = std::fs::metadata(&path).and_then(|meta| meta.modified()).ok();
    if modified == read.modified {
        return read.config;
    }
    read.modified = modified;
    let shown = path.display();
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let (config, unknown) = parse(&text, read.config);
            // Before the line below: it is written only if the log is on.
            crate::log::set_enabled(config.log || crate::host::is_probe());
            if unknown.is_empty() {
                crate::log_info!("config: {shown}: {}", config.describe());
            } else {
                crate::log_info!("config: {shown}: {} (not understood: {unknown:?})", config.describe());
            }
            read.config = config;
        }
        Err(err) => {
            crate::log_info!("config: {shown} can't be read ({err}): {}", Config::default().describe());
            read.config = Config::default();
        }
    }
    read.config
}

/// Whether the settings file turns the log on, read once without writing
/// anything: for the log's start, before the settings are in effect.
pub fn log_wanted() -> bool {
    path().and_then(|path| std::fs::read_to_string(path).ok()).is_some_and(|text| log_wanted_in(&text))
}

fn log_wanted_in(text: &str) -> bool {
    parse(text, Config::DEFAULT).0.log
}

/// Where the settings are: `%APPDATA%\taskbaar\config.toml`.
fn path() -> Option<PathBuf> {
    std::env::var("APPDATA")
        .ok()
        .filter(|appdata| !appdata.is_empty())
        .map(|appdata| PathBuf::from(appdata).join("taskbaar").join("config.toml"))
}

/// The settings a file states, starting from `previous` for whatever it
/// doesn't say or says wrong. With the lines that weren't understood.
fn parse(text: &str, previous: Config) -> (Config, Vec<String>) {
    let mut config = previous;
    let mut section = String::new();
    let mut unknown = Vec::new();
    // A speed is applied once the whole file is read, under the settings of
    // their own it may have: where it is in the file doesn't matter.
    let mut named_speed = None;
    let (mut own_buttons, mut own_pace) = (None, None);
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let numbered = |what: &str| format!("line {}: {what}", number + 1);
        if line.starts_with('[') {
            match line.split_once(']') {
                Some((name, rest)) if rest.trim_start().is_empty() || rest.trim_start().starts_with('#') => {
                    section = name.trim_start_matches('[').trim().trim_matches('"').to_string();
                }
                _ => unknown.push(numbered("a section that doesn't close")),
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            unknown.push(numbered("neither a section nor a setting"));
            continue;
        };
        let value = literal(value);
        let key = (section.as_str(), key.trim().trim_matches('"'));
        let as_whole = || whole(value);
        match key {
            ("taskbar", "running_first") => match boolean(value) {
                Some(found) => config.running_first = found,
                None => unknown.push(numbered("running_first needs true or false")),
            },
            ("taskbar", "follow_active") => match boolean(value) {
                Some(found) => config.follow_active = found,
                None => unknown.push(numbered("follow_active needs true or false")),
            },
            ("taskbar", "overflow_arrows") => match boolean(value) {
                Some(found) => config.overflow_arrows = found,
                None => unknown.push(numbered("overflow_arrows needs true or false")),
            },
            ("scroll", "buttons_per_notch") => match as_whole().filter(|found| (1..=MOST_BUTTONS_PER_NOTCH).contains(found)) {
                Some(found) => own_buttons = Some(found),
                None => unknown.push(numbered("buttons_per_notch needs a number from 1 to 20")),
            },
            ("scroll", "invert") => match boolean(value) {
                Some(found) => config.invert = found,
                None => unknown.push(numbered("invert needs true or false")),
            },
            ("scroll", "animation_ms") => match as_whole().filter(|found| (0..=LONGEST_ANIMATION_MS as i32).contains(found)) {
                Some(found) => config.animation_ms = found as u32,
                None => unknown.push(numbered("animation_ms needs a number of milliseconds from 0 to 2000")),
            },
            ("scroll", "pace_ms") => match as_whole().filter(|found| (0..=LONGEST_PACE_MS as i32).contains(found)) {
                Some(found) => own_pace = Some(found as u32),
                None => unknown.push(numbered("pace_ms needs a number of milliseconds from 0 to 1000")),
            },
            ("scroll", "speed") => match speed(value) {
                Some(found) => named_speed = Some(found),
                None => unknown.push(numbered("speed needs \"slow\", \"medium\" or \"fast\"")),
            },
            ("log", "enabled") => match boolean(value) {
                Some(found) => config.log = found,
                None => unknown.push(numbered("enabled needs true or false")),
            },
            _ => unknown.push(format!("line {}: [{section}] {}", number + 1, key.1)),
        }
    }
    if let Some((buttons, pace)) = named_speed {
        (config.buttons_per_notch, config.pace_ms) = (buttons, pace);
    }
    config.buttons_per_notch = own_buttons.unwrap_or(config.buttons_per_notch);
    config.pace_ms = own_pace.unwrap_or(config.pace_ms);
    (config, unknown)
}

/// A value without the comment after it.
fn literal(value: &str) -> &str {
    value.split('#').next().unwrap_or("").trim()
}

fn boolean(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn whole(value: &str) -> Option<i32> {
    value.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_is_off_unless_the_file_turns_it_on() {
        assert!(!Config::DEFAULT.log, "off by default");
        assert!(!parse("[scroll]\ninvert = true\n", Config::DEFAULT).0.log, "a file that doesn't say");
        let (on, unknown) = parse("[log]\nenabled = true # for a bug report\n", Config::DEFAULT);
        assert!(on.log && unknown.is_empty());
        assert!(!parse("[log]\nenabled = false\n", on).0.log, "and back off");
        assert!(log_wanted_in("[log]\nenabled = true\n"));
        assert!(!log_wanted_in("[log]\nenabled = maybe\n"));
    }

    #[test]
    fn what_the_file_says_goes() {
        let text = "\n\
            # Taskbaar\n\
            [taskbar]\n\
            running_first = false   # fixados e abertos na ordem do Windows\n\
            follow_active = TRUE\n\
            overflow_arrows = false\n\
            [scroll]\n\
            buttons_per_notch = 5\n\
            invert = true\n\
            animation_ms = 150\n\
            pace_ms = 120\n";
        let (config, unknown) = parse(text, Config::default());
        assert_eq!(unknown, Vec::<String>::new());
        assert_eq!(
            config,
            Config { running_first: false, follow_active: true, overflow_arrows: false, buttons_per_notch: 5, invert: true, animation_ms: 150, pace_ms: 120, log: false }
        );
    }

    /// André, 20/12/2026: "As setas deve ser uma opção defaut off nas
    /// configurações em toml apenas".
    #[test]
    fn the_arrows_are_off_unless_the_file_turns_them_on() {
        assert!(!Config::default().overflow_arrows, "off by default");
        assert!(!parse("[taskbar]\nrunning_first = true\n", Config::default()).0.overflow_arrows, "a file that says nothing leaves them off");
        let (config, unknown) = parse("[taskbar]\noverflow_arrows = true\n", Config::default());
        assert_eq!((config, unknown.as_slice()), (Config { overflow_arrows: true, ..Config::default() }, &[] as &[String]));
        assert_eq!(parse("[scroll]\noverflow_arrows = true\n", Config::default()).1, vec!["line 2: [scroll] overflow_arrows".to_string()], "another section's is not this one");
        let (config, unknown) = parse("[taskbar]\noverflow_arrows = false\n", config);
        assert!(!config.overflow_arrows && unknown.is_empty(), "and back off");
    }

    #[test]
    fn the_pace_defaults_to_80_and_stays_within_a_second() {
        assert_eq!(Config::default().pace_ms, 80);
        let (config, unknown) = parse("[scroll]\npace_ms = 0\n", Config::default());
        assert_eq!((config.pace_ms, unknown.len()), (0, 0), "0 turns the pace off");
        let (config, unknown) = parse("[scroll]\npace_ms = 1001\n", Config::default());
        assert_eq!((config.pace_ms, unknown.len()), (80, 1), "over a second is refused");
    }

    #[test]
    fn a_speed_sets_how_far_and_how_often_the_wheel_moves() {
        let speed = |name: &str| {
            let (config, unknown) = parse(&format!("[scroll]\nspeed = {name}\n"), Config::default());
            assert_eq!(unknown, Vec::<String>::new(), "{name}");
            (config.buttons_per_notch, config.pace_ms)
        };
        assert_eq!(speed("\"lenta\""), (1, 150));
        assert_eq!(speed("\"media\""), (3, 80));
        assert_eq!(speed("\"média\""), (3, 80), "with its accent too");
        assert_eq!(speed("rapida"), (6, 40), "quotes or not");
        assert_eq!(speed("\"Rápida\""), (6, 40));
        assert_eq!(speed("\"fast\""), (6, 40), "in English too");
        assert_eq!(speed("\"slow\""), (1, 150));
        assert_eq!(speed("\"medium\""), (3, 80));
        assert_eq!((Config::default().buttons_per_notch, Config::default().pace_ms), (3, 80), "the default is the middle one");
    }

    #[test]
    fn a_setting_of_its_own_wins_over_the_speed_wherever_it_is() {
        let (config, _) = parse("[scroll]\nbuttons_per_notch = 2\nspeed = \"rapida\"\n", Config::default());
        assert_eq!((config.buttons_per_notch, config.pace_ms), (2, 40));
        let (config, _) = parse("[scroll]\nspeed = \"lenta\"\npace_ms = 0\n", Config::default());
        assert_eq!((config.buttons_per_notch, config.pace_ms), (1, 0));
    }

    #[test]
    fn a_speed_not_known_changes_nothing() {
        let (config, unknown) = parse("[scroll]\nspeed = \"turbo\"\n", Config::default());
        assert_eq!(config, Config::default());
        assert_eq!(unknown, vec!["line 2: speed needs \"slow\", \"medium\" or \"fast\"".to_string()]);
    }

    #[test]
    fn what_the_file_doesn_t_say_or_says_wrong_stays_as_it_was() {
        let before = Config { buttons_per_notch: 4, invert: true, ..Config::default() };
        let text = "\
            [scroll]\n\
            buttons_per_notch = 0\n\
            animation_ms = nope\n\
            invert = maybe\n\
            step = 2\n\
            [other]\n\
            follow_active = false\n\
            a line with neither\n";
        let (config, unknown) = parse(text, before);
        assert_eq!(config, before, "nothing understood changes anything");
        assert_eq!(unknown.len(), 6);
        assert!(unknown.contains(&"line 5: [scroll] step".to_string()));
        assert!(unknown.contains(&"line 7: [other] follow_active".to_string()), "a setting of another section is not this one");
        assert_eq!(unknown.last().unwrap(), "line 8: neither a section nor a setting");
    }

    #[test]
    fn a_comment_ends_a_line_and_nothing_else_is_taken_for_it() {
        assert_eq!(literal(" 3 # three"), "3");
        assert_eq!(literal("true"), "true");
        assert_eq!(boolean("False"), Some(false));
        assert_eq!(boolean("yes"), None);
        assert_eq!(whole("-1"), Some(-1));
        assert_eq!(whole("1.5"), None);
    }
}
