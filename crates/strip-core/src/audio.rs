//! Phân tích âm thanh fixed-point cho ESP32-C3 (160 MHz, 1 nhân, không FPU).
//!
//! Thiết kế: mic INMP441 qua I2S, 16 kHz mono. Mỗi khung hình lấy cửa sổ
//! 512 mẫu (32 ms) chồng lấn: bước nhảy ~267 mẫu ở 60 fps, ~133 mẫu ở
//! 120 fps. Phân tích chạy mỗi khung ở cả hai tốc độ (Goertzel đủ rẻ),
//! nhưng mọi hằng số theo thời gian (AGC, làm mượt, refractory beat,
//! lịch sử bass) được scale theo fps để cảm giác nhạc không đổi.
//! Thay vì FFT float, dùng 16 bộ lọc Goertzel tại 16 tần số trung tâm
//! log-scale 50 Hz..7.5 kHz: mỗi bộ ~512 phép nhân-cộng số nguyên
//! => 16*512 = 8192 MAC/khung, ở 160 MHz chỉ ~0.1-0.3 ms. Rẻ hơn FFT
//! 512 điểm float mềm rất nhiều và cho đúng 16 band cần vẽ.
//!
//! Sau Goertzel: nén log (xấp xỉ bằng vị trí bit cao nhất), AGC tự cân
//! bằng độ nhạy, noise gate, làm mượt attack nhanh/release chậm, và
//! phát hiện beat bằng năng lượng bass so với trung bình trượt.

use crate::lut::HANN_512_Q15;
use crate::math::{sin_q15, Rng};

pub const SAMPLE_RATE_HZ: u32 = 16_000;
pub const WINDOW: usize = 512;
pub const BAND_COUNT: usize = 16;

/// Tần số trung tâm 16 band (Hz), log-scale.
pub static BAND_FREQ_HZ: [u16; BAND_COUNT] = [
    50, 70, 100, 140, 200, 280, 400, 560, 800, 1100, 1600, 2200, 3100, 4400, 6000, 7500,
];

/// Hệ số Goertzel 2*cos(2*pi*f/fs) dạng Q14 cho từng band.
static GOERTZEL_COEFF_Q14: [i32; BAND_COUNT] = [
    32762, 32756, 32743, 32718, 32667, 32570, 32365, 31979, 31164, 29758, 26510, 21281, 11342,
    -5126, -23170, -32138,
];

/// Đặc trưng âm thanh của 1 khung hình — đầu vào cho mọi hiệu ứng.
/// Mọi giá trị chuẩn hoá 0..=255.
#[derive(Clone, Copy, Debug, Default)]
pub struct AudioFeatures {
    /// 16 band tần số (thấp -> cao).
    pub bands: [u8; BAND_COUNT],
    /// Năng lượng bass (band 0..3), mid (4..10), treble (11..15).
    pub bass: u8,
    pub mid: u8,
    pub treble: u8,
    /// Âm lượng tổng (RMS đã AGC).
    pub volume: u8,
    /// true đúng khung hình phát hiện beat (kick/trống).
    pub beat: bool,
    /// Cường độ beat 0..=255 (giảm dần sau beat, dùng cho pulse/ripple).
    pub beat_intensity: u8,
    /// Trọng tâm phổ 0..=255 (0 = toàn bass, 255 = toàn treble).
    pub centroid: u8,
    /// Band mạnh nhất 0..15.
    pub dominant_band: u8,
    /// Dạng sóng rút gọn 32 điểm, -128..=127 (cho hiệu ứng waveform).
    pub waveform: [i8; 32],
    /// true nếu bộ lọc chống ồn kết luận đây là nhạc thật.
    /// false -> dây LED tắt hẳn (ồn môi trường/nói chuyện/im lặng).
    pub music_present: bool,
    /// Điểm nhạc 0..=100 của bộ phân loại chống ồn (để xem log/chỉnh).
    pub music_score: u8,
    /// Độ nhạy hiệu dụng sau tự hiệu chuẩn (quanh MIC_SENSITIVITY).
    pub eff_sensitivity: u8,
    /// Nền nhiễu RMS đo được khi không có nhạc.
    pub noise_floor: u16,
}

impl AudioFeatures {
    /// Band nội suy theo vị trí cột x (0..w-1) -> giá trị band tương ứng.
    pub fn band_at(&self, x: usize, w: usize) -> u8 {
        if w <= 1 {
            return self.bands[0];
        }
        let pos = (x * (BAND_COUNT - 1) * 256 / (w - 1)).min((BAND_COUNT - 1) << 8); // Q8
        if pos >= (BAND_COUNT - 1) << 8 {
            return self.bands[BAND_COUNT - 1];
        }
        let i = pos >> 8;
        let frac = (pos & 0xFF) as u32;
        let a = self.bands[i] as u32;
        let b = self.bands[i + 1] as u32;
        ((a * (256 - frac) + b * frac) >> 8) as u8
    }
}

