use crate::types::{Game, Project, VodSet, now_unix};

pub const MIN_GAME_DURATION: f64 = 1.0;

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
}

/// Validated editing engine with full undo/redo history for games and sets.
pub struct EditorModel {
    pub project: Project,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    next_id: usize,
}

impl EditorModel {
    pub fn new(project: Project) -> Self {
        let next_id = project.games.len() + project.sets.len() + 100;
        let mut m = Self {
            project,
            undo: Vec::new(),
            redo: Vec::new(),
            next_id,
        };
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
        self.next_id += 1;
        format!("{prefix}{}", self.next_id)
    }

    fn push_undo(&mut self) {
        self.undo.push(Snapshot {
            games: self.project.games.clone(),
            sets: self.project.sets.clone(),
        });
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn undo(&mut self) -> bool {
        if let Some(snap) = self.undo.pop() {
            self.redo.push(Snapshot {
                games: std::mem::replace(&mut self.project.games, snap.games),
                sets: std::mem::replace(&mut self.project.sets, snap.sets),
            });
            self.project.updated_unix = now_unix();
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Some(snap) = self.redo.pop() {
            self.undo.push(Snapshot {
                games: std::mem::replace(&mut self.project.games, snap.games),
                sets: std::mem::replace(&mut self.project.sets, snap.sets),
            });
            self.project.updated_unix = now_unix();
            true
        } else {
            false
        }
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
            s.start = s.start.min(min_start).clamp(0.0, min_start);
            s.end = s.end.max(max_end).clamp(max_end, dur);
            kept_sets.push(s);
        }
        kept_sets.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.id.cmp(&b.id)));
        self.project.sets = kept_sets;
        self.project.updated_unix = now_unix();
    }

    pub fn trim_game(&mut self, game_id: &str, edge: Edge, new_t: f64) -> bool {
        let Some(idx) = self.project.games.iter().position(|g| g.id == game_id) else {
            return false;
        };
        let dur = self.project.media.duration;
        self.push_undo();
        let g = &mut self.project.games[idx];
        match edge {
            Edge::Start => {
                g.start = new_t.clamp(0.0, (g.end - MIN_GAME_DURATION).max(0.0));
                g.start_confidence = 1.0;
            }
            Edge::End => {
                g.end = new_t.clamp((g.start + MIN_GAME_DURATION).min(dur), dur);
                g.end_confidence = 1.0;
            }
        }
        g.confidence = g.start_confidence.min(g.end_confidence);
        self.normalize();
        true
    }

    pub fn trim_set(&mut self, set_id: &str, edge: Edge, new_t: f64) -> bool {
        let Some(idx) = self.project.sets.iter().position(|s| s.id == set_id) else {
            return false;
        };
        let dur = self.project.media.duration;
        let members_min = self
            .project
            .games
            .iter()
            .filter(|g| g.set_id.as_deref() == Some(set_id))
            .map(|g| g.start)
            .reduce(f64::min)
            .unwrap_or(0.0);
        let members_max = self
            .project
            .games
            .iter()
            .filter(|g| g.set_id.as_deref() == Some(set_id))
            .map(|g| g.end)
            .reduce(f64::max)
            .unwrap_or(dur);

        self.push_undo();
        let s = &mut self.project.sets[idx];
        match edge {
            Edge::Start => s.start = new_t.clamp(0.0, members_min),
            Edge::End => s.end = new_t.clamp(members_max, dur),
        }
        self.normalize();
        true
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

    pub fn merge_with_next(&mut self, game_id: &str) -> bool {
        let Some(idx) = self.project.games.iter().position(|g| g.id == game_id) else {
            return false;
        };
        if idx + 1 >= self.project.games.len() {
            return false;
        }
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
        self.push_undo();
        self.project.games[idx].checked = checked;
        self.project.updated_unix = now_unix();
        true
    }

    pub fn set_set_checked(&mut self, set_id: &str, checked: bool) -> bool {
        let Some(idx) = self.project.sets.iter().position(|s| s.id == set_id) else {
            return false;
        };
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
    ) {
        self.push_undo();
        self.project.games = games;
        self.project.sets = sets;
        self.project.startgg_url = Some(url);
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
            assert!(
                m.project
                    .games
                    .iter()
                    .any(|g| g.set_id.as_deref() == Some(s.id.as_str()))
            );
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
            let op = next_u64() % 9;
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
