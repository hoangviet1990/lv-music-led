//! Firmware ESP32-C3: dây LED WS2812B 90 LED (5 m) theo nhạc, 120 fps.
//! Tác giả: LE HOANG VIET (LV)
//!
//! Điều khiển bằng 1 nút bấm (nút BOOT GPIO9 trên board, hoặc nút rời
//! GPIO3 xuống GND — cả hai đều dùng được):
//! - Bấm ngắn: chuyển hiệu ứng tiếp theo trong 100 hiệu ứng
//!   (chờ 350 ms để phân biệt với bấm đúp).
//! - Bấm đúp: lùi về hiệu ứng trước.
//! - Giữ chặt 2 giây: bật/tắt DJ tự động (chọn hiệu ứng theo đoạn nhạc).
//!   Dây LED nháy xanh lá (bật) / cam (tắt) để báo, ngay khi đủ 2 giây.
//! Hiệu ứng + chế độ tự động được nhớ trong flash qua các lần cấp điện.
//!
//! Mỗi khung hình (16,67 ms): mic INMP441 I2S -> Goertzel 16 band + beat
//! -> vẽ hiệu ứng 1D -> gamma/giới hạn dòng -> RMT truyền 90 LED (~3 ms).

#![no_std]
#![no_main]

extern crate alloc;

mod config;
mod storage;
mod wifi;
mod ws2812;


use esp_backtrace as _;
use esp_hal::{
    clock::CpuClock,
    delay::Delay,
    dma_rx_stream_buffer,
    gpio::{AnyPin, Input, InputConfig, Level, Output, OutputConfig, Pin, Pull},
    i2s::master::{Channels, DataFormat, I2s, TdmConfig},
    rmt::Rmt,
    time::{Duration, Instant, Rate},
};
use storage::{ConfigStore, SavedConfig};
use wifi::{Command, PanelShared, WifiPanel};
use strip_core::{
    audio::{Analyzer, SyntheticMusic, WINDOW},
    control::ControlEvent,
    effects::{apply_output, expand_segments, segment_width, test_mode_color},
    effective_fps,
    effect_name_en, Controller, Engine, LedType, Rgb, MAX_LED_COUNT,
};
use ws2812::Ws2812;

esp_bootloader_esp_idf::esp_app_desc!();

/// Driver LED để static + khởi tạo tại chỗ (buffer PulseCode ~38 KB).
static mut LEDS: core::mem::MaybeUninit<Ws2812<'static>> = core::mem::MaybeUninit::uninit();

fn now_ms() -> u64 {
    Instant::now().duration_since_epoch().as_millis()
}

