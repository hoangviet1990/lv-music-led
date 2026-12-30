//! Panel điều khiển qua WiFi — bản Lite v2.5.25: chỉ AP "LV-LED".
//! Tác giả: LE HOANG VIET
//!
//! Mạch phát một AP duy nhất "LV-LED" (192.168.4.1) với DHCP server +
//! DNS captive portal tự viết (kết nối xong panel thường tự mở).
//! Không nối WiFi nhà (STA), không mDNS, không mật khẩu panel, không
//! cập nhật OTA — các phần đó ở bản v2.6/v2.7 làm ESP32-C3 một nhân
//! quá tải (overrun ~7,5% khung, log thật v2.7.0) nên bản Lite bỏ hẳn
//! để LED 120 fps + mic luôn được ưu tiên. Cập nhật firmware bằng
//! nạp USB. WiFi lỗi khởi tạo thì chỉ ghi log, LED vẫn chạy.

use alloc::{boxed::Box, vec};
use core::fmt::Write as _;

use esp_hal::peripherals::WIFI;
use esp_radio::wifi::{
    ap::AccessPointConfig, AuthenticationMethodConfig, Config, ControllerConfig, Interface,
    WifiController, WifiRxToken, WifiTxToken,
};
use smoltcp::{
    iface::{
        Config as IfaceConfig, Interface as NetInterface, PollIngressSingleResult, SocketHandle,
        SocketSet,
    },
    phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken},
    socket::{tcp, udp},
    time::{Duration as NetDuration, Instant as NetInstant},
    wire::{EthernetAddress, HardwareAddress, IpAddress, IpCidr, Ipv4Address},
};
use strip_core::{effect_name, effect_name_en};

use crate::config;

/// Lệnh từ panel web, vòng lặp chính áp dụng rồi lưu flash.
#[derive(Clone, Copy)]
pub enum Command {
    SetEffect(u8),
    Next,
    Prev,
    SetAuto(bool),
    SetBrightness(u8),
    SetSens(u8),
    SetMirror(bool),
    SetLedSettings { count: u16, segments: u8, led_type: u8 },
    /// Kiểm tra LED: 0 tắt, 1 trắng, 2 đỏ, 3 xanh lá, 4 xanh dương.
    SetTest(u8),
    /// Ngôn ngữ panel: 0 tiếng Việt, 1 English.
    SetLang(u8),
    /// FPS chọn trên panel: 30, 60 hoặc 120.
    SetFps(u8),
}

/// Trạng thái chia sẻ giữa vòng lặp LED và panel web (cùng một luồng,
/// poll trong vòng lặp chính nên không cần khoá).
pub struct PanelShared {
    pub effect: u8,
    pub auto: bool,
    pub brightness: u8,
    pub sens: u8,
    pub mirror: bool,
    pub led_count: u16,
    pub segments: u8,
    pub led_type: u8,
    /// Chế độ kiểm tra LED đang chạy (0 = tắt) + giây còn lại.
    pub test: u8,
    pub test_secs: u8,
    pub lang: u8,
    pub fps_choice: u8,
    pub fps: u16,
    pub commands: [Option<Command>; 4],
}

impl PanelShared {
    pub fn new(effect: u8, auto: bool, brightness: u8, sens: u8, mirror: bool) -> Self {
        PanelShared {
            effect,
            auto,
            brightness,
            sens,
            mirror,
            led_count: 90,
            segments: 2,
            led_type: 0,
            test: 0,
            test_secs: 0,
            lang: 0,
            fps_choice: 60,
            fps: 60,
            commands: [None; 4],
        }
    }

    /// Đẩy lệnh vào hàng đợi. Lệnh cùng loại (cài đặt LED, độ sáng,
    /// độ nhạy, gương, DJ, ngôn ngữ, FPS, test) gộp đè lên lệnh cũ
    /// chưa áp dụng thay vì xếp hàng — trước đây hàng đợi 4 ô đầy
    /// bởi poll/slider làm lệnh Áp dụng LED bị rơi im lặng, người
    /// dùng phải bấm 2-3 lần. Hàng đợi đầy hẳn thì đè ô cuối.
    fn push(&mut self, cmd: Command) {
        fn kind(c: &Command) -> u8 {
            match c {
                Command::SetEffect(_) => 0,
                Command::Next => 1,
                Command::Prev => 2,
                Command::SetAuto(_) => 3,
                Command::SetBrightness(_) => 4,
                Command::SetSens(_) => 5,
                Command::SetMirror(_) => 6,
                Command::SetLedSettings { .. } => 7,
                Command::SetTest(_) => 8,
                Command::SetLang(_) => 9,
                Command::SetFps(_) => 10,
            }
        }
        for slot in self.commands.iter_mut() {
            if let Some(old) = slot {
                if kind(old) == kind(&cmd) {
                    *slot = Some(cmd);
                    return;
                }
            }
        }
        for slot in self.commands.iter_mut() {
            if slot.is_none() {
                *slot = Some(cmd);
                return;
            }
        }
        self.commands[3] = Some(cmd);
    }
}

// ---------- Bọc Interface của esp-radio thành smoltcp Device ----------

struct WifiDev(Interface);

struct RxTok(WifiRxToken);
impl RxToken for RxTok {
    fn consume<R, F>(self, f: F) -> R
    where
        F: FnOnce(&[u8]) -> R,
    {
        self.0.consume_token(|buf| f(buf))
    }
}

struct TxTok(WifiTxToken);
impl TxToken for TxTok {
    fn consume<R, F>(self, len: usize, f: F) -> R
    where
        F: FnOnce(&mut [u8]) -> R,
    {
        self.0.consume_token(len, f)
    }
}

impl Device for WifiDev {
    type RxToken<'a> = RxTok;
    type TxToken<'a> = TxTok;

    fn receive(&mut self, _timestamp: NetInstant) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        self.0.receive().map(|(rx, tx)| (RxTok(rx), TxTok(tx)))
    }

    fn transmit(&mut self, _timestamp: NetInstant) -> Option<Self::TxToken<'_>> {
        self.0.transmit().map(TxTok)
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.max_transmission_unit = 1492;
        caps.max_burst_size = Some(4);
        caps.medium = Medium::Ethernet;
        caps
    }
}

const AP_IP: Ipv4Address = Ipv4Address::new(192, 168, 4, 1);

struct NetSide {
    device: WifiDev,
    iface: NetInterface,
    sockets: SocketSet<'static>,
}

/// Số khe HTTP song song. Một khe duy nhất là gốc rễ lỗi treo panel
/// sau một thời gian chạy: điện thoại rời WiFi đột ngột (hoặc trình
/// duyệt giữ kết nối keep-alive im lặng) để lại socket ở trạng thái
/// FIN-WAIT/CLOSE-WAIT/ESTABLISHED-idle không bao giờ tự đóng vì
/// smoltcp mặc định không timeout, khe duy nhất không quay lại
/// LISTEN nữa nên panel + captive portal chết cho tới khi reset.
/// Hai khe + timeout cưỡng bức tái chế (xem handle_http) làm một
/// kết nối hỏng không còn chặn được kết nối mới.
const HTTP_SLOTS: usize = 2;
/// Kết nối đã nhận nhưng không gửi request (keep-alive im lặng,
/// captive probe bỏ dở): quá hạn này thì abort để trả khe.
const HTTP_IDLE_TIMEOUT_MS: u64 = 10_000;
/// Gửi response không tiến triển (điện thoại biến mất giữa chừng).
const HTTP_SEND_STALL_MS: u64 = 5_000;
/// Socket kẹt ở trạng thái đóng (FIN-WAIT/CLOSING/LAST-ACK) vì phía
/// kia không ACK FIN nữa.
const HTTP_CLOSING_TIMEOUT_MS: u64 = 3_000;
/// Trần tuổi thọ một kết nối, chống mọi trạng thái lạ còn lại.
const HTTP_CONN_MAX_MS: u64 = 30_000;

struct HttpConn {
    tcp: SocketHandle,
    req: [u8; 2048],
    req_len: usize,
    req_since_ms: u64,
    resp: [u8; 4096],
    resp_len: usize,
    resp_off: usize,
    body: Option<&'static [u8]>,
    body_off: usize,
    sending: bool,
    /// Trạng thái TCP lần poll trước + mốc vào trạng thái đó.
    last_state: tcp::State,
    state_since_ms: u64,
    /// Mốc kết nối rời LISTEN (0 = đang nghe/chưa có khách).
    active_since_ms: u64,
    /// Mốc tiến triển gần nhất (nhận/gửi được byte).
    last_progress_ms: u64,
}

impl HttpConn {
    fn new(tcp: SocketHandle) -> Self {
        HttpConn {
            tcp,
            req: [0; 2048],
            req_len: 0,
            req_since_ms: 0,
            resp: [0; 4096],
            resp_len: 0,
            resp_off: 0,
            body: None,
            body_off: 0,
            sending: false,
            last_state: tcp::State::Closed,
            state_since_ms: 0,
            active_since_ms: 0,
            last_progress_ms: 0,
        }
    }

    fn reset(&mut self, now_ms: u64) {
        self.req_len = 0;
        self.resp_len = 0;
        self.resp_off = 0;
        self.body = None;
        self.body_off = 0;
        self.sending = false;
        self.active_since_ms = 0;
        self.last_progress_ms = now_ms;
        self.state_since_ms = now_ms;
    }
}

