//! Ищет прямоугольные области прямо по снимку экрана: панели, карточки,
//! картинки, окна внутри RDP-сессии — всё, у чего есть видимые прямые границы.
//! Система про такие области ничего не знает, поэтому смотрим только на пиксели.
//!
//! Граница — место, где соседние пиксели заметно различаются. Для каждой строки и
//! каждого столбца храним нарастающий счёт таких мест, и долю границы на любом
//! отрезке получаем за одно вычитание.

const DIFF: i32 = 10; // насколько должны различаться соседние пиксели (сумма по R, G, B)
const LOCAL: f32 = 0.9; // доля границы возле курсора, чтобы линия стала кандидатом
const SIDE: f32 = 0.8; // доля границы вдоль всей стороны прямоугольника
const GROW: usize = 108; // следующая область в цепочке крупнее предыдущей хотя бы на 8 %
const MAX_CHAIN: usize = 6; // дальше идут окно и экран
const MAX_LINES: usize = 8; // сколько линий берём в каждую сторону от курсора

pub struct Regions {
    w: usize,
    h: usize,
    hs: Vec<u16>, // по строкам: сколько границ «сверху от пикселя» левее x
    vs: Vec<u16>, // по столбцам: сколько границ «слева от пикселя» выше y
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

    /// Доля границы в строке y на отрезке [x0, x1). Края снимка — сплошная граница.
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

    /// Сторона прямоугольника: граница идёт почти по всей длине и доходит до обоих
    /// концов (иначе это чужая линия, которая просто длиннее или короче стороны).
    fn side(&self, cov: impl Fn(usize, usize, usize) -> f32, pos: usize, a: usize, b: usize, reach: usize) -> bool {
        let end = reach.min((b - a) / 3).max(1);
        cov(pos, a, b) >= SIDE && cov(pos, a, a + end) >= 0.5 && cov(pos, b - end, b) >= 0.5
    }

    /// Линии-кандидаты в одну сторону от курсора. `cov(pos, a, b)` — доля границы
    /// на линии pos между a и b; `at` — координата курсора вдоль линии, `len` — её длина.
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
            // курсор может стоять у самого угла области, поэтому смотрим и влево, и вправо
            let hit = cov(pos, lo, at) >= LOCAL || cov(pos, at, hi) >= LOCAL || cov(pos, mid.0, mid.1) >= LOCAL;
            // рамка в пару пикселей даёт несколько линий подряд — берём ближнюю к курсору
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

    /// Области вокруг точки (в пикселях снимка), от мелкой к крупной: [x0, y0, x1, y1].
    /// `scale` — пикселей на экранную точку.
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
        // Из всех сочетаний линий оставляем цепочку вложенных: каждая следующая область
        // содержит предыдущую и заметно крупнее её — по ней ходит колёсико.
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
        fill(&mut img, [60, 50, 340, 250], 120); // рамка
        fill(&mut img, [62, 52, 338, 248], 240); // содержимое
        assert_eq!(Regions::new(&img).around(200.0, 150.0, 1.0), vec![[62, 52, 338, 248]]);
    }

    #[test]
    fn region_may_touch_the_edge_of_the_shot() {
        let mut img = image::RgbaImage::from_pixel(400, 300, image::Rgba([255, 255, 255, 255]));
        fill(&mut img, [0, 100, 120, 300], 200); // панель в левом нижнем углу
        assert_eq!(Regions::new(&img).around(50.0, 200.0, 1.0), vec![[0, 100, 120, 300]]);
    }

    #[test]
    fn plain_background_has_no_regions() {
        let img = image::RgbaImage::from_pixel(200, 200, image::Rgba([40, 40, 40, 255]));
        assert!(Regions::new(&img).around(100.0, 100.0, 1.0).is_empty());
    }
}
