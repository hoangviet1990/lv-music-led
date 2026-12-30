//! Driver LED 1 dây qua RMT (WS2812B/WS2811/SK6812/RGBW...).
//! Tác giả: LE HOANG VIET
//!
//! Buffer cấp tĩnh cho tối đa 300 LED RGBW (300 x 32 bit). 90 LED
//! WS2812B ≈ 2,98 ms/khung; dây dài firmware tự giảm fps cho vừa
//! thời gian truyền (xem LedType::frame_time_us).

use esp_hal::{
    gpio::Level,
    rmt::{Channel, PulseCode, Tx, TxChannelConfig, TxChannelCreator},
    Blocking,
};
use strip_core::{LedType, Rgb, MAX_LED_COUNT};

const PULSE_CODES: usize = MAX_LED_COUNT * 32 + 2;

// RMT clock 80 MHz, clk_divider=1 => 1 tick = 12,5 ns.
// Xung bit/reset lấy theo loại LED từ strip_core::LedType::timing_ns.

pub struct Ws2812<'d> {
    channel: Option<Channel<'d, Blocking, Tx>>,
    buffer: [PulseCode; PULSE_CODES],
}

impl<'d> Ws2812<'d> {
    /// Khởi tạo TẠI CHỖ trong bộ nhớ static do caller cấp, tránh dựng
    /// struct (~38 KB buffer) trên stack rồi chép vào.
    ///
    /// # Safety
    /// `slot` phải trỏ tới vùng nhớ chưa khởi tạo, đủ lớn cho `Self`,
    /// sống suốt đời chương trình (static), và chỉ khởi tạo một lần.
    pub unsafe fn init_in_place<Ch, P>(slot: *mut Self, creator: Ch, pin: P) -> Result<(), esp_hal::rmt::ConfigError>
    where
        Ch: TxChannelCreator<'d, Blocking>,
        P: esp_hal::gpio::interconnect::PeripheralOutput<'d>,
    {
        let config = TxChannelConfig::default()
            .with_clk_divider(1)
            .with_idle_output_level(Level::Low)
            .with_memsize(1)
            .with_carrier_modulation(false)
            .with_idle_output(true);
        let channel = creator.configure_tx(&config)?.with_pin(pin);
        unsafe {
            core::ptr::addr_of_mut!((*slot).channel).write(Some(channel));
            core::slice::from_raw_parts_mut(
                core::ptr::addr_of_mut!((*slot).buffer) as *mut PulseCode,
                PULSE_CODES,
            )
            .fill(PulseCode::end_marker());
        }
        Ok(())
    }

    /// Truyền `pixels` theo loại LED đã chọn và chờ xong.
    pub fn write(&mut self, pixels: &[Rgb], led_type: LedType) {
        let (t0h, t0l, t1h, t1l, reset_us) = led_type.timing_ns();
        let ticks = |ns: u32| -> u16 { (ns / 25 * 2).clamp(1, 0x7FFF) as u16 };
        let bit0 = PulseCode::new(Level::High, ticks(t0h), Level::Low, ticks(t0l));
        let bit1 = PulseCode::new(Level::High, ticks(t1h), Level::Low, ticks(t1l));
        let mut i = 0;
        for p in pixels.iter().take(MAX_LED_COUNT) {
            let (bytes, len) = led_type.encode(*p);
            for byte in &bytes[..len] {
                for bit in (0..8).rev() {
                    self.buffer[i] = if byte & (1 << bit) != 0 { bit1 } else { bit0 };
                    i += 1;
                }
            }
        }
        // Reset/latch: giữ thấp đủ lâu rồi end marker. PulseCode mỗi
        // nửa tối đa 32767 tick (409 µs) nên reset 280 µs vừa 1 mã.
        self.buffer[i] = PulseCode::new(Level::Low, ticks(reset_us * 1000), Level::Low, 10);
        self.buffer[i + 1] = PulseCode::end_marker();
        let codes = i + 2;

        if let Some(channel) = self.channel.take() {
            // SAFETY: buffer nằm trong static, sống suốt chương trình;
            // transaction được wait() ngay dưới trước khi ghi lại buffer.
            let data: &'d [PulseCode] = unsafe { &*(&self.buffer[..codes] as *const [PulseCode]) };
            match channel.transmit(data) {
                Ok(tx) => match tx.wait() {
                    Ok(ch) => self.channel = Some(ch),
                    Err((_, ch)) => self.channel = Some(ch),
                },
                Err((_, ch)) => self.channel = Some(ch),
            }
        }
    }
}
