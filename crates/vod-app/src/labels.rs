//! Words the editor uses for sets, games and what the scan was unsure about.

use vod_core::types::{Flag, Game, VodSet};

/// Splits a Start.gg set title into its round and matchup. Other titles stay whole.
pub fn split_title(label: &str) -> (Option<&str>, &str) {
    match label.split_once(" - ") {
        Some((round, matchup)) if matchup.contains(" vs ") => (Some(round), matchup),
        _ => (None, label),
    }
}

/// Round and title of the set at `index`.
pub fn set_title(index: usize, set: &VodSet) -> (Option<&str>, String) {
    if set.label.is_empty() {
        return (None, format!("Set {}", index + 1));
    }
    let (round, title) = split_title(&set.label);
    (round, title.to_string())
}

/// `Game 3`, or `Game 3 · Decider` when it was renamed.
pub fn game_title(number: usize, game: &Game) -> String {
    if game.label.is_empty() {
        format!("Game {number}")
    } else {
        format!("Game {number} · {}", game.label)
    }
}

/// Number in front of `unit`, as in the 7 of `7m gap @ G3`.
fn number_before(text: &str, unit: &str) -> Option<u32> {
    let head = text.split(unit).next().filter(|h| h.len() < text.len())?;
    let from = head.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    head[from..].parse().ok()
}

fn number_after(text: &str, mark: &str) -> Option<u32> {
    let tail = text.split_once(mark)?.1;
    let to = tail.find(|c: char| !c.is_ascii_digit()).unwrap_or(tail.len());
    tail[..to].parse().ok()
}

/// What a scan flag means, in words for someone who never saw the scanner.
fn explain(flag: &Flag) -> String {
    let msg = flag.message.as_str();
    let game = number_after(msg, "@ G");
    match (flag.code.as_str(), game) {
        ("set_boundary_unsure", Some(n)) => format!("A new set may start at game {n}"),
        ("set_boundary_unsure", None) if msg.contains("prev") => {
            "May belong with the set before it".into()
        }
        ("set_boundary_unsure", None) => "May continue into the next set".into(),
        ("long_gap_inside_set", Some(n)) => match number_before(msg, "m gap") {
            Some(min) => format!("{min}-minute break before game {n}"),
            None => format!("Long break before game {n}"),
        },
        ("single_game_set", _) => "Only one game in this set".into(),
        ("too_many_games", _) => match number_before(msg, " games") {
            Some(n) => format!("{n} games is more than a best of five"),
            None => "More games than a best of five".into(),
        },
        ("partial_set", _) => match (number_before(msg, "/"), number_after(msg, "/")) {
            (Some(got), Some(all)) => format!("Only {got} of {all} games are in the VOD"),
            _ => "Some games are not in the VOD".into(),
        },
        ("unmatched", _) => "No bracket set matched".into(),
        ("video_starts_mid_game", _) => "Video starts mid-game".into(),
        ("video_ends_mid_game", _) => "Video ends mid-game".into(),
        ("start_estimated", _) => "Start was not on screen, so it is estimated".into(),
        ("end_estimated", _) => "Stream cut away early".into(),
        ("timer_gap", _) => "Match timer was hidden for a while".into(),
        ("short_game", _) => match number_before(msg, "s)") {
            Some(s) => format!("Only {s} seconds long"),
            None => "Very short game".into(),
        },
        ("long_game", _) => "Longer than a game should be".into(),
        _ => msg.to_string(),
    }
}

fn reasons(needs_check: bool, flags: &[Flag], vague: &str) -> Vec<String> {
    if !needs_check {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::new();
    for text in flags.iter().map(explain) {
        if !out.contains(&text) {
            out.push(text);
        }
    }
    if out.is_empty() {
        out.push(vague.to_string());
    }
    out
}

/// Why a set needs a look. Empty when it does not.
pub fn set_reasons(set: &VodSet, games: &[&Game]) -> Vec<String> {
    let mut out = reasons(set.needs_check(), &set.flags, "Not sure which games belong here");
    // The scan's best guess at what went wrong, which only the game carries.
    if !out.is_empty() && games.iter().any(|g| is_stale_overlay(g)) {
        out.insert(0, "Overlay didn't change between sets".into());
    }
    out
}

fn is_stale_overlay(game: &Game) -> bool {
    let reason = game.recommended_split.as_deref();
    reason.is_some_and(|r| r.contains("stale"))
}

/// Why a game needs a look. Empty when it does not.
pub fn game_reasons(game: &Game) -> Vec<String> {
    reasons(game.needs_check(), &game.flags, "Not sure about these cuts")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_split_only_when_they_are_round_and_matchup() {
        assert_eq!(
            split_title("Winners Final - Light vs Tweek"),
            (Some("Winners Final"), "Light vs Tweek")
        );
        assert_eq!(split_title("Light vs Tweek"), (None, "Light vs Tweek"));
        assert_eq!(split_title("Day 1 - Friendlies"), (None, "Day 1 - Friendlies"));
    }

    /// The messages are the exact ones `vod-core` writes.
    #[test]
    fn scan_flags_read_as_plain_english() {
        for (code, message, plain) in [
            ("set_boundary_unsure", "Check prev boundary", "May belong with the set before it"),
            ("set_boundary_unsure", "Check next boundary", "May continue into the next set"),
            ("set_boundary_unsure", "Check split @ G3", "A new set may start at game 3"),
            ("long_gap_inside_set", "7m gap @ G12", "7-minute break before game 12"),
            ("single_game_set", "1 game", "Only one game in this set"),
            ("too_many_games", "7 games", "7 games is more than a best of five"),
            ("partial_set", "2/3 games in VOD (2-1)", "Only 2 of 3 games are in the VOD"),
            ("end_estimated", "Cutaway end", "Stream cut away early"),
            ("start_estimated", "Est. start (6:41)", "Start was not on screen, so it is estimated"),
            ("short_game", "Short (25s)", "Only 25 seconds long"),
            ("something_new", "As written", "As written"),
        ] {
            assert_eq!(explain(&Flag::new(code, message)), plain);
        }
    }

    #[test]
    fn low_confidence_alone_still_gets_a_reason() {
        assert!(reasons(false, &[Flag::new("long_game", "Long game")], "vague").is_empty());
        assert_eq!(reasons(true, &[], "vague"), ["vague"]);
        let twice = [Flag::new("long_game", "a"), Flag::new("long_game", "b")];
        assert_eq!(reasons(true, &twice, "vague").len(), 1);
    }
}
