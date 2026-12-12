//! GPU-free Unity uGUI data model, layout solver, text rasterizer, tessellator and interaction.
//!
//! This module implements Unity's uGUI stack (`Canvas`, `CanvasScaler`, `RectTransform`,
//! `CanvasGroup`, `Image`, `RawImage`, `Text` / `TextMeshProUGUI`, `Mask`, `RectMask2D`,
//! `HorizontalLayoutGroup`, `VerticalLayoutGroup`, `GridLayoutGroup`, `LayoutElement`, `Button`,
//! `Toggle`, `Slider`) purely on the CPU:
//!
//! - **Screen-space canvases** (`ScreenSpaceOverlay` and `ScreenSpaceCamera`) are laid out for the
//!   active viewport and tessellated into a [`UiDrawList`] via [`UguiScene::build_screen_ui`].
//! - **World-space canvases** (`WorldSpace`) are baked into 3D [`RenderLayer::Ui`] meshes via
//!   [`UguiScene::bake_world_canvases`].
//!
//! # UV conventions
//!
//! - Unity `Texture2D` assets decoded by `unity_asset_textures::decode` keep Unity's **bottom-up**
//!   row order (row `0` = visual bottom = `v = 0.0`, row `h - 1` = visual top = `v = 1.0`), and
//!   `unity-render-gpu` uploads them directly without flipping rows:
//!   - In 2D screen space (`UiDrawList`, `y = 0` at top, `y = height` at bottom): top vertices
//!     sample `v_max` and bottom vertices sample `v_min`.
//!   - In 3D world space (`RenderMesh`, `+Y` up): top vertices sample `v_max` and bottom vertices
//!     sample `v_min`.
//! - Our procedural [`GlyphAtlas`] stores rows **top-down** (row `0` = visual top = `v = 0.0`,
//!   row `h - 1` = visual bottom = `v = 1.0`):
//!   - In 2D screen space (`UiDrawList`): top vertices sample `v_top = y0 / h`, bottom vertices
//!     sample `v_bottom = y1 / h`.
//!   - In 3D world space (`RenderMesh`, `+Y` up): top (`+Y`) vertices sample `v_top = y0 / h` and
//!     bottom (`-Y`) vertices sample `v_bottom = y1 / h`, keeping both 2D and 3D text right-side-up.

pub mod font;
pub mod interact;
pub mod layout;
pub mod tessellate;
#[cfg(test)]
mod tests;

pub use font::{parse_rich_text, GlyphAtlas, PositionedGlyph, RichTextRun};
pub use interact::{UguiEvent, UguiInteractionState};
pub use layout::{ResolvedNode, UguiLayout};
pub use tessellate::bake_world_canvases;

use crate::math::Mat4;
use crate::model::RenderScene;
use crate::ui::{UiDrawList, UiTexture};

/// All uGUI canvases, hierarchy nodes and embedded fonts extracted from a Unity scene or built
/// programmatically.
#[derive(Debug, Clone, Default)]
pub struct UguiScene {
    pub canvases: Vec<UguiCanvas>,
    pub nodes: Vec<UguiNode>,
    pub fonts: Vec<UguiFont>,
}

impl UguiScene {
    /// Whether this uGUI scene contains no canvases.
    pub fn is_empty(&self) -> bool {
        self.canvases.is_empty()
    }

    /// Whether there is at least one enabled `ScreenSpaceOverlay` or `ScreenSpaceCamera` canvas.
    pub fn has_screen_space_canvases(&self) -> bool {
        self.canvases.iter().any(|c| {
            c.enabled
                && matches!(
                    c.render_mode,
                    CanvasRenderMode::ScreenSpaceOverlay | CanvasRenderMode::ScreenSpaceCamera
                )
        })
    }

    /// Whether there is at least one enabled `WorldSpace` canvas.
    pub fn has_world_space_canvases(&self) -> bool {
        self.canvases
            .iter()
            .any(|c| c.enabled && c.render_mode == CanvasRenderMode::WorldSpace)
    }

