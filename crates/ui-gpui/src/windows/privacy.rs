//! Process-local visibility mask. Application visibility and view entities stay intact.
use std::{cell::Cell, rc::Rc};

pub(super) struct PrivacyState {
    pub(super) masked: Rc<Cell<bool>>,
    pub(super) generation: u64,
    restore: [bool; 7],
}

impl Default for PrivacyState {
    fn default() -> Self {
        Self {
            masked: Rc::new(Cell::new(false)),
            generation: 0,
            restore: [false; 7],
        }
    }
}

impl PrivacyState {
    pub(super) fn set_masked(&mut self, masked: bool, eligible: [bool; 7]) -> bool {
        if self.masked.replace(masked) == masked {
            return false;
        }
        self.generation = self.generation.wrapping_add(1);
        if masked {
            self.restore = eligible;
        }
        true
    }

    pub(super) fn forget(&mut self, index: usize) {
        self.restore[index] = false;
    }

    pub(super) fn restores(&self, index: usize, wanted: bool, exists: bool) -> bool {
        !self.masked.get() && self.restore[index] && wanted && exists
    }

    pub(super) fn can_activate_opening(&self, generation: u64, activate: bool) -> bool {
        !self.masked.get() && self.generation == generation && activate
    }
}

pub(super) fn shortcut(value: Option<&str>) -> &str {
    value.unwrap_or("Ctrl+Shift+H").trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_only_existing_wanted_instances_from_the_mask() {
        let mut privacy = PrivacyState::default();
        let shared = privacy.masked.clone();
        assert!(privacy.set_masked(true, [true, false, true, true, true, false, false]));
        assert!(shared.get());
        for index in 0..7 {
            assert!(!privacy.restores(index, true, true));
        }
        // A chart closed and a hover invalidated while hidden must not return.
        privacy.forget(3);
        privacy.forget(4);
        assert!(privacy.set_masked(false, [false; 7]));
        assert!(!shared.get());
        assert!(privacy.restores(0, true, true));
        assert!(privacy.restores(2, true, true));
        assert!(!privacy.restores(2, false, true));
        assert!(!privacy.restores(2, true, false));
        for index in [1, 3, 4, 5, 6] {
            assert!(!privacy.restores(index, true, true));
        }
        // A second hide captures the current set, not a previous cycle's set.
        privacy.set_masked(true, [false, true, false, false, false, false, false]);
        privacy.set_masked(false, [false; 7]);
        assert!(!privacy.restores(0, true, true));
        assert!(privacy.restores(1, true, true));
    }

    #[test]
    fn pending_open_never_activates_across_a_hide_restore_cycle() {
        let mut privacy = PrivacyState::default();
        let before_hide = privacy.generation;
        assert!(privacy.can_activate_opening(before_hide, true));
        privacy.set_masked(true, [true; 7]);
        assert!(!privacy.can_activate_opening(before_hide, true));
        let hidden_generation = privacy.generation;
        assert!(!privacy.set_masked(true, [false; 7]));
        assert_eq!(privacy.generation, hidden_generation);
        privacy.set_masked(false, [false; 7]);
        assert!(!privacy.can_activate_opening(before_hide, true));
        assert!(!privacy.can_activate_opening(privacy.generation, false));
        assert!(privacy.can_activate_opening(privacy.generation, true));
    }

    #[test]
    fn absent_shortcut_falls_back_but_explicit_empty_disables() {
        assert_eq!(shortcut(None), "Ctrl+Shift+H");
        assert_eq!(shortcut(Some("")), "");
        assert_eq!(shortcut(Some("   ")), "");
        assert_eq!(shortcut(Some(" Alt+P ")), "Alt+P");
    }
}
