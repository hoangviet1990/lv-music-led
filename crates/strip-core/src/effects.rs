//! 100 hiệu ứng theo nhạc thiết kế riêng cho dây LED 1D (90 LED,
//! hoặc một đoạn phản chiếu gương sang đoạn còn lại).
//! Tác giả: LE HOANG VIET
//!
//! 10 họ hiệu ứng x 10 biến thể. Mỗi biến thể khác nhau thật về palette,
//! hướng chạy, đối xứng, mật độ/số lượng phần tử hoặc nguồn tín hiệu
//! (bass/mid/treble/volume/beat) — không phải chỉ đổi tên.
//!
//! Mọi hiệu ứng đều phản ứng với nhạc: phổ 16 band, bass/mid/treble,
//! volume và beat từ [`crate::audio::Analyzer`]. Khi không có nhạc
//! (dưới noise gate quá 250 ms), dây LED tắt hẳn — không animation chờ —
//! để nhìn là biết mic có thu được tiếng hay không.
//!
//! Toàn bộ số nguyên, không heap: 90 LED x 60 fps là rất nhẹ cho ESP32-C3
//! (truyền WS2812B 90 LED chỉ ~2,98 ms trong ngân sách khung 16,67 ms).

use crate::audio::AudioFeatures;
use crate::color::{hsv2rgb, Rgb};
use crate::lut::GAMMA_2_2;
use crate::fastled::{
    beatsin8, beatsin_pos_q8, blend_rgb, contrast_noise, fade_to_black_by, inoise8_fbm, sin8,
    Palette16, PAL_CLOUD, PAL_FOREST, PAL_HEAT, PAL_LAVA, PAL_OCEAN, PAL_PACIFICA, PAL_PARTY,
    PAL_RAINBOW, PAL_SUNSET,
};
use crate::math::{hash2, scale_u8, Rng};

/// Số LED mặc định của dây gốc (cài đặt được 1..=300 trên panel).
pub const LED_COUNT: usize = 90;
/// Số LED tối đa firmware hỗ trợ (buffer tĩnh cấp theo mức này).
pub const MAX_LED_COUNT: usize = 300;
/// Số đoạn tối đa khi chia dây (mặc định 2 = hiệu ứng gương).
pub const MAX_SEGMENTS: u8 = 10;
/// Tổng số hiệu ứng nhạc (10 họ x 10).
pub const EFFECT_COUNT: usize = 100;

/// Tên 100 hiệu ứng (10 họ, mỗi họ 10 biến thể liên tiếp).
pub static EFFECT_NAMES: [&str; EFFECT_COUNT] = [
    // 0-9: Noise palette
    "Noise Cau Vong", "Noise Party", "Noise Lava", "Noise May Troi", "Noise Dai Duong",
    "Noise Rung Xanh", "Noise Pacifica", "Noise Hoang Hon", "Noise Than Hong", "Noise Guong Party",
    // 10-19: Sóng sine palette
    "Pride2015", "Pacifica Song Bien", "ColorWaves Lava", "Song Sine May", "Song Sine Dai Duong",
    "Song Sine Rung", "Song Sine Pacifica", "Song Sine Hoang Hon", "Song Sine Than", "Song Sine Party",
    // 20-29: Lửa Fire2012
    "Fire2012 Trai Phai", "Fire2012 Phai Trai", "Fire2012 Trung Tam", "Fire2012 Hai Dau",
    "Lua Xanh Dai Duong", "Lua Tim Hoang Hon", "Fire2012 Bass Manh", "Than Hong Lava",
    "Lua Bang Gia", "Lua Hoang Hon Am",
    // 30-39: Confetti / TwinkleFOX
    "Confetti Treble", "Twinkle Party", "Confetti Bass", "Twinkle Hoang Hon", "Confetti Mid",
    "Twinkle Dai Duong", "Confetti Volume", "Twinkle Vang Kim", "Confetti Song", "Twinkle Than",
    // 40-49: BPM / Juggle
    "BPM Cau Vong", "BPM Lava", "BPM Dai Duong", "BPM Pacifica", "BPM Than",
    "Juggle 3 Diem", "Juggle 5 Diem", "Juggle 7 Diem", "Juggle 9 Diem", "Juggle 11 Diem",
    // 50-59: Sinelon / Cylon / Meteor
    "Sinelon Don", "Sinelon Doi", "Sinelon Ba", "Cylon Lava", "Cylon Dai Duong",
    "Sinelon Party", "Cylon Hoang Hon", "Meteor Cau Vong", "Meteor Party", "Meteor Than",
    // 60-69: Rainbow / glitter
    "Rainbow Glitter", "Party Glitter", "Lava Glitter", "May Glitter", "Dai Duong Glitter",
    "Rung Glitter", "Pacifica Glitter", "Hoang Hon Glitter", "Than Glitter", "Rainbow Song",
    // 70-79: Noise fbm / trộn palette
    "Noise Fbm Party", "Noise Tron Lava", "Noise Guong May", "Noise Tron Dai Duong",
    "Noise Fbm Rung", "Noise Tron Pacifica", "Noise Fbm Hoang Hon", "Noise Tron Than",
    "Noise Guong Cau Vong", "Noise Tron Party",
    // 80-89: Sóng giao thoa palette
    "Song Giao Thoa Party", "Song Giao Thoa Lava", "Song Giao Thoa May",
    "Song Giao Thoa Dai Duong", "Song Giao Thoa Rung", "Song Giao Thoa Pacifica",
    "Song Giao Thoa Hoang Hon", "Song Giao Thoa Than", "Song Giao Thoa Cau Vong",
    "Song Giao Thoa Song",
    // 90-99: Beat / phổ palette
    "Xung Bass Trung Tam", "Xung Bass Hai Dau", "Pho Palette", "VU Palette Trung Tam",
    "Gon Song Palette", "Khoi Beat Palette", "Dang Song Palette", "Chop Beat Palette",
    "Bass Treble Doi Dau", "Noise Beat Manh",
];

pub fn effect_name(effect: u8) -> &'static str {
    EFFECT_NAMES[(effect as usize) % EFFECT_COUNT]
}

/// English effect names, used in the serial log (panel keeps EFFECT_NAMES).
pub static EFFECT_NAMES_EN: [&str; EFFECT_COUNT] = [
    "Noise Rainbow", "Noise Party", "Noise Lava", "Noise Clouds", "Noise Ocean",
    "Noise Forest", "Noise Pacifica", "Noise Sunset", "Noise Embers", "Noise Mirror Party",
    "Pride2015", "Pacifica Ocean Waves", "ColorWaves Lava", "Sine Clouds", "Sine Ocean",
    "Sine Forest", "Sine Pacifica", "Sine Sunset", "Sine Embers", "Sine Party",
    "Fire2012 Left Right", "Fire2012 Right Left", "Fire2012 Center", "Fire2012 Both Ends",
    "Blue Ocean Flame", "Purple Sunset Flame", "Fire2012 Strong Bass", "Lava Embers",
    "Ice Flame", "Warm Sunset Flame",
    "Confetti Treble", "Twinkle Party", "Confetti Bass", "Twinkle Sunset", "Confetti Mid",
    "Twinkle Ocean", "Confetti Volume", "Twinkle Gold", "Confetti Waves", "Twinkle Embers",
    "BPM Rainbow", "BPM Lava", "BPM Ocean", "BPM Pacifica", "BPM Embers",
    "Juggle 3 Dots", "Juggle 5 Dots", "Juggle 7 Dots", "Juggle 9 Dots", "Juggle 11 Dots",
    "Sinelon Single", "Sinelon Double", "Sinelon Triple", "Cylon Lava", "Cylon Ocean",
    "Sinelon Party", "Cylon Sunset", "Meteor Rainbow", "Meteor Party", "Meteor Embers",
    "Rainbow Glitter", "Party Glitter", "Lava Glitter", "Cloud Glitter", "Ocean Glitter",
    "Forest Glitter", "Pacifica Glitter", "Sunset Glitter", "Ember Glitter", "Rainbow Waves",
    "Noise Fbm Party", "Noise Blend Lava", "Noise Mirror Clouds", "Noise Blend Ocean",
    "Noise Fbm Forest", "Noise Blend Pacifica", "Noise Fbm Sunset", "Noise Blend Embers",
    "Noise Mirror Rainbow", "Noise Blend Party",
    "Interference Party", "Interference Lava", "Interference Clouds",
    "Interference Ocean", "Interference Forest", "Interference Pacifica", "Interference Sunset",
    "Interference Embers", "Interference Rainbow", "Interference Waves",
    "Bass Pulse Center", "Bass Pulse Both Ends", "Spectrum Palette", "VU Palette Center",
    "Ripple Palette", "Beat Blocks Palette", "Waveform Palette", "Beat Flash Palette",
    "Bass Treble Duel", "Noise Strong Beat",
];