/// Một lease DHCP: MAC -> IP + hạn. Bảng nhỏ cố định, hết hạn tự
/// dọn. Trước đây IP suy từ tổng MAC % 50 nên hai điện thoại có thể
/// trùng IP (xung đột địa chỉ, một máy mất panel/captive portal).
#[derive(Clone, Copy)]
struct DhcpLease {
    mac: [u8; 6],
    ip: [u8; 4],
    expires_ms: u64,
}

const DHCP_LEASE_MS: u64 = 86_400_000; // 1 ngày, khớp option 51
const DHCP_POOL_FIRST: u8 = 100;
const DHCP_POOL_LAST: u8 = 149;

pub struct WifiPanel {
    // Giữ controller sống suốt đời panel (drop là tắt radio); giữ
    // quyền truy cập để watchdog khởi tạo lại AP khi radio lỗi.
    controller: Box<WifiController<'static>>,
    net: NetSide,
    dhcp_srv: SocketHandle,
    dns: SocketHandle,
    conns: [HttpConn; HTTP_SLOTS],
    leases: [Option<DhcpLease>; 8],
    ap_mac: [u8; 6],
    last_poll_ms: u64,
    /// Watchdog AP: mốc kiểm tra sức khoẻ radio gần nhất + số lần
    /// HTTP phải cưỡng bức tái chế trong cửa sổ hiện tại.
    last_health_ms: u64,
    recycle_count: u32,
    recycle_window_start_ms: u64,
}

fn ap_config() -> Option<AccessPointConfig> {
    let ssid = config::WIFI_AP_SSID.try_into().ok()?;
    let password = config::WIFI_AP_PASSWORD.try_into().ok()?;
    Some(
        AccessPointConfig::default()
            .with_ssid(ssid)
            .with_channel(6)
            .with_authentication(AuthenticationMethodConfig::Wpa2Personal(password)),
    )
}

fn add_tcp(sockets: &mut SocketSet<'static>) -> SocketHandle {
    let mut socket = tcp::Socket::new(
        tcp::SocketBuffer::new(vec![0u8; 2048]),
        tcp::SocketBuffer::new(vec![0u8; 4096]),
    );
    // smoltcp mặc định KHÔNG timeout/keep-alive: kết nối nửa vời
    // (điện thoại rời WiFi không gửi FIN/RST) kẹt vĩnh viễn. Bật cả
    // hai để socket tự abort khi phía kia biến mất; timeout cưỡng
    // bức ở tầng HTTP (handle_http) là lớp bảo vệ thứ hai.
    socket.set_timeout(Some(NetDuration::from_secs(15)));
    socket.set_keep_alive(Some(NetDuration::from_secs(5)));
    sockets.add(socket)
}

fn add_udp(sockets: &mut SocketSet<'static>, port: u16) -> Option<SocketHandle> {
    let handle = sockets.add(udp::Socket::new(
        udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 4], vec![0u8; 1024]),
        udp::PacketBuffer::new(vec![udp::PacketMetadata::EMPTY; 4], vec![0u8; 1024]),
    ));
    sockets
        .get_mut::<udp::Socket>(handle)
        .bind(port)
        .ok()
        .map(|_| handle)
}

impl WifiPanel {
    /// Khởi tạo AP duy nhất. Lỗi bất kỳ bước nào cũng trả None để
    /// LED vẫn chạy (chỉ mất panel). Scheduler esp-rtos + heap phải
    /// sẵn sàng trước.
    pub fn try_new(wifi: WIFI<'static>) -> Option<Box<Self>> {
        let initial = Config::AccessPoint(ap_config()?);
        let controller_config = ControllerConfig::default().with_initial_config(initial);
        let controller = match WifiController::new(wifi, controller_config) {
            Ok(c) => Box::new(c),
            Err(e) => {
                esp_println::println!("[wifi] init failed: {:?} - LED keeps running", e);
                return None;
            }
        };
        let ap_iface = Interface::try_access_point()?;
        let ap_mac = ap_iface.mac_address();
        let mut device = WifiDev(ap_iface);
        let mut iface = NetInterface::new(
            IfaceConfig::new(HardwareAddress::Ethernet(EthernetAddress(ap_mac))),
            &mut device,
            NetInstant::from_millis(0),
        );
        iface.update_ip_addrs(|addrs| {
            let _ = addrs.push(IpCidr::new(IpAddress::Ipv4(AP_IP), 24));
        });
        let mut net = NetSide {
            device,
            iface,
            sockets: SocketSet::new(vec![]),
        };
        let conns = [HttpConn::new(add_tcp(&mut net.sockets)), HttpConn::new(add_tcp(&mut net.sockets))];
        let dhcp_srv = add_udp(&mut net.sockets, 67)?;
        let dns = add_udp(&mut net.sockets, 53)?;

        esp_println::println!(
            "[wifi] AP '{}' ready - connect and open http://192.168.4.1/",
            config::WIFI_AP_SSID
        );
        Some(Box::new(WifiPanel {
            controller,
            net,
            dhcp_srv,
            dns,
            conns,
            leases: [None; 8],
            ap_mac,
            last_poll_ms: 0,
            last_health_ms: 0,
            recycle_count: 0,
            recycle_window_start_ms: 0,
        }))
    }

    /// Poll mạng một lần; gọi mỗi khung hình từ vòng lặp chính.
    /// Ngân sách nhẹ: một giao diện duy nhất, poll tối đa 20
    /// lần/giây (mỗi ~50 ms, độc lập fps LED). Ingress giới hạn
    /// 8 gói/lần: iface.poll() của smoltcp xả KHÔNG giới hạn mọi
    /// gói đang chờ, một đợt captive-probe/DNS dồn dập có thể
    /// chiếm trọn khung hình; poll_ingress_single có ngân sách
    /// cứng và phần còn lại chờ lần poll sau (50 ms) vẫn kịp.
    pub fn poll(&mut self, now_ms: u64, shared: &mut PanelShared) {
        if now_ms.saturating_sub(self.last_poll_ms) < 50 {
            return;
        }
        self.last_poll_ms = now_ms;
        let ts = NetInstant::from_millis(now_ms as i64);
        self.net.iface.poll_maintenance(ts);
        for _ in 0..8 {
            match self
                .net
                .iface
                .poll_ingress_single(ts, &mut self.net.device, &mut self.net.sockets)
            {
                PollIngressSingleResult::None => break,
                _ => {}
            }
        }
        // DHCP/DNS xử lý trước HTTP và xả tối đa 4 gói mỗi loại:
        // điện thoại mới nối bắn Discover + một loạt truy vấn DNS
        // captive cùng lúc, xử lý 1 gói/50 ms làm captive portal
        // hiện chậm hoặc hết hạn chờ phía điện thoại.
        for _ in 0..4 {
            if !self.handle_dhcp_server(now_ms) {
                break;
            }
        }
        for _ in 0..4 {
            if !self.handle_captive_dns() {
                break;
            }
        }
        self.handle_http(now_ms, shared);
        // Egress sau khi handler đã xếp response/ACK vào socket.
        for _ in 0..2 {
            if self.net.iface.poll_egress(ts, &mut self.net.device, &mut self.net.sockets)
                == smoltcp::iface::PollResult::None
            {
                break;
            }
        }
        self.watchdog(now_ms);
    }

    /// Watchdog AP: 30 giây/lần hỏi radio kênh hiện tại; lỗi thì
    /// cấu hình lại AP (set_config khởi động lại controller) và
    /// tái chế mọi socket HTTP về LISTEN, không cần reset mạch.
    /// Cũng khởi tạo lại AP nếu HTTP phải cưỡng bức tái chế quá
    /// nhiều lần trong 5 phút — dấu hiệu radio/driver đang kẹt
    /// chứ không phải một điện thoại rời mạng bình thường.
    fn watchdog(&mut self, now_ms: u64) {
        if now_ms.saturating_sub(self.recycle_window_start_ms) > 300_000 {
            self.recycle_window_start_ms = now_ms;
            self.recycle_count = 0;
        }
        let mut restart = self.recycle_count >= 12;
        if now_ms.saturating_sub(self.last_health_ms) >= 30_000 {
            self.last_health_ms = now_ms;
            if self.controller.channel().is_err() {
                esp_println::println!("[wifi] AP radio health check failed - restarting AP");
                restart = true;
            }
        }
        if !restart {
            return;
        }
        self.recycle_count = 0;
        self.recycle_window_start_ms = now_ms;
        match ap_config() {
            Some(cfg) => match self.controller.set_config(&Config::AccessPoint(cfg)) {
                Ok(()) => {
                    esp_println::println!(
                        "[wifi] AP '{}' restarted - connect and open http://192.168.4.1/",
                        config::WIFI_AP_SSID
                    );
                }
                Err(e) => {
                    esp_println::println!("[wifi] AP restart failed: {:?}", e);
                }
            },
            None => esp_println::println!("[wifi] AP restart failed: bad AP config"),
        }
        // Socket cũ thuộc phiên radio trước: abort + nghe lại.
        for conn in self.conns.iter_mut() {
            self.net.sockets.get_mut::<tcp::Socket>(conn.tcp).abort();
            conn.reset(now_ms);
            conn.last_state = tcp::State::Closed;
        }
        // Lease giữ nguyên: điện thoại nối lại nhận đúng IP cũ.
    }

