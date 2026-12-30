//! Lớp hiệu ứng kiểu FastLED viết lại bằng Rust số nguyên (`no_std`).
//!
//! Lấy cảm hứng từ các thuật toán kinh điển của thư viện FastLED
//! (Daniel Garcia, Mark Kriegsman và cộng đồng): palette gradient
//! 16 màu lấy mẫu có pha trộn, `ColorFromPalette`, `fadeToBlackBy`,
//! `beatsin8`, value noise 1D kiểu `inoise8`, palette Lava / Cloud /
//! Ocean / Forest / Heat. Đây là bản viết lại độc lập cho
//! ESP32-C3 (RISC-V, không FPU): toàn bộ số nguyên, không
//! heap, không float trong vòng lặp pixel. Không chép code C++ gốc.
//!
//! Tham khảo ý tưởng: <https://github.com/FastLED/FastLED> (MIT).

use crate::color::Rgb;
use crate::math::{hash2, lerp_u8, scale_u8, sin_q15, sin_u8};

/// Palette gradient 16 màu — tương đương `CRGBPalette16` của FastLED.
/// Lấy mẫu bằng chỉ số 0..=255, pha trộn tuyến tính giữa hai màu kề
/// nhau và quấn vòng ở cuối palette (LINEARBLEND) nên cuộn palette
/// không bị giật ở điểm nối.
#[derive(Clone, Copy, Debug)]
pub struct Palette16 {
    pub name: &'static str,
    pub entries: [Rgb; 16],
}

impl Palette16 {
    /// Lấy màu tại `index` (0..=255) rồi co độ sáng theo `brightness`.
    #[inline]
    pub fn color(&self, index: u8, brightness: u8) -> Rgb {
        let hi = (index >> 4) as usize; // màu thứ 0..=15
        let lo = (index & 0x0F) << 4; // phần lẻ 0..=240 cho pha trộn
        let a = self.entries[hi];
        if lo == 0 {
            return a.scale(brightness);
        }
        let b = self.entries[(hi + 1) & 0x0F];
        blend_rgb(a, b, lo).scale(brightness)
    }
}

/// Pha trộn hai màu: `t = 0` ra `a`, `t = 255` gần như `b`
/// (tương đương `blend()` của FastLED).
#[inline]
pub fn blend_rgb(a: Rgb, b: Rgb, t: u8) -> Rgb {
    a.lerp(b, t)
}

/// Làm mờ toàn bộ khung hình về đen một lượng `amount` (0..=255)
/// — tương đương `fadeToBlackBy()`. Dùng tạo vệt sáng cho
/// Confetti/Juggle/sao băng.
#[inline]
pub fn fade_to_black_by(pixels: &mut [Rgb], amount: u8) {
    let keep = 255 - amount;
    for px in pixels.iter_mut() {
        *px = px.scale(keep);
    }
}

/// `sin8` của FastLED: sin(góc 0..=255) trả về 0..=255.
#[inline]
pub fn sin8(angle: u8) -> u8 {
    sin_u8(angle)
}

/// `beatsin8`: dao động sin theo `phase` (0..=255 = một chu kỳ)
/// trong khoảng `low..=high`. Pha do engine lái bằng năng lượng
/// nhạc (không phải đồng hồ cứng) nên nhạc yên thì dao động chậm lại.
#[inline]
pub fn beatsin8(phase: u8, low: u8, high: u8) -> u8 {
    if high <= low {
        return low;
    }
    low + scale_u8(sin8(phase), high - low)
}

/// Vị trí dao động sin dọc dây: trả về vị trí Q8 (LED << 8) trong
/// khoảng `0..=(width-1) << 8`, mịn dưới mức 1 LED cho Juggle/dot.
#[inline]
pub fn beatsin_pos_q8(phase: u8, width: usize) -> i32 {
    if width <= 1 {
        return 0;
    }
    // sin Q15 -32767..=32767 -> 0..=65534
    let s = (sin_q15(phase) + 32767) as u32;
    (s * ((width - 1) as u32) / 256) as i32 // (s/65536)*(width-1) dạng Q8
}

