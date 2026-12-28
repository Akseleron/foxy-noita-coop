//! Opening a new session used to mask every remote spawn for 120 frames,
//! even when local terrain and player data were already loaded.
#[derive(Default)]
pub(super) struct Readiness {
    consecutive: u8,
    last: Option<i32>,
}

impl Readiness {
    /// Require three distinct consecutive frames with valid local geometry.
    /// After startup preserve upstream behaviour for spectator/respawn cases.
    pub(super) fn ready(&mut self, frame: i32, probe: impl FnOnce() -> bool) -> bool {
        if frame > 120 || self.consecutive == 3 {
            return true;
        }
        if self.last == Some(frame) {
            return false;
        }
        if self.last != Some(frame.saturating_sub(1)) {
            self.consecutive = 0;
        }
        self.last = Some(frame);
        self.consecutive = if probe() { self.consecutive + 1 } else { 0 };
        self.consecutive == 3
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_waits_for_stable_loaded_frames() {
        let mut r = Readiness::default();
        for (frame, loaded) in [
            (12, true),
            (12, true),
            (13, true),
            (14, false),
            (15, true),
            (21, true),
            (22, true),
        ] {
            assert!(!r.ready(frame, || loaded));
        }
        assert!(r.ready(23, || true));
        assert!(r.ready(24, || panic!("probe after readiness")));
    }

    #[test]
    fn spectator_retains_legacy_startup_limit() {
        let mut r = Readiness::default();
        assert!(!r.ready(120, || false));
        assert!(r.ready(121, || panic!("no player in spectator mode")));
    }
}
