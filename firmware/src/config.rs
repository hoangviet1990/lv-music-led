//! Cấu hình phần cứng — sửa các hằng số này rồi nạp lại nếu cần.
//! Tác giả: LE HOANG VIET

/// Hiệu ứng mặc định lần đầu (0..=99), sau đó nhớ hiệu ứng đã chọn trong flash.
pub const DEFAULT_EFFECT: u8 = 0;
/// Chế độ tự động chuyển hiệu ứng mặc định lần đầu.
pub const DEFAULT_AUTO: bool = false;
/// Độ sáng tổng 0..=255.
pub const BRIGHTNESS: u8 = 180;
/// Trần dòng điện (mA). 90 LED trắng hết cỡ ≈ 5,4 A nên trần này bảo vệ
/// nguồn/dây: dùng nguồn 5V/5A thì để 2800 là an toàn, nguồn khoẻ hơn
/// và cấp điện hai đầu dây thì có thể nâng lên 4000.
pub const CURRENT_LIMIT_MA: u32 = 2800;
/// Độ nhạy mic 0..=255 (128 = 1.0x). Nhạc nhỏ mà hiệu ứng yếu thì tăng.
pub const MIC_SENSITIVITY: u8 = 5;

/// Lọc chống ồn: phân biệt nhạc với tiếng ồn môi trường (quạt, giao
/// thông, nói chuyện) bằng điểm nhạc 0..100. true = đèn chỉ sáng khi
/// là nhạc thật; false = chỉ dùng cổng âm lượng như cũ.
pub const NOISE_FILTER: bool = true;

/// Tự hiệu chuẩn độ nhạy quanh MIC_SENSITIVITY: chỉ học nền nhiễu khi
/// không có nhạc, đóng băng khi nhạc phát, giới hạn 12..32 khi gốc 20.
pub const AUTO_CALIBRATE: bool = true;
/// true = nhạc giả lập 128 BPM (test LED khi chưa gắn mic).
pub const TEST_MODE: bool = false;
/// true = hiệu ứng gương: chia dây thành 2 đoạn bằng nhau, hiệu ứng
/// dựng trọn trên một đoạn rồi phản chiếu gương sang nửa còn lại.
/// false = hiệu ứng chạy trên cả dây như cũ.
/// (Mặc định lần đầu; sau đó chỉnh số LED/đoạn/loại LED trên panel.)
pub const MIRROR_45_45: bool = true;
/// Số LED mặc định lần đầu (panel chỉnh 1..=300).
pub const LED_COUNT_DEFAULT: u16 = 90;
/// Số đoạn mặc định lần đầu (2 = hiệu ứng gương, panel chỉnh 1..=10).
pub const SEGMENTS_DEFAULT: u8 = 2;
/// Loại LED mặc định: 0 WS2812B, 1 WS2811, 2 SK6812, 3 SK6812 RGBW,
/// 4 WS2812 cũ, 5 WS2811 400kHz. Panel đổi được không cần nạp lại.
pub const LED_TYPE_DEFAULT: u8 = 0;
/// Panel WiFi Lite: mạch chỉ phát AP "LV-LED" (http://192.168.4.1/),
/// không nối WiFi nhà. Đổi mật khẩu AP tại đây (tối thiểu 8 ký tự)
/// nếu không muốn người lạ gần đó vào panel.
pub const WIFI_ENABLED: bool = true;
pub const WIFI_AP_SSID: &str = "LV-LED";
pub const WIFI_AP_PASSWORD: &str = "12345678";

/// Tần số quét LED mặc định cho máy mới: 60 fps. Log mạch thật
/// v2.5.8: 60 fps overrun 0, 120 fps overrun ~29% với hiệu ứng nặng
/// (âm thanh ~3,7 ms + dựng/truyền ~4,3 ms sát khung 8,33 ms).
/// Panel chọn được 30/60/120; dây dài firmware tự cap xuống mốc an
/// toàn (300 LED WS2812B nên dùng 30). Lựa chọn đã lưu được giữ nguyên.
pub const FPS: u32 = 60;

// Chân nối dây (xem README để biết sơ đồ đầy đủ):
// - Dây LED data: GPIO4 (qua điện trở 330 Ω, nên qua 74AHCT125 lên 5V)
// - Mic INMP441: SCK=GPIO6, WS=GPIO7, SD=GPIO10, VDD=3V3,
//   L/R nối GND (kênh trái) hoặc VDD (kênh phải) đều được,
//   firmware đọc cả hai kênh; đừng để L/R thả nổi.
// - Nút bấm: nút BOOT trên board (GPIO9) và/hoặc nút rời GPIO3 xuống GND.
//   Lưu ý: đừng giữ BOOT trong lúc reset/cấp điện (mạch vào chế độ nạp).
/// Đèn báo trên mạch (ESP32-C3 SuperMini/devkit thường GPIO8, active-low:
/// kéo xuống GND là sáng). Board khác chân thì đổi số tại đây (hỗ trợ
/// 2/5/8/20/21), không có đèn onboard thì đặt ONBOARD_LED_ENABLED=false.
/// Nháy lúc khởi động + học ồn 8 giây, TẮT HẲN khi mạch
/// sẵn sàng. Panel WiFi lỗi khởi tạo thì nháy chậm 1 giây báo lỗi.
pub const ONBOARD_LED_ENABLED: bool = true;
pub const ONBOARD_LED_GPIO: u8 = 8;
pub const ONBOARD_LED_ACTIVE_LOW: bool = true;
pub const LED_PIN: &str = "GPIO4";
pub const MIC_PINS: &str = "SCK=GPIO6 WS=GPIO7 SD=GPIO10";
pub const BUTTON_PINS: &str = "BOOT=GPIO9 / external=GPIO3";
