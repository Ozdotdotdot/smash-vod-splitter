use crate::types::{Game, Project, VodSet, now_unix};

pub const MIN_GAME_DURATION: f64 = 1.0;
/// Two cut times closer than this are the same cut.
pub const SAME_TIME: f64 = 1e-6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    Game(String),
    Set(String),
}

#[derive(Debug, Clone)]
struct Snapshot {
    games: Vec<Game>,
    sets: Vec<VodSet>,
    startgg_url: Option<String>,
    tournament_name: Option<String>,
}

/// Number at the end of an id like `g12`. Ids without one count as zero.
fn id_number(id: &str) -> usize {
    let digits = id.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    id[digits..].parse().unwrap_or(0)
}

/// Validated editing engine with full undo/redo history for games and sets.
pub struct EditorModel {
    pub project: Project,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// Number the next created game or set gets. Always above every id in the project.
    next_id: usize,
}

impl EditorModel {
    pub fn new(project: Project) -> Self {
        let mut m = Self {
            project,
            undo: Vec::new(),
            redo: Vec::new(),
            next_id: 1,
        };
        m.reserve_ids();
        m.normalize();
        m
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn alloc_id(&mut self, prefix: &str) -> String {
        let id = format!("{prefix}{}", self.next_id);
        self.next_id += 1;
        id
    }

    fn reserve_ids(&mut self) {
        let games = self.project.games.iter().map(|g| g.id.as_str());
        let sets = self.project.sets.iter().map(|s| s.id.as_str());
        let highest = games.chain(sets).map(id_number).max().unwrap_or(0);
        self.next_id = self.next_id.max(highest.saturating_add(1));
    }

    /// Swaps `snap` into the project and returns what it replaced.
    fn swap_snapshot(&mut self, snap: Snapshot) -> Snapshot {
        let p = &mut self.project;
        let was = Snapshot {
            games: std::mem::replace(&mut p.games, snap.games),
            sets: std::mem::replace(&mut p.sets, snap.sets),
            startgg_url: std::mem::replace(&mut p.startgg_url, snap.startgg_url),
            tournament_name: std::mem::replace(&mut p.tournament_name, snap.tournament_name),
        };
        p.updated_unix = now_unix();
        was
    }

    fn push_undo(&mut self) {
        self.undo.push(Snapshot {
            games: self.project.games.clone(),
            sets: self.project.sets.clone(),
            startgg_url: self.project.startgg_url.clone(),
            tournament_name: self.project.tournament_name.clone(),
        });
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn undo(&mut self) -> bool {
        let Some(snap) = self.undo.pop() else {
            return false;
        };
        let was = self.swap_snapshot(snap);
        self.redo.push(was);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(snap) = self.redo.pop() else {
            return false;
        };
        let was = self.swap_snapshot(snap);
        self.undo.push(was);
        true
    }

    /// Enforces all invariants: games sorted by start, clamped to `[0, duration]`,
    /// minimum length `MIN_GAME_DURATION`, no orphan set IDs, and set bounds wrap member games.
    pub fn normalize(&mut self) {
        let dur = self.project.media.duration.max(MIN_GAME_DURATION);
        for g in &mut self.project.games {
            g.start = g.start.clamp(0.0, (dur - MIN_GAME_DURATION).max(0.0));
            g.end = g.end.clamp(g.start + MIN_GAME_DURATION, dur);
        }
        self.project
            .games
            .sort_by(|a, b| a.start.total_cmp(&b.start).then(a.id.cmp(&b.id)));

        // Remove sets with zero games and sync bounds for remaining sets.
        let mut kept_sets = Vec::new();
        for mut s in std::mem::take(&mut self.project.sets) {
            let members: Vec<&Game> = self
                .project
                .games
                .iter()
                .filter(|g| g.set_id.as_deref() == Some(s.id.as_str()))
                .collect();
            if members.is_empty() {
                continue;
            }
            let min_start = members
                .iter()
                .map(|g| g.start)
                .reduce(f64::min)
                .unwrap_or(0.0);
            let max_end = members
                .iter()
                .map(|g| g.end)
                .reduce(f64::max)
                .unwrap_or(dur);
            s.start = min_start;
            s.end = max_end;
            kept_sets.push(s);
        }
        kept_sets.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.id.cmp(&b.id)));
        self.project.sets = kept_sets;
        self.project.updated_unix = now_unix();
    }

