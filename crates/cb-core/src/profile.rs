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

/// Largest temperature difference a Hot or Cold limit may ask for.
const MAX_DELTA_LIMIT_C: f32 = 200.0;
/// Calibrated video scales end at 500 °C, so a higher alarm could never fire.
const MAX_ALARM_C: f32 = 500.0;
const MAX_SPATIAL_TOLERANCE_PX: usize = 16;
/// About 1.5% of a 160x120 frame. A large minimum can still hide a small hot component, so this
/// only rules out values that would hide nearly anything.
const MAX_MIN_BLOB_PIXELS: usize = 300;

fn hot_limit_ok(v: f32) -> bool {
    v > 0.0 && v <= MAX_DELTA_LIMIT_C
}

fn cold_limit_ok(v: f32) -> bool {
    (-MAX_DELTA_LIMIT_C..0.0).contains(&v)
}

fn alarm_ok(v: f32) -> bool {
    v > 0.0 && v <= MAX_ALARM_C
}

impl AnomalyThresholds {
    /// The values analysis uses: any setting outside the allowed range is replaced by its default.
    /// Boards saved by older versions are read without validation, and such a value could switch
    /// detection off without any sign of it.
    pub(crate) fn sanitized(&self) -> Self {
        let d = Self::default();
        let keep = |ok: bool, v: f32, fallback: f32| if ok { v } else { fallback };
        Self {
            hot_abs_delta_c: keep(hot_limit_ok(self.hot_abs_delta_c), self.hot_abs_delta_c, d.hot_abs_delta_c),
            hot_rel_delta_c: keep(hot_limit_ok(self.hot_rel_delta_c), self.hot_rel_delta_c, d.hot_rel_delta_c),
            cold_abs_delta_c: keep(cold_limit_ok(self.cold_abs_delta_c), self.cold_abs_delta_c, d.cold_abs_delta_c),
            cold_rel_delta_c: keep(cold_limit_ok(self.cold_rel_delta_c), self.cold_rel_delta_c, d.cold_rel_delta_c),
            max_temp_alarm_c: keep(alarm_ok(self.max_temp_alarm_c), self.max_temp_alarm_c, d.max_temp_alarm_c),
            spatial_tolerance_px: if self.spatial_tolerance_px <= MAX_SPATIAL_TOLERANCE_PX {
                self.spatial_tolerance_px
            } else {
                d.spatial_tolerance_px
            },
            min_blob_pixels: if (1..=MAX_MIN_BLOB_PIXELS).contains(&self.min_blob_pixels) {
                self.min_blob_pixels
            } else {
                d.min_blob_pixels
            },
        }
    }
}

/// Whether the rectangle covers at least one pixel centre of a 160x120 thermal frame.
fn covers_a_pixel(r: &RectNorm) -> bool {
    (0..120).any(|y| {
        (0..160).any(|x| r.contains((x as f32 + 0.5) / 160.0, (y as f32 + 0.5) / 120.0))
    })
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
    /// Interior PCB region of interest (normalized `0..1` in thermal FOV): the front's, and the
    /// back's too while [`Self::board_roi_back`] is unset. Read it through [`Self::roi`].
    pub board_roi: RectNorm,
    /// The back's own board area. Versions up to 0.3.1 ignore it and use `board_roi` for both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board_roi_back: Option<RectNorm>,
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
            board_roi_back: None,
            exclusion_zones: Vec::new(),
            functional_zones: Vec::new(),
            thresholds: AnomalyThresholds::default(),
        }
    }
}

impl BoardProfile {
    /// The board area inspected on `side`.
    pub fn roi(&self, side: BoardSide) -> &RectNorm {
        match (side, &self.board_roi_back) {
            (BoardSide::Back, Some(back)) => back,
            _ => &self.board_roi,
        }
    }

