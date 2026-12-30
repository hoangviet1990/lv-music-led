//! # strip-core — lõi hiệu ứng dây LED 90 LED theo nhạc
//!
//! Tác giả: **LE HOANG VIET** (LV)
//!
//! Crate `no_std`, không cấp phát heap, không float trong vòng lặp pixel:
//! chạy trên ESP32-C3 (RISC-V 160 MHz, không FPU) và test được trên host.
//!
//! - [`audio`]: phân tích 16 band bằng Goertzel fixed-point, AGC, beat detection
//! - [`effects`]: 100 hiệu ứng 1D theo nhạc (10 họ x 10 biến thể)
//! - [`fastled`]: palette/noise/beatsin kiểu FastLED viết lại số nguyên
//!   (Pride2015, Pacifica, Fire2012, Confetti, TwinkleFOX, BPM, Juggle)
//! - [`control`]: máy trạng thái nút bấm (bấm ngắn / giữ 2s) + tự chuyển 15s
//! - [`color`]: RGB/HSV số nguyên + 12 palette

#![no_std]
#![forbid(unsafe_code)]

pub mod audio;
pub mod color;
pub mod control;
pub mod effects;
pub mod fastled;
pub mod lut;
pub mod math;

pub use audio::{Analyzer, AudioFeatures, SyntheticMusic};
pub use color::Rgb;
pub use control::{ControlEvent, Controller};
pub use effects::{
    effect_name, effect_name_en, effective_fps, expand_segments, segment_width, test_mode_color, Engine, LedType,
    EFFECT_COUNT,
    LED_COUNT, MAX_LED_COUNT, MAX_SEGMENTS,
};
