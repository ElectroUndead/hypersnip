//! The censor: pixelate, blur or a solid block over a rectangle of captured pixels, pure. It works on B G R A bytes, top row first, the
//! layout of a [`Frame`](crate::snip::frame::Frame). The overlay uses it on a copy of the rectangle for its preview and the export on
//! the picture itself, so what the user sees is what the file holds.
//!
//! Pixelate and blur only ever read pixels INSIDE the rectangle: a censor must not pull in what is outside it (and a rectangle at the
//! edge of the picture reads nothing that is not there).

use super::model::{CensorMode, Color};
use crate::rect::Rect;

/// Applies the censor to `r` (pixels of the buffer, cut to it). `strength` is the block size of the pixelate and the blur's radius, in
/// pixels; `color` is the solid block's.
pub fn apply(bgra: &mut [u8], width: u32, height: u32, r: Rect, mode: CensorMode, strength: f32, color: Color) {
    if bgra.len() != width as usize * height as usize * 4 {
        return;
    }
    let r = r.intersect(&Rect::new(0, 0, width as i32, height as i32));
    if r.is_empty() {
        return;
    }
    match mode {
        CensorMode::Solid => solid(bgra, width, r, color),
        CensorMode::Pixelate => pixelate(bgra, width, r, strength.round().max(2.0) as i32),
        CensorMode::Blur => blur(bgra, width, r, strength.round().max(1.0) as i32),
    }
}

fn solid(b: &mut [u8], w: u32, r: Rect, c: Color) {
    for y in r.top..r.bottom {
        for x in r.left..r.right {
            let i = (y as usize * w as usize + x as usize) * 4;
            b[i..i + 4].copy_from_slice(&[c.2, c.1, c.0, 255]);
        }
    }
}

/// Blocks of `block` pixels counted from the rectangle's own top-left, each the average of the pixels it holds.
fn pixelate(b: &mut [u8], w: u32, r: Rect, block: i32) {
    let mut by = r.top;
    while by < r.bottom {
        let ey = (by + block).min(r.bottom);
        let mut bx = r.left;
        while bx < r.right {
            let ex = (bx + block).min(r.right);
            let (mut sum, n) = ([0u32; 3], ((ex - bx) * (ey - by)) as u32);
            for y in by..ey {
                for x in bx..ex {
                    let i = (y as usize * w as usize + x as usize) * 4;
                    for (s, v) in sum.iter_mut().zip(&b[i..i + 3]) {
                        *s += u32::from(*v);
                    }
                }
            }
            let avg = [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8];
            for y in by..ey {
                for x in bx..ex {
                    let i = (y as usize * w as usize + x as usize) * 4;
                    b[i..i + 3].copy_from_slice(&avg);
                    b[i + 3] = 255;
                }
            }
            bx = ex;
        }
        by = ey;
    }
}

/// Three box blurs of radius `radius` along each axis (close to a gaussian), clamped to the rectangle.
fn blur(b: &mut [u8], w: u32, r: Rect, radius: i32) {
    let (rw, rh) = (r.width() as usize, r.height() as usize);
    // the rectangle as three planes of floats-free integers: copy out, blur, copy back
    let mut buf = vec![0u8; rw * rh * 3];
    for y in 0..rh {
        for x in 0..rw {
            let i = ((r.top as usize + y) * w as usize + r.left as usize + x) * 4;
            buf[(y * rw + x) * 3..(y * rw + x) * 3 + 3].copy_from_slice(&b[i..i + 3]);
        }
    }
    let mut tmp = vec![0u8; buf.len()];
    for _ in 0..3 {
        box_pass(&buf, &mut tmp, rw, rh, radius, true);
        box_pass(&tmp, &mut buf, rw, rh, radius, false);
    }
    for y in 0..rh {
        for x in 0..rw {
            let i = ((r.top as usize + y) * w as usize + r.left as usize + x) * 4;
            b[i..i + 3].copy_from_slice(&buf[(y * rw + x) * 3..(y * rw + x) * 3 + 3]);
            b[i + 3] = 255;
        }
    }
}