    /// The first (for `Start`) or last (for `End`) game belonging to `set_id`.
    fn set_outer_game(&self, set_id: &str, edge: Edge) -> Option<&Game> {
        let members = self
            .project
            .games
            .iter()
            .filter(|g| g.set_id.as_deref() == Some(set_id));
        match edge {
            Edge::Start => members.min_by(|a, b| a.start.total_cmp(&b.start)),
            Edge::End => members.max_by(|a, b| a.end.total_cmp(&b.end)),
        }
    }

    /// Where `sel`'s `edge` lands when moved to `t`: inside the VOD and at least one second away
    /// from the opposite edge. A set's outer edges stay synced with its first and last games.
    pub fn clamp_trim(&self, sel: &Selection, edge: Edge, t: f64) -> Option<f64> {
        let dur = self.project.media.duration;
        let g = match sel {
            Selection::Game(id) => self.project.games.iter().find(|g| &g.id == id)?,
            Selection::Set(id) => {
                self.project.sets.iter().find(|s| &s.id == id)?;
                self.set_outer_game(id, edge)?
            }
        };
        let (lo, hi) = match edge {
            Edge::Start => (0.0, (g.end - MIN_GAME_DURATION).max(0.0)),
            Edge::End => ((g.start + MIN_GAME_DURATION).min(dur), dur),
        };
        Some(t.max(lo).min(hi))
    }

    /// `false`, without an undo step, when the cut would stay where it is.
    pub fn trim_game(&mut self, game_id: &str, edge: Edge, new_t: f64) -> bool {
        let Some(idx) = self.project.games.iter().position(|g| g.id == game_id) else {
            return false;
        };
        let sel = Selection::Game(game_id.to_string());
        let Some(at) = self.clamp_trim(&sel, edge, new_t) else {
            return false;
        };
        let g = &self.project.games[idx];
        let old = match edge {
            Edge::Start => g.start,
            Edge::End => g.end,
        };
        if (at - old).abs() < SAME_TIME {
            return false;
        }
        self.push_undo();
        let g = &mut self.project.games[idx];
        match edge {
            Edge::Start => {
                g.start = at;
                g.start_confidence = 1.0;
            }
            Edge::End => {
                g.end = at;
                g.end_confidence = 1.0;
            }
        }
        g.confidence = g.start_confidence.min(g.end_confidence);
        self.normalize();
        true
    }

    /// Trims a set's outer edge by trimming its first or last game in sync.
    /// `false`, without an undo step, when the cut would stay where it is.
    pub fn trim_set(&mut self, set_id: &str, edge: Edge, new_t: f64) -> bool {
        if !self.project.sets.iter().any(|s| s.id == set_id) {
            return false;
        }
        let Some(outer_id) = self.set_outer_game(set_id, edge).map(|g| g.id.clone()) else {
            return false;
        };
        self.trim_game(&outer_id, edge, new_t)
    }

    pub fn split_game(&mut self, game_id: &str, at: f64) -> Option<String> {
        let idx = self.project.games.iter().position(|g| g.id == game_id)?;
        let orig = self.project.games[idx].clone();
        if at <= orig.start + MIN_GAME_DURATION || at >= orig.end - MIN_GAME_DURATION {
            return None;
        }
        self.push_undo();
        let new_id = self.alloc_id("g");
        self.project.games[idx].end = at;
        self.project.games[idx].stop = at;
        let second = Game {
            id: new_id.clone(),
            start: at,
            end: orig.end,
            go: at,
            stop: orig.stop.max(at),
            start_confidence: 1.0,
            end_confidence: orig.end_confidence,
            confidence: orig.end_confidence,
            flags: Vec::new(),
            label: String::new(),
            included: orig.included,
            checked: false,
            set_id: orig.set_id,
            same_as_prev: Some(0.5),
            recommended_split: None,
            ocr_players: orig.ocr_players,
        };
        self.project.games.insert(idx + 1, second);
        self.normalize();
        Some(new_id)
    }

