//! Clean-room Smash Ultimate tournament match detector.
//!
//! Finds 1v1 matches in broadcast frames using procedurally drawn "%" and timer-colon
//! templates (inspired by NeutralLens, MIT) to localize any stream layout, reads the
//! countdown timer digits, segments games while filtering replays/highlights, and
//! compares player name plates + static stream overlays to group games into sets.

pub mod group;
pub mod hud;
pub mod image;
pub mod players;
pub mod segment;
pub mod shapes;

pub use group::{Group, group_games};
pub use hud::{BoxRect, Reading, find_boxes, read_frame};
pub use image::{Gray, SCREEN_H, SCREEN_W, shrink_luma};
pub use players::{MarkNote, PlayerMarks};
pub use segment::{Cut, LEAD_IN, LEAD_OUT, Span, build_cuts, segment_spans};