    // ---------- DHCP server tối thiểu (phía AP) ----------
    /// Xử lý một gói DHCP; trả true nếu đã lấy được gói (để vòng
    /// poll xả tiếp gói kế), false nếu hàng đợi rỗng.
    fn handle_dhcp_server(&mut self, now_ms: u64) -> bool {
        let socket = self.net.sockets.get_mut::<udp::Socket>(self.dhcp_srv);
        let mut buf = [0u8; 576];
        let Ok((n, _meta)) = socket.recv_slice(&mut buf) else {
            return false;
        };
        if n < 240 || buf[0] != 1 {
            return true; // chỉ nhận BOOTREQUEST
        }
        // Không trả lời chính mình.
        if buf[28..34] == self.ap_mac {
            return true;
        }
        let mut msg_type = 0u8;
        let mut req_ip: Option<[u8; 4]> = None;
        let mut server_id: Option<[u8; 4]> = None;
        let mut i = 240;
        while i + 1 < n {
            let code = buf[i];
            if code == 255 {
                break;
            }
            if code == 0 {
                i += 1;
                continue;
            }
            let len = buf[i + 1] as usize;
            if i + 2 + len > n {
                break;
            }
            if code == 53 && len >= 1 {
                msg_type = buf[i + 2];
            }
            if code == 50 && len >= 4 {
                req_ip = Some([buf[i + 2], buf[i + 3], buf[i + 4], buf[i + 5]]);
            }
            if code == 54 && len >= 4 {
                server_id = Some([buf[i + 2], buf[i + 3], buf[i + 4], buf[i + 5]]);
            }
            i += 2 + len;
        }
        // Request chọn server khác hoặc xin IP ngoài dải AP: bỏ qua.
        if let Some(sid) = server_id {
            if sid != AP_IP.octets() {
                return true;
            }
        }
        if msg_type == 3 {
            if let Some(ip) = req_ip {
                if ip[0..3] != [192, 168, 4] {
                    return true;
                }
            }
        }
        let reply_type = match msg_type {
            1 => 2, // Offer
            3 => 5, // Ack
            7 => {
                // Release: trả lease ngay để máy khác dùng IP đó.
                let mac: [u8; 6] = buf[28..34].try_into().unwrap();
                for slot in self.leases.iter_mut() {
                    if slot.map_or(false, |l| l.mac == mac) {
                        *slot = None;
                    }
                }
                return true;
            }
            _ => return true,
        };
        let mac: [u8; 6] = buf[28..34].try_into().unwrap();
        let yiaddr = self.lease_ip(mac, req_ip, now_ms);

        let mut out = [0u8; 300];
        out[0] = 2; // BOOTREPLY
        out[1] = 1; // Ethernet
        out[2] = 6; // hlen
        out[4..8].copy_from_slice(&buf[4..8]); // xid
        out[10] = 0x80; // broadcast flag
        out[16..20].copy_from_slice(&yiaddr);
        out[20..24].copy_from_slice(&AP_IP.octets());
        out[28..34].copy_from_slice(&buf[28..34]); // chaddr
        out[236..240].copy_from_slice(&[99, 130, 83, 99]); // magic cookie
        let mut o = 240;
        let opt = |out: &mut [u8; 300], o: &mut usize, code: u8, data: &[u8]| {
            out[*o] = code;
            out[*o + 1] = data.len() as u8;
            out[*o + 2..*o + 2 + data.len()].copy_from_slice(data);
            *o += 2 + data.len();
        };
        opt(&mut out, &mut o, 53, &[reply_type]);
        opt(&mut out, &mut o, 54, &AP_IP.octets()); // server id
        opt(&mut out, &mut o, 51, &86400u32.to_be_bytes()); // lease 1 ngày
        opt(&mut out, &mut o, 1, &[255, 255, 255, 0]); // subnet
        opt(&mut out, &mut o, 3, &AP_IP.octets()); // gateway
        opt(&mut out, &mut o, 6, &AP_IP.octets()); // DNS
        // Option 114 (RFC 8910): URL captive portal cho Android mới
        opt(&mut out, &mut o, 114, b"http://192.168.4.1/");
        out[o] = 255;
        o += 1;

        let socket = self.net.sockets.get_mut::<udp::Socket>(self.dhcp_srv);
        let sent = socket
            .send_slice(&out[..o], (IpAddress::Ipv4(Ipv4Address::BROADCAST), 68))
            .is_ok();
        if sent && reply_type == 5 {
            esp_println::println!(
                "[wifi] DHCP lease {}.{}.{}.{} -> {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                yiaddr[0], yiaddr[1], yiaddr[2], yiaddr[3],
                mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
            );
        }
        true
    }

    /// Cấp/gia hạn IP cho một MAC: ưu tiên lease cũ của chính máy,
    /// rồi IP máy xin (nếu trong dải và chưa ai giữ), rồi IP trống
    /// đầu tiên trong pool. Lease hết hạn bị dọn trước khi cấp.
    /// Bảng đầy (8 máy) thì tái dùng lease sắp hết hạn nhất —
    /// không bao giờ cấp trùng IP cho hai máy còn hạn.
    fn lease_ip(&mut self, mac: [u8; 6], req_ip: Option<[u8; 4]>, now_ms: u64) -> [u8; 4] {
        for slot in self.leases.iter_mut() {
            if slot.map_or(false, |l| l.expires_ms <= now_ms) {
                *slot = None;
            }
        }
        let expires_ms = now_ms.saturating_add(DHCP_LEASE_MS);
        // Lease cũ của chính máy: gia hạn, giữ nguyên IP.
        for slot in self.leases.iter_mut() {
            if let Some(lease) = slot {
                if lease.mac == mac {
                    lease.expires_ms = expires_ms;
                    return lease.ip;
                }
            }
        }
        let taken = |leases: &[Option<DhcpLease>; 8], ip: [u8; 4]| {
            leases.iter().any(|l| l.map_or(false, |l| l.ip == ip))
        };
        let mut chosen: Option<[u8; 4]> = None;
        if let Some(ip) = req_ip {
            if ip[0..3] == [192, 168, 4]
                && (DHCP_POOL_FIRST..=DHCP_POOL_LAST).contains(&ip[3])
                && !taken(&self.leases, ip)
            {
                chosen = Some(ip);
            }
        }
        if chosen.is_none() {
            for host in DHCP_POOL_FIRST..=DHCP_POOL_LAST {
                let ip = [192, 168, 4, host];
                if !taken(&self.leases, ip) {
                    chosen = Some(ip);
                    break;
                }
            }
        }
        // Pool cạn về lý thuyết không xảy ra (50 IP, bảng 8 lease);
        // dự phòng IP đầu pool thay vì không trả lời DHCP.
        let ip = chosen.unwrap_or([192, 168, 4, DHCP_POOL_FIRST]);
        let lease = DhcpLease { mac, ip, expires_ms };
        if let Some(slot) = self.leases.iter_mut().find(|s| s.is_none()) {
            *slot = Some(lease);
        } else if let Some(slot) = self
            .leases
            .iter_mut()
            .min_by_key(|s| s.map_or(u64::MAX, |l| l.expires_ms))
        {
            *slot = Some(lease);
        }
        ip
    }

    // ---------- DNS captive portal (phía AP) ----------
    fn handle_captive_dns(&mut self) -> bool {
        let socket = self.net.sockets.get_mut::<udp::Socket>(self.dns);
        let mut buf = [0u8; 512];
        let Ok((n, meta)) = socket.recv_slice(&mut buf) else {
            return false;
        };
        let Some((question_end, qtype)) = parse_dns_question(&buf[..n]) else {
            return true;
        };
        let mut out = [0u8; 512];
        if question_end > out.len() {
            return true;
        }
        out[..question_end].copy_from_slice(&buf[..question_end]);
        out[2] = 0x85; // QR=1, AA=1
        out[3] = 0x80; // RA=1, RCODE=0
        out[6] = 0;
        out[7] = if qtype == 1 { 1 } else { 0 }; // A: 1 answer; khác: NODATA
        out[8] = 0;
        out[9] = 0;
        out[10] = 0;
        out[11] = 0;
        let mut o = question_end;
        if qtype == 1 {
            let answer: [u8; 16] = [0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 168, 4, 1];
            if o + answer.len() > out.len() {
                return true;
            }
            out[o..o + answer.len()].copy_from_slice(&answer);
            o += answer.len();
        }
        let socket = self.net.sockets.get_mut::<udp::Socket>(self.dns);
        let _ = socket.send_slice(&out[..o], meta.endpoint);
        true
    }

}

/// Phân tích câu hỏi DNS đầu tiên: trả (vị trí hết question, qtype).
fn parse_dns_question(buf: &[u8]) -> Option<(usize, u16)> {
    let n = buf.len();
    if n < 12 {
        return None;
    }
    let qdcount = u16::from_be_bytes([buf[4], buf[5]]);
    if qdcount == 0 || buf[2] & 0x80 != 0 {
        return None;
    }
    let mut i = 12usize;
    loop {
        if i >= n {
            return None;
        }
        let len = buf[i] as usize;
        if len == 0 {
            i += 1;
            break;
        }
        if len & 0xC0 != 0 || i + 1 + len > n {
            return None;
        }
        i += 1 + len;
    }
    if i + 4 > n {
        return None;
    }
    let qtype = u16::from_be_bytes([buf[i], buf[i + 1]]);
    Some((i + 4, qtype))
}