    /// Whether the next game in time belongs to the same set, so the two can become one.
    pub fn can_merge_with_next(&self, game_id: &str) -> bool {
        let games = &self.project.games;
        games
            .iter()
            .position(|g| g.id == game_id)
            .and_then(|i| Some((&games[i], games.get(i + 1)?)))
            .is_some_and(|(g, next)| g.set_id == next.set_id)
    }

    pub fn merge_with_next(&mut self, game_id: &str) -> bool {
        if !self.can_merge_with_next(game_id) {
            return false;
        }
        let Some(idx) = self.project.games.iter().position(|g| g.id == game_id) else {
            return false;
        };
        self.push_undo();
        let next = self.project.games.remove(idx + 1);
        let cur = &mut self.project.games[idx];
        cur.end = cur.end.max(next.end);
        cur.stop = cur.stop.max(next.stop);
        cur.end_confidence = next.end_confidence;
        cur.confidence = cur.start_confidence.min(cur.end_confidence);
        self.normalize();
        true
    }

    /// Starts a new set at `game_id`, moving `game_id` and all later games from its current set.
    pub fn break_set_at(&mut self, game_id: &str) -> Option<String> {
        let idx = self.project.games.iter().position(|g| g.id == game_id)?;
        let old_set_id = self.project.games[idx].set_id.clone()?;
        // Must have at least one earlier game in the same set to break
        let has_earlier = self.project.games[..idx]
            .iter()
            .any(|g| g.set_id.as_deref() == Some(old_set_id.as_str()));
        if !has_earlier {
            return None;
        }
        self.push_undo();
        let number = self.project.games[..idx]
            .iter()
            .filter(|g| g.set_id.as_deref() == Some(old_set_id.as_str()))
            .count()
            + 1;
        let new_set_id = self.alloc_id("s");
        let mut min_s = f64::INFINITY;
        let mut max_e = 0.0f64;
        for g in &mut self.project.games[idx..] {
            if g.set_id.as_deref() == Some(old_set_id.as_str()) {
                g.set_id = Some(new_set_id.clone());
                min_s = min_s.min(g.start);
                max_e = max_e.max(g.end);
            }
        }
        self.project.games[idx].recommended_split = None;
        self.project.sets.push(VodSet {
            id: new_set_id.clone(),
            label: String::new(),
            start: min_s,
            end: max_e,
            confidence: 1.0,
            flags: Vec::new(),
            included: true,
            checked: false,
        });
        // Shrink old set's end down to its last remaining member
        if let Some(old_set) = self.project.sets.iter_mut().find(|s| s.id == old_set_id) {
            if let Some(last_end) = self
                .project
                .games
                .iter()
                .filter(|g| g.set_id.as_deref() == Some(old_set_id.as_str()))
                .map(|g| g.end)
                .reduce(f64::max)
            {
                old_set.end = last_end;
            }
            // Doubts about this very split are settled now.
            let asked = old_set.flags.len();
            let here = format!("@ G{number}");
            old_set
                .flags
                .retain(|f| !f.message.ends_with(&here) && (f.code != "too_many_games" || number > 6));
            if old_set.flags.is_empty() && asked > 0 {
                old_set.confidence = 1.0;
            }
        }
        self.normalize();
        Some(new_set_id)
    }

    /// Joins `set_id` with the next set in time order.
    pub fn join_set_with_next(&mut self, set_id: &str) -> bool {
        let Some(idx) = self.project.sets.iter().position(|s| s.id == set_id) else {
            return false;
        };
        if idx + 1 >= self.project.sets.len() {
            return false;
        }
        self.push_undo();
        let next = self.project.sets.remove(idx + 1);
        for g in &mut self.project.games {
            if g.set_id.as_deref() == Some(next.id.as_str()) {
                g.set_id = Some(set_id.to_string());
            }
        }
        self.project.sets[idx].end = self.project.sets[idx].end.max(next.end);
        self.normalize();
        true
    }

