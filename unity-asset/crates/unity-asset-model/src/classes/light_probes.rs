//! `LightProbes` (class 258) and `LightProbeGroup` (class 220): the baked light-probe data a
//! scene carries for dynamic objects that have no lightmap assignment.
//!
//! The runtime form inside a built bundle is the single `LightProbes` object a
//! [`super::lightmap_settings::LightmapSettings`]' `m_LightProbes` points at: one
//! [`SphericalHarmonicsL2`] per probe position, plus the tetrahedralization Unity computed over
//! those positions so a renderer can barycentrically interpolate the coefficients instead of
//! snapping to the nearest probe. `LightProbeGroup` is the editor-side placement component;
//! it carries only local probe positions and is modelled so a scene read in editor form does
//! not lose them.
//!
//! Every field is optional here, as in [`super::lightmap_settings`]: the editor and runtime
//! forms differ, and whatever a form does not carry stays empty and survives through
//! [`Residual`].

use super::ids;
use crate::fields::{
    get_models, i, models_val, obj, opt_bool, opt_model, opt_string, Model, Residual,
};
use crate::math::Vec3;
use crate::object::Class;
use crate::types::PPtr;
use anyhow::{anyhow, Result};
use unity_asset_io::Val;

/// One probe's baked irradiance as second-order spherical harmonics: nine coefficients per
/// colour channel, stored channel-major (`sh[channel * 9 + coefficient]`).
///
/// Coefficient order within a channel is Unity's `SphericalHarmonicsL2` order: `L0`,
/// `L1` (y, z, x), then `L2` (xy, yz, 3z²−1, xz, x²−y²). The values are Unity's baked
/// coefficients as serialized; turning them into irradiance for a normal is the renderer's
/// evaluation step, not this parser's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SphericalHarmonicsL2 {
    /// The 27 coefficients (`sh`): red 0..9, green 9..18, blue 18..27.
    pub sh: [f32; 27],
}

impl Default for SphericalHarmonicsL2 {
    fn default() -> SphericalHarmonicsL2 {
        SphericalHarmonicsL2 { sh: [0.0; 27] }
    }
}

impl SphericalHarmonicsL2 {
    /// One coefficient: `channel` 0..3 (r, g, b), `index` 0..9 in the order documented above.
    pub fn coefficient(&self, channel: usize, index: usize) -> f32 {
        self.sh[channel * 9 + index]
    }
}

impl Model for SphericalHarmonicsL2 {
    fn from_val(v: &Val) -> Result<SphericalHarmonicsL2> {
        // Serialized as a struct holding one `sh` float array; accept a bare array too, so a
        // form that inlines the coefficients still parses.
        let items = match v.get("sh") {
            Some(sh) => sh
                .as_arr()
                .ok_or_else(|| anyhow!("field `sh` is not an array"))?,
            None => v
                .as_arr()
                .ok_or_else(|| anyhow!("spherical harmonics hold no `sh` array"))?,
        };
        let mut sh = [0.0f32; 27];
        for (slot, item) in sh.iter_mut().zip(items.iter()) {
            *slot = item
                .as_f32()
                .ok_or_else(|| anyhow!("`sh` holds a non-number"))?;
        }
        Ok(SphericalHarmonicsL2 { sh })
    }

    fn to_val(&self) -> Val {
        obj(vec![(
            "sh",
            Val::Arr(self.sh.iter().map(|&x| Val::F32(x)).collect()),
        )])
    }
}

/// One tetrahedron of the probe tetrahedralization: four indices into the probe positions.
#[derive(Clone, Debug, PartialEq)]
pub struct Tetrahedron {
    /// `indices`: the four probe indices forming this cell.
    pub indices: [i32; 4],
    /// `valid`: whether Unity marked the cell usable (hull cells are not); `None` when absent.
    pub valid: Option<bool>,
    /// Fields not modelled above (`matrix`, the precomputed barycentric transform).
    pub rest: Residual,
}

const TETRA_MODELLED: &[&str] = &["indices", "valid"];

