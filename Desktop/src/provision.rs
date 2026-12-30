use dns_lookup::lookup_host;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

pub const AP_SSID: &str = "Aura Pro";
pub const AP_PASS: &str = "Aura1234";
#[allow(dead_code)]
pub const VALID_GPIO_PINS: &[u8] = &[2, 4, 5, 13, 14, 15, 16, 17, 18, 19, 21, 22, 23, 25];
pub const ESP32_UDP_PORT: u16 = 4210;
pub const ESP32_AP_IP: &str = "192.168.4.1";
pub const MDNS_HOSTS: &[&str] = &["Aurapro.local", "Aurapro-Setup.local", "Aurapro-Setup.local.", "Aurapro.local."];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScannedWifi {
    pub ssid: String,
    #[serde(default)]
    pub rssi: i32,
    #[serde(default)]
    pub secure: bool,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ScanResponsePayload {
    List(Vec<ScannedWifi>),
    WrappedNetworks { networks: Vec<ScannedWifi> },
    WrappedWifi { wifi: Vec<ScannedWifi> },
    WrappedScan { scan: Vec<ScannedWifi> },
    SsidsOnly { ssids: Vec<String> },
}

pub fn fast_target_from_cache(cached_ip: Option<&str>) -> SocketAddr {
    if let Some(ip_str) = cached_ip {
        if let Ok(ip) = ip_str.trim().parse::<IpAddr>() {
            return SocketAddr::new(ip, ESP32_UDP_PORT);
        }
    }
    if let Some(mdns_addr) = resolve_mdns_addr() {
        return mdns_addr;
    }
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 4, 1)), ESP32_UDP_PORT)
}

pub fn resolve_mdns_addr() -> Option<SocketAddr> {
    for &host in MDNS_HOSTS {
        if let Ok(ips) = lookup_host(host) {
            for ip in ips {
                if let IpAddr::V4(v4) = ip {
                    if !v4.is_unspecified() && !v4.is_loopback() {
                        let addr = SocketAddr::new(IpAddr::V4(v4), ESP32_UDP_PORT);
                        if send_udp_ping(addr) {
                            return Some(addr);
                        }
                    }
                }
            }
        }
    }
    None
}

pub fn resolve_esp32_addr_with_cache(cached_ip: Option<&str>) -> Option<SocketAddr> {
    // 1. Cached IP fast check
    if let Some(ip_str) = cached_ip {
        if let Ok(ip) = ip_str.trim().parse::<IpAddr>() {
            let addr = SocketAddr::new(ip, ESP32_UDP_PORT);
            if send_udp_ping(addr) {
                return Some(addr);
            }
        }
    }

    // 2. mDNS lookup (matches MDNS.begin("Aurapro"))
    if let Some(mdns_addr) = resolve_mdns_addr() {
        return Some(mdns_addr);
    }

    // 3. AP mode default IP check
    if let Ok(ap_ip) = ESP32_AP_IP.parse::<IpAddr>() {
        let ap_addr = SocketAddr::new(ap_ip, ESP32_UDP_PORT);
        if send_udp_ping(ap_addr) {
            return Some(ap_addr);
        }
    }

    // 4. Fallback to cached IP if ping timed out on busy network
    cached_ip
        .and_then(|s| s.trim().parse::<IpAddr>().ok())
        .map(|ip| SocketAddr::new(ip, ESP32_UDP_PORT))
}

pub fn send_udp_ping(addr: SocketAddr) -> bool {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
        return false;
    };
    let _ = sock.set_write_timeout(Some(Duration::from_millis(180)));
    sock.send_to(b"AMBILIGHT_PING", addr).is_ok()
}

pub fn send_esp32_reset_message_fast(cached_ip: Option<&str>) {
    let addr = fast_target_from_cache(cached_ip);
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        let _ = sock.set_write_timeout(Some(Duration::from_millis(150)));
        let _ = sock.send_to(b"AMBILIGHT_RESET", addr);
    }
}

fn parse_scan_body(body: &str) -> Result<Vec<ScannedWifi>, String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err("Empty scan response from ESP32".to_string());
    }

    if let Ok(parsed) = serde_json::from_str::<ScanResponsePayload>(trimmed) {
        let mut items = match parsed {
            ScanResponsePayload::List(v) => v,
            ScanResponsePayload::WrappedNetworks { networks } => networks,
            ScanResponsePayload::WrappedWifi { wifi } => wifi,
            ScanResponsePayload::WrappedScan { scan } => scan,
            ScanResponsePayload::SsidsOnly { ssids } => ssids
                .into_iter()
                .map(|ssid| ScannedWifi {
                    ssid,
                    rssi: -60,
                    secure: true,
                })
                .collect(),
        };
        items.retain(|w| !w.ssid.trim().is_empty());
        return Ok(items);
    }

    Err("Could not parse Wi-Fi scan list from ESP32".to_string())
}

