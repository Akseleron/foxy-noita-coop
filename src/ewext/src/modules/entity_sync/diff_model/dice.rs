//! Stock dice borrow the stains field: byte zero is the active flag and
//! the high word is the signed seed. Keep the existing wire format.
use super::{EntityHandle, VarName};

const RNG: VarName = VarName::from_str("ew_rng");

pub(super) fn stock(path: &str) -> bool {
    matches!(
        path,
        "data/entities/items/pickup/physics_die.xml"
            | "data/entities/items/pickup/physics_greed_die.xml"
    )
}

fn packed(active: bool, seed: i32) -> u64 {
    (u64::from(seed as u32) << 32) | u64::from(active)
}

// A completed roll can be entirely between two observations or become
// visible when the item changes owner. The die's Lua script records its
// last consumed seed even if DES never sampled a positive counter.
fn decide(
    previous: u64,
    active: bool,
    stored: Option<i32>,
    consumed: Option<i32>,
    choose: impl FnOnce(Option<i32>) -> i32,
) -> (u64, Option<i32>) {
    if active {
        // Lua uses seed zero if the very first observation is in flight.
        // On transfer, the existing component is the source of truth.
        return (packed(true, stored.unwrap_or(0)), None);
    }
    if previous as u8 == 0
        && let Some(seed) = stored
        && consumed != Some(seed)
    {
        return (packed(false, seed), None);
    }
    let seed = choose(consumed.or(stored));
    (packed(false, seed), Some(seed))
}

pub(super) fn update(
    handle: &mut EntityHandle<'_>,
    previous: u64,
    active: bool,
) -> eyre::Result<u64> {
    let stored = handle.get_var(RNG).map(|v| v.value_int()).transpose()?;
    let consumed = if active {
        None
    } else {
        handle
            .get_var_unknown("ew_foxy_last_roll")
            .map(|v| v.value_int())
            .transpose()?
    };
    let (word, write) = decide(previous, active, stored, consumed, |last| {
        // An immediate repeat would be treated as a retransmission by Lua.
        // A uniform nonzero offset excludes exactly the previous seed.
        match last {
            Some(seed) => seed.wrapping_add(rand::random_range(1..=u32::MAX) as i32),
            None => rand::random(),
        }
    });
    if let Some(seed) = write {
        handle.get_var_or_default(RNG)?.set_value_int(seed)?;
    }
    Ok(word)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn no_draw(_: Option<i32>) -> i32 {
        panic!("unexpected draw")
    }

    #[test]
    fn idle_word_is_constant_for_every_signed_seed_including_zero() {
        for seed in [i32::MIN, -1, 0, 1, i32::MAX] {
            let (mut value, write) = decide(0, false, None, None, |old| {
                assert_eq!(old, None);
                seed
            });
            assert_eq!(write, Some(seed));
            assert_eq!(&value.to_le_bytes()[..4], &[0; 4]);
            assert_eq!(&value.to_le_bytes()[4..], &seed.to_le_bytes());
            for _ in 0..3600 {
                let (next, change) = decide(value, false, Some(seed), None, no_draw);
                assert_eq!((next, change), (value, None));
                value = next;
            }
        }
    }

    #[test]
    fn launch_and_result_arm_exactly_one_successor() {
        let start = packed(false, -7);
        let (rolling, write) = decide(start, true, Some(-7), Some(612), no_draw);
        assert_eq!((rolling, write), (start | 1, None));
        assert_eq!(
            decide(rolling, true, Some(-7), None, no_draw),
            (rolling, None)
        );
        for previous in [rolling, start, 0] {
            let next = decide(previous, false, Some(-7), Some(-7), |old| {
                assert_eq!(old, Some(-7));
                0
            });
            assert_eq!(next, (0, Some(0)));
            assert_eq!(decide(next.0, false, Some(0), Some(-7), no_draw), (0, None));
        }
    }

    #[test]
    fn rolling_on_first_sight_and_transfer_preserve_the_lua_seed() {
        assert_eq!(decide(0, true, None, None, no_draw), (1, None));
        assert_eq!(
            decide(0, true, Some(61), None, no_draw),
            (packed(true, 61), None)
        );
        assert_eq!(
            decide(0, false, Some(61), Some(0), no_draw),
            (packed(false, 61), None)
        );
        assert_eq!(
            decide(1, false, None, Some(0), |old| {
                assert_eq!(old, Some(0));
                -1
            }),
            (packed(false, -1), Some(-1))
        );
        assert!(!stock("mods/example/physics_die.xml"));
        assert!(!stock("data/entities/items/pickup/physics_die.xml.extra"));
        assert!(stock("data/entities/items/pickup/physics_greed_die.xml"));
        assert!(stock("data/entities/items/pickup/physics_die.xml"));
    }
}