impl WifiPanel {
    // ---------- HTTP panel ----------
    /// Phục vụ tối đa HTTP_SLOTS kết nối song song, mỗi khe có
    /// timeout cưỡng bức tái chế. Đây là phần sửa gốc lỗi "chạy
    /// một lúc panel/captive portal không vào được, reset mới hết":
    /// trước đây một socket duy nhất, không timeout nào ngoài
    /// request dở 5 giây — điện thoại rời WiFi đột ngột để lại
    /// socket FIN-WAIT/CLOSE-WAIT/idle vĩnh viễn, không bao giờ
    /// quay lại LISTEN. Nay mọi trạng thái đều có hạn chót, quá
    /// hạn là abort + nghe lại, và khe thứ hai vẫn phục vụ trong
    /// lúc khe kia chờ tái chế.
    fn handle_http(&mut self, now_ms: u64, shared: &mut PanelShared) {
        for idx in 0..HTTP_SLOTS {
            self.handle_http_slot(idx, now_ms, shared);
        }
    }

    fn recycle_http(&mut self, idx: usize, now_ms: u64, reason: &str) {
        let conn = &mut self.conns[idx];
        let state = self.net.sockets.get_mut::<tcp::Socket>(conn.tcp).state();
        esp_println::println!(
            "[wifi] HTTP slot {} recycled ({}, state {})",
            idx, reason, state
        );
        self.net.sockets.get_mut::<tcp::Socket>(conn.tcp).abort();
        conn.reset(now_ms);
        conn.last_state = tcp::State::Closed;
        self.recycle_count = self.recycle_count.saturating_add(1);
    }

    fn handle_http_slot(&mut self, idx: usize, now_ms: u64, shared: &mut PanelShared) {
        // Theo dõi chuyển trạng thái + phát hiện khách mới.
        {
            let conn = &mut self.conns[idx];
            let socket = self.net.sockets.get_mut::<tcp::Socket>(conn.tcp);
            let state = socket.state();
            if state != conn.last_state {
                if conn.last_state == tcp::State::Listen
                    && matches!(state, tcp::State::SynReceived | tcp::State::Established)
                {
                    conn.active_since_ms = now_ms;
                    conn.last_progress_ms = now_ms;
                    if let Some(peer) = socket.remote_endpoint() {
                        esp_println::println!("[wifi] HTTP client {} slot {}", peer, idx);
                    }
                }
                conn.last_state = state;
                conn.state_since_ms = now_ms;
            }
        }

        if self.conns[idx].sending {
            let mut progressed = false;
            {
                let (net, conn) = (&mut self.net, &mut self.conns[idx]);
                let socket = net.sockets.get_mut::<tcp::Socket>(conn.tcp);
                if socket.can_send() {
                    if conn.resp_off < conn.resp_len {
                        // Giới hạn 1 KB mỗi lần poll để gửi panel/JSON
                        // không chiếm trọn một khung hình.
                        let end = (conn.resp_off + 1024).min(conn.resp_len);
                        let chunk = &conn.resp[conn.resp_off..end];
                        if let Ok(sent) = socket.send_slice(chunk) {
                            conn.resp_off += sent;
                            progressed = sent > 0;
                        }
                    } else if let Some(body) = conn.body {
                        if conn.body_off < body.len() {
                            let end = (conn.body_off + 1024).min(body.len());
                            let chunk = &body[conn.body_off..end];
                            if let Ok(sent) = socket.send_slice(chunk) {
                                conn.body_off += sent;
                                progressed = sent > 0;
                            }
                        }
                    }
                }
            }
            if progressed {
                self.conns[idx].last_progress_ms = now_ms;
            }
            let conn = &self.conns[idx];
            let socket = self.net.sockets.get_mut::<tcp::Socket>(conn.tcp);
            let peer_gone = !socket.is_open() && !socket.is_listening();
            let done = peer_gone
                || (conn.resp_off >= conn.resp_len
                    && conn.body.map_or(true, |b| conn.body_off >= b.len()));
            if done {
                // Đóng lịch sự; nếu phía kia không ACK FIN, timeout
                // trạng thái đóng ở dưới sẽ abort sau 3 giây.
                self.net.sockets.get_mut::<tcp::Socket>(conn.tcp).close();
                let conn = &mut self.conns[idx];
                conn.sending = false;
                conn.req_len = 0;
                conn.last_progress_ms = now_ms;
                return;
            }
            if now_ms.saturating_sub(conn.last_progress_ms) > HTTP_SEND_STALL_MS {
                self.recycle_http(idx, now_ms, "send stall");
            }
            return;
        }

        // Chưa gửi: nghe / nhận request / kiểm tra timeout.
        let state = {
            let conn = &self.conns[idx];
            self.net.sockets.get_mut::<tcp::Socket>(conn.tcp).state()
        };
        match state {
            tcp::State::Closed | tcp::State::TimeWait => {
                let conn = &mut self.conns[idx];
                conn.reset(now_ms);
                let _ = self.net.sockets.get_mut::<tcp::Socket>(conn.tcp).listen(80);
                return;
            }
            tcp::State::Listen => return,
            tcp::State::FinWait1
            | tcp::State::FinWait2
            | tcp::State::Closing
            | tcp::State::LastAck => {
                if now_ms.saturating_sub(self.conns[idx].state_since_ms)
                    > HTTP_CLOSING_TIMEOUT_MS
                {
                    self.recycle_http(idx, now_ms, "closing timeout");
                }
                return;
            }
            _ => {}
        }

        // SynReceived / Established / CloseWait: nhận dữ liệu nếu có.
        let mut received = 0usize;
        {
            let (net, conn) = (&mut self.net, &mut self.conns[idx]);
            let socket = net.sockets.get_mut::<tcp::Socket>(conn.tcp);
            if socket.can_recv() {
                if conn.req_len == 0 {
                    conn.req_since_ms = now_ms;
                }
                let space = conn.req.len() - conn.req_len;
                if space > 0 {
                    if let Ok(n) = socket.recv_slice(&mut conn.req[conn.req_len..]) {
                        conn.req_len += n;
                        received = n;
                    }
                }
            }
        }
        if received > 0 {
            self.conns[idx].last_progress_ms = now_ms;
        }

        let conn = &self.conns[idx];
        let complete = request_complete(&conn.req[..conn.req_len])
            || conn.req_len >= conn.req.len();
        if complete && conn.req_len > 0 {
            self.process_request(idx, shared);
            let conn = &mut self.conns[idx];
            conn.sending = true;
            conn.last_progress_ms = now_ms;
            return;
        }
        // Các hạn chót tái chế còn lại.
        let conn = &self.conns[idx];
        if state == tcp::State::CloseWait && conn.req_len == 0 {
            // Khách đã FIN mà không gửi request: đóng ngay.
            self.recycle_http(idx, now_ms, "close-wait idle");
        } else if conn.req_len > 0
            && now_ms.saturating_sub(conn.req_since_ms) > 5000
        {
            self.recycle_http(idx, now_ms, "partial request timeout");
        } else if conn.req_len == 0
            && conn.active_since_ms != 0
            && now_ms.saturating_sub(conn.last_progress_ms) > HTTP_IDLE_TIMEOUT_MS
        {
            self.recycle_http(idx, now_ms, "idle timeout");
        } else if conn.active_since_ms != 0
            && now_ms.saturating_sub(conn.active_since_ms) > HTTP_CONN_MAX_MS
        {
            self.recycle_http(idx, now_ms, "connection too old");
        }
    }

