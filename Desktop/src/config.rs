use crate::pin_manager::PinRowDraft;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

pub const MAX_LEDS: usize = 300;
pub const STANDARD_PINS: [u8; 6] = [4, 16, 17, 18, 21, 23];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomRight,
    BottomLeft,
}

impl Corner {
    pub fn short_label(self) -> &'static str {
        match self {
            Corner::TopLeft => "Top-Left",
            Corner::TopRight => "Top-Right",
            Corner::BottomRight => "Bottom-Right",
            Corner::BottomLeft => "Bottom-Left",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Direction {
    Clockwise,
    CounterClockwise,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RunMode {
    AlwaysOn,
    AutoOn,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TuningConfig {
    pub brightness: f32,
    pub gamma: f32,
    pub wb_r: f32,
    pub wb_g: f32,
    pub wb_b: f32,
    pub auto_start: bool,
}

impl Default for TuningConfig {
    fn default() -> Self {
        Self {
            brightness: 1.0,
            gamma: 2.2,
            wb_r: 1.0,
            wb_g: 1.0,
            wb_b: 1.0,
            auto_start: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinChunk {
    pub pin: u8,
    pub start: usize,
    pub end: usize,
}

impl PinChunk {
    pub fn len(&self) -> usize {
        if self.end >= self.start {
            self.end - self.start + 1
        } else {
            0
        }
    }

    pub fn label(&self) -> String {
        if self.start == 1 {
            format!("{}", self.len())
        } else {
            format!("{}-{}", self.start, self.end)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomPinProfile {
    pub id: String,
    pub name: String,
    pub chunks: Vec<PinChunk>,
}

impl CustomPinProfile {
    pub fn total_leds(&self) -> usize {
        self.chunks.iter().map(|c| c.len()).sum()
    }

    pub fn summary(&self) -> String {
        self.chunks
            .iter()
            .map(|c| format!("GPIO {} ({})", c.pin, c.label()))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PinSelection {
    Standard { pin: u8 },
    Custom { profile_id: String },
}

impl Default for PinSelection {
    fn default() -> Self {
        PinSelection::Standard { pin: 18 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutConfig {
    #[serde(default)]
    pub setup_completed: bool,
    #[serde(default = "default_run_mode")]
    pub run_mode: RunMode,
    pub last_esp_ip: Option<String>,
    pub display_index: usize,
    pub display_name: Option<String>,
    pub top: usize,
    pub bottom: usize,
    pub left: usize,
    pub right: usize,
    pub start_corner: Corner,
    pub direction: Direction,
    pub led_offsets: Vec<f32>,
    #[serde(default)]
    pub tuning: TuningConfig,
    #[serde(default)]
    pub active_pin: PinSelection,
    #[serde(default)]
    pub custom_pin_profiles: Vec<CustomPinProfile>,
    #[serde(default)]
    pub last_seen_version: Option<String>,
    #[serde(default)]
    pub pending_release_notes: Option<String>,
}

fn default_run_mode() -> RunMode {
    RunMode::AlwaysOn
}

impl Default for LayoutConfig {
    fn default() -> Self {
        let mut cfg = Self {
            setup_completed: false,
            run_mode: RunMode::AlwaysOn,
            last_esp_ip: None,
            display_index: 0,
            display_name: None,
            top: 20,
            bottom: 20,
            left: 10,
            right: 10,
            start_corner: Corner::TopLeft,
            direction: Direction::Clockwise,
            led_offsets: Vec::new(),
            tuning: TuningConfig::default(),
            active_pin: PinSelection::Standard { pin: 18 },
            custom_pin_profiles: Vec::new(),
            last_seen_version: None,
            pending_release_notes: None,
        };
        cfg.sync_offsets();
        cfg
    }
}

impl LayoutConfig {
    pub fn total_leds(&self) -> usize {
        (self.top + self.bottom + self.left + self.right).min(MAX_LEDS)
    }

    pub fn sync_offsets(&mut self) {
        let total = self.total_leds();
        if self.led_offsets.len() != total {
            self.led_offsets.resize(total, 0.0);
        }
    }

    pub fn validate_active_pin(&mut self) {
        match &self.active_pin {
            PinSelection::Standard { pin } => {
                if !STANDARD_PINS.contains(pin) {
                    self.active_pin = PinSelection::Standard { pin: 18 };
                }
            }
            PinSelection::Custom { profile_id } => {
                let exists = self.custom_pin_profiles.iter().any(|p| &p.id == profile_id);
                if !exists {
                    self.active_pin = PinSelection::Standard { pin: 18 };
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn active_custom_profile(&self) -> Option<&CustomPinProfile> {
        match &self.active_pin {
            PinSelection::Custom { profile_id } => self
                .custom_pin_profiles
                .iter()
                .find(|p| &p.id == profile_id),
            PinSelection::Standard { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    pub esp32_ip: String,
    pub layout: LayoutConfig,
}

impl AppConfig {
    #[allow(dead_code)]
    pub fn active_custom_profile(&self) -> Option<&CustomPinProfile> {
        self.layout.active_custom_profile()
    }

    #[allow(dead_code)]
    pub fn to_draft_rows(&self) -> Vec<PinRowDraft> {
        match self.active_custom_profile() {
            Some(prof) => prof
                .chunks
                .iter()
                .map(|c| PinRowDraft {
                    pin: c.pin,
                    input: c.label(),
                })
                .collect(),
            None => vec![PinRowDraft {
                pin: 18,
                input: "30".to_string(),
            }],
        }
    }
}

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct SidePreviewData {
    pub strip_idx: i32,
    pub visual_offset: f32,
}

pub fn build_side_preview_items(cfg: &LayoutConfig, side: Side) -> Vec<SidePreviewData> {
    let count = match side {
        Side::Top => cfg.top,
        Side::Bottom => cfg.bottom,
        Side::Left => cfg.left,
        Side::Right => cfg.right,
    };

    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let idx = match side {
            Side::Top => i,
            Side::Right => cfg.top + i,
            Side::Bottom => cfg.top + cfg.right + i,
            Side::Left => cfg.top + cfg.right + cfg.bottom + i,
        };
        let visual_offset = cfg.led_offsets.get(idx).copied().unwrap_or(0.0);
        out.push(SidePreviewData {
            strip_idx: idx as i32,
            visual_offset,
        });
    }
    out
}

fn config_file_path() -> PathBuf {
    let mut base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.push("AuraPro");
    base.push("layout_config.json");
    base
}

pub fn load_layout_config() -> Result<LayoutConfig, String> {
    let path = config_file_path();
    let content = fs::read_to_string(&path).map_err(|e| format!("Read config failed: {}", e))?;
    let mut cfg: LayoutConfig =
        serde_json::from_str(&content).map_err(|e| format!("Parse config failed: {}", e))?;
    cfg.sync_offsets();
    cfg.validate_active_pin();
    Ok(cfg)
}

pub fn save_layout_config(cfg: &LayoutConfig) -> Result<(), String> {
    let path = config_file_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Create config dir failed: {}", e))?;
    }
    let json =
        serde_json::to_string_pretty(cfg).map_err(|e| format!("Serialize config failed: {}", e))?;
    fs::write(&path, json).map_err(|e| format!("Write config failed: {}", e))?;
    Ok(())
}

pub fn reset_layout_config() -> Result<LayoutConfig, String> {
    let fresh = LayoutConfig::default();
    save_layout_config(&fresh)?;
    Ok(fresh)
}