    /// Merge another [`UguiScene`] into this one, shifting node, font and scene-texture indices.
    pub fn append(&mut self, mut other: UguiScene, texture_offset: usize) {
        let node_offset = self.nodes.len();
        let font_offset = self.fonts.len();

        for canvas in &mut other.canvases {
            for root in &mut canvas.root_nodes {
                *root += node_offset;
            }
        }
        for node in &mut other.nodes {
            for child in &mut node.children {
                *child += node_offset;
            }
            if let Some(graphic) = &mut node.graphic {
                match graphic {
                    UguiGraphic::Image(img) => {
                        if let Some(sprite) = &mut img.sprite {
                            if let Some(tex) = &mut sprite.texture {
                                *tex += texture_offset;
                            }
                        }
                    }
                    UguiGraphic::RawImage(raw) => {
                        if let Some(tex) = &mut raw.texture {
                            *tex += texture_offset;
                        }
                    }
                    UguiGraphic::Text(txt) => {
                        if let Some(font) = &mut txt.font {
                            *font += font_offset;
                        }
                    }
                }
            }
            if let Some(sel) = &mut node.selectable {
                if let Some(target) = &mut sel.target_graphic_node {
                    *target += node_offset;
                }
            }
        }

        self.canvases.append(&mut other.canvases);
        self.nodes.append(&mut other.nodes);
        self.fonts.append(&mut other.fonts);
    }

    /// Lay out all enabled screen-space canvases for a `width × height` viewport and emit their
    /// 2D draw commands into `out`, returning the resolved [`UguiLayout`] for hit-testing.
    pub fn build_screen_ui(
        &self,
        width: u32,
        height: u32,
        state: &UguiInteractionState,
        atlas: &mut GlyphAtlas,
        atlas_texture: UiTexture,
        out: &mut UiDrawList,
    ) -> UguiLayout {
        let layout = layout::compute_screen_layout(self, width, height);
        tessellate::emit_screen_ui(self, &layout, state, atlas, atlas_texture, out);
        layout
    }

    /// Bake all enabled `WorldSpace` canvases in `scene.ugui` into 3D [`crate::RenderLayer::Ui`]
    /// meshes inside `scene.meshes` (plus a glyph atlas texture if any WorldSpace text is present).
    pub fn bake_world_canvases(scene: &mut RenderScene) {
        tessellate::bake_world_canvases(scene);
    }
}

/// How a [`UguiCanvas`] is positioned and projected (`Canvas.renderMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CanvasRenderMode {
    /// Drawn directly in screen space on top of the 3D scene (`0`).
    #[default]
    ScreenSpaceOverlay,
    /// Drawn in screen space at `plane_distance` in front of a camera (`1`).
    ScreenSpaceCamera,
    /// Placed in 3D world space using [`UguiCanvas::world_transform`] (`2`).
    WorldSpace,
}

/// Scaling mode of `CanvasScaler` (`CanvasScaler.ScaleMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UiScaleMode {
    /// Keep UI elements the same size in pixels regardless of viewport size (`0`).
    #[default]
    ConstantPixelSize,
    /// Scale UI elements relative to [`CanvasScalerConfig::reference_resolution`] (`1`).
    ScaleWithScreenSize,
    /// Keep UI elements at a constant physical size (`2`).
    ConstantPhysicalSize,
}

/// Screen matching strategy when [`UiScaleMode::ScaleWithScreenSize`] is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScreenMatchMode {
    /// Log-interpolate between matching width (`0.0`) and height (`1.0`).
    #[default]
    MatchWidthOrHeight,
    /// Expand the canvas so it is never smaller than the reference resolution.
    Expand,
    /// Shrink/crop the canvas so it is never larger than the reference resolution.
    Shrink,
}

/// Configuration of `UnityEngine.UI.CanvasScaler`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanvasScalerConfig {
    pub ui_scale_mode: UiScaleMode,
    pub scale_factor: f32,
    pub reference_resolution: [f32; 2],
    pub screen_match_mode: ScreenMatchMode,
    pub match_width_or_height: f32,
    pub reference_pixels_per_unit: f32,
}

impl Default for CanvasScalerConfig {
    fn default() -> Self {
        Self {
            ui_scale_mode: UiScaleMode::ConstantPixelSize,
            scale_factor: 1.0,
            reference_resolution: [800.0, 600.0],
            screen_match_mode: ScreenMatchMode::MatchWidthOrHeight,
            match_width_or_height: 0.0,
            reference_pixels_per_unit: 100.0,
        }
    }
}

/// One uGUI `Canvas` root.
#[derive(Debug, Clone)]
pub struct UguiCanvas {
    pub name: String,
    pub enabled: bool,
    pub render_mode: CanvasRenderMode,
    pub sorting_layer_id: i32,
    pub sorting_order: i32,
    pub plane_distance: f32,
    pub world_transform: Mat4,
    pub world_size: [f32; 2],
    pub scaler: CanvasScalerConfig,
    pub root_nodes: Vec<usize>,
}

