//! Máy trạng thái điều khiển bằng 1 nút bấm.
//! Tác giả: LE HOANG VIET
//!
//! Quy ước:
//! - Bấm ngắn 1 lần: chuyển sang hiệu ứng tiếp theo (99 -> 0). Để phân
//!   biệt với bấm đúp, lệnh chuyển chờ thêm 350 ms sau khi nhả nút xem
//!   có cú bấm thứ hai không, rồi mới thực hiện.
//! - Bấm đúp (2 lần bấm ngắn, lần thứ hai bắt đầu trong vòng 350 ms sau
//!   khi nhả lần đầu): lùi về hiệu ứng trước (0 -> 99).
//! - Giữ chặt đủ 2 giây: bật/tắt chế độ tự động chuyển hiệu ứng.
//!   Sự kiện kích hoạt ngay khi đủ 2 giây (không chờ nhả nút) để người
//!   dùng thấy phản hồi, và lần nhả nút sau đó KHÔNG tính là bấm ngắn.
//! - Chế độ tự động DJ: nghe năng lượng nhạc để chọn họ hiệu ứng hợp
//!   đoạn nhạc (êm -> noise/sine sóng, bùng nổ -> confetti/BPM/beat),
//!   ở mỗi hiệu ứng tối thiểu 12 giây, tối đa 30 giây, chuyển cảnh
//!   canh đúng nhịp beat và crossfade mượt ở tầng hiệu ứng. Bấm ngắn
//!   khi đang tự động vẫn chuyển ngay và DJ đếm lại từ lúc bấm.
//!
//! Chống rung phím (debounce) 30 ms: tín hiệu thô phải ổn định 30 ms
//! mới được công nhận, nên một lần bấm chỉ tính một lần.

use crate::effects::EFFECT_COUNT;

/// Giữ nút bao lâu thì coi là giữ dài (ms).
pub const LONG_PRESS_MS: u64 = 2_000;
/// DJ: thời gian tối thiểu ở một hiệu ứng trước khi được chuyển (ms).
pub const DJ_MIN_DWELL_MS: u64 = 12_000;
/// DJ: thời gian tối đa ở một hiệu ứng, quá là chuyển dù nhạc không đổi (ms).
pub const DJ_MAX_DWELL_MS: u64 = 30_000;
/// Thời gian chống rung phím (ms).
pub const DEBOUNCE_MS: u64 = 30;
/// Cửa sổ chờ bấm đúp (ms): cú bấm thứ hai phải bắt đầu trong khoảng
/// này sau khi nhả cú bấm đầu tiên. Bấm đơn chuyển hiệu ứng sau khi
/// hết cửa sổ này mà không có cú bấm thứ hai.
pub const DOUBLE_PRESS_MS: u64 = 350;

/// Sự kiện điều khiển phát ra cho firmware xử lý (đổi hiệu ứng, lưu flash,
/// nháy đèn báo...).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlEvent {
    /// Chuyển hiệu ứng do bấm ngắn. `effect` là hiệu ứng mới.
    NextEffect { effect: u8 },
    /// Lùi hiệu ứng do bấm đúp. `effect` là hiệu ứng mới.
    PrevEffect { effect: u8 },
    /// DJ tự động chuyển hiệu ứng theo đoạn nhạc.
    AutoNextEffect { effect: u8 },
    /// Vừa bật/tắt chế độ tự động do giữ nút 2 giây.
    AutoToggled { auto: bool },
}

/// Trạng thái điều khiển: hiệu ứng hiện tại + chế độ tự động + nút bấm.
pub struct Controller {
    pub effect: u8,
    pub auto: bool,
    /// Mốc thời gian (ms) của lần chuyển hiệu ứng gần nhất — gốc đếm DJ.
    last_change_ms: u64,
    // --- DJ tự động ---
    /// Năng lượng nhạc trung bình chậm (~4 giây) và nhanh (~0,4 giây), Q8.
    dj_energy_slow: u32,
    dj_energy_fast: u32,
    dj_last_tick_ms: u64,
    /// Tâm trạng nhạc lúc bắt đầu hiệu ứng hiện tại (0 êm, 1 vừa, 2 bùng nổ).
    dj_mood_at_start: u8,
    /// Đã quyết định chuyển, chờ beat tiếp theo (hạn chót ms).
    dj_pending_deadline: Option<u64>,
    dj_rng: u32,
    dj_warmed: bool,
    // --- chống rung ---
    raw_down: bool,
    raw_since_ms: u64,
    stable_down: bool,
    // --- lần bấm hiện tại ---
    down_since_ms: u64,
    long_fired: bool,
    // --- bấm đúp ---
    /// Hạn chót chờ cú bấm thứ hai của một lần bấm ngắn vừa nhả.
    pending_single_deadline: Option<u64>,
    /// Lần bấm đang diễn ra là cú thứ hai của một lần bấm đúp.
    second_press: bool,
}

