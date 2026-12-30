//! Màu RGB8, HSV->RGB số nguyên, và 12 palette gradient.
//! Palette lấy mẫu bằng nội suy giữa các điểm dừng (color stops) — không cần LUT 256x12.

use crate::math::{lerp_u8, scale_u8};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb { r: 0, g: 0, b: 0 };
    pub const WHITE: Rgb = Rgb { r: 255, g: 255, b: 255 };

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Rgb { r, g, b }
    }

    /// Cộng màu bão hòa (additive blending) — dùng cho hạt, gợn sóng, pháo hoa.
    #[inline]
    pub fn add_sat(self, o: Rgb) -> Rgb {
        Rgb {
            r: self.r.saturating_add(o.r),
            g: self.g.saturating_add(o.g),
            b: self.b.saturating_add(o.b),
        }
    }

    /// Co độ sáng theo hệ số 0..=255.
    #[inline]
    pub fn scale(self, s: u8) -> Rgb {
        Rgb {
            r: scale_u8(self.r, s),
            g: scale_u8(self.g, s),
            b: scale_u8(self.b, s),
        }
    }

    /// Mờ dần về đen: giữ lại `keep`/256 phần sáng (decay cho vệt sáng).
    #[inline]
    pub fn fade(self, keep: u8) -> Rgb {
        self.scale(keep)
    }

    #[inline]
    pub fn lerp(self, o: Rgb, t: u8) -> Rgb {
        Rgb {
            r: lerp_u8(self.r, o.r, t),
            g: lerp_u8(self.g, o.g, t),
            b: lerp_u8(self.b, o.b, t),
        }
    }

    pub fn is_black(self) -> bool {
        self.r == 0 && self.g == 0 && self.b == 0
    }

    /// Tổng 3 kênh (0..=765) — dùng ước lượng dòng điện.
    #[inline]
    pub fn sum(self) -> u32 {
        self.r as u32 + self.g as u32 + self.b as u32
    }
}

/// HSV (h,s,v đều 0..=255) -> RGB, thuần số nguyên.
pub fn hsv2rgb(h: u8, s: u8, v: u8) -> Rgb {
    if s == 0 {
        return Rgb::new(v, v, v);
    }
    let region = (h as u16 * 6) >> 8; // 0..=5
    let frac = ((h as u16 * 6) & 0xFF) as u8;
    let p = scale_u8(v, 255 - s);
    let q = scale_u8(v, 255 - scale_u8(s, frac));
    let t = scale_u8(v, 255 - scale_u8(s, 255 - frac));
    match region {
        0 => Rgb::new(v, t, p),
        1 => Rgb::new(q, v, p),
        2 => Rgb::new(p, v, t),
        3 => Rgb::new(p, q, v),
        4 => Rgb::new(t, p, v),
        _ => Rgb::new(v, p, q),
    }
}

/// Một palette = 4 điểm dừng màu tại vị trí 0, 85, 170, 255.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub name: &'static str,
    pub stops: [Rgb; 4],
}

impl Palette {
    /// Lấy màu tại vị trí 0..=255 dọc gradient.
    #[inline]
    pub fn sample(&self, pos: u8) -> Rgb {
        if pos == 255 {
            return self.stops[3];
        }
        let seg = (pos as u16 * 3) >> 8; // 0..=2
        let frac = ((pos as u16 * 3) & 0xFF) as u8;
        self.stops[seg as usize].lerp(self.stops[seg as usize + 1], frac)
    }
}

const fn pal(name: &'static str, a: (u8, u8, u8), b: (u8, u8, u8), c: (u8, u8, u8), d: (u8, u8, u8)) -> Palette {
    Palette {
        name,
        stops: [
            Rgb::new(a.0, a.1, a.2),
            Rgb::new(b.0, b.1, b.2),
            Rgb::new(c.0, c.1, c.2),
            Rgb::new(d.0, d.1, d.2),
        ],
    }
}

pub const PALETTE_COUNT: usize = 12;

/// 12 palette hiện đại: neon, hoàng hôn, đại dương, lửa, kẹo, cyberpunk...
pub static PALETTES: [Palette; PALETTE_COUNT] = [
    pal("Neon Party", (10, 0, 60), (160, 0, 255), (0, 220, 255), (0, 255, 140)),
    pal("Hoang Hon", (20, 0, 40), (180, 20, 90), (255, 110, 40), (255, 220, 120)),
    pal("Dai Duong", (0, 10, 60), (0, 90, 200), (0, 200, 220), (180, 255, 240)),
    pal("Lua", (0, 0, 0), (160, 10, 0), (255, 110, 0), (255, 240, 180)),
    pal("Keo Ngot", (255, 80, 180), (255, 160, 220), (140, 220, 255), (255, 255, 200)),
    pal("Cyberpunk", (5, 0, 30), (255, 0, 128), (120, 0, 255), (0, 255, 255)),
    pal("Rung Xanh", (0, 30, 10), (0, 140, 60), (120, 255, 90), (255, 255, 170)),
    pal("Bang Gia", (0, 20, 80), (60, 140, 255), (170, 230, 255), (255, 255, 255)),
    pal("Vang Kim", (30, 10, 0), (160, 90, 0), (255, 190, 40), (255, 250, 210)),
    pal("Cau Vong", (255, 0, 60), (255, 200, 0), (0, 230, 90), (0, 120, 255)),
    pal("Tim Mong", (15, 0, 50), (90, 30, 180), (220, 90, 255), (255, 200, 255)),
    pal("Matrix", (0, 10, 0), (0, 90, 20), (0, 220, 70), (200, 255, 210)),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_cac_mau_co_ban() {
        assert_eq!(hsv2rgb(0, 255, 255), Rgb::new(255, 0, 0));
        let green = hsv2rgb(85, 255, 255);
        assert!(green.g > 240 && green.r < 20 && green.b < 20);
        let blue = hsv2rgb(170, 255, 255);
        assert!(blue.b > 240 && blue.r < 20);
        assert_eq!(hsv2rgb(123, 0, 200), Rgb::new(200, 200, 200));
        assert_eq!(hsv2rgb(0, 255, 0), Rgb::BLACK);
    }

    #[test]
    fn palette_sample_dau_cuoi() {
        for p in PALETTES.iter() {
            assert_eq!(p.sample(0), p.stops[0]);
            // pos=255 gần như điểm dừng cuối
            let end = p.sample(255);
            assert!((end.r as i32 - p.stops[3].r as i32).abs() <= 2);
        }
        assert_eq!(PALETTES.len(), 12);
    }

    #[test]
    fn scale_va_add_sat() {
        assert_eq!(Rgb::WHITE.scale(255), Rgb::WHITE);
        assert_eq!(Rgb::WHITE.scale(0), Rgb::BLACK);
        assert_eq!(Rgb::new(200, 10, 0).add_sat(Rgb::new(100, 10, 0)), Rgb::new(255, 20, 0));
    }
}
