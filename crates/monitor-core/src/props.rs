//! What each crab holds and does in the scene: the activity kind it shows, its prop and where
//! that sits, and the link from a new crab to the one that spawned it. Pure; no GPU, no clock.

use crate::activity_kind::ActivityKind;
use crate::scene::{intersects, Beam, Placement};

/// How long after its latest edit an agent with no activity signal still counts as editing.
pub const EDIT_WINDOW_MS: u64 = 5_000;
/// How long the dashed link to the parent stays after a spawn.
pub const SPAWN_LINK_MS: f64 = 6_000.0;
/// A crab and its accessory are drawn within its square grown by this share of its size.
pub const ART_PAD: f32 = 0.05;

/// The kind a crab shows. The activity signal decides; only when there is none does a fresh
/// edit stand for editing.
pub fn shown_kind(signal: Option<ActivityKind>, edit_age_ms: Option<u64>) -> ActivityKind {
    signal.unwrap_or(match edit_age_ms {
        Some(age) if age <= EDIT_WINDOW_MS => ActivityKind::Editing,
        _ => ActivityKind::Idle,
    })
}

/// The thing a crab holds or has over its head.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prop {
    Dots,
    Book,
    Lens,
    Terminal,
    Page,
    Hatchling,
    Alert,
    Bell,
    Zed,
}

/// One prop per kind; an idle crab holds nothing and a sleeper only floats its "z".
pub fn prop_for(asleep: bool, kind: ActivityKind) -> Option<Prop> {
    if asleep {
        return Some(Prop::Zed);
    }
    match kind {
        ActivityKind::Idle => None,
        ActivityKind::Thinking => Some(Prop::Dots),
        ActivityKind::Reading => Some(Prop::Book),
        ActivityKind::Searching => Some(Prop::Lens),
        ActivityKind::Running => Some(Prop::Terminal),
        ActivityKind::Editing => Some(Prop::Page),
        ActivityKind::Delegating => Some(Prop::Hatchling),
        ActivityKind::Error => Some(Prop::Alert),
        ActivityKind::Waiting => Some(Prop::Bell),
    }
}

/// A square in viewport pixels, y down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Square {
    pub left: f32,
    pub top: f32,
    pub size: f32,
}

impl Square {
    pub fn right(&self) -> f32 {
        self.left + self.size
    }
    pub fn bottom(&self) -> f32 {
        self.top + self.size
    }
    /// True when the interiors intersect; touching edges do not count.
    pub fn overlaps(&self, o: &Square) -> bool {
        let edges = |s: &Square| [s.left, s.top, s.right(), s.bottom()];
        intersects(edges(self), edges(o))
    }
}

/// Where a crab and whatever it wears are drawn.
pub fn art(crab: &Placement) -> Square {
    Square {
        left: crab.left,
        top: crab.top(),
        size: crab.size,
    }
}

/// How far right of its square a crab's claws, and what they hold, reach, in crab sizes.
pub const ART_RIGHT: f32 = 1.36;
/// How far above its square a raised claw, and what it holds, reach, in crab sizes.
pub const ART_TOP: f32 = 0.32;

/// A held prop's side, as a share of the crab's size: as big as it can be and still sit
/// beside the crab, so it reads when the scene is crowded and small.
const PROP: f32 = 0.8;
/// Where a held prop starts, to the right of the crab and clear of its art.
const PROP_LEFT: f32 = 1.22;
/// The small crab stands further out, leaving room for the claw that points at it.
const HATCHLING_LEFT: f32 = 1.38;
/// The "z" is smaller and sits over the sleeper, where the bench band is free.
const ZED: f32 = 0.36;

/// The box a working crab needs with its claws and its prop, in crab sizes. It starts
/// `ART_PAD` left of the crab's square and `ART_TOP` above it, and ends on the square's base.
pub const FIGURE_WIDTH: f32 = ART_PAD + HATCHLING_LEFT + PROP;
pub const FIGURE_HEIGHT: f32 = ART_TOP + 1.0;

/// Where `prop` is drawn beside, or over, `crab`. A held prop is further right than any claw,
/// or anything held in one, reaches, so it can never hide an accessory.
pub fn prop_square(crab: &Placement, prop: Prop) -> Square {
    let (dx, dy, side) = match prop {
        // A second pad of clearance, so rounding never puts it on the art.
        Prop::Zed => (1.0 - ZED, -(ZED + 2.0 * ART_PAD), ZED),
        Prop::Dots | Prop::Alert | Prop::Bell => (PROP_LEFT, 0.0, PROP),
        // Level with the claw that points at it.
        Prop::Hatchling => (HATCHLING_LEFT, 0.5 - PROP / 2.0, PROP),
        _ => (PROP_LEFT, 1.0 - PROP, PROP),
    };
    Square {
        left: crab.left + dx * crab.size,
        top: crab.top() + dy * crab.size,
        size: side * crab.size,
    }
}

