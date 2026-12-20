//! Reads and changes settings in the mod's `config.toml` the way a person
//! would: one line at a time, the comments and everything else kept as they
//! are. The mod rereads the file on its own (see the mod's `config`).

use std::path::PathBuf;

/// Where the settings are: `%APPDATA%\taskbaar\config.toml`.
pub fn path() -> Option<PathBuf> {
    std::env::var("APPDATA")
        .ok()
        .filter(|appdata| !appdata.is_empty())
        .map(|appdata| PathBuf::from(appdata).join("taskbaar").join("config.toml"))
}

/// A section header's name.
fn header(line: &str) -> Option<&str> {
    let line = line.trim();
    line.strip_prefix('[').and_then(|rest| rest.split_once(']')).map(|(name, _)| name.trim().trim_matches('"'))
}

/// A setting line's key and where its `=` is, when the line sets `key`.
fn setting(line: &str, key: &str) -> Option<usize> {
    let trimmed = line.trim_start();
    if trimmed.starts_with('#') {
        return None;
    }
    let eq = line.find('=')?;
    (line[..eq].trim().trim_matches('"') == key).then_some(eq)
}

/// Whether a comment line is `key = ...` made a comment.
fn commented(line: &str, key: &str) -> bool {
    let Some(rest) = line.trim_start().strip_prefix('#') else {
        return false;
    };
    rest.split_once('=').is_some_and(|(name, _)| name.trim() == key)
}

/// The lines of `text`, each with the section it is in.
fn sectioned(text: &str) -> Vec<(String, &str)> {
    let mut section = String::new();
    text.lines()
        .map(|line| {
            if let Some(name) = header(line) {
                section = name.to_string();
            }
            (section.clone(), line)
        })
        .collect()
}

/// The lines put back together, ending as `text` did.
fn joined(lines: &[String], text: &str) -> String {
    let mut out = lines.join("\n");
    if text.ends_with('\n') || text.is_empty() {
        out.push('\n');
    }
    out
}

/// The value `key` has in `[section]`, as written (without quotes or comment).
pub fn get(text: &str, section: &str, key: &str) -> Option<String> {
    sectioned(text).into_iter().find_map(|(in_section, line)| {
        let eq = setting(line, key).filter(|_| in_section == section && header(line).is_none())?;
        let value = line[eq + 1..].split('#').next().unwrap_or("").trim();
        Some(value.trim_matches('"').to_string())
    })
}

/// `text` with `key` of `[section]` set to `value` (written as given).
pub fn set(text: &str, section: &str, key: &str, value: &str) -> String {
    let lines = sectioned(text);
    let mut out: Vec<String> = lines.iter().map(|(_, line)| line.to_string()).collect();
    let in_it = |index: usize| lines[index].0 == section && header(lines[index].1).is_none();
    // Set already: the value changes, the comment after it stays.
    if let Some(index) = (0..lines.len()).find(|&index| in_it(index) && setting(lines[index].1, key).is_some()) {
        let line = lines[index].1;
        let eq = setting(line, key).unwrap_or(0);
        let after = &line[eq + 1..];
        let tail = match after.find('#') {
            Some(hash) => {
                let before = &after[..hash];
                let space = &before[before.trim_end().len()..];
                format!("{space}{}", &after[hash..])
            }
            None => String::new(),
        };
        out[index] = format!("{}= {value}{tail}", &line[..eq]);
        return joined(&out, text);
    }
    let new = format!("{key} = {value}");
    // Only a comment: the setting goes where the comment was.
    if let Some(index) = (0..lines.len()).find(|&index| in_it(index) && commented(lines[index].1, key)) {
        out[index] = new;
        return joined(&out, text);
    }
    // Nowhere: after the last line of its section that says anything.
    if let Some(index) = (0..lines.len()).rev().find(|&index| lines[index].0 == section && !lines[index].1.trim().is_empty()) {
        out.insert(index + 1, new);
        return joined(&out, text);
    }
    let mut text = text.to_string();
    if !text.is_empty() {
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text.push('\n');
    }
    format!("{text}[{section}]\n{new}\n")
}

/// `text` with `key` of `[section]` turned into a comment, if it is set.
pub fn comment_out(text: &str, section: &str, key: &str) -> String {
    let lines = sectioned(text);
    let found = (0..lines.len()).find(|&index| {
        lines[index].0 == section && header(lines[index].1).is_none() && setting(lines[index].1, key).is_some()
    });
    let Some(index) = found else {
        return text.to_string();
    };
    let mut out: Vec<String> = lines.iter().map(|(_, line)| line.to_string()).collect();
    out[index] = format!("# {}", out[index].trim_start());
    joined(&out, text)
}

/// The speeds of the wheel the menu offers, as the mod's `[scroll] speed` names them.
pub const SPEEDS: [&str; 3] = ["slow", "medium", "fast"];

/// What the menu can change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Choice {
    /// One of `SPEEDS`.
    Speed(usize),
    RunningFirst,
    FollowActive,
    Invert,
}

/// What the menu shows checked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    /// Which of `SPEEDS` is in effect: none when settings of their own say
    /// how far or how often the wheel moves.
    pub speed: Option<usize>,
    pub running_first: bool,
    pub follow_active: bool,
    pub invert: bool,
}

/// What the menu shows for the settings in `text`: what the mod would do.
pub fn shown(text: &str) -> Shown {
    let flag = |section: &str, key: &str, default: bool| match get(text, section, key).map(|value| value.to_ascii_lowercase()) {
        Some(value) if value == "true" => true,
        Some(value) if value == "false" => false,
        _ => default,
    };
    let own = get(text, "scroll", "buttons_per_notch").is_some() || get(text, "scroll", "pace_ms").is_some();
    let named = get(text, "scroll", "speed").map_or(Some(1), |name| speed_index(&name));
    Shown {
        speed: if own { None } else { named },
        running_first: flag("taskbar", "running_first", true),
        follow_active: flag("taskbar", "follow_active", true),
        invert: flag("scroll", "invert", false),
    }
}

