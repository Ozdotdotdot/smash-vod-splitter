use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::process::Command;

use crate::ffmpeg::configure_command;
use crate::ocr::GameOcr;
use crate::scan::{SET_LEAD_IN, SET_LEAD_OUT};
use crate::types::{Flag, Game, VodSet};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartGgSet {
    pub id: i64,
    pub round: String,
    pub p1_full: String,
    pub p1_tag: String,
    pub p2_full: String,
    pub p2_tag: String,
    pub score1: i32,
    pub score2: i32,
    pub total_games: usize,
    pub started_at: Option<i64>,
    pub completed_at: i64,
    pub stream_id: Option<i64>,
}

impl StartGgSet {
    pub fn title(&self) -> String {
        if self.round.is_empty() {
            format!("{} vs {}", self.p1_tag, self.p2_tag)
        } else {
            format!("{} - {} vs {}", self.round, self.p1_tag, self.p2_tag)
        }
    }

    pub fn short_score(&self) -> String {
        format!("{}-{}", self.score1, self.score2)
    }

    pub fn is_top_round(&self) -> bool {
        let r = self.round.to_ascii_lowercase();
        r.contains("grand final")
            || r.contains("winners final")
            || r.contains("losers final")
            || r.contains("losers semi")
            || r.contains("winners semi")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartGgBracket {
    pub url: String,
    pub tournament_name: String,
    pub event_name: String,
    pub entrants: Vec<String>,
    pub sets: Vec<StartGgSet>,
}

impl StartGgBracket {
    /// Tournament name to show. `None` for a link that does not carry one.
    pub fn display_tournament(&self) -> Option<String> {
        let name = self.tournament_name.trim();
        (!name.is_empty() && name != UNKNOWN_TOURNAMENT).then(|| name.to_string())
    }
}

/// Stands in for the name when a link has no tournament in it.
const UNKNOWN_TOURNAMENT: &str = "Tournament";

#[derive(Debug, Clone)]
pub struct ParsedStartGgUrl {
    pub tournament_slug: Option<String>,
    pub event_slug: Option<String>,
    pub phase_group_id: Option<i64>,
}

pub fn parse_startgg_url(url: &str) -> Result<ParsedStartGgUrl, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err("Enter a Start.gg URL.".into());
    }
    let without_query = trimmed.split('?').next().unwrap_or(trimmed);
    let parts: Vec<&str> = without_query
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();

    let mut tournament_slug = None;
    let mut event_slug = None;
    let mut phase_group_id = None;

    for i in 0..parts.len() {
        match parts[i] {
            "tournament" if i + 1 < parts.len() => {
                tournament_slug = Some(parts[i + 1].to_string());
            }
            "event" | "events" if i + 1 < parts.len() => {
                event_slug = Some(parts[i + 1].to_string());
            }
            "brackets" => {
                // /brackets/<phase_id>/<phase_group_id>
                if i + 2 < parts.len() {
                    if let Ok(id) = parts[i + 2].parse::<i64>() {
                        phase_group_id = Some(id);
                    }
                }
            }
            _ => {}
        }
    }

    if phase_group_id.is_none() && (tournament_slug.is_none() || event_slug.is_none()) {
        return Err(
            "Could not parse Start.gg URL (expected /tournament/<name>/events/<event>/brackets/...)."
                .into(),
        );
    }
    Ok(ParsedStartGgUrl {
        tournament_slug,
        event_slug,
        phase_group_id,
    })
}

fn http_get_json(url: &str) -> Result<serde_json::Value, String> {
    let mut cmd = Command::new("curl");
    configure_command(&mut cmd);
    cmd.args([
        "-sSL",
        "--max-time",
        "15",
        "-A",
        "Mozilla/5.0 (compatible; SmashVodSplitter/0.2)",
        url,
    ]);
    let out = cmd
        .output()
        .map_err(|e| format!("Failed to run curl: {e}"))?;
    if !out.status.success() {
        return Err(format!("HTTP fetch failed ({})", out.status));
    }
    serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("Invalid Start.gg JSON response: {e}"))
}

fn strip_prefix(full: &str) -> String {
    full.rsplit_once('|')
        .map(|(_, tag)| tag.trim().to_string())
        .unwrap_or_else(|| full.trim().to_string())
}