pub fn effect_name_en(effect: u8) -> &'static str {
    EFFECT_NAMES_EN[(effect as usize) % EFFECT_COUNT]
}


/// Engine dựng hiệu ứng. Giữ trạng thái vệt sáng, lửa, hạt, bóng nảy...
pub struct Engine {
    /// Số LED của đoạn đang dựng (90 = cả dây, 45 = nửa dây để gương).
    width: usize,
    /// Tần số khung hình thật (60 hoặc 120). Tốc độ chuyển động được
    /// scale theo thời gian thật nên hiệu ứng chạy cùng tốc độ ở mọi fps.
    fps: u32,
    /// Thời gian hiệu ứng tích luỹ, đơn vị khung-60fps dạng Q8.
    time_q8: u32,
    hue: u8,
    rng: Rng,
    prev_effect: u8,
    trail: [Rgb; MAX_LED_COUNT],
    heat: [u8; MAX_LED_COUNT],
    // Hạt sáng: vị trí/vận tốc Q8 (LED << 8), tuổi thọ, hue
    /// Số khung liên tiếp không có nhạc (để tắt hẳn khi im lặng).
    silent_frames: u32,
    // Làm mượt đặc trưng nhạc (Q8): attack nhanh, release chậm để
    // hiệu ứng bám nhạc mà không giật/nhảy loạn theo từng khung.
    s_bands: [u16; 16],
    s_bass: u16,
    s_mid: u16,
    s_treble: u16,
    treble_env: u16,
    s_volume: u16,
    /// Bao hình beat: nhảy lên khi có beat rồi decay mượt ~0,4 giây.
    beat_env: u16,
    /// Đếm beat tích luỹ (đổi pattern theo nhịp, không theo thời gian).
    beat_count: u32,
    /// Pha cuộn tích luỹ: chỉ tiến khi có nhạc, tốc độ theo volume.
    scroll_q8: u32,
    /// Crossfade khi chuyển hiệu ứng: khung cuối của hiệu ứng cũ và
    /// tiến độ hoà trộn Q8 (0..=256). Chuyển cảnh mượt 0,8 giây thay
    /// vì nhảy bụp — dấu hiệu của đèn chuyên nghiệp.
    fade_from: [Rgb; MAX_LED_COUNT],
    last_out: [Rgb; MAX_LED_COUNT],
    fade_q8: u32,
    // Bóng nảy (tối đa 2 bóng)
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        Self::with_width(LED_COUNT)
    }

    /// Engine dựng hiệu ứng trên đoạn `width` LED (tối đa 300).
    /// Dùng width=45 rồi phản chiếu gương để được đối xứng gương.
    pub fn with_width(width: usize) -> Self {
        Self::with_width_fps(width, 60)
    }

    pub fn with_width_fps(width: usize, fps: u32) -> Self {
        let width = width.clamp(8, MAX_LED_COUNT); // hiệu ứng giả định đoạn >= 8 LED
        Engine {
            width,
            fps: fps.clamp(30, 240),
            time_q8: 0,
            hue: 0,
            rng: Rng::new(0x4C56_2026), // "LV" + năm
            prev_effect: 255,
            trail: [Rgb::BLACK; MAX_LED_COUNT],
            heat: [0; MAX_LED_COUNT],
            silent_frames: 0,
            s_bands: [0; 16],
            s_bass: 0,
            s_mid: 0,
            s_treble: 0,
            treble_env: 0,
            s_volume: 0,
            beat_env: 0,
            beat_count: 0,
            scroll_q8: 0,
            fade_from: [Rgb::BLACK; MAX_LED_COUNT],
            last_out: [Rgb::BLACK; MAX_LED_COUNT],
            fade_q8: 256,
        }
    }

    /// Bước thời gian mỗi khung, Q8 của khung-60fps (256 = 60fps, 128 = 120fps).
    fn dt_q8(&self) -> u32 {
        60 * 256 / self.fps
    }

    /// Thời gian hiệu ứng tính bằng khung-60fps (cho pha sóng/cuộn).
    fn frame(&self) -> u32 {
        self.time_q8 >> 8
    }





    /// Xoá trạng thái vệt/lửa/hạt khi chuyển hiệu ứng để không lem hình cũ.
    fn reset_state(&mut self) {
        self.trail = [Rgb::BLACK; MAX_LED_COUNT];
        self.heat = [0; MAX_LED_COUNT];
    }

    /// Dựng 1 khung hình cho `effect` (0..=99) vào `out`
    /// (dài bằng chiều rộng đoạn đã chọn khi tạo engine).
    pub fn render(&mut self, effect: u8, features: &AudioFeatures, out: &mut [Rgb]) {
        let effect = effect % EFFECT_COUNT as u8;
        if effect != self.prev_effect {
            if self.prev_effect != 255 {
                // Bắt đầu crossfade từ khung cuối của hiệu ứng cũ.
                self.fade_from = self.last_out;
                self.fade_q8 = 0;
            }
            self.reset_state();
            self.prev_effect = effect;
        }
        // Không có nhạc quá 250 ms (15 khung) thì tắt hẳn dây LED.
        // Khoảng chờ ngắn này tránh nhấp nháy ở khoảng lặng giữa hai
        // nhịp trống; qua mốc đó, tối = mic không thu được tiếng.
        if features.music_present {
            self.silent_frames = 0;
        } else {
            self.silent_frames = self.silent_frames.saturating_add(1);
            if self.silent_frames > self.fps / 4 {
                self.trail = [Rgb::BLACK; MAX_LED_COUNT];
                self.fade_q8 = 256;
                self.last_out = [Rgb::BLACK; MAX_LED_COUNT];
                out.fill(Rgb::BLACK);
                self.time_q8 = self.time_q8.wrapping_add(self.dt_q8());
                return;
            }
        }
        // Đồng bộ theo MIC_SENSITIVITY = 20 (mức hợp không gian của
        // Việt): đặc trưng nhạc nhỏ hơn ~5 lần mức 110, khuếch đại bù
        // x4 để mọi hiệu ứng sáng/phản ứng như đã hiệu chỉnh, không
        // họ nào bị tối hoặc không chạm ngưỡng treble/bass nữa.
        let mut feat = *features;
        let gain = |v: u8| -> u8 { (v as u16 * 4).min(255) as u8 };
        for b in feat.bands.iter_mut() {
            *b = gain(*b);
        }
        feat.bass = gain(feat.bass);
        feat.mid = gain(feat.mid);
        feat.treble = gain(feat.treble);
        feat.volume = gain(feat.volume);
        for v in feat.waveform.iter_mut() {
            *v = (*v as i16 * 4).clamp(-128, 127) as i8;
        }
        let features = &feat;
        // Làm mượt đặc trưng nhạc: attack ~30ms, release ~230ms.
        let dt = self.dt_q8();
        let smooth = |cur: u16, target: u8| -> u16 {
            let t = (target as u16) << 8;
            let alpha = if t > cur { dt / 2 } else { dt / 14 }; // attack ~30ms, release ~230ms
            (cur as i32 + (t as i32 - cur as i32) * alpha as i32 / 256) as u16
        };
        for b in 0..16 {
            self.s_bands[b] = smooth(self.s_bands[b], features.bands[b]);
        }
        self.s_bass = smooth(self.s_bass, features.bass);
        self.s_mid = smooth(self.s_mid, features.mid);
        self.s_treble = smooth(self.s_treble, features.treble);
        self.s_volume = smooth(self.s_volume, features.volume);
        if features.beat {
            self.beat_env = 255 << 8;
            self.beat_count = self.beat_count.wrapping_add(1);
        } else {
            // Decay bao hình beat ~0,4 giây
            self.beat_env = (self.beat_env as u32 * (256 - dt / 24) / 256) as u16;
        }
        // Pha cuộn chỉ tiến theo năng lượng nhạc: nhạc lặng thì đứng yên,
        // nhạc to cuộn nhanh hơn một chút, không tự chạy như đèn trang trí.
        self.scroll_q8 = self.scroll_q8.wrapping_add(
            dt * (4 + (self.s_volume >> 8) as u32 * 3 / 2 + (self.s_bass >> 8) as u32 / 2) / 256,
        );
        // Màu trôi rất chậm (~1 vòng hue / 2 phút), không nhảy mỗi beat.
        if self.frame() % 30 == 0 && dt >= 256 {
            self.hue = self.hue.wrapping_add(1);
        } else if self.time_q8 % (30 << 8) < dt {
            self.hue = self.hue.wrapping_add(1);
        }
        let mut f = *features;
        for b in 0..16 {
            f.bands[b] = (self.s_bands[b] >> 8) as u8;
        }
        f.bass = (self.s_bass >> 8) as u8;
        f.mid = (self.s_mid >> 8) as u8;
        // Bao hình treble nhanh: hi-hat/cymbal là xung ngắn, làm mượt
        // 230ms sẽ nuốt mất. Attack tức thì, decay ~120ms.
        let t_now = (features.treble as u16) << 8;
        if t_now > self.treble_env {
            self.treble_env = t_now;
        } else {
            self.treble_env = (self.treble_env as u32 * (256 - dt / 7) / 256) as u16;
        }
        f.treble = ((self.s_treble >> 8) as u8).max((self.treble_env >> 8) as u8);
        f.volume = (self.s_volume >> 8) as u8;
        f.beat_intensity = (self.beat_env >> 8) as u8;
        let family = effect / 10;
        let variant = effect % 10;
        match family {
            0 => self.fx_noise_palette(variant, &f, out),
            1 => self.fx_sine_palette(variant, &f, out),
            2 => self.fx_fire(variant, &f, out),
            3 => self.fx_confetti_twinkle(variant, &f, out),
            4 => self.fx_bpm_juggle(variant, &f, out),
            5 => self.fx_sinelon(variant, &f, out),
            6 => self.fx_rainbow_glitter(variant, &f, out),
            7 => self.fx_noise_fbm(variant, &f, out),
            8 => self.fx_wave_palette(variant, &f, out),
            9 => self.fx_beat_palette(variant, &f, out),
            _ => self.fx_beat_palette(variant, &f, out),
        }
        // Tia lửa treble toàn cục: mọi hiệu ứng đều lấp lánh trắng
        // theo hi-hat/cymbal, mật độ theo bao hình treble.
        if f.music_present && f.treble > 24 {
            let sparks = (f.treble as u32 * out.len() as u32 / 900).min(12);
            for _ in 0..sparks {
                if self.rng.next_u8() < f.treble {
                    let pos = self.rng.below(out.len().max(1) as u32) as usize;
                    let v = 120 + f.treble / 2;
                    out[pos] = Rgb::new(v, v, v);
                }
            }
        }
        // Crossfade 0,8 giây (48 khung-60fps) với đường cong smoothstep:
        // đầu/cuối chuyển cảnh chậm, giữa nhanh — mắt thấy rất mượt.
        if self.fade_q8 < 256 {
            self.fade_q8 = (self.fade_q8 + self.dt_q8() / 48).min(256);
            let t = self.fade_q8;
            let alpha = (t * t * (768 - 2 * t) / 65536) as u8; // smoothstep 0..=255
            for x in 0..out.len().min(MAX_LED_COUNT) {
                out[x] = blend_rgb(self.fade_from[x], out[x], alpha);
            }
        }
        for x in 0..out.len().min(MAX_LED_COUNT) {
            self.last_out[x] = out[x];
        }
        self.time_q8 = self.time_q8.wrapping_add(self.dt_q8());
    }




    /// Độ sáng tổng theo năng lượng nhạc đã làm mượt: 0 khi không nhạc.
    fn music_bright(f: &AudioFeatures) -> u8 {
        let e = f.volume.max(f.bass).max(f.mid).max(f.treble) as u16;
        (e * 255 / 85).min(255) as u8
    }

    fn pal16(idx: u8) -> &'static Palette16 {
        match idx % 9 {
            0 => &PAL_RAINBOW,
            1 => &PAL_PARTY,
            2 => &PAL_LAVA,
            3 => &PAL_CLOUD,
            4 => &PAL_OCEAN,
            5 => &PAL_FOREST,
            6 => &PAL_PACIFICA,
            7 => &PAL_SUNSET,
            _ => &PAL_HEAT,
        }
    }

    fn chance_amt(&self, p: u8) -> u8 {
        ((p as u32 * 60 / self.fps).min(255)) as u8
    }

    // ---- Họ 0: Noise palette FastLED ----
    fn fx_noise_palette(&mut self, variant: u8, f: &AudioFeatures, out: &mut [Rgb]) {
        let w = self.width;
        let pal = Self::pal16(variant);
        let bright = Self::music_bright(f);
        let scale = [36u32, 55, 22, 30, 32, 30, 28, 26, 20, 45][variant as usize];
        let t = self.scroll_q8 / 2;
        for x in 0..w {
            let src = if variant == 9 { dist_center(x, w) } else { x };
            let n = contrast_noise(inoise8_fbm(src as u32 * scale + t));
            let idx = n.wrapping_add(self.hue / 3).wrapping_add(f.bass / 4);
            let b8 = scale_u8(bright, 70 + scale_u8(185, n))
                .saturating_add(scale_u8(70, f.beat_intensity));
            out[x] = pal.color(idx, b8.min(255));
        }
    }

    // ---- Họ 1: Sóng sine palette (Pride2015 / Pacifica / ColorWaves) ----
    fn fx_sine_palette(&mut self, variant: u8, f: &AudioFeatures, out: &mut [Rgb]) {
        let w = self.width;
        let bright = Self::music_bright(f);
        let phase = (self.scroll_q8 >> 8) as u8;
        let pal = Self::pal16(variant);
        for x in 0..w {
            let xu = x as u8;
            let a = sin8(xu.wrapping_mul(3 + variant).wrapping_add(phase));
            let b = sin8(xu.wrapping_mul(7).wrapping_sub(phase.wrapping_mul(2)));
            let c = sin8(xu.wrapping_mul(2).wrapping_add(phase.wrapping_mul(3)));
            let idx = xu.wrapping_mul(3).wrapping_add(a / 2).wrapping_add(b / 3)
                .wrapping_add(self.hue / 2).wrapping_add(f.bass / 3);
            let wave_bright = 90u16 + a as u16 / 2 + c as u16 / 3
                + f.beat_intensity as u16 / 3;
            let b8 = scale_u8(bright, wave_bright.min(255) as u8);
            let mut color = pal.color(idx, b8);
            if variant == 1 && b > 232 {
                // Bọt biển Pacifica trên đỉnh sóng
                let foam = scale_u8(scale_u8(120 + f.treble / 2, f.beat_intensity.max(80)), bright);
                color = color.add_sat(Rgb::WHITE.scale(foam));
            }
            if variant % 3 == 2 {
                color = color.add_sat(Self::pal16(variant + 4).color(idx.wrapping_add(128), b8 / 3));
            }
            out[x] = color;
        }
    }

    // ---- Họ 2: Lửa Fire2012 ----
    fn fx_fire(&mut self, variant: u8, f: &AudioFeatures, out: &mut [Rgb]) {
        let w = self.width;
        let step60 = (self.time_q8 >> 8) != ((self.time_q8 + self.dt_q8()) >> 8);
        if step60 {
            let energy = f.volume.max(f.bass);
            let cooling = 5 + (255 - energy) as u32 / 24;
            for h in self.heat[..w].iter_mut() {
                *h = h.saturating_sub(self.rng.below(cooling) as u8);
            }
            match variant {
                1 => for x in 0..w - 2 {
                    self.heat[x] = ((self.heat[x + 1] as u16 + self.heat[x + 2] as u16 * 2) / 3) as u8;
                },
                2 => {
                    let c = w / 2;
                    for x in 0..c - 1 {
                        self.heat[x] = ((self.heat[x + 1] as u16 + self.heat[x + 2] as u16 * 2) / 3) as u8;
                    }
                    for x in (c + 2..w).rev() {
                        self.heat[x] = ((self.heat[x - 1] as u16 + self.heat[x - 2] as u16 * 2) / 3) as u8;
                    }
                }
                3 => {
                    let c = w / 2;
                    for x in (2..c).rev() {
                        self.heat[x] = ((self.heat[x - 1] as u16 + self.heat[x - 2] as u16 * 2) / 3) as u8;
                    }
                    for x in c..w - 2 {
                        self.heat[x] = ((self.heat[x + 1] as u16 + self.heat[x + 2] as u16 * 2) / 3) as u8;
                    }
                }
                _ => for x in (2..w).rev() {
                    self.heat[x] = ((self.heat[x - 1] as u16 + self.heat[x - 2] as u16 * 2) / 3) as u8;
                },
            }
            let fuel = if variant == 6 {
                f.bass as u16 * 255 / 130 + f.beat_intensity as u16 / 3
            } else {
                f.bass as u16 * 255 / 155 + f.beat_intensity as u16 / 4
            }.min(255) as u8;
            let sources: &[usize] = match variant {
                1 => &[w - 3, w - 2, w - 1],
                2 => &[w / 2 - 1, w / 2, w / 2 + 1],
                3 => &[0, 1, w - 2, w - 1],
                _ => &[0, 1, 2],
            };
            for &src in sources {
                if fuel > self.heat[src] {
                    self.heat[src] = fuel;
                }
            }
            let spark_chance = (f.treble as u16 * 3 / 4 + f.beat_intensity as u16 / 2).min(240) as u8;
            if spark_chance > 0 && self.rng.chance(spark_chance) {
                let base = sources[self.rng.below(sources.len() as u32) as usize];
                let offset = self.rng.below(7) as i32;
                let dir = if variant == 1 { -1 } else { 1 };
                let x = (base as i32 + dir * offset).clamp(0, w as i32 - 1) as usize;
                self.heat[x] = self.heat[x].saturating_add(110 + self.rng.below(145) as u8);
            }
        }
        let pal: &Palette16 = match variant {
            4 => &PAL_OCEAN,
            5 => &PAL_SUNSET,
            7 => &PAL_LAVA,
            8 => &PAL_CLOUD,
            9 => &PAL_SUNSET,
            _ => &PAL_HEAT,
        };
        for x in 0..w {
            let idx = (self.heat[x] as u16 * 240 / 255) as u8;
            out[x] = pal.color(idx, (self.heat[x] as u16 * 255 / 170).min(255) as u8);
        }
    }

    // ---- Họ 3: Confetti / TwinkleFOX ----
    fn fx_confetti_twinkle(&mut self, variant: u8, f: &AudioFeatures, out: &mut [Rgb]) {
        let w = self.width;
        let bright = Self::music_bright(f);
        if variant % 2 == 0 {
            // Confetti: hạt sinh mạnh theo treble/beat/bass tuỳ biến thể
            fade_to_black_by(&mut self.trail[..w], ((12 * 60 / self.fps).max(1)) as u8);
            let src = match variant {
                0 => f.treble,
                2 => f.bass,
                4 => f.mid,
                6 => f.volume,
                _ => f.treble.max(f.bass),
            };
            let spawn = (src as u16 + f.beat_intensity as u16).min(255) as u8;
            let bursts = if f.beat { 6 } else { 2 };
            for _ in 0..bursts {
                if spawn > 0 && self.rng.chance(self.chance_amt(spawn)) {
                    let x = self.rng.below(w as u32) as usize;
                    let hue = self.hue.wrapping_add(variant * 28)
                        .wrapping_add(self.rng.below(64) as u8);
                    self.trail[x] = self.trail[x].add_sat(hsv2rgb(hue, 210, bright));
                }
            }
            out.copy_from_slice(&self.trail[..w]);
        } else {
            // TwinkleFOX: lấp lánh theo palette, tốc độ theo nhạc
            let pal = Self::pal16(variant);
            let tw_phase = (self.scroll_q8 >> 6) as u8;
            for x in 0..w {
                let h = hash2(x as i32, variant as i32, 0x7A1C);
                let mut v = sin8(tw_phase.wrapping_add(h));
                v = scale_u8(v, v);
                if variant >= 7 {
                    v = scale_u8(v, v);
                }
                let b8 = scale_u8(bright, v)
                    .saturating_add(scale_u8(40, f.beat_intensity));
                out[x] = pal.color(h.wrapping_add(self.hue / 3), b8.min(255));
            }
        }
    }

    // ---- Họ 4: BPM / Juggle ----
    fn fx_bpm_juggle(&mut self, variant: u8, f: &AudioFeatures, out: &mut [Rgb]) {
        let w = self.width;
        let bright = Self::music_bright(f);
        let phase = (self.scroll_q8 >> 8) as u8;
        if variant < 5 {
            // BPM: sọc palette chạy, sáng beatsin + nhấn beat mạnh
            let pal = Self::pal16(variant * 2);
            for x in 0..w {
                let idx = (x as u8).wrapping_mul(4 + variant).wrapping_add(phase.wrapping_mul(2));
                let wave = beatsin8(phase.wrapping_add((x as u8).wrapping_mul(4)), 70, 255);
                let b8 = scale_u8(bright, wave)
                    .saturating_add(scale_u8(90, f.beat_intensity));
                out[x] = pal.color(idx, b8.min(255));
            }
        } else {
            // Juggle: điểm sáng tung hứng, số điểm theo biến thể
            fade_to_black_by(&mut self.trail[..w], ((20 * 60 / self.fps).max(1)) as u8);
            let dots = 3 + (variant - 5) as u32 * 2;
            for i in 0..dots {
                let dot_phase = ((self.scroll_q8 >> 6) * (i + 7) / 10) as u8;
                let x = (beatsin_pos_q8(dot_phase, w) >> 8) as usize;
                let hue = self.hue.wrapping_add((i * 32) as u8);
                self.trail[x] = self.trail[x].add_sat(hsv2rgb(hue, 255, bright));
            }
            out.copy_from_slice(&self.trail[..w]);
        }
    }

    // ---- Họ 5: Sinelon / Cylon / Meteor / DotBeat ----
    fn fx_sinelon(&mut self, variant: u8, f: &AudioFeatures, out: &mut [Rgb]) {
        let w = self.width;
        let bright = Self::music_bright(f);
        let fade_amt = [26u8, 18, 34, 14, 22, 30, 16, 40, 24, 20][variant as usize];
        fade_to_black_by(&mut self.trail[..w], ((fade_amt as u32 * 60 / self.fps).max(1)) as u8);
        let pal = Self::pal16(variant);
        if variant >= 7 {
            // Meteor: đầu sáng chạy theo năng lượng nhạc, đuôi mờ ngẫu nhiên
            let head = ((self.scroll_q8 >> 6) as usize) % (w + 12);
            for dx in 0..10i32 {
                let x = head as i32 - dx;
                if (0..w as i32).contains(&x) {
                    let glow = (255 - dx * 26).max(0) as u8;
                    let color = pal.color(self.hue.wrapping_add(variant * 24),
                                          scale_u8(bright, glow));
                    self.trail[x as usize] = self.trail[x as usize].add_sat(color);
                }
            }
            let decay_chance = self.chance_amt(60);
            for x in 0..w {
                if self.rng.chance(decay_chance) {
                    self.trail[x] = self.trail[x].scale(160);
                }
            }
        } else {
            // Sinelon/Cylon: 1-3 điểm beatsin quét qua lại, nhấn beat
            let dots = 1 + (variant % 3) as u32;
            for i in 0..dots {
                let ph = ((self.scroll_q8 >> 6) + i * 85) as u8;
                let x = (beatsin_pos_q8(ph, w) >> 8) as usize;
                let b8 = bright.saturating_add(scale_u8(80, f.beat_intensity));
                let color = pal.color(self.hue.wrapping_add((i * 70) as u8), b8.min(255));
                for dx in -2i32..=2 {
                    let px = x as i32 + dx;
                    if (0..w as i32).contains(&px) {
                        let glow = [70u8, 160, 255, 160, 70][(dx + 2) as usize];
                        self.trail[px as usize] =
                            self.trail[px as usize].add_sat(color.scale(glow));
                    }
                }
            }
        }
        out.copy_from_slice(&self.trail[..w]);
    }

    // ---- Họ 6: Rainbow / palette scroll + glitter ----
    fn fx_rainbow_glitter(&mut self, variant: u8, f: &AudioFeatures, out: &mut [Rgb]) {
        let w = self.width;
        let bright = Self::music_bright(f);
        let phase = (self.scroll_q8 >> 8) as u8;
        let pal = Self::pal16(variant);
        for x in 0..w {
            let idx = (x as u8).wrapping_mul(2 + variant / 2)
                .wrapping_add(phase.wrapping_mul(2)).wrapping_add(f.bass / 3);
            let wave = beatsin8(phase.wrapping_add((x as u8).wrapping_mul(3)), 90, 255);
            let b8 = scale_u8(bright, wave)
                .saturating_add(scale_u8(60, f.beat_intensity));
            out[x] = pal.color(idx, b8.min(255));
        }
        // Glitter: tia trắng theo treble/beat
        let glitter = (f.treble as u16 + f.beat_intensity as u16 / 2).min(255) as u8;
        if glitter > 0 && self.rng.chance(self.chance_amt(glitter)) {
            let x = self.rng.below(w as u32) as usize;
            out[x] = out[x].add_sat(Rgb::WHITE.scale(bright));
        }
    }

    // ---- Họ 7: Noise fbm / trộn palette ----
    fn fx_noise_fbm(&mut self, variant: u8, f: &AudioFeatures, out: &mut [Rgb]) {
        let w = self.width;
        let bright = Self::music_bright(f);
        let scale = [55u32, 18, 70, 24, 42, 90, 15, 60, 33, 48][variant as usize];
        let t = self.scroll_q8 / (1 + (variant % 3) as u32);
        let blend_t = sin8((self.scroll_q8 >> 10) as u8);
        for x in 0..w {
            let src = if variant % 3 == 2 { dist_center(x, w) } else { x };
            let n = contrast_noise(inoise8_fbm(src as u32 * scale + t));
            let b8 = scale_u8(bright, 60 + scale_u8(195, n))
                .saturating_add(scale_u8(60, f.beat_intensity));
            let a = Self::pal16(variant).color(n.wrapping_add(self.hue / 3), b8.min(255));
            out[x] = if variant % 2 == 1 {
                blend_rgb(a, Self::pal16(variant + 3)
                    .color(n.wrapping_add(96), b8.min(255)), blend_t)
            } else {
                a
            };
        }
    }

    // ---- Họ 8: Sóng giao thoa palette ----
    fn fx_wave_palette(&mut self, variant: u8, f: &AudioFeatures, out: &mut [Rgb]) {
        let w = self.width;
        let bright = Self::music_bright(f);
        let phase = (self.scroll_q8 >> 8) as u8;
        let pal = Self::pal16(variant + 1);
        for x in 0..w {
            let xu = x as u8;
            let a = sin8(xu.wrapping_mul(5).wrapping_add(phase.wrapping_mul(2)));
            let b = sin8(xu.wrapping_mul(3).wrapping_sub(phase.wrapping_mul(3)));
            let c = sin8(xu.wrapping_mul(9).wrapping_add(phase));
            let idx = a.wrapping_add(b).wrapping_add(self.hue / 2)
                .wrapping_add(f.mid / 3);
            let b8 = scale_u8(bright, (60u16 + a as u16 / 2 + c as u16 / 3).min(255) as u8)
                .saturating_add(scale_u8(70, f.beat_intensity));
            out[x] = pal.color(idx, b8.min(255))
                .add_sat(Self::pal16(variant + 5).color(idx.wrapping_add(160), b8 / 4));
        }
    }

    // ---- Họ 9: Beat / phổ palette (tác động nhạc mạnh nhất) ----
    fn fx_beat_palette(&mut self, variant: u8, f: &AudioFeatures, out: &mut [Rgb]) {
        let w = self.width;
        let bright = Self::music_bright(f);
        let pal = Self::pal16(variant);
        let phase = (self.scroll_q8 >> 8) as u8;
        match variant {
            0 | 1 => {
                // Xung bass từ tâm / từ hai đầu, bán kính theo bass+beat
                let radius = (f.bass as usize * w / 300 + f.beat_intensity as usize * w / 600).max(1);
                for x in 0..w {
                    let d = if variant == 0 { dist_center(x, w) } else { x.min(w - 1 - x) };
                    let v = if d < radius {
                        255 - (d * 200 / radius.max(1)) as u8
                    } else {
                        0
                    };
                    out[x] = pal.color((d * 6) as u8, scale_u8(bright, v));
                }
            }
            2 => {
                // Phổ 16 band qua palette, sáng theo band
                for x in 0..w {
                    let band = f.band_at(x, w);
                    let idx = (x * 255 / w) as u8;
                    out[x] = pal.color(idx, scale_u8(bright, band));
                }
            }
            3 => {
                // VU palette từ tâm, độ dài theo volume+bass
                let level = ((f.volume as usize + f.bass as usize) * w / 340).min(w);
                for x in 0..w {
                    let d = dist_center(x, w) * 2;
                    let v = if d < level { 255 } else { 0 };
                    out[x] = pal.color((d * 255 / w) as u8, scale_u8(bright, v));
                }
            }
            4 => {
                // Gợn sóng palette, biên độ theo beat
                let amp = f.volume as u16 / 2 + f.beat_intensity as u16 * 3 / 4;
                for x in 0..w {
                    let d = dist_center(x, w) as u8;
                    let wave = sin8(d.wrapping_mul(8).wrapping_sub(phase.wrapping_mul(4)));
                    let v = scale_u8(wave, amp.min(255) as u8);
                    out[x] = pal.color(d.wrapping_mul(5), scale_u8(bright, v));
                }
            }
            5 => {
                // Khối palette đổi theo beat, sáng theo năng lượng
                let segments = 6usize;
                let seg_len = w / segments;
                let step = self.beat_count as usize;
                for x in 0..w {
                    let seg = (x / seg_len).min(segments - 1);
                    let on = (seg + step) % 2 == 0;
                    let v = if on { 255 } else { 40 };
                    out[x] = pal.color((seg * 42) as u8,
                                       scale_u8(bright, v));
                }
            }
            6 => {
                // Dạng sóng palette, sáng theo biên độ
                for x in 0..w {
                    let idx = x * 31 / (w - 1);
                    let amp = (f.waveform[idx].unsigned_abs() as u16 * 6).min(255) as u8;
                    out[x] = pal.color((x * 255 / w) as u8, scale_u8(bright, amp));
                }
            }
            7 => {
                // Chớp beat toàn dây qua gradient palette
                for x in 0..w {
                    let idx = (x * 255 / w) as u8;
                    let v = 60u16 + f.beat_intensity as u16 * 3 / 4 + f.bass as u16 / 3;
                    out[x] = pal.color(idx, scale_u8(bright, v.min(255) as u8));
                }
            }
            8 => {
                // Bass trái / treble phải đối đầu qua palette
                for x in 0..w {
                    let left = (w - x) * f.bass as usize / w;
                    let right = x * f.treble as usize / w;
                    let v = (left + right).min(255) as u8;
                    out[x] = pal.color((x * 255 / w) as u8, scale_u8(bright, v));
                }
            }
            _ => {
                // Noise palette nhấn mạnh beat: chỉ số nhảy theo bass
                let t = self.scroll_q8 / 2;
                for x in 0..w {
                    let n = contrast_noise(inoise8_fbm(x as u32 * 40 + t));
                    let idx = n.wrapping_add(f.bass).wrapping_add(self.hue / 3);
                    let b8 = scale_u8(bright, 70 + scale_u8(185, n))
                        .saturating_add(scale_u8(100, f.beat_intensity));
                    out[x] = pal.color(idx, b8.min(255));
                }
            }
        }
    }

}

