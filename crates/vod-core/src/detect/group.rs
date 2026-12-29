use super::segment::Cut;
use crate::types::Flag;

#[derive(Clone, Debug)]
pub struct Group {
    pub first: usize,
    pub last: usize,
    pub confidence: f64,
    pub flags: Vec<Flag>,
    /// Optional `(game_index, reason)` for recommended split points inside this set
    /// (e.g. stale TO overlay where tags changed, long gap, or >5 games).
    pub recommended_splits: Vec<(usize, String)>,
}

const UNSURE: f64 = 0.35;

fn link(cuts: &[Cut], i: usize) -> f64 {
    let gap = cuts[i].go - cuts[i - 1].stop;
    let Some(same) = cuts[i].same else {
        return ((150.0 - gap) / 150.0).clamp(-0.6, 0.6);
    };
    let late = ((gap - 180.0) / 600.0).clamp(0.0, 0.5);
    same - late
}

pub fn group_games(cuts: &[Cut]) -> Vec<Group> {
    if cuts.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut links = vec![0.0f64; cuts.len() + 1];
    links[0] = -1.0;
    links[cuts.len()] = -1.0;
    let mut first = 0usize;
    for i in 1..=cuts.len() {
        if i < cuts.len() {
            links[i] = link(cuts, i);
            if links[i] >= 0.0 {
                continue;
            }
        }
        out.push(Group {
            first,
            last: i - 1,
            confidence: 0.95,
            flags: Vec::new(),
            recommended_splits: Vec::new(),
        });
        first = i;
    }
    for g in &mut out {
        let mut weakest = links[g.first].abs().min(links[g.last + 1].abs());
        if -links[g.first] < UNSURE {
            g.flags.push(Flag::new("set_boundary_unsure", "Check prev boundary"));
        }
        if -links[g.last + 1] < UNSURE {
            g.flags.push(Flag::new("set_boundary_unsure", "Check next boundary"));
        }

        let mut weakest_internal: Option<(usize, f64)> = None;
        for i in (g.first + 1)..=g.last {
            weakest = weakest.min(links[i]);
            if weakest_internal.map(|(_, v)| links[i] < v).unwrap_or(true) {
                weakest_internal = Some((i, links[i]));
            }
            let gap = cuts[i].go - cuts[i - 1].stop;
            if links[i] < UNSURE {
                let reason = if gap > 5.0 * 60.0 {
                    format!("{:.0}m gap", gap / 60.0)
                } else {
                    "Possible split".to_string()
                };
                g.flags.push(Flag::new(
                    "set_boundary_unsure",
                    format!("Check split @ G{}", i - g.first + 1),
                ));
                g.recommended_splits.push((i, reason));
            } else if gap > 5.0 * 60.0 {
                g.flags.push(Flag::new(
                    "long_gap_inside_set",
                    format!("{:.0}m gap @ G{}", gap / 60.0, i - g.first + 1),
                ));
                g.recommended_splits
                    .push((i, format!("{:.0}m gap", gap / 60.0)));
            }
        }
        g.confidence = 0.5 + 0.48 * (weakest / 0.8).min(1.0);
        let n = g.last - g.first + 1;
        if n == 1 {
            g.flags.push(Flag::new("single_game_set", "1 game"));
            g.confidence = g.confidence.min(0.6);
        } else if n > 5 {
            g.flags.push(Flag::new("too_many_games", format!("{n} games")));
            g.confidence = g.confidence.min(0.6);
            // Recommend splitting at the weakest internal link (e.g. stale scoreboard or GF reset).
            if let Some((best_i, _)) = weakest_internal {
                if !g.recommended_splits.iter().any(|(idx, _)| *idx == best_i) {
                    g.recommended_splits
                        .push((best_i, "Likely reset / stale UI".to_string()));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_cut(go: f64, stop: f64, same: Option<f64>) -> Cut {
        Cut {
            start: go - 4.0,
            end: stop + 5.0,
            go,
            stop,
            start_confidence: 0.95,
            end_confidence: 0.95,
            confidence: 0.95,
            flags: vec![],
            same,
        }
    }

    #[test]
    fn flags_stale_overlay_and_recommends_split() {
        // 4 games grouped into one set, where G3 has low evidence (0.15: scoreboard unchanged, tags diverged)
        let cuts = vec![
            mk_cut(10.0, 180.0, None),
            mk_cut(240.0, 410.0, Some(0.9)),
            mk_cut(470.0, 640.0, Some(0.15)),
            mk_cut(700.0, 870.0, Some(0.9)),
        ];
        let groups = group_games(&cuts);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].recommended_splits.len(), 1);
        assert_eq!(groups[0].recommended_splits[0].0, 2); // Game 3 (0-indexed 2)
    }

    #[test]
    fn recommends_weakest_link_on_too_many_games() {
        // 7 games (e.g. GF + reset or TO forgot to update scoreboard), weakest link at G5 (idx 4)
        let cuts = vec![
            mk_cut(10.0, 130.0, None),
            mk_cut(180.0, 300.0, Some(0.92)),
            mk_cut(350.0, 470.0, Some(0.90)),
            mk_cut(520.0, 640.0, Some(0.88)),
            mk_cut(720.0, 840.0, Some(0.55)), // weakest link
            mk_cut(890.0, 1010.0, Some(0.91)),
            mk_cut(1060.0, 1180.0, Some(0.93)),
        ];
        let groups = group_games(&cuts);
        assert_eq!(groups.len(), 1);
        assert!(groups[0].flags.iter().any(|f| f.code == "too_many_games"));
        assert!(groups[0].recommended_splits.iter().any(|(idx, _)| *idx == 4));
    }
}
