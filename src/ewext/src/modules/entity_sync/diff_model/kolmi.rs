//! An active Kolmi finishes the victory coroutine on the current owner.
//! Unloading an arena must not restart that coroutine on a nearby peer.

pub(super) fn finishing(kolmi: bool, active: bool, hp: f32) -> bool {
    kolmi && active && hp <= 0.0
}

/// The uninitialized item representation is (-1, None). An enemy waiting
/// for its death script can legitimately have exactly -1 HP.
pub(super) fn has_health(hp: f32, maximum: Option<f32>) -> bool {
    hp != -1.0 || maximum.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_dying_active_kolmi_stays_with_its_current_owner() {
        for hp in [0.0, -1.0, -19933.576] {
            assert!(finishing(true, true, hp));
            assert!(!finishing(true, false, hp));
            assert!(!finishing(false, true, hp));
        }
        assert!(!finishing(true, true, 0.01));
    }

    #[test]
    fn a_known_health_pool_disambiguates_the_old_item_sentinel() {
        assert!(!has_health(-1.0, None));
        assert!(has_health(-1.0, Some(56.5)));
        assert!(has_health(0.0, Some(66.42)));
        assert!(has_health(21.0, None));
    }
}