fn parse_phase_group_sets(val: &serde_json::Value) -> (Vec<String>, Vec<StartGgSet>) {
    let Some(entities) = val.get("entities") else {
        return (Vec::new(), Vec::new());
    };
    let mut entrant_map: HashMap<i64, (String, String)> = HashMap::new();
    let mut entrants = Vec::new();
    if let Some(arr) = entities.get("entrants").and_then(|v| v.as_array()) {
        for e in arr {
            let Some(id) = e.get("id").and_then(|v| v.as_i64()) else {
                continue;
            };
            let full = e
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("?")
                .to_string();
            let tag = strip_prefix(&full);
            entrants.push(tag.clone());
            entrant_map.insert(id, (full, tag));
        }
    }

    let mut sets = Vec::new();
    if let Some(arr) = entities.get("sets").and_then(|v| v.as_array()) {
        for s in arr {
            let Some(id) = s.get("id").and_then(|v| v.as_i64()) else {
                continue;
            };
            let Some(completed_at) = s.get("completedAt").and_then(|v| v.as_i64()) else {
                continue;
            };
            let Some(e1) = s.get("entrant1Id").and_then(|v| v.as_i64()) else {
                continue;
            };
            let Some(e2) = s.get("entrant2Id").and_then(|v| v.as_i64()) else {
                continue;
            };
            let sc1 = s.get("entrant1Score").and_then(|v| v.as_i64()).unwrap_or(-1) as i32;
            let sc2 = s.get("entrant2Score").and_then(|v| v.as_i64()).unwrap_or(-1) as i32;
            if sc1 < 0 || sc2 < 0 || (sc1 + sc2) <= 0 {
                continue; // skip DQs / unreported
            }
            let (p1_full, p1_tag) = entrant_map
                .get(&e1)
                .cloned()
                .unwrap_or_else(|| ("P1".into(), "P1".into()));
            let (p2_full, p2_tag) = entrant_map
                .get(&e2)
                .cloned()
                .unwrap_or_else(|| ("P2".into(), "P2".into()));
            let round = s
                .get("fullRoundText")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let started_at = s.get("startedAt").and_then(|v| v.as_i64());
            let stream_id = s.get("streamId").and_then(|v| v.as_i64());
            sets.push(StartGgSet {
                id,
                round,
                p1_full,
                p1_tag,
                p2_full,
                p2_tag,
                score1: sc1,
                score2: sc2,
                total_games: (sc1 + sc2) as usize,
                started_at,
                completed_at,
                stream_id,
            });
        }
    }
    sets.sort_by_key(|s| (s.completed_at, s.id));
    (entrants, sets)
}

