//! Process-local visibility mask. Application visibility and view entities stay intact.
use std::{cell::Cell, rc::Rc};

pub(super) struct PrivacyState {
    pub(super) masked: Rc<Cell<bool>>,
    pub(super) effectively_masked: Rc<Cell<bool>>,
    pub(super) generation: u64,
    peek_held: bool,
    restore: [bool; 8],
}

impl Default for PrivacyState {
    fn default() -> Self {
        Self {
            masked: Rc::new(Cell::new(false)),
            effectively_masked: Rc::new(Cell::new(false)),
            generation: 0,
            peek_held: false,
            restore: [false; 8],
        }
    }
}

impl PrivacyState {
    pub(super) fn set_masked(&mut self, masked: bool, eligible: [bool; 8]) -> bool {
        let was_peeking = self.peek_held;
        self.peek_held = false;
        self.effectively_masked.set(masked);
        let changed = self.masked.replace(masked) != masked;
        if !changed {
            // An explicit mask request while peeking must hide the revealed
            // windows even though the persistent privacy state was already set.
            return was_peeking;
        }
        self.generation = self.generation.wrapping_add(1);
        if masked {
            self.restore = eligible;
        }
        true
    }

    pub(super) fn set_peek(&mut self, held: bool) -> bool {
        if !self.masked.get() || self.peek_held == held {
            return false;
        }
        self.peek_held = held;
        self.effectively_masked.set(!held);
        true
    }

    pub(super) fn peek_held(&self) -> bool {
        self.peek_held
    }

    pub(super) fn restores(&self, index: usize, wanted: bool, exists: bool) -> bool {
        !self.masked.get() && self.restore[index] && wanted && exists
    }

    pub(super) fn peek_reveals(&self, index: usize, wanted: bool, exists: bool) -> bool {
        self.masked.get() && self.peek_held && self.restore[index] && wanted && exists
    }

    pub(super) fn restores_masked(&self, index: usize, wanted: bool, exists: bool) -> bool {
        self.masked.get() && self.restore[index] && wanted && exists
    }

    pub(super) fn forget(&mut self, index: usize) {
        self.restore[index] = false;
    }

    pub(super) fn can_activate_opening(&self, generation: u64, activate: bool) -> bool {
        !self.effectively_masked.get()
            && !self.peek_held
            && self.generation == generation
            && activate
    }
}

pub(super) fn shortcut(value: Option<&str>) -> &str {
    value.unwrap_or("Ctrl+Shift+H").trim()
}