impl Model for Tetrahedron {
    fn from_val(v: &Val) -> Result<Tetrahedron> {
        let items = v
            .get("indices")
            .and_then(Val::as_arr)
            .ok_or_else(|| anyhow!("tetrahedron holds no `indices` array"))?;
        if items.len() != 4 {
            return Err(anyhow!(
                "tetrahedron has {} indices, expected 4",
                items.len()
            ));
        }
        let mut indices = [0i32; 4];
        for (slot, item) in indices.iter_mut().zip(items.iter()) {
            *slot = item
                .as_i64()
                .ok_or_else(|| anyhow!("`indices` holds a non-integer"))?
                as i32;
        }
        Ok(Tetrahedron {
            indices,
            valid: opt_bool(v, "valid")?,
            rest: Residual::split(v, TETRA_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = vec![(
            "indices",
            Val::Arr(self.indices.iter().map(|&n| i(n)).collect()),
        )];
        if let Some(valid) = self.valid {
            modelled.push(("valid", Val::Bool(valid)));
        }
        self.rest.assemble(modelled)
    }
}

/// The tetrahedralization over the probe positions (`m_Tetrahedralization`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tetrahedralization {
    /// `m_Tetrahedra`: the interpolation cells.
    pub tetrahedra: Vec<Tetrahedron>,
    /// Fields not modelled above (`m_HullRays`, used outside the hull).
    pub rest: Residual,
}

const TETRAHEDRALIZATION_MODELLED: &[&str] = &["m_Tetrahedra"];

impl Model for Tetrahedralization {
    fn from_val(v: &Val) -> Result<Tetrahedralization> {
        Ok(Tetrahedralization {
            tetrahedra: if v.get("m_Tetrahedra").is_some() {
                get_models(v, "m_Tetrahedra")?
            } else {
                Vec::new()
            },
            rest: Residual::split(v, TETRAHEDRALIZATION_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = Vec::new();
        if self.rest.should_emit("m_Tetrahedra") || !self.tetrahedra.is_empty() {
            modelled.push(("m_Tetrahedra", models_val(&self.tetrahedra)));
        }
        self.rest.assemble(modelled)
    }
}

/// A typed `LightProbes`: the scene's baked probe positions and coefficients.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightProbes {
    /// `m_Name`, when present.
    pub name: Option<String>,
    /// `m_BakedCoefficients`: one SH record per probe, in [`Self::probe_positions`] order.
    pub baked_coefficients: Vec<SphericalHarmonicsL2>,
    /// `m_ProbePositions`: the world-space probe positions.
    pub probe_positions: Vec<Vec3>,
    /// `m_Tetrahedralization`: the interpolation cells over the positions, when present.
    pub tetrahedralization: Option<Tetrahedralization>,
    /// Fields not modelled above (`m_BakedLightOcclusion`, shadow-mask data, …).
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_Name",
    "m_BakedCoefficients",
    "m_ProbePositions",
    "m_Tetrahedralization",
];

impl LightProbes {
    /// Whether the data can shade anything: at least one position with a coefficient.
    pub fn is_usable(&self) -> bool {
        !self.probe_positions.is_empty()
            && self.baked_coefficients.len() >= self.probe_positions.len()
    }

    /// The interpolation cells, empty when the tetrahedralization is absent.
    pub fn tetrahedra(&self) -> &[Tetrahedron] {
        match &self.tetrahedralization {
            Some(t) => &t.tetrahedra,
            None => &[],
        }
    }
}

impl Model for LightProbes {
    fn from_val(v: &Val) -> Result<LightProbes> {
        Ok(LightProbes {
            name: opt_string(v, "m_Name")?,
            baked_coefficients: if v.get("m_BakedCoefficients").is_some() {
                get_models(v, "m_BakedCoefficients")?
            } else {
                Vec::new()
            },
            probe_positions: if v.get("m_ProbePositions").is_some() {
                get_models(v, "m_ProbePositions")?
            } else {
                Vec::new()
            },
            tetrahedralization: opt_model(v, "m_Tetrahedralization")?,
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = Vec::new();
        if let Some(name) = &self.name {
            modelled.push(("m_Name", Val::Str(name.clone())));
        }
        if self.rest.should_emit("m_BakedCoefficients") || !self.baked_coefficients.is_empty() {
            modelled.push(("m_BakedCoefficients", models_val(&self.baked_coefficients)));
        }
        if self.rest.should_emit("m_ProbePositions") || !self.probe_positions.is_empty() {
            modelled.push(("m_ProbePositions", models_val(&self.probe_positions)));
        }
        if let Some(t) = &self.tetrahedralization {
            modelled.push(("m_Tetrahedralization", t.to_val()));
        }
        self.rest.assemble(modelled)
    }
}

impl Class for LightProbes {
    const CLASS_ID: i32 = ids::LIGHT_PROBES;
}

/// A typed `LightProbeGroup`: the editor placement component (local probe positions only;
/// the baked coefficients live in [`LightProbes`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LightProbeGroup {
    /// `m_GameObject`, when present.
    pub game_object: Option<PPtr>,
    /// `m_Enabled`, when present.
    pub enabled: Option<bool>,
    /// `m_ProbePositions`: positions local to the group's transform.
    pub probe_positions: Vec<Vec3>,
    /// Fields not modelled above.
    pub rest: Residual,
}

const GROUP_MODELLED: &[&str] = &["m_GameObject", "m_Enabled", "m_ProbePositions"];

impl Model for LightProbeGroup {
    fn from_val(v: &Val) -> Result<LightProbeGroup> {
        Ok(LightProbeGroup {
            game_object: crate::types::opt_pptr(v, "m_GameObject")?,
            enabled: opt_bool(v, "m_Enabled")?,
            probe_positions: if v.get("m_ProbePositions").is_some() {
                get_models(v, "m_ProbePositions")?
            } else {
                Vec::new()
            },
            rest: Residual::split(v, GROUP_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = Vec::new();
        if let Some(p) = &self.game_object {
            modelled.push(("m_GameObject", p.to_val()));
        }
        if let Some(enabled) = self.enabled {
            modelled.push(("m_Enabled", Val::Bool(enabled)));
        }
        if self.rest.should_emit("m_ProbePositions") || !self.probe_positions.is_empty() {
            modelled.push(("m_ProbePositions", models_val(&self.probe_positions)));
        }
        self.rest.assemble(modelled)
    }
}

impl Class for LightProbeGroup {
    const CLASS_ID: i32 = ids::LIGHT_PROBE_GROUP;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::obj;

    fn sh_val(base: f32) -> Val {
        obj(vec![(
            "sh",
            Val::Arr((0..27).map(|n| Val::F32(base + n as f32)).collect()),
        )])
    }

    fn runtime_val() -> Val {
        obj(vec![
            ("m_Name", Val::Str("LightProbes".into())),
            (
                "m_BakedCoefficients",
                Val::Arr(vec![sh_val(0.0), sh_val(100.0)]),
            ),
            (
                "m_ProbePositions",
                Val::Arr(vec![
                    Vec3::new(0.0, 1.0, 0.0).to_val(),
                    Vec3::new(4.0, 1.0, 0.0).to_val(),
                ]),
            ),
            (
                "m_Tetrahedralization",
                obj(vec![
                    (
                        "m_Tetrahedra",
                        Val::Arr(vec![obj(vec![
                            ("indices", Val::Arr(vec![i(0), i(1), i(1), i(0)])),
                            ("valid", Val::Bool(true)),
                        ])]),
                    ),
                    ("m_HullRays", Val::Arr(vec![])),
                ]),
            ),
            ("m_BakedLightOcclusion", Val::Arr(vec![])),
        ])
    }

    #[test]
    fn reads_the_runtime_form() {
        let probes = LightProbes::from_val(&runtime_val()).expect("parse");
        assert!(probes.is_usable());
        assert_eq!(probes.probe_positions.len(), 2);
        assert_eq!(probes.probe_positions[1], Vec3::new(4.0, 1.0, 0.0));
        // Channel-major storage: green L0 is coefficient 9.
        assert_eq!(probes.baked_coefficients[1].coefficient(1, 0), 109.0);
        assert_eq!(probes.tetrahedra().len(), 1);
        assert_eq!(probes.tetrahedra()[0].indices, [0, 1, 1, 0]);
        assert_eq!(probes.tetrahedra()[0].valid, Some(true));
        assert!(probes.rest.get("m_BakedLightOcclusion").is_some());
    }

    #[test]
    fn round_trips_through_val() {
        let probes = LightProbes::from_val(&runtime_val()).expect("parse");
        let back = LightProbes::from_val(&probes.to_val()).expect("re-parse");
        assert_eq!(back, probes);
    }

    #[test]
    fn an_empty_form_parses_and_is_not_usable() {
        let probes = LightProbes::from_val(&obj(vec![])).expect("parse empty");
        assert!(!probes.is_usable());
        assert!(probes.tetrahedra().is_empty());
    }

    #[test]
    fn short_coefficient_arrays_are_zero_padded() {
        let v = obj(vec![("sh", Val::Arr(vec![Val::F32(0.5)]))]);
        let sh = SphericalHarmonicsL2::from_val(&v).expect("parse short sh");
        assert_eq!(sh.coefficient(0, 0), 0.5);
        assert_eq!(sh.coefficient(2, 8), 0.0);
    }

    #[test]
    fn class_ids_match_unitys_light_probes() {
        assert_eq!(<LightProbes as Class>::CLASS_ID, 258);
        assert_eq!(<LightProbeGroup as Class>::CLASS_ID, 220);
    }
}