    pub fn add_game(&mut self, start: f64, end: f64) -> String {
        let dur = self.project.media.duration.max(MIN_GAME_DURATION);
        let s = start.clamp(0.0, (dur - MIN_GAME_DURATION).max(0.0));
        let e = end.clamp(s + MIN_GAME_DURATION, dur);
        self.push_undo();
        let id = self.alloc_id("g");
        // Attach to containing set if any
        let set_id = self
            .project
            .sets
            .iter()
            .find(|st| s >= st.start - 5.0 && e <= st.end + 5.0)
            .map(|st| st.id.clone());
        self.project.games.push(Game {
            id: id.clone(),
            start: s,
            end: e,
            go: s,
            stop: e,
            start_confidence: 1.0,
            end_confidence: 1.0,
            confidence: 1.0,
            flags: Vec::new(),
            label: String::new(),
            included: true,
            checked: true,
            set_id,
            same_as_prev: None,
            recommended_split: None,
            ocr_players: None,
        });
        self.normalize();
        id
    }

    pub fn toggle_game_included(&mut self, game_id: &str) -> bool {
        let Some(idx) = self.project.games.iter().position(|g| g.id == game_id) else {
            return false;
        };
        self.push_undo();
        self.project.games[idx].included = !self.project.games[idx].included;
        self.project.updated_unix = now_unix();
        true
    }

    pub fn toggle_set_included(&mut self, set_id: &str) -> bool {
        let Some(idx) = self.project.sets.iter().position(|s| s.id == set_id) else {
            return false;
        };
        self.push_undo();
        let new_val = !self.project.sets[idx].included;
        self.project.sets[idx].included = new_val;
        for g in &mut self.project.games {
            if g.set_id.as_deref() == Some(set_id) {
                g.included = new_val;
            }
        }
        self.project.updated_unix = now_unix();
        true
    }

    pub fn set_game_checked(&mut self, game_id: &str, checked: bool) -> bool {
        let Some(idx) = self.project.games.iter().position(|g| g.id == game_id) else {
            return false;
        };
        if self.project.games[idx].checked == checked {
            return false;
        }
        self.push_undo();
        self.project.games[idx].checked = checked;
        self.project.updated_unix = now_unix();
        true
    }

    pub fn set_set_checked(&mut self, set_id: &str, checked: bool) -> bool {
        let Some(idx) = self.project.sets.iter().position(|s| s.id == set_id) else {
            return false;
        };
        if self.project.sets[idx].checked == checked {
            return false;
        }
        self.push_undo();
        self.project.sets[idx].checked = checked;
        self.project.updated_unix = now_unix();
        true
    }

    pub fn set_game_label(&mut self, game_id: &str, label: String) -> bool {
        let Some(idx) = self.project.games.iter().position(|g| g.id == game_id) else {
            return false;
        };
        if self.project.games[idx].label == label {
            return false;
        }
        self.push_undo();
        self.project.games[idx].label = label;
        self.project.updated_unix = now_unix();
        true
    }

    pub fn set_set_label(&mut self, set_id: &str, label: String) -> bool {
        let Some(idx) = self.project.sets.iter().position(|s| s.id == set_id) else {
            return false;
        };
        if self.project.sets[idx].label == label {
            return false;
        }
        self.push_undo();
        self.project.sets[idx].label = label;
        self.project.updated_unix = now_unix();
        true
    }

    pub fn apply_startgg_alignment(
        &mut self,
        games: Vec<Game>,
        sets: Vec<VodSet>,
        url: String,
        tournament_name: Option<String>,
    ) {
        self.push_undo();
        self.project.games = games;
        self.project.sets = sets;
        self.project.startgg_url = Some(url);
        self.project.tournament_name = tournament_name;
        self.reserve_ids();
        self.normalize();
    }