/// True while the link to the parent is drawn, `age_ms` after the spawn.
pub fn link_visible(age_ms: f64) -> bool {
    (0.0..SPAWN_LINK_MS).contains(&age_ms)
}

/// The parent of a new crab: the one other crab that is delegating. With none, or several, it
/// is not known. Each entry is whether that crab is awake and delegating.
pub fn parent_of(child: usize, delegating: &[bool]) -> Option<usize> {
    let mut others = delegating
        .iter()
        .enumerate()
        .filter(|(i, d)| **d && *i != child);
    let first = others.next()?.0;
    others.next().is_none().then_some(first)
}

/// The dashed line from a parent to its new crab, centre to centre.
pub fn link(parent: &Placement, child: &Placement) -> Beam {
    let centre = |c: &Placement| (c.left + c.size / 2.0, c.bottom - c.size / 2.0);
    Beam {
        from: centre(parent),
        to: centre(child),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::{pose, right_claw};
    use crate::scene::{intersects, layout, AgentState};
    use crate::MAX_AGENTS;
    use proptest::prelude::*;
    use ActivityKind::*;

    #[test]
    fn a_signal_decides_the_kind_and_a_fresh_edit_counts_only_without_one() {
        for k in ActivityKind::ALL {
            assert_eq!(shown_kind(Some(k), Some(0)), k);
        }
        assert_eq!(shown_kind(None, Some(EDIT_WINDOW_MS)), Editing);
        assert_eq!(shown_kind(None, Some(EDIT_WINDOW_MS + 1)), Idle);
        assert_eq!(shown_kind(None, None), Idle);
    }

    #[test]
    fn every_kind_but_idle_has_a_prop_of_its_own_and_a_sleeper_only_the_z() {
        let props: Vec<Prop> = ActivityKind::ALL
            .iter()
            .filter_map(|k| prop_for(false, *k))
            .collect();
        assert_eq!(prop_for(false, Idle), None);
        assert_eq!(props.len(), ActivityKind::ALL.len() - 1);
        for (i, p) in props.iter().enumerate() {
            assert!(!props[i + 1..].contains(p), "{p:?} is used twice");
            assert_ne!(*p, Prop::Zed);
        }
        for k in ActivityKind::ALL {
            assert_eq!(prop_for(true, k), Some(Prop::Zed));
        }
    }

    /// Canvas pixels; the page shows the 960 wide canvas at 366 on a 390 wide screen.
    #[test]
    fn props_stay_big_enough_to_read_with_the_most_agents_awake() {
        for (n, least) in [(9, 55.0), (MAX_AGENTS, 27.0)] {
            let s = layout(960.0, 360.0, (960.0, 0.0), &vec![AgentState::Working; n]);
            for p in [Prop::Book, Prop::Lens, Prop::Hatchling, Prop::Bell] {
                let side = prop_square(&s.crabs[0], p).size;
                assert!(side >= least, "{n} agents: {p:?} is {side}");
            }
        }
    }

    #[test]
    fn the_link_lasts_under_six_seconds() {
        assert!(link_visible(0.0));
        assert!(link_visible(SPAWN_LINK_MS - 1.0));
        assert!(!link_visible(SPAWN_LINK_MS));
        assert!(!link_visible(f64::NAN));
    }

    #[test]
    fn the_parent_is_the_only_other_delegating_crab() {
        assert_eq!(parent_of(1, &[true, false]), Some(0));
        assert_eq!(parent_of(0, &[true, false]), None, "not its own parent");
        assert_eq!(parent_of(2, &[true, true, false]), None, "ambiguous");
        assert_eq!(parent_of(1, &[false, false]), None);
    }

    #[test]
    fn the_link_joins_the_two_centres() {
        let s = layout(800.0, 600.0, (0.0, 0.0), &[AgentState::Working; 2]);
        let (p, c) = (s.crabs[0], s.crabs[1]);
        let l = link(&p, &c);
        assert_eq!(l.from, (p.left + p.size / 2.0, p.bottom - p.size / 2.0));
        assert_eq!(l.to, (c.left + c.size / 2.0, c.bottom - c.size / 2.0));
    }

    fn crab() -> impl Strategy<Value = (AgentState, ActivityKind)> {
        (
            prop_oneof![
                Just(AgentState::Asleep),
                Just(AgentState::Working),
                Just(AgentState::Writing)
            ],
            prop::sample::select(ActivityKind::ALL.to_vec()),
        )
    }

    proptest! {
        /// Each awake crab, its raised claw and its prop have a box no other crab's touches.
        #[test]
        fn awake_figures_never_touch_and_stay_on_the_canvas(
            w in 100.0f32..4000.0, aspect in 0.25f32..4.0, n in 1usize..=32,
        ) {
            let h = w * aspect;
            let s = layout(w, h, (w, 0.0), &vec![AgentState::Working; n]);
            let boxes: Vec<[f32; 4]> = s.crabs.iter().map(|c| {
                let held = prop_square(c, Prop::Hatchling);
                [c.left - ART_PAD * c.size, c.top() - ART_TOP * c.size, held.right(), c.bottom]
            }).collect();
            for (i, a) in boxes.iter().enumerate() {
                prop_assert!(a[0] >= 0.0 && a[1] >= -0.01 && a[2] <= w && a[3] <= h, "{a:?}");
                for b in &boxes[i + 1..] {
                    prop_assert!(!intersects(*a, *b), "{a:?} and {b:?}");
                }
            }
        }

        /// In any pose the right claw stays inside its crab's reach and short of the prop.
        #[test]
        fn the_right_claw_never_covers_the_prop_or_leaves_the_crabs_reach(
            k in prop::sample::select(ActivityKind::ALL.to_vec()),
            t in any::<f64>(), r in any::<bool>(),
        ) {
            let c = right_claw(pose(k, t, r));
            prop_assert!(c.x + c.rx <= ART_RIGHT && c.y - c.ry >= -ART_TOP, "{c:?}");
            let crab = layout(960.0, 360.0, (0.0, 0.0), &[AgentState::Working]).crabs[0];
            if let Some(p) = prop_for(false, k) {
                let at = prop_square(&crab, p);
                prop_assert!(crab.left + (c.x + c.rx) * crab.size < at.left, "{k:?} {c:?}");
            }
        }

        /// A prop never covers any crab's art, so never the accessory, nor another prop, and
        /// it stays on the canvas. From a canvas a quarter as tall as it is wide up to 4:1.
        #[test]
        fn props_keep_clear_of_accessories_and_each_other(
            w in 100.0f32..4000.0, aspect in 0.25f32..4.0,
            crabs in prop::collection::vec(crab(), 0..=32),
        ) {
            let h = w * aspect;
            let states: Vec<_> = crabs.iter().map(|c| c.0).collect();
            let s = layout(w, h, (w, 0.0), &states);
            let arts: Vec<Square> = s.crabs.iter().map(|c| {
                let a = art(c);
                let pad = a.size * ART_PAD;
                Square { left: a.left - pad, top: a.top - pad, size: a.size + 2.0 * pad }
            }).collect();
            let props: Vec<Square> = s.crabs.iter().zip(&crabs)
                .filter_map(|(c, (st, k))| {
                    prop_for(*st == AgentState::Asleep, *k).map(|p| prop_square(c, p))
                })
                .collect();
            for (i, p) in props.iter().enumerate() {
                prop_assert!(p.left >= 0.0 && p.top >= 0.0 && p.right() <= w && p.bottom() <= h, "{p:?}");
                for c in &s.crabs {
                    prop_assert!(!p.overlaps(&art(c)), "{p:?} covers {c:?}");
                }
                for a in &arts {
                    prop_assert!(!p.overlaps(a), "{p:?} touches the art {a:?}");
                }
                for q in &props[i + 1..] {
                    prop_assert!(!p.overlaps(q), "{p:?} and {q:?}");
                }
            }
        }

        #[test]
        fn a_hidden_link_never_comes_back_and_none_shows_from_six_seconds(
            age in -10_000.0f64..20_000.0, later in 0.0f64..10_000.0, last in 0.0f64..10_000.0,
        ) {
            let ages = [age, age + later, age + later + last];
            let seen = ages.map(link_visible);
            prop_assert!(!(seen[0] && !seen[1] && seen[2]), "{ages:?} {seen:?}");
            for (age, seen) in ages.into_iter().zip(seen) {
                prop_assert!(!(seen && age >= SPAWN_LINK_MS), "shown at {age}");
            }
        }

        #[test]
        fn a_parent_is_another_delegating_crab_and_the_only_one(
            child in 0usize..8, flags in prop::collection::vec(any::<bool>(), 0..8),
        ) {
            let others: Vec<usize> =
                (0..flags.len()).filter(|i| flags[*i] && *i != child).collect();
            let want = (others.len() == 1).then(|| others[0]);
            prop_assert_eq!(parent_of(child, &flags), want);
        }
    }
}
