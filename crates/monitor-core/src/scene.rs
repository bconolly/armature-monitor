//! Scene layout: where each crab sits, and where beams run. Pure; no GPU, no IO.
//!
//! The viewport splits vertically into the stage (working crabs, top 60%), a bench band
//! and, below it, the shelf whose top is where sleepers rest.

use crate::props::{prop_square, Prop, ART_PAD, ART_TOP, FIGURE_HEIGHT, FIGURE_WIDTH};

/// What an agent is doing in the current window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentState {
    Asleep,
    Working,
    /// Working and writing a file: gets a beam to the code panel.
    Writing,
}

/// Relative size of a working crab.
pub const WORKING_SCALE: f32 = 1.0;
/// Relative size of a sleeping crab.
pub const ASLEEP_SCALE: f32 = 0.5;

const STAGE_BOTTOM: f32 = 0.6;
const SHELF_TOP: f32 = 0.8;
/// Plank thickness as a share of the viewport height.
const SHELF_THICKNESS: f32 = 0.04;
/// Keeps crabs off their cell edges so neighbours never touch.
const MARGIN: f32 = 0.9;

/// A crab's square. `bottom` is stored, not derived, so a sleeper rests on the shelf exactly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub index: usize,
    pub state: AgentState,
    pub left: f32,
    pub bottom: f32,
    pub size: f32,
    pub scale: f32,
}

impl Placement {
    pub fn top(&self) -> f32 {
        self.bottom - self.size
    }
    pub fn right(&self) -> f32 {
        self.left + self.size
    }
    /// True when the interiors intersect; touching edges do not count.
    pub fn overlaps(&self, other: &Placement) -> bool {
        // Not by way of a square: top plus size need not round back to the stored bottom.
        let edges = |p: &Placement| [p.left, p.top(), p.right(), p.bottom];
        intersects(edges(self), edges(other))
    }
}

