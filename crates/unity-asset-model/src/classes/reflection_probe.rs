//! `ReflectionProbe` (class 215): a cubemap capture volume placed in the scene.
//!
//! The probe's influence box (`m_BoxSize` around the transform position plus `m_BoxOffset`),
//! its importance and intensity, and the cubemap it captured (`m_BakedTexture`, or
//! `m_CustomBakedTexture` in custom mode) are what a renderer needs to sample environment
//! reflections; capture settings it does not (clear flags, refresh mode, culling mask, …)
//! stay reachable through [`Residual`]. Every field past the identity pair is optional, so
//! older serialized versions parse with the missing ones as `None`.

use super::ids;
use crate::fields::{
    get_bool, get_model, i, opt_bool, opt_f32, opt_i32, opt_model, Model, Residual,
};
use crate::math::Vec3;
use crate::object::Class;
use crate::types::{opt_pptr, PPtr};
use anyhow::Result;
use unity_asset_io::Val;

/// The Unity `ReflectionProbeMode` values as they are serialized into `m_Mode`.
pub mod reflection_probe_mode {
    /// The cubemap was baked in the editor (`m_BakedTexture`).
    pub const BAKED: i32 = 0;
    /// The cubemap was assigned by hand (`m_CustomBakedTexture`).
    pub const CUSTOM: i32 = 1;
    /// The cubemap is captured at runtime; a built bundle carries no pixels for it.
    pub const REALTIME: i32 = 2;
}

