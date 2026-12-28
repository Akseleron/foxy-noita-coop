//! Local and remote simulation rates. A first sample can be zero when loading
//! a late join, or when Noita reuses its wall clock for a new run. Only scale
//! velocities once both peers have measured a useful interval.
use std::num::NonZeroU8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FrameRate(NonZeroU8);

impl FrameRate {
    pub(crate) fn new(value: isize) -> Option<Self> {
        u8::try_from(value)
            .ok()
            .filter(|&n| n <= 60)
            .and_then(NonZeroU8::new)
            .map(Self)
    }

    pub(crate) fn ratio(from: Option<&Self>, to: Option<&Self>) -> f32 {
        match (from, to) {
            (Some(from), Some(to)) => f32::from(from.0.get()) / f32::from(to.0.get()),
            _ => 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slow_start_must_not_feed_nan_or_infinity_to_the_solver() {
        // Observed at frame 11 of a real late join. The frame counter starts
        // over, but the game timer includes the 56s spent in the menu.
        let first = (11.0_f32 / 56.1067).round();
        assert_eq!(first, 0.0);
        let old = 5.0 / first;
        assert!((old * 0.0).is_nan() && (old * 1.0).is_infinite());
        let five = FrameRate::new(5);
        for n in [isize::MIN, -1, 0, 61, 255, 256, 257, isize::MAX] {
            let bad = FrameRate::new(n);
            assert!(bad.is_none());
            assert_eq!(FrameRate::ratio(five.as_ref(), bad.as_ref()), 1.0);
            assert_eq!(FrameRate::ratio(bad.as_ref(), five.as_ref()), 1.0);
            assert_eq!(FrameRate::ratio(bad.as_ref(), None), 1.0);
        }
    }

    #[test]
    fn real_frame_rates_keep_the_original_scaling() {
        for a in 1..=60 {
            for b in 1..=60 {
                let ratio =
                    FrameRate::ratio(FrameRate::new(a).as_ref(), FrameRate::new(b).as_ref());
                assert_eq!(ratio, a as f32 / b as f32);
                assert!(ratio.is_finite());
            }
        }
    }
}