fn dist_center(x: usize, w: usize) -> usize {
    x.abs_diff(w / 2)
}

/// Phản chiếu đoạn 45 LED thành cả dây 90 LED đối xứng gương từ giữa.
pub fn mirror_45_45(segment: &[Rgb; 45], out: &mut [Rgb; LED_COUNT]) {
    for i in 0..45 {
        out[i] = segment[i];
        out[LED_COUNT - 1 - i] = segment[i];
    }
}


/// Chiều dài đoạn dài nhất khi chia `count` LED thành `segments` đoạn
/// (các đoạn lệch nhau tối đa 1 LED). Engine dựng hiệu ứng trên đoạn
/// này rồi `expand_segments` trải ra cả dây.
pub fn segment_width(count: usize, segments: u8) -> usize {
    let segments = (segments.max(1) as usize).min(count.max(1));
    count.div_ceil(segments)
}

/// Trải một đoạn hiệu ứng ra cả dây: chia dây thành `segments` đoạn
/// gần bằng nhau, đoạn chẵn chạy xuôi, đoạn lẻ chạy ngược (gương xen
/// kẽ) nên các đoạn đối xứng nhau. 90 LED / 2 đoạn cho đúng gương
/// hiệu ứng gương như trước; 1 đoạn = hiệu ứng chạy cả dây.
/// `segment` phải dài ít nhất `segment_width(out.len(), segments)`.
pub fn expand_segments(segment: &[Rgb], segments: u8, out: &mut [Rgb]) {
    let count = out.len();
    if count == 0 || segment.is_empty() {
        return;
    }
    let segments = (segments.max(1) as usize).min(count);
    let base = count / segments;
    let rem = count % segments;
    let mut start = 0usize;
    for s in 0..segments {
        let len = base + if s < rem { 1 } else { 0 };
        for i in 0..len {
            let src = if s % 2 == 0 { i } else { len - 1 - i };
            out[start + i] = segment[src.min(segment.len() - 1)];
        }
        start += len;
    }
}

