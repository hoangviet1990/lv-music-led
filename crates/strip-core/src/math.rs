//! Toán số nguyên / fixed-point cho ESP32-C3 (không FPU).
//! Góc dùng đơn vị "turn" 0..=255 (256 = 360°), sin/cos tra LUT Q15.

use crate::lut::SIN_Q15;

/// sin(góc) dạng Q15: -32767..=32767. `angle` 0..=255 tương ứng 0..360°.
#[inline]
pub fn sin_q15(angle: u8) -> i32 {
    SIN_Q15[angle as usize] as i32
}

/// cos(góc) dạng Q15.
#[inline]
pub fn cos_q15(angle: u8) -> i32 {
    SIN_Q15[angle.wrapping_add(64) as usize] as i32
}

/// sin trả về 0..=255 (dịch + co), tiện cho độ sáng.
#[inline]
pub fn sin_u8(angle: u8) -> u8 {
    ((sin_q15(angle) >> 8) + 128).clamp(0, 255) as u8
}

#[inline]
pub fn clamp_i32(v: i32, lo: i32, hi: i32) -> i32 {
    v.clamp(lo, hi)
}

/// Nội suy tuyến tính a->b theo t (0..=255).
#[inline]
pub fn lerp_u8(a: u8, b: u8, t: u8) -> u8 {
    let a = a as i32;
    let b = b as i32;
    (a + ((b - a) * t as i32 >> 8)).clamp(0, 255) as u8
}

/// Nhân hai số 0..=255 kiểu "scale8" của FastLED: (a*b)/255 xấp xỉ bằng dịch bit.
#[inline]
pub fn scale_u8(v: u8, s: u8) -> u8 {
    ((v as u16 * (s as u16 + 1)) >> 8) as u8
}

/// Căn bậc hai nguyên (Newton), đủ cho khoảng cách pixel.
pub fn isqrt(n: u32) -> u32 {
    if n == 0 {
        return 0;
    }
    let mut x = n;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

/// Căn bậc hai nguyên 64-bit (cho năng lượng Goertzel).
pub fn isqrt_u64(n: u64) -> u64 {
    if n == 0 { return 0; }
    let mut x = n;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

/// Hash 2D -> 0..=255 (value noise / nhiễu hạt). Deterministic, không cần bảng.
#[inline]
pub fn hash2(x: i32, y: i32, seed: u32) -> u8 {
    let mut h = seed ^ (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 16;
    (h >> 24) as u8
}

/// Value noise 2D mịn (nội suy song tuyến tính trên lưới hash), tọa độ Q8.8.
/// Trả 0..=255. `t` là seed theo thời gian để nhiễu "chảy".
pub fn noise2(x_q8: i32, y_q8: i32, seed: u32) -> u8 {
    let xi = x_q8 >> 8;
    let yi = y_q8 >> 8;
    let xf = (x_q8 & 0xFF) as u8;
    let yf = (y_q8 & 0xFF) as u8;
    // smoothstep xấp xỉ: t*t*(3-2t) bằng số nguyên
    let sx = smooth(xf);
    let sy = smooth(yf);
    let a = hash2(xi, yi, seed);
    let b = hash2(xi + 1, yi, seed);
    let c = hash2(xi, yi + 1, seed);
    let d = hash2(xi + 1, yi + 1, seed);
    lerp_u8(lerp_u8(a, b, sx), lerp_u8(c, d, sx), sy)
}

#[inline]
fn smooth(t: u8) -> u8 {
    let t = t as u32;
    ((t * t * (765 - 2 * t)) >> 16).min(255) as u8
}

/// PRNG xorshift32 — nhanh, không cấp phát, đủ cho hạt/mưa/pháo hoa.
#[derive(Clone, Copy, Debug)]
pub struct Rng(pub u32);

impl Rng {
    pub fn new(seed: u32) -> Self {
        Rng(if seed == 0 { 0x1234_5678 } else { seed })
    }
    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }
    #[inline]
    pub fn next_u8(&mut self) -> u8 {
        (self.next_u32() >> 24) as u8
    }
    /// Số ngẫu nhiên 0..n (n>0), modulo bias không đáng kể cho hiệu ứng.
    #[inline]
    pub fn below(&mut self, n: u32) -> u32 {
        if n == 0 {
            0
        } else {
            self.next_u32() % n
        }
    }
    /// true với xác suất p/256.
    #[inline]
    pub fn chance(&mut self, p: u8) -> bool {
        self.next_u8() < p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sin_lut_dung_gia_tri() {
        assert_eq!(sin_q15(0), 0);
        assert_eq!(sin_q15(64), 32767);
        assert_eq!(sin_q15(128), 0);
        assert_eq!(sin_q15(192), -32767);
        assert_eq!(cos_q15(0), 32767);
        assert_eq!(sin_u8(64), 255);
    }

    #[test]
    fn isqrt_dung() {
        assert_eq!(isqrt(0), 0);
        assert_eq!(isqrt(1), 1);
        assert_eq!(isqrt(15), 3);
        assert_eq!(isqrt(16), 4);
        assert_eq!(isqrt(1024), 32);
        assert_eq!(isqrt(65535), 255);
    }

    #[test]
    fn rng_deterministic_va_phan_bo() {
        let mut a = Rng::new(42);
        let mut b = Rng::new(42);
        for _ in 0..100 {
            assert_eq!(a.next_u32(), b.next_u32());
        }
        let mut r = Rng::new(7);
        let mut seen = [false; 16];
        for _ in 0..2000 {
            seen[r.below(16) as usize] = true;
        }
        assert!(seen.iter().all(|&s| s));
    }

    #[test]
    fn noise_trong_khoang_va_muot() {
        for x in 0..64 {
            for y in 0..64 {
                let _ = noise2(x * 37, y * 41, 3);
            }
        }
        // Hai điểm kề nhau không nhảy quá gắt
        let a = noise2(1000, 1000, 1) as i32;
        let b = noise2(1008, 1000, 1) as i32;
        assert!((a - b).abs() < 40);
    }
}