    fn process_request(&mut self, idx: usize, shared: &mut PanelShared) {
        // Sao chép request ra buffer riêng để mượn &mut self tự do
        let mut req_copy = [0u8; 2048];
        let req_len = self.conns[idx].req_len;
        req_copy[..req_len].copy_from_slice(&self.conns[idx].req[..req_len]);
        let text = core::str::from_utf8(&req_copy[..req_len]).unwrap_or("");
        let first_line = text.lines().next().unwrap_or("");
        let mut parts = first_line.split_whitespace();
        let method = parts.next().unwrap_or("GET");
        let path = parts.next().unwrap_or("/");
        let (route, query) = match path.split_once('?') {
            Some((r, q)) => (r, q),
            None => (path, ""),
        };
        let param = |key: &str| -> Option<u32> {
            for pair in query.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    if k == key {
                        return v.parse().ok();
                    }
                }
            }
            None
        };
        let body_text = text.split("\r\n\r\n").nth(1).unwrap_or("");
        esp_println::println!("[wifi] HTTP {} {} slot {}", method, route, idx);
        let conn = &mut self.conns[idx];

        conn.resp_off = 0;
        conn.body = None;
        conn.body_off = 0;

        // Captive portal: endpoint kiểm tra Internet của điện thoại
        // và mọi Host lạ đều chuyển hướng về panel.
        let host_ok = text.lines().any(|line| {
            line.len() >= 5
                && line[..5].eq_ignore_ascii_case("host:")
                && line[5..].trim_start().starts_with("192.168.4.1")
        });
        let captive_path = matches!(
            route,
            "/generate_204" | "/gen_204" | "/hotspot-detect.html"
                | "/library/test/success.html" | "/connecttest.txt"
                | "/ncsi.txt" | "/canonical.html" | "/success.txt"
                | "/redirect" | "/fwlink"
        );
        if captive_path || (!host_ok && !route.starts_with("/api/")) {
            write_redirect(conn);
            return;
        }

        match route {
            "/" | "/index.html" => {
                write_header(conn, "text/html; charset=utf-8", PANEL_HTML.len());
                conn.body = Some(PANEL_HTML.as_bytes());
            }
            "/api/status" => {
                let mut body = [0u8; 512];
                let mut w = SliceWriter { buf: &mut body, len: 0 };
                let _ = write!(
                    w,
                    "{{\"effect\":{},\"name\":\"{}\",\"name_en\":\"{}\",\"auto\":{},\"brightness\":{},\"sens\":{},\"mirror\":{}",
                    shared.effect,
                    effect_name(shared.effect),
                    effect_name_en(shared.effect),
                    shared.auto,
                    shared.brightness,
                    shared.sens,
                    shared.mirror
                );
                let _ = write!(
                    w,
                    ",\"led_count\":{},\"segments\":{},\"led_type\":{},\"test\":{},\"test_secs\":{}",
                    shared.led_count, shared.segments, shared.led_type, shared.test,
                    shared.test_secs
                );
                let _ = write!(
                    w,
                    ",\"version\":\"{}\",\"lang\":{},\"fps\":{},\"fps_choice\":{}",
                    env!("CARGO_PKG_VERSION"), shared.lang, shared.fps, shared.fps_choice
                );
                let _ = write!(w, "}}");
                let len = w.len;
                write_body(conn, "application/json", &body[..len]);
            }
            "/api/names" => {
                let mut body = [0u8; 3072];
                let mut w = SliceWriter { buf: &mut body, len: 0 };
                let _ = write!(w, "[");
                for i in 0..100u8 {
                    if i > 0 {
                        let _ = write!(w, ",");
                    }
                    let _ = write!(w, "\"{}\"", effect_name(i));
                }
                let _ = write!(w, "]");
                let len = w.len;
                write_body(conn, "application/json", &body[..len]);
            }
            "/api/led" => {
                if method != "POST" {
                    write_body(conn, "application/json", b"{\"ok\":false}");
                    return;
                }
                let mut buf = [0u8; 16];
                let n = form_value(body_text, "count", &mut buf);
                let count: u16 = core::str::from_utf8(&buf[..n]).unwrap_or("").parse().unwrap_or(90);
                let n = form_value(body_text, "segments", &mut buf);
                let seg: u8 = core::str::from_utf8(&buf[..n]).unwrap_or("").parse().unwrap_or(2);
                let n = form_value(body_text, "type", &mut buf);
                let code: u8 = core::str::from_utf8(&buf[..n]).unwrap_or("").parse().unwrap_or(0);
                let count = count.clamp(1, 300);
                let seg = seg.clamp(1, 10);
                let code = code.min(5);
                shared.push(Command::SetLedSettings {
                    count,
                    segments: seg,
                    led_type: code,
                });
                // Cập nhật trạng thái ngay: /api/status kế tiếp đã
                // hiện giá trị mới dù vòng lặp chính chưa áp dụng
                // lệnh (trước đây panel đọc lại giá trị cũ và ghi đè
                // ô nhập, trông như phải bấm Áp dụng 2-3 lần).
                shared.led_count = count;
                shared.segments = seg;
                shared.led_type = code;
                shared.mirror = seg == 2;
                let mut body = [0u8; 128];
                let mut w = SliceWriter { buf: &mut body, len: 0 };
                let _ = write!(
                    w,
                    "{{\"ok\":true,\"led_count\":{},\"segments\":{},\"led_type\":{}}}",
                    count, seg, code
                );
                let len = w.len;
                write_body(conn, "application/json", &body[..len]);
            }
            "/api/test" => {
                // /api/test?mode=white|red|green|blue|off
                let mut mode = 0u8;
                for pair in query.split('&') {
                    if let Some((k, v)) = pair.split_once('=') {
                        if k == "mode" {
                            mode = match v {
                                "white" => 1,
                                "red" => 2,
                                "green" => 3,
                                "blue" => 4,
                                _ => 0,
                            };
                        }
                    }
                }
                shared.push(Command::SetTest(mode));
                write_ok(conn);
            }
            "/api/effect" => {
                if let Some(n) = param("n") {
                    let n = (n % 100) as u8;
                    shared.effect = n;
                    shared.push(Command::SetEffect(n));
                }
                let mut body = [0u8; 64];
                let mut w = SliceWriter { buf: &mut body, len: 0 };
                let _ = write!(w, "{{\"ok\":true,\"effect\":{}}}", shared.effect);
                let len = w.len;
                write_body(conn, "application/json", &body[..len]);
            }
            "/api/next" => {
                shared.effect = (shared.effect + 1) % 100;
                shared.push(Command::Next);
                write_ok(conn);
            }
            "/api/prev" => {
                shared.effect = (shared.effect + 99) % 100;
                shared.push(Command::Prev);
                write_ok(conn);
            }
            "/api/auto" => {
                if let Some(on) = param("on") {
                    shared.push(Command::SetAuto(on != 0));
                }
                write_ok(conn);
            }
            "/api/brightness" => {
                if let Some(v) = param("v") {
                    shared.push(Command::SetBrightness(v.min(255) as u8));
                }
                write_ok(conn);
            }
            "/api/sens" => {
                if let Some(v) = param("v") {
                    shared.push(Command::SetSens(v.clamp(1, 25) as u8));
                }
                write_ok(conn);
            }
            "/api/lang" => {
                if let Some(v) = param("v") {
                    shared.push(Command::SetLang((v != 0) as u8));
                }
                write_ok(conn);
            }
            "/api/fps" => {
                if let Some(v) = param("v") {
                    let choice = match v { 30 => 30, 120 => 120, _ => 60 };
                    shared.push(Command::SetFps(choice));
                    shared.fps_choice = choice;
                }
                write_ok(conn);
            }
            "/api/mirror" => {
                if let Some(on) = param("on") {
                    shared.push(Command::SetMirror(on != 0));
                }
                write_ok(conn);
            }
            _ => {
                if route.starts_with("/api/") {
                    write_body(conn, "text/plain", b"404");
                } else {
                    write_redirect(conn);
                }
            }
        }
    }
}

fn request_complete(req: &[u8]) -> bool {
    let Some(header_end) = req.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let text = core::str::from_utf8(&req[..header_end]).unwrap_or("");
    let mut content_length = 0usize;
    for line in text.lines() {
        if line.len() > 15 && line[..15].eq_ignore_ascii_case("content-length:") {
            content_length = line[15..].trim().parse().unwrap_or(0);
        }
    }
    req.len() >= header_end + 4 + content_length
}

/// Lấy giá trị form url-encoded, giải mã %XX và dấu +. Trả độ dài byte.
fn form_value(body: &str, key: &str, out: &mut [u8]) -> usize {
    for pair in body.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k != key {
                continue;
            }
            let bytes = v.as_bytes();
            let mut written = 0;
            let mut i = 0;
            while i < bytes.len() && written < out.len() {
                match bytes[i] {
                    b'+' => {
                        out[written] = b' ';
                        written += 1;
                        i += 1;
                    }
                    b'%' if i + 2 < bytes.len() => {
                        let hex = |b: u8| -> Option<u8> {
                            match b {
                                b'0'..=b'9' => Some(b - b'0'),
                                b'a'..=b'f' => Some(b - b'a' + 10),
                                b'A'..=b'F' => Some(b - b'A' + 10),
                                _ => None,
                            }
                        };
                        match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                            (Some(h), Some(l)) => {
                                out[written] = h * 16 + l;
                                written += 1;
                                i += 3;
                            }
                            _ => {
                                out[written] = bytes[i];
                                written += 1;
                                i += 1;
                            }
                        }
                    }
                    b => {
                        out[written] = b;
                        written += 1;
                        i += 1;
                    }
                }
            }
            return written;
        }
    }
    0
}

fn write_header(conn: &mut HttpConn, content_type: &str, content_len: usize) {
    let mut w = SliceWriter { buf: &mut conn.resp, len: 0 };
    let _ = write!(
        w,
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        content_type, content_len
    );
    conn.resp_len = w.len;
}

fn write_body(conn: &mut HttpConn, content_type: &str, body: &[u8]) {
    write_header(conn, content_type, body.len());
    let start = conn.resp_len;
    let n = body.len().min(conn.resp.len() - start);
    conn.resp[start..start + n].copy_from_slice(&body[..n]);
    conn.resp_len += n;
}

fn write_ok(conn: &mut HttpConn) {
    write_body(conn, "application/json", b"{\"ok\":true}");
}

fn write_redirect(conn: &mut HttpConn) {
    let body = b"<!DOCTYPE html><html><head><meta http-equiv=\"refresh\" content=\"0;url=http://192.168.4.1/\"></head><body><a href=\"http://192.168.4.1/\">LV LED Panel</a></body></html>";
    let mut w = SliceWriter { buf: &mut conn.resp, len: 0 };
    let _ = write!(
        w,
        "HTTP/1.1 302 Found\r\nLocation: http://192.168.4.1/\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        body.len()
    );
    conn.resp_len = w.len;
    let start = conn.resp_len;
    conn.resp[start..start + body.len()].copy_from_slice(body);
    conn.resp_len += body.len();
}

struct SliceWriter<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl core::fmt::Write for SliceWriter<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let bytes = s.as_bytes();
        if self.len + bytes.len() > self.buf.len() {
            return Err(core::fmt::Error);
        }
        self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        Ok(())
    }
}