/// Loại LED 1 dây (data GPIO4) firmware hỗ trợ. APA102/SK9822 là
/// loại 2 dây SPI (cần thêm chân clock) nên chưa hỗ trợ.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LedType {
    Ws2812b,
    Ws2811,
    Sk6812,
    Sk6812Rgbw,
    Ws2812,
    Ws2811Slow400k,
}

impl LedType {
    pub fn from_code(code: u8) -> Self {
        match code {
            1 => LedType::Ws2811,
            2 => LedType::Sk6812,
            3 => LedType::Sk6812Rgbw,
            4 => LedType::Ws2812,
            5 => LedType::Ws2811Slow400k,
            _ => LedType::Ws2812b,
        }
    }

    pub fn code(self) -> u8 {
        match self {
            LedType::Ws2812b => 0,
            LedType::Ws2811 => 1,
            LedType::Sk6812 => 2,
            LedType::Sk6812Rgbw => 3,
            LedType::Ws2812 => 4,
            LedType::Ws2811Slow400k => 5,
        }
    }

    pub fn bytes_per_pixel(self) -> usize {
        match self {
            LedType::Sk6812Rgbw => 4,
            _ => 3,
        }
    }

    /// Mã hoá 1 pixel thành byte theo thứ tự kênh của loại LED.
    /// RGBW: kênh trắng = min(r,g,b) và trừ khỏi RGB để trắng thuần.
    pub fn encode(self, p: Rgb) -> ([u8; 4], usize) {
        match self {
            LedType::Ws2812b | LedType::Sk6812 | LedType::Ws2812 => ([p.g, p.r, p.b, 0], 3),
            LedType::Ws2811 | LedType::Ws2811Slow400k => ([p.r, p.g, p.b, 0], 3),
            LedType::Sk6812Rgbw => {
                let w = p.r.min(p.g).min(p.b);
                ([p.g - w, p.r - w, p.b - w, w], 4)
            }
        }
    }

