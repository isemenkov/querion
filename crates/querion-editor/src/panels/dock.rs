//! The docks around the split tree: a left, a right and a bottom one,
//! each holding panels as tabs. Sizes are in cells, columns for the side
//! docks and rows for the bottom one.

use crate::panels::panel::PanelId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DockSide {
    Left,
    Right,
    Bottom,
}

impl DockSide {
    pub const ALL: [Self; 3] = [Self::Left, Self::Right, Self::Bottom];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Bottom => "bottom",
        }
    }

    /// The smallest and largest size, in columns for a side dock and rows
    /// for the bottom one.
    #[must_use]
    pub const fn limits(self) -> (u16, u16) {
        match self {
            Self::Left | Self::Right => (SIDE_MIN, SIDE_MAX),
            Self::Bottom => (BOTTOM_MIN, BOTTOM_MAX),
        }
    }

    /// The cells `grow_dock` and `shrink_dock` change the size by.
    #[must_use]
    pub const fn step(self) -> u16 {
        match self {
            Self::Left | Self::Right => 4,
            Self::Bottom => 2,
        }
    }

    #[must_use]
    pub fn clamp(self, size: u16) -> u16 {
        let (min, max) = self.limits();
        size.clamp(min, max)
    }
}

pub const SIDE_MIN: u16 = 12;
pub const SIDE_MAX: u16 = 200;
pub const BOTTOM_MIN: u16 = 3;
pub const BOTTOM_MAX: u16 = 100;

pub const DEFAULT_LEFT: u16 = 32;
pub const DEFAULT_RIGHT: u16 = 40;
pub const DEFAULT_BOTTOM: u16 = 12;

/// One dock: its panels in tab order, the one shown, whether it is open
/// and its size. A dock without panels is never drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dock {
    pub(crate) panels: Vec<PanelId>,
    pub(crate) active: Option<PanelId>,
    pub(crate) open: bool,
    pub(crate) size: u16,
    /// The list rows and the columns the last frame drew it with, 0 rows
    /// when it had no room; `None` before any frame said.
    pub(crate) drawn: Option<(usize, usize)>,
}

impl Dock {
    const fn new(size: u16) -> Self {
        Self {
            panels: Vec::new(),
            active: None,
            open: false,
            size,
            drawn: None,
        }
    }

    #[must_use]
    pub fn panels(&self) -> &[PanelId] {
        &self.panels
    }

    #[must_use]
    pub const fn active(&self) -> Option<PanelId> {
        self.active
    }

    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.open
    }

    #[must_use]
    pub const fn size(&self) -> u16 {
        self.size
    }

    /// Open with a panel to show.
    #[must_use]
    pub const fn is_shown(&self) -> bool {
        self.open && self.active.is_some()
    }

    /// The list rows and the columns the last frame drew.
    #[must_use]
    pub const fn drawn(&self) -> Option<(usize, usize)> {
        self.drawn
    }

    /// Shown, and drawn by the last frame or not drawn yet.
    #[must_use]
    pub fn is_visible(&self) -> bool {
        self.is_shown() && self.drawn.is_none_or(|(rows, _)| rows > 0)
    }

    pub(crate) fn add(&mut self, panel: PanelId) {
        if !self.panels.contains(&panel) {
            self.panels.push(panel);
        }
        if self.active.is_none() {
            self.active = Some(panel);
        }
    }

    pub(crate) fn remove(&mut self, panel: PanelId) {
        let Some(at) = self.panels.iter().position(|&p| p == panel) else {
            return;
        };
        self.panels.remove(at);
        if self.active == Some(panel) {
            self.active = self
                .panels
                .get(at.min(self.panels.len().saturating_sub(1)))
                .copied();
        }
    }

    /// The panel `steps` tabs after (`forward`) or before the active one,
    /// wrapping.
    pub(crate) fn step(&self, forward: bool) -> Option<PanelId> {
        let active = self.active?;
        let at = self.panels.iter().position(|&p| p == active)?;
        let len = self.panels.len();
        let to = if forward {
            (at + 1) % len
        } else {
            (at + len - 1) % len
        };
        self.panels.get(to).copied()
    }
}

/// The three docks and which was focused last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Docks {
    left: Dock,
    right: Dock,
    bottom: Dock,
    pub(crate) last_focused: Option<DockSide>,
}

