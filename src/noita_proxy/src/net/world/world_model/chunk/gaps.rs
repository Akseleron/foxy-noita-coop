use super::{CHUNK_SQUARE, Chunk, CompactPixel};
use wide::{CmpEq, i16x16};

impl Chunk {
    /// Enumerate exactly (local == normal air && owner != normal air), in
    /// raster order. No allocations and no guesses about fluids, moss or
    /// unknown materials. The repair policy checks each candidate separately
    /// and can still abort the entire repair on the first unsafe cell.
    pub(in crate::net::world) fn air_gaps<'a>(
        &'a self,
        owner: &'a Self,
        air: CompactPixel,
    ) -> impl Iterator<Item = usize> + 'a {
        const { assert!(CHUNK_SQUARE.is_multiple_of(16)) };
        let empty = i16x16::splat(air.raw() as i16);
        self.pixels
            .as_chunks::<16>()
            .0
            .iter()
            .zip(owner.pixels.as_chunks::<16>().0)
            .enumerate()
            .flat_map(move |(block, (&here, &there))| {
                let here: i16x16 = bytemuck::cast(here);
                let there: i16x16 = bytemuck::cast(there);
                let mut bits = (here.cmp_eq(empty) & !there.cmp_eq(empty)).move_mask() as u16;
                std::iter::from_fn(move || {
                    if bits == 0 {
                        return None;
                    }
                    let offset = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    Some(block * 16 + offset)
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Pixel, PixelFlags};
    use super::*;

    fn check(a: &Chunk, b: &Chunk, air: CompactPixel) {
        let expected = (0..CHUNK_SQUARE)
            .filter(|&i| a.compact_pixel(i) == air && b.compact_pixel(i) != air)
            .collect::<Vec<_>>();
        let got = a.air_gaps(b, air).collect::<Vec<_>>();
        assert_eq!(got, expected);
        // The policy can stop on the first candidate over its limit.
        // Check the truncated walk as well as a full scan.
        assert!(
            a.air_gaps(b, air)
                .take(4097)
                .eq(expected.into_iter().take(4097))
        );
    }

    fn compact(material: u16, flags: PixelFlags) -> CompactPixel {
        Pixel { material, flags }.to_compact()
    }

    #[test]
    fn raster_order_including_last_lane_row_and_chunk() {
        let air = compact(0, PixelFlags::Normal);
        let fluid = compact(0, PixelFlags::Fluid);
        let mut a = Chunk::default();
        let mut b = Chunk::default();
        a.pixels.fill(air.raw());
        check(&a, &b, air);
        check(&b, &a, air);
        b.pixels.fill(air.raw());
        check(&a, &b, air);
        for lane in 0..16 {
            for i in [
                lane,
                16 + lane,
                112 + lane,
                128 + lane,
                CHUNK_SQUARE - 16 + lane,
            ] {
                b.pixels[i] = fluid.raw();
            }
            check(&a, &b, air);
            for i in (lane..CHUNK_SQUARE).step_by(16) {
                a.pixels[i] = fluid.raw();
            }
            check(&a, &b, air);
        }
    }

    #[test]
    fn all_material_ids_and_flags_match_scalar_in_both_directions() {
        let air = compact(0, PixelFlags::Normal);
        let mut a = Chunk::default();
        let mut b = Chunk::default();
        let mut seed = 417005u32;
        for flags in [PixelFlags::Normal, PixelFlags::Fluid, PixelFlags::Unknown] {
            for start in (0..=u16::MAX as usize).step_by(CHUNK_SQUARE) {
                for i in 0..CHUNK_SQUARE {
                    let pixel = compact((start + i) as u16, flags).raw();
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    (a.pixels[i], b.pixels[i]) = match seed & 3 {
                        0 => (pixel, air.raw()),
                        1 => (pixel, pixel),
                        2 => (air.raw(), air.raw()),
                        _ => (air.raw(), pixel),
                    };
                }
                check(&a, &b, air);
                check(&b, &a, air);
            }
        }
    }
}