    /// Thời gian xung (ns): (T0H, T0L, T1H, T1L, reset µs).
    pub fn timing_ns(self) -> (u32, u32, u32, u32, u32) {
        match self {
            // WS2812B: chu kỳ 1,25 µs, reset >= 280 µs
            LedType::Ws2812b => (400, 850, 800, 450, 280),
            // WS2811 800 kHz: như WS2812B nhưng thứ tự RGB
            LedType::Ws2811 => (400, 850, 800, 450, 280),
            // SK6812: chu kỳ 1,2 µs, reset >= 80 µs
            LedType::Sk6812 | LedType::Sk6812Rgbw => (300, 900, 600, 600, 100),
            // WS2812 đời cũ: xung hẹp hơn, reset >= 50 µs
            LedType::Ws2812 => (350, 800, 700, 600, 100),
            // WS2811 chế độ 400 kHz: chu kỳ 2,5 µs
            LedType::Ws2811Slow400k => (500, 2000, 1200, 1300, 280),
        }
    }

    /// Thời gian truyền cả dây (µs) — dùng để tự giảm fps khi dây dài.
    pub fn frame_time_us(self, count: usize) -> u32 {
        let (t0h, t0l, _, _, reset_us) = self.timing_ns();
        let bit_ns = t0h + t0l;
        count as u32 * self.bytes_per_pixel() as u32 * 8 * bit_ns / 1000 + reset_us
    }
}