pub(super) fn peek_shortcut(value: Option<&str>) -> &str {
    value.unwrap_or("Ctrl+Shift+Space").trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_only_existing_wanted_instances_from_the_mask() {
        let mut privacy = PrivacyState::default();
        let shared = privacy.masked.clone();
        assert!(privacy.set_masked(true, [true, false, true, true, true, false, false, false]));
        assert!(shared.get());
        for index in 0..8 {
            assert!(!privacy.restores(index, true, true));
        }
        // A chart closed and a hover invalidated while hidden must not return.
        privacy.forget(3);
        privacy.forget(4);
        assert!(privacy.set_masked(false, [false; 8]));
        assert!(!shared.get());
        assert!(privacy.restores(0, true, true));
        assert!(privacy.restores(2, true, true));
        assert!(!privacy.restores(2, false, true));
        assert!(!privacy.restores(2, true, false));
        for index in [1, 3, 4, 5, 6, 7] {
            assert!(!privacy.restores(index, true, true));
        }
        // A second hide captures the current set, not a previous cycle's set.
        privacy.set_masked(
            true,
            [false, true, false, false, false, false, false, false],
        );
        privacy.set_masked(false, [false; 8]);
        assert!(!privacy.restores(0, true, true));
        assert!(privacy.restores(1, true, true));
    }

    #[test]
    fn pending_open_never_activates_across_a_hide_restore_cycle() {
        let mut privacy = PrivacyState::default();
        let before_hide = privacy.generation;
        assert!(privacy.can_activate_opening(before_hide, true));
        privacy.set_masked(true, [true; 8]);
        assert!(!privacy.can_activate_opening(before_hide, true));
        let hidden_generation = privacy.generation;
        assert!(!privacy.set_masked(true, [false; 8]));
        assert_eq!(privacy.generation, hidden_generation);
        privacy.set_masked(false, [false; 8]);
        assert!(!privacy.can_activate_opening(before_hide, true));
        assert!(!privacy.can_activate_opening(privacy.generation, false));
        assert!(privacy.can_activate_opening(privacy.generation, true));
    }

    #[test]
    fn peek_reveals_only_saved_windows_and_release_hides_again() {
        let mut privacy = PrivacyState::default();
        assert!(privacy.set_masked(true, [true, false, true, false, false, false, false, false]));
        assert!(privacy.effectively_masked.get());
        assert!(privacy.set_peek(true));
        assert!(privacy.masked.get());
        assert!(!privacy.effectively_masked.get());
        assert!(privacy.peek_reveals(0, true, true));
        assert!(!privacy.peek_reveals(1, true, true));
        assert!(!privacy.restores(0, true, true));
        assert!(!privacy.set_peek(true));

        assert!(privacy.set_peek(false));
        assert!(privacy.effectively_masked.get());
        assert!(!privacy.peek_reveals(0, true, true));
        assert!(!privacy.set_peek(false));
        assert!(privacy.masked.get());
    }

    #[test]
    fn explicit_unmask_while_peeking_cannot_be_rehidden_by_release() {
        let mut privacy = PrivacyState::default();
        privacy.set_masked(
            true,
            [true, false, false, false, false, false, false, false],
        );
        privacy.set_peek(true);
        let generation = privacy.generation;
        assert!(privacy.set_masked(false, [false; 8]));
        assert_eq!(privacy.generation, generation + 1);
        assert!(!privacy.masked.get());
        assert!(!privacy.peek_held());
        assert!(!privacy.effectively_masked.get());
        assert!(!privacy.set_peek(false));
        assert!(!privacy.effectively_masked.get());
        assert!(privacy.restores(0, true, true));
    }

    #[test]
    fn explicit_mask_while_peeking_rehides_without_changing_restore_set() {
        let mut privacy = PrivacyState::default();
        privacy.set_masked(
            true,
            [true, false, false, false, false, false, false, false],
        );
        privacy.set_peek(true);
        let generation = privacy.generation;
        assert!(privacy.set_masked(true, [false; 8]));
        assert_eq!(privacy.generation, generation);
        assert!(privacy.masked.get());
        assert!(!privacy.peek_held());
        assert!(privacy.effectively_masked.get());
        assert!(privacy.restores_masked(0, true, true));
        assert!(!privacy.restores_masked(1, true, true));
    }

    #[test]
    fn pending_open_never_activates_during_peek_or_after_mask_cycle() {
        let mut privacy = PrivacyState::default();
        privacy.set_masked(
            true,
            [true, false, false, false, false, false, false, false],
        );
        let opening_generation = privacy.generation.wrapping_sub(1);
        privacy.set_peek(true);
        assert!(!privacy.can_activate_opening(opening_generation, true));
        assert!(!privacy.can_activate_opening(privacy.generation, true));
    }

    #[test]
    fn absent_shortcut_falls_back_but_explicit_empty_disables() {
        assert_eq!(shortcut(None), "Ctrl+Shift+H");
        assert_eq!(peek_shortcut(None), "Ctrl+Shift+Space");
        assert_eq!(shortcut(Some("")), "");
        assert_eq!(peek_shortcut(Some("")), "");
        assert_eq!(shortcut(Some("   ")), "");
        assert_eq!(shortcut(Some(" Alt+P ")), "Alt+P");
    }
}