impl Default for UguiCanvas {
    fn default() -> Self {
        Self {
            name: String::new(),
            enabled: true,
            render_mode: CanvasRenderMode::ScreenSpaceOverlay,
            sorting_layer_id: 0,
            sorting_order: 0,
            plane_distance: 100.0,
            world_transform: Mat4::identity(),
            world_size: [100.0, 100.0],
            scaler: CanvasScalerConfig::default(),
            root_nodes: Vec::new(),
        }
    }
}

/// Layout parameters of a Unity `RectTransform`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectTransformData {
    pub anchor_min: [f32; 2],
    pub anchor_max: [f32; 2],
    pub anchored_position: [f32; 2],
    pub size_delta: [f32; 2],
    pub pivot: [f32; 2],
    pub local_position: [f32; 3],
    pub local_rotation: [f32; 4],
    pub local_scale: [f32; 3],
}

impl Default for RectTransformData {
    fn default() -> Self {
        Self {
            anchor_min: [0.5, 0.5],
            anchor_max: [0.5, 0.5],
            anchored_position: [0.0, 0.0],
            size_delta: [0.0, 0.0],
            pivot: [0.5, 0.5],
            local_position: [0.0, 0.0, 0.0],
            local_rotation: [0.0, 0.0, 0.0, 1.0],
            local_scale: [1.0, 1.0, 1.0],
        }
    }
}

/// Inherited visibility and interaction overrides from Unity `CanvasGroup`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanvasGroupData {
    pub alpha: f32,
    pub interactable: bool,
    pub blocks_raycasts: bool,
    pub ignore_parent_groups: bool,
}

impl Default for CanvasGroupData {
    fn default() -> Self {
        Self {
            alpha: 1.0,
            interactable: true,
            blocks_raycasts: true,
            ignore_parent_groups: false,
        }
    }
}

/// Resolved sprite metadata referenced by [`UguiImage`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UguiSprite {
    /// Index into [`RenderScene::textures`], or `None` for solid white.
    pub texture: Option<usize>,
    /// Unity bottom-left UV minimum `[u_min, v_min]` (`v_min` = visual bottom).
    pub uv_min: [f32; 2],
    /// Unity bottom-left UV maximum `[u_max, v_max]` (`v_max` = visual top).
    pub uv_max: [f32; 2],
    /// 9-slice border `[left, bottom, right, top]` in sprite pixels.
    pub border: [f32; 4],
    /// Sprite pixel dimensions `[width, height]`.
    pub rect_size: [f32; 2],
    /// Sprite `pixelsToUnits` (default `100.0`).
    pub pixels_per_unit: f32,
}

impl Default for UguiSprite {
    fn default() -> Self {
        Self {
            texture: None,
            uv_min: [0.0, 0.0],
            uv_max: [1.0, 1.0],
            border: [0.0; 4],
            rect_size: [0.0; 2],
            pixels_per_unit: 100.0,
        }
    }
}

/// Rendering mode of [`UguiImage`] (`Image.Type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UguiImageType {
    #[default]
    Simple,
    Sliced,
    Tiled,
    Filled,
}

/// Fill direction/pattern of [`UguiImageType::Filled`] (`Image.FillMethod`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UguiFillMethod {
    #[default]
    Horizontal,
    Vertical,
    Radial90,
    Radial180,
    Radial360,
}

/// `UnityEngine.UI.Image` component data.
#[derive(Debug, Clone, PartialEq)]
pub struct UguiImage {
    pub color: [f32; 4],
    pub sprite: Option<UguiSprite>,
    pub image_type: UguiImageType,
    pub preserve_aspect: bool,
    pub fill_center: bool,
    pub fill_method: UguiFillMethod,
    pub fill_amount: f32,
    pub fill_clockwise: bool,
    pub fill_origin: i32,
    pub pixels_per_unit_multiplier: f32,
    pub raycast_target: bool,
}

impl Default for UguiImage {
    fn default() -> Self {
        Self {
            color: [1.0, 1.0, 1.0, 1.0],
            sprite: None,
            image_type: UguiImageType::Simple,
            preserve_aspect: false,
            fill_center: true,
            fill_method: UguiFillMethod::Horizontal,
            fill_amount: 1.0,
            fill_clockwise: true,
            fill_origin: 0,
            pixels_per_unit_multiplier: 1.0,
            raycast_target: true,
        }
    }
}

/// `UnityEngine.UI.RawImage` component data.
#[derive(Debug, Clone, PartialEq)]
pub struct UguiRawImage {
    pub color: [f32; 4],
    pub texture: Option<usize>,
    /// Unity bottom-left UV rect `[x, y, width, height]`.
    pub uv_rect: [f32; 4],
    pub raycast_target: bool,
}