    /// Pastes a newline-separated list of set titles starting at `start_set_id`.
    pub fn paste_set_labels(&mut self, start_set_id: &str, text: &str) -> usize {
        let Some(start_idx) = self.project.sets.iter().position(|s| s.id == start_set_id) else {
            return 0;
        };
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.is_empty() {
            return 0;
        }
        self.push_undo();
        let mut count = 0;
        for (offset, line) in lines.into_iter().enumerate() {
            if let Some(s) = self.project.sets.get_mut(start_idx + offset) {
                s.label = line.to_string();
                count += 1;
            }
        }
        self.project.updated_unix = now_unix();
        count
    }

    pub fn contains(&self, sel: &Selection) -> bool {
        match sel {
            Selection::Game(id) => self.project.games.iter().any(|g| &g.id == id),
            Selection::Set(id) => self.project.sets.iter().any(|s| &s.id == id),
        }
    }

    /// `sel` while it exists, otherwise the item of the same kind starting closest to `at`.
    pub fn resolve_selection(&self, sel: Option<&Selection>, at: f64) -> Option<Selection> {
        let sel = sel?;
        if self.contains(sel) {
            return Some(sel.clone());
        }
        let near = |a: f64, b: f64| (a - at).abs().total_cmp(&(b - at).abs());
        let game = || {
            let games = self.project.games.iter();
            games
                .min_by(|a, b| near(a.start, b.start))
                .map(|g| Selection::Game(g.id.clone()))
        };
        let set = || {
            let sets = self.project.sets.iter();
            sets.min_by(|a, b| near(a.start, b.start))
                .map(|s| Selection::Set(s.id.clone()))
        };
        match sel {
            Selection::Game(_) => game(),
            Selection::Set(_) => set().or_else(game),
        }
    }

