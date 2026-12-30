<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/lv-logo.png">
    <img src="assets/lv-logo-black.png" alt="LV logo" width="120">
  </picture>
</p>

<h1 align="center">LV Music LED</h1>

![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)
![Platform: ESP32-C3](https://img.shields.io/badge/platform-ESP32--C3-orange.svg)
![Language: Rust](https://img.shields.io/badge/language-Rust-red.svg)
![Version](https://img.shields.io/badge/version-2.5.25%20Lite-green.svg)

**ESP32-C3 music-reactive LED controller in Rust** — 100 FastLED-style
effects driven by an INMP441 microphone, with a built-in WiFi control
panel (Neon Glass UI, Vietnamese/English). By **LE HOANG VIET**.

![100 effects montage](assets/montage-100-hieu-ung.png)

<p align="center">
  <a href="https://www.youtube.com/watch?v=WCWl56E2BK0">
    <img src="https://img.youtube.com/vi/WCWl56E2BK0/hqdefault.jpg" alt="LV Music LED demo video" width="480">
  </a>
</p>

<p align="center"><strong>Watch demo / Xem video demo:</strong> <a href="https://www.youtube.com/watch?v=WCWl56E2BK0">https://www.youtube.com/watch?v=WCWl56E2BK0</a></p>

## Features

- 100 music-reactive effects in 10 families (noise palette, sine waves,
  Fire2012, Confetti/Twinkle, BPM/Juggle, Sinelon, rainbow, noise FBM,
  interference waves, beat/spectrum), 0.8 s crossfade between effects
- DJ auto mode: switches effects by song section energy, on the beat
- Music/noise classifier with 8 s boot noise calibration and spectral
  subtraction — fan/aircon noise does not light the strip; silence = dark
- Configurable strip: **1–300 LEDs, 1–10 segments** (mirror effect),
  LED types **WS2812B, WS2812, WS2811, WS2811 400 kHz, SK6812,
  SK6812 RGBW** (single data wire)
- WiFi AP panel with captive portal: join `LV-LED`, the panel opens at
  `http://192.168.4.1/` — effect grid, smooth-fading brightness, mic sensitivity,
  30/60/120 fps (default 60), white/RGB test modes with power estimate. The panel reads
  state once on open and after each action (no periodic polling), so
  leaving it open does not add frame overrun
- Button control, settings persisted in flash, onboard LED boot indicator
  (blinks while booting, off when ready)
- Current limiting (2.8 A default), gamma correction, anti-saturation
  mic processing, per-band AGC with treble sparkle

## Hardware / wiring

| Part | Connection |
|---|---|
| ESP32-C3 board | USB for flashing |
| LED strip data (DIN) | GPIO4 through 330 Ω (74AHCT125 level shifter recommended) |
| LED strip power | Separate 5 V supply (12 V for WS2811), common ground, 1000 µF capacitor at strip input, feed both ends on long strips |
| INMP441 mic | SCK=GPIO6, WS=GPIO7, SD=GPIO10, VDD=3V3 only, L/R to GND or VDD (never floating) |
| Button | BOOT (GPIO9) or external button GPIO3 to GND |

Never power a whole strip from the board's 5 V pin, and never connect
external 5 V and USB at the same time.

## Flashing

Requirements: Rust with the `riscv32imc-unknown-none-elf` target and
`espflash`.

```sh
cd firmware
cargo run --release   # builds, flashes, opens serial monitor
```

On Windows, `flash-firmware.bat` does the same; `view-log.bat` only opens
the monitor.

**First 8 seconds after power-on: do not play music.** The firmware
learns the room noise profile (fan/aircon may run as usual); the strip
flashes green once when calibration is done.

## Panel

<p align="center">
  <img src="assets/panel.png" alt="LV Music LED WiFi panel (Neon Glass)" width="360">
  <br>
  <em>WiFi control panel — effect grid, Auto DJ, mirror effect, brightness and mic sensitivity. / Panel điều khiển WiFi — lưới hiệu ứng, Auto DJ, hiệu ứng gương, độ sáng và độ nhạy mic.</em>
</p>

Join WiFi **`LV-LED`** (default password `12345678`, change it in
`firmware/src/config.rs`) and open **http://192.168.4.1/** — most phones
open it automatically via the captive portal. The panel language
(Vietnamese/English), effect, DJ mode, brightness, mic sensitivity,
fps and LED settings are saved to flash.

Button: short press = next effect, double press = previous,
hold 2 s = toggle DJ auto mode.

The panel server is self-healing: two HTTP connection slots with
forced timeouts recycle connections abandoned by a phone that left
the WiFi abruptly (the cause of the panel/captive portal becoming
unreachable after a while in v2.5.15 and earlier, fixed in
v2.5.16), DHCP leases are tracked per device with expiry, and an
AP watchdog restarts the access point if the radio reports errors.
Serial log lines `[wifi] DHCP lease ...`, `[wifi] HTTP client ...`
and `[wifi] HTTP slot N recycled (...)` show this activity.

## Frame rate guidance

Default is **60 fps** (on real hardware: 0 dropped frames at 60 fps,
~29% dropped at 120 fps with heavy effects — audio ~3.7 ms +
render/transmit ~4.3 ms nearly fills the 8.33 ms frame). The panel
offers 30/60/120 fps; firmware auto-caps the actual rate to a safe
tier based on LED count, segments and LED type transmission time
(e.g. 300 WS2812B LEDs need 9.28 ms just to transmit, so 60 fps
would overrun and it caps to 30). The panel and serial log show the
actual rate when capped.

| Strip (WS2812B, 2 segments) | Recommended | Notes |
|---|---|---|
| 90 LEDs | 60 fps | 120 fps allowed, may drop frames on heavy effects |
| 180 LEDs | 60 fps | 120 fps auto-caps to 60 |
| 300 LEDs | 30 fps | 60/120 auto-cap to 30; more segments (e.g. 10) can allow 60 |

RGBW (4 bytes/LED) and WS2811 400 kHz strips transmit slower and cap
earlier. Serial log reports `overrun +N (total M)` — frames dropped in
the last 10 s, plus the cumulative total. All serial log output is in
English, for example:

```
[cfg] effect 89 (Interference Rainbow) auto ON brightness 134 sensitivity 5 | LED: 90 LEDs, 2 segments, type 0
[wifi] AP 'LV-LED' ready - connect and open http://192.168.4.1/
[mic] learning ambient noise for 8s - do not play music yet
[boot] ready - panel http://192.168.4.1/
[fps] frame 6000 effect 89 (Interference Rainbow) auto true overrun +0 (total 0) | mic: MUSIC music score 93/100 sensitivity 4 noise floor 3442 volume 6 bass 8 treble 0
[time] frame 16666us | audio avg 3689 max 5151 | render+LED avg 4279 max 5748 | network avg 198 max 1277 (us)
```

## Configuration

Defaults live in `firmware/src/config.rs`: brightness, current limit,
mic sensitivity (default 5, panel slider centre), noise filter,
auto-calibration, AP SSID/password, onboard LED pin. LED count,
segments and type are set from the panel.

## Project layout

- `crates/strip-core/` — `no_std`, host-testable effects/audio core
  (`cargo test --release`)
- `firmware/` — ESP32-C3 firmware (esp-hal, esp-radio, smoltcp)

## Safety

Full-white current is about 60 mA per LED (80 mA RGBW). Size the supply
and wiring for your strip, add a fuse on the LED power line, and keep
the firmware current limit at or below what your supply can deliver.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Suggested GitHub topics:
`esp32-c3`, `rust`, `ws2812b`, `led-strip`, `music-reactive`,
`esp-hal`, `inmp441`, `embedded`.

## License

MIT — see [LICENSE](LICENSE). Copyright © 2026 LE HOANG VIET.

---

## Tiếng Việt

**LV Music LED** là bộ điều khiển LED theo nhạc trên ESP32-C3 viết bằng
Rust: 100 hiệu ứng kiểu FastLED, mic INMP441, panel WiFi Neon Glass
tiếng Việt/English. Tác giả **LE HOANG VIET**.

- Nối WiFi `LV-LED` (mật khẩu mặc định `12345678`), mở
  `http://192.168.4.1/` để điều khiển; panel thường tự mở
- **8 giây đầu sau khi cấp điện đừng mở nhạc** để máy học tiếng ồn phòng;
  dây nháy xanh lá một nhịp là học xong
- Cài đặt trong panel: số LED 1–300, số đoạn 1–10, loại LED
  WS2812B/WS2812/WS2811/SK6812/SK6812 RGBW, độ sáng, độ nhạy mic,
  30/60/120 fps (mặc định 60), test trắng/RGB đo công suất
- Nút bấm: bấm ngắn hiệu ứng tiếp, bấm đúp quay lại, giữ 2 giây bật/tắt
  DJ tự động
- Đấu dây: LED data GPIO4 qua 330 Ω, nguồn 5V riêng chung GND,
  mic INMP441 SCK=GPIO6 WS=GPIO7 SD=GPIO10, VDD chỉ 3V3
- Nạp firmware: `cd firmware && cargo run --release`
  (Windows chạy `flash-firmware.bat`)

Giấy phép: MIT — xem [LICENSE](LICENSE). Bản quyền © 2026 LE HOANG VIET.
