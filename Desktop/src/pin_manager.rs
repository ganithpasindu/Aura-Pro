use crate::config::{AppConfig, CustomPinProfile, PinChunk, PinSelection, STANDARD_PINS};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PinRowDraft {
    pub pin: u8,
    pub input: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinRowPreview {
    pub range_text: String,
    pub used_text: String,
    pub is_valid: bool,
}

pub fn sanitize_profile_name(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Parses a single row input like `"30"` or `"10-25"` into inclusive `(start_1_based, end_1_based)`.
pub fn parse_chunk_input(raw: &str) -> Result<(usize, usize), String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("Enter LED count (e.g. 30) or range (e.g. 10-25).".to_string());
    }

    if let Some((a_str, b_str)) = s.split_once('-') {
        let a: usize = a_str
            .trim()
            .parse()
            .map_err(|_| format!("Invalid range start '{}'.", a_str.trim()))?;
        let b: usize = b_str
            .trim()
            .parse()
            .map_err(|_| format!("Invalid range end '{}'.", b_str.trim()))?;
        if a == 0 || b == 0 {
            return Err("LED numbers must start from 1.".to_string());
        }
        if a > b {
            return Err(format!("Range {}-{} is reversed (start > end).", a, b));
        }
        Ok((a, b))
    } else {
        let count: usize = s
            .parse()
            .map_err(|_| format!("Invalid LED count '{}'.", s))?;
        if count == 0 {
            return Err("LED count must be at least 1.".to_string());
        }
        Ok((1, count))
    }
}

pub fn preview_draft_rows(
    rows: &[PinRowDraft],
    existing_profiles: &[CustomPinProfile],
    editing_id: Option<&str>,
) -> Vec<PinRowPreview> {
    let mut used_by_other_profiles: HashSet<(u8, usize)> = HashSet::new();
    for p in existing_profiles {
        if Some(p.id.as_str()) == editing_id {
            continue;
        }
        for ch in &p.chunks {
            for led_num in ch.start..=ch.end {
                used_by_other_profiles.insert((ch.pin, led_num));
            }
        }
    }

    let mut seen_in_draft: HashSet<(u8, usize)> = HashSet::new();
    let mut out = Vec::with_capacity(rows.len());

    for r in rows {
        match parse_chunk_input(&r.input) {
            Ok((start, end)) => {
                let len = end - start + 1;
                let mut dup_count = 0usize;
                for led_num in start..=end {
                    let key = (r.pin, led_num);
                    if used_by_other_profiles.contains(&key) || !seen_in_draft.insert(key) {
                        dup_count += 1;
                    }
                }
                let range_text = if start == 1 {
                    format!("{} LEDs (#1..#{})", len, end)
                } else {
                    format!("{} LEDs (#{}..#{})", len, start, end)
                };
                let used_text = if dup_count > 0 {
                    format!("GPIO {} — Overlap ({})", r.pin, dup_count)
                } else {
                    format!("GPIO {} — Ready", r.pin)
                };
                out.push(PinRowPreview {
                    range_text,
                    used_text,
                    is_valid: dup_count == 0,
                });
            }
            Err(_) => {
                out.push(PinRowPreview {
                    range_text: "Invalid".to_string(),
                    used_text: format!("GPIO {} — Check input", r.pin),
                    is_valid: false,
                });
            }
        }
    }

    out
}

