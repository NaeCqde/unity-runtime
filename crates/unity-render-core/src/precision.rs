//! User-selectable precision levels for approximation-heavy paths.
//!
//! A host program (or the viewer CLI) picks one level; every wired
//! approximation reads its knobs from [`Precision::settings`]. The
//! default is [`Precision::Exact`], which preserves the historical
//! output exactly. Lower levels trade small, usually imperceptible
//! display error for speed and memory, and are the levels that can
//! later route work onto low-precision matrix units (Tensor cores,
//! Radeon AI accelerators, NPUs).

use crate::culling::LodSettings;

/// How much display error the caller tolerates in exchange for speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Precision {
    /// No approximation beyond the historical defaults.
    #[default]
    Exact,
    /// Mild approximation: fewer hidden-mesh rays, top-2 skinning
    /// influences, one texture mip skipped, earlier LOD, balanced
    /// foveation in VR.
    Balanced,
    /// Aggressive approximation: fewest rays and no margin ring,
    /// single-influence skinning, two texture mips skipped, much
    /// earlier LOD, aggressive foveation in VR.
    Fast,
}

/// The concrete knobs one [`Precision`] level maps to. Every field is
/// consumed by a real code path; nothing here is decorative.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrecisionSettings {
    /// Escape-ray directions per sample point in hidden-mesh closing.
    pub hidden_mesh_directions: usize,
    /// Margin rings kept around visible triangles in hidden-mesh closing.
    pub hidden_mesh_margin_rings: usize,
    /// Bone influences kept per vertex in CPU skinning (top-N by
    /// weight, renormalized). GPU skinning always uses all four.
    pub skinning_influences: usize,
    /// Texture mip levels skipped at upload (each skip quarters the
    /// uploaded texture memory).
    pub texture_mip_skip: u32,
    /// Multiplier on LOD screen-fraction thresholds; above 1 switches
    /// to lower LODs earlier.
    pub lod_threshold_scale: f32,
}

impl Precision {
    pub const ALL: [Self; 3] = [Self::Exact, Self::Balanced, Self::Fast];

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "exact" => Some(Self::Exact),
            "balanced" => Some(Self::Balanced),
            "fast" => Some(Self::Fast),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Balanced => "balanced",
            Self::Fast => "fast",
        }
    }

    pub fn settings(&self) -> PrecisionSettings {
        match self {
            Self::Exact => PrecisionSettings {
                hidden_mesh_directions: 64,
                hidden_mesh_margin_rings: 1,
                skinning_influences: 4,
                texture_mip_skip: 0,
                lod_threshold_scale: 1.0,
            },
            Self::Balanced => PrecisionSettings {
                hidden_mesh_directions: 32,
                hidden_mesh_margin_rings: 1,
                skinning_influences: 2,
                texture_mip_skip: 1,
                lod_threshold_scale: 1.5,
            },
            Self::Fast => PrecisionSettings {
                hidden_mesh_directions: 16,
                hidden_mesh_margin_rings: 0,
                skinning_influences: 1,
                texture_mip_skip: 2,
                lod_threshold_scale: 3.0,
            },
        }
    }

    /// Scale LOD thresholds by this level's factor. `Exact` returns
    /// the settings unchanged.
    pub fn apply_lod(&self, lod: LodSettings) -> LodSettings {
        let scale = self.settings().lod_threshold_scale;
        if scale == 1.0 {
            return lod;
        }
        LodSettings {
            min_screen_fraction: (lod.min_screen_fraction * scale).min(0.5),
            lod1_screen_fraction: (lod.lod1_screen_fraction * scale).min(0.9),
            lod2_screen_fraction: (lod.lod2_screen_fraction * scale).min(0.9),
            ..lod
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_exact_and_preserves_historical_knobs() {
        assert_eq!(Precision::default(), Precision::Exact);
        let s = Precision::Exact.settings();
        assert_eq!(s.hidden_mesh_directions, 64);
        assert_eq!(s.hidden_mesh_margin_rings, 1);
        assert_eq!(s.skinning_influences, 4);
        assert_eq!(s.texture_mip_skip, 0);
        assert_eq!(
            Precision::Exact.apply_lod(LodSettings::default()),
            LodSettings::default()
        );
    }

    #[test]
    fn names_round_trip() {
        for p in Precision::ALL {
            assert_eq!(Precision::from_name(p.as_str()), Some(p));
        }
        assert_eq!(Precision::from_name(" FAST "), Some(Precision::Fast));
        assert_eq!(Precision::from_name("ultra"), None);
    }

    #[test]
    fn lower_levels_approximate_more() {
        let b = Precision::Balanced.settings();
        let f = Precision::Fast.settings();
        assert!(f.hidden_mesh_directions < b.hidden_mesh_directions);
        assert!(f.skinning_influences < b.skinning_influences);
        assert!(f.texture_mip_skip > b.texture_mip_skip);
        let lod = Precision::Fast.apply_lod(LodSettings::default());
        assert!(lod.lod1_screen_fraction > LodSettings::default().lod1_screen_fraction);
    }
}