/// Bộ phân tích âm thanh có trạng thái (AGC, làm mượt, lịch sử beat).
pub struct Analyzer {
    /// Độ nhạy người dùng chỉnh: 0..=255, mặc định 128 (=1.0x).
    pub sensitivity: u8,
    /// FPS hiệu dụng hiện tại (60..=120) để scale hằng số thời gian.
    fps: u32,
    /// Tích luỹ bước lịch sử bass: cập nhật 60 lần/giây bất kể fps.
    hist_acc: u32,
    smooth_bands: [u16; BAND_COUNT], // Q8
    agc_peak: u32,                   // đỉnh log-energy theo dõi chậm
    bass_history: [u16; 48],         // ~0.8 giây ở 60 fps
    /// Trung bình dài của năng lượng bass thô (bắt beat theo flux,
    /// vẫn hoạt động khi nhạc rất to làm bass chuẩn hoá bị bão hoà).
    bass_raw_avg: u32,
    bass_hist_idx: usize,
    bass_hist_sum: u32,
    since_beat_frames: u32,
    beat_intensity: u16, // Q8, decay mỗi khung
    dc_offset: i32,      // khử DC của mic (INMP441 có offset nhỏ)
    // --- Bộ phân loại nhạc / ồn môi trường ---
    /// Bật/tắt lọc chống ồn (tắt = chỉ dùng cổng âm lượng như cũ).
    pub noise_filter: bool,
    frame_count: u32,
    rms_mean: u32,
    rms_dev: u32,
    score_q8: u32,
    is_music: bool,
    last_beat_frame: u32,
    beat_intervals: [u32; 4],
    beat_interval_idx: usize,
    beat_interval_count: usize,
    // --- Tự hiệu chuẩn độ nhạy quanh mức gốc ---
    pub auto_calibrate: bool,
    eff_sens_q8: u32,
    noise_floor: u32,
    floor_learned: bool,
    /// Đếm khung liên tiếp điểm nhạc cao (chống vọt điểm thoáng qua).
    music_on_frames: u32,
    sound_latch: bool,
    /// Hồ sơ phổ tiếng ồn theo từng band (trừ phổ kiểu chuyên nghiệp).
    noise_profile: [u32; BAND_COUNT],
    calib_frames: u32,
    residual_ratio: u32,
    residual_peak: u32,
    band_peak: [u32; BAND_COUNT],
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl Analyzer {
    pub fn new() -> Self {
        Analyzer {
            sensitivity: 128,
            fps: 60,
            hist_acc: 0,
            smooth_bands: [0; BAND_COUNT],
            agc_peak: 1 << 12,
            bass_history: [0; 48],
            bass_raw_avg: 0,
            bass_hist_idx: 0,
            bass_hist_sum: 0,
            since_beat_frames: 999,
            beat_intensity: 0,
            dc_offset: 0,
            noise_filter: true,
            frame_count: 0,
            rms_mean: 0,
            rms_dev: 0,
            score_q8: 0,
            is_music: false,
            last_beat_frame: 0,
            beat_intervals: [0; 4],
            beat_interval_idx: 0,
            beat_interval_count: 0,
            auto_calibrate: true,
            eff_sens_q8: 0, // 0 = chưa khởi tạo, lấy theo sensitivity
            noise_floor: 0,
            floor_learned: false,
            music_on_frames: 0,
            sound_latch: false,
            noise_profile: [0; BAND_COUNT],
            calib_frames: 0,
            residual_ratio: 100,
            residual_peak: 100,
            band_peak: [1 << 10; BAND_COUNT],
        }
    }

    /// Đặt fps hiệu dụng (firmware gọi khi fps/hình học đổi).
    /// Đặt độ nhạy gốc mới (panel WiFi): hiệu lực ngay, tự hiệu chuẩn
    /// sẽ trượt quanh mức mới khi học nền nhiễu.
    pub fn set_sensitivity(&mut self, sensitivity: u8) {
        self.sensitivity = sensitivity.max(1);
        self.eff_sens_q8 = (self.sensitivity as u32) << 8;
    }

    pub fn set_frame_rate(&mut self, fps: u32) {
        self.fps = fps.clamp(30, 240);
    }

    pub fn frame_rate(&self) -> u32 {
        self.fps
    }

    /// Phân tích 1 cửa sổ 512 mẫu PCM i16 (mono, 16 kHz).
    /// Gọi 1 lần/khung hình. Chi phí: ~8k MAC + overhead, <0.5 ms trên C3.
    pub fn analyze(&mut self, samples: &[i16; WINDOW]) -> AudioFeatures {
        // 1) Khử DC + RMS + waveform rút gọn
        let mut sum: i64 = 0;
        for &s in samples.iter() {
            sum += s as i64;
        }
        let mean = (sum / WINDOW as i64) as i32;
        // DC tracker chậm để không ăn mất bass 50 Hz (chậm gấp đôi ở 120 fps)
        self.dc_offset += (mean - self.dc_offset) >> if self.fps > 60 { 5 } else { 4 };

        let mut windowed = [0i32; WINDOW];
        let mut energy: i64 = 0;
        let mut zero_crossings: u32 = 0;
        let mut prev_sign = false;
        let mut waveform = [0i8; 32];
        for i in 0..WINDOW {
            let s0 = samples[i] as i32 - self.dc_offset;
            // Nén mềm trên 12000: loa mở quá to làm mic clip thành sóng
            // vuông, hài bậc cao lấn hết các band và hiệu ứng đứng yên.
            // Nén 4:1 phần vượt ngưỡng giữ lại động lực học của nhịp.
            let s = if s0 > 12000 {
                12000 + (s0 - 12000) / 4
            } else if s0 < -12000 {
                -12000 + (s0 + 12000) / 4
            } else {
                s0
            };
            energy += (s as i64) * (s as i64);
            let sign = s >= 0;
            if i > 0 && sign != prev_sign {
                zero_crossings += 1;
            }
            prev_sign = sign;
            windowed[i] = (s * HANN_512_Q15[i] as i32) >> 15;
            if i % 16 == 0 {
                waveform[i / 16] = (s >> 8).clamp(-128, 127) as i8;
            }
        }
        let rms = crate::math::isqrt((energy / WINDOW as i64) as u32);

        // 2) Goertzel 16 band (fixed-point i64 accumulator)
        let mut raw = [0u32; BAND_COUNT];
        let mut max_raw = 1u32;
        for b in 0..BAND_COUNT {
            let coeff = GOERTZEL_COEFF_Q14[b] as i64;
            let mut s1: i64 = 0;
            let mut s2: i64 = 0;
            for &x in windowed.iter() {
                let s0 = x as i64 + ((coeff * s1) >> 14) - s2;
                s2 = s1;
                s1 = s0;
            }
            // power = s1^2 + s2^2 - coeff*s1*s2 ; lấy log2 xấp xỉ
            let power = s1 * s1 + s2 * s2 - (((s1 * s2) >> 14) * coeff);
            let mag = if power > 0 { crate::math::isqrt_u64(power as u64).min(u32::MAX as u64) as u32 } else { 0 };
            raw[b] = mag;
            if mag > max_raw {
                max_raw = mag;
            }
        }

        // 2b) Trừ phổ tiếng ồn: học hồ sơ phổ quạt/điều hoà theo từng
        // band rồi trừ đi, chỉ phần dư (nhạc thật) mới đi tiếp.
        // Min-statistics: hồ sơ ồn bám mức tối thiểu của phổ theo thời
        // gian. Quạt đều -> tối thiểu ≈ mức quạt, trừ sạch. Nhạc ->
        // tối thiểu là khoảng giữa các nhịp, phần nhịp còn nguyên.
        // Xuống nhanh 0,3s, lên chậm 8s và chỉ khi không phải nhạc.
        if self.noise_filter && self.auto_calibrate {
            self.calib_frames += 1;
            let calibrating = self.calib_frames <= self.fps * 8;
            let orig_total: u64 = raw.iter().map(|&v| v as u64).sum::<u64>().max(1);
            let mut res_total: u64 = 0;
            for b in 0..BAND_COUNT {
                if self.calib_frames == 1 {
                    self.noise_profile[b] = raw[b];
                } else if calibrating {
                    // 8 giây đầu: học trung bình phổ ồn phòng (quạt,
                    // điều hoà) bất kể điểm nhạc, đèn tối trong lúc này.
                    let tau = self.fps.max(1) as i64;
                    self.noise_profile[b] = ((self.noise_profile[b] as i64)
                        + (raw[b] as i64 - self.noise_profile[b] as i64) / tau).max(0) as u32;
                } else if self.score_q8 < 50 << 8 {
                    // Sau hiệu chuẩn: bám trung bình chậm 4 giây khi
                    // điểm nhạc thấp, đóng băng khi nhạc đang phát.
                    let tau = (self.fps * 2).max(1) as i64;
                    self.noise_profile[b] = ((self.noise_profile[b] as i64)
                        + (raw[b] as i64 - self.noise_profile[b] as i64) / tau).max(0) as u32;
                }
                // Treble (band 11..15, 2,2-7,5kHz): trừ nhẹ hơn (90%)
                // vì hồ sơ hiss quạt ở treble rất cao, trừ 135% sẽ ăn
                // mất hi-hat/cymbal của nhạc. Sàn phần dư 8% tránh
                // triệt tiêu hoàn toàn tín hiệu thật.
                let sub_pct = if b >= 11 { 90 } else { 135 };
                let resid = raw[b].saturating_sub(self.noise_profile[b] * sub_pct / 100);
                raw[b] = resid.max(raw[b] * 8 / 100);
                res_total += raw[b] as u64;
            }
            self.residual_ratio = (res_total * 100 / orig_total) as u32;
            // Đỉnh phần dư trong ~2 giây: nhạc chỉ bùng phần dư ở nhịp
            // trống, giữa nhịp phần dư gần 0 là bình thường.
            let decay = self.residual_peak * (self.fps * 2 - 1) / (self.fps * 2);
            self.residual_peak = decay.max(self.residual_ratio);
            max_raw = raw.iter().copied().max().unwrap_or(1).max(1);
            if calibrating {
                self.is_music = false;
                self.music_on_frames = 0;
                self.score_q8 = 0;
            }
        }

        // 3) AGC: đỉnh theo dõi chậm (attack nhanh, release rất chậm)
        //    để nhạc nhỏ trong xe vẫn lên full scale, nhạc to không cháy.
        if max_raw > self.agc_peak {
            self.agc_peak = max_raw;
        } else {
            // decay ~0.1%/khung ở 60 fps, nửa tốc độ mỗi khung ở 120 fps
            self.agc_peak -= self.agc_peak >> if self.fps > 60 { 10 } else { 9 };
            if self.agc_peak < (1 << 10) {
                self.agc_peak = 1 << 10;
            }
        }
        if self.eff_sens_q8 == 0 {
            self.eff_sens_q8 = (self.sensitivity as u32) << 8;
        }
        let sens = if self.auto_calibrate {
            (self.eff_sens_q8 >> 8).max(1)
        } else {
            self.sensitivity as u32
        };
        let noise_gate = self.agc_peak / 16 + 96;
        // Cổng âm lượng: cao hơn nền nhiễu đã học 1,5 lần (giới hạn
        // 180..900) để tiếng quạt/điều hoà không qua được cổng.
        let rms_gate = if self.auto_calibrate && self.floor_learned {
            (self.noise_floor * 3 / 2).clamp(180, 900)
        } else {
            220
        };
        // Hysteresis cổng: qua cổng 1,5x nền mới bật, tụt dưới 1,125x
        // nền mới tắt — tránh chớp tắt khi RMS lảng vảng quanh cổng.
        if self.sound_latch {
            if rms < rms_gate * 3 / 4 {
                self.sound_latch = false;
            }
        } else if rms > rms_gate {
            self.sound_latch = true;
        }
        let calibrating = self.noise_filter && self.auto_calibrate && self.calib_frames <= self.fps * 8;
        let sound_present = !calibrating && self.sound_latch && max_raw > noise_gate / 4;

        // 4) Chuẩn hoá log + làm mượt attack/release từng band
        let mut bands = [0u8; BAND_COUNT];
        for b in 0..BAND_COUNT {
            // AGC riêng từng band: treble vốn yếu hơn bass hàng chục lần,
            // chuẩn hoá theo đỉnh chung thì treble luôn về 0. Mỗi band
            // bám đỉnh của chính nó (attack nhanh, decay rất chậm).
            if raw[b] > self.band_peak[b] {
                self.band_peak[b] = raw[b];
            } else {
                self.band_peak[b] -= self.band_peak[b] >> 11;
                if self.band_peak[b] < (1 << 8) {
                    self.band_peak[b] = 1 << 8;
                }
            }
            let v = if raw[b] <= noise_gate / 8 || raw[b] * 64 < max_raw {
                0
            } else {
                // log-scale: tỉ lệ theo đỉnh riêng của band
                let ratio = raw[b] as u64 * 65535 / self.band_peak[b].max(1) as u64;
                // Luỹ thừa 0.75: band yếu không bị đẩy lên gần max như
                // căn bậc hai, phổ giữ được hình dạng khi nhạc rất to.
                let scaled = (crate::math::isqrt_u64(crate::math::isqrt_u64(ratio * ratio * ratio)) / 16) as u32 * sens / 64;
                scaled.min(255)
            };
            let target = (v as u16) << 8;
            let cur = self.smooth_bands[b];
            // Attack 3/4 mỗi khung ở 60 fps -> 1/2 ở 120 fps (cùng hằng số
            // thời gian: 1-(1-3/4)^(60/fps)); release /6 -> /11 tương tự.
            // Nội suy tuyến tính cho fps hiệu dụng ở giữa (vd 112).
            let over = self.fps.saturating_sub(60).min(60);
            let attack_num = 192 - over * 64 / 60; // /256
            let release_div = 6 + over * 5 / 60;
            self.smooth_bands[b] = if target > cur {
                cur + (((target - cur) as u32 * attack_num / 256) as u16)
            } else {
                cur - ((cur - target) / release_div as u16)
            };
            bands[b] = (self.smooth_bands[b] >> 8) as u8;
        }

        // 5) Tổng hợp bass/mid/treble/volume/centroid
        let avg = |lo: usize, hi: usize| -> u8 {
            let s: u32 = bands[lo..hi].iter().map(|&v| v as u32).sum();
            (s / (hi - lo) as u32) as u8
        };
        let bass = avg(0, 4);
        let mid = avg(4, 11);
        // Treble bù x2: năng lượng treble trong nhạc thật luôn thấp
        // hơn bass/mid, bù để hi-hat hiện rõ trên hiệu ứng.
        let treble = (avg(11, 16) as u16 * 2).min(255) as u8;
        let volume = (crate::math::isqrt(rms) * 2 * sens / 128).min(255) as u8;
        let (mut wsum, mut vsum, mut dom, mut domv) = (0u32, 0u32, 0u8, 0u8);
        for (i, &v) in bands.iter().enumerate() {
            wsum += i as u32 * v as u32;
            vsum += v as u32;
            if v > domv {
                domv = v;
                dom = i as u8;
            }
        }
        let centroid = if vsum > 0 { (wsum * 255 / (vsum * 15)) as u8 } else { 128 };

        // 6) Beat: bass hiện tại vượt 1.45x trung bình 0.8s + ngưỡng tuyệt đối,
        //    refractory ~183 ms (11 khung @60 fps, 22 @120) chống bắt trùng kick.
        let hist_avg = (self.bass_hist_sum / 48) as u32;
        self.since_beat_frames += 1;
        let refractory = (11 * self.fps / 60).max(1);
        // Flux bass thô: kick làm năng lượng bass nhảy so với trung bình
        // dài, kể cả khi bass chuẩn hoá đã bão hoà vì loa quá to.
        let bass_raw = (raw[0] as u64 + raw[1] as u64 + raw[2] as u64 + raw[3] as u64) as u32 / 4;
        // Ngưỡng bass scale theo độ nhạy: sens thấp thì bass chuẩn hoá
        // cũng thấp tương ứng, beat vẫn phải bắt được.
        let bass_gate = (50 * sens / 64).max(6) as u8;
        let flux_beat = self.bass_raw_avg > 0
            && bass_raw as u64 > self.bass_raw_avg as u64 * 135 / 100
            && bass > bass_gate;
        let mut beat = false;
        if sound_present
            && self.since_beat_frames >= refractory
            && (((bass as u32) > hist_avg * 145 / 100 + 18 * sens / 128 && bass > bass_gate + bass_gate / 2) || flux_beat)
        {
            beat = true;
            self.since_beat_frames = 0;
            self.beat_intensity = 255 << 8;
        }
        // Cập nhật trung bình bass thô (alpha ~1/48 mỗi khung-60fps)
        if self.bass_raw_avg == 0 {
            self.bass_raw_avg = bass_raw.max(1);
        } else {
            let alpha_div = (48 * self.fps / 60).max(1) as i64;
            self.bass_raw_avg = (self.bass_raw_avg as i64
                + (bass_raw as i64 - self.bass_raw_avg as i64) / alpha_div)
                .max(1) as u32;
        }
        // Cập nhật lịch sử sau khi so sánh (tránh tự so với chính nó), nhưng
        // chỉ 60 lần/giây: 48 ô luôn phủ ~0.8 giây dù chạy 60 hay 120 fps.
        self.hist_acc += 60;
        if self.hist_acc >= self.fps {
            self.hist_acc -= self.fps;
            let old = self.bass_history[self.bass_hist_idx] as u32;
            self.bass_hist_sum = self.bass_hist_sum - old + bass as u32;
            self.bass_history[self.bass_hist_idx] = bass as u16;
            self.bass_hist_idx = (self.bass_hist_idx + 1) % 48;
        }

        // beat_intensity decay ~12%/khung @60 fps -> ~6%/khung @120 fps
        // (225/256 -> 240/256 = căn bậc hai), nội suy cho fps ở giữa.
        let over = self.fps.saturating_sub(60).min(60);
        let decay_num = 225 + over * 15 / 60;
        self.beat_intensity = (self.beat_intensity as u32 * decay_num >> 8) as u16;

        // 7) Phân loại nhạc / ồn môi trường. Nhạc thật có: phổ đỉnh hài
        // (không phẳng như ồn trắng/giao thông), có bass, năng lượng
        // biến thiên theo nhịp/phách (không đều đều như quạt/điều hoà)
        // và beat lặp đều. Nói chuyện: hài + biến thiên nhưng ít bass
        // và không có beat đều. Chấm điểm 0..100, làm mượt ~0,7 giây,
        // bật khi >= 46 bền vững 0,75s / tắt <= 40 để không nhấp nháy.
        self.frame_count += 1;
        if beat {
            let interval = self.frame_count.saturating_sub(self.last_beat_frame);
            if self.last_beat_frame > 0 && interval > self.fps / 4 && interval < self.fps * 2 {
                self.beat_intervals[self.beat_interval_idx] = interval;
                self.beat_interval_idx = (self.beat_interval_idx + 1) % 4;
                self.beat_interval_count = (self.beat_interval_count + 1).min(4);
            }
            self.last_beat_frame = self.frame_count;
        }
        // Biến thiên năng lượng: độ lệch RMS so với trung bình ~2 giây.
        let rms_u = rms;
        if self.rms_mean == 0 {
            self.rms_mean = rms_u.max(1);
        }
        let dev = rms_u.abs_diff(self.rms_mean);
        let a_mean = (self.fps * 2).max(1);
        self.rms_mean = ((self.rms_mean as i64)
            + (rms_u as i64 - self.rms_mean as i64) / a_mean as i64).max(1) as u32;
        self.rms_dev = ((self.rms_dev as i64)
            + (dev as i64 - self.rms_dev as i64) / a_mean as i64).max(0) as u32;

        let score: u32 = if !sound_present {
            0
        } else {
            let total: u64 = raw.iter().map(|&v| v as u64).sum::<u64>().max(1);
            // Tính hài: đỉnh phổ so với trung bình (ồn phẳng ~1, nhạc >2)
            let peak_ratio_q8 = max_raw as u64 * 16 * 256 / total; // 256 = phẳng
            let tonal = ((peak_ratio_q8.saturating_sub(256)) * 25 / 512).min(25) as u32;
            // Tỉ lệ bass trong tổng phổ
            let bass_share = bass_raw as u64 * 4 * 100 / total;
            let bass_pts = (bass_share * 20 / 35).min(20) as u32;
            // Biến thiên năng lượng (quạt đều -> ~0, nhạc -> cao)
            let modulation = self.rms_dev * 100 / self.rms_mean.max(1);
            let mod_pts = (modulation * 20 / 25).min(20);
            // Beat đều: khoảng cách các beat gần nhất ít lệch nhau
            let beat_pts = if self.beat_interval_count >= 3 {
                let iv = &self.beat_intervals[..self.beat_interval_count];
                let mean = iv.iter().sum::<u32>() / iv.len() as u32;
                let spread = iv.iter().map(|&v| v.abs_diff(mean)).max().unwrap_or(0);
                if mean > 0 && spread * 100 / mean < 25 { 45 }
                else if mean > 0 && spread * 100 / mean < 45 { 30 }
                else { 10 }
            } else if self.beat_interval_count >= 1
                && self.frame_count.saturating_sub(self.last_beat_frame) < self.fps * 3 / 2 {
                18
            } else {
                0
            };
            let mut total_pts = tonal + bass_pts + mod_pts + beat_pts;
            // Tiếng quạt/điều hoà: năng lượng gần như đều đều trong
            // nhiều giây và không có beat đều thật -> chặn trần 44,
            // dưới ngưỡng bật nhạc dù hài/bass có cao.
            if modulation < 15 && beat_pts < 45 {
                total_pts = total_pts.min(44);
            }
            // Phần dư sau trừ phổ < 30% tổng: gần như toàn tiếng ồn
            // đã học (quạt/điều hoà), không phải nhạc.
            if self.noise_filter && self.auto_calibrate && self.residual_peak < 45 {
                total_pts = total_pts.min(40);
            }
            // Ồn trắng/xì có tần suất qua điểm 0 rất cao (>25% mẫu),
            // nhạc và giọng nói thấp hơn hẳn: chặn trần điểm.
            if zero_crossings > WINDOW as u32 / 4 {
                total_pts.min(30)
            } else {
                total_pts
            }
        };
        // Làm mượt điểm: lên nhanh (~0,5s) khi nhạc vào, xuống chậm
        // (~1,5s) để đoạn lặng ngắn trong bài không tắt đèn.
        let target = score << 8;
        let tau_frames = if target > self.score_q8 { self.fps / 8 } else { self.fps * 2 }.max(1);
        self.score_q8 = ((self.score_q8 as i64)
            + (target as i64 - self.score_q8 as i64) / tau_frames as i64).max(0) as u32;
        let score_smooth = ((self.score_q8 >> 8) as u32).min(100) as u8;
        if self.is_music {
            if score_smooth <= 32 {
                self.is_music = false;
                self.music_on_frames = 0;
            }
        } else if score_smooth >= 48 {
            // Phải giữ điểm >=46 bền vững 0,75 giây mới coi là nhạc
            // tiếng quạt thỉnh thoảng vọt điểm 54 thoáng qua sẽ bị loại.
            self.music_on_frames += 1;
            if self.music_on_frames >= self.fps * 2 / 3 {
                self.is_music = true;
            }
        } else {
            // Bộ đếm rò: điểm nhạc thật dao động theo nhịp, tụt ngắn
            // không xoá hết tiến trình xác nhận.
            self.music_on_frames = self.music_on_frames.saturating_sub(2);
        }
        let music_present = if self.noise_filter {
            self.is_music && sound_present
        } else {
            sound_present
        };

        // Tự hiệu chuẩn: CHỈ học khi không phải nhạc và điểm nhạc thấp
        // (tránh học nhầm lúc nhạc mới vào). Khi nhạc phát, đóng băng
        // hoàn toàn để độ sáng không "thở" theo độ nhạy.
        if self.auto_calibrate && !self.is_music && (score_smooth < 35 || self.calib_frames <= self.fps * 8) {
            if !self.floor_learned {
                self.noise_floor = rms;
                self.floor_learned = true;
            } else {
                // Nền ồn bám mức cao: lên nhanh 2 giây, xuống rất chậm
                // 60 giây, tránh nền tụt thấp dần làm cổng yếu đi.
                let tau = if rms > self.noise_floor {
                    (self.fps * 2).max(1)
                } else {
                    self.fps * 60
                } as i64;
                self.noise_floor = ((self.noise_floor as i64)
                    + (rms as i64 - self.noise_floor as i64) / tau).max(0) as u32;
            }
            // Phòng yên (nền thấp) -> nhạy hơn; phòng ồn -> kém nhạy.
            // Giới hạn 0,6x..1,6x mức gốc: gốc 20 -> 12..32.
            let base = self.sensitivity as u32;
            let target = if self.noise_floor <= 80 {
                base * 16 / 10
            } else if self.noise_floor >= 500 {
                base * 6 / 10
            } else {
                // Nội suy tuyến tính giữa hai mốc trên
                let hi = base * 16 / 10;
                let lo = base * 6 / 10;
                hi - (hi - lo) * (self.noise_floor - 80) / 420
            }
            .clamp((base * 6 / 10).max(1), base * 16 / 10);
            // Trượt rất chậm (~5 giây) về mục tiêu, không nhảy bậc.
            let tau = (self.fps * 5).max(1) as i64;
            self.eff_sens_q8 = ((self.eff_sens_q8 as i64)
                + ((target << 8) as i64 - self.eff_sens_q8 as i64) / tau).max(256) as u32;
        }

        AudioFeatures {
            bands,
            bass,
            mid,
            treble,
            volume: if music_present { volume } else { volume / 4 },
            beat,
            beat_intensity: (self.beat_intensity >> 8) as u8,
            centroid,
            dominant_band: dom,
            waveform,
            music_present,
            music_score: score_smooth,
            eff_sensitivity: sens.min(255) as u8,
            noise_floor: self.noise_floor.min(65535) as u16,
        }
    }
}

/// Nguồn nhạc giả lập cho test bench / simulator (không cần mic):
/// kick 128 BPM + bassline + hi-hat, sinh thẳng AudioFeatures.
/// Firmware dùng chế độ này khi bật "test mode" để kiểm tra LED trên bàn.
pub struct SyntheticMusic {
    pub bpm: u32,
    fps: u32,
    frame: u32,
    rng: Rng,
    band_env: [u16; BAND_COUNT],
}

impl SyntheticMusic {
    pub fn new(bpm: u32) -> Self {
        SyntheticMusic { bpm, fps: 60, frame: 0, rng: Rng::new(0xC0FFEE), band_env: [0; BAND_COUNT] }
    }