    /// The profile with `board_roi` set to the area of `side`, for the alignment functions,
    /// which are not told the side.
    pub fn for_side(&self, side: BoardSide) -> Self {
        Self {
            board_roi: *self.roi(side),
            board_roi_back: None,
            ..self.clone()
        }
    }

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
        let id = self.id.trim();
        if id != self.id {
            return Err(CoreError::InvalidProfile(
                "profile id must not start or end with a space".into(),
            ));
        }
        if id.is_empty() || id.chars().count() > 128 || id.chars().any(char::is_control) {
            return Err(CoreError::InvalidProfile(
                "profile id must be 1..=128 non-control characters".into(),
            ));
        }
        if self.name.chars().count() > 200 || self.name.chars().any(char::is_control) {
            return Err(CoreError::InvalidProfile(
                "profile name must be at most 200 non-control characters".into(),
            ));
        }
        if self.revision.chars().count() > 120 || self.revision.chars().any(char::is_control) {
            return Err(CoreError::InvalidProfile(
                "profile revision must be at most 120 non-control characters".into(),
            ));
        }
        for (roi, label) in [
            (Some(&self.board_roi), "board_roi"),
            (self.board_roi_back.as_ref(), "board_roi_back"),
        ] {
            let Some(roi) = roi else { continue };
            validate_rect(roi, label)?;
            if !covers_a_pixel(roi) {
                return Err(CoreError::InvalidProfile(
                    "the board area is too small: it contains no pixel of the thermal image".into(),
                ));
            }
        }
        if !self.parallax_offset.0.is_finite()
            || !self.parallax_offset.1.is_finite()
            || !(-2000.0..=2000.0).contains(&self.parallax_offset.0)
            || !(-2000.0..=2000.0).contains(&self.parallax_offset.1)
        {
            return Err(CoreError::InvalidProfile(
                "parallax_offset must be finite and within -2000..=2000".into(),
            ));
        }
        if let Some(e) = self.emissivity_override
            && (!e.is_finite() || !(0.01..=1.0).contains(&e))
        {
            return Err(CoreError::InvalidProfile(
                "emissivity_override must be finite and within 0.01..=1.0".into(),
            ));
        }
        if let Some(v) = self.expected_voltage_v
            && !v.is_finite()
        {
            return Err(CoreError::InvalidProfile(
                "expected_voltage_v must be finite".into(),
            ));
        }
        if let Some(c) = self.current_limit_a
            && !c.is_finite()
        {
            return Err(CoreError::InvalidProfile(
                "current_limit_a must be finite".into(),
            ));
        }
        let th = &self.thresholds;
        if !th.hot_abs_delta_c.is_finite()
            || !th.hot_rel_delta_c.is_finite()
            || !th.cold_abs_delta_c.is_finite()
            || !th.cold_rel_delta_c.is_finite()
            || !th.max_temp_alarm_c.is_finite()
        {
            return Err(CoreError::InvalidProfile(
                "thresholds must be finite numbers".into(),
            ));
        }
        for (ok, setting) in [
            (hot_limit_ok(th.hot_abs_delta_c), "Hot limit against the reference (hot_abs_delta_c)"),
            (hot_limit_ok(th.hot_rel_delta_c), "Hot limit against the rest of the board (hot_rel_delta_c)"),
        ] {
            if !ok {
                return Err(CoreError::InvalidProfile(format!(
                    "{setting} must be more than 0 and at most {MAX_DELTA_LIMIT_C} °C"
                )));
            }
        }
        for (ok, setting) in [
            (cold_limit_ok(th.cold_abs_delta_c), "Cold limit against the reference (cold_abs_delta_c)"),
            (cold_limit_ok(th.cold_rel_delta_c), "Cold limit against the rest of the board (cold_rel_delta_c)"),
        ] {
            if !ok {
                return Err(CoreError::InvalidProfile(format!(
                    "{setting} must be below 0 and at least -{MAX_DELTA_LIMIT_C} °C"
                )));
            }
        }
        if !alarm_ok(th.max_temp_alarm_c) {
            return Err(CoreError::InvalidProfile(format!(
                "Maximum temperature alarm (max_temp_alarm_c) must be more than 0 and at most {MAX_ALARM_C} °C"
            )));
        }
        if th.spatial_tolerance_px > MAX_SPATIAL_TOLERANCE_PX {
            return Err(CoreError::InvalidProfile(
                "spatial_tolerance_px must be at most 16".into(),
            ));
        }
        if !(1..=MAX_MIN_BLOB_PIXELS).contains(&th.min_blob_pixels) {
            return Err(CoreError::InvalidProfile(format!(
                "Smallest reported spot (min_blob_pixels) must be between 1 and {MAX_MIN_BLOB_PIXELS} pixels"
            )));
        }
        if self.exclusion_zones.len() > 256 || self.functional_zones.len() > 256 {
            return Err(CoreError::InvalidProfile(
                "zone list exceeds 256 entries".into(),
            ));
        }
        for z in self.exclusion_zones.iter().chain(self.functional_zones.iter()) {
            let zid = z.id.trim();
            if zid.is_empty() || zid.chars().count() > 128 || zid.chars().any(char::is_control) {
                return Err(CoreError::InvalidProfile(
                    "zone id must be 1..=128 non-control characters".into(),
                ));
            }
            if z.name.chars().count() > 200 || z.name.chars().any(char::is_control) {
                return Err(CoreError::InvalidProfile(
                    "zone name must be at most 200 non-control characters".into(),
                ));
            }
            if let Some(ref cc) = z.component_class
                && cc.chars().count() > 120
            {
                return Err(CoreError::InvalidProfile(
                    "zone component_class must be at most 120 characters".into(),
                ));
            }
            if let Some(ref notes) = z.notes
                && notes.chars().count() > 2000
            {
                return Err(CoreError::InvalidProfile(
                    "zone notes must be at most 2000 characters".into(),
                ));
            }
            validate_rect(&z.rect, "zone")?;
        }
        Ok(())
    }
}

fn validate_rect(r: &RectNorm, label: &str) -> Result<(), CoreError> {
    if !r.x.is_finite()
        || !r.y.is_finite()
        || !r.w.is_finite()
        || !r.h.is_finite()
        || !(0.0..=1.0).contains(&r.x)
        || !(0.0..=1.0).contains(&r.y)
        || !(r.w > 0.0 && r.w <= 1.0)
        || !(r.h > 0.0 && r.h <= 1.0)
        || r.x + r.w > 1.0001
        || r.y + r.h > 1.0001
    {
        return Err(CoreError::InvalidProfile(format!(
            "{label} coordinates must be finite and normalized within 0..=1 with positive size"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_rect_checks_bounds_sum_with_tolerance() {
        assert!(validate_rect(&RectNorm { x: 0.08, y: 0.0, w: 0.92, h: 1.0 }, "roi").is_ok());
        assert!(validate_rect(&RectNorm { x: 0.8, y: 0.0, w: 0.5, h: 0.5 }, "roi").is_err());
        assert!(validate_rect(&RectNorm { x: 0.0, y: 0.8, w: 0.5, h: 0.5 }, "roi").is_err());
    }
}
