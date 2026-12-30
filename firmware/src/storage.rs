//! Lưu hiệu ứng hiện tại + chế độ tự động vào partition `nvs` của flash.
//! Tác giả: LE HOANG VIET
//!
//! Bản ghi 16 byte tự định dạng (magic "LV90" + CRC8) ở đầu partition —
//! không phải định dạng NVS của ESP-IDF, đừng dùng chung partition này
//! với firmware ESP-IDF khác. Chỉ ghi khi người dùng bấm nút (chuyển
//! hiệu ứng thủ công / bật-tắt tự động), KHÔNG ghi mỗi lần tự chuyển
//! 15 giây để tránh mòn flash (mỗi lần ghi xoá 1 sector 4 KB).

use esp_bootloader_esp_idf::partitions::{read_partition_table, PARTITION_TABLE_MAX_LEN};
use esp_hal::peripherals::FLASH;
use esp_storage::FlashStorage;

const RECORD_LEN: usize = 20;
const MAGIC: [u8; 4] = *b"LV90";

fn crc8(data: &[u8]) -> u8 {
    let mut crc: u8 = 0;
    for &b in data {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 { (crc << 1) ^ 0x07 } else { crc << 1 };
        }
    }
    crc
}

/// Cấu hình đã lưu. Bản ghi cũ (v2.4.x trở về trước) chỉ có hiệu ứng
/// + tự động; các trường còn lại lấy mặc định khi đọc bản ghi cũ.
#[derive(Clone, Copy)]
pub struct SavedConfig {
    pub effect: u8,
    pub auto: bool,
    pub brightness: u8,
    pub sensitivity: u8,
    pub mirror: bool,
    /// Cài đặt LED đa năng (bản ghi v3, v2.6.0+): số LED 1..=300,
    /// số đoạn 1..=10, mã loại LED (strip_core::LedType::code).
    pub led_count: u16,
    pub segments: u8,
    pub led_type: u8,
    /// Ngôn ngữ panel (bản ghi v4): 0 = tiếng Việt, 1 = English.
    pub lang: u8,
    /// FPS người dùng chọn trên panel (bản ghi v5): 30, 60 hoặc 120.
    pub fps_choice: u8,
}

pub struct ConfigStore {
    flash: FlashStorage<'static>,
    nvs_offset: Option<u32>,
}

impl ConfigStore {
    pub fn new(flash_peripheral: FLASH<'static>) -> Self {
        let mut flash = FlashStorage::new(flash_peripheral);
        let mut table_buf = [0u8; PARTITION_TABLE_MAX_LEN];
        let nvs_offset = match read_partition_table(&mut flash, &mut table_buf) {
            Ok(table) => {
                let mut found = None;
                for entry in table.iter() {
                    if entry.label_as_str() == "nvs" {
                        found = Some(entry.offset());
                    }
                }
                found
            }
            Err(e) => {
                esp_println::println!("[flash] cannot read partition table: {:?}", e);
                None
            }
        };
        if nvs_offset.is_none() {
            esp_println::println!("[flash] NO 'nvs' partition - settings will not be saved");
            esp_println::println!("[flash] Flash with partitions.csv: espflash flash --partition-table partitions.csv");
        }
        ConfigStore { flash, nvs_offset }
    }

    /// Đọc cấu hình đã lưu, None nếu chưa có bản ghi hợp lệ.
    /// `defaults` dùng cho các trường bản ghi cũ chưa có (byte 9 != 2).
    pub fn load(&mut self, defaults: SavedConfig) -> Option<SavedConfig> {
        let offset = self.nvs_offset?;
        let mut buf = [0u8; RECORD_LEN];
        self.flash.read(offset, &mut buf).ok()?;
        // Bản ghi v5 dài 20 byte (CRC ở byte 19); v4 trở về trước
        // dài 16 byte (CRC ở byte 15) — đọc được cả hai.
        let crc_ok = if buf[9] >= 5 {
            crc8(&buf[..RECORD_LEN - 1]) == buf[RECORD_LEN - 1]
        } else {
            crc8(&buf[..15]) == buf[15]
        };
        if buf[0..4] != MAGIC || !crc_ok {
            return None;
        }
        // Hiệu ứng 101 (chỉ số 100, pháo hoa) đã bị xoá ở v2.5.25:
        // cấu hình lưu từ bản cũ chuyển về hiệu ứng 0, giữ nguyên
        // mọi cài đặt còn lại. Giá trị lớn hơn là bản ghi hỏng.
        let effect = match buf[4] {
            100 => 0,
            e @ 0..=99 => e,
            _ => return None,
        };
        let mut cfg = SavedConfig { effect, auto: buf[5] != 0, ..defaults };
        if buf[9] >= 2 {
            // Bản ghi v2 (v2.5.0+): thêm độ sáng / độ nhạy / hiệu ứng gương
            cfg.brightness = buf[6];
            if buf[7] >= 1 {
                cfg.sensitivity = buf[7].min(25);
            }
            cfg.mirror = buf[8] != 0;
        }
        if buf[9] >= 3 {
            // Bản ghi v3 (v2.6.0+): số LED / số đoạn / loại LED
            let count = u16::from_le_bytes([buf[10], buf[11]]);
            if (1..=300).contains(&count) {
                cfg.led_count = count;
            }
            if (1..=10).contains(&buf[12]) {
                cfg.segments = buf[12];
            }
            if buf[13] <= 5 {
                cfg.led_type = buf[13];
            }
            cfg.mirror = cfg.segments == 2;
        }
        if buf[9] >= 4 && buf[14] <= 1 {
            cfg.lang = buf[14];
        }
        if buf[9] >= 5 && (buf[15] == 30 || buf[15] == 60 || buf[15] == 120) {
            cfg.fps_choice = buf[15];
        }
        Some(cfg)
    }

    pub fn save(&mut self, cfg: SavedConfig) -> bool {
        let Some(offset) = self.nvs_offset else {
            return false;
        };
        let mut buf = [0u8; RECORD_LEN];
        buf[0..4].copy_from_slice(&MAGIC);
        buf[4] = cfg.effect;
        buf[5] = cfg.auto as u8;
        buf[6] = cfg.brightness;
        buf[7] = cfg.sensitivity;
        buf[8] = cfg.mirror as u8;
        buf[9] = 5; // phiên bản bản ghi
        buf[10..12].copy_from_slice(&cfg.led_count.clamp(1, 300).to_le_bytes());
        buf[12] = cfg.segments.clamp(1, 10);
        buf[13] = cfg.led_type.min(5);
        buf[14] = cfg.lang.min(1);
        buf[15] = match cfg.fps_choice { 30 => 30, 120 => 120, _ => 60 };
        buf[RECORD_LEN - 1] = crc8(&buf[..RECORD_LEN - 1]);
        match self.flash.write(offset, &buf) {
            Ok(()) => true,
            Err(e) => {
                esp_println::println!("[flash] write failed: {:?}", e);
                false
            }
        }
    }
}