    /// Đặt fps hiệu dụng để nhịp BPM đúng ở cả 60 lẫn 120 fps.
    pub fn set_frame_rate(&mut self, fps: u32) {
        self.fps = fps.clamp(30, 240);
    }

    /// Sinh features cho khung hình tiếp theo ở fps đã đặt.
    pub fn next_frame(&mut self) -> AudioFeatures {
        let frames_per_beat = (self.fps * 60 / self.bpm.max(1)).max(1);
        // Thời gian quy về khung 60 fps cho các sóng sin/melody theo thời gian.
        let t60 = self.frame * 60 / self.fps;
        let phase = self.frame % frames_per_beat;
        let beat = phase == 0;
        let bar_phase = (self.frame / frames_per_beat) % 4;
        self.frame += 1;

        // Kick: bass bùng ở đầu beat rồi decay; hat ở nửa beat; snare beat 2,4
        if beat {
            for b in 0..4 {
                self.band_env[b] = 255 - b as u16 * 18;
            }
            if bar_phase == 1 || bar_phase == 3 {
                for b in 5..11 {
                    self.band_env[b] = 190;
                }
            }
        }
        if phase == frames_per_beat / 2 {
            for b in 11..16 {
                self.band_env[b] = 170;
            }
        }
        // Melody chạy sin qua các band mid
        let mel = ((sin_q15((t60 * 2) as u8) >> 9) + 64).clamp(0, 127) as usize;
        let mel_band = 4 + mel * 8 / 128;
        if self.frame % (7 * self.fps / 60).max(1) == 0 {
            self.band_env[mel_band.min(15)] = 200;
        }

        let mut bands = [0u8; BAND_COUNT];
        for b in 0..BAND_COUNT {
            // nền nhạc + nhiễu nhẹ để cột không chết cứng
            let floor = 38 + (self.rng.next_u8() % 26) as u16;
            let v = self.band_env[b].max(floor);
            bands[b] = v.min(255) as u8;
            // decay ~9%/khung @60 fps -> ~5%/khung @120 (232 -> 244 = sqrt)
            let over = self.fps.saturating_sub(60).min(60);
            self.band_env[b] = self.band_env[b] * (232 + over * 12 / 60) as u16 >> 8;
        }
        let avg = |lo: usize, hi: usize| -> u8 {
            (bands[lo..hi].iter().map(|&v| v as u32).sum::<u32>() / (hi - lo) as u32) as u8
        };
        let mut waveform = [0i8; 32];
        for (i, w) in waveform.iter_mut().enumerate() {
            let a = ((t60 * 3 + i as u32 * 8) & 0xFF) as u8;
            *w = ((sin_q15(a) >> 8) * (60 + bands[1] as i32) >> 8).clamp(-128, 127) as i8;
        }
        AudioFeatures {
            bands,
            bass: avg(0, 4),
            mid: avg(4, 11),
            treble: avg(11, 16),
            volume: avg(0, 16),
            beat,
            beat_intensity: if beat { 255 } else { (255u32.saturating_sub(phase * 22 * 60 / self.fps)).min(255) as u8 },
            centroid: 90 + ((sin_q15((t60) as u8) >> 10) as i32 + 32) as u8,
            dominant_band: if beat { 1 } else { mel_band as u8 },
            waveform,
            music_present: true,
            music_score: 100,
            eff_sensitivity: 20,
            noise_floor: 0,
        }
    }

