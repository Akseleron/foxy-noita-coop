//! Exact RLE boundaries for outbound world chunks. Every lane compares
//! against its own predecessor, including the last cell of the prior block.
//! A skipped cell and an explicitly reported unknown material are distinct.
use super::super::encoding::PixelRun;
use super::{CHUNK_SQUARE, Chunk, CompactPixel};
use wide::{CmpEq, i8x16, i16x16};

impl Chunk {
    fn runs<T, const ALL: bool>(&self, value: impl Fn(usize) -> T) -> Vec<PixelRun<T>> {
        const { assert!(CHUNK_SQUARE.is_multiple_of(16)) };
        let mut result = Vec::new();
        let mut start = 0;
        let mut last_flag = 0;
        // A bool occupies exactly one initialized byte. Only read this view.
        let flags = bytemuck::cast_slice::<bool, i8>(&self.changed.0)
            .as_chunks::<16>()
            .0;
        for (block, pixels) in self.pixels.as_chunks::<16>().0.iter().enumerate() {
            let present = if ALL {
                u16::MAX
            } else {
                let flags = i8x16::new(flags[block]);
                !(flags.cmp_eq(i8x16::splat(0)).move_mask() as u16)
            };
            let before = (present << 1) | last_flag;
            last_flag = present >> 15;
            let mut edges = present ^ before;
            let both = present & before;
            if both != 0 {
                let here: i16x16 = bytemuck::cast(*pixels);
                let adjacent = |start: usize| {
                    let neighbor: [u16; 16] = self.pixels[start..start + 16].try_into().unwrap();
                    !(here.cmp_eq(bytemuck::cast(neighbor)).move_mask() as u16)
                };
                // The first block has no preceding cell. Use successors
                // instead, with the same boundary assigned to the later cell.
                let difference = if block == 0 {
                    adjacent(1) << 1
                } else {
                    adjacent(block * 16 - 1)
                };
                edges |= both & difference;
            }
            // The first cell always begins a run, regardless of its value.
            if block == 0 {
                edges &= !1;
            }
            while edges != 0 {
                let next = block * 16 + edges.trailing_zeros() as usize;
                result.push(PixelRun {
                    length: (next - start) as u32,
                    data: value(start),
                });
                start = next;
                edges &= edges - 1;
            }
        }
        result.push(PixelRun {
            length: (CHUNK_SQUARE - start) as u32,
            data: value(start),
        });
        result
    }

    pub(in crate::net::world::world_model) fn delta_runs(
        &self,
        all: bool,
    ) -> Vec<PixelRun<Option<CompactPixel>>> {
        if all {
            self.runs::<_, true>(|i| Some(self.compact_pixel(i)))
        } else {
            self.runs::<_, false>(|i| {
                let raw = self.pixels[i] * u16::from(self.changed(i));
                std::num::NonZeroU16::new(raw).map(CompactPixel)
            })
        }
    }

    pub(super) fn all_runs(&self) -> Vec<PixelRun<CompactPixel>> {
        self.runs::<_, true>(|i| self.compact_pixel(i))
    }
}
