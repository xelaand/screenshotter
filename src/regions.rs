//! Finds rectangular regions right in the screen shot: panels, cards,
//! images, windows inside an RDP session — anything that has visible straight edges.
//! The system knows nothing about such regions, so we look only at the pixels.
//!
//! An edge is a place where neighboring pixels differ noticeably. For every row and
//! every column we keep a running count of such places, and get the edge share on any
//! segment with a single subtraction.

const DIFF: i32 = 10; // how much neighboring pixels must differ (sum over R, G, B)
const LOCAL: f32 = 0.9; // edge share near the cursor for a line to become a candidate
const SIDE: f32 = 0.8; // edge share along the whole side of the rectangle
const GROW: usize = 108; // the next region in the chain is at least 8 % larger than the previous one
const MAX_CHAIN: usize = 6; // after that come the window and the screen
const MAX_LINES: usize = 8; // how many lines we take in each direction from the cursor

pub struct Regions {
    w: usize,
    h: usize,
    hs: Vec<u16>, // per row: how many "above the pixel" edges there are to the left of x
    vs: Vec<u16>, // per column: how many "left of the pixel" edges there are above y
}

impl Regions {
    pub fn new(img: &image::RgbaImage) -> Self {
        let (w, h) = (img.width() as usize, img.height() as usize);
        let px = img.as_raw();
        let diff = |a: usize, b: usize| {
            (px[a] as i32 - px[b] as i32).abs()
                + (px[a + 1] as i32 - px[b + 1] as i32).abs()
                + (px[a + 2] as i32 - px[b + 2] as i32).abs()
                >= DIFF
        };
        let mut hs = vec![0u16; (w + 1) * h];
        let mut vs = vec![0u16; (h + 1) * w];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                let eh = y > 0 && diff(i, i - w * 4);
                let ev = x > 0 && diff(i, i - 4);
                hs[y * (w + 1) + x + 1] = hs[y * (w + 1) + x] + eh as u16;
                vs[x * (h + 1) + y + 1] = vs[x * (h + 1) + y] + ev as u16;
            }
        }
        Self { w, h, hs, vs }
    }

    /// Edge share in row y on the segment [x0, x1). The shot's borders are a solid edge.
    fn hcov(&self, y: usize, x0: usize, x1: usize) -> f32 {
        if y == 0 || y >= self.h {
            return 1.0;
        }
        if x1 <= x0 {
            return 0.0;
        }
        let row = y * (self.w + 1);
        (self.hs[row + x1] - self.hs[row + x0]) as f32 / (x1 - x0) as f32
    }

    fn vcov(&self, x: usize, y0: usize, y1: usize) -> f32 {
        if x == 0 || x >= self.w {
            return 1.0;
        }
        if y1 <= y0 {
            return 0.0;
        }
        let col = x * (self.h + 1);
        (self.vs[col + y1] - self.vs[col + y0]) as f32 / (y1 - y0) as f32
    }

    /// A side of a rectangle: the edge runs along almost the whole length and reaches both
    /// ends (otherwise it is an unrelated line that is just longer or shorter than the side).
    fn side(&self, cov: impl Fn(usize, usize, usize) -> f32, pos: usize, a: usize, b: usize, reach: usize) -> bool {
        let end = reach.min((b - a) / 3).max(1);
        cov(pos, a, b) >= SIDE && cov(pos, a, a + end) >= 0.5 && cov(pos, b - end, b) >= 0.5
    }

    /// Candidate lines in one direction from the cursor. `cov(pos, a, b)` — the edge share
    /// on line pos between a and b; `at` — the cursor coordinate along the line, `len` — its length.
    fn lines(
        &self,
        positions: impl Iterator<Item = usize>,
        cov: impl Fn(usize, usize, usize) -> f32,
        at: usize,
        len: usize,
        reach: usize,
        edge: usize,
    ) -> Vec<usize> {
        let (lo, hi) = (at.saturating_sub(reach), (at + reach).min(len));
        let mid = (at.saturating_sub(reach / 2), (at + reach / 2).min(len));
        let mut out = Vec::new();
        let mut prev_hit = false;
        for pos in positions {
            // the cursor may sit right at a corner of the region, so we look both left and right
            let hit = cov(pos, lo, at) >= LOCAL || cov(pos, at, hi) >= LOCAL || cov(pos, mid.0, mid.1) >= LOCAL;
            // a frame a couple of pixels thick gives several lines in a row — take the one nearest the cursor
            if hit && !prev_hit {
                out.push(pos);
                if out.len() >= MAX_LINES {
                    break;
                }
            }
            prev_hit = hit;
        }
        if out.last() != Some(&edge) {
            out.push(edge);
        }
        out
    }

    /// Regions around a point (in shot pixels), from small to large: [x0, y0, x1, y1].
    /// `scale` — pixels per screen point.
    pub fn around(&self, x: f32, y: f32, scale: f32) -> Vec<[usize; 4]> {
        let (x, y) = ((x.max(0.0) as usize).min(self.w - 1), (y.max(0.0) as usize).min(self.h - 1));
        let reach = (24.0 * scale) as usize;
        let min_side = (16.0 * scale) as usize;
        let hc = |p, a, b| self.hcov(p, a, b);
        let vc = |p, a, b| self.vcov(p, a, b);
        let tops = self.lines((1..=y).rev(), hc, x, self.w, reach, 0);
        let bottoms = self.lines(y + 1..self.h, hc, x, self.w, reach, self.h);
        let lefts = self.lines((1..=x).rev(), vc, y, self.h, reach, 0);
        let rights = self.lines(x + 1..self.w, vc, y, self.h, reach, self.w);

        let mut found = Vec::new();
        for &t in &tops {
            for &b in &bottoms {
                if b - t < min_side {
                    continue;
                }
                for &l in &lefts {
                    if !self.side(vc, l, t, b, reach) {
                        continue;
                    }
                    for &r in &rights {
                        if r - l >= min_side
                            && self.side(vc, r, t, b, reach)
                            && self.side(hc, t, l, r, reach)
                            && self.side(hc, b, l, r, reach)
                            && !(l == 0 && t == 0 && r == self.w && b == self.h)
                        {
                            found.push([l, t, r, b]);
                        }
                    }
                }
            }
        }
        found.sort_by_key(|r| (r[2] - r[0]) * (r[3] - r[1]));
        // Of all line combinations we keep a chain of nested ones: each next region
        // contains the previous one and is noticeably larger — the wheel walks along it.
        let area = |r: &[usize; 4]| (r[2] - r[0]) * (r[3] - r[1]);
        let mut out: Vec<[usize; 4]> = Vec::new();
        for r in found {
            let fits = out.last().is_none_or(|o| {
                r[0] <= o[0] && r[1] <= o[1] && r[2] >= o[2] && r[3] >= o[3] && area(&r) * 100 >= area(o) * GROW
            });
            if fits {
                out.push(r);
                if out.len() >= MAX_CHAIN {
                    break;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_panel_and_a_card_inside_it() {
        let mut img = image::RgbaImage::from_pixel(400, 300, image::Rgba([255, 255, 255, 255]));
        for (r, c) in [([50u32, 40, 350, 260], 230u8), ([100, 80, 250, 200], 180)] {
            for y in r[1]..r[3] {
                for x in r[0]..r[2] {
                    img.put_pixel(x, y, image::Rgba([c, c, c, 255]));
                }
            }
        }
        let got = Regions::new(&img).around(150.0, 120.0, 1.0);
        assert_eq!(got, vec![[100, 80, 250, 200], [50, 40, 350, 260]]);
    }

    fn fill(img: &mut image::RgbaImage, r: [u32; 4], c: u8) {
        for y in r[1]..r[3] {
            for x in r[0]..r[2] {
                img.put_pixel(x, y, image::Rgba([c, c, c, 255]));
            }
        }
    }

    #[test]
    fn two_pixel_frame_gives_one_region() {
        let mut img = image::RgbaImage::from_pixel(400, 300, image::Rgba([255, 255, 255, 255]));
        fill(&mut img, [60, 50, 340, 250], 120); // frame
        fill(&mut img, [62, 52, 338, 248], 240); // content
        assert_eq!(Regions::new(&img).around(200.0, 150.0, 1.0), vec![[62, 52, 338, 248]]);
    }

    #[test]
    fn region_may_touch_the_edge_of_the_shot() {
        let mut img = image::RgbaImage::from_pixel(400, 300, image::Rgba([255, 255, 255, 255]));
        fill(&mut img, [0, 100, 120, 300], 200); // a panel in the bottom-left corner
        assert_eq!(Regions::new(&img).around(50.0, 200.0, 1.0), vec![[0, 100, 120, 300]]);
    }

    #[test]
    fn plain_background_has_no_regions() {
        let img = image::RgbaImage::from_pixel(200, 200, image::Rgba([40, 40, 40, 255]));
        assert!(Regions::new(&img).around(100.0, 100.0, 1.0).is_empty());
    }
}