/// One box pass along the rows (`horizontal`) or the columns, with the edge pixels repeated beyond the rectangle.
fn box_pass(src: &[u8], dst: &mut [u8], w: usize, h: usize, radius: i32, horizontal: bool) {
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let at = |line: usize, k: usize| if horizontal { (line * w + k) * 3 } else { (k * w + line) * 3 };
    let window = (2 * radius + 1) as u32;
    for line in 0..lines {
        for c in 0..3 {
            let get = |k: i32| u32::from(src[at(line, k.clamp(0, len as i32 - 1) as usize) + c]);
            let mut sum: u32 = (-radius..=radius).map(&get).sum();
            for k in 0..len as i32 {
                dst[at(line, k as usize) + c] = ((sum + window / 2) / window) as u8;
                sum = sum + get(k + radius + 1) - get(k - radius);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A w x h buffer where the pixel at (x, y) is (x*10, y*10, 7, 255) in B G R A order.
    fn grid(w: u32, h: u32) -> Vec<u8> {
        let mut v = Vec::new();
        for y in 0..h {
            for x in 0..w {
                v.extend_from_slice(&[(x * 10) as u8, (y * 10) as u8, 7, 255]);
            }
        }
        v
    }

    fn px(b: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
        let i = (y * w + x) as usize * 4;
        [b[i], b[i + 1], b[i + 2], b[i + 3]]
    }

    #[test]
    fn pixelate_makes_blocks_of_the_average_and_leaves_the_outside_alone() {
        let mut b = grid(12, 12);
        let before = b.clone();
        apply(&mut b, 12, 12, Rect::new(2, 2, 10, 10), CensorMode::Pixelate, 4.0, Color(0, 0, 0));
        // the block at (2..6, 2..6): the average of x*10 for x in 2..6 is 35, of y*10 is 35
        for (x, y) in [(2, 2), (5, 5), (3, 4)] {
            assert_eq!(px(&b, 12, x, y), [35, 35, 7, 255]);
        }
        assert_eq!(px(&b, 12, 6, 2)[0], 75, "the next block");
        for (x, y) in [(0, 0), (1, 5), (10, 10), (11, 3), (5, 11)] {
            assert_eq!(px(&b, 12, x, y), px(&before, 12, x, y), "({x},{y}) is outside");
        }
    }

    #[test]
    fn a_solid_block_is_the_colour_and_opaque() {
        let mut b = grid(8, 8);
        apply(&mut b, 8, 8, Rect::new(1, 1, 4, 4), CensorMode::Solid, 9.0, Color(10, 20, 30));
        assert_eq!(px(&b, 8, 2, 2), [30, 20, 10, 255]);
        assert_eq!(px(&b, 8, 4, 4), px(&grid(8, 8), 8, 4, 4));
    }

    #[test]
    fn blur_averages_neighbours_and_keeps_a_flat_area_flat() {
        let mut flat = vec![0u8; 16 * 16 * 4];
        for p in flat.chunks_exact_mut(4) {
            p.copy_from_slice(&[90, 120, 200, 255]);
        }
        let want = flat.clone();
        apply(&mut flat, 16, 16, Rect::new(0, 0, 16, 16), CensorMode::Blur, 3.0, Color(0, 0, 0));
        assert_eq!(flat, want, "a flat colour stays itself, edge included");
        // a black and white split gets a grey middle, and the pixel far from the edge keeps its colour
        let mut b = vec![0u8; 20 * 4 * 4];
        for y in 0..4 {
            for x in 10..20 {
                b[(y * 20 + x) * 4..(y * 20 + x) * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
            for x in 0..10 {
                b[(y * 20 + x) * 4 + 3] = 255;
            }
        }
        apply(&mut b, 20, 4, Rect::new(0, 0, 20, 4), CensorMode::Blur, 3.0, Color(0, 0, 0));
        let mid = px(&b, 20, 9, 1)[0];
        assert!(mid > 20 && mid < 235, "the edge is grey: {mid}");
        assert_eq!(px(&b, 20, 0, 1)[0], 0);
        assert_eq!(px(&b, 20, 19, 1)[0], 255);
    }

    #[test]
    fn a_rectangle_beyond_the_picture_is_cut_and_a_wrong_buffer_is_left_alone() {
        let mut b = grid(6, 6);
        apply(&mut b, 6, 6, Rect::new(4, 4, 40, 40), CensorMode::Solid, 1.0, Color(1, 2, 3));
        assert_eq!(px(&b, 6, 5, 5), [3, 2, 1, 255]);
        let mut short = vec![9u8; 10];
        apply(&mut short, 6, 6, Rect::new(0, 0, 6, 6), CensorMode::Solid, 1.0, Color(1, 2, 3));
        assert_eq!(short, vec![9u8; 10]);
        apply(&mut b, 6, 6, Rect::new(50, 50, 60, 60), CensorMode::Blur, 2.0, Color(0, 0, 0));
    }
}