impl Default for UguiRawImage {
    fn default() -> Self {
        Self {
            color: [1.0, 1.0, 1.0, 1.0],
            texture: None,
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            raycast_target: true,
        }
    }
}

/// Nine-point alignment shared by `Text`, `TextMeshProUGUI` and layout groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UguiTextAlignment {
    #[default]
    UpperLeft,
    UpperCenter,
    UpperRight,
    MiddleLeft,
    MiddleCenter,
    MiddleRight,
    LowerLeft,
    LowerCenter,
    LowerRight,
}

impl UguiTextAlignment {
    /// Horizontal anchor: `0` = left, `1` = center, `2` = right.
    #[inline]
    pub const fn horizontal(self) -> u8 {
        match self {
            Self::UpperLeft | Self::MiddleLeft | Self::LowerLeft => 0,
            Self::UpperCenter | Self::MiddleCenter | Self::LowerCenter => 1,
            Self::UpperRight | Self::MiddleRight | Self::LowerRight => 2,
        }
    }

    /// Vertical anchor: `0` = upper, `1` = middle, `2` = lower.
    #[inline]
    pub const fn vertical(self) -> u8 {
        match self {
            Self::UpperLeft | Self::UpperCenter | Self::UpperRight => 0,
            Self::MiddleLeft | Self::MiddleCenter | Self::MiddleRight => 1,
            Self::LowerLeft | Self::LowerCenter | Self::LowerRight => 2,
        }
    }
}

/// `UnityEngine.UI.Text` / `TMPro.TextMeshProUGUI` component data.
#[derive(Debug, Clone, PartialEq)]
pub struct UguiText {
    pub text: String,
    pub color: [f32; 4],
    pub font: Option<usize>,
    pub font_size: f32,
    pub alignment: UguiTextAlignment,
    pub line_spacing: f32,
    pub rich_text: bool,
    pub wrap: bool,
    pub overflow_truncate: bool,
    pub raycast_target: bool,
}

impl Default for UguiText {
    fn default() -> Self {
        Self {
            text: String::new(),
            color: [1.0, 1.0, 1.0, 1.0],
            font: None,
            font_size: 14.0,
            alignment: UguiTextAlignment::UpperLeft,
            line_spacing: 1.0,
            rich_text: true,
            wrap: true,
            overflow_truncate: true,
            raycast_target: true,
        }
    }
}

/// The single drawable graphic attached to a [`UguiNode`].
#[derive(Debug, Clone, PartialEq)]
pub enum UguiGraphic {
    Image(UguiImage),
    RawImage(UguiRawImage),
    Text(UguiText),
}

impl UguiGraphic {
    /// Whether this graphic participates in pointer raycasting.
    pub fn raycast_target(&self) -> bool {
        match self {
            Self::Image(i) => i.raycast_target,
            Self::RawImage(r) => r.raycast_target,
            Self::Text(t) => t.raycast_target,
        }
    }
}

/// Clipping mask attached to a [`UguiNode`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UguiMask {
    /// `RectMask2D` with `[left, bottom, right, top]` padding in canvas units.
    RectMask2D { padding: [f32; 4] },
    /// `Mask` clipping children to this node's rect; hides this node's own graphic when
    /// `show_mask_graphic` is `false`.
    Mask { show_mask_graphic: bool },
}

/// Shared configuration of `HorizontalLayoutGroup` and `VerticalLayoutGroup`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UguiLinearLayout {
    /// Padding `[left, right, top, bottom]` in canvas units.
    pub padding: [f32; 4],
    pub child_alignment: UguiTextAlignment,
    pub spacing: f32,
    pub child_force_expand_width: bool,
    pub child_force_expand_height: bool,
    pub child_control_width: bool,
    pub child_control_height: bool,
    pub reverse_arrangement: bool,
}

impl Default for UguiLinearLayout {
    fn default() -> Self {
        Self {
            padding: [0.0; 4],
            child_alignment: UguiTextAlignment::UpperLeft,
            spacing: 0.0,
            child_force_expand_width: true,
            child_force_expand_height: true,
            child_control_width: false,
            child_control_height: false,
            reverse_arrangement: false,
        }
    }
}