impl Controller {
    /// `now_ms`: thời gian hiện tại (ms từ lúc khởi động). Nếu khôi phục
    /// từ flash với `auto = true`, DJ bắt đầu đếm từ lúc bật máy.
    pub fn new(effect: u8, auto: bool, now_ms: u64) -> Self {
        Controller {
            effect: effect % EFFECT_COUNT as u8,
            auto,
            last_change_ms: now_ms,
            dj_energy_slow: 0,
            dj_energy_fast: 0,
            dj_last_tick_ms: now_ms,
            dj_mood_at_start: 1,
            dj_pending_deadline: None,
            dj_rng: 0x4C56_4456, // "LVDJ"
            dj_warmed: false,
            raw_down: false,
            raw_since_ms: now_ms,
            stable_down: false,
            down_since_ms: now_ms,
            long_fired: false,
            pending_single_deadline: None,
            second_press: false,
        }
    }

    /// Đặt hiệu ứng trực tiếp (panel WiFi). DJ đếm lại từ lúc đặt.
    pub fn set_effect(&mut self, effect: u8, now_ms: u64) {
        self.effect = effect % EFFECT_COUNT as u8;
        self.last_change_ms = now_ms;
        self.dj_pending_deadline = None;
        self.pending_single_deadline = None;
        self.dj_mood_at_start = Self::dj_mood(self.dj_energy_slow >> 8);
    }

    /// Bật/tắt DJ trực tiếp (panel WiFi).
    pub fn set_auto(&mut self, auto: bool, now_ms: u64) {
        self.auto = auto;
        self.last_change_ms = now_ms;
        self.dj_pending_deadline = None;
    }

    fn advance(&mut self, now_ms: u64) {
        self.effect = (self.effect + 1) % EFFECT_COUNT as u8;
        self.last_change_ms = now_ms;
        self.dj_pending_deadline = None;
        self.dj_mood_at_start = Self::dj_mood(self.dj_energy_slow >> 8);
    }

    fn retreat(&mut self, now_ms: u64) {
        self.effect = (self.effect + EFFECT_COUNT as u8 - 1) % EFFECT_COUNT as u8;
        self.last_change_ms = now_ms;
        self.dj_pending_deadline = None;
        self.dj_mood_at_start = Self::dj_mood(self.dj_energy_slow >> 8);
    }