/// Fetches completed sets from a public Start.gg tournament/bracket URL (no API token required).
pub fn fetch_bracket(url: &str) -> Result<StartGgBracket, String> {
    let parsed = parse_startgg_url(url)?;
    let mut tournament_name = parsed
        .tournament_slug
        .clone()
        .unwrap_or_else(|| UNKNOWN_TOURNAMENT.into())
        .replace('-', " ");
    let mut event_name = parsed
        .event_slug
        .clone()
        .unwrap_or_else(|| "Singles".into())
        .replace('-', " ");

    let mut all_entrants = Vec::new();
    let mut all_sets = Vec::new();

    if let Some(pg_id) = parsed.phase_group_id {
        let api = format!(
            "https://www.start.gg/api/-/gg_api./phase_group/{pg_id}?expand[]=sets&expand[]=entrants"
        );
        let val = http_get_json(&api)?;
        let (ents, sets) = parse_phase_group_sets(&val);
        all_entrants.extend(ents);
        all_sets.extend(sets);
    } else if let (Some(tslug), Some(eslug)) = (&parsed.tournament_slug, &parsed.event_slug) {
        let api = format!(
            "https://www.start.gg/api/-/gg_api./tournament/{tslug}/event/{eslug}?expand[]=groups"
        );
        let val = http_get_json(&api)?;
        if let Some(ev) = val.get("entities").and_then(|e| e.get("event")) {
            if let Some(n) = ev.get("name").and_then(|v| v.as_str()) {
                event_name = n.to_string();
            }
        }
        if let Some(groups) = val
            .get("entities")
            .and_then(|e| e.get("groups"))
            .and_then(|g| g.as_array())
        {
            for grp in groups.iter().take(12) {
                if let Some(pg_id) = grp.get("id").and_then(|v| v.as_i64()) {
                    let gapi = format!(
                        "https://www.start.gg/api/-/gg_api./phase_group/{pg_id}?expand[]=sets&expand[]=entrants"
                    );
                    if let Ok(gval) = http_get_json(&gapi) {
                        let (ents, sets) = parse_phase_group_sets(&gval);
                        all_entrants.extend(ents);
                        all_sets.extend(sets);
                    }
                }
            }
        }
    }

    // Capitalize slug fallback nicely
    if let Some(t) = parsed.tournament_slug {
        tournament_name = t
            .split('-')
            .map(|w| {
                let mut cs = w.chars();
                match cs.next() {
                    Some(c) => c.to_uppercase().collect::<String>() + cs.as_str(),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
    }

    // Deduplicate sets by id & sort chronologically
    let mut seen = std::collections::HashSet::new();
    all_sets.retain(|s| seen.insert(s.id));
    all_sets.sort_by_key(|s| (s.completed_at, s.id));
    all_entrants.sort();
    all_entrants.dedup();

    if all_sets.is_empty() {
        return Err("No completed sets found at that Start.gg URL.".into());
    }

    Ok(StartGgBracket {
        url: url.trim().to_string(),
        tournament_name,
        event_name,
        entrants: all_entrants,
        sets: all_sets,
    })
}

fn norm_tag(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn ocr_mentions_tag(ocr: &GameOcr, tag: &str) -> bool {
    let needle = norm_tag(tag);
    if needle.len() < 2 {
        return false;
    }
    let check_field = |text: &str| {
        let hay = norm_tag(text);
        if hay.is_empty() {
            return false;
        }
        hay.contains(&needle) || (needle.len() >= 4 && hay.len() >= 3 && needle.contains(&hay))
    };
    check_field(&ocr.p1_hud)
        || check_field(&ocr.p2_hud)
        || check_field(&ocr.scoreboard)
        || ocr.raw_tokens.iter().any(|t| check_field(t))
}

#[derive(Debug, Clone)]
pub struct AlignedSet {
    pub first_game: usize,
    pub last_game: usize,
    pub sgg_set: Option<StartGgSet>,
    pub score: f64,
}

/// Aligns detected VOD games to Start.gg bracket sets using dynamic programming over
/// exact game counts, inter-game dead-time gaps, `completedAt` deltas, stream tags, and optional OCR.
pub fn align_games_to_bracket(
    games: &[Game],
    bracket: &StartGgBracket,
    game_ocr: &[GameOcr],
) -> Vec<AlignedSet> {
    let n = games.len();
    let m = bracket.sets.len();
    if n == 0 || m == 0 {
        return Vec::new();
    }

    let gap_before = |i: usize| -> f64 {
        if i == 0 {
            999.0
        } else {
            (games[i].go - games[i - 1].stop).max(0.0)
        }
    };

    // Precompute OCR match score for mapping games[a..b] to bracket.sets[k].
    let ocr_score = |a: usize, b: usize, s: &StartGgSet| -> f64 {
        if game_ocr.len() != n {
            return 0.0;
        }
        let mut p1_hits = 0usize;
        let mut p2_hits = 0usize;
        let mut any_ocr = false;
        for g_ocr in &game_ocr[a..b] {
            if !g_ocr.p1_hud.is_empty()
                || !g_ocr.p2_hud.is_empty()
                || !g_ocr.scoreboard.is_empty()
            {
                any_ocr = true;
            }
            if ocr_mentions_tag(g_ocr, &s.p1_tag) {
                p1_hits += 1;
            }
            if ocr_mentions_tag(g_ocr, &s.p2_tag) {
                p2_hits += 1;
            }
        }
        if !any_ocr {
            return 0.0;
        }
        let len = (b - a).max(1) as f64;
        let r1 = p1_hits as f64 / len;
        let r2 = p2_hits as f64 / len;
        let mut sc = 0.0;
        if r1 > 0.0 {
            sc += 5.0 * r1 + 2.0;
        }
        if r2 > 0.0 {
            sc += 5.0 * r2 + 2.0;
        }
        if p1_hits == 0 && p2_hits == 0 {
            sc -= 4.0;
        }
        sc
    };

    // Score a single set block games[a..b] matched to bracket.sets[k].
    let block_score = |a: usize, b: usize, k: usize| -> Option<f64> {
        let len = b - a;
        let s = &bracket.sets[k];
        if len == 0 || len > s.total_games {
            return None;
        }
        // Only allow partial sets at the very start or very end of the VOD.
        let is_exact = len == s.total_games;
        if !is_exact && a != 0 && b != n {
            return None;
        }

        let mut sc = if is_exact { 8.0 } else { 2.0 };

        // Streamed / late-bracket prior
        if s.stream_id.is_some() {
            sc += 4.5;
        }
        if s.is_top_round() {
            sc += 3.5;
        }

        // Boundary dead-time gap before `a`
        if a > 0 {
            let g = gap_before(a);
            if g >= 100.0 {
                sc += 6.0;
            } else if g >= 55.0 {
                sc += 4.0;
            } else if g < 42.0 {
                sc -= 8.0;
            }
        }

        // Penalize swallowing huge dead-time gaps inside a single set
        for i in (a + 1)..b {
            let g = gap_before(i);
            if g >= 140.0 {
                sc -= 7.0;
            } else if g >= 85.0 {
                sc -= 2.5;
            }
        }

        // Visual player-marks consistency
        if a > 0 {
            if let Some(same) = games[a].same_as_prev {
                sc -= same * 2.0; // negative `same` (different players) boosts split
            }
        }
        for i in (a + 1)..b {
            if let Some(same) = games[i].same_as_prev {
                sc += same * 1.0;
            }
        }

        // OCR player tag matching
        sc += ocr_score(a, b, s);

        Some(sc)
    };

    // DP state: dp[b][k] = best score covering games[0..b] ending with bracket.sets[k].
    // Also store parent pointer (prev_a, prev_k: Option<usize>).
    let neg_inf = f64::NEG_INFINITY;
    let mut dp = vec![vec![neg_inf; m]; n + 1];
    let mut parent: Vec<Vec<Option<(usize, Option<usize>)>>> = vec![vec![None; m]; n + 1];

    for b in 1..=n {
        for k in 0..m {
            let max_len = bracket.sets[k].total_games.min(b);
            for len in 1..=max_len {
                let a = b - len;
                let Some(b_sc) = block_score(a, b, k) else {
                    continue;
                };
                if a == 0 {
                    if b_sc > dp[b][k] {
                        dp[b][k] = b_sc;
                        parent[b][k] = Some((0, None));
                    }
                } else {
                    for pk in 0..k {
                        if dp[a][pk] == neg_inf {
                            continue;
                        }
                        let mut trans = dp[a][pk] + b_sc;

                        // Compare Start.gg completedAt delta vs VOD end timestamp delta
                        // (ignore bulk-reported sets where completedAt delta < 180s).
                        let dt_sgg = (bracket.sets[k].completed_at - bracket.sets[pk].completed_at)
                            as f64;
                        let dt_vod = games[b - 1].end - games[a - 1].end;
                        if dt_sgg >= 180.0 && dt_sgg <= 5400.0 {
                            let err = (dt_sgg - dt_vod).abs();
                            if err <= 210.0 {
                                trans += 5.0 * (1.0 - err / 210.0);
                            } else {
                                trans -= ((err - 210.0) / 120.0).min(8.0);
                            }
                        }

                        if trans > dp[b][k] {
                            dp[b][k] = trans;
                            parent[b][k] = Some((a, Some(pk)));
                        }
                    }
                }
            }
        }
    }

    // Pick best ending set covering all n games.
    let mut best_k = None;
    let mut best_sc = neg_inf;
    for k in 0..m {
        if dp[n][k] > best_sc {
            best_sc = dp[n][k];
            best_k = Some(k);
        }
    }

    let Some(mut cur_k) = best_k else {
        return Vec::new();
    };
    let mut cur_b = n;
    let mut out = Vec::new();
    while let Some((a, prev_k)) = parent[cur_b][cur_k] {
        out.push(AlignedSet {
            first_game: a,
            last_game: cur_b - 1,
            sgg_set: Some(bracket.sets[cur_k].clone()),
            score: dp[cur_b][cur_k],
        });
        cur_b = a;
        match prev_k {
            Some(pk) => cur_k = pk,
            None => break,
        }
    }
    out.reverse();
    out
}

/// Applies an aligned Start.gg partition directly onto `games` and returns the rebuilt `VodSet` list.
pub fn apply_aligned_sets(
    games: &mut [Game],
    aligned: &[AlignedSet],
    duration: f64,
) -> Vec<VodSet> {
    let mut sets: Vec<VodSet> = Vec::with_capacity(aligned.len());
    for (k, al) in aligned.iter().enumerate() {
        let set_id = format!("s{}", k + 1);
        for g in &mut games[al.first_game..=al.last_game] {
            g.set_id = Some(set_id.clone());
            g.recommended_split = None;
        }
        let first_g = &games[al.first_game];
        let last_g = &games[al.last_game];
        let mut start = (first_g.go - SET_LEAD_IN).min(first_g.start).max(0.0);
        let mut end = (last_g.stop + SET_LEAD_OUT).max(last_g.end).min(duration);
        if k > 0 {
            let prev_end = sets[k - 1].end;
            if start < prev_end {
                let mid = (first_g.go.max(games[al.first_game - 1].stop)
                    + games[al.first_game - 1].stop)
                    / 2.0;
                let mid = mid.max(start.min(prev_end));
                sets[k - 1].end = mid;
                start = mid;
            }
        }
        if end < start {
            end = start;
        }

        let (label, flags, conf) = if let Some(s) = &al.sgg_set {
            let got = al.last_game - al.first_game + 1;
            let mut fl = Vec::new();
            let mut c = 0.96;
            if got != s.total_games {
                fl.push(Flag::new(
                    "partial_set",
                    format!("{got}/{} games in VOD ({})", s.total_games, s.short_score()),
                ));
                c = 0.72;
            }
            (s.title(), fl, c)
        } else {
            (String::new(), vec![Flag::new("unmatched", "Unmatched")], 0.6)
        };

        sets.push(VodSet {
            id: set_id,
            label,
            start,
            end,
            confidence: conf,
            flags,
            included: true,
            checked: false,
        });
    }
    sets
}
