//! Sinh ảnh mô phỏng 100 hiệu ứng (mỗi hàng là 1 hiệu ứng trên dây 90 LED)
//! bằng nhạc giả lập 128 BPM. Chạy trên máy tính:
//!   cargo run --release --example montage > montage.ppm
//! Tác giả: LE HOANG VIET

use std::io::Write;
use strip_core::audio::SyntheticMusic;
use strip_core::effects::apply_output;
use strip_core::{Engine, Rgb, LED_COUNT};

fn main() {
    const SCALE: usize = 8; // mỗi LED vẽ thành khối 8x8 pixel
    const ROW_GAP: usize = 2;
    let width = LED_COUNT * SCALE;
    let height = 100 * (SCALE + ROW_GAP);
    let mut img = vec![0u8; width * height * 3];

    for effect in 0..100u8 {
        let mut synth = SyntheticMusic::new(128);
        let mut engine = Engine::new();
        let mut out = [Rgb::BLACK; LED_COUNT];
        // Chạy 75 khung cho hiệu ứng ổn định, lấy khung cuối
        for _ in 0..75 {
            let f = synth.next_frame();
            engine.render(effect, &f, &mut out[..]);
        }
        apply_output(&mut out, 255, 100_000);
        let y0 = effect as usize * (SCALE + ROW_GAP);
        for (x, px) in out.iter().enumerate() {
            for dy in 0..SCALE {
                for dx in 0..SCALE {
                    let idx = ((y0 + dy) * width + x * SCALE + dx) * 3;
                    img[idx] = px.r;
                    img[idx + 1] = px.g;
                    img[idx + 2] = px.b;
                }
            }
        }
    }

    let stdout = std::io::stdout();
    let mut lock = stdout.lock();
    write!(lock, "P6\n{width} {height}\n255\n").unwrap();
    lock.write_all(&img).unwrap();
}