    /// Finds the next item needing review after `current`, wrapping around.
    pub fn next_to_check(&self, current: Option<&Selection>) -> Option<Selection> {
        let mut items: Vec<Selection> = Vec::new();
        for s in &self.project.sets {
            items.push(Selection::Set(s.id.clone()));
            for g in &self.project.games {
                if g.set_id.as_deref() == Some(s.id.as_str()) {
                    items.push(Selection::Game(g.id.clone()));
                }
            }
        }
        for g in &self.project.games {
            if g.set_id.is_none() {
                items.push(Selection::Game(g.id.clone()));
            }
        }
        if items.is_empty() {
            return None;
        }
        let start_pos = current
            .and_then(|c| items.iter().position(|x| x == c))
            .map(|p| (p + 1) % items.len())
            .unwrap_or(0);

        let needs = |sel: &Selection| match sel {
            Selection::Game(id) => self
                .project
                .games
                .iter()
                .find(|g| &g.id == id)
                .map(Game::needs_check)
                .unwrap_or(false),
            Selection::Set(id) => self
                .project
                .sets
                .iter()
                .find(|s| &s.id == id)
                .map(VodSet::needs_check)
                .unwrap_or(false),
        };

        for offset in 0..items.len() {
            let candidate = &items[(start_pos + offset) % items.len()];
            if needs(candidate) {
                return Some(candidate.clone());
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Media;
    use std::path::PathBuf;

    fn sample_model() -> EditorModel {
        let media = Media {
            duration: 1200.0,
            fps: 60.0,
            width: 1280,
            height: 720,
            ..Default::default()
        };
        let mut p = Project::new("test".into(), PathBuf::from("/tmp/v.mp4"), media);
        p.sets.push(VodSet {
            id: "s1".into(),
            label: "Winners Finals".into(),
            start: 10.0,
            end: 500.0,
            confidence: 0.9,
            flags: vec![],
            included: true,
            checked: false,
        });
        for i in 0..4 {
            let s = 15.0 + i as f64 * 120.0;
            p.games.push(Game {
                id: format!("g{}", i + 1),
                start: s,
                end: s + 100.0,
                go: s + 4.0,
                stop: s + 95.0,
                start_confidence: 0.95,
                end_confidence: 0.95,
                confidence: 0.95,
                flags: vec![],
                label: String::new(),
                included: true,
                checked: false,
                set_id: Some("s1".into()),
                same_as_prev: Some(0.9),
                recommended_split: None,
                ocr_players: None,
            });
        }
        EditorModel::new(p)
    }

    fn assert_invariants(m: &EditorModel) {
        let dur = m.project.media.duration;
        for w in m.project.games.windows(2) {
            assert!(w[0].start <= w[1].start);
        }
        for g in &m.project.games {
            assert!(g.start >= 0.0 && g.end <= dur + 1e-6);
            assert!(g.end - g.start >= MIN_GAME_DURATION - 1e-6);
            if let Some(sid) = &g.set_id {
                let s = m.project.sets.iter().find(|s| &s.id == sid).unwrap();
                assert!(s.start <= g.start + 1e-6);
                assert!(s.end >= g.end - 1e-6);
            }
        }
        for s in &m.project.sets {
            let members: Vec<&Game> = m
                .project
                .games
                .iter()
                .filter(|g| g.set_id.as_deref() == Some(s.id.as_str()))
                .collect();
            assert!(!members.is_empty());
            let min_start = members.iter().map(|g| g.start).reduce(f64::min).unwrap();
            let max_end = members.iter().map(|g| g.end).reduce(f64::max).unwrap();
            assert!((s.start - min_start).abs() < 1e-6);
            assert!((s.end - max_end).abs() < 1e-6);
        }
    }

    #[test]
    fn edit_and_undo_redo_roundtrip() {
        let mut m = sample_model();
        assert_invariants(&m);
        let new_id = m.split_game("g2", 180.0).unwrap();
        assert_eq!(m.project.games.len(), 5);
        assert_invariants(&m);

        let new_set = m.break_set_at(&new_id).unwrap();
        assert_eq!(m.project.sets.len(), 2);
        assert_invariants(&m);

        assert!(m.join_set_with_next("s1"));
        assert_eq!(m.project.sets.len(), 1);
        assert_invariants(&m);

        // Undo everything back to original
        while m.undo() {
            assert_invariants(&m);
        }
        assert_eq!(m.project.games.len(), 4);
        assert_eq!(m.project.sets.len(), 1);
        let _ = new_set;
    }

    #[test]
    fn trims_clamp_and_skip_undo_when_nothing_moves() {
        let mut m = sample_model();
        // g1 runs 15..115 and starts its set at 10.
        assert!(!m.trim_game("g1", Edge::Start, 15.0));
        assert!(!m.can_undo());

        assert!(m.trim_game("g1", Edge::Start, 500.0));
        assert_eq!(m.project.games[0].start, 114.0);
        assert!(!m.trim_game("g1", Edge::Start, 900.0), "already at the limit");
        assert!(m.undo());
        assert_eq!(m.project.games[0].start, 15.0);
        assert!(!m.can_undo(), "one step for one move");

        assert!(m.trim_game("g4", Edge::End, 5000.0));
        assert_eq!(m.project.games[3].end, 1200.0);
        assert!(!m.trim_game("g4", Edge::End, 5001.0));
        assert!(!m.trim_game("missing", Edge::End, 50.0));
        assert_invariants(&m);
    }

    #[test]
    fn set_and_outer_game_trims_stay_synced() {
        let mut m = sample_model();
        // normalize syncs s1 (initially 10..500) to its outer games (15..475).
        assert_eq!((m.project.sets[0].start, m.project.sets[0].end), (15.0, 475.0));

        let s1 = Selection::Set("s1".into());
        assert_eq!(m.clamp_trim(&s1, Edge::Start, 60.0), Some(60.0));
        assert_eq!(m.clamp_trim(&s1, Edge::Start, 500.0), Some(114.0));
        assert_eq!(m.clamp_trim(&s1, Edge::End, 450.0), Some(450.0));
        assert_eq!(m.clamp_trim(&s1, Edge::End, 60.0), Some(376.0));
        assert_eq!(m.clamp_trim(&s1, Edge::End, 9e9), Some(1200.0));
        assert_eq!(m.clamp_trim(&Selection::Set("x".into()), Edge::End, 1.0), None);

        // Trimming the set inward pulls Game 1's start with it in one undo step.
        assert!(m.trim_set("s1", Edge::Start, 35.0));
        assert_eq!(m.project.sets[0].start, 35.0);
        assert_eq!(m.project.games[0].start, 35.0);
        assert!(!m.trim_set("s1", Edge::Start, 35.0));
        assert!(m.undo());
        assert!(!m.can_undo());
        assert_eq!(m.project.sets[0].start, 15.0);
        assert_eq!(m.project.games[0].start, 15.0);

        // Trimming Game 1 inward pulls Set 1's start with it so Set exports match.
        assert!(m.trim_game("g1", Edge::Start, 40.0));
        assert_eq!(m.project.sets[0].start, 40.0);
        assert!(m.trim_game("g4", Edge::End, 440.0));
        assert_eq!(m.project.sets[0].end, 440.0);
        assert_invariants(&m);
    }

    #[test]
    fn ids_stay_unique_after_a_reload() {
        let mut m = sample_model();
        m.split_game("g1", 60.0).unwrap();
        m.split_game("g2", 180.0).unwrap();
        assert!(m.merge_with_next("g1"));
        let json = serde_json::to_string(&m.project).unwrap();

        let mut m = EditorModel::new(serde_json::from_str(&json).unwrap());
        for id in ["g1", "g2", "g3", "g4"] {
            let g = m.project.games.iter().find(|g| g.id == id).unwrap();
            let mid = (g.start + g.end) / 2.0;
            m.split_game(id, mid).unwrap();
        }
        m.break_set_at("g3").unwrap();
        let ids = m.project.games.iter().map(|g| &g.id);
        let ids: std::collections::HashSet<_> =
            ids.chain(m.project.sets.iter().map(|s| &s.id)).collect();
        assert_eq!(ids.len(), m.project.games.len() + m.project.sets.len());
        assert_eq!((id_number("g204"), id_number("game"), id_number("")), (204, 0, 0));
    }

    #[test]
    fn merge_stays_inside_the_set() {
        let mut m = sample_model();
        m.break_set_at("g3").unwrap();
        assert!(m.can_merge_with_next("g1"));
        assert!(!m.can_merge_with_next("g2"));
        assert!(!m.merge_with_next("g2"));
        assert!(!m.can_merge_with_next("g4"), "last game");
        assert_eq!(m.project.games.len(), 4);
        assert!(m.merge_with_next("g3"));
        assert_invariants(&m);
    }

    #[test]
    fn undo_reverts_the_matched_bracket() {
        let mut m = sample_model();
        let (games, sets) = (m.project.games.clone(), m.project.sets.clone());
        let name = Some("Supernova 2026".to_string());
        m.apply_startgg_alignment(games, sets, "https://www.start.gg/a".into(), name.clone());
        assert!(m.undo());
        assert_eq!(m.project.startgg_url, None);
        assert_eq!(m.project.tournament_name, None);
        assert!(m.redo());
        assert_eq!(m.project.tournament_name, name);
        assert_eq!(m.project.startgg_url.as_deref(), Some("https://www.start.gg/a"));
    }

    #[test]
    fn splitting_where_the_scan_was_unsure_settles_it() {
        let mut m = sample_model();
        let flag = |code: &str, msg: &str| crate::types::Flag::new(code, msg);
        m.project.sets[0].confidence = 0.6;
        m.project.sets[0].flags = vec![
            flag("set_boundary_unsure", "Check split @ G3"),
            flag("too_many_games", "7 games"),
        ];
        assert!(m.break_set_at("g3").is_some());
        assert!(!m.project.sets[0].needs_check());
        m.undo();
        assert!(m.project.sets[0].needs_check());

        assert!(m.break_set_at("g2").is_some(), "another place leaves the question open");
        assert_eq!(m.project.sets[0].flags.len(), 1);
        assert!(m.project.sets[0].needs_check());
    }

    #[test]
    fn a_dead_selection_moves_to_the_nearest_item() {
        let mut m = sample_model();
        let new_id = m.split_game("g3", 300.0).unwrap();
        let sel = Selection::Game(new_id);
        assert_eq!(m.resolve_selection(Some(&sel), 300.0), Some(sel.clone()));
        m.undo();
        let g3 = Some(Selection::Game("g3".into()));
        assert_eq!(m.resolve_selection(Some(&sel), 300.0), g3);
        let dead_set = Selection::Set("s77".into());
        let s1 = Some(Selection::Set("s1".into()));
        assert_eq!(m.resolve_selection(Some(&dead_set), 300.0), s1);
        assert_eq!(m.resolve_selection(None, 300.0), None);
    }

    #[test]
    fn approving_twice_is_one_undo_step() {
        let mut m = sample_model();
        assert!(m.set_game_checked("g1", true));
        assert!(!m.set_game_checked("g1", true));
        m.undo();
        assert!(!m.can_undo());
    }

    #[test]
    fn fuzz_random_edits_preserve_invariants() {
        let mut m = sample_model();
        let mut state: u64 = 0x5EED_CAFE_1234_5678;
        let mut next_u64 = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };

        for _ in 0..2000 {
            let op = next_u64() % 10;
            match op {
                0 => {
                    if !m.project.games.is_empty() {
                        let idx = (next_u64() as usize) % m.project.games.len();
                        let id = m.project.games[idx].id.clone();
                        let edge = if next_u64() % 2 == 0 {
                            Edge::Start
                        } else {
                            Edge::End
                        };
                        let t = (next_u64() % 1300) as f64 - 50.0;
                        m.trim_game(&id, edge, t);
                    }
                }
                9 => {
                    if !m.project.sets.is_empty() {
                        let idx = (next_u64() as usize) % m.project.sets.len();
                        let id = m.project.sets[idx].id.clone();
                        let edge = if next_u64() % 2 == 0 {
                            Edge::Start
                        } else {
                            Edge::End
                        };
                        let t = (next_u64() % 1300) as f64 - 50.0;
                        m.trim_set(&id, edge, t);
                    }
                }
                1 => {
                    if m.project.games.len() < 20 {
                        let idx = (next_u64() as usize) % m.project.games.len();
                        let id = m.project.games[idx].id.clone();
                        let mid = (m.project.games[idx].start + m.project.games[idx].end) / 2.0;
                        m.split_game(&id, mid);
                    }
                }
                2 => {
                    if m.project.games.len() > 2 {
                        let idx = (next_u64() as usize) % (m.project.games.len() - 1);
                        let id = m.project.games[idx].id.clone();
                        m.merge_with_next(&id);
                    }
                }
                3 => {
                    if !m.project.games.is_empty() {
                        let idx = (next_u64() as usize) % m.project.games.len();
                        let id = m.project.games[idx].id.clone();
                        m.break_set_at(&id);
                    }
                }
                4 => {
                    if m.project.sets.len() > 1 {
                        let idx = (next_u64() as usize) % (m.project.sets.len() - 1);
                        let id = m.project.sets[idx].id.clone();
                        m.join_set_with_next(&id);
                    }
                }
                5 => {
                    if m.project.games.len() < 20 {
                        let s = (next_u64() % 1100) as f64;
                        m.add_game(s, s + 40.0);
                    }
                }
                6 => {
                    m.undo();
                }
                7 => {
                    m.redo();
                }
                _ => {
                    if !m.project.sets.is_empty() {
                        let idx = (next_u64() as usize) % m.project.sets.len();
                        let id = m.project.sets[idx].id.clone();
                        m.toggle_set_included(&id);
                    }
                }
            }
            assert_invariants(&m);
        }
    }
}