/// Which of `SPEEDS` a name is, as the mod reads it.
fn speed_index(name: &str) -> Option<usize> {
    match name.to_lowercase().as_str() {
        "lenta" | "slow" => Some(0),
        "medium" | "media" | "média" | "normal" => Some(1),
        "rapida" | "rápida" | "fast" => Some(2),
        _ => None,
    }
}

/// `text` with `choice` made.
pub fn apply(text: &str, choice: Choice) -> String {
    let now = shown(text);
    let flag = |on: bool| if on { "true" } else { "false" };
    match choice {
        Choice::Speed(index) => {
            // Settings of their own would win over the speed chosen.
            let text = comment_out(text, "scroll", "buttons_per_notch");
            let text = comment_out(&text, "scroll", "pace_ms");
            set(&text, "scroll", "speed", &format!("\"{}\"", SPEEDS[index.min(SPEEDS.len() - 1)]))
        }
        Choice::RunningFirst => set(text, "taskbar", "running_first", flag(!now.running_first)),
        Choice::FollowActive => set(text, "taskbar", "follow_active", flag(!now.follow_active)),
        Choice::Invert => set(text, "scroll", "invert", flag(!now.invert)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_shows_what_the_mod_does() {
        assert_eq!(shown(""), Shown { speed: Some(1), running_first: true, follow_active: true, invert: false }, "nothing said: the defaults");
        assert_eq!(shown(FILE).speed, Some(1));
        let text = "[taskbar]\nrunning_first = false\n[scroll]\nspeed = \"Rápida\"\ninvert = TRUE\n";
        assert_eq!(shown(text), Shown { speed: Some(2), running_first: false, follow_active: true, invert: true });
        assert_eq!(shown("[scroll]\nspeed = \"lenta\"\npace_ms = 0\n").speed, None, "a setting of its own: no speed is the one");
        assert_eq!(shown("[scroll]\nspeed = \"medium\"\n").speed, Some(1), "in English");
        assert_eq!(shown("[scroll]\nspeed = \"media\"\n").speed, Some(1), "the Portuguese names still count");
    }

    #[test]
    fn a_speed_chosen_is_the_one_that_counts() {
        let text = set(FILE, "scroll", "buttons_per_notch", "5");
        let text = apply(&text, Choice::Speed(0));
        assert_eq!(get(&text, "scroll", "speed").as_deref(), Some("slow"), "written in English");
        assert_eq!(get(&text, "scroll", "buttons_per_notch"), None, "it would win over the speed");
        assert_eq!(shown(&text).speed, Some(0));
    }

    #[test]
    fn a_checked_item_turns_its_setting_over() {
        let text = apply(FILE, Choice::RunningFirst);
        assert!(!shown(&text).running_first);
        assert!(shown(&apply(&text, Choice::RunningFirst)).running_first);
        assert!(shown(&apply("", Choice::Invert)).invert, "from the default");
        assert!(!shown(&apply("", Choice::FollowActive)).follow_active);
    }

    const FILE: &str = "# Taskbaar\n\
        \n\
        [taskbar]\n\
        # Abertos no topo.\n\
        running_first = true   # o padrão\n\
        follow_active = true\n\
        \n\
        [scroll]\n\
        speed = \"media\"\n\
        # buttons_per_notch = 3\n\
        invert = false\n";

    #[test]
    fn a_value_is_read_from_its_own_section() {
        assert_eq!(get(FILE, "taskbar", "running_first").as_deref(), Some("true"));
        assert_eq!(get(FILE, "scroll", "speed").as_deref(), Some("media"), "without the quotes");
        assert_eq!(get(FILE, "scroll", "running_first"), None, "another section's");
        assert_eq!(get(FILE, "scroll", "buttons_per_notch"), None, "a comment is not a setting");
    }

    #[test]
    fn a_value_set_replaces_the_old_one_and_keeps_its_comment() {
        let text = set(FILE, "taskbar", "running_first", "false");
        assert!(text.contains("running_first = false   # o padrão\n"));
        assert_eq!(text.lines().count(), FILE.lines().count(), "nothing else moves");
        assert!(text.contains("# Abertos no topo.\n"));
        let text = set(FILE, "scroll", "speed", "\"rapida\"");
        assert_eq!(get(&text, "scroll", "speed").as_deref(), Some("rapida"));
    }

    #[test]
    fn a_value_only_in_a_comment_is_written_where_the_comment_was() {
        let text = set(FILE, "scroll", "buttons_per_notch", "5");
        assert!(text.contains("[scroll]\nspeed = \"media\"\nbuttons_per_notch = 5\ninvert"));
    }

    #[test]
    fn a_value_nowhere_goes_at_the_end_of_its_section_or_of_a_new_one() {
        let text = set(FILE, "taskbar", "extra", "1");
        assert!(text.contains("follow_active = true\nextra = 1\n\n[scroll]"));
        let text = set("", "scroll", "invert", "true");
        assert_eq!(text, "[scroll]\ninvert = true\n");
    }

    #[test]
    fn a_value_commented_out_stays_in_the_file_as_a_comment() {
        let text = comment_out(FILE, "scroll", "speed");
        assert!(text.contains("# speed = \"media\"\n"));
        assert_eq!(get(&text, "scroll", "speed"), None);
        assert_eq!(comment_out(FILE, "scroll", "pace_ms"), FILE, "not set: nothing to do");
    }
}