    /// Gọi mỗi khung hình (60 lần/giây) với trạng thái nút thô
    /// (`true` = đang bấm, tức chân GPIO đang ở mức thấp).
    /// Trả về tối đa 1 sự kiện mỗi lần gọi.
    pub fn update(&mut self, now_ms: u64, raw_down: bool) -> Option<ControlEvent> {
        // 1) Chống rung: ghi nhận khi tín hiệu thô đổi, chỉ công nhận
        //    khi đã ổn định đủ DEBOUNCE_MS.
        if raw_down != self.raw_down {
            self.raw_down = raw_down;
            self.raw_since_ms = now_ms;
        }
        if self.raw_down != self.stable_down && now_ms.saturating_sub(self.raw_since_ms) >= DEBOUNCE_MS {
            self.stable_down = self.raw_down;
            if self.stable_down {
                // Bắt đầu một lần bấm. Mốc giữ tính từ lúc tín hiệu thô
                // bắt đầu xuống (raw_since) để đủ đúng 2 giây thực tế.
                self.down_since_ms = self.raw_since_ms;
                self.long_fired = false;
                // Cú bấm này bắt đầu trong cửa sổ chờ bấm đúp?
                self.second_press = matches!(
                    self.pending_single_deadline,
                    Some(deadline) if self.down_since_ms <= deadline
                );
                if self.second_press {
                    self.pending_single_deadline = None;
                }
            } else if !self.long_fired {
                // Nhả nút trước khi đủ 2 giây => bấm ngắn.
                // (Nếu đã giữ đủ 2s, long_fired = true và bỏ qua ở đây.)
                if self.second_press {
                    // Cú thứ hai của bấm đúp => lùi hiệu ứng ngay.
                    self.second_press = false;
                    self.retreat(now_ms);
                    return Some(ControlEvent::PrevEffect { effect: self.effect });
                }
                // Cú đầu tiên: chờ xem có cú thứ hai không (bấm đúp)
                // trước khi quyết định chuyển tới.
                self.pending_single_deadline = Some(now_ms + DOUBLE_PRESS_MS);
            }
        }

        // 2) Giữ đủ 2 giây => bật/tắt tự động, kích hoạt ngay khi đang giữ.
        if self.stable_down && !self.long_fired && now_ms.saturating_sub(self.down_since_ms) >= LONG_PRESS_MS {
            self.long_fired = true;
            // Giữ dài thắng mọi thứ: huỷ lần bấm ngắn đang chờ bấm đúp
            // (bấm ngắn rồi giữ dài = chỉ bật/tắt tự động).
            self.pending_single_deadline = None;
            self.second_press = false;
            self.auto = !self.auto;
            // Bật DJ: đếm thời gian ở hiệu ứng từ lúc bật.
            self.last_change_ms = now_ms;
            return Some(ControlEvent::AutoToggled { auto: self.auto });
        }

        // 3) Bấm đơn hết cửa sổ chờ bấm đúp mà không có cú thứ hai
        //    => chuyển hiệu ứng tiếp theo. Không xét khi nút đang bị
        //    bấm dở (cú thứ hai có thể đang chống rung).
        if let Some(deadline) = self.pending_single_deadline {
            if !self.raw_down && !self.stable_down && now_ms >= deadline {
                self.pending_single_deadline = None;
                self.advance(now_ms);
                return Some(ControlEvent::NextEffect { effect: self.effect });
            }
        }

        None
    }

    fn dj_mood(energy: u32) -> u8 {
        // energy đã khuếch đại bù x4 như tầng hiệu ứng (sens 20).
        if energy < 70 { 0 } else if energy < 150 { 1 } else { 2 }
    }

    fn dj_pick(&mut self, mood: u8) -> u8 {
        // Họ hiệu ứng theo tâm trạng đoạn nhạc:
        // êm: noise/sine/fbm/giao thoa; vừa: lửa/confetti/sinelon/
        // rainbow/beat; bùng nổ: confetti/BPM/glitter/beat/lửa.
        let pool: &[u8] = match mood {
            0 => &[0, 1, 7, 8],
            2 => &[3, 4, 6, 9, 2],
            _ => &[2, 3, 5, 6, 9],
        };
        for _ in 0..8 {
            self.dj_rng = self.dj_rng.wrapping_mul(1664525).wrapping_add(1013904223);
            let family = pool[(self.dj_rng >> 24) as usize % pool.len()];
            let variant = ((self.dj_rng >> 16) % 10) as u8;
            let effect = family * 10 + variant;
            if effect != self.effect && family != self.effect / 10 {
                return effect;
            }
        }
        (self.effect + 37) % EFFECT_COUNT as u8
    }