/// Value noise 1D số nguyên kiểu `inoise8` của FastLED.
/// `x` là tọa độ Q8.8 (256 = một ô lưới). Trả về 0..=255, liên tục
/// và mịn (smoothstep) nên cuộn theo thời gian không giật.
pub fn inoise8_1d(x: u32) -> u8 {
    let xi = (x >> 8) as i32;
    let xf = (x & 0xFF) as u8;
    let sx = smoothstep8(xf);
    let a = hash2(xi, 0x51, 0x1EAF);
    let b = hash2(xi + 1, 0x51, 0x1EAF);
    lerp_u8(a, b, sx)
}

/// Noise 1D hai octave (fbm): lớp chính + lớp chi tiết tần số gấp
/// đôi, biên độ một nửa. Mịn và "hữu cơ" hơn noise một lớp, hợp
/// cho Lava/Ocean/Forest cuộn chậm.
pub fn inoise8_fbm(x: u32) -> u8 {
    let a = inoise8_1d(x) as u16;
    let b = inoise8_1d(x.wrapping_mul(2).wrapping_add(0x8000)) as u16;
    ((a * 2 + b) / 3) as u8
}

#[inline]
fn smoothstep8(t: u8) -> u8 {
    let t = t as u32;
    ((t * t * (765 - 2 * t)) >> 16).min(255) as u8
}

/// Dựng palette 16 màu từ các điểm dừng gradient tại vị trí 0..=255
/// (tương đương `DEFINE_GRADIENT_PALETTE` của FastLED), tính sẵn lúc
/// biên dịch nên không tốn RAM/flash chạy.
const fn gradient16(name: &'static str, stops: &[(u8, (u8, u8, u8))]) -> Palette16 {
    let mut entries = [Rgb::BLACK; 16];
    let mut i = 0usize;
    while i < 16 {
        let pos = (i * 17) as u16; // 0, 17, ..., 255
        // Tìm đoạn chứa pos
        let mut s = 0usize;
        while s + 1 < stops.len() && (stops[s + 1].0 as u16) < pos {
            s += 1;
        }
        let (p0, c0) = stops[s];
        let (p1, c1) = if s + 1 < stops.len() { stops[s + 1] } else { stops[s] };
        entries[i] = if p1 <= p0 || pos <= p0 as u16 {
            Rgb::new(c0.0, c0.1, c0.2)
        } else if pos >= p1 as u16 {
            Rgb::new(c1.0, c1.1, c1.2)
        } else {
            let t = ((pos - p0 as u16) * 255 / (p1 - p0) as u16) as u8;
            Rgb::new(
                lerp_const(c0.0, c1.0, t),
                lerp_const(c0.1, c1.1, t),
                lerp_const(c0.2, c1.2, t),
            )
        };
        i += 1;
    }
    Palette16 { name, entries }
}

const fn lerp_const(a: u8, b: u8, t: u8) -> u8 {
    let a = a as i32;
    let b = b as i32;
    let v = a + ((b - a) * t as i32 >> 8);
    if v < 0 {
        0
    } else if v > 255 {
        255
    } else {
        v as u8
    }
}

/// Cầu vồng đầy đủ, quấn vòng mượt (đỏ ở hai đầu).
pub static PAL_RAINBOW: Palette16 = gradient16(
    "Rainbow",
    &[
        (0, (255, 0, 0)),
        (36, (255, 128, 0)),
        (73, (255, 255, 0)),
        (109, (0, 255, 0)),
        (146, (0, 255, 255)),
        (182, (0, 0, 255)),
        (219, (255, 0, 255)),
        (255, (255, 0, 0)),
    ],
);