pub fn build_and_validate_profile(
    raw_name: &str,
    rows: &[PinRowDraft],
    existing_profiles: &[CustomPinProfile],
    editing_id: Option<&str>,
) -> Result<CustomPinProfile, String> {
    let name = sanitize_profile_name(raw_name);
    if name.is_empty() {
        return Err("Profile name is required.".to_string());
    }

    let name_taken = existing_profiles.iter().any(|p| {
        Some(p.id.as_str()) != editing_id && p.name.eq_ignore_ascii_case(&name)
    });
    if name_taken {
        return Err(format!("A profile named '{}' already exists.", name));
    }

    if rows.is_empty() {
        return Err("Add at least one GPIO pin row.".to_string());
    }

    let mut used_by_other_profiles: HashSet<(u8, usize)> = HashSet::new();
    for p in existing_profiles {
        if Some(p.id.as_str()) == editing_id {
            continue;
        }
        for ch in &p.chunks {
            for led_num in ch.start..=ch.end {
                used_by_other_profiles.insert((ch.pin, led_num));
            }
        }
    }

    let mut seen_in_profile: HashSet<(u8, usize)> = HashSet::new();
    let mut chunks = Vec::with_capacity(rows.len());

    for (idx, row) in rows.iter().enumerate() {
        if !STANDARD_PINS.contains(&row.pin) {
            return Err(format!(
                "Row {}: GPIO {} is not in safe pin list.",
                idx + 1,
                row.pin
            ));
        }
        let (start, end) =
            parse_chunk_input(&row.input).map_err(|e| format!("Row {}: {}", idx + 1, e))?;

        for led_num in start..=end {
            let key = (row.pin, led_num);
            if used_by_other_profiles.contains(&key) {
                return Err(format!(
                    "Row {}: GPIO {} LED #{} is already used by another profile.",
                    idx + 1,
                    row.pin,
                    led_num
                ));
            }
            if !seen_in_profile.insert(key) {
                return Err(format!(
                    "Row {}: GPIO {} LED #{} is duplicated in this profile.",
                    idx + 1,
                    row.pin,
                    led_num
                ));
            }
        }

        chunks.push(PinChunk {
            pin: row.pin,
            start,
            end,
        });
    }

    let id = editing_id
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("pin_{}", name.to_lowercase().replace(' ', "_")));

    Ok(CustomPinProfile { id, name, chunks })
}

pub fn layout_pin_mismatch_warning(cfg: &AppConfig) -> String {
    let layout_total = cfg.layout.total_leds();
    if layout_total == 0 {
        return String::new();
    }
    match &cfg.layout.active_pin {
        PinSelection::Standard { .. } => String::new(),
        PinSelection::Custom { profile_id } => {
            if let Some(prof) = cfg
                .layout
                .custom_pin_profiles
                .iter()
                .find(|p| &p.id == profile_id)
            {
                let pin_total = prof.total_leds();
                if pin_total != layout_total {
                    format!(
                        "Pin '{}' has {} LEDs, but LED Layout has {} LEDs.",
                        prof.name, pin_total, layout_total
                    )
                } else {
                    String::new()
                }
            } else {
                String::new()
            }
        }
    }
}

/// Builds per-pin routing packet ('A', 'u', 'r', chunk_count, then per chunk:
/// pin, start_lo, start_hi, count_lo, count_hi, rgb_bytes).
/// For Custom profiles, each chunk is routed to its own GPIO pin (`ch.pin`).
/// For Standard pin selection, sends all `rgb_frame` LEDs to that single `pin` via `'Aur'`.
pub fn build_led_udp_packet(
    active_pin: &PinSelection,
    profiles: &[CustomPinProfile],
    rgb_frame: &[(u8, u8, u8)],
) -> Vec<u8> {
    if rgb_frame.is_empty() {
        return Vec::new();
    }

    match active_pin {
        PinSelection::Custom { profile_id } => {
            if let Some(prof) = profiles.iter().find(|p| &p.id == profile_id) {
                if !prof.chunks.is_empty() {
                    let chunk_count = prof.chunks.len().min(u8::MAX as usize);
                    let mut packet = Vec::with_capacity(4 + chunk_count * (5 + rgb_frame.len() * 3));
                    packet.push(b'A');
                    packet.push(b'u');
                    packet.push(b'r');
                    packet.push(chunk_count as u8);

                    for ch in prof.chunks.iter().take(chunk_count) {
                        let start_idx = ch.start.saturating_sub(1);
                        let end_excl = ch.end.min(rgb_frame.len());
                        let count = if start_idx < end_excl {
                            end_excl - start_idx
                        } else {
                            0
                        };
                        let start_u16 = (start_idx.min(u16::MAX as usize)) as u16;
                        let count_u16 = (count.min(u16::MAX as usize)) as u16;

                        packet.push(ch.pin);
                        packet.push((start_u16 & 0xFF) as u8);
                        packet.push((start_u16 >> 8) as u8);
                        packet.push((count_u16 & 0xFF) as u8);
                        packet.push((count_u16 >> 8) as u8);

                        if count > 0 {
                            for &(r, g, b) in &rgb_frame[start_idx..end_excl] {
                                packet.push(r);
                                packet.push(g);
                                packet.push(b);
                            }
                        }
                    }
                    return packet;
                }
            }
        }
        PinSelection::Standard { pin } => {
            let count = rgb_frame.len().min(u16::MAX as usize) as u16;
            let mut packet = Vec::with_capacity(4 + 5 + (count as usize) * 3);
            packet.push(b'A');
            packet.push(b'u');
            packet.push(b'r');
            packet.push(1); // single chunk for selected standard pin

            packet.push(*pin);
            packet.push(0); // start_lo = 0
            packet.push(0); // start_hi = 0
            packet.push((count & 0xFF) as u8);
            packet.push((count >> 8) as u8);

            for &(r, g, b) in &rgb_frame[..(count as usize)] {
                packet.push(r);
                packet.push(g);
                packet.push(b);
            }
            return packet;
        }
    }

    // Fallback single-pin ('Ada') packet
    let count = rgb_frame.len().min(u16::MAX as usize);
    let hi = ((count.saturating_sub(1)) >> 8) as u8;
    let lo = ((count.saturating_sub(1)) & 0xFF) as u8;
    let chk = hi ^ lo ^ 0x55;
    let mut packet = Vec::with_capacity(6 + count * 3);
    packet.push(b'A');
    packet.push(b'd');
    packet.push(b'a');
    packet.push(hi);
    packet.push(lo);
    packet.push(chk);
    for &(r, g, b) in &rgb_frame[..count] {
        packet.push(r);
        packet.push(g);
        packet.push(b);
    }
    packet
}