impl Default for Docks {
    fn default() -> Self {
        Self {
            left: Dock::new(DEFAULT_LEFT),
            right: Dock::new(DEFAULT_RIGHT),
            bottom: Dock::new(DEFAULT_BOTTOM),
            last_focused: None,
        }
    }
}

impl Docks {
    #[must_use]
    pub const fn get(&self, side: DockSide) -> &Dock {
        match side {
            DockSide::Left => &self.left,
            DockSide::Right => &self.right,
            DockSide::Bottom => &self.bottom,
        }
    }

    pub(crate) const fn get_mut(&mut self, side: DockSide) -> &mut Dock {
        match side {
            DockSide::Left => &mut self.left,
            DockSide::Right => &mut self.right,
            DockSide::Bottom => &mut self.bottom,
        }
    }

    /// The dock holding `panel`.
    #[must_use]
    pub fn side_of(&self, panel: PanelId) -> Option<DockSide> {
        DockSide::ALL
            .into_iter()
            .find(|&side| self.get(side).panels.contains(&panel))
    }

    /// Sets the size, clamped to the side's limits.
    pub(crate) fn resize(&mut self, side: DockSide, cells: u16) {
        self.get_mut(side).size = side.clamp(cells);
    }

    /// The size changed by `cells` times the count, clamped.
    pub(crate) fn grow(&mut self, side: DockSide, cells: i64) {
        let wanted = i64::from(self.get(side).size).saturating_add(cells);
        let wanted = u16::try_from(wanted.clamp(0, i64::from(u16::MAX))).unwrap_or(u16::MAX);
        self.resize(side, wanted);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_clamp_to_the_side_limits() {
        let mut docks = Docks::default();
        docks.resize(DockSide::Left, 3);
        assert_eq!(docks.get(DockSide::Left).size(), SIDE_MIN);
        docks.resize(DockSide::Right, 999);
        assert_eq!(docks.get(DockSide::Right).size(), SIDE_MAX);
        docks.resize(DockSide::Bottom, 0);
        assert_eq!(docks.get(DockSide::Bottom).size(), BOTTOM_MIN);
        docks.resize(DockSide::Bottom, 101);
        assert_eq!(docks.get(DockSide::Bottom).size(), BOTTOM_MAX);
        docks.resize(DockSide::Bottom, 20);
        assert_eq!(docks.get(DockSide::Bottom).size(), 20);
    }

    #[test]
    fn grow_and_shrink_by_cells() {
        let mut docks = Docks::default();
        docks.grow(DockSide::Left, 8);
        assert_eq!(docks.get(DockSide::Left).size(), DEFAULT_LEFT + 8);
        docks.grow(DockSide::Left, -1000);
        assert_eq!(docks.get(DockSide::Left).size(), SIDE_MIN);
        docks.grow(DockSide::Bottom, i64::MAX);
        assert_eq!(docks.get(DockSide::Bottom).size(), BOTTOM_MAX);
    }

    #[test]
    fn an_empty_dock_is_never_shown() {
        let mut docks = Docks::default();
        docks.get_mut(DockSide::Left).open = true;
        assert!(!docks.get(DockSide::Left).is_shown());
        docks.get_mut(DockSide::Left).add(PanelId(1));
        assert!(docks.get(DockSide::Left).is_shown());
        assert_eq!(docks.side_of(PanelId(1)), Some(DockSide::Left));
        assert_eq!(docks.side_of(PanelId(2)), None);
    }

    #[test]
    fn tabs_step_and_removal_moves_the_active_one() {
        let mut dock = Dock::new(10);
        dock.add(PanelId(1));
        dock.add(PanelId(2));
        dock.add(PanelId(3));
        assert_eq!(dock.active(), Some(PanelId(1)));
        assert_eq!(dock.step(true), Some(PanelId(2)));
        assert_eq!(dock.step(false), Some(PanelId(3)));
        dock.active = Some(PanelId(3));
        dock.remove(PanelId(3));
        assert_eq!(dock.active(), Some(PanelId(2)));
        dock.remove(PanelId(1));
        dock.remove(PanelId(2));
        assert_eq!(dock.active(), None);
        assert_eq!(dock.panels(), &[] as &[PanelId]);
    }
}