/// A typed `ReflectionProbe`.
#[derive(Clone, Debug, PartialEq)]
pub struct ReflectionProbe {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Enabled`: whether the probe contributes at all.
    pub enabled: bool,
    /// `m_Mode`: one of [`reflection_probe_mode`]; `None` when absent (treat as baked).
    pub mode: Option<i32>,
    /// `m_Importance`: higher wins where probe boxes overlap.
    pub importance: Option<i32>,
    /// `m_Intensity`: multiplier on the captured cubemap.
    pub intensity: Option<f32>,
    /// `m_BoxSize`: full size of the influence box, centred on the probe position.
    pub box_size: Option<Vec3>,
    /// `m_BoxOffset`: offset of the influence box centre from the probe position.
    pub box_offset: Option<Vec3>,
    /// `m_BoxProjection`: whether reflections are projected onto the influence box
    /// (parallax correction) instead of sampled as if infinitely far.
    pub box_projection: Option<bool>,
    /// `m_BlendDistance`: distance from the box surface over which the probe blends out.
    pub blend_distance: Option<f32>,
    /// `m_Resolution`: capture resolution in texels per face.
    pub resolution: Option<i32>,
    /// `m_HDR`: whether the capture is high dynamic range.
    pub hdr: Option<bool>,
    /// `m_BakedTexture`: the baked cubemap (a [`super::cubemap::Cubemap`]), when present.
    pub baked_texture: Option<PPtr>,
    /// `m_CustomBakedTexture`: the hand-assigned cubemap of custom mode, when present.
    pub custom_baked_texture: Option<PPtr>,
    /// Fields not modelled above (`m_ClearFlags`, `m_RefreshMode`, `m_CullingMask`, …).
    pub rest: Residual,
}

const MODELLED: &[&str] = &[
    "m_GameObject",
    "m_Enabled",
    "m_Mode",
    "m_Importance",
    "m_Intensity",
    "m_BoxSize",
    "m_BoxOffset",
    "m_BoxProjection",
    "m_BlendDistance",
    "m_Resolution",
    "m_HDR",
    "m_BakedTexture",
    "m_CustomBakedTexture",
];

impl ReflectionProbe {
    /// The cubemap this probe samples from, by mode: the custom texture in custom mode, the
    /// baked texture otherwise, each falling back to the other when the preferred one is
    /// missing or null (a realtime probe in a built bundle may still carry its last bake).
    /// `None` when the probe has no cubemap pixels at all.
    pub fn cubemap(&self) -> Option<PPtr> {
        let baked = self.baked_texture.filter(|p| !p.is_null());
        let custom = self.custom_baked_texture.filter(|p| !p.is_null());
        match self.mode {
            Some(reflection_probe_mode::CUSTOM) => custom.or(baked),
            _ => baked.or(custom),
        }
    }

    /// The effective intensity: the serialized value, or 1 when absent.
    pub fn effective_intensity(&self) -> f32 {
        self.intensity.unwrap_or(1.0)
    }

    /// The effective importance: the serialized value, or 0 when absent.
    pub fn effective_importance(&self) -> i32 {
        self.importance.unwrap_or(0)
    }
}

impl Model for ReflectionProbe {
    fn from_val(v: &Val) -> Result<ReflectionProbe> {
        Ok(ReflectionProbe {
            game_object: get_model(v, "m_GameObject")?,
            enabled: get_bool(v, "m_Enabled")?,
            mode: opt_i32(v, "m_Mode")?,
            importance: opt_i32(v, "m_Importance")?,
            intensity: opt_f32(v, "m_Intensity")?,
            box_size: opt_model(v, "m_BoxSize")?,
            box_offset: opt_model(v, "m_BoxOffset")?,
            box_projection: opt_bool(v, "m_BoxProjection")?,
            blend_distance: opt_f32(v, "m_BlendDistance")?,
            resolution: opt_i32(v, "m_Resolution")?,
            hdr: opt_bool(v, "m_HDR")?,
            baked_texture: opt_pptr(v, "m_BakedTexture")?,
            custom_baked_texture: opt_pptr(v, "m_CustomBakedTexture")?,
            rest: Residual::split(v, MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        // Optional fields are emitted only when present, so an older form round-trips
        // without gaining fields it never had.
        let mut modelled = vec![
            ("m_GameObject", self.game_object.to_val()),
            ("m_Enabled", Val::Bool(self.enabled)),
        ];
        if let Some(mode) = self.mode {
            modelled.push(("m_Mode", i(mode)));
        }
        if let Some(importance) = self.importance {
            modelled.push(("m_Importance", i(importance)));
        }
        if let Some(intensity) = self.intensity {
            modelled.push(("m_Intensity", Val::F32(intensity)));
        }
        if let Some(box_size) = &self.box_size {
            modelled.push(("m_BoxSize", box_size.to_val()));
        }
        if let Some(box_offset) = &self.box_offset {
            modelled.push(("m_BoxOffset", box_offset.to_val()));
        }
        if let Some(box_projection) = self.box_projection {
            modelled.push(("m_BoxProjection", Val::Bool(box_projection)));
        }
        if let Some(blend) = self.blend_distance {
            modelled.push(("m_BlendDistance", Val::F32(blend)));
        }
        if let Some(resolution) = self.resolution {
            modelled.push(("m_Resolution", i(resolution)));
        }
        if let Some(hdr) = self.hdr {
            modelled.push(("m_HDR", Val::Bool(hdr)));
        }
        if let Some(p) = &self.baked_texture {
            modelled.push(("m_BakedTexture", p.to_val()));
        }
        if let Some(p) = &self.custom_baked_texture {
            modelled.push(("m_CustomBakedTexture", p.to_val()));
        }
        self.rest.assemble(modelled)
    }
}

impl Class for ReflectionProbe {
    const CLASS_ID: i32 = ids::REFLECTION_PROBE;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::obj;

    fn pptr(path_id: i64) -> PPtr {
        PPtr {
            file_id: 0,
            path_id,
        }
    }

    fn sample_val() -> Val {
        obj(vec![
            ("m_GameObject", pptr(7).to_val()),
            ("m_Enabled", Val::Bool(true)),
            ("m_Mode", i(reflection_probe_mode::BAKED)),
            ("m_Importance", i(3)),
            ("m_Intensity", Val::F32(0.8)),
            ("m_BoxSize", Vec3::new(10.0, 4.0, 10.0).to_val()),
            ("m_BoxOffset", Vec3::new(0.0, 1.0, 0.0).to_val()),
            ("m_BoxProjection", Val::Bool(true)),
            ("m_BlendDistance", Val::F32(1.0)),
            ("m_Resolution", i(256)),
            ("m_HDR", Val::Bool(true)),
            ("m_BakedTexture", pptr(101).to_val()),
            ("m_CustomBakedTexture", pptr(0).to_val()),
            ("m_ClearFlags", i(2)),
        ])
    }

    #[test]
    fn class_id_matches_unitys_reflection_probe() {
        assert_eq!(<ReflectionProbe as Class>::CLASS_ID, 215);
    }

    #[test]
    fn reads_the_box_and_the_baked_cubemap() {
        let probe = ReflectionProbe::from_val(&sample_val()).expect("parse");
        assert!(probe.enabled);
        assert_eq!(probe.effective_importance(), 3);
        assert_eq!(probe.effective_intensity(), 0.8);
        assert_eq!(probe.box_size, Some(Vec3::new(10.0, 4.0, 10.0)));
        assert_eq!(probe.box_offset, Some(Vec3::new(0.0, 1.0, 0.0)));
        assert_eq!(probe.box_projection, Some(true));
        assert_eq!(probe.cubemap(), Some(pptr(101)));
        assert!(probe.rest.get("m_ClearFlags").is_some());
    }

    #[test]
    fn custom_mode_prefers_the_custom_cubemap() {
        let mut v = sample_val();
        match &mut v {
            Val::Obj(fields) => {
                for (name, val) in fields.iter_mut() {
                    match name.as_str() {
                        "m_Mode" => *val = i(reflection_probe_mode::CUSTOM),
                        "m_CustomBakedTexture" => *val = pptr(202).to_val(),
                        _ => {}
                    }
                }
            }
            _ => panic!("expected an object val"),
        }
        let probe = ReflectionProbe::from_val(&v).expect("parse custom");
        assert_eq!(probe.cubemap(), Some(pptr(202)));
    }

    #[test]
    fn round_trips_through_val() {
        let probe = ReflectionProbe::from_val(&sample_val()).expect("parse");
        let back = ReflectionProbe::from_val(&probe.to_val()).expect("re-parse");
        assert_eq!(back, probe);
    }

    #[test]
    fn capture_settings_survive_in_the_residual() {
        let v = obj(vec![
            ("m_GameObject", pptr(7).to_val()),
            ("m_Enabled", Val::Bool(true)),
        ]);
        let mut v = v;
        match &mut v {
            Val::Obj(fields) => fields.push(("m_RefreshMode".to_string(), i(1))),
            _ => panic!("expected an object val"),
        }
        let probe = ReflectionProbe::from_val(&v).expect("parse with extras");
        assert!(probe.rest.get("m_RefreshMode").is_some());
        assert_eq!(probe.cubemap(), None);
        assert_eq!(probe.effective_intensity(), 1.0);
        assert_eq!(probe.effective_importance(), 0);
    }
}