pub fn fetch_scanned_wifis() -> Result<Vec<ScannedWifi>, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(7))
        .build()
        .map_err(|e| format!("HTTP client error: {}", e))?;

    let url = format!("http://{}/scan", ESP32_AP_IP);
    let resp = client.get(&url).send().map_err(|e| {
        format!(
            "Cannot reach ESP32 at {}. Connect PC to '{}' first ({}).",
            ESP32_AP_IP, AP_SSID, e
        )
    })?;

    if !resp.status().is_success() {
        return Err(format!("Scan failed: HTTP {}", resp.status()));
    }

    let text = resp.text().map_err(|e| format!("Read error: {}", e))?;
    parse_scan_body(&text)
}

/// AP Wi-Fi Setup: SSID & Password පමණක් යවයි (Pin තේරීම LED Setup / Pin Manager තුළ සිදු වේ).
pub fn send_ap_setup(ssid: &str, password: &str) -> Result<String, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| format!("HTTP client error: {}", e))?;

    let url = format!("http://{}/setup", ESP32_AP_IP);
    let form_params = [("ssid", ssid), ("password", password)];

    let resp = client.post(&url).form(&form_params).send().map_err(|e| {
        format!(
            "Setup failed. Ensure PC is connected to '{}' ({}): {}",
            AP_SSID, ESP32_AP_IP, e
        )
    })?;

    if !resp.status().is_success() {
        return Err(format!("Setup failed: HTTP {}", resp.status()));
    }

    Ok("OK".to_string())
}

enum ScanEvent {
    Done(Result<Vec<ScannedWifi>, String>),
}

enum SetupSubmitEvent {
    Done(String, Result<String, String>),
}

pub enum ProvisionPollAction {
    Status(String),
    ReconnectReady,
}

pub struct ProvisionController {
    pub networks: Vec<ScannedWifi>,
    pub selected_wifi_idx: Option<usize>,
    pub manual_ssid: String,
    pub wifi_password: String,
    pub show_password: bool,
    pub wifi_scanning: bool,
    pub setup_submitting: bool,
    scan_tx: Sender<ScanEvent>,
    scan_rx: Receiver<ScanEvent>,
    setup_tx: Sender<SetupSubmitEvent>,
    setup_rx: Receiver<SetupSubmitEvent>,
}

impl ProvisionController {
    pub fn new() -> Self {
        let (scan_tx, scan_rx) = mpsc::channel();
        let (setup_tx, setup_rx) = mpsc::channel();
        Self {
            networks: Vec::new(),
            selected_wifi_idx: None,
            manual_ssid: String::new(),
            wifi_password: String::new(),
            show_password: false,
            wifi_scanning: false,
            setup_submitting: false,
            scan_tx,
            scan_rx,
            setup_tx,
            setup_rx,
        }
    }

    pub fn scan_wifis(&mut self) -> Option<String> {
        if self.wifi_scanning {
            return None;
        }
        self.wifi_scanning = true;
        let tx = self.scan_tx.clone();
        thread::spawn(move || {
            let res = fetch_scanned_wifis();
            let _ = tx.send(ScanEvent::Done(res));
        });
        Some("Scanning Wi-Fi...".to_string())
    }

    pub fn submit_ap_setup(&mut self, ssid: String, password: String) -> Option<String> {
        if self.setup_submitting {
            return None;
        }
        self.setup_submitting = true;
        let tx = self.setup_tx.clone();
        thread::spawn(move || {
            let res = send_ap_setup(&ssid, &password);
            let _ = tx.send(SetupSubmitEvent::Done(ssid, res));
        });
        Some("Saving setup...".to_string())
    }

    pub fn poll(&mut self, mut on_action: impl FnMut(ProvisionPollAction)) {
        while let Ok(ev) = self.scan_rx.try_recv() {
            self.wifi_scanning = false;
            match ev {
                ScanEvent::Done(Ok(list)) => {
                    self.networks = list;
                    if !self.networks.is_empty() && self.selected_wifi_idx.is_none() {
                        self.selected_wifi_idx = Some(0);
                    }
                    on_action(ProvisionPollAction::Status(format!(
                        "{} networks found",
                        self.networks.len()
                    )));
                }
                ScanEvent::Done(Err(e)) => {
                    on_action(ProvisionPollAction::Status(e));
                }
            }
        }

        while let Ok(ev) = self.setup_rx.try_recv() {
            self.setup_submitting = false;
            match ev {
                SetupSubmitEvent::Done(ssid, Ok(_)) => {
                    on_action(ProvisionPollAction::Status(format!(
                        "Reconnect PC to '{}'",
                        ssid
                    )));
                    on_action(ProvisionPollAction::ReconnectReady);
                }
                SetupSubmitEvent::Done(_, Err(e)) => {
                    on_action(ProvisionPollAction::Status(e));
                }
            }
        }
    }
}