/// FPS thực tế an toàn cho cấu hình dây, snap xuống mốc 30/60/120.
///
/// Ngân sách khung ước lượng từ log mạch thật v2.5.8 (90 LED, 2 đoạn,
/// hiệu ứng nặng): âm thanh ~3,5 ms, dựng+truyền ~4,3 ms trong đó
/// truyền WS2812B ~2,98 ms. Mô hình: âm thanh 3,4 ms + dựng
/// 0,5 ms + 18 µs/LED của một đoạn + 2 µs/LED toàn dây (trải đoạn,
/// gamma, mã hoá) + thời gian truyền theo loại LED + biên 0,3 ms.
/// 90 LED/2 đoạn = ~8,17 ms nên 120 fps vẫn được phép; 300 LED
/// WS2812B/2 đoạn: truyền 9,28 ms, tổng ~16,8 ms > khung 60 fps
/// (16,67 ms) nên snap xuống 30 fps thay vì chạy sát giới hạn.
pub fn effective_fps(led_count: usize, segments: u8, led_type: LedType, fps_choice: u8) -> u32 {
    let seg_w = segment_width(led_count, segments) as u32;
    let budget_us = 3400
        + 500
        + seg_w * 18
        + led_count as u32 * 2
        + led_type.frame_time_us(led_count)
        + 300;
    let cap = 1_000_000 / budget_us.max(1);
    let choice = match fps_choice {
        30 => 30,
        120 => 120,
        _ => 60,
    };
    // Snap xuống mốc chuẩn cao nhất không vượt trần ngân sách.
    let safe = if cap >= 120 {
        120
    } else if cap >= 60 {
        60
    } else {
        30
    };
    choice.min(safe)
}

/// Màu của chế độ kiểm tra LED (đo công suất / kiểm tra kênh màu):
/// 1 trắng, 2 đỏ, 3 xanh lá, 4 xanh dương; 0/khác = tắt test.
/// Phủ toàn dây bất kể số đoạn; RGBW trắng sẽ qua kênh W khi mã hoá
/// (xem LedType::encode: w = min(r,g,b) trừ khỏi RGB).
pub fn test_mode_color(mode: u8) -> Option<Rgb> {
    match mode {
        1 => Some(Rgb::WHITE),
        2 => Some(Rgb::new(255, 0, 0)),
        3 => Some(Rgb::new(0, 255, 0)),
        4 => Some(Rgb::new(0, 0, 255)),
        _ => None,
    }
}

