//! Turns a captured picture into what the page's video encoder takes.
//!
//! A packet is a 32 byte little endian header, then the picture as NV12:
//! number u64, time in microseconds u64, width u32, height u32, 8 spare bytes.

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};

pub const HEADER_SIZE: usize = 32;

const BYTES_PER_PIXEL: usize = 4;

/// A picture in BGRA, rows from the top without padding.
#[derive(Clone, Copy)]
pub struct Picture<'a> {
    pub width: usize,
    pub height: usize,
    pub pixels: &'a [u8],
}

/// The size to send: inside the limits, never larger than the source and
/// even, as the colour planes need.
pub fn fit(width: usize, height: usize, max_width: usize, max_height: usize) -> (usize, usize) {
    let scale = (max_width as f64 / width as f64)
        .min(max_height as f64 / height as f64)
        .min(1.0);
    let even = |size: usize| (((size as f64 * scale).round() as usize) & !1).max(2);

    (even(width), even(height))
}

#[derive(Default)]
pub struct Packer {
    resizer: Resizer,
    scaled: Vec<u8>,
}

impl Packer {
    pub fn pack(&mut self, picture: Picture, limits: (usize, usize), number: u64, time_us: u64) -> Vec<u8> {
        let (width, height) = fit(picture.width, picture.height, limits.0, limits.1);
        let is_same_size = (width, height) == (picture.width, picture.height);

        let pixels = if is_same_size {
            picture.pixels
        } else {
            self.scale(picture, width, height);

            &self.scaled
        };

        let mut packet = Vec::with_capacity(HEADER_SIZE + width * height * 3 / 2);

        packet.extend_from_slice(&number.to_le_bytes());
        packet.extend_from_slice(&time_us.to_le_bytes());
        packet.extend_from_slice(&(width as u32).to_le_bytes());
        packet.extend_from_slice(&(height as u32).to_le_bytes());
        packet.resize(HEADER_SIZE + width * height * 3 / 2, 0);
        to_nv12(pixels, width, height, &mut packet[HEADER_SIZE..]);

        packet
    }

    fn scale(&mut self, picture: Picture, width: usize, height: usize) {
        self.scaled.resize(width * height * BYTES_PER_PIXEL, 0);

        let used = picture.width * picture.height * BYTES_PER_PIXEL;
        let source = ImageRef::new(
            picture.width as u32,
            picture.height as u32,
            &picture.pixels[..used],
            PixelType::U8x4,
        );
        let target = Image::from_slice_u8(width as u32, height as u32, &mut self.scaled, PixelType::U8x4);

        // both only fail for a wrong size, which is worked out right above
        if let (Ok(source), Ok(mut target)) = (source, target) {
            let options = ResizeOptions::new()
                .resize_alg(ResizeAlg::Convolution(FilterType::Bilinear))
                // the fourth byte is padding, not transparency
                .use_alpha(false);
            let _ = self.resizer.resize(&source, &mut target, &options);
        }
    }
}

/// Takes a packet again under a new number, for a picture that did not change.
pub fn renumber(packet: &mut [u8], number: u64, time_us: u64) {
    packet[..8].copy_from_slice(&number.to_le_bytes());
    packet[8..16].copy_from_slice(&time_us.to_le_bytes());
}

/// BT.709, limited range. Width and height are even.
fn to_nv12(bgra: &[u8], width: usize, height: usize, out: &mut [u8]) {
    let stride = width * BYTES_PER_PIXEL;
    let (luma, chroma) = out.split_at_mut(width * height);

    for (row, line) in bgra
        .chunks_exact(stride)
        .take(height)
        .zip(luma.chunks_exact_mut(width))
    {
        for (pixel, y) in row.chunks_exact(BYTES_PER_PIXEL).zip(line) {
            let (b, g, r) = (pixel[0] as u32, pixel[1] as u32, pixel[2] as u32);

            *y = ((11_966 * r + 40_254 * g + 4_064 * b + (16 << 16) + 32_768) >> 16) as u8;
        }
    }

    let pairs = bgra.chunks_exact(stride * 2).take(height / 2);

    for (rows, line) in pairs.zip(chroma.chunks_exact_mut(width)) {
        let (top, bottom) = rows.split_at(stride);
        let blocks = top.chunks_exact(8).zip(bottom.chunks_exact(8));

        for ((a, c), uv) in blocks.zip(line.chunks_exact_mut(2)) {
            let sum = |at: usize| (a[at] as i32) + (a[at + 4] as i32) + (c[at] as i32) + (c[at + 4] as i32);
            let (b, g, r) = (sum(0), sum(1), sum(2));

            uv[0] = ((-6_596 * r - 22_189 * g + 28_784 * b + (128 << 18) + (1 << 17)) >> 18) as u8;
            uv[1] = ((28_784 * r - 26_145 * g - 2_639 * b + (128 << 18) + (1 << 17)) >> 18) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(bgr: [u8; 3], width: usize, height: usize) -> Vec<u8> {
        [bgr[0], bgr[1], bgr[2], 0].repeat(width * height)
    }

    fn yuv(bgr: [u8; 3]) -> [u8; 3] {
        let mut out = vec![0; 4 * 2 * 3 / 2];

        to_nv12(&solid(bgr, 4, 2), 4, 2, &mut out);

        [out[0], out[8], out[9]]
    }

    #[test]
    fn converts_the_reference_colours() {
        assert_eq!(yuv([0, 0, 0]), [16, 128, 128]);
        assert_eq!(yuv([255, 255, 255]), [235, 128, 128]);
        assert_eq!(yuv([0, 0, 255]), [63, 102, 240]);
        assert_eq!(yuv([0, 255, 0]), [173, 42, 26]);
        assert_eq!(yuv([255, 0, 0]), [32, 240, 118]);
    }

    #[test]
    fn fits_into_the_limits_without_enlarging() {
        assert_eq!(fit(2560, 1440, 1280, 720), (1280, 720));
        assert_eq!(fit(1080, 1920, 1280, 720), (404, 720));
        assert_eq!(fit(801, 601, 1920, 1080), (800, 600));
        assert_eq!(fit(1, 1, 1920, 1080), (2, 2));
    }

    #[test]
    fn a_packet_holds_the_header_and_the_scaled_picture() {
        let pixels = solid([255, 255, 255], 64, 32);
        let picture = Picture {
            width: 64,
            height: 32,
            pixels: &pixels,
        };
        let mut packet = Packer::default().pack(picture, (32, 32), 7, 99);

        assert_eq!(packet.len(), HEADER_SIZE + 32 * 16 * 3 / 2);
        assert_eq!(packet[0], 7);
        assert_eq!(packet[8], 99);
        assert_eq!(packet[16], 32);
        assert_eq!(packet[20], 16);
        assert!(packet[HEADER_SIZE..HEADER_SIZE + 32 * 16]
            .iter()
            .all(|y| *y == 235));

        renumber(&mut packet, 8, 100);
        assert_eq!((packet[0], packet[8]), (8, 100));
    }

    #[test]
    fn an_odd_size_does_not_shift_the_rows() {
        // the left half black, the right half white
        let row: Vec<u8> = (0..65).flat_map(|x| [if x < 32 { 0 } else { 255 }; 4]).collect();
        let pixels = row.repeat(33);
        let picture = Picture {
            width: 65,
            height: 33,
            pixels: &pixels,
        };
        let packet = Packer::default().pack(picture, (1920, 1080), 1, 0);
        let luma = &packet[HEADER_SIZE..HEADER_SIZE + 64 * 32];

        for line in luma.chunks_exact(64) {
            assert_eq!((line[4], line[60]), (16, 235));
        }
    }
}