/// Trang panel: một file HTML nhúng sẵn, giao diện Neon Glass
/// (gradient tím hồng, thẻ kính mờ, logo LV), tiếng Việt/English,
/// lưới 100 hiệu ứng theo nhóm.
/// Panel chỉ đọc trạng thái một lần khi mở và sau mỗi thao tác của
/// người dùng, không poll định kỳ — mở panel để yên không gây overrun.
const PANEL_HTML: &str = r#"<!DOCTYPE html>
<html lang="vi"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>LV Music LED · Neon Glass</title>
<style>
*{box-sizing:border-box}
html,body{overscroll-behavior:none}
body{touch-action:pan-y;margin:0;padding:16px;max-width:680px;margin:auto;color:#fff;font-family:system-ui,sans-serif;
background:linear-gradient(160deg,#1e1b4b 0%,#581c87 55%,#831843 100%);background-attachment:fixed;min-height:100vh}
h1{font-size:22px;margin:4px 0 2px;letter-spacing:.3px}
.sub{color:rgba(255,255,255,.75);font-size:13px;margin-bottom:14px}
.card{background:rgba(255,255,255,.13);backdrop-filter:blur(14px);-webkit-backdrop-filter:blur(14px);
border:1px solid rgba(255,255,255,.25);border-radius:18px;padding:14px;margin-bottom:12px;
box-shadow:0 8px 32px rgba(0,0,0,.25)}
.card h2{font-size:16px;margin:2px 0 8px}
.row{display:flex;gap:10px;align-items:center}
button{background:rgba(255,255,255,.16);color:#fff;border:1px solid rgba(255,255,255,.25);
border-radius:12px;padding:12px 14px;font-size:15px;flex:1;cursor:pointer}
button:active{transform:scale(.98)}
button.on{background:linear-gradient(90deg,#d946ef,#ec4899);border-color:transparent;font-weight:700;
box-shadow:0 4px 18px rgba(217,70,239,.45)}
button.tw{background:rgba(255,255,255,.9);color:#1e1b4b;font-weight:700}
button.tr{background:rgba(220,38,38,.55)}
button.tg{background:rgba(22,163,74,.55)}
button.tb{background:rgba(37,99,235,.55)}
button.testcur{outline:3px solid #fff;outline-offset:1px;font-weight:800}
.now{font-size:19px;font-weight:800;margin:2px 0}
.ctl{align-items:stretch}
.ctlbtn{display:flex;align-items:center;justify-content:center;gap:6px;min-width:0;
height:48px;padding:8px 6px;white-space:nowrap}
.ctlbtn.wide{flex:1.5}
.ctlbtn .lbl{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.badge{flex:0 0 auto;font-size:10px;font-weight:800;letter-spacing:.4px;line-height:1.4;
padding:2px 7px;border-radius:99px;background:rgba(0,0,0,.28);border:1px solid rgba(255,255,255,.35)}
button.on .badge{background:rgba(255,255,255,.28)}
@media(max-width:420px){.ctl{gap:8px}.ctlbtn{font-size:13px;padding:8px 4px;gap:4px}
.badge{font-size:9px;padding:2px 5px}}
.chips{display:flex;gap:6px;overflow-x:auto;padding-bottom:8px;scrollbar-width:none;overscroll-behavior:contain;touch-action:pan-x pan-y}
.chips button{flex:0 0 auto;padding:7px 12px;font-size:12px;border-radius:99px}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(128px,1fr));gap:8px;max-height:320px;overflow-y:auto;overscroll-behavior:contain;touch-action:pan-y;-webkit-overflow-scrolling:touch}
.grid button{touch-action:pan-y;cursor:pointer;font-size:12px;padding:10px 8px;text-align:left;line-height:1.35}
.grid button.cur{background:linear-gradient(135deg,#d946ef,#ec4899);border-color:transparent;font-weight:700}
input[type=range]{width:100%;accent-color:#e879f9;touch-action:pan-x}
input[type=number],select{width:100%;padding:11px 12px;margin:4px 0 10px;border-radius:12px;
border:1px solid rgba(255,255,255,.3);background:rgba(0,0,0,.25);color:#fff;font-size:15px}
input::placeholder{color:rgba(255,255,255,.5)}
label{font-size:14px;color:rgba(255,255,255,.9);display:flex;justify-content:space-between;margin-top:8px}
.note{font-size:12px;color:rgba(255,255,255,.7);line-height:1.5}
.foot{text-align:center;color:rgba(255,255,255,.55);font-size:12px;margin:16px 0 6px}
</style></head><body>
<h1><img src="data:image/png;base64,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" alt="LV" style="height:44px;vertical-align:-12px;margin-right:8px">LV Music LED</h1>
<div class="sub">Điều khiển LED theo nhạc ESP32-C3 · Neon Glass</div>
<div class="row" style="margin-bottom:12px"><button id="langvi" onclick="setLang(0,true)">Tiếng Việt</button><button id="langen" onclick="setLang(1,true)">English</button></div>

<div class="card">
<div class="now" id="now">—</div>
<div class="row ctl"><button class="ctlbtn" onclick="stepEffect(-1)"><span class="lbl">◀ Trước</span></button>
<button id="dj" class="ctlbtn wide" onclick="toggleAuto()"><span class="lbl">DJ tự động</span><span class="badge" id="djbadge">TẮT</span></button>
<button class="ctlbtn" onclick="stepEffect(1)"><span class="lbl">Tiếp ▶</span></button></div>
<p></p>
<div class="row ctl"><button id="mir" class="ctlbtn" onclick="toggleMirror()"><span class="lbl">Hiệu ứng gương</span><span class="badge" id="mirbadge">TẮT</span></button></div>
</div>

<div class="card">
<div class="chips" id="chips"></div>
<div class="grid" id="grid"></div>
</div>

<div class="card">
<label>Độ sáng <span id="bv"></span></label>
<input type="range" id="br" min="10" max="255" onchange="cmd('/api/brightness?v='+this.value)">
<label>Độ nhạy mic <span id="sv"></span></label>
<input type="range" id="se" min="0" max="100" value="50" onchange="cmd('/api/sens?v='+sensFromSlider(this.value))">
<label>Tốc độ khung hình (fps)</label>
<select id="fpssel" onchange="cmd('/api/fps?v='+this.value)">
<option value="60">60 fps — mặc định, mượt và ổn định</option>
<option value="30">30 fps — dây dài 300 LED nên dùng</option>
<option value="120">120 fps — mượt nhất, có thể trễ khung</option>
</select>
<p class="note" id="fpsnote"></p>
</div>

<div class="card">
<h2>Kiểm tra LED</h2>
<p class="note">Sáng toàn dây một màu để đo công suất tiêu thụ và kiểm tra từng kênh màu,
ở mức độ sáng thanh trượt hiện tại. Tự tắt sau 30 giây; bấm hiệu ứng/Trước/Tiếp/DJ,
nút trên mạch hoặc Tắt test là thoát ngay về nhạc.</p>
<div class="row ctl">
<button class="ctlbtn tw" data-test="1" onclick="cmd('/api/test?mode=white')">Trắng</button>
<button class="ctlbtn tr" data-test="2" onclick="cmd('/api/test?mode=red')">Đỏ</button>
<button class="ctlbtn tg" data-test="3" onclick="cmd('/api/test?mode=green')">Xanh lá</button>
<button class="ctlbtn tb" data-test="4" onclick="cmd('/api/test?mode=blue')">Xanh dương</button>
</div>
<p></p>
<div class="row ctl"><button class="ctlbtn" data-test="0" onclick="cmd('/api/test?mode=off')">Tắt test</button></div>
<p class="note" id="testst"></p>
<p class="note" id="testnote"></p>
</div>

<div class="card">
<h2>Cài đặt LED</h2>
<label>Số LED trên dây (1–300)</label>
<input type="number" id="lcount" min="1" max="300" value="90" oninput="ledDirty=true;ledNote()">
<label>Số đoạn (1 = cả dây, 2 = hiệu ứng gương, tối đa 10)</label>
<input type="number" id="lseg" min="1" max="10" value="2" oninput="ledDirty=true">
<label>Loại LED (1 dây data GPIO4)</label>
<select id="ltype" onchange="ledDirty=true;ledNote()" style="width:100%;padding:11px 12px;margin:4px 0 10px;border-radius:12px;border:1px solid rgba(255,255,255,.3);background:rgba(0,0,0,.35);color:#fff;font-size:15px">
<option value="0">WS2812B (GRB, 5V) — mặc định</option>
<option value="1">WS2811 (RGB, thường 12V, 3 LED/IC)</option>
<option value="2">SK6812 (GRB, 5V)</option>
<option value="3">SK6812 RGBW (GRBW, có LED trắng)</option>
<option value="4">WS2812 đời cũ (GRB)</option>
<option value="5">WS2811 400kHz (RGB, dây dài/chậm)</option>
</select>
<p class="note" id="lnote"></p><p class="note" id="lmsg"></p>
<div class="row"><button class="on" onclick="saveLed()">Áp dụng cài đặt LED</button></div>
<p class="note">Áp dụng ngay không cần nạp lại, lưu vào flash. APA102/SK9822 (2 dây SPI) chưa hỗ trợ.
Đổi loại LED mà màu sai thứ tự thì chọn lại loại đúng GRB/RGB.</p>
</div>

<div class="foot">LE HOANG VIET · LV Music LED v2.5.25 Lite</div>

<script>
let S={},fam=-1,ledDirty=false,LANG=0;
const NAMES_VI=["Noise Cau Vong", "Noise Party", "Noise Lava", "Noise May Troi", "Noise Dai Duong", "Noise Rung Xanh", "Noise Pacifica", "Noise Hoang Hon", "Noise Than Hong", "Noise Guong Party", "Pride2015", "Pacifica Song Bien", "ColorWaves Lava", "Song Sine May", "Song Sine Dai Duong", "Song Sine Rung", "Song Sine Pacifica", "Song Sine Hoang Hon", "Song Sine Than", "Song Sine Party", "Fire2012 Trai Phai", "Fire2012 Phai Trai", "Fire2012 Trung Tam", "Fire2012 Hai Dau", "Lua Xanh Dai Duong", "Lua Tim Hoang Hon", "Fire2012 Bass Manh", "Than Hong Lava", "Lua Bang Gia", "Lua Hoang Hon Am", "Confetti Treble", "Twinkle Party", "Confetti Bass", "Twinkle Hoang Hon", "Confetti Mid", "Twinkle Dai Duong", "Confetti Volume", "Twinkle Vang Kim", "Confetti Song", "Twinkle Than", "BPM Cau Vong", "BPM Lava", "BPM Dai Duong", "BPM Pacifica", "BPM Than", "Juggle 3 Diem", "Juggle 5 Diem", "Juggle 7 Diem", "Juggle 9 Diem", "Juggle 11 Diem", "Sinelon Don", "Sinelon Doi", "Sinelon Ba", "Cylon Lava", "Cylon Dai Duong", "Sinelon Party", "Cylon Hoang Hon", "Meteor Cau Vong", "Meteor Party", "Meteor Than", "Rainbow Glitter", "Party Glitter", "Lava Glitter", "May Glitter", "Dai Duong Glitter", "Rung Glitter", "Pacifica Glitter", "Hoang Hon Glitter", "Than Glitter", "Rainbow Song", "Noise Fbm Party", "Noise Tron Lava", "Noise Guong May", "Noise Tron Dai Duong", "Noise Fbm Rung", "Noise Tron Pacifica", "Noise Fbm Hoang Hon", "Noise Tron Than", "Noise Guong Cau Vong", "Noise Tron Party", "Song Giao Thoa Party", "Song Giao Thoa Lava", "Song Giao Thoa May", "Song Giao Thoa Dai Duong", "Song Giao Thoa Rung", "Song Giao Thoa Pacifica", "Song Giao Thoa Hoang Hon", "Song Giao Thoa Than", "Song Giao Thoa Cau Vong", "Song Giao Thoa Song", "Xung Bass Trung Tam", "Xung Bass Hai Dau", "Pho Palette", "VU Palette Trung Tam", "Gon Song Palette", "Khoi Beat Palette", "Dang Song Palette", "Chop Beat Palette", "Bass Treble Doi Dau", "Noise Beat Manh"];
const NAMES_EN=["Noise Rainbow", "Noise Party", "Noise Lava", "Noise Clouds", "Noise Ocean", "Noise Forest", "Noise Pacifica", "Noise Sunset", "Noise Embers", "Noise Mirror Party", "Pride2015", "Pacifica Ocean Waves", "ColorWaves Lava", "Sine Clouds", "Sine Ocean", "Sine Forest", "Sine Pacifica", "Sine Sunset", "Sine Embers", "Sine Party", "Fire2012 Left Right", "Fire2012 Right Left", "Fire2012 Center", "Fire2012 Both Ends", "Blue Ocean Flame", "Purple Sunset Flame", "Fire2012 Strong Bass", "Lava Embers", "Ice Flame", "Warm Sunset Flame", "Confetti Treble", "Twinkle Party", "Confetti Bass", "Twinkle Sunset", "Confetti Mid", "Twinkle Ocean", "Confetti Volume", "Twinkle Gold", "Confetti Waves", "Twinkle Embers", "BPM Rainbow", "BPM Lava", "BPM Ocean", "BPM Pacifica", "BPM Embers", "Juggle 3 Dots", "Juggle 5 Dots", "Juggle 7 Dots", "Juggle 9 Dots", "Juggle 11 Dots", "Sinelon Single", "Sinelon Double", "Sinelon Triple", "Cylon Lava", "Cylon Ocean", "Sinelon Party", "Cylon Sunset", "Meteor Rainbow", "Meteor Party", "Meteor Embers", "Rainbow Glitter", "Party Glitter", "Lava Glitter", "Cloud Glitter", "Ocean Glitter", "Forest Glitter", "Pacifica Glitter", "Sunset Glitter", "Ember Glitter", "Rainbow Waves", "Noise Fbm Party", "Noise Blend Lava", "Noise Mirror Clouds", "Noise Blend Ocean", "Noise Fbm Forest", "Noise Blend Pacifica", "Noise Fbm Sunset", "Noise Blend Embers", "Noise Mirror Rainbow", "Noise Blend Party", "Interference Party", "Interference Lava", "Interference Clouds", "Interference Ocean", "Interference Forest", "Interference Pacifica", "Interference Sunset", "Interference Embers", "Interference Rainbow", "Interference Waves", "Bass Pulse Center", "Bass Pulse Both Ends", "Spectrum Palette", "VU Palette Center", "Ripple Palette", "Beat Blocks Palette", "Waveform Palette", "Beat Flash Palette", "Bass Treble Duel", "Noise Strong Beat"];
function curNames(){return LANG?NAMES_EN:NAMES_VI}
const FAMS_VI=['Tất cả','Noise','Sóng Sine','Lửa Fire','Confetti','BPM/Juggle','Sinelon','Cầu Vồng','Noise FBM','Sóng Giao Thoa','Beat/Phổ'];
const FAMS_EN=['All','Noise','Sine Waves','Fire','Confetti','BPM/Juggle','Sinelon','Rainbow','Noise FBM','Interference','Beat/Spectrum'];

const I18N={
'Điều khiển LED theo nhạc ESP32-C3 · Neon Glass':'Music-reactive LED control for ESP32-C3 · Neon Glass',
'◀ Trước':'◀ Prev','DJ tự động':'Auto DJ','Tiếp ▶':'Next ▶','Hiệu ứng gương':'Mirror effect',
'Độ sáng':'Brightness','Độ nhạy mic':'Mic sensitivity','Tốc độ khung hình (fps)':'Frame rate (fps)','60 fps — mặc định, mượt và ổn định':'60 fps - default, smooth and stable','30 fps — dây dài 300 LED nên dùng':'30 fps - recommended for 300-LED strips','120 fps — mượt nhất, có thể trễ khung':'120 fps - smoothest, may drop frames','Kiểm tra LED':'LED test','Trắng':'White','Đỏ':'Red','Xanh lá':'Green','Xanh dương':'Blue','Tắt test':'Stop test',
'Cài đặt LED':'LED settings','Số LED trên dây (1–300)':'LEDs on strip (1-300)','Số đoạn (1 = cả dây, 2 = hiệu ứng gương, tối đa 10)':'Segments (1 = whole strip, 2 = mirror effect, max 10)',
'Loại LED (1 dây data GPIO4)':'LED type (single data wire GPIO4)','Áp dụng cài đặt LED':'Apply LED settings',
'WS2812B (GRB, 5V) — mặc định':'WS2812B (GRB, 5V) - default','WS2811 (RGB, thường 12V, 3 LED/IC)':'WS2811 (RGB, usually 12V, 3 LEDs/IC)','SK6812 RGBW (GRBW, có LED trắng)':'SK6812 RGBW (GRBW, white channel)','WS2812 đời cũ (GRB)':'Legacy WS2812 (GRB)','WS2811 400kHz (RGB, dây dài/chậm)':'WS2811 400kHz (RGB, long/slow strip)',
'Sáng toàn dây một màu để đo công suất tiêu thụ và kiểm tra từng kênh màu, ở mức độ sáng thanh trượt hiện tại. Tự tắt sau 30 giây; bấm hiệu ứng/Trước/Tiếp/DJ, nút trên mạch hoặc Tắt test là thoát ngay về nhạc.':'Light the whole strip one color to measure power and check each channel, at the current brightness. Auto-off after 30 seconds; effect/Prev/Next/DJ, the board button or Stop test exits to music.',
'Áp dụng ngay không cần nạp lại, lưu vào flash. APA102/SK9822 (2 dây SPI) chưa hỗ trợ. Đổi loại LED mà màu sai thứ tự thì chọn lại loại đúng GRB/RGB.':'Applies immediately, saved to flash. APA102/SK9822 (2-wire SPI) not supported. If colors are swapped, pick the correct GRB/RGB type.',
};
const I18N_REV={};Object.keys(I18N).forEach(k=>I18N_REV[I18N[k]]=k);
function tr(t){return LANG?(I18N[t]||t):(I18N_REV[t]||t)}
function applyLang(){
 document.documentElement.lang=LANG?'en':'vi';
 document.getElementById('langvi').className=LANG?'':'on';
 document.getElementById('langen').className=LANG?'on':'';
 const walk=document.createTreeWalker(document.body,NodeFilter.SHOW_TEXT);
 let n;while(n=walk.nextNode()){const t=n.textContent.trim().replace(/\s+/g,' ');if(t&&(I18N[t]||I18N_REV[t]))n.textContent=tr(t)}
 document.querySelectorAll('input[placeholder]').forEach(e=>{e.placeholder=tr(e.placeholder)});
 buildChips();buildGrid();updateBadges();if(S.effect!==undefined)render();
}
function setLang(l,save){LANG=l;try{localStorage.setItem('lvlang',l)}catch(e){}
 if(save)fetch('/api/lang?v='+l).catch(()=>{});
 applyLang();}
function sensFromSlider(v){return Math.max(1,Math.min(25,Math.round(5*Math.pow(5,(v-50)/50))))}
function sliderFromSens(s){return Math.round(50+50*Math.log(Math.max(1,s)/5)/Math.log(5))}
let cmdChain=Promise.resolve();
function cmd(u){cmdChain=cmdChain.then(async()=>{for(let i=0;i<2;i++){try{const r=await fetch(u);if(r.ok)break}catch(e){} await new Promise(res=>setTimeout(res,250))} await refresh()});return cmdChain}
function pickEffect(i){S.effect=i;S.name=NAMES_VI[i];S.name_en=NAMES_EN[i];render();cmd('/api/effect?n='+i)}
function stepEffect(d){if(S.effect!==undefined)pickEffect((S.effect+d+100)%100);else cmd(d>0?'/api/next':'/api/prev')}
function updateBadges(){
 const on=LANG?'ON':'BẬT',off=LANG?'OFF':'TẮT';
 const dj=document.getElementById('dj'),mir=document.getElementById('mir');
 dj.classList.toggle('on',!!S.auto);
 document.getElementById('djbadge').textContent=S.auto?on:off;
 mir.classList.toggle('on',!!S.mirror);
 document.getElementById('mirbadge').textContent=S.mirror?on:off;
}
function toggleAuto(){cmd('/api/auto?on='+(S.auto?0:1))}
function toggleMirror(){cmd('/api/mirror?on='+(S.mirror?0:1))}
function buildChips(){
 const c=document.getElementById('chips');c.innerHTML='';
 (LANG?FAMS_EN:FAMS_VI).forEach((f,i)=>{const b=document.createElement('button');b.textContent=f;
  if(i-1===fam)b.className='on';
  b.onclick=()=>{fam=i-1;buildChips();buildGrid()};c.appendChild(b)});
}
function buildGrid(){
 const g=document.getElementById('grid');g.innerHTML='';
 curNames().forEach((n,i)=>{
  if(fam>=0&&Math.floor(i/10)!==fam)return;
  const b=document.createElement('button');b.dataset.i=i;
  b.textContent=(i+1)+'. '+n;
  if(i===S.effect)b.className='cur';
  b.type='button';b.onclick=()=>pickEffect(i);
  g.appendChild(b)});
}
async function refresh(){
 if(window._saving)return;
 for(let i=0;i<5;i++){try{const r=await fetch('/api/status');if(r.ok){S=await r.json();break}}catch(e){} await new Promise(res=>setTimeout(res,300))}
 if(S.lang!==undefined&&!window._langInit){window._langInit=1;if(S.lang!==LANG){setLang(S.lang,false);return}}
 render();
}
function render(){
 document.getElementById('now').textContent=(S.effect===undefined?'—':(S.effect+1)+'. '+((LANG&&S.name_en)?S.name_en:(S.name||NAMES_VI[S.effect]||'')));
 updateBadges();
 document.querySelectorAll('#grid button').forEach(b=>
  b.className=(+b.dataset.i===S.effect)?'cur':'');
 const br=document.getElementById('br'),se=document.getElementById('se');
 if(document.activeElement!==br)br.value=S.brightness;
 if(document.activeElement!==se)se.value=sliderFromSens(S.sens);
 document.getElementById('bv').textContent=S.brightness;
 document.getElementById('sv').textContent=S.sens;
 const fs=document.getElementById('fpssel');if(document.activeElement!==fs&&S.fps_choice)fs.value=S.fps_choice;
 document.getElementById('fpsnote').textContent=(S.fps&&S.fps_choice&&S.fps<S.fps_choice)?
  (LANG?'Strip too long for '+S.fps_choice+' fps - actually running at '+S.fps+' fps to avoid dropped frames. 300 LEDs: use 30 fps.'
       :'Dây quá dài cho '+S.fps_choice+' fps — thực tế chạy '+S.fps+' fps để tránh trễ khung. Dây 300 LED nên chọn 30 fps.')
  :(LANG?'300-LED strips: use 30 fps. 120 fps may drop frames on heavy effects.'
       :'Dây 300 LED nên chọn 30 fps. 120 fps có thể trễ khung với hiệu ứng nặng.');
 const lc=document.getElementById('lcount'),ls=document.getElementById('lseg'),lt=document.getElementById('ltype');
 if(!ledDirty){lc.value=S.led_count;ls.value=S.segments;lt.value=S.led_type}
 ledNote();testNote();
 // Test tự tắt sau 30 giây phía firmware; panel không poll nên tự
 // hẹn giờ xoá trạng thái test trên giao diện, không cần request nào.
 clearTimeout(window._testTimer);
 if(S.test&&S.test_secs)window._testTimer=setTimeout(()=>{S.test=0;S.test_secs=0;testNote()},S.test_secs*1000);
}
function testNote(){
 const names=LANG?['','White','Red','Green','Blue']:['','Trắng','Đỏ','Xanh lá','Xanh dương'];
 document.querySelectorAll('[data-test]').forEach(b=>
  b.classList.toggle('testcur',+b.dataset.test===(S.test||0)&&(S.test||0)!==0));
 document.getElementById('testst').textContent=S.test?
  (LANG?'Testing ':'Đang test ')+names[S.test]+(LANG?' - auto-off in ':' — tự tắt sau ')+S.test_secs+(LANG?' s.':' giây.'):'';
 const c=S.led_count||90,rgbw=S.led_type===3;
 const volts=(S.led_type===1||S.led_type===5)?12:5;
 const br=(S.brightness||255)/255;
 // Firmware giới hạn theo ước lượng RGB 60mA/LED trắng; RGBW trắng
 // thực tế chỉ chạy kênh W (20mA) nên dòng thật bằng 1/3 ước lượng đó.
 const whiteBasis=c*60*br, whiteMa=rgbw?whiteBasis/3:whiteBasis, oneMa=c*20*br;
 const fmt=(ma,basis)=>{const scale=basis>2800?2800/basis:1,capped=ma*scale;
  return (capped/1000).toFixed(2)+'A ≈ '+(capped*volts/1000).toFixed(1)+'W'+
   (basis>2800?(LANG?' (firmware 2.8A cap reached, uncapped ':' (đã chạm trần firmware 2,8A, chưa giới hạn là ')+(ma/1000).toFixed(2)+'A)':'')};
 document.getElementById('testnote').textContent=
  (LANG?'Estimate at current brightness, ':'Ước lượng ở độ sáng hiện tại, dây ')+c+(LANG?' LEDs: white ':' LED: trắng ')+fmt(whiteMa,whiteBasis)+
  (LANG?'; one color ':'; một màu ')+fmt(oneMa,oneMa)+(LANG?'. Based on 60mA/LED RGB white, 20mA/LED one color':'. Tính theo 60mA/LED trắng RGB, 20mA/LED một màu')+
  (rgbw?(LANG?', RGBW white uses the W channel at 20mA/LED (80mA max all 4 channels)':', RGBW trắng chạy kênh W riêng 20mA/LED (chip tối đa 80mA khi cả 4 kênh)'):'')+
  (LANG?'; firmware always caps current at 2.8A to protect supply/wiring.':'; firmware luôn giới hạn dòng 2,8A để bảo vệ nguồn/dây.');
}
function ledNote(){
 const c=Math.max(1,Math.min(300,+document.getElementById('lcount').value||90));
 const rgbw=document.getElementById('ltype').value==='3';
 const ma=c*(rgbw?80:60);
 document.getElementById('lnote').textContent=
  (LANG?'A ':'Dây ')+c+(LANG?'-LED strip at full white draws about ':' LED trắng hết cỡ khoảng ')+(ma/1000).toFixed(1)+(LANG?'A; the firmware 2.8A cap dims long strips at peak - feed power at both ends with an adequate supply. Long strips auto-cap fps to fit transmission time; 300 LEDs should use 30 fps.':'A; firmware giới hạn dòng 2,8A nên dây dài sẽ tự giảm sáng tối đa — cấp điện 2 đầu dây và dùng nguồn đủ khoẻ. Dây dài firmware tự giới hạn fps cho vừa thời gian truyền; dây 300 LED nên chọn 30 fps.');
}
async function saveLed(){
 const want={count:+document.getElementById('lcount').value,
  segments:+document.getElementById('lseg').value,
  type:+document.getElementById('ltype').value};
 const m=document.getElementById('lmsg');
 m.textContent=LANG?'Applying…':'Đang áp dụng…';
 window._saving=1; // tạm dừng poll trạng thái để không tranh 1 kết nối HTTP duy nhất
 let done=false;
 for(let i=0;i<3&&!done;i++){
  try{
   const r=await (await fetch('/api/led',{method:'POST',body:new URLSearchParams(want)})).json();
   if(r.ok&&r.led_count===want.count&&r.segments===want.segments&&r.led_type===want.type){
    done=true;ledDirty=false;
    m.textContent=(LANG?'Applied: ':'Đã áp dụng: ')+r.led_count+' LED, '+r.segments+(LANG?' segments, type ':' đoạn, loại ')+r.led_type;
   }
  }catch(e){}
  if(!done)await new Promise(res=>setTimeout(res,400));
 }
 window._saving=0;
 if(!done)m.textContent=LANG?'Apply failed, check connection and retry':'Áp dụng chưa được, kiểm tra kết nối rồi bấm lại';
 refresh();
}
(async()=>{
 try{LANG=+localStorage.getItem('lvlang')||0}catch(e){}
 buildChips();buildGrid();applyLang();refresh();
})();
</script></body></html>"#;