    /// Sinh 512 mẫu PCM giả (kick + tone) để test Analyzer đầu-cuối.
    pub fn next_samples(&mut self, out: &mut [i16; WINDOW]) {
        let f = self.next_frame();
        for i in 0..WINDOW {
            let t = (self.frame * WINDOW as u32 + i as u32) as u32;
            // 60 Hz kick + 440 Hz tone, biên độ theo bass
            let a1 = ((t.wrapping_mul(60 * 256) / SAMPLE_RATE_HZ) & 0xFF) as u8;
            let a2 = ((t.wrapping_mul(440 * 256) / SAMPLE_RATE_HZ) & 0xFF) as u8;
            let s = (sin_q15(a1) * f.bass as i32 >> 9) + (sin_q15(a2) * 40 >> 9);
            out[i] = s.clamp(-32768, 32767) as i16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq_hz: u32, amp: i32, phase0: u32) -> [i16; WINDOW] {
        let mut out = [0i16; WINDOW];
        for i in 0..WINDOW {
            let a = (((phase0 + i as u32) as u64 * freq_hz as u64 * 256 / SAMPLE_RATE_HZ as u64) & 0xFF) as u8;
            out[i] = (sin_q15(a) * amp >> 15).clamp(-32768, 32767) as i16;
        }
        out
    }

    #[test]
    fn im_lang_thi_khong_co_nhac() {
        let mut an = Analyzer::new();
        let f = an.analyze(&[0i16; WINDOW]);
        assert!(!f.music_present);
        assert!(!f.beat);
        assert!(f.bands.iter().all(|&b| b < 20));
    }

    #[test]
    fn on_phong_nho_khong_tinh_la_nhac() {
        // Tiếng ồn phòng biên độ ~250 (quạt, âm nền) không được kích hoạt đèn
        let mut an = Analyzer::new();
        an.sensitivity = 85;
        let mut f = AudioFeatures::default();
        for k in 0..60 {
            f = an.analyze(&sine(120, 250, k * 267));
        }
        assert!(!f.music_present, "on nho phai coi la im lang");
    }

    #[test]
    fn sine_100hz_len_band_bass() {
        let mut an = Analyzer::new();
        an.noise_filter = false; // test này chỉ kiểm tra band, không kiểm tra lọc ồn
        let mut f = AudioFeatures::default();
        for k in 0..30 {
            f = an.analyze(&sine(100, 20000, k * 267));
        }
        assert!(f.music_present);
        assert!(f.bass > f.treble + 40, "bass={} treble={}", f.bass, f.treble);
        assert!(f.dominant_band <= 3);
    }

    #[test]
    fn sine_6khz_len_band_treble() {
        let mut an = Analyzer::new();
        an.auto_calibrate = false;
        let mut f = AudioFeatures::default();
        for k in 0..30 {
            f = an.analyze(&sine(6000, 20000, k * 267));
        }
        assert!(f.treble > f.bass + 40, "bass={} treble={}", f.bass, f.treble);
        assert!(f.centroid > 180);
    }

    #[test]
    fn agc_nhac_nho_van_len() {
        let mut an = Analyzer::new();
        an.auto_calibrate = false;
        let mut f = AudioFeatures::default();
        for k in 0..60 {
            f = an.analyze(&sine(100, 900, k * 267)); // rất nhỏ
        }
        assert!(f.bass > 80, "AGC phải khuếch đại tín hiệu nhỏ, bass={}", f.bass);
    }

    #[test]
    fn beat_bat_duoc_kick() {
        let mut an = Analyzer::new();
        an.auto_calibrate = false;
        let mut beats = 0;
        // 3 giây: nền nhỏ + kick 100Hz mạnh mỗi 28 khung (~128 BPM)
        for frame in 0..180u32 {
            let amp = if frame % 28 < 3 { 26000 } else { 2500 };
            let f = an.analyze(&sine(100, amp, frame * 267));
            if f.beat {
                beats += 1;
            }
        }
        assert!(beats >= 3, "phải bắt được ít nhất 3 beat, được {beats}");
    }

    #[test]
    fn synthetic_music_co_beat_va_band() {
        let mut s = SyntheticMusic::new(128);
        let mut beats = 0;
        let mut max_bass = 0u8;
        for _ in 0..240 {
            let f = s.next_frame();
            if f.beat {
                beats += 1;
            }
            max_bass = max_bass.max(f.bass);
            assert!(f.music_present);
        }
        assert!(beats >= 6 && beats <= 10, "128BPM/4s ~8 beat, được {beats}");
        assert!(max_bass > 150);
    }

    #[test]
    fn band_at_noi_suy() {
        let mut f = AudioFeatures::default();
        for i in 0..16 {
            f.bands[i] = (i * 17) as u8;
        }
        assert_eq!(f.band_at(0, 32), 0);
        assert_eq!(f.band_at(31, 32), 255);
        assert!(f.band_at(16, 32) > 60);
    }

    #[test]
    fn synthetic_120fps_van_dung_bpm() {
        // 128 BPM trong 4 giây = ~8.5 beat dù 60 hay 120 fps.
        for fps in [60u32, 120] {
            let mut s = SyntheticMusic::new(128);
            s.set_frame_rate(fps);
            let mut beats = 0;
            for _ in 0..fps * 4 {
                if s.next_frame().beat {
                    beats += 1;
                }
            }
            assert!((7..=10).contains(&beats), "fps {fps}: {beats} beat/4s");
        }
    }

    #[test]
    fn do_nhay_20_van_bat_beat() {
        let mut an = Analyzer::new();
        an.auto_calibrate = false;
        an.set_frame_rate(120);
        an.sensitivity = 20;
        let mut beats = 0;
        for frame in 0..360u32 {
            let amp = if frame % 60 < 6 { 26000 } else { 4000 };
            let f = an.analyze(&sine(100, amp, frame * 133));
            if f.beat {
                beats += 1;
            }
        }
        assert!(beats >= 3, "sens 20 van phai bat beat, duoc {beats}");
    }

    #[test]
    fn loa_qua_to_clip_van_bat_beat() {
        // Nền đã rất to (amp 20000) + kick clip cứng (amp 60000 bị kẹp
        // thành sóng vuông): vẫn phải bắt được beat, volume không ghim
        // 255 liên tục và không phải mọi band đều max.
        let mut an = Analyzer::new();
        an.auto_calibrate = false;
        an.set_frame_rate(120);
        an.sensitivity = 130;
        let mut beats = 0;
        let mut vol_max_frames = 0;
        let mut all_band_max_frames = 0;
        for frame in 0..360u32 {
            let amp = if frame % 60 < 6 { 60000 } else { 20000 };
            let f = an.analyze(&sine(100, amp, frame * 133));
            if f.beat {
                beats += 1;
            }
            if f.volume == 255 {
                vol_max_frames += 1;
            }
            if f.bands.iter().all(|&b| b > 200) {
                all_band_max_frames += 1;
            }
        }
        assert!(beats >= 3, "loa to van phai bat beat, duoc {beats}");
        assert!(vol_max_frames < 180, "volume ghim 255 qua nhieu: {vol_max_frames}");
        assert!(all_band_max_frames < 180, "moi band max qua nhieu: {all_band_max_frames}");
    }

    fn noise_samples(rng: &mut Rng, amp: i32) -> [i16; WINDOW] {
        let mut out = [0i16; WINDOW];
        for v in out.iter_mut() {
            *v = ((rng.next_u8() as i32 - 128) * amp / 128).clamp(-32768, 32767) as i16;
        }
        out
    }

    #[test]
    fn on_trang_to_khong_phai_nhac() {
        // Ồn trắng lớn (giao thông, mưa, xì): phổ phẳng, không beat đều
        let mut an = Analyzer::new();
        an.set_frame_rate(120);
        an.sensitivity = 20;
        let mut rng = Rng::new(42);
        let mut music_frames = 0;
        for _ in 0..600 {
            if an.analyze(&noise_samples(&mut rng, 20000)).music_present {
                music_frames += 1;
            }
        }
        assert!(music_frames < 60, "on trang bi coi la nhac {music_frames} khung");
    }

    #[test]
    fn tieng_quat_deu_khong_phai_nhac() {
        // Tiếng ù quạt/điều hoà: tone trầm đều đều, không biến thiên, không beat
        let mut an = Analyzer::new();
        an.set_frame_rate(120);
        an.sensitivity = 20;
        let mut music_frames = 0;
        for k in 0..600u32 {
            if an.analyze(&sine(120, 12000, k * 133)).music_present {
                music_frames += 1;
            }
        }
        assert!(music_frames < 60, "tieng quat bi coi la nhac {music_frames} khung");
    }

    #[test]
    fn nhac_co_beat_duoc_nhan_la_nhac() {
        // Nhạc: kick bass đều 120 BPM + giai điệu đổi nốt + nền tone
        let mut an = Analyzer::new();
        an.set_frame_rate(120);
        an.sensitivity = 20;
        for _ in 0..1080 {
            an.analyze(&[0i16; WINDOW]);
        }
        let mut music_frames = 0;
        for frame in 0..720u32 {
            let amp = if frame % 60 < 8 { 26000 } else { 5000 };
            let kick = sine(90, amp, frame * 133);
            let note = [440, 554, 659, 880][(frame / 60 % 4) as usize];
            let mel = sine(note, 9000, frame * 133);
            let mut samples = [0i16; WINDOW];
            for i in 0..WINDOW {
                samples[i] = (kick[i] as i32 + mel[i] as i32).clamp(-32768, 32767) as i16;
            }
            if an.analyze(&samples).music_present {
                music_frames += 1;
            }
        }
        assert!(music_frames > 240, "nhac that chi duoc nhan {music_frames}/720 khung");
    }

    #[test]
    fn quat_may_tinh_on_to_khong_lam_den_chop() {
        // Mô phỏng quạt máy tính gần mic + điều hoà: ồn băng rộng lớn,
        // biên độ phập phồng chậm, nền RMS cao như log thật của Việt
        // (nen on 570-740, diem nhac vot 54).
        let mut an = Analyzer::new();
        an.set_frame_rate(120);
        an.sensitivity = 20;
        let mut rng = Rng::new(7);
        let mut music_frames = 0;
        for frame in 0..3600u32 {
            // Biên độ dao động chậm +-40% chu kỳ ~4 giây
            let a = ((frame * 256 / 480) & 0xFF) as u8;
            let amp = 14000 + (sin_q15(a) * 10000 >> 15);
            let mut samples = noise_samples(&mut rng, amp);
            // Cộng tiếng ù trầm của quạt/điều hoà
            let hum = sine(110, 5000, frame * 133);
            for i in 0..WINDOW {
                samples[i] = (samples[i] as i32 + hum[i] as i32).clamp(-32768, 32767) as i16;
            }
            if an.analyze(&samples).music_present {
                music_frames += 1;
            }
        }
        assert!(music_frames < 120, "quat may tinh lam den sang {music_frames}/3600 khung");
    }

    #[test]
    fn nhac_tren_nen_quat_van_duoc_nhan() {
        // Học hồ sơ quạt 5 giây, sau đó nhạc kick phát trên nền quạt:
        // trừ phổ xong phần nhạc còn lại phải được nhận là nhạc.
        let mut an = Analyzer::new();
        an.set_frame_rate(120);
        an.sensitivity = 20;
        let mut rng = Rng::new(11);
        for frame in 0..1200u32 {
            let mut samples = noise_samples(&mut rng, 12000);
            let hum = sine(110, 5000, frame * 133);
            for i in 0..WINDOW {
                samples[i] = (samples[i] as i32 + hum[i] as i32).clamp(-32768, 32767) as i16;
            }
            an.analyze(&samples);
        }
        let mut music_frames = 0;
        for frame in 0..720u32 {
            let mut samples = noise_samples(&mut rng, 12000);
            let hum = sine(110, 5000, frame * 133);
            let kick_amp = if frame % 60 < 8 { 28000 } else { 6000 };
            let kick = sine(90, kick_amp, frame * 133);
            for i in 0..WINDOW {
                samples[i] = (samples[i] as i32 + hum[i] as i32 + kick[i] as i32)
                    .clamp(-32768, 32767) as i16;
            }
            if an.analyze(&samples).music_present {
                music_frames += 1;
            }
        }
        assert!(music_frames > 240, "nhac tren nen quat chi duoc nhan {music_frames}/720 khung");
    }

    #[test]
    fn tu_hieu_chuan_phong_on_giam_do_nhay_phong_yen_tang() {
        // Phòng ồn: tiếng ù quạt RMS cao -> độ nhạy hiệu dụng giảm dưới 20
        let mut an = Analyzer::new();
        an.set_frame_rate(120);
        an.sensitivity = 20;
        let mut f = AudioFeatures::default();
        for k in 0..2400u32 {
            f = an.analyze(&sine(120, 900, k * 133));
        }
        assert!(f.noise_floor > 300, "nen nhieu phai do duoc, duoc {}", f.noise_floor);
        assert!(f.eff_sensitivity < 20, "phong on phai giam do nhay, duoc {}", f.eff_sensitivity);
        assert!(f.eff_sensitivity >= 12, "khong duoc giam duoi 12");
        // Phòng yên: gần im lặng -> độ nhạy tăng trên 20, trần 32
        let mut an2 = Analyzer::new();
        an2.set_frame_rate(120);
        an2.sensitivity = 20;
        let mut f2 = AudioFeatures::default();
        for k in 0..2400u32 {
            f2 = an2.analyze(&sine(120, 60, k * 133));
        }
        assert!(f2.eff_sensitivity > 20, "phong yen phai tang do nhay, duoc {}", f2.eff_sensitivity);
        assert!(f2.eff_sensitivity <= 32, "khong duoc vuot 32");
    }

    #[test]
    fn tu_hieu_chuan_dong_bang_khi_co_nhac() {
        let mut an = Analyzer::new();
        an.set_frame_rate(120);
        an.sensitivity = 20;
        // Học nền phòng yên trước
        for k in 0..1200u32 {
            an.analyze(&sine(120, 60, k * 133));
        }
        // Nhạc vào: độ nhạy phải đứng yên trong lúc nhạc phát
        let mut sens_at_music = 0u8;
        let mut sens_later = 0u8;
        for frame in 0..720u32 {
            let amp = if frame % 60 < 8 { 26000 } else { 5000 };
            let f = an.analyze(&sine(90, amp, frame * 133));
            if f.music_present && sens_at_music == 0 {
                sens_at_music = f.eff_sensitivity;
            }
            if f.music_present {
                sens_later = f.eff_sensitivity;
            }
        }
        assert!(sens_at_music > 0, "nhac phai duoc nhan");
        assert_eq!(sens_at_music, sens_later, "do nhay phai dong bang khi co nhac");
    }

    #[test]
    fn analyzer_120fps_beat_va_decay_theo_thoi_gian() {
        // Kick mỗi 0.5 giây: ở 120 fps là mỗi 60 khung, vẫn bắt được beat
        // và beat_intensity sau ~0.25 giây giảm tương đương bản 60 fps.
        let mut an = Analyzer::new();
        an.auto_calibrate = false;
        an.set_frame_rate(120);
        let mut beats = 0;
        let mut intensity_after = 0u8;
        for frame in 0..360u32 {
            let amp = if frame % 60 < 6 { 26000 } else { 2500 };
            let f = an.analyze(&sine(100, amp, frame * 133));
            if f.beat {
                beats += 1;
                intensity_after = f.beat_intensity;
            }
        }
        assert!(beats >= 3, "120 fps phải bắt beat, được {beats}");
        assert!(intensity_after > 150);
    }
}