/// Configuration of `GridLayoutGroup`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UguiGridLayout {
    /// Padding `[left, right, top, bottom]` in canvas units.
    pub padding: [f32; 4],
    pub child_alignment: UguiTextAlignment,
    pub cell_size: [f32; 2],
    pub spacing: [f32; 2],
    /// `0` = UpperLeft, `1` = UpperRight, `2` = LowerLeft, `3` = LowerRight.
    pub start_corner: i32,
    /// `0` = Horizontal, `1` = Vertical.
    pub start_axis: i32,
    /// `0` = Flexible, `1` = FixedColumnCount, `2` = FixedRowCount.
    pub constraint: i32,
    pub constraint_count: i32,
}

impl Default for UguiGridLayout {
    fn default() -> Self {
        Self {
            padding: [0.0; 4],
            child_alignment: UguiTextAlignment::UpperLeft,
            cell_size: [100.0, 100.0],
            spacing: [0.0, 0.0],
            start_corner: 0,
            start_axis: 0,
            constraint: 0,
            constraint_count: 2,
        }
    }
}

/// Automatic child-positioning layout group on a [`UguiNode`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UguiLayoutGroup {
    Horizontal(UguiLinearLayout),
    Vertical(UguiLinearLayout),
    Grid(UguiGridLayout),
}

/// Per-child layout size hints from `UnityEngine.UI.LayoutElement`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UguiLayoutElement {
    pub ignore_layout: bool,
    pub min_width: f32,
    pub min_height: f32,
    pub preferred_width: f32,
    pub preferred_height: f32,
    pub flexible_width: f32,
    pub flexible_height: f32,
}

impl Default for UguiLayoutElement {
    fn default() -> Self {
        Self {
            ignore_layout: false,
            min_width: -1.0,
            min_height: -1.0,
            preferred_width: -1.0,
            preferred_height: -1.0,
            flexible_width: -1.0,
            flexible_height: -1.0,
        }
    }
}

/// Interactive widget category (`Button`, `Toggle`, `Slider` or generic `Selectable`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UguiSelectableKind {
    #[default]
    Button,
    Toggle,
    Slider,
    Selectable,
}

/// Interactive `UnityEngine.UI.Selectable` state and color-tint block.
#[derive(Debug, Clone, PartialEq)]
pub struct UguiSelectable {
    pub kind: UguiSelectableKind,
    pub interactable: bool,
    pub normal_color: [f32; 4],
    pub highlighted_color: [f32; 4],
    pub pressed_color: [f32; 4],
    pub selected_color: [f32; 4],
    pub disabled_color: [f32; 4],
    pub color_multiplier: f32,
    pub target_graphic_node: Option<usize>,
    pub is_on: bool,
    pub slider_value: f32,
    pub slider_min: f32,
    pub slider_max: f32,
}

impl Default for UguiSelectable {
    fn default() -> Self {
        Self {
            kind: UguiSelectableKind::Button,
            interactable: true,
            normal_color: [1.0, 1.0, 1.0, 1.0],
            highlighted_color: [245.0 / 255.0, 245.0 / 255.0, 245.0 / 255.0, 1.0],
            pressed_color: [200.0 / 255.0, 200.0 / 255.0, 200.0 / 255.0, 1.0],
            selected_color: [245.0 / 255.0, 245.0 / 255.0, 245.0 / 255.0, 1.0],
            disabled_color: [200.0 / 255.0, 200.0 / 255.0, 200.0 / 255.0, 128.0 / 255.0],
            color_multiplier: 1.0,
            target_graphic_node: None,
            is_on: false,
            slider_value: 0.0,
            slider_min: 0.0,
            slider_max: 1.0,
        }
    }
}

/// Embedded TrueType/OpenType font bytes extracted from a Unity `Font` asset.
#[derive(Debug, Clone)]
pub struct UguiFont {
    pub name: String,
    pub data: Vec<u8>,
}

/// One node in a uGUI `RectTransform` hierarchy.
#[derive(Debug, Clone)]
pub struct UguiNode {
    pub id: u64,
    pub name: String,
    pub active: bool,
    pub rect: RectTransformData,
    pub children: Vec<usize>,
    pub canvas_group: Option<CanvasGroupData>,
    pub graphic: Option<UguiGraphic>,
    pub mask: Option<UguiMask>,
    pub layout_group: Option<UguiLayoutGroup>,
    pub layout_element: Option<UguiLayoutElement>,
    pub selectable: Option<UguiSelectable>,
}

impl Default for UguiNode {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            active: true,
            rect: RectTransformData::default(),
            children: Vec::new(),
            canvas_group: None,
            graphic: None,
            mask: None,
            layout_group: None,
            layout_element: None,
            selectable: None,
        }
    }
}