/// PartyColors: tím/hồng/cam/vàng/xanh neon tiệc tùng.
pub static PAL_PARTY: Palette16 = gradient16(
    "Party",
    &[
        (0, (64, 0, 128)),
        (51, (255, 0, 128)),
        (102, (255, 96, 0)),
        (153, (255, 220, 0)),
        (204, (0, 255, 160)),
        (255, (64, 0, 255)),
    ],
);

/// LavaColors: đen -> đỏ sẫm -> cam -> vàng trắng, cho noise dung nham.
pub static PAL_LAVA: Palette16 = gradient16(
    "Lava",
    &[
        (0, (0, 0, 0)),
        (64, (96, 0, 0)),
        (128, (200, 24, 0)),
        (192, (255, 110, 0)),
        (255, (255, 230, 160)),
    ],
);

/// CloudColors: xanh xám -> xanh trời -> trắng mây.
pub static PAL_CLOUD: Palette16 = gradient16(
    "Cloud",
    &[
        (0, (16, 32, 96)),
        (64, (48, 96, 192)),
        (128, (120, 180, 255)),
        (192, (220, 240, 255)),
        (255, (255, 255, 255)),
    ],
);

/// OceanColors: xanh sâu -> xanh biển -> ngọc -> bọt trắng.
pub static PAL_OCEAN: Palette16 = gradient16(
    "Ocean",
    &[
        (0, (0, 8, 64)),
        (64, (0, 48, 160)),
        (128, (0, 128, 200)),
        (192, (0, 220, 220)),
        (255, (200, 255, 245)),
    ],
);

/// ForestColors: xanh rừng đậm -> lá non -> vàng nắng, điểm nâu đất.
pub static PAL_FOREST: Palette16 = gradient16(
    "Forest",
    &[
        (0, (0, 32, 8)),
        (51, (0, 96, 24)),
        (102, (32, 160, 48)),
        (153, (128, 220, 64)),
        (204, (240, 240, 140)),
        (255, (96, 64, 24)),
    ],
);

/// HeatColors cho Fire2012: đen -> đỏ -> cam -> vàng -> trắng.
pub static PAL_HEAT: Palette16 = gradient16(
    "Heat",
    &[
        (0, (0, 0, 0)),
        (85, (180, 8, 0)),
        (160, (255, 90, 0)),
        (215, (255, 190, 40)),
        (255, (255, 255, 230)),
    ],
);

/// Palette sóng biển Pacifica: navy sâu -> ngọc bích -> bọt biển.
pub static PAL_PACIFICA: Palette16 = gradient16(
    "Pacifica",
    &[
        (0, (0, 10, 48)),
        (64, (0, 48, 110)),
        (128, (0, 120, 160)),
        (192, (40, 200, 190)),
        (255, (210, 255, 240)),
    ],
);

/// Palette hoàng hôn mềm cho Twinkle/Pride biến thể ấm.
pub static PAL_SUNSET: Palette16 = gradient16(
    "Sunset",
    &[
        (0, (24, 0, 48)),
        (64, (128, 16, 96)),
        (128, (230, 60, 60)),
        (192, (255, 140, 40)),
        (255, (255, 225, 150)),
    ],
);