/// True when the interiors of two rectangles, each left, top, right, bottom, intersect.
pub(crate) fn intersects(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// The bench plank sleepers rest on, in viewport pixels (y down).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shelf {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// A line from a writing crab to the code panel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Beam {
    pub from: (f32, f32),
    pub to: (f32, f32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    /// Y of the shelf top, in viewport pixels.
    pub shelf_top: f32,
    /// Drawn whether or not anyone is asleep: the bench is part of the room.
    pub shelf: Shelf,
    pub crabs: Vec<Placement>,
    pub beams: Vec<Beam>,
}

/// Lays out `agents` (in input order) for a viewport of `width` x `height` pixels. Sizes below
/// 1 px or non-finite are treated as 1 px. `code_anchor` is where beams end.
pub fn layout(width: f32, height: f32, code_anchor: (f32, f32), agents: &[AgentState]) -> Scene {
    let (w, h) = (px(width), px(height));
    let anchor = (finite(code_anchor.0), finite(code_anchor.1));
    let shelf_top = h * SHELF_TOP;
    let stage_h = h * STAGE_BOTTOM;
    let bench_h = shelf_top - stage_h;

    let working = agents.iter().filter(|a| **a != AgentState::Asleep).count();
    let asleep = agents.len() - working;
    let (cols, fit) = grid(working, w, stage_h);
    let rows = rows_for(working, cols);
    let (cell_w, cell_h) = (w / cols as f32, stage_h / rows as f32);

    // One unit for both states keeps asleep strictly smaller than working at any viewport.
    let mut unit = fit.min(bench_h / ASLEEP_SCALE);
    if asleep > 0 {
        unit = unit.min(w / asleep as f32 / ASLEEP_SCALE);
    }
    unit *= MARGIN;

    let (mut w_slot, mut s_slot) = (0usize, 0usize);
    let mut crabs = Vec::with_capacity(agents.len());
    for (index, &state) in agents.iter().enumerate() {
        let placement = if state == AgentState::Asleep {
            let slot_w = w / asleep as f32;
            let size = unit * ASLEEP_SCALE;
            let left = s_slot as f32 * slot_w + (slot_w - size) / 2.0;
            s_slot += 1;
            Placement {
                index,
                state,
                left,
                bottom: shelf_top,
                size,
                scale: ASLEEP_SCALE,
            }
        } else {
            let (col, row) = ((w_slot % cols) as f32, (w_slot / cols) as f32);
            w_slot += 1;
            let size = unit * WORKING_SCALE;
            // Across, the whole figure is centred in the cell, not the crab alone.
            let left = col * cell_w + (cell_w - FIGURE_WIDTH * size) / 2.0 + ART_PAD * size;
            // Centred too, and pushed down only as far as a raised claw needs, which keeps
            // the bench band clear for a sleeper's "z".
            let bottom = row * cell_h + ((cell_h - size) / 2.0).max(ART_TOP * size) + size;
            Placement {
                index,
                state,
                left,
                bottom,
                size,
                scale: WORKING_SCALE,
            }
        };
        crabs.push(placement);
    }

    let beams = crabs
        .iter()
        .filter(|c| c.state == AgentState::Writing)
        .map(|c| {
            // From the top corner of the page being written: the page never hides the start,
            // and the line runs above the crabs beside the writer.
            let page = prop_square(c, Prop::Page);
            Beam {
                from: (page.right(), page.top),
                to: anchor,
            }
        })
        .collect();
    Scene {
        shelf_top,
        shelf: Shelf {
            left: 0.0,
            top: shelf_top,
            right: w,
            bottom: shelf_top + h * SHELF_THICKNESS,
        },
        crabs,
        beams,
    }
}

/// The rows `n` figures fill in `cols` columns; an empty stage still has one.
fn rows_for(n: usize, cols: usize) -> usize {
    n.div_ceil(cols).max(1)
}

/// The number of columns that draws `n` working figures largest on a `w` by `h` stage, and
/// that size. Of equal sizes the fewest columns win.
fn grid(n: usize, w: f32, h: f32) -> (usize, f32) {
    let fit = |cols: usize| {
        let rows = rows_for(n, cols);
        (w / cols as f32 / FIGURE_WIDTH).min(h / rows as f32 / FIGURE_HEIGHT)
    };
    (2..=n).fold((1, fit(1)), |best, cols| {
        let size = fit(cols);
        if size > best.1 {
            (cols, size)
        } else {
            best
        }
    })
}

/// Viewport sizes below 1 px or non-finite become 1 px.
fn px(v: f32) -> f32 {
    if v.is_finite() {
        v.max(1.0)
    } else {
        1.0
    }
}

fn finite(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::CLAW_REST;
    use proptest::prelude::*;

    use AgentState::{Asleep, Working, Writing};

    fn state() -> impl Strategy<Value = AgentState> {
        prop_oneof![Just(Asleep), Just(Working), Just(Writing)]
    }

    #[test]
    fn rectangles_overlap_only_where_their_interiors_meet() {
        let a = [0.0, 0.0, 2.0, 2.0];
        assert!(intersects(a, [1.0, 1.0, 3.0, 3.0]));
        for touching in [[2.0, 0.0, 4.0, 2.0], [0.0, 2.0, 2.0, 4.0]] {
            assert!(!intersects(a, touching) && !intersects(touching, a));
        }
    }

    #[test]
    fn sleeper_rests_on_shelf_and_is_smaller() {
        let s = layout(800.0, 600.0, (700.0, 100.0), &[Asleep, Working]);
        assert_eq!(s.shelf_top, 480.0);
        let (sl, wk) = (s.crabs[0], s.crabs[1]);
        assert_eq!(sl.bottom, s.shelf_top);
        assert!(sl.scale < wk.scale);
        assert!(sl.size < wk.size);
        assert!(wk.bottom <= 0.6 * 600.0);
    }

    #[test]
    fn the_shelf_spans_the_viewport_with_its_top_where_sleepers_rest() {
        let s = layout(800.0, 600.0, (700.0, 100.0), &[Asleep, Working]);
        assert_eq!((s.shelf.left, s.shelf.right), (0.0, 800.0));
        assert_eq!(s.shelf.top, s.shelf_top);
        assert_eq!(s.shelf.bottom, 504.0);
    }

    #[test]
    fn beam_only_for_writing_crab_ending_at_anchor() {
        let s = layout(800.0, 600.0, (700.0, 100.0), &[Working, Writing]);
        assert_eq!(s.beams.len(), 1);
        assert_eq!(s.beams[0].to, (700.0, 100.0));
        let c = s.crabs[1];
        let page = prop_square(&c, Prop::Page);
        assert_eq!(s.beams[0].from, (page.right(), page.top));
    }

    /// Crabs are drawn over beams, so a beam that dips into a neighbour is broken by it.
    #[test]
    fn a_beam_passes_above_the_claws_of_the_crab_beside_the_writer() {
        let s = layout(960.0, 360.0, (960.0, 0.0), &[Writing, Working]);
        let (beam, next) = (s.beams[0], s.crabs[1]);
        let along = (next.left - beam.from.0) / (beam.to.0 - beam.from.0);
        let y = beam.from.1 + (beam.to.1 - beam.from.1) * along;
        let claws = next.top() + (CLAW_REST.y - CLAW_REST.ry) * next.size;
        assert!(y < claws, "the beam is at {y}, the claws start at {claws}");
    }

    #[test]
    fn empty_input_gives_empty_scene() {
        let s = layout(10.0, 10.0, (0.0, 0.0), &[]);
        assert!(s.crabs.is_empty() && s.beams.is_empty());
    }

    #[test]
    fn degenerate_viewport_is_treated_as_one_pixel() {
        let s = layout(f32::NAN, 0.0, (0.0, 0.0), &[Asleep]);
        assert!(s.crabs[0].size.is_finite() && s.crabs[0].size > 0.0);
    }

    proptest! {
        #[test]
        fn no_other_column_count_would_draw_the_crowd_larger(
            n in 1usize..=32, w in 1.0f32..4000.0, h in 1.0f32..4000.0, other in 1usize..=32,
        ) {
            let other = other.min(n);
            let rows = n.div_ceil(other) as f32;
            let size = (w / other as f32 / FIGURE_WIDTH).min(h / rows / FIGURE_HEIGHT);
            prop_assert!(grid(n, w, h).1 >= size);
        }

        #[test]
        fn no_overlap_and_finite(
            w in 1.0f32..4000.0, h in 1.0f32..4000.0,
            agents in prop::collection::vec(state(), 0..=32),
        ) {
            let s = layout(w, h, (w, h / 2.0), &agents);
            prop_assert_eq!(s.crabs.len(), agents.len());
            for c in &s.crabs {
                for v in [c.left, c.bottom, c.size, c.scale, c.top(), c.right()] {
                    prop_assert!(v.is_finite());
                }
                // Within a pixel's rounding of the stage, or on the shelf.
                if c.state != Asleep {
                    prop_assert!(c.top() >= -0.01 && c.bottom <= h * STAGE_BOTTOM + 0.01, "{c:?}");
                }
                prop_assert!(c.size > 0.0);
            }
            for (i, a) in s.crabs.iter().enumerate() {
                for b in &s.crabs[i + 1..] {
                    prop_assert!(!a.overlaps(b), "{a:?} overlaps {b:?}");
                }
            }
            for b in &s.beams {
                for v in [b.from.0, b.from.1, b.to.0, b.to.1] {
                    prop_assert!(v.is_finite());
                }
            }
        }

        #[test]
        fn sleepers_on_shelf_and_smaller_than_workers(
            w in 1.0f32..4000.0, h in 1.0f32..4000.0,
            agents in prop::collection::vec(state(), 0..=32),
        ) {
            let s = layout(w, h, (0.0, 0.0), &agents);
            for c in &s.crabs {
                if c.state == Asleep {
                    prop_assert_eq!(c.bottom, s.shelf_top);
                    prop_assert!(c.scale < WORKING_SCALE);
                } else {
                    prop_assert!(c.bottom <= s.shelf_top);
                    prop_assert_eq!(c.scale, WORKING_SCALE);
                }
            }
            let sleeper = s.crabs.iter().find(|c| c.state == Asleep);
            let worker = s.crabs.iter().find(|c| c.state != Asleep);
            if let (Some(a), Some(b)) = (sleeper, worker) {
                prop_assert!(a.size < b.size);
            }
        }

        #[test]
        fn the_shelf_is_under_every_sleeper_and_inside_the_viewport(
            w in 1.0f32..4000.0, h in 1.0f32..4000.0,
            agents in prop::collection::vec(state(), 0..=32),
        ) {
            let s = layout(w, h, (0.0, 0.0), &agents);
            let shelf = s.shelf;
            prop_assert!(shelf.top < shelf.bottom && shelf.bottom <= h);
            prop_assert!(shelf.left >= 0.0 && shelf.right <= w);
            for c in s.crabs.iter().filter(|c| c.state == Asleep) {
                prop_assert_eq!(shelf.top, c.bottom);
                prop_assert!(shelf.left <= c.left && c.right() <= shelf.right);
            }
        }

        #[test]
        fn deterministic_and_total_on_any_floats(
            w in any::<f32>(), h in any::<f32>(), ax in any::<f32>(), ay in any::<f32>(),
            agents in prop::collection::vec(state(), 0..=32),
        ) {
            let a = layout(w, h, (ax, ay), &agents);
            let b = layout(w, h, (ax, ay), &agents);
            prop_assert_eq!(&a, &b);
            for c in &a.crabs {
                for v in [c.left, c.bottom, c.size, c.top(), c.right()] {
                    prop_assert!(v.is_finite());
                }
            }
            for beam in &a.beams {
                for v in [beam.from.0, beam.from.1, beam.to.0, beam.to.1] {
                    prop_assert!(v.is_finite());
                }
            }
        }
    }
}
