use crate::error::CoreError;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Capture alignment mode selected by the engineer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlignmentMode {
    Fixed,
    Handheld,
}

/// Which side of the PCB is being inspected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, std::hash::Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardSide {
    Front,
    Back,
}

/// Normalized rectangle `(0.0..=1.0)` in thermal FOV coordinates.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RectNorm {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectNorm {
    pub fn contains(&self, nx: f32, ny: f32) -> bool {
        nx >= self.x && nx <= (self.x + self.w) && ny >= self.y && ny <= (self.y + self.h)
    }

    pub fn intersects(&self, other: &RectNorm) -> bool {
        self.x < other.x + other.w
            && self.x + self.w > other.x
            && self.y < other.y + other.h
            && self.y + self.h > other.y
    }
}

/// Engineer-defined functional block or component zone on a board profile.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoardZone {
    pub id: String,
    pub name: String,
    pub side: BoardSide,
    pub rect: RectNorm,
    pub component_class: Option<String>,
    pub notes: Option<String>,
}

/// Radiometric anomaly detection thresholds.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnomalyThresholds {
    pub hot_abs_delta_c: f32,
    pub hot_rel_delta_c: f32,
    pub cold_abs_delta_c: f32,
    pub cold_rel_delta_c: f32,
    pub max_temp_alarm_c: f32,
    pub spatial_tolerance_px: usize,
    pub min_blob_pixels: usize,
}

impl Default for AnomalyThresholds {
    fn default() -> Self {
        Self {
            hot_abs_delta_c: 5.0,
            hot_rel_delta_c: 4.5,
            cold_abs_delta_c: -5.0,
            cold_rel_delta_c: -4.5,
            max_temp_alarm_c: 80.0,
            spatial_tolerance_px: 1,
            min_blob_pixels: 4,
        }
    }
}

/// Portable Board Profile configuration.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BoardProfile {
    pub id: String,
    pub name: String,
    pub revision: String,
    pub alignment_mode: AlignmentMode,
    pub soak_time_s: u32,
    pub expected_voltage_v: Option<f32>,
    pub current_limit_a: Option<f32>,
    pub emissivity_override: Option<f32>,
    /// Additional close-range `(dx, dy)` pixel offset applied to FLIR PiP mapping.
    pub parallax_offset: (f32, f32),
    /// Interior PCB region of interest (normalized `0..1` in thermal FOV).
    pub board_roi: RectNorm,
    /// Shiny metal brackets / connectors to ignore on a per-side basis.
    pub exclusion_zones: Vec<BoardZone>,
    /// Functional component zones drawn by engineers (Tier 1).
    pub functional_zones: Vec<BoardZone>,
    pub thresholds: AnomalyThresholds,
}

impl Default for BoardProfile {
    fn default() -> Self {
        Self {
            id: "default-pcb".into(),
            name: "Generic PCB Profile".into(),
            revision: "Rev 1".into(),
            alignment_mode: AlignmentMode::Handheld,
            soak_time_s: 60,
            expected_voltage_v: None,
            current_limit_a: None,
            emissivity_override: None,
            parallax_offset: (0.0, 0.0),
            // Excludes outer background and bottom shiny metal frame rail.
            board_roi: RectNorm {
                x: 0.08,
                y: 0.14,
                w: 0.87,
                h: 0.70,
            },
            exclusion_zones: Vec::new(),
            functional_zones: Vec::new(),
            thresholds: AnomalyThresholds::default(),
        }
    }
}

impl BoardProfile {
    pub fn load_json(path: impl AsRef<Path>) -> Result<Self, CoreError> {
        let text = std::fs::read_to_string(path)?;
        let profile: Self = serde_json::from_str(&text)?;
        profile.validate()?;
        Ok(profile)
    }

    pub fn save_json(&self, path: impl AsRef<Path>) -> Result<(), CoreError> {
        self.validate()?;
        let text = serde_json::to_string_pretty(self)?;
        std::fs::write(path, text)?;
        Ok(())
    }

    pub fn validate(&self) -> Result<(), CoreError> {
        if self.board_roi.w <= 0.0 || self.board_roi.h <= 0.0 {
            return Err(CoreError::InvalidProfile(
                "board_roi width and height must be positive".into(),
            ));
        }
        Ok(())
    }
}
