//! `Canvas` (223), `CanvasRenderer` (222) and `CanvasGroup` (225).

use super::ids;
use crate::fields::{get_model, i, opt_bool, opt_f32, opt_i32, opt_model, Model, Residual};
use crate::object::Class;
use crate::types::PPtr;
use anyhow::Result;
use unity_asset_io::Val;

/// A typed `Canvas` (class 223).
#[derive(Clone, Debug, PartialEq)]
pub struct Canvas {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_RenderMode`: `0` = ScreenSpaceOverlay, `1` = ScreenSpaceCamera, `2` = WorldSpace.
    pub render_mode: i32,
    /// `m_Camera`: render camera for `ScreenSpaceCamera` / event camera for `WorldSpace`.
    pub camera: PPtr,
    /// `m_PlaneDistance` (default `100.0`).
    pub plane_distance: f32,
    /// `m_PixelPerfect` (default `false`).
    pub pixel_perfect: bool,
    /// `m_OverrideSorting` (default `false`).
    pub override_sorting: bool,
    /// `m_SortingLayerID` (default `0`).
    pub sorting_layer_id: i32,
    /// `m_SortingOrder` (default `0`).
    pub sorting_order: i32,
    /// `m_TargetDisplay` (default `0`).
    pub target_display: i32,
    /// Fields not modelled above.
    pub rest: Residual,
}

const CANVAS_MODELLED: &[&str] = &[
    "m_GameObject",
    "m_Enabled",
    "m_RenderMode",
    "m_Camera",
    "m_PlaneDistance",
    "m_PixelPerfect",
    "m_OverrideSorting",
    "m_SortingLayerID",
    "m_SortingOrder",
    "m_TargetDisplay",
];

impl Model for Canvas {
    fn from_val(v: &Val) -> Result<Canvas> {
        Ok(Canvas {
            game_object: get_model(v, "m_GameObject")?,
            enabled: opt_bool(v, "m_Enabled")?.unwrap_or(true),
            render_mode: opt_i32(v, "m_RenderMode")?.unwrap_or(0),
            camera: opt_model(v, "m_Camera")?.unwrap_or_default(),
            plane_distance: opt_f32(v, "m_PlaneDistance")?.unwrap_or(100.0),
            pixel_perfect: opt_bool(v, "m_PixelPerfect")?.unwrap_or(false),
            override_sorting: opt_bool(v, "m_OverrideSorting")?.unwrap_or(false),
            sorting_layer_id: opt_i32(v, "m_SortingLayerID")?.unwrap_or(0),
            sorting_order: opt_i32(v, "m_SortingOrder")?.unwrap_or(0),
            target_display: opt_i32(v, "m_TargetDisplay")?.unwrap_or(0),
            rest: Residual::split(v, CANVAS_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut f = vec![("m_GameObject", self.game_object.to_val())];
        if self.rest.should_emit("m_Enabled") {
            f.push(("m_Enabled", Val::Bool(self.enabled)));
        }
        if self.rest.should_emit("m_RenderMode") {
            f.push(("m_RenderMode", i(self.render_mode)));
        }
        if self.rest.should_emit("m_Camera") {
            f.push(("m_Camera", self.camera.to_val()));
        }
        if self.rest.should_emit("m_PlaneDistance") {
            f.push(("m_PlaneDistance", Val::F32(self.plane_distance)));
        }
        if self.rest.should_emit("m_PixelPerfect") {
            f.push(("m_PixelPerfect", Val::Bool(self.pixel_perfect)));
        }
        if self.rest.should_emit("m_OverrideSorting") {
            f.push(("m_OverrideSorting", Val::Bool(self.override_sorting)));
        }
        if self.rest.should_emit("m_SortingLayerID") {
            f.push(("m_SortingLayerID", i(self.sorting_layer_id)));
        }
        if self.rest.should_emit("m_SortingOrder") {
            f.push(("m_SortingOrder", i(self.sorting_order)));
        }
        if self.rest.should_emit("m_TargetDisplay") {
            f.push(("m_TargetDisplay", i(self.target_display)));
        }
        self.rest.assemble(f)
    }
}

impl Class for Canvas {
    const CLASS_ID: i32 = ids::CANVAS;
}

/// How a [`Canvas`] is positioned and projected (`Canvas.renderMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CanvasRenderMode {
    /// Drawn directly in screen space on top of the 3D scene (`0`).
    #[default]
    ScreenSpaceOverlay,
    /// Drawn in screen space at `plane_distance` in front of a camera (`1`).
    ScreenSpaceCamera,
    /// Placed in 3D world space using the canvas transform (`2`).
    WorldSpace,
}

impl Canvas {
    /// The render mode as an enum instead of the raw `m_RenderMode` int.
    pub fn render_mode_kind(&self) -> CanvasRenderMode {
        match self.render_mode {
            1 => CanvasRenderMode::ScreenSpaceCamera,
            2 => CanvasRenderMode::WorldSpace,
            _ => CanvasRenderMode::ScreenSpaceOverlay,
        }
    }
}

/// A typed `CanvasRenderer` (class 222).
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasRenderer {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_CullTransparentMesh` (default `false`).
    pub cull_transparent_mesh: bool,
    /// Fields not modelled above.
    pub rest: Residual,
}

const CANVAS_RENDERER_MODELLED: &[&str] = &["m_GameObject", "m_CullTransparentMesh"];

impl Model for CanvasRenderer {
    fn from_val(v: &Val) -> Result<CanvasRenderer> {
        Ok(CanvasRenderer {
            game_object: get_model(v, "m_GameObject")?,
            cull_transparent_mesh: opt_bool(v, "m_CullTransparentMesh")?.unwrap_or(false),
            rest: Residual::split(v, CANVAS_RENDERER_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut f = vec![("m_GameObject", self.game_object.to_val())];
        if self.rest.should_emit("m_CullTransparentMesh") {
            f.push((
                "m_CullTransparentMesh",
                Val::Bool(self.cull_transparent_mesh),
            ));
        }
        self.rest.assemble(f)
    }
}

impl Class for CanvasRenderer {
    const CLASS_ID: i32 = ids::CANVAS_RENDERER;
}

/// A typed `CanvasGroup` (class 225).
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasGroup {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Enabled` (default `true`).
    pub enabled: bool,
    /// `m_Alpha` (default `1.0`).
    pub alpha: f32,
    /// `m_Interactable` (default `true`).
    pub interactable: bool,
    /// `m_BlocksRaycasts` (default `true`).
    pub blocks_raycasts: bool,
    /// `m_IgnoreParentGroups` (default `false`).
    pub ignore_parent_groups: bool,
    /// Fields not modelled above.
    pub rest: Residual,
}

const CANVAS_GROUP_MODELLED: &[&str] = &[
    "m_GameObject",
    "m_Enabled",
    "m_Alpha",
    "m_Interactable",
    "m_BlocksRaycasts",
    "m_IgnoreParentGroups",
];

impl Model for CanvasGroup {
    fn from_val(v: &Val) -> Result<CanvasGroup> {
        Ok(CanvasGroup {
            game_object: get_model(v, "m_GameObject")?,
            enabled: opt_bool(v, "m_Enabled")?.unwrap_or(true),
            alpha: opt_f32(v, "m_Alpha")?.unwrap_or(1.0),
            interactable: opt_bool(v, "m_Interactable")?.unwrap_or(true),
            blocks_raycasts: opt_bool(v, "m_BlocksRaycasts")?.unwrap_or(true),
            ignore_parent_groups: opt_bool(v, "m_IgnoreParentGroups")?.unwrap_or(false),
            rest: Residual::split(v, CANVAS_GROUP_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut f = vec![("m_GameObject", self.game_object.to_val())];
        if self.rest.should_emit("m_Enabled") {
            f.push(("m_Enabled", Val::Bool(self.enabled)));
        }
        if self.rest.should_emit("m_Alpha") {
            f.push(("m_Alpha", Val::F32(self.alpha)));
        }
        if self.rest.should_emit("m_Interactable") {
            f.push(("m_Interactable", Val::Bool(self.interactable)));
        }
        if self.rest.should_emit("m_BlocksRaycasts") {
            f.push(("m_BlocksRaycasts", Val::Bool(self.blocks_raycasts)));
        }
        if self.rest.should_emit("m_IgnoreParentGroups") {
            f.push(("m_IgnoreParentGroups", Val::Bool(self.ignore_parent_groups)));
        }
        self.rest.assemble(f)
    }
}

impl Class for CanvasGroup {
    const CLASS_ID: i32 = ids::CANVAS_GROUP;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::obj;

    #[test]
    fn canvas_full_round_trip() {
        let v = obj(vec![
            (
                "m_GameObject",
                PPtr {
                    file_id: 0,
                    path_id: 42,
                }
                .to_val(),
            ),
            ("m_Enabled", Val::Bool(true)),
            ("m_RenderMode", i(1)),
            (
                "m_Camera",
                PPtr {
                    file_id: 0,
                    path_id: 99,
                }
                .to_val(),
            ),
            ("m_PlaneDistance", Val::F32(50.0)),
            ("m_PixelPerfect", Val::Bool(true)),
            ("m_ReceivesEvents", Val::Bool(true)),
            ("m_OverrideSorting", Val::Bool(true)),
            ("m_SortingLayerID", i(12345)),
            ("m_SortingOrder", i(5)),
            ("m_TargetDisplay", i(1)),
        ]);
        let c = Canvas::from_val(&v).expect("parse Canvas");
        assert!(c.enabled);
        assert_eq!(c.render_mode, 1);
        assert_eq!(c.camera.path_id, 99);
        assert_eq!(c.plane_distance, 50.0);
        assert!(c.pixel_perfect);
        assert!(c.override_sorting);
        assert_eq!(c.sorting_layer_id, 12345);
        assert_eq!(c.sorting_order, 5);
        assert_eq!(c.target_display, 1);
        assert!(v.identical(&c.to_val()));
    }

    #[test]
    fn canvas_optional_fields_default_and_round_trip() {
        let v = obj(vec![
            (
                "m_GameObject",
                PPtr {
                    file_id: 0,
                    path_id: 7,
                }
                .to_val(),
            ),
            ("m_Enabled", Val::Bool(false)),
            ("m_RenderMode", i(2)),
        ]);
        let c = Canvas::from_val(&v).expect("parse minimal Canvas");
        assert!(!c.enabled);
        assert_eq!(c.render_mode, 2);
        assert!(c.camera.is_null());
        assert_eq!(c.plane_distance, 100.0);
        assert!(!c.pixel_perfect);
        assert!(!c.override_sorting);
        assert_eq!(c.sorting_layer_id, 0);
        assert_eq!(c.sorting_order, 0);
        assert_eq!(c.target_display, 0);
        assert!(v.identical(&c.to_val()));
    }

    #[test]
    fn canvas_renderer_round_trip_with_and_without_cull() {
        let full = obj(vec![
            (
                "m_GameObject",
                PPtr {
                    file_id: 0,
                    path_id: 5,
                }
                .to_val(),
            ),
            ("m_CullTransparentMesh", Val::Bool(true)),
        ]);
        let cr = CanvasRenderer::from_val(&full).expect("parse CanvasRenderer");
        assert!(cr.cull_transparent_mesh);
        assert!(full.identical(&cr.to_val()));

        let minimal = obj(vec![(
            "m_GameObject",
            PPtr {
                file_id: 0,
                path_id: 6,
            }
            .to_val(),
        )]);
        let cr2 = CanvasRenderer::from_val(&minimal).expect("parse minimal CanvasRenderer");
        assert!(!cr2.cull_transparent_mesh);
        assert!(minimal.identical(&cr2.to_val()));
    }

    #[test]
    fn canvas_group_round_trip_and_defaults() {
        let full = obj(vec![
            (
                "m_GameObject",
                PPtr {
                    file_id: 0,
                    path_id: 12,
                }
                .to_val(),
            ),
            ("m_Enabled", Val::Bool(true)),
            ("m_Alpha", Val::F32(0.5)),
            ("m_Interactable", Val::Bool(false)),
            ("m_BlocksRaycasts", Val::Bool(true)),
            ("m_IgnoreParentGroups", Val::Bool(true)),
        ]);
        let cg = CanvasGroup::from_val(&full).expect("parse CanvasGroup");
        assert!(cg.enabled);
        assert_eq!(cg.alpha, 0.5);
        assert!(!cg.interactable);
        assert!(cg.blocks_raycasts);
        assert!(cg.ignore_parent_groups);
        assert!(full.identical(&cg.to_val()));

        let minimal = obj(vec![(
            "m_GameObject",
            PPtr {
                file_id: 0,
                path_id: 13,
            }
            .to_val(),
        )]);
        let cg2 = CanvasGroup::from_val(&minimal).expect("parse minimal CanvasGroup");
        assert!(cg2.enabled);
        assert_eq!(cg2.alpha, 1.0);
        assert!(cg2.interactable);
        assert!(cg2.blocks_raycasts);
        assert!(!cg2.ignore_parent_groups);
        assert!(minimal.identical(&cg2.to_val()));
    }
}
