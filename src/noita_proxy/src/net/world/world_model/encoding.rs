use bitcode::{Decode, Encode};
use bytemuck::{AnyBitPattern, NoUninit, bytes_of, pod_read_unaligned};
use serde::{Deserialize, Serialize};
use std::mem::size_of;

#[derive(Debug, Clone, Copy, AnyBitPattern, NoUninit, Serialize, Deserialize, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct Header {
    pub x: i32,
    pub y: i32,
    pub w: u8,
    pub h: u8,
    pub run_count: u16,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct NoitaWorldUpdate {
    pub(crate) header: Header,
    pub(crate) runs: Vec<PixelRun<RawPixel>>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq, Clone, Copy)]
pub(crate) struct RawPixel {
    pub material: u16,
    pub flags: u8,
}

struct ByteParser<'a> {
    data: &'a [u8],
}

/// Stores a run of pixels.
/// Not specific to Noita side - length is an actual length
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Encode, Decode)]
pub struct PixelRun<Pixel> {
    pub length: u32,
    pub data: Pixel,
}

/// Converts a normal sequence of pixels to a run-length-encoded one.
pub struct PixelRunner<Pixel> {
    current_pixel: Option<Pixel>,
    current_run_len: u32,
    runs: Vec<PixelRun<Pixel>>,
}

impl<Pixel: Eq + Copy> Default for PixelRunner<Pixel> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Pixel: Eq + Copy> PixelRunner<Pixel> {
    pub fn new() -> Self {
        Self {
            current_pixel: None,
            current_run_len: 0,
            runs: Vec::new(),
        }
    }
    pub fn put_pixel(&mut self, pixel: Pixel) {
        if let Some(current) = self.current_pixel {
            if pixel != current {
                self.runs.push(PixelRun {
                    length: self.current_run_len,
                    data: current,
                });
                self.current_pixel = Some(pixel);
                self.current_run_len = 1;
            } else {
                self.current_run_len += 1;
            }
        } else {
            self.current_pixel = Some(pixel);
            self.current_run_len = 1;
        }
    }
    // Merge a complete span without iterating over its individual pixels.
    pub(in crate::net::world) fn put_span(&mut self, pixel: Pixel, count: usize) {
        if count != 0 {
            self.put_pixel(pixel);
            self.current_run_len += count as u32 - 1;
        }
    }
    pub fn build(mut self) -> Vec<PixelRun<Pixel>> {
        if self.current_run_len > 0 {
            self.runs.push(PixelRun {
                length: self.current_run_len,
                data: self.current_pixel.expect("has current pixel"),
            });
        }
        self.runs
    }
}

impl PixelRunner<RawPixel> {
    /// Note: w/h are actualy width/height -1
    pub fn into_noita_update(self, x: i32, y: i32, w: u8, h: u8) -> NoitaWorldUpdate {
        let runs = self.build();
        NoitaWorldUpdate {
            header: Header {
                x,
                y,
                w,
                h,
                run_count: runs.len() as u16,
            },
            runs,
        }
    }
}

impl<'a> ByteParser<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data }
    }

    fn next<T: AnyBitPattern>(&mut self) -> T {
        let size = size_of::<T>();
        let sli = &self.data[..size];
        self.data = &self.data[size..];
        pod_read_unaligned(sli)
    }

    fn next_run(&mut self) -> PixelRun<RawPixel> {
        PixelRun {
            length: u32::from(self.next::<u16>()) + 1,
            data: RawPixel {
                material: self.next(),
                flags: self.next(),
            },
        }
    }
}

impl NoitaWorldUpdate {
    pub fn load(data: &[u8]) -> Option<Self> {
        if data.len() < size_of::<Header>() {
            return None;
        }
        let mut parser = ByteParser::new(data);

        let header: Header = parser.next();
        let area = (u32::from(header.w) + 1) * (u32::from(header.h) + 1);
        if parser.data.len() != usize::from(header.run_count) * 5
            || u32::from(header.run_count) > area
            || header.x.checked_add(i32::from(header.w)).is_none()
            || header.y.checked_add(i32::from(header.h)).is_none()
        {
            return None;
        }
        let mut remaining = area;
        let mut runs = Vec::with_capacity(header.run_count.into());

        for _ in 0..header.run_count {
            let run = parser.next_run();
            remaining = remaining.checked_sub(run.length)?;
            runs.push(run);
        }

        (remaining == 0).then_some(Self { header, runs })
    }
    pub fn save(&self) -> Vec<u8> {
        let header = Header {
            run_count: self.runs.len() as u16,
            ..self.header
        };
        let mut buf = Vec::new();
        buf.extend_from_slice(bytes_of(&header));

        for run in &self.runs {
            let len = u16::try_from(run.length - 1).unwrap();
            buf.extend_from_slice(bytes_of(&len));
            buf.extend_from_slice(bytes_of(&run.data.material));
            buf.extend_from_slice(bytes_of(&run.data.flags));
        }

        buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_rle_rectangle_or_no_writes() {
        let mut raw = vec![255, 255, 255, 255, 2, 0, 0, 0, 0, 0, 1, 0, 0, 0, 7, 0, 0];
        let good = NoitaWorldUpdate::load(&raw).unwrap();
        assert_eq!(good.header.x, -1);
        assert_eq!(good.save(), raw);
        for size in 0..raw.len() {
            assert!(NoitaWorldUpdate::load(&raw[..size]).is_none());
        }
        raw.push(0);
        assert!(NoitaWorldUpdate::load(&raw).is_none());
        raw.pop();
        raw[12] = 1;
        assert!(NoitaWorldUpdate::load(&raw).is_none());
        raw[8] = 2;
        assert!(NoitaWorldUpdate::load(&raw).is_none());
        raw[8] = 1;
        assert!(NoitaWorldUpdate::load(&raw).is_some());
        raw[..4].copy_from_slice(&i32::MAX.to_le_bytes());
        assert!(NoitaWorldUpdate::load(&raw).is_none());
    }
}