/// Builds an `'Aur'` packet sending the same calibrated color `px` across all pins
/// in `STANDARD_PINS` (plus any custom profile pins) for the Color Balance screen.
pub fn build_all_pins_led_udp_packet(
    profiles: &[CustomPinProfile],
    led_count: usize,
    px: (u8, u8, u8),
) -> Vec<u8> {
    let count = led_count.clamp(1, 300) as u16;
    let mut pins: BTreeSet<u8> = STANDARD_PINS.iter().copied().collect();
    for prof in profiles {
        for ch in &prof.chunks {
            pins.insert(ch.pin);
        }
    }

    let chunk_count = pins.len().min(u8::MAX as usize);
    let per_chunk_rgb = (count as usize) * 3;
    let mut packet = Vec::with_capacity(4 + chunk_count * (5 + per_chunk_rgb));
    packet.push(b'A');
    packet.push(b'u');
    packet.push(b'r');
    packet.push(chunk_count as u8);

    for &pin in pins.iter().take(chunk_count) {
        packet.push(pin);
        packet.push(0); // start_lo = 0
        packet.push(0); // start_hi = 0
        packet.push((count & 0xFF) as u8);
        packet.push((count >> 8) as u8);

        for _ in 0..count {
            packet.push(px.0);
            packet.push(px.1);
            packet.push(px.2);
        }
    }

    packet
}

pub fn notify_esp32_pin_config(cfg: &AppConfig) {
    let ip_str = cfg.esp32_ip.trim();
    if ip_str.is_empty() {
        return;
    }
    let Ok(ip) = ip_str.parse::<std::net::IpAddr>() else {
        return;
    };
    let target = SocketAddr::new(ip, 4210);

    let fallback_std_pin = match &cfg.layout.active_pin {
        PinSelection::Standard { pin } => *pin,
        PinSelection::Custom { .. } => 18,
    };

    let payload = match &cfg.layout.active_pin {
        PinSelection::Standard { pin } => format!("PIN_CFG:STD:{}", pin),
        PinSelection::Custom { profile_id } => {
            if let Some(prof) = cfg
                .layout
                .custom_pin_profiles
                .iter()
                .find(|p| &p.id == profile_id)
            {
                let parts: Vec<String> = prof
                    .chunks
                    .iter()
                    .map(|c| format!("{}:{}-{}", c.pin, c.start, c.end))
                    .collect();
                format!("PIN_CFG:CUST:{}:{}", prof.id, parts.join(","))
            } else {
                format!("PIN_CFG:STD:{}", fallback_std_pin)
            }
        }
    };

    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        let _ = sock.set_write_timeout(Some(Duration::from_millis(200)));
        let _ = sock.send_to(payload.as_bytes(), target);
    }
}