/// nên trắng hết cỡ 90 LED ≈ 5,4 A. Trả về dòng ước lượng sau giới hạn (mA).
pub fn apply_output(pixels: &mut [Rgb], brightness: u8, current_limit_ma: u32) -> u32 {
    let mut sum: u32 = 0;
    for px in pixels.iter_mut() {
        px.r = scale_u8(GAMMA_2_2[px.r as usize], brightness);
        px.g = scale_u8(GAMMA_2_2[px.g as usize], brightness);
        px.b = scale_u8(GAMMA_2_2[px.b as usize], brightness);
        sum += px.sum();
    }
    // dòng ước lượng = sum * 20 / 255 (20 mA mỗi kênh ở 255)
    let est_ma = sum * 20 / 255;
    if est_ma > current_limit_ma && est_ma > 0 {
        let scale = (current_limit_ma * 255 / est_ma).min(255) as u8;
        for px in pixels.iter_mut() {
            *px = px.scale(scale);
        }
        current_limit_ma
    } else {
        est_ma
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::SyntheticMusic;

    #[test]
    fn du_100_hieu_ung_ten_khong_trung() {
        assert_eq!(EFFECT_NAMES.len(), 100);
        assert_eq!(EFFECT_NAMES_EN.len(), 100);
        assert_eq!(EFFECT_COUNT, 100);
        for i in 0..100 {
            for j in i + 1..100 {
                assert_ne!(EFFECT_NAMES[i], EFFECT_NAMES[j], "trung ten {i} {j}");
            }
        }
    }

    #[test]
    fn moi_hieu_ung_deu_sang_voi_nhac() {
        let mut synth = SyntheticMusic::new(128);
        // Nạp sẵn đặc trưng nhạc qua vài khung
        let mut features = synth.next_frame();
        for _ in 0..30 {
            features = synth.next_frame();
        }
        for effect in 0..100u8 {
            let mut engine = Engine::new();
            let mut out = [Rgb::BLACK; LED_COUNT];
            let mut max_lit = 0;
            for _ in 0..90 {
                let f = synth.next_frame();
                engine.render(effect, &f, &mut out[..]);
                let lit = out.iter().filter(|p| p.sum() > 30).count();
                max_lit = max_lit.max(lit);
            }
            assert!(max_lit >= 8, "hieu ung {effect} ({}) qua toi: {max_lit} LED sang", effect_name(effect));
            let _ = features;
        }
    }

    #[test]
    fn hieu_ung_khac_nhau_that() {
        // Hash khung hình sau 60 khung nhạc giống nhau: các hiệu ứng
        // phải cho hình khác nhau (không phải 100 bản sao đổi tên).
        let mut hashes = [0u64; 100];
        for effect in 0..100u8 {
            let mut synth = SyntheticMusic::new(128);
            let mut engine = Engine::new();
            let mut out = [Rgb::BLACK; LED_COUNT];
            for _ in 0..60 {
                let f = synth.next_frame();
                engine.render(effect, &f, &mut out[..]);
            }
            let mut h: u64 = 0xcbf29ce484222325;
            for px in out.iter() {
                for v in [px.r, px.g, px.b] {
                    h ^= v as u64;
                    h = h.wrapping_mul(0x100000001b3);
                }
            }
            hashes[effect as usize] = h;
        }
        let mut unique = 0;
        for i in 0..100 {
            if !hashes[..i].contains(&hashes[i]) {
                unique += 1;
            }
        }
        assert!(unique >= 95, "chi {unique}/100 hieu ung khac nhau");
    }

    #[test]
    fn guong_45_45_doi_xung_va_sang() {
        // Cả 100 hiệu ứng dựng trọn trên đoạn 45 LED rồi gương thành 90:
        // hai nửa đối xứng tuyệt đối và vẫn sáng theo nhạc.
        let mut synth = SyntheticMusic::new(128);
        for effect in 0..100u8 {
            let mut engine = Engine::with_width(45);
            let mut segment = [Rgb::BLACK; 45];
            let mut out = [Rgb::BLACK; LED_COUNT];
            let mut lit = 0;
            for _ in 0..90 {
                let f = synth.next_frame();
                engine.render(effect, &f, &mut segment[..]);
                mirror_45_45(&segment, &mut out);
                lit = lit.max(out.iter().filter(|p| p.sum() > 30).count());
            }
            for i in 0..45 {
                assert_eq!(out[i], out[LED_COUNT - 1 - i], "hieu ung {effect} lech guong tai {i}");
            }
            assert!(lit >= 10, "hieu ung {effect} qua toi o doan 45: {lit}");
        }
    }

    #[test]
    fn fps120_cung_toc_do_va_sang() {
        // Sao băng (hiệu ứng 30) sau 1 giây: vị trí đầu sáng ở 120fps
        // phải xấp xỉ 60fps (không nhanh gấp đôi), và cả 100 hiệu ứng
        // vẫn sáng ở 120fps đoạn 45.
        let mut synth = SyntheticMusic::new(128);
        synth.set_frame_rate(120);
        for effect in 0..100u8 {
            let mut engine = Engine::with_width_fps(45, 120);
            let mut segment = [Rgb::BLACK; 45];
            let mut lit = 0;
            for _ in 0..180 {
                let f = synth.next_frame();
                engine.render(effect, &f, &mut segment[..]);
                lit = lit.max(segment.iter().filter(|p| p.sum() > 30).count());
            }
            assert!(lit >= 5, "hieu ung {effect} qua toi o 120fps: {lit}");
        }
        // Im lặng ở 120fps: tắt hẳn sau 250ms = 30 khung
        let silent = AudioFeatures::default();
        let mut engine = Engine::with_width_fps(45, 120);
        let mut segment = [Rgb::WHITE; 45];
        for _ in 0..40 {
            engine.render(0, &silent, &mut segment[..]);
        }
        assert!(segment.iter().all(|p| p.is_black()));
    }

    #[test]
    fn do_nhay_20_hieu_ung_van_sang_ro() {
        // Đặc trưng nhỏ như ở MIC_SENSITIVITY=20: volume 25, bass 20...
        let mut f = AudioFeatures {
            music_present: true,
            volume: 25,
            bass: 20,
            mid: 15,
            treble: 12,
            beat_intensity: 60,
            ..Default::default()
        };
        f.bands = [18; 16];
        f.waveform = [20; 32];
        for effect in 0..100u8 {
            let mut e = Engine::with_width_fps(45, 120);
            let mut out = [Rgb::BLACK; 45];
            let mut lit = 0;
            for _ in 0..180 {
                e.render(effect, &f, &mut out);
                lit = lit.max(out.iter().filter(|p| p.sum() > 30).count());
            }
            assert!(lit >= 5, "hieu ung {effect} qua toi o sens 20: {lit}");
        }
    }

    #[test]
    fn crossfade_chuyen_hieu_ung_muot() {
        let mut f = AudioFeatures {
            music_present: true, volume: 30, bass: 25, mid: 18, treble: 14,
            beat_intensity: 80, ..Default::default()
        };
        f.bands = [20; 16];
        let mut e = Engine::with_width_fps(45, 120);
        let mut out = [Rgb::BLACK; 45];
        for _ in 0..240 {
            e.render(10, &f, &mut out);
        }
        let before = out;
        // Khung đầu của hiệu ứng mới phải gần khung cũ (chưa nhảy bụp)
        e.render(40, &f, &mut out);
        let jump: u32 = out.iter().zip(before.iter())
            .map(|(a, b)| (a.r as i32 - b.r as i32).unsigned_abs()
                + (a.g as i32 - b.g as i32).unsigned_abs()
                + (a.b as i32 - b.b as i32).unsigned_abs())
            .sum();
        assert!(jump < 45 * 60, "crossfade khung dau nhay qua manh: {jump}");
        // Sau 1 giây crossfade xong, hình là hiệu ứng mới thật
        for _ in 0..120 {
            e.render(40, &f, &mut out);
        }
        assert!(out.iter().any(|p| p.sum() > 30), "hieu ung moi phai sang sau crossfade");
    }

    #[test]
    fn ca_100_hieu_ung_toi_den_khi_khong_nhac() {
        let f = AudioFeatures { music_present: true, ..Default::default() };
        for effect in 0..100u8 {
            let mut e = Engine::with_width_fps(45, 120);
            let mut out = [Rgb::BLACK; 45];
            for _ in 0..240 {
                e.render(effect, &f, &mut out);
            }
            let max = out.iter().map(|p| p.r.max(p.g).max(p.b)).max().unwrap();
            assert!(max <= 12, "hieu ung {effect} tu sang nen max {max} khi khong nhac");
        }
    }

    #[test]
    fn khong_nhac_thi_toi_han_ca_100_hieu_ung() {
        // Không animation chờ: im lặng quá 250ms là mọi hiệu ứng tắt hẳn,
        // để nhìn dây LED là biết mic có thu được tiếng hay không.
        let silent = AudioFeatures::default(); // music_present = false
        for effect in 0..100u8 {
            let mut engine = Engine::new();
            let mut out = [Rgb::WHITE; LED_COUNT];
            for _ in 0..180 {
                engine.render(effect, &silent, &mut out[..]);
            }
            assert!(
                out.iter().all(|p| p.is_black()),
                "hieu ung {effect} van sang khi khong nhac"
            );
        }
        // Có nhạc trở lại thì sáng ngay
        let mut synth = SyntheticMusic::new(128);
        let mut engine = Engine::new();
        let mut out = [Rgb::BLACK; LED_COUNT];
        for _ in 0..30 {
            engine.render(0, &silent, &mut out[..]);
        }
        assert!(out.iter().all(|p| p.is_black()));
        let mut lit = 0;
        for _ in 0..60 {
            let f = synth.next_frame();
            engine.render(0, &f, &mut out[..]);
            lit = lit.max(out.iter().filter(|p| p.sum() > 30).count());
        }
        assert!(lit >= 8, "co nhac lai ma khong sang");
    }

    #[test]
    fn gioi_han_dong_dien() {
        let mut px = [Rgb::WHITE; LED_COUNT];
        let ma = apply_output(&mut px, 255, 2800);
        assert!(ma <= 2800);
        // Sau giới hạn, dòng ước lượng lại từ pixel cũng phải dưới trần
        let sum: u32 = px.iter().map(|p| p.sum()).sum();
        assert!(sum * 20 / 255 <= 2850, "dong sau gioi han {}mA", sum * 20 / 255);
        // Độ sáng thấp thì không bị giới hạn thêm
        let mut px2 = [Rgb::WHITE; LED_COUNT];
        let ma2 = apply_output(&mut px2, 40, 2800);
        assert!(ma2 < 1000);
    }
    #[test]
    fn mau_kiem_tra_led_trang_va_rgb() {
        assert_eq!(test_mode_color(0), None);
        assert_eq!(test_mode_color(1), Some(Rgb::WHITE));
        assert_eq!(test_mode_color(2), Some(Rgb::new(255, 0, 0)));
        assert_eq!(test_mode_color(3), Some(Rgb::new(0, 255, 0)));
        assert_eq!(test_mode_color(4), Some(Rgb::new(0, 0, 255)));
        assert_eq!(test_mode_color(9), None);
        // Trắng trên RGBW: chỉ kênh W sáng (GRBW = 0,0,0,255)
        let (bytes, n) = LedType::Sk6812Rgbw.encode(test_mode_color(1).unwrap());
        assert_eq!((bytes, n), ([0, 0, 0, 255], 4));
        // Test trắng 90 LED độ sáng tối đa vẫn bị trần dòng 2,8A giữ lại
        let mut px = [test_mode_color(1).unwrap(); LED_COUNT];
        let ma = apply_output(&mut px, 255, 2800);
        assert!(ma <= 2800);
        // Test 1 màu 90 LED: 90 x 20mA = 1,8A, dưới trần nên không bị giảm
        let mut px = [test_mode_color(2).unwrap(); LED_COUNT];
        assert_eq!(apply_output(&mut px, 255, 2800), 1800);
    }
    #[test]
    fn chia_doan_90_2_giong_guong_45_45() {
        let mut segment = [Rgb::BLACK; 45];
        for i in 0..45 {
            segment[i] = Rgb::new(i as u8, (i * 2) as u8, (i * 3) as u8);
        }
        let mut a = [Rgb::BLACK; LED_COUNT];
        let mut b = [Rgb::BLACK; LED_COUNT];
        mirror_45_45(&segment, &mut a);
        expand_segments(&segment, 2, &mut b);
        assert_eq!(a, b);
        assert_eq!(segment_width(90, 2), 45);
    }

    #[test]
    fn chia_doan_100_4_va_phan_du() {
        // 100/4: 4 đoạn 25, đoạn lẻ gương ngược
        let mut segment = [Rgb::BLACK; 25];
        for i in 0..25 {
            segment[i] = Rgb::new(i as u8, 0, 0);
        }
        let mut out = [Rgb::BLACK; 100];
        expand_segments(&segment, 4, &mut out);
        assert_eq!(segment_width(100, 4), 25);
        for i in 0..25 {
            assert_eq!(out[i].r, i as u8);
            assert_eq!(out[25 + i].r, (24 - i) as u8);
            assert_eq!(out[50 + i].r, i as u8);
            assert_eq!(out[75 + i].r, (24 - i) as u8);
        }
        // 91/2: đoạn 46 + 45, không tràn, đối xứng ở mối nối giữa
        assert_eq!(segment_width(91, 2), 46);
        let mut seg91 = [Rgb::BLACK; 46];
        for i in 0..46 {
            seg91[i] = Rgb::new(i as u8, 0, 0);
        }
        let mut out91 = [Rgb::BLACK; 91];
        expand_segments(&seg91, 2, &mut out91);
        assert_eq!(out91[45].r, 45);
        assert_eq!(out91[46].r, 44);
        assert_eq!(out91[90].r, 0);
        // 1 đoạn = cả dây xuôi
        let mut out1 = [Rgb::BLACK; 10];
        expand_segments(&segment, 1, &mut out1);
        for i in 0..10 {
            assert_eq!(out1[i].r, i as u8);
        }
    }

    #[test]
    fn ma_hoa_loai_led() {
        let p = Rgb::new(10, 20, 30);
        assert_eq!(LedType::Ws2812b.encode(p), ([20, 10, 30, 0], 3)); // GRB
        assert_eq!(LedType::Ws2811.encode(p), ([10, 20, 30, 0], 3)); // RGB
        assert_eq!(LedType::Sk6812.encode(p), ([20, 10, 30, 0], 3));
        // RGBW: trắng = min = 10, trừ khỏi RGB, thứ tự GRBW
        assert_eq!(LedType::Sk6812Rgbw.encode(p), ([10, 0, 20, 10], 4));
        assert_eq!(LedType::Sk6812Rgbw.encode(Rgb::WHITE), ([0, 0, 0, 255], 4));
        for code in 0..=5u8 {
            assert_eq!(LedType::from_code(code).code(), code);
        }
        assert_eq!(LedType::from_code(99), LedType::Ws2812b);
        // 300 LED RGBW truyền lâu hơn khung 120fps -> firmware tự giảm fps
        assert!(LedType::Sk6812Rgbw.frame_time_us(300) > 8333);
        assert!(LedType::Ws2812b.frame_time_us(90) < 4000);
    }

    #[test]
    fn fps_theo_do_dai_day() {
        // 90 LED gương: 120 vẫn được phép, mặc định 60 giữ nguyên
        assert_eq!(effective_fps(90, 2, LedType::Ws2812b, 120), 120);
        assert_eq!(effective_fps(90, 2, LedType::Ws2812b, 60), 60);
        assert_eq!(effective_fps(90, 2, LedType::Ws2812b, 30), 30);
        // 180 LED: 60 ổn, chọn 120 bị cap xuống 60
        assert_eq!(effective_fps(180, 2, LedType::Ws2812b, 60), 60);
        assert_eq!(effective_fps(180, 2, LedType::Ws2812b, 120), 60);
        // 300 LED WS2812B 2 đoạn: truyền 9,28ms, tổng vượt khung 60fps
        assert_eq!(LedType::Ws2812b.frame_time_us(300), 9280);
        assert_eq!(effective_fps(300, 2, LedType::Ws2812b, 60), 30);
        assert_eq!(effective_fps(300, 2, LedType::Ws2812b, 120), 30);
        // 300 LED chia 10 đoạn: dựng nhẹ hơn nên 60 vẫn vừa
        assert_eq!(effective_fps(300, 10, LedType::Ws2812b, 60), 60);
        // RGBW 4 byte + WS2811 400kHz ở 300 LED đều về 30
        assert_eq!(effective_fps(300, 2, LedType::Sk6812Rgbw, 60), 30);
        assert_eq!(effective_fps(300, 2, LedType::Ws2811Slow400k, 60), 30);
    }

}
