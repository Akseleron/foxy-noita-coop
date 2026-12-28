//! One exact test workload shared by the simulator and the two-process CLI lab.
pub(crate) const OLD_LEN: usize = 157;
pub(crate) const OLD_CONTROLS: usize = 28;
pub(crate) const NEW_CONTROLS: usize = 4;
pub(crate) const FRAME_FIELD: usize = 72;

pub(crate) struct Motion {
    old: Vec<u8>,
    new: Vec<u8>,
    period: u32,
}

fn unhex(data: &str) -> Vec<u8> {
    (0..data.trim().len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&data[index..index + 2], 16).unwrap())
        .collect()
}

impl Motion {
    pub(crate) fn new(period: u32) -> Self {
        let old = unhex(include_str!("../../../../../tests/player-frame-v417.hex"));
        let mut new = unhex(include_str!("../player-frame-few5.hex"));
        assert_eq!(new.remove(0), 18);
        assert_eq!(old.len(), OLD_LEN);
        assert_eq!(&old[OLD_CONTROLS..OLD_CONTROLS + 79], &new[4..83]);
        assert_eq!(&old[119..140], &new[83..104]);
        assert!(period > 0);
        Self { old, new, period }
    }

    pub(crate) fn bytes(&self, ms: u32, few: bool) -> Option<Vec<u8>> {
        if !ms.is_multiple_of(self.period) {
            return None;
        }
        let (mut data, controls, pos) = if few {
            (self.new.clone(), NEW_CONTROLS, 83)
        } else {
            (self.old.clone(), OLD_CONTROLS, 119)
        };
        let frame = controls + FRAME_FIELD;
        data[frame..frame + 4].copy_from_slice(&ms.to_le_bytes());
        let tick = ms / self.period;
        let walk = ms / 500;
        data[controls + 77] = if walk.is_multiple_of(2) { 0x8a } else { 0x4a };
        // Any peer can reconstruct a single latest sample after an outage.
        // Match the exact layout of the registered packed types on each side.
        let x = 220.
            + (if walk.is_multiple_of(2) {
                ms % 500
            } else {
                500 - ms % 500
            }) as f32
                * 0.073;
        let y = -78.3 + (ms % 41) as f32 * 0.005;
        data[pos + 4..pos + 8].copy_from_slice(&x.to_le_bytes());
        data[pos + 8..pos + 12].copy_from_slice(&y.to_le_bytes());
        let mouse = 128.0 + ((tick * 977) % 701) as f32 * 0.75;
        data[controls + 24..controls + 28].copy_from_slice(&mouse.to_le_bytes());
        if few && tick != 0 && walk == (ms - self.period) / 500 {
            data[0] &= !8;
        }
        Some(data)
    }
}