    /// DJ tự động: gọi mỗi khung hình kèm đặc trưng nhạc thô
    /// (volume/bass ở MIC_SENSITIVITY hiện tại). Chỉ hoạt động khi
    /// `auto` bật và không đang bấm nút dở dang.
    pub fn dj_tick(&mut self, now_ms: u64, volume: u8, bass: u8, beat: bool, music_present: bool) -> Option<ControlEvent> {
        let dt = now_ms.saturating_sub(self.dj_last_tick_ms).min(100);
        self.dj_last_tick_ms = now_ms;
        if !self.auto || self.stable_down || self.pending_single_deadline.is_some() {
            return None;
        }
        if !music_present {
            // Không nhạc: không chuyển, và dời mốc để nhạc vào lại
            // không chuyển ngay lập tức.
            self.last_change_ms = now_ms.saturating_sub(DJ_MIN_DWELL_MS / 2);
            self.dj_pending_deadline = None;
            return None;
        }
        // Năng lượng nhạc, khuếch đại bù x4 đồng bộ MIC_SENSITIVITY=20.
        let energy = (volume.max(bass) as u32 * 4).min(255) << 8;
        if !self.dj_warmed {
            // Khởi tạo trung bình theo nhạc thật ngay khung đầu, tránh
            // DJ tưởng đoạn nhạc đổi chỉ vì trung bình đang từ 0 đi lên.
            self.dj_warmed = true;
            self.dj_energy_slow = energy;
            self.dj_energy_fast = energy;
            self.dj_mood_at_start = Self::dj_mood(energy >> 8);
        }
        // Trung bình mũ theo thời gian thật: chậm ~4 giây, nhanh ~0,4 giây.
        self.dj_energy_slow = ((self.dj_energy_slow as i64)
            + (energy as i64 - self.dj_energy_slow as i64) * dt as i64 / 4000) as u32;
        self.dj_energy_fast = ((self.dj_energy_fast as i64)
            + (energy as i64 - self.dj_energy_fast as i64) * dt as i64 / 400) as u32;
        let mood = Self::dj_mood(self.dj_energy_slow >> 8);
        let dwell = now_ms.saturating_sub(self.last_change_ms);

        if self.dj_pending_deadline.is_none() && dwell >= DJ_MIN_DWELL_MS {
            // Chuyển khi: đoạn nhạc đổi tâm trạng, năng lượng nhảy vọt
            // (drop) hoặc tụt mạnh (breakdown), hoặc đã ở quá lâu.
            let jump = (self.dj_energy_fast as i64 - self.dj_energy_slow as i64).abs() >> 8;
            if mood != self.dj_mood_at_start || jump > 45 || dwell >= DJ_MAX_DWELL_MS {
                // Canh beat: chờ nhịp trống tiếp theo, tối đa 1,5 giây.
                self.dj_pending_deadline = Some(now_ms + 1_500);
            }
        }
        if let Some(deadline) = self.dj_pending_deadline {
            if beat || now_ms >= deadline {
                self.dj_pending_deadline = None;
                // Chọn họ theo năng lượng nhanh (đoạn nhạc sắp tới),
                // không theo trung bình chậm còn đang đuổi theo —
                // tránh cùng một cú drop chuyển hai lần.
                let mood_now = Self::dj_mood(self.dj_energy_fast >> 8);
                self.effect = self.dj_pick(mood_now);
                self.dj_mood_at_start = mood_now;
                // Xoá chênh lệch nhanh/chậm để cùng một cú drop không
                // kích hoạt chuyển hai lần.
                self.dj_energy_fast = self.dj_energy_slow;
                self.last_change_ms = now_ms;
                return Some(ControlEvent::AutoNextEffect { effect: self.effect });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mô phỏng vòng lặp 60 fps: gọi update mỗi 16 ms từ `from` tới `to`,
    /// nút ở trạng thái `down`. Gom mọi sự kiện phát ra.
    fn run(c: &mut Controller, from: u64, to: u64, down: bool, events: &mut [Option<ControlEvent>; 8]) -> usize {
        let mut n = 0;
        let mut t = from;
        while t <= to {
            if let Some(ev) = c.update(t, down) {
                if n < events.len() {
                    events[n] = Some(ev);
                }
                n += 1;
            }
            t += 16;
        }
        n
    }

    #[test]
    fn bam_ngan_chuyen_hieu_ung() {
        let mut c = Controller::new(0, false, 0);
        let mut ev = [None; 8];
        // Bấm từ 1000ms, nhả lúc 1300ms
        let n1 = run(&mut c, 1000, 1296, true, &mut ev);
        assert_eq!(n1, 0, "chua nha nut thi chua chuyen");
        let n2 = run(&mut c, 1312, 2000, false, &mut ev);
        assert_eq!(n2, 1);
        assert_eq!(ev[0], Some(ControlEvent::NextEffect { effect: 1 }));
        assert_eq!(c.effect, 1);
        assert!(!c.auto);
    }

    #[test]
    fn set_effect_va_set_auto_tu_panel() {
        let mut c = Controller::new(5, false, 0);
        c.set_effect(42, 1000);
        assert_eq!(c.effect, 42);
        c.set_effect(100, 2000);
        assert_eq!(c.effect, 0); // hiệu ứng 101 cũ đã xoá
        c.set_effect(250, 2000);
        assert_eq!(c.effect, 50);
        c.set_auto(true, 3000);
        assert!(c.auto);
        c.set_auto(false, 4000);
        assert!(!c.auto);
    }

    #[test]
    fn giu_du_2s_bat_tu_dong_va_nha_khong_chuyen() {
        let mut c = Controller::new(5, false, 0);
        let mut ev = [None; 8];
        // Giữ từ 1000ms tới 3500ms: sự kiện bật tự động phải nổ ở ~3000ms
        let n = run(&mut c, 1000, 3500, true, &mut ev);
        assert_eq!(n, 1);
        assert_eq!(ev[0], Some(ControlEvent::AutoToggled { auto: true }));
        assert!(c.auto);
        assert_eq!(c.effect, 5, "giu dai khong duoc chuyen hieu ung");
        // Nhả nút: không phát sinh bấm ngắn
        let mut ev2 = [None; 8];
        let n2 = run(&mut c, 3516, 4000, false, &mut ev2);
        assert_eq!(n2, 0);
        assert_eq!(c.effect, 5);
    }

    #[test]
    fn giu_1_9s_van_la_bam_ngan() {
        let mut c = Controller::new(0, false, 0);
        let mut ev = [None; 8];
        run(&mut c, 1000, 2896, true, &mut ev); // giữ 1.9s
        let n = run(&mut c, 2912, 3600, false, &mut ev);
        assert_eq!(n, 1);
        assert_eq!(ev[0], Some(ControlEvent::NextEffect { effect: 1 }));
        assert!(!c.auto);
    }

    /// Chạy DJ ở 120 fps với volume/bass cố định, beat mỗi 500 ms.
    fn dj_run(c: &mut Controller, from: u64, to: u64, volume: u8, bass: u8) -> usize {
        let mut n = 0;
        let mut t = from;
        while t <= to {
            if c.dj_tick(t, volume, bass, t % 500 < 8, true).is_some() {
                n += 1;
            }
            t += 8;
        }
        n
    }

    #[test]
    fn dj_khong_chuyen_truoc_12s_va_chuyen_khi_qua_30s() {
        let mut c = Controller::new(10, true, 0);
        // Nhạc vừa (energy x4 = 100, mood 1 = mood ban đầu): không đổi
        // đoạn nhạc thì ở yên tới tối đa 30 giây.
        assert_eq!(dj_run(&mut c, 0, 29_000, 25, 20), 0);
        assert_eq!(dj_run(&mut c, 29_008, 32_000, 25, 20), 1);
        assert_ne!(c.effect, 10);
    }

    #[test]
    fn dj_doan_em_chon_ho_em_doan_bung_no_chon_ho_soi_dong() {
        // Đang đoạn vừa rồi nhạc tụt xuống êm: volume 8 -> energy 32
        let mut c = Controller::new(45, true, 0);
        dj_run(&mut c, 0, 2_000, 25, 20);
        assert_eq!(dj_run(&mut c, 2_008, 25_000, 8, 6), 1);
        assert!(matches!(c.effect / 10, 0 | 1 | 7 | 8), "doan em phai chon ho em, duoc {}", c.effect);
        // Đang đoạn vừa rồi drop bùng nổ: volume 55 -> energy 220
        let mut c2 = Controller::new(10, true, 0);
        dj_run(&mut c2, 0, 2_000, 25, 20);
        assert_eq!(dj_run(&mut c2, 2_008, 25_000, 55, 50), 1);
        assert!(matches!(c2.effect / 10, 2 | 3 | 4 | 6 | 9), "doan bung no phai chon ho soi dong, duoc {}", c2.effect);
    }

    #[test]
    fn dj_khong_nhac_khong_chuyen() {
        let mut c = Controller::new(10, true, 0);
        let mut t = 0;
        while t <= 60_000 {
            assert!(c.dj_tick(t, 0, 0, false, false).is_none());
            t += 8;
        }
        assert_eq!(c.effect, 10);
    }

    #[test]
    fn giu_2s_tat_tu_dong() {
        let mut c = Controller::new(3, true, 0);
        let mut ev = [None; 8];
        run(&mut c, 1000, 3200, true, &mut ev);
        assert_eq!(ev[0], Some(ControlEvent::AutoToggled { auto: false }));
        run(&mut c, 3216, 3500, false, &mut ev);
        // Sau khi tắt DJ, chờ lâu cũng không tự chuyển
        assert_eq!(dj_run(&mut c, 3500, 60_000, 40, 40), 0);
        assert_eq!(c.effect, 3);
    }

    #[test]
    fn vong_99_ve_0() {
        let mut c = Controller::new(99, false, 0);
        let mut ev = [None; 8];
        run(&mut c, 1000, 1200, true, &mut ev);
        run(&mut c, 1216, 1900, false, &mut ev);
        assert_eq!(c.effect, 0);
    }

    #[test]
    fn bam_dup_lui_hieu_ung() {
        let mut c = Controller::new(5, false, 0);
        let mut ev = [None; 8];
        // Cú 1: 1000-1150, cú 2 bắt đầu 1300 (trong cửa sổ 350ms)
        run(&mut c, 1000, 1150, true, &mut ev);
        run(&mut c, 1166, 1290, false, &mut ev);
        run(&mut c, 1306, 1450, true, &mut ev);
        let n = run(&mut c, 1466, 2200, false, &mut ev);
        assert_eq!(n, 1, "bam dup chi phat 1 su kien lui");
        assert_eq!(ev[0], Some(ControlEvent::PrevEffect { effect: 4 }));
        assert_eq!(c.effect, 4);
    }

    #[test]
    fn bam_dup_vong_0_ve_99() {
        let mut c = Controller::new(0, false, 0);
        let mut ev = [None; 8];
        run(&mut c, 1000, 1150, true, &mut ev);
        run(&mut c, 1166, 1290, false, &mut ev);
        run(&mut c, 1306, 1450, true, &mut ev);
        run(&mut c, 1466, 2200, false, &mut ev);
        assert_eq!(c.effect, 99);
    }

    #[test]
    fn hai_bam_don_cham_la_hai_lan_tien() {
        let mut c = Controller::new(0, false, 0);
        let mut ev = [None; 8];
        // Cú 1 rồi chờ quá 350ms mới bấm cú 2: hai lần tiến
        run(&mut c, 1000, 1150, true, &mut ev);
        let n1 = run(&mut c, 1166, 2000, false, &mut ev);
        assert_eq!(n1, 1);
        assert_eq!(c.effect, 1);
        let mut ev2 = [None; 8];
        run(&mut c, 2200, 2350, true, &mut ev2);
        let n2 = run(&mut c, 2366, 3200, false, &mut ev2);
        assert_eq!(n2, 1);
        assert_eq!(ev2[0], Some(ControlEvent::NextEffect { effect: 2 }));
    }

    #[test]
    fn bam_ngan_roi_giu_dai_chi_bat_tat_tu_dong() {
        let mut c = Controller::new(7, false, 0);
        let mut ev = [None; 8];
        run(&mut c, 1000, 1150, true, &mut ev);
        run(&mut c, 1166, 1290, false, &mut ev);
        // Cú thứ hai giữ luôn 2 giây: chỉ bật tự động, không đổi hiệu ứng
        let n = run(&mut c, 1306, 3600, true, &mut ev);
        assert_eq!(n, 1);
        assert_eq!(ev[0], Some(ControlEvent::AutoToggled { auto: true }));
        assert_eq!(c.effect, 7);
        run(&mut c, 3616, 4000, false, &mut ev);
        assert_eq!(c.effect, 7);
    }

    #[test]
    fn hieu_ung_100_da_luu_duoc_chuyen_ve_0() {
        // Bản cũ có hiệu ứng 101 (chỉ số 100) đã bị xoá: cấu hình
        // lưu từ bản cũ phải về hiệu ứng 0 an toàn, không kẹt.
        assert_eq!(Controller::new(100, false, 0).effect, 0);
        let mut c = Controller::new(5, false, 0);
        c.set_effect(100, 0);
        assert_eq!(c.effect, 0);
    }

    #[test]
    fn dj_chi_chon_trong_100_hieu_ung() {
        for mood in [0u8, 1, 2] {
            let mut c = Controller::new(10, true, 0);
            for _ in 0..500 {
                c.effect = 10;
                assert!(c.dj_pick(mood) < 100, "DJ mood {mood} chon ngoai 0..99");
            }
        }
    }

    #[test]
    fn rung_phim_khong_tinh_hai_lan() {
        let mut c = Controller::new(0, false, 0);
        // Rung: xuống 10ms, lên 10ms, xuống hẳn, nhả hẳn
        assert_eq!(c.update(1000, true), None);
        assert_eq!(c.update(1010, false), None);
        assert_eq!(c.update(1020, true), None);
        let mut ev = [None; 8];
        run(&mut c, 1036, 1400, true, &mut ev);
        // Rung khi nhả
        assert_eq!(c.update(1410, false), None);
        assert_eq!(c.update(1420, true), None);
        let n = run(&mut c, 1436, 2300, false, &mut ev);
        assert_eq!(n, 1, "chi mot lan chuyen hieu ung");
        assert_eq!(c.effect, 1);
    }
}
