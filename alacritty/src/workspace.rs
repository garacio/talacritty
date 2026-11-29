//! Window-local tabs and split layout. No PTY or graphics resources live here.

use crate::session::SessionId;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

impl Axis {
    pub fn coordinate(self, x: f64, y: f64) -> f64 {
        match self {
            Self::Horizontal => x,
            Self::Vertical => y,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SplitId(SessionId);

#[derive(Clone, Copy)]
pub struct SplitSizing {
    pub gap: u32,
    pub min_width: u32,
    pub min_height: u32,
}

#[derive(Clone, Copy, Debug)]
pub enum WorkspaceAction {
    CreateSession(Option<Axis>),
    ClosePane,
    #[cfg(not(target_os = "macos"))]
    NextTab,
    #[cfg(not(target_os = "macos"))]
    PreviousTab,
    SelectTab(usize),
    #[cfg(not(target_os = "macos"))]
    LastTab,
    NextPane,
    PreviousPane,
}

/// Physical pixels, with an origin at the top-left of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaneRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PaneRect {
    pub fn contains(self, x: f64, y: f64) -> bool {
        x >= f64::from(self.x)
            && y >= f64::from(self.y)
            && x < f64::from(self.x + self.width)
            && y < f64::from(self.y + self.height)
    }
}

#[derive(Debug)]
enum Layout {
    Pane(SessionId),
    Split { id: SplitId, axis: Axis, fraction: f64, first: Box<Layout>, second: Box<Layout> },
}

impl Layout {
    fn sessions(&self, ids: &mut Vec<SessionId>) {
        match self {
            Self::Pane(id) => ids.push(*id),
            Self::Split { first, second, .. } => {
                first.sessions(ids);
                second.sessions(ids);
            },
        }
    }

    fn split(&mut self, target: SessionId, id: SessionId, axis: Axis) -> bool {
        match self {
            Self::Pane(current) if *current == target => {
                *self = Self::Split {
                    id: SplitId(id),
                    axis,
                    fraction: 0.5,
                    first: Box::new(Self::Pane(target)),
                    second: Box::new(Self::Pane(id)),
                };
                true
            },
            Self::Pane(_) => false,
            Self::Split { first, second, .. } => {
                first.split(target, id, axis) || second.split(target, id, axis)
            },
        }
    }

    fn remove(self, target: SessionId) -> Option<Self> {
        match self {
            Self::Pane(id) => (id != target).then_some(Self::Pane(id)),
            Self::Split { id, axis, fraction, first, second } => {
                match (first.remove(target), second.remove(target)) {
                    (Some(first), Some(second)) => Some(Self::Split {
                        id,
                        axis,
                        fraction,
                        first: Box::new(first),
                        second: Box::new(second),
                    }),
                    (remaining, None) | (None, remaining) => remaining,
                }
            },
        }
    }

    fn set_fraction(&mut self, target: SplitId, value: f64) -> bool {
        match self {
            Self::Pane(_) => false,
            Self::Split { id, fraction, .. } if *id == target => {
                let changed = *fraction != value;
                *fraction = value;
                changed
            },
            Self::Split { first, second, .. } => {
                first.set_fraction(target, value) || second.set_fraction(target, value)
            },
        }
    }

    fn minimum(&self, axis: Axis, sizing: SplitSizing) -> u32 {
        match self {
            Self::Pane(_) => match axis {
                Axis::Horizontal => sizing.min_width,
                Axis::Vertical => sizing.min_height,
            },
            Self::Split { axis: own_axis, first, second, .. } => {
                let first = first.minimum(axis, sizing);
                let second = second.minimum(axis, sizing);
                if *own_axis == axis {
                    first.saturating_add(sizing.gap).saturating_add(second)
                } else {
                    first.max(second)
                }
            },
        }
    }

    fn rectangles(&self, rect: PaneRect, sizing: SplitSizing, geometry: &mut PaneLayout) {
        match self {
            Self::Pane(id) => geometry.panes.push((*id, rect)),
            Self::Split { id, axis, fraction, first, second } => {
                let (start, span) = match axis {
                    Axis::Horizontal => (rect.x, rect.width),
                    Axis::Vertical => (rect.y, rect.height),
                };
                let gap = sizing.gap.min(span.saturating_sub(2));
                let available = span - gap;
                let minimum = first.minimum(*axis, sizing);
                let maximum = available.saturating_sub(second.minimum(*axis, sizing));
                let length = (f64::from(available) * fraction).round() as u32;
                let length = if minimum <= maximum {
                    length.clamp(minimum, maximum)
                } else {
                    // A window can be shrunk below its layout's minimum size.
                    length.clamp(
                        u32::from(available >= 2),
                        available.saturating_sub(u32::from(available >= 2)),
                    )
                };

                let (mut a, mut b) = (rect, rect);
                let divider = match axis {
                    Axis::Horizontal => {
                        a.width = length;
                        b.x += length + gap;
                        b.width -= length + gap;
                        PaneRect { x: rect.x + length, width: gap, ..rect }
                    },
                    Axis::Vertical => {
                        a.height = length;
                        b.y += length + gap;
                        b.height -= length + gap;
                        PaneRect { y: rect.y + length, height: gap, ..rect }
                    },
                };
                if divider.width > 0 && divider.height > 0 {
                    geometry.dividers.push(SplitDivider {
                        id: *id,
                        axis: *axis,
                        rect: divider,
                        start,
                        available,
                        minimum,
                        maximum,
                    });
                }
                first.rectangles(a, sizing, geometry);
                second.rectangles(b, sizing, geometry);
            },
        }
    }
}

#[derive(Debug)]
pub struct Tab {
    layout: Layout,
    pub active: SessionId,
}

#[derive(Default)]
pub struct PaneLayout {
    pub panes: Vec<(SessionId, PaneRect)>,
    pub dividers: Vec<SplitDivider>,
}

#[derive(Clone, Copy)]
pub struct SplitDivider {
    pub id: SplitId,
    pub axis: Axis,
    pub rect: PaneRect,
    start: u32,
    available: u32,
    minimum: u32,
    maximum: u32,
}

impl SplitDivider {
    pub fn distance(self, x: f64, y: f64, slop: f64) -> Option<f64> {
        if self.minimum >= self.maximum {
            return None;
        }
        let rect = self.rect;
        let (across, along, edge, thickness, start, length) = match self.axis {
            Axis::Horizontal => (x, y, rect.x, rect.width, rect.y, rect.height),
            Axis::Vertical => (y, x, rect.y, rect.height, rect.x, rect.width),
        };
        let distance = (across - f64::from(edge) - f64::from(thickness) / 2.).abs();
        ((f64::from(start)..f64::from(start + length)).contains(&along)
            && distance <= f64::from(thickness) / 2. + slop)
            .then_some(distance)
    }

    pub fn fraction_at(self, position: f64) -> Option<f64> {
        if self.minimum >= self.maximum {
            return None;
        }
        let length = (position - f64::from(self.start))
            .round()
            .clamp(f64::from(self.minimum), f64::from(self.maximum));
        // Clicking or pushing farther against a limit should not change the saved ratio.
        let current =
            self.axis.coordinate(self.rect.x.into(), self.rect.y.into()) - f64::from(self.start);
        (length != current).then_some(length / f64::from(self.available))
    }
}

impl Tab {
    pub fn sessions(&self) -> Vec<SessionId> {
        let mut ids = Vec::new();
        self.layout.sessions(&mut ids);
        ids
    }

    pub fn is_split(&self) -> bool {
        matches!(self.layout, Layout::Split { .. })
    }

    pub fn geometry(&self, rect: PaneRect, sizing: SplitSizing) -> PaneLayout {
        let mut geometry = PaneLayout::default();
        self.layout.rectangles(rect, sizing, &mut geometry);
        geometry
    }

    pub fn resize_split(&mut self, id: SplitId, fraction: f64) -> bool {
        self.layout.set_fraction(id, fraction)
    }
}

pub struct Workspace {
    pub tabs: Vec<Tab>,
    pub active_tab: usize,
}

impl Workspace {
    pub fn new(id: SessionId) -> Self {
        Self { tabs: vec![Tab { layout: Layout::Pane(id), active: id }], active_tab: 0 }
    }

    pub fn active(&self) -> SessionId {
        self.tabs[self.active_tab].active
    }

    pub fn visible(&self, id: SessionId) -> bool {
        self.tabs[self.active_tab].sessions().contains(&id)
    }

    pub fn new_tab(&mut self, id: SessionId) {
        self.tabs.push(Tab { layout: Layout::Pane(id), active: id });
        self.active_tab = self.tabs.len() - 1;
    }

    pub fn split(&mut self, id: SessionId, axis: Axis) {
        let tab = &mut self.tabs[self.active_tab];
        assert!(tab.layout.split(tab.active, id, axis), "active pane missing from layout");
        tab.active = id;
    }

    pub fn select(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active_tab = index;
        }
    }

    #[cfg(any(test, not(target_os = "macos")))]
    pub fn cycle_tab(&mut self, forward: bool) {
        let count = self.tabs.len();
        self.active_tab = (self.active_tab + if forward { 1 } else { count - 1 }) % count;
    }

    pub fn cycle_pane(&mut self, forward: bool) {
        let tab = &mut self.tabs[self.active_tab];
        let ids = tab.sessions();
        let index = ids.iter().position(|id| *id == tab.active).expect("active pane missing");
        tab.active = ids[(index + if forward { 1 } else { ids.len() - 1 }) % ids.len()];
    }

    pub fn focus(&mut self, id: SessionId) {
        assert!(self.visible(id), "cannot focus a hidden pane");
        self.tabs[self.active_tab].active = id;
    }

    /// Remove a session, collapsing split nodes and empty tabs. Returns whether any tabs remain.
    pub fn remove(&mut self, id: SessionId) -> bool {
        let index = self
            .tabs
            .iter()
            .position(|tab| tab.sessions().contains(&id))
            .expect("session missing from workspace");
        let tab = self.tabs.remove(index);
        if let Some(layout) = tab.layout.remove(id) {
            let mut ids = Vec::new();
            layout.sessions(&mut ids);
            let active = if tab.active == id { ids[0] } else { tab.active };
            self.tabs.insert(index, Tab { layout, active });
        } else if index < self.active_tab {
            self.active_tab -= 1;
        }
        if self.tabs.is_empty() {
            return false;
        }
        self.active_tab = self.active_tab.min(self.tabs.len() - 1);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZING: SplitSizing = SplitSizing { gap: 2, min_width: 20, min_height: 12 };

    #[test]
    fn nested_splits_cover_odd_sized_viewport_without_overlap() {
        let a = SessionId::allocate();
        let b = SessionId::allocate();
        let c = SessionId::allocate();
        let mut workspace = Workspace::new(a);
        workspace.split(b, Axis::Horizontal);
        workspace.split(c, Axis::Vertical);
        let rect = PaneRect { x: 7, y: 23, width: 101, height: 79 };
        let geometry = workspace.tabs[0].geometry(rect, SIZING);
        let regions: Vec<_> = geometry
            .panes
            .iter()
            .map(|(_, rect)| rect)
            .chain(geometry.dividers.iter().map(|divider| &divider.rect))
            .collect();
        for y in rect.y..rect.y + rect.height {
            for x in rect.x..rect.x + rect.width {
                assert_eq!(regions.iter().filter(|r| r.contains(x.into(), y.into())).count(), 1);
            }
        }
        assert_eq!(geometry.panes.len(), 3);
        assert_eq!(geometry.dividers.len(), 2);
        assert_eq!(workspace.active(), c);
    }

    #[test]
    fn dragging_outer_divider_preserves_minimum_size_of_nested_parallel_splits() {
        let first = SessionId::allocate();
        let second = SessionId::allocate();
        let third = SessionId::allocate();
        let mut workspace = Workspace::new(first);
        workspace.split(second, Axis::Horizontal);
        workspace.split(third, Axis::Horizontal);
        let rect = PaneRect { x: 7, y: 23, width: 202, height: 80 };
        let tab = &mut workspace.tabs[0];
        let outer = tab.geometry(rect, SIZING).dividers[0];
        assert!(tab.resize_split(outer.id, outer.fraction_at(500.).unwrap()));

        let geometry = tab.geometry(rect, SIZING);
        let widths: Vec<_> = geometry.panes.iter().map(|(_, pane)| pane.width).collect();
        assert_eq!(widths, [158, 20, 20]);
        let larger = tab.geometry(PaneRect { width: 402, ..rect }, SIZING);
        assert_eq!(larger.panes[0].1.width, 316);

        let tiny = tab.geometry(PaneRect { width: 40, ..rect }, SIZING);
        assert!(tiny.dividers[0].fraction_at(32.).is_none());
        assert_eq!(tab.geometry(rect, SIZING).panes[0].1.width, 158);
    }

    #[test]
    fn closing_background_tab_preserves_active_session() {
        let a = SessionId::allocate();
        let b = SessionId::allocate();
        let mut workspace = Workspace::new(a);
        workspace.new_tab(b);
        assert!(workspace.remove(a));
        assert_eq!(workspace.active(), b);
        assert_eq!(workspace.active_tab, 0);
        assert!(!workspace.remove(b));
    }

    #[test]
    fn closing_split_collapses_layout_and_keeps_other_session_ids() {
        let a = SessionId::allocate();
        let b = SessionId::allocate();
        let c = SessionId::allocate();
        let mut workspace = Workspace::new(a);
        workspace.split(b, Axis::Horizontal);
        workspace.split(c, Axis::Vertical);
        workspace.remove(b);
        assert_eq!(workspace.tabs[0].sessions(), vec![a, c]);
        workspace.remove(c);
        assert_eq!(workspace.active(), a);
        let rect = PaneRect { x: 0, y: 0, width: 800, height: 600 };
        let geometry = workspace.tabs[0].geometry(rect, SIZING);
        assert_eq!(geometry.panes, vec![(a, rect)]);
        assert!(geometry.dividers.is_empty());
    }

    #[test]
    fn tab_and_pane_navigation_wrap_independently() {
        let a = SessionId::allocate();
        let b = SessionId::allocate();
        let c = SessionId::allocate();
        let mut workspace = Workspace::new(a);
        workspace.split(b, Axis::Horizontal);
        workspace.new_tab(c);
        workspace.cycle_tab(true);
        assert_eq!(workspace.active(), b);
        workspace.cycle_pane(true);
        assert_eq!(workspace.active(), a);
        workspace.cycle_tab(false);
        assert_eq!(workspace.active(), c);
    }
}