/// Tất cả palette FastLED-style có sẵn.
pub static FASTLED_PALETTES: [&Palette16; 9] = [
    &PAL_RAINBOW,
    &PAL_PARTY,
    &PAL_LAVA,
    &PAL_CLOUD,
    &PAL_OCEAN,
    &PAL_FOREST,
    &PAL_HEAT,
    &PAL_PACIFICA,
    &PAL_SUNSET,
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette16_pha_tron_lien_tuc_va_quan_vong() {
        for pal in FASTLED_PALETTES.iter() {
            // Đầu palette = màu đầu tiên
            assert_eq!(pal.color(0, 255), pal.entries[0], "{}", pal.name);
            // Chỉ số kề nhau không nhảy gắt (pha trộn mượt)
            let mut prev = pal.color(0, 255);
            for i in 1..=255u8 {
                let c = pal.color(i, 255);
                let d = (c.r as i32 - prev.r as i32).abs()
                    + (c.g as i32 - prev.g as i32).abs()
                    + (c.b as i32 - prev.b as i32).abs();
                assert!(d <= 64, "{} nhay mau tai {i}: {d}", pal.name);
                prev = c;
            }
            // Cuối palette pha về màu đầu (quấn vòng): gần entries[0]
            // hoặc entries[15] tuỳ gradient, nhưng không được đen bất thường
            // trừ palette có đầu đen (Lava/Heat).
            let end = pal.color(255, 255);
            assert!(end.sum() > 0 || pal.entries[0].sum() == 0, "{}", pal.name);
            // Độ sáng 0 = đen, 128 ≈ một nửa
            assert_eq!(pal.color(100, 0), Rgb::BLACK);
            let half = pal.color(100, 128);
            let full = pal.color(100, 255);
            assert!(half.sum() <= full.sum());
        }
    }

    #[test]
    fn blend_va_fade_to_black() {
        let a = Rgb::new(0, 100, 200);
        let b = Rgb::new(255, 100, 0);
        assert_eq!(blend_rgb(a, b, 0), a);
        let mid = blend_rgb(a, b, 128);
        assert!((mid.r as i32 - 127).abs() <= 2);
        assert_eq!(mid.g, 100);
        let mut px = [Rgb::WHITE; 4];
        fade_to_black_by(&mut px, 255);
        assert!(px.iter().all(|p| *p == Rgb::BLACK));
        let mut px2 = [Rgb::WHITE; 2];
        fade_to_black_by(&mut px2, 128);
        assert!(px2[0].r >= 120 && px2[0].r <= 135);
        let mut px3 = [Rgb::WHITE; 1];
        fade_to_black_by(&mut px3, 0);
        assert_eq!(px3[0], Rgb::WHITE);
    }

    #[test]
    fn beatsin_trong_khoang() {
        for phase in 0..=255u8 {
            let v = beatsin8(phase, 40, 200);
            assert!((40..=200).contains(&v));
            let p = beatsin_pos_q8(phase, 90);
            assert!((0..=(89 << 8)).contains(&p), "phase {phase} pos {p}");
        }
        assert_eq!(beatsin8(64, 40, 200), 200); // đỉnh sin
        assert_eq!(beatsin8(192, 40, 200), 40); // đáy sin
        assert_eq!(beatsin_pos_q8(192, 90), 0);
    }

    #[test]
    fn noise1d_lien_tuc_va_du_dai() {
        // Liên tục: bước tọa độ nhỏ (1/16 ô) không nhảy quá gắt
        let mut prev = inoise8_1d(0) as i32;
        let (mut mn, mut mx) = (255i32, 0i32);
        for x in (0..(256 * 64)).step_by(16) {
            let v = inoise8_1d(x) as i32;
            assert!((v - prev).abs() <= 48, "noise nhay tai {x}: {prev}->{v}");
            prev = v;
            mn = mn.min(v);
            mx = mx.max(v);
        }
        // Đủ dải động để palette hiện rõ
        assert!(mn < 70 && mx > 185, "dai noise {mn}..{mx}");
        // fbm cũng liên tục và trong khoảng
        let mut prev = inoise8_fbm(0) as i32;
        for x in (0..(256 * 64)).step_by(16) {
            let v = inoise8_fbm(x) as i32;
            assert!((v - prev).abs() <= 48);
            prev = v;
        }
    }
}

/// Kéo tương phản noise: value noise dồn quanh giữa, hàm này giãn
/// ra hai đầu để mảng màu rõ nét như `inoise8` của FastLED.
#[inline]
pub fn contrast_noise(n: u8) -> u8 {
    (((n as i16 - 96) * 3 / 2) + 128).clamp(0, 255) as u8
}