#[esp_hal::main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    // Heap cho WiFi (esp-radio cần cấp phát động). Vùng reclaimed là RAM
    // bootloader không dùng nữa sau khi khởi động.
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 32 * 1024);
    let delay = Delay::new();

    esp_println::println!();
    esp_println::println!("========================================");
    esp_println::println!("  LV Music LED - ESP32-C3 Rust v2.5.25 Lite");
    esp_println::println!("  Author: LE HOANG VIET");
    esp_println::println!("  100 music-reactive effects - 30/60/120 fps (default 60)");
    esp_println::println!("  LED {} | Mic {} | Button {}", config::LED_PIN, config::MIC_PINS, config::BUTTON_PINS);
    esp_println::println!("  Short press: next | Double press: previous | Hold 2s: Auto DJ by music section");
    esp_println::println!("========================================");

    // ---- Hiệu ứng + cấu hình đã lưu (flash) hoặc mặc định ----
    let defaults = SavedConfig {
        effect: config::DEFAULT_EFFECT,
        auto: config::DEFAULT_AUTO,
        brightness: config::BRIGHTNESS,
        sensitivity: config::MIC_SENSITIVITY,
        mirror: config::MIRROR_45_45,
        led_count: config::LED_COUNT_DEFAULT,
        segments: config::SEGMENTS_DEFAULT,
        led_type: config::LED_TYPE_DEFAULT,
        lang: 0,
        fps_choice: config::FPS as u8,
    };
    let mut store = ConfigStore::new(peripherals.FLASH);
    let saved = store.load(defaults).unwrap_or(defaults);
    let (effect, auto) = (saved.effect, saved.auto);
    let mut brightness_target = saved.brightness;
    // Độ sáng hiện tại (fixed-point x256) trượt mềm về đích ~0,6s;
    // bắt đầu từ 0 để fade-in sau học ồn.
    let mut brightness_cur_q8: i32 = 0;
    let mut sens = saved.sensitivity;
    let mut led_count = saved.led_count.clamp(1, MAX_LED_COUNT as u16) as usize;
    let mut segments = saved.segments.clamp(1, 10);
    let mut led_type = LedType::from_code(saved.led_type);
    let mut mirror = segments == 2;
    let mut lang = saved.lang.min(1);
    let mut fps_choice = match saved.fps_choice { 30 => 30, 120 => 120, _ => 60 };
    esp_println::println!(
        "[cfg] effect {} ({}) auto {} brightness {} sensitivity {} | LED: {} LEDs, {} segments, type {}",
        effect,
        effect_name_en(effect),
        if auto { "ON" } else { "OFF" },
        brightness_target,
        sens,
        led_count,
        segments,
        led_type.code()
    );

    // ---- Panel WiFi Lite: chỉ AP LV-LED ----
    // Scheduler esp-rtos phải chạy trước khi khởi tạo radio. Lỗi WiFi
    // không làm dừng LED: panel = None và mọi thứ còn lại như cũ.
    let mut panel = if config::WIFI_ENABLED {
        let timg0 = esp_hal::timer::timg::TimerGroup::new(peripherals.TIMG0);
        esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
        WifiPanel::try_new(peripherals.WIFI)
    } else {
        None
    };
    let mut shared = PanelShared::new(effect, auto, brightness_target, sens, mirror);
    shared.led_count = led_count as u16;
    shared.segments = segments;
    shared.led_type = led_type.code();
    shared.lang = lang;
    shared.fps_choice = fps_choice;

    // ---- Dây LED: RMT kênh 0 -> GPIO4 ----
    let rmt = Rmt::new(peripherals.RMT, Rate::from_mhz(80)).expect("RMT init failed");
    let leds = unsafe {
        let slot = (*core::ptr::addr_of_mut!(LEDS)).as_mut_ptr();
        Ws2812::init_in_place(slot, rmt.channel0, peripherals.GPIO4).expect("RMT channel init failed");
        &mut *slot
    };

    // ---- Mic INMP441 I2S (SCK GPIO6, WS GPIO7, SD GPIO10) ----
    let rx_buffer = dma_rx_stream_buffer!(8192, 1024);
    let mut mic = (|| {
        let i2s = I2s::new(
            peripherals.I2S0,
            peripherals.DMA_CH0,
            TdmConfig::new_tdm_philips()
                .with_sample_rate(Rate::from_hz(16_000))
                .with_data_format(DataFormat::Data32Channel32)
                .with_channels(Channels::STEREO),
        )
        .ok()?;
        let i2s_rx = i2s
            .i2s_rx
            .with_bclk(peripherals.GPIO6)
            .with_ws(peripherals.GPIO7)
            .with_din(peripherals.GPIO10)
            .build();
        i2s_rx.read(rx_buffer).ok()
    })();
    let use_synth = config::TEST_MODE || mic.is_none();
    if use_synth {
        esp_println::println!("[mic] using synthetic 128 BPM music (TEST_MODE or I2S init failed)");
    } else {
        esp_println::println!("[mic] INMP441 I2S 16kHz ({})", config::MIC_PINS);
    }

    esp_println::println!("[mic] learning ambient noise for 8s - do not play music yet");

    // ---- Nút bấm: BOOT GPIO9 + nút rời GPIO3 (cả hai kéo lên, bấm = xuống GND) ----
    let boot_button = Input::new(peripherals.GPIO9, InputConfig::default().with_pull(Pull::Up));
    let ext_button = Input::new(peripherals.GPIO3, InputConfig::default().with_pull(Pull::Up));

    // Đèn báo onboard: nháy khi khởi động/học ồn, TẮT HẲN
    // khi sẵn sàng (xem config::ONBOARD_LED_*).
    let mut onboard: Option<Output<'static>> = if config::ONBOARD_LED_ENABLED {
        let pin: AnyPin<'static> = match config::ONBOARD_LED_GPIO {
            2 => peripherals.GPIO2.degrade(),
            5 => peripherals.GPIO5.degrade(),
            20 => peripherals.GPIO20.degrade(),
            21 => peripherals.GPIO21.degrade(),
            _ => peripherals.GPIO8.degrade(),
        };
        let off = if config::ONBOARD_LED_ACTIVE_LOW { Level::High } else { Level::Low };
        Some(Output::new(pin, off, OutputConfig::default()))
    } else {
        None
    };
    let mut onboard_on = false;

    let mut controller = Controller::new(effect, auto, now_ms());
    let mut fps = effective_fps(led_count, segments, led_type, fps_choice);
    let mut engine = Engine::with_width_fps(segment_width(led_count, segments), fps);
    let mut segment = [Rgb::BLACK; MAX_LED_COUNT];
    let mut analyzer = Analyzer::new();
    analyzer.sensitivity = sens;
    analyzer.noise_filter = config::NOISE_FILTER;
    analyzer.auto_calibrate = config::AUTO_CALIBRATE;
    analyzer.set_frame_rate(fps);
    let mut synth = SyntheticMusic::new(128);
    synth.set_frame_rate(fps);
    let mut window = [0i16; WINDOW];
    let mut pixels = [Rgb::BLACK; MAX_LED_COUNT];

    // Đèn báo bật/tắt tự động: (màu, mốc hết hạn ms)
    let mut indicator: Option<(Rgb, u64)> = None;
    // Kiểm tra LED từ panel: 0 tắt, 1 trắng, 2 đỏ, 3 xanh lá, 4 xanh
    // dương; tự tắt sau 30 giây để tránh quên sáng trắng tốn điện/nóng.
    let mut test_mode: u8 = 0;
    let mut test_until_ms: u64 = 0;
    // Lưu flash debounce: mốc ms sẽ ghi (chỉ khi bấm nút, không khi tự chuyển)
    let mut save_at_ms: Option<u64> = None;
    let boot_ms = now_ms();
    let mut boot_ready_done = false;

    let mut frame_count: u32 = 0;
    let mut overruns: u32 = 0;
    let mut overruns_at_last_log: u32 = 0;
    // Đo thời gian từng phần để tìm nút thắt overrun trên mạch thật:
    // tổng + max (us) của âm thanh / dựng+xuất LED / mạng, log mỗi 10s.
    let (mut t_audio_sum, mut t_audio_max) = (0u64, 0u64);
    let (mut t_render_sum, mut t_render_max) = (0u64, 0u64);
    let (mut t_net_sum, mut t_net_max) = (0u64, 0u64);
    let mut t_frames: u64 = 0;
    let mut frame_period_us: u64 = 1_000_000 / fps as u64;
    let mut deadline = Instant::now() + Duration::from_micros(frame_period_us);

    loop {
        let frame_start = Instant::now();
        let t = now_ms();

        // ---------- Nút bấm + tự động chuyển ----------
        let raw_down = boot_button.is_low() || ext_button.is_low();
        if let Some(event) = controller.update(t, raw_down) {
            // Bấm nút trên mạch là thoát kiểm tra LED ngay
            if test_mode != 0
                && !matches!(event, ControlEvent::AutoNextEffect { .. })
            {
                test_mode = 0;
                esp_println::println!("[test] LED test off (button press)");
            }
            match event {
                ControlEvent::NextEffect { effect } => {
                    esp_println::println!("[button] short press -> effect {} ({})", effect, effect_name_en(effect));
                    save_at_ms = Some(t + 800);
                }
                ControlEvent::PrevEffect { effect } => {
                    esp_println::println!("[button] double press -> back to effect {} ({})", effect, effect_name_en(effect));
                    save_at_ms = Some(t + 800);
                }
                ControlEvent::AutoNextEffect { effect } => {
                    esp_println::println!("[DJ] music section changed -> effect {} ({})", effect, effect_name_en(effect));
                    // Không lưu flash ở đây để tránh mòn (xem storage.rs)
                }
                ControlEvent::AutoToggled { auto } => {
                    esp_println::println!("[button] hold 2s -> auto {}", if auto { "ON (DJ by music section)" } else { "OFF" });
                    indicator = Some((
                        if auto { Rgb::new(0, 255, 60) } else { Rgb::new(255, 110, 0) },
                        t + 450,
                    ));
                    save_at_ms = Some(t + 800);
                }
            }
        }

        // ---------- Âm thanh ----------
        let features = if use_synth {
            synth.next_frame()
        } else if let Some(transfer) = mic.as_mut() {
            let mut chunk = [0u8; 1024];
            let mut new_samples = [0i16; 320];
            let mut n_new = 0usize;
            // Xả hết backlog DMA, chỉ giữ 320 mẫu mới nhất: khung
            // hình trễ (WiFi) từng làm cửa sổ âm thanh cũ dần, volume
            // về 0 dù đang có nhạc (log v2.7.0).
            loop {
                let avail = transfer.available_bytes();
                if avail == 0 {
                    break;
                }
                let want = avail.min(chunk.len());
                let got = transfer.pop(&mut chunk[..want]);
                // Khung stereo 32-bit = 8 byte: kênh trái 4 byte đầu,
                // kênh phải 4 byte sau. Cộng cả hai kênh: mic chỉ phát
                // ở kênh được chọn bằng chân L/R (GND = trái, VDD =
                // phải), kênh còn lại bằng 0, nên nối L/R kiểu nào
                // cũng thu được tiếng. INMP441 24-bit MSB-first trong
                // slot 32-bit -> >>14 về i16.
                let mut i = 0;
                while i + 8 <= got {
                    if n_new >= new_samples.len() {
                        new_samples.copy_within(160..320, 0);
                        n_new = 160;
                    }
                    let l = i32::from_le_bytes([chunk[i], chunk[i + 1], chunk[i + 2], chunk[i + 3]]) as i64;
                    let r = i32::from_le_bytes([chunk[i + 4], chunk[i + 5], chunk[i + 6], chunk[i + 7]]) as i64;
                    new_samples[n_new] = ((l + r) >> 14).clamp(-32768, 32767) as i16;
                    n_new += 1;
                    i += 8;
                }
                if got < want {
                    break;
                }
            }
            if n_new > 0 {
                window.copy_within(n_new..WINDOW, 0);
                window[WINDOW - n_new..].copy_from_slice(&new_samples[..n_new]);
            }
            analyzer.analyze(&window)
        } else {
            synth.next_frame()
        };

        let t_audio = frame_start.elapsed().as_micros();
        // ---------- DJ tự động theo đoạn nhạc ----------
        // Đang kiểm tra LED thì DJ tạm dừng.
        if test_mode == 0 {
            if let Some(ControlEvent::AutoNextEffect { effect }) = controller.dj_tick(
                t,
                features.volume,
                features.bass,
                features.beat,
                features.music_present,
            ) {
                esp_println::println!("[DJ] music section changed -> effect {} ({})", effect, effect_name_en(effect));
            }
        }

        // ---------- Vẽ + xuất ----------
        // Dựng hiệu ứng trên 1 đoạn rồi trải ra các đoạn (gương xen kẽ);
        // mặc định 2 đoạn = hiệu ứng gương.
        if test_mode != 0 && t >= test_until_ms {
            test_mode = 0;
            esp_println::println!("[test] 30s elapsed, LED test auto-off");
        }
        if let Some(color) = test_mode_color(test_mode) {
            // Kiểm tra LED: phủ toàn dây một màu bất kể số đoạn/nhạc,
            // vẫn qua apply_output bên dưới (độ sáng + trần dòng 2,8A).
            pixels[..led_count].fill(color);
        } else {
            let seg_w = segment_width(led_count, segments);
            // Đoạn ngắn hơn 8 LED: dựng trên 8 rồi cắt lấy phần đầu
            engine.render(controller.effect, &features, &mut segment[..seg_w.max(8)]);
            expand_segments(&segment[..seg_w], segments, &mut pixels[..led_count]);
        }
        if test_mode == 0 {
            if let Some((color, until_ms)) = indicator {
                if t < until_ms {
                    // Nháy báo: phủ màu báo lên toàn dây (mờ vừa phải)
                    pixels[..led_count].fill(color.scale(90));
                } else {
                    indicator = None;
                }
            }
        }
        // Khởi động xong + học ồn 8 giây: nháy xanh lá 350 ms trên
        // dây LED để biết mạch sẵn sàng (đồng thời đèn onboard đổi
        // onboard tắt hẳn ở cuối vòng lặp).
        if !boot_ready_done && t.saturating_sub(boot_ms) >= 8_500 {
            boot_ready_done = true;
            if test_mode == 0 {
                indicator = Some((Rgb::new(0, 255, 60), t + 350));
                pixels[..led_count].fill(Rgb::new(0, 255, 60).scale(90));
            }
            esp_println::println!("[boot] ready - panel http://192.168.4.1/");
        }
        // Độ sáng mềm: exponential easing, tau ~180ms (đạt ~95% sau
        // ~0,55s), fps-aware qua frame_period_us. Chỉ chạy sau học ồn
        // để fade-in từ tối khi mạch sẵn sàng.
        if boot_ready_done {
            let target_q8 = brightness_target as i32 * 256;
            let diff = target_q8 - brightness_cur_q8;
            if diff != 0 {
                // alpha = dt/(dt+tau), tau=180ms
                let dt_us = frame_period_us as i64;
                let step = (diff as i64 * dt_us / (dt_us + 180_000)) as i32;
                brightness_cur_q8 += if step == 0 { diff.signum() } else { step };
                if (target_q8 - brightness_cur_q8).abs() < 128 {
                    brightness_cur_q8 = target_q8;
                }
            }
        }
        let brightness_now = (brightness_cur_q8 / 256).clamp(0, 255) as u8;
        apply_output(&mut pixels[..led_count], brightness_now, config::CURRENT_LIMIT_MA);
        leds.write(&pixels[..led_count], led_type);
        let t_render = frame_start.elapsed().as_micros() - t_audio;

        // ---------- Lưu flash (debounce 800 ms sau lần bấm cuối) ----------
        if let Some(at) = save_at_ms {
            if t >= at {
                if store.save(SavedConfig {
                    effect: controller.effect,
                    auto: controller.auto,
                    brightness: brightness_target,
                    sensitivity: sens,
                    mirror,
                    led_count: led_count as u16,
                    segments,
                    led_type: led_type.code(),
                    lang,
                    fps_choice,
                }) {
                    esp_println::println!("[flash] saved effect {} auto {}", controller.effect, controller.auto);
                }
                save_at_ms = None;
            }
        }

        let net_start = Instant::now();
        // ---------- Panel WiFi: poll + áp dụng lệnh ----------
        if let Some(panel) = panel.as_mut() {
            shared.effect = controller.effect;
            shared.auto = controller.auto;
            shared.brightness = brightness_target;
            shared.sens = sens;
            shared.mirror = mirror;
            shared.led_count = led_count as u16;
            shared.segments = segments;
            shared.led_type = led_type.code();
            shared.lang = lang;
            shared.fps_choice = fps_choice;
            shared.fps = fps as u16;
    shared.fps_choice = fps_choice;
            shared.test = test_mode;
            shared.test_secs = if test_mode != 0 && test_until_ms > t {
                ((test_until_ms - t + 999) / 1000).min(255) as u8
            } else {
                0
            };
            panel.poll(t, &mut shared);
            for slot in shared.commands.iter_mut() {
                if let Some(cmd) = slot.take() {
                    let mut save = true;
                    match cmd {
                        Command::SetEffect(n) => {
                            test_mode = 0;
                            controller.set_effect(n, t);
                            esp_println::println!("[wifi] effect {} ({})", n, effect_name_en(n));
                        }
                        Command::Next => {
                            test_mode = 0;
                            let n = (controller.effect + 1) % 100;
                            controller.set_effect(n, t);
                        }
                        Command::Prev => {
                            test_mode = 0;
                            let n = (controller.effect + 99) % 100;
                            controller.set_effect(n, t);
                        }
                        Command::SetAuto(on) => {
                            test_mode = 0;
                            controller.set_auto(on, t);
                            indicator = Some((
                                if on { Rgb::new(0, 255, 60) } else { Rgb::new(255, 110, 0) },
                                t + 450,
                            ));
                            esp_println::println!("[wifi] Auto DJ {}", if on { "ON" } else { "OFF" });
                        }
                        Command::SetBrightness(v) => brightness_target = v,
                        Command::SetSens(v) => {
                            sens = v;
                            analyzer.set_sensitivity(v);
                        }
                        Command::SetMirror(on) => {
                            // Nút gương cũ = chuyển nhanh 2 đoạn / 1 đoạn
                            let new_segments = if on { 2 } else { 1 };
                            if new_segments != segments {
                                segments = new_segments;
                                mirror = segments == 2;
                                fps = effective_fps(led_count, segments, led_type, fps_choice);
                                frame_period_us = 1_000_000 / fps as u64;
                                engine = Engine::with_width_fps(
                                    segment_width(led_count, segments),
                                    fps,
                                );
                                analyzer.set_frame_rate(fps);
                                synth.set_frame_rate(fps);
                            }
                        }
                        Command::SetLedSettings { count, segments: seg, led_type: code } => {
                            led_count = count.clamp(1, MAX_LED_COUNT as u16) as usize;
                            segments = seg.clamp(1, 10);
                            led_type = LedType::from_code(code);
                            mirror = segments == 2;
                            fps = effective_fps(led_count, segments, led_type, fps_choice);
                            frame_period_us = 1_000_000 / fps as u64;
                            engine = Engine::with_width_fps(
                                segment_width(led_count, segments),
                                fps,
                            );
                            analyzer.set_frame_rate(fps);
                            synth.set_frame_rate(fps);
                            esp_println::println!(
                                "[wifi] LED settings: {} LEDs, {} segments, type {}, {} fps",
                                led_count, segments, led_type.code(), fps
                            );
                        }
                        Command::SetLang(v) => {
                            lang = v.min(1);
                        }
                        Command::SetFps(v) => {
                            fps_choice = match v { 30 => 30, 120 => 120, _ => 60 };
                            fps = effective_fps(led_count, segments, led_type, fps_choice);
                            frame_period_us = 1_000_000 / fps as u64;
                            engine = Engine::with_width_fps(
                                segment_width(led_count, segments),
                                fps,
                            );
                            analyzer.set_frame_rate(fps);
                            synth.set_frame_rate(fps);
                            esp_println::println!("[wifi] fps selected {} -> actual {} fps", fps_choice, fps);
                        }
                        Command::SetTest(mode) => {
                            save = false; // test không lưu flash
                            test_mode = mode.min(4);
                            if test_mode != 0 {
                                test_until_ms = t + 30_000;
                            }
                            esp_println::println!(
                                "[test] LED test mode {} (1 white 2 red 3 green 4 blue, 0 off)",
                                test_mode
                            );
                        }
                    }
                    if save {
                        save_at_ms = Some(t + 800);
                    }
                }
            }
        }

        let t_net = net_start.elapsed().as_micros();
        t_audio_sum += t_audio; t_audio_max = t_audio_max.max(t_audio);
        t_render_sum += t_render; t_render_max = t_render_max.max(t_render);
        t_net_sum += t_net; t_net_max = t_net_max.max(t_net);
        t_frames += 1;
        // Đèn onboard xanh: nháy 250 ms trong lúc khởi động + học
        // ồn 8 giây; sẵn sàng thì TẮT HẲN. Chỉ khi panel WiFi không
        // khởi tạo được mới nháy chậm 1 giây báo lỗi.
        if let Some(led) = onboard.as_mut() {
            let want = if !boot_ready_done {
                (t / 250) % 2 == 0
            } else if panel.is_none() && config::WIFI_ENABLED {
                (t / 1000) % 2 == 0
            } else {
                false
            };
            if want != onboard_on {
                onboard_on = want;
                let level = if want != config::ONBOARD_LED_ACTIVE_LOW {
                    Level::High
                } else {
                    Level::Low
                };
                led.set_level(level);
            }
        }

        // ---------- Nhịp khung hình + log mỗi 10 giây ----------
        frame_count += 1;
        if frame_count % (fps * 10) == 0 {
            esp_println::println!(
                "[fps] frame {} effect {} ({}) auto {} overrun +{} (total {}) | mic: {} music score {}/100 sensitivity {} noise floor {} volume {} bass {} treble {}",
                frame_count,
                controller.effect,
                effect_name_en(controller.effect),
                controller.auto,
                overruns - overruns_at_last_log,
                overruns,
                if features.music_present { "MUSIC" } else { "NOISE/silence" },
                features.music_score,
                features.eff_sensitivity,
                features.noise_floor,
                features.volume,
                features.bass,
                features.treble
            );
            if t_frames > 0 {
                esp_println::println!(
                    "[time] frame {}us | audio avg {} max {} | render+LED avg {} max {} | network avg {} max {} (us)",
                    frame_period_us,
                    t_audio_sum / t_frames, t_audio_max,
                    t_render_sum / t_frames, t_render_max,
                    t_net_sum / t_frames, t_net_max
                );
            }
            overruns_at_last_log = overruns;
            t_audio_sum = 0; t_audio_max = 0;
            t_render_sum = 0; t_render_max = 0;
            t_net_sum = 0; t_net_max = 0;
            t_frames = 0;
        }
        let now = Instant::now();
        if now >= deadline {
            // Trễ khung (vd lúc ghi flash): đếm và đồng bộ lại mốc,
            // không đuổi theo dây chuyền.
            overruns += 1;
            deadline = now + Duration::from_micros(frame_period_us);
        } else if panel.is_some() {
            // Nhường CPU cho task WiFi trong lúc chờ khung tiếp theo
            // thay vì busy-wait, nếu không radio sẽ bị đói CPU.
            esp_rtos::CurrentThreadHandle::get().delay_until(deadline);
            deadline += Duration::from_micros(frame_period_us);
        } else {
            delay.delay_micros((deadline - now).as_micros() as u32);
            deadline += Duration::from_micros(frame_period_us);
        }
    }
}
