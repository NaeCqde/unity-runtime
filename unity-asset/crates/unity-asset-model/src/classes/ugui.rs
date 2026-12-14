//! Typed readers for standard `UnityEngine.UI` and `TMPro` `MonoBehaviour` components.
//!
//! These are C# components stored as `MonoBehaviour` (class 114) rather than native engine
//! classes, so they are parsed from a [`MonoBehaviour`] plus its optional [`MonoScript`].
//! When the `MonoScript` is absent (for example an external reference not present in the
//! bundle), [`parse_ugui_component`] falls back to recognizing components by their distinctive
//! serialized field names.

use super::mono_behaviour::MonoBehaviour;
use super::mono_script::MonoScript;
use crate::fields::Model;
use crate::math::{Vec2, Vec4};
use crate::types::{Color, PPtr, Rect};
use unity_asset_io::Val;

/// A recognized standard Unity uGUI / TextMeshPro component parsed from a [`MonoBehaviour`].
#[derive(Clone, Debug, PartialEq)]
pub enum UguiComponent {
    /// `UnityEngine.UI.CanvasScaler`.
    CanvasScaler(CanvasScaler),
    /// `UnityEngine.UI.Image`.
    Image(UiImage),
    /// `UnityEngine.UI.RawImage`.
    RawImage(UiRawImage),
    /// `UnityEngine.UI.Text` or `TMPro.TextMeshProUGUI`.
    Text(UiText),
    /// `UnityEngine.UI.Mask`.
    Mask(UiMask),
    /// `UnityEngine.UI.RectMask2D`.
    RectMask2D(UiRectMask2D),
    /// `UnityEngine.UI.HorizontalLayoutGroup`.
    HorizontalLayoutGroup(UiLinearLayoutGroup),
    /// `UnityEngine.UI.VerticalLayoutGroup`.
    VerticalLayoutGroup(UiLinearLayoutGroup),
    /// `UnityEngine.UI.GridLayoutGroup`.
    GridLayoutGroup(UiGridLayoutGroup),
    /// `UnityEngine.UI.LayoutElement`.
    LayoutElement(UiLayoutElement),
    /// `UnityEngine.UI.Button`, `Toggle`, `Slider` or `Selectable`.
    Selectable(UiSelectable),
}

/// Scaling mode of `CanvasScaler` (`CanvasScaler.ScaleMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum UiScaleMode {
    /// `0`: keep UI elements the same size in pixels regardless of screen size.
    #[default]
    ConstantPixelSize,
    /// `1`: scale UI elements with screen size relative to `reference_resolution`.
    ScaleWithScreenSize,
    /// `2`: keep UI elements the same physical size regardless of screen size/DPI.
    ConstantPhysicalSize,
}

/// Screen matching mode of `CanvasScaler` (`CanvasScaler.ScreenMatchMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ScreenMatchMode {
    /// `0`: blend between matching width (`0.0`) and height (`1.0`).
    #[default]
    MatchWidthOrHeight,
    /// `1`: expand the canvas area so it is never smaller than the reference.
    Expand,
    /// `2`: crop/shrink the canvas area so it is never larger than the reference.
    Shrink,
}

/// Parsed fields of `UnityEngine.UI.CanvasScaler`.
#[derive(Clone, Debug, PartialEq)]
pub struct CanvasScaler {
    /// `m_UiScaleMode`.
    pub ui_scale_mode: UiScaleMode,
    /// `m_ScaleFactor` (default `1.0`).
    pub scale_factor: f32,
    /// `m_ReferenceResolution` (default `(800, 600)`).
    pub reference_resolution: Vec2,
    /// `m_ScreenMatchMode`.
    pub screen_match_mode: ScreenMatchMode,
    /// `m_MatchWidthOrHeight` (default `0.0`).
    pub match_width_or_height: f32,
    /// `m_ReferencePixelsPerUnit` (default `100.0`).
    pub reference_pixels_per_unit: f32,
}

/// Rendering mode of `UnityEngine.UI.Image` (`Image.Type`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ImageType {
    /// `0`: stretch the whole sprite across the rect.
    #[default]
    Simple,
    /// `1`: 9-slice using `Sprite::border`.
    Sliced,
    /// `2`: tile the sprite across the rect.
    Tiled,
    /// `3`: fill a portion of the sprite according to `fill_method` and `fill_amount`.
    Filled,
}

/// Fill mode of a `Filled` `UnityEngine.UI.Image` (`Image.FillMethod`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FillMethod {
    /// `0`: horizontal fill.
    #[default]
    Horizontal,
    /// `1`: vertical fill.
    Vertical,
    /// `2`: 90-degree radial fill.
    Radial90,
    /// `3`: 180-degree radial fill.
    Radial180,
    /// `4`: 360-degree radial fill.
    Radial360,
}

/// Parsed fields of `UnityEngine.UI.Image`.
#[derive(Clone, Debug, PartialEq)]
pub struct UiImage {
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_Color`.
    pub color: Color,
    /// `m_Material`.
    pub material: PPtr,
    /// `m_RaycastTarget`.
    pub raycast_target: bool,
    /// `m_Sprite`.
    pub sprite: PPtr,
    /// `m_Type`.
    pub image_type: ImageType,
    /// `m_PreserveAspect`.
    pub preserve_aspect: bool,
    /// `m_FillCenter`.
    pub fill_center: bool,
    /// `m_FillMethod`.
    pub fill_method: FillMethod,
    /// `m_FillAmount`.
    pub fill_amount: f32,
    /// `m_FillClockwise`.
    pub fill_clockwise: bool,
    /// `m_FillOrigin`.
    pub fill_origin: i32,
    /// `m_PixelsPerUnitMultiplier`.
    pub pixels_per_unit_multiplier: f32,
}

/// Parsed fields of `UnityEngine.UI.RawImage`.
#[derive(Clone, Debug, PartialEq)]
pub struct UiRawImage {
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_Color`.
    pub color: Color,
    /// `m_Material`.
    pub material: PPtr,
    /// `m_RaycastTarget`.
    pub raycast_target: bool,
    /// `m_Texture`.
    pub texture: PPtr,
    /// `m_UVRect`.
    pub uv_rect: Rect,
}

/// Nine-point alignment shared by Unity `TextAnchor`, layout groups and TMP text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextAlignment {
    /// Upper-left (`0`).
    #[default]
    UpperLeft,
    /// Upper-center (`1`).
    UpperCenter,
    /// Upper-right (`2`).
    UpperRight,
    /// Middle-left (`3`).
    MiddleLeft,
    /// Middle-center (`4`).
    MiddleCenter,
    /// Middle-right (`5`).
    MiddleRight,
    /// Lower-left (`6`).
    LowerLeft,
    /// Lower-center (`7`).
    LowerCenter,
    /// Lower-right (`8`).
    LowerRight,
}

/// Horizontal overflow behaviour (`HorizontalWrapMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HorizontalOverflow {
    /// Wrap text onto subsequent lines (`0`).
    Wrap,
    /// Allow text to extend past the horizontal bounds (`1`).
    Overflow,
}

/// Vertical overflow behaviour (`VerticalWrapMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerticalOverflow {
    /// Clip or truncate text that exceeds the vertical bounds (`0`).
    Truncate,
    /// Allow text to extend past the vertical bounds (`1`).
    Overflow,
}

impl TextAlignment {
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

/// Parsed fields of `UnityEngine.UI.Text` or `TMPro.TextMeshProUGUI`.
#[derive(Clone, Debug, PartialEq)]
pub struct UiText {
    /// `m_Enabled`.
    pub enabled: bool,
    /// Text string (`m_Text` for legacy UI Text, `m_text` for TMP).
    pub text: String,
    /// Text colour (`m_Color` for legacy UI Text, `m_fontColor` / `m_fontColor32` for TMP).
    pub color: Color,
    /// `m_RaycastTarget`.
    pub raycast_target: bool,
    /// Font asset reference (`m_FontData.m_Font` for legacy, `m_fontAsset` for TMP).
    pub font: PPtr,
    /// Font size in points (`m_FontData.m_FontSize` or `m_fontSize`).
    pub font_size: f32,
    /// Font style flags (`m_FontData.m_FontStyle` or `m_fontStyle`).
    pub font_style: i32,
    /// Text alignment mapped onto Unity's 9-point anchor grid.
    pub alignment: TextAlignment,
    /// Line spacing (`m_FontData.m_LineSpacing` or `m_lineSpacing`).
    pub line_spacing: f32,
    /// Whether rich-text tags are parsed (`m_FontData.m_RichText` or `m_isRichText`).
    pub rich_text: bool,
    /// Horizontal wrapping/overflow mode.
    pub horizontal_overflow: HorizontalOverflow,
    /// Vertical truncation/overflow mode.
    pub vertical_overflow: VerticalOverflow,
    /// `true` when parsed from TextMeshPro (`TMPro.TextMeshProUGUI` / `TextMeshPro`).
    pub is_tmp: bool,
}

/// Parsed fields of `UnityEngine.UI.Mask`.
#[derive(Clone, Debug, PartialEq)]
pub struct UiMask {
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_ShowMaskGraphic` (default `true`).
    pub show_mask_graphic: bool,
}

/// Parsed fields of `UnityEngine.UI.RectMask2D`.
#[derive(Clone, Debug, PartialEq)]
pub struct UiRectMask2D {
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_Padding`: `[left, bottom, right, top]` in local units (default `Vec4::ZERO`).
    pub padding: Vec4,
}

/// Parsed fields of `UnityEngine.UI.HorizontalLayoutGroup` or `VerticalLayoutGroup`.
#[derive(Clone, Debug, PartialEq)]
pub struct UiLinearLayoutGroup {
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_Padding` as `[left, right, top, bottom]`.
    pub padding: [i32; 4],
    /// `m_ChildAlignment`.
    pub child_alignment: TextAlignment,
    /// `m_Spacing`.
    pub spacing: f32,
    /// `m_ChildForceExpandWidth`.
    pub child_force_expand_width: bool,
    /// `m_ChildForceExpandHeight`.
    pub child_force_expand_height: bool,
    /// `m_ChildControlWidth`.
    pub child_control_width: bool,
    /// `m_ChildControlHeight`.
    pub child_control_height: bool,
    /// `m_ChildScaleWidth`.
    pub child_scale_width: bool,
    /// `m_ChildScaleHeight`.
    pub child_scale_height: bool,
    /// `m_ReverseArrangement`.
    pub reverse_arrangement: bool,
}

/// Parsed fields of `UnityEngine.UI.GridLayoutGroup`.
#[derive(Clone, Debug, PartialEq)]
pub struct UiGridLayoutGroup {
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_Padding` as `[left, right, top, bottom]`.
    pub padding: [i32; 4],
    /// `m_ChildAlignment`.
    pub child_alignment: TextAlignment,
    /// `m_CellSize`.
    pub cell_size: Vec2,
    /// `m_Spacing`.
    pub spacing: Vec2,
    /// `m_StartCorner` (0 = UpperLeft, 1 = UpperRight, 2 = LowerLeft, 3 = LowerRight).
    pub start_corner: i32,
    /// `m_StartAxis` (0 = Horizontal, 1 = Vertical).
    pub start_axis: i32,
    /// `m_Constraint` (0 = Flexible, 1 = FixedColumnCount, 2 = FixedRowCount).
    pub constraint: i32,
    /// `m_ConstraintCount`.
    pub constraint_count: i32,
}

/// Parsed fields of `UnityEngine.UI.LayoutElement`.
#[derive(Clone, Debug, PartialEq)]
pub struct UiLayoutElement {
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_IgnoreLayout`.
    pub ignore_layout: bool,
    /// `m_MinWidth` (`-1.0` when unset).
    pub min_width: f32,
    /// `m_MinHeight` (`-1.0` when unset).
    pub min_height: f32,
    /// `m_PreferredWidth` (`-1.0` when unset).
    pub preferred_width: f32,
    /// `m_PreferredHeight` (`-1.0` when unset).
    pub preferred_height: f32,
    /// `m_FlexibleWidth` (`-1.0` when unset).
    pub flexible_width: f32,
    /// `m_FlexibleHeight` (`-1.0` when unset).
    pub flexible_height: f32,
}

/// Specific `UnityEngine.UI.Selectable` subclass represented by [`UiSelectable`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SelectableKind {
    /// `UnityEngine.UI.Button`.
    #[default]
    Button,
    /// `UnityEngine.UI.Toggle`.
    Toggle,
    /// `UnityEngine.UI.Slider`.
    Slider,
    /// Base `UnityEngine.UI.Selectable` (or unrecognized `Selectable` subclass).
    Selectable,
}

/// Parsed fields of `UnityEngine.UI.Button`, `Toggle`, `Slider` and `Selectable`.
#[derive(Clone, Debug, PartialEq)]
pub struct UiSelectable {
    /// `m_Enabled`.
    pub enabled: bool,
    /// Concrete selectable kind.
    pub kind: SelectableKind,
    /// `m_Interactable`.
    pub interactable: bool,
    /// `m_Transition` (0 = None, 1 = ColorTint, 2 = SpriteSwap, 3 = Animation).
    pub transition: i32,
    /// `m_Colors.m_NormalColor`.
    pub normal_color: Color,
    /// `m_Colors.m_HighlightedColor`.
    pub highlighted_color: Color,
    /// `m_Colors.m_PressedColor`.
    pub pressed_color: Color,
    /// `m_Colors.m_SelectedColor` (falls back to `highlighted_color` on older Unity versions).
    pub selected_color: Color,
    /// `m_Colors.m_DisabledColor`.
    pub disabled_color: Color,
    /// `m_Colors.m_ColorMultiplier`.
    pub color_multiplier: f32,
    /// `m_TargetGraphic`.
    pub target_graphic: PPtr,
    /// `m_IsOn` (populated for [`SelectableKind::Toggle`]).
    pub is_on: Option<bool>,
    /// `(value, min, max)` from `m_Value`, `m_MinValue`, `m_MaxValue` (populated for [`SelectableKind::Slider`]).
    pub slider_value: Option<(f32, f32, f32)>,
}

/// Parse a standard Unity uGUI / TextMeshPro component from `mb`.
///
/// When `script` is provided with a non-empty class name, dispatch uses `(namespace, class_name)`
/// strictly so unrelated user scripts are never misidentified. When `script` is `None` (or has an
/// empty `class_name`), component type is inferred from distinctive Unity serialized field names.
/// Note that `HorizontalLayoutGroup` and `VerticalLayoutGroup` share identical serialized fields
/// in Unity, so fallback detection without a `MonoScript` classifies them as
/// [`UguiComponent::VerticalLayoutGroup`].
pub fn parse_ugui_component(
    mb: &MonoBehaviour,
    script: Option<&MonoScript>,
) -> Option<UguiComponent> {
    if let Some(s) = script.filter(|s| !s.class_name.is_empty()) {
        return parse_by_script(mb, s);
    }
    parse_by_fields(mb)
}

fn parse_by_script(mb: &MonoBehaviour, script: &MonoScript) -> Option<UguiComponent> {
    let ns = script.namespace.as_str();
    let is_ui_ns = ns.is_empty() || ns == "UnityEngine.UI";
    let is_tmp_ns = ns.is_empty() || ns == "TMPro";

    match script.class_name.as_str() {
        "CanvasScaler" if is_ui_ns => Some(UguiComponent::CanvasScaler(parse_canvas_scaler(mb))),
        "Image" if is_ui_ns => Some(UguiComponent::Image(parse_image(mb))),
        "RawImage" if is_ui_ns => Some(UguiComponent::RawImage(parse_raw_image(mb))),
        "Text" if is_ui_ns => Some(UguiComponent::Text(parse_legacy_text(mb))),
        "TextMeshProUGUI" | "TextMeshPro" if is_tmp_ns => {
            Some(UguiComponent::Text(parse_tmp_text(mb)))
        }
        "Mask" if is_ui_ns => Some(UguiComponent::Mask(parse_mask(mb))),
        "RectMask2D" if is_ui_ns => Some(UguiComponent::RectMask2D(parse_rect_mask_2d(mb))),
        "HorizontalLayoutGroup" if is_ui_ns => Some(UguiComponent::HorizontalLayoutGroup(
            parse_linear_layout_group(mb),
        )),
        "VerticalLayoutGroup" if is_ui_ns => Some(UguiComponent::VerticalLayoutGroup(
            parse_linear_layout_group(mb),
        )),
        "GridLayoutGroup" if is_ui_ns => {
            Some(UguiComponent::GridLayoutGroup(parse_grid_layout_group(mb)))
        }
        "LayoutElement" if is_ui_ns => Some(UguiComponent::LayoutElement(parse_layout_element(mb))),
        "Button" if is_ui_ns => Some(UguiComponent::Selectable(parse_selectable(
            mb,
            SelectableKind::Button,
        ))),
        "Toggle" if is_ui_ns => Some(UguiComponent::Selectable(parse_selectable(
            mb,
            SelectableKind::Toggle,
        ))),
        "Slider" if is_ui_ns => Some(UguiComponent::Selectable(parse_selectable(
            mb,
            SelectableKind::Slider,
        ))),
        "Selectable" if is_ui_ns => Some(UguiComponent::Selectable(parse_selectable(
            mb,
            SelectableKind::Selectable,
        ))),
        _ => None,
    }
}

fn parse_by_fields(mb: &MonoBehaviour) -> Option<UguiComponent> {
    if mb.field("m_UiScaleMode").is_some() {
        return Some(UguiComponent::CanvasScaler(parse_canvas_scaler(mb)));
    }
    if mb.field("m_CellSize").is_some() {
        return Some(UguiComponent::GridLayoutGroup(parse_grid_layout_group(mb)));
    }
    if mb.field("m_ChildForceExpandWidth").is_some() {
        return Some(UguiComponent::VerticalLayoutGroup(
            parse_linear_layout_group(mb),
        ));
    }
    if mb.field("m_IgnoreLayout").is_some()
        && (mb.field("m_MinWidth").is_some()
            || mb.field("m_PreferredWidth").is_some()
            || mb.field("m_FlexibleWidth").is_some())
    {
        return Some(UguiComponent::LayoutElement(parse_layout_element(mb)));
    }
    if mb.field("m_ShowMaskGraphic").is_some() {
        return Some(UguiComponent::Mask(parse_mask(mb)));
    }
    if mb.field("m_Softness").is_some()
        || mb
            .field("m_Padding")
            .is_some_and(|v| Vec4::from_val(v).is_ok())
    {
        return Some(UguiComponent::RectMask2D(parse_rect_mask_2d(mb)));
    }
    if mb.field("m_Sprite").is_some()
        && (mb.field("m_Type").is_some()
            || mb.field("m_FillMethod").is_some()
            || mb.field("m_FillAmount").is_some()
            || mb.field("m_PreserveAspect").is_some())
    {
        return Some(UguiComponent::Image(parse_image(mb)));
    }
    if mb.field("m_Texture").is_some() && mb.field("m_UVRect").is_some() {
        return Some(UguiComponent::RawImage(parse_raw_image(mb)));
    }
    if mb.field("m_text").is_some()
        && (mb.field("m_fontSize").is_some()
            || mb.field("m_fontAsset").is_some()
            || mb.field("m_fontColor").is_some()
            || mb.field("m_fontColor32").is_some()
            || mb.field("m_textAlignment").is_some()
            || mb.field("m_HorizontalAlignment").is_some())
    {
        return Some(UguiComponent::Text(parse_tmp_text(mb)));
    }
    if mb.field("m_FontData").is_some() {
        return Some(UguiComponent::Text(parse_legacy_text(mb)));
    }
    if mb.field("m_Interactable").is_some()
        && (mb.field("m_Colors").is_some() || mb.field("m_Transition").is_some())
    {
        let kind = if mb.field("m_OnClick").is_some() {
            SelectableKind::Button
        } else if mb.field("m_IsOn").is_some() {
            SelectableKind::Toggle
        } else if mb.field("m_MinValue").is_some()
            || mb.field("m_MaxValue").is_some()
            || mb.field("m_FillRect").is_some()
        {
            SelectableKind::Slider
        } else {
            SelectableKind::Selectable
        };
        return Some(UguiComponent::Selectable(parse_selectable(mb, kind)));
    }
    None
}

const WHITE: Color = Color {
    r: 1.0,
    g: 1.0,
    b: 1.0,
    a: 1.0,
};

fn read_f32(mb: &MonoBehaviour, name: &str, default: f32) -> f32 {
    mb.field(name).and_then(Val::as_f32).unwrap_or(default)
}

fn read_i32(mb: &MonoBehaviour, name: &str, default: i32) -> i32 {
    mb.field(name)
        .and_then(Val::as_i64)
        .map(|n| n as i32)
        .unwrap_or(default)
}

fn read_bool(mb: &MonoBehaviour, name: &str, default: bool) -> bool {
    mb.field(name).and_then(Val::as_bool).unwrap_or(default)
}

fn read_pptr(mb: &MonoBehaviour, name: &str) -> PPtr {
    mb.field(name)
        .and_then(|v| PPtr::from_val(v).ok())
        .unwrap_or_default()
}

fn read_vec2(mb: &MonoBehaviour, name: &str, default: Vec2) -> Vec2 {
    mb.field(name)
        .and_then(|v| Vec2::from_val(v).ok())
        .unwrap_or(default)
}

fn read_color_val(v: &Val) -> Option<Color> {
    if let Ok(c) = Color::from_val(v) {
        return Some(c);
    }
    let rgba = v.get("rgba").and_then(Val::as_u32)?;
    Some(Color {
        r: f32::from((rgba & 0xff) as u8) / 255.0,
        g: f32::from(((rgba >> 8) & 0xff) as u8) / 255.0,
        b: f32::from(((rgba >> 16) & 0xff) as u8) / 255.0,
        a: f32::from(((rgba >> 24) & 0xff) as u8) / 255.0,
    })
}

fn read_color(mb: &MonoBehaviour, name: &str, default: Color) -> Color {
    mb.field(name).and_then(read_color_val).unwrap_or(default)
}

fn read_padding(mb: &MonoBehaviour) -> [i32; 4] {
    let Some(p) = mb.field("m_Padding") else {
        return [0, 0, 0, 0];
    };
    let get = |k: &str| {
        p.get(k)
            .and_then(Val::as_i64)
            .map(|n| n as i32)
            .unwrap_or(0)
    };
    [get("m_Left"), get("m_Right"), get("m_Top"), get("m_Bottom")]
}

fn text_alignment_from_anchor(v: i32) -> TextAlignment {
    match v {
        1 => TextAlignment::UpperCenter,
        2 => TextAlignment::UpperRight,
        3 => TextAlignment::MiddleLeft,
        4 => TextAlignment::MiddleCenter,
        5 => TextAlignment::MiddleRight,
        6 => TextAlignment::LowerLeft,
        7 => TextAlignment::LowerCenter,
        8 => TextAlignment::LowerRight,
        _ => TextAlignment::UpperLeft,
    }
}

fn text_alignment_from_tmp(horiz: i32, vert: i32) -> TextAlignment {
    // HorizontalAlignmentOptions: Left=1, Center=2, Right=4, Justified=8, Flush=16, Geometry=32
    let h = if (horiz & 0x04) != 0 {
        2 // Right
    } else if (horiz & (0x02 | 0x20)) != 0 {
        1 // Center
    } else {
        0 // Left
    };
    // VerticalAlignmentOptions: Top=256, Middle=512, Bottom=1024, Baseline=2048, Midline=4096, Capline=8192
    let v = if (vert & (0x0400 | 0x0800)) != 0 {
        2 // Lower
    } else if (vert & (0x0200 | 0x1000)) != 0 {
        1 // Middle
    } else {
        0 // Upper
    };
    text_alignment_from_anchor(v * 3 + h)
}

fn parse_canvas_scaler(mb: &MonoBehaviour) -> CanvasScaler {
    let ui_scale_mode = match read_i32(mb, "m_UiScaleMode", 0) {
        1 => UiScaleMode::ScaleWithScreenSize,
        2 => UiScaleMode::ConstantPhysicalSize,
        _ => UiScaleMode::ConstantPixelSize,
    };
    let screen_match_mode = match read_i32(mb, "m_ScreenMatchMode", 0) {
        1 => ScreenMatchMode::Expand,
        2 => ScreenMatchMode::Shrink,
        _ => ScreenMatchMode::MatchWidthOrHeight,
    };
    CanvasScaler {
        ui_scale_mode,
        scale_factor: read_f32(mb, "m_ScaleFactor", 1.0),
        reference_resolution: read_vec2(mb, "m_ReferenceResolution", Vec2::new(800.0, 600.0)),
        screen_match_mode,
        match_width_or_height: read_f32(mb, "m_MatchWidthOrHeight", 0.0),
        reference_pixels_per_unit: read_f32(mb, "m_ReferencePixelsPerUnit", 100.0),
    }
}

fn parse_image(mb: &MonoBehaviour) -> UiImage {
    let image_type = match read_i32(mb, "m_Type", 0) {
        1 => ImageType::Sliced,
        2 => ImageType::Tiled,
        3 => ImageType::Filled,
        _ => ImageType::Simple,
    };
    let fill_method = match read_i32(mb, "m_FillMethod", 4) {
        0 => FillMethod::Horizontal,
        1 => FillMethod::Vertical,
        2 => FillMethod::Radial90,
        3 => FillMethod::Radial180,
        _ => FillMethod::Radial360,
    };
    UiImage {
        enabled: mb.enabled,
        color: read_color(mb, "m_Color", WHITE),
        material: read_pptr(mb, "m_Material"),
        raycast_target: read_bool(mb, "m_RaycastTarget", true),
        sprite: read_pptr(mb, "m_Sprite"),
        image_type,
        preserve_aspect: read_bool(mb, "m_PreserveAspect", false),
        fill_center: read_bool(mb, "m_FillCenter", true),
        fill_method,
        fill_amount: read_f32(mb, "m_FillAmount", 1.0),
        fill_clockwise: read_bool(mb, "m_FillClockwise", true),
        fill_origin: read_i32(mb, "m_FillOrigin", 0),
        pixels_per_unit_multiplier: read_f32(mb, "m_PixelsPerUnitMultiplier", 1.0),
    }
}

fn parse_raw_image(mb: &MonoBehaviour) -> UiRawImage {
    let uv_rect = mb
        .field("m_UVRect")
        .and_then(|v| Rect::from_val(v).ok())
        .unwrap_or(Rect {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        });
    UiRawImage {
        enabled: mb.enabled,
        color: read_color(mb, "m_Color", WHITE),
        material: read_pptr(mb, "m_Material"),
        raycast_target: read_bool(mb, "m_RaycastTarget", true),
        texture: read_pptr(mb, "m_Texture"),
        uv_rect,
    }
}

fn parse_legacy_text(mb: &MonoBehaviour) -> UiText {
    let fd = mb.field("m_FontData");
    let fd_val = |name: &str| fd.and_then(|d| d.get(name)).or_else(|| mb.field(name));

    let font = fd_val("m_Font")
        .and_then(|v| PPtr::from_val(v).ok())
        .unwrap_or_default();
    let font_size = fd_val("m_FontSize").and_then(Val::as_f32).unwrap_or(14.0);
    let font_style = fd_val("m_FontStyle")
        .and_then(Val::as_i64)
        .map(|n| n as i32)
        .unwrap_or(0);
    let alignment = text_alignment_from_anchor(
        fd_val("m_Alignment")
            .and_then(Val::as_i64)
            .map(|n| n as i32)
            .unwrap_or(0),
    );
    let line_spacing = fd_val("m_LineSpacing").and_then(Val::as_f32).unwrap_or(1.0);
    let rich_text = fd_val("m_RichText").and_then(Val::as_bool).unwrap_or(true);
    let horizontal_overflow = match fd_val("m_HorizontalOverflow")
        .and_then(Val::as_i64)
        .unwrap_or(0)
    {
        1 => HorizontalOverflow::Overflow,
        _ => HorizontalOverflow::Wrap,
    };
    let vertical_overflow = match fd_val("m_VerticalOverflow")
        .and_then(Val::as_i64)
        .unwrap_or(0)
    {
        1 => VerticalOverflow::Overflow,
        _ => VerticalOverflow::Truncate,
    };

    UiText {
        enabled: mb.enabled,
        text: mb
            .field("m_Text")
            .and_then(Val::as_str)
            .unwrap_or("")
            .to_owned(),
        color: read_color(mb, "m_Color", WHITE),
        raycast_target: read_bool(mb, "m_RaycastTarget", true),
        font,
        font_size,
        font_style,
        alignment,
        line_spacing,
        rich_text,
        horizontal_overflow,
        vertical_overflow,
        is_tmp: false,
    }
}

fn parse_tmp_text(mb: &MonoBehaviour) -> UiText {
    let color = mb
        .field("m_fontColor")
        .and_then(read_color_val)
        .or_else(|| mb.field("m_Color").and_then(read_color_val))
        .or_else(|| mb.field("m_fontColor32").and_then(read_color_val))
        .unwrap_or(WHITE);

    let alignment = if mb.field("m_HorizontalAlignment").is_some()
        || mb.field("m_VerticalAlignment").is_some()
    {
        let h = read_i32(mb, "m_HorizontalAlignment", 1);
        let v = read_i32(mb, "m_VerticalAlignment", 256);
        text_alignment_from_tmp(h, v)
    } else if let Some(combined) = mb.field("m_textAlignment").and_then(Val::as_i64) {
        let bits = combined as i32;
        text_alignment_from_tmp(bits & 0xff, bits & !0xff)
    } else {
        TextAlignment::UpperLeft
    };

    // TMP 3.2+ / Unity 6 uses m_TextWrappingMode (0=NoWrap, 1=Normal, 2=PreserveWhitespace, 3=PreserveWhitespaceNoWrap);
    // older TMP uses bool m_enableWordWrapping.
    let horizontal_overflow =
        if let Some(mode) = mb.field("m_TextWrappingMode").and_then(Val::as_i64) {
            match mode {
                0 | 3 => HorizontalOverflow::Overflow,
                _ => HorizontalOverflow::Wrap,
            }
        } else if read_bool(mb, "m_enableWordWrapping", true) {
            HorizontalOverflow::Wrap
        } else {
            HorizontalOverflow::Overflow
        };

    // TMP TextOverflowModes: 0=Overflow, 1=Ellipsis, 2=Masking, 3=Truncate, 4=ScrollRect, 5=Page, 6=Linked.
    let vertical_overflow = match read_i32(mb, "m_overflowMode", 0) {
        0 => VerticalOverflow::Overflow,
        _ => VerticalOverflow::Truncate,
    };

    UiText {
        enabled: mb.enabled,
        text: mb
            .field("m_text")
            .and_then(Val::as_str)
            .unwrap_or("")
            .to_owned(),
        color,
        raycast_target: read_bool(mb, "m_RaycastTarget", true),
        font: read_pptr(mb, "m_fontAsset"),
        font_size: read_f32(mb, "m_fontSize", 36.0),
        font_style: read_i32(mb, "m_fontStyle", 0),
        alignment,
        line_spacing: read_f32(mb, "m_lineSpacing", 0.0),
        rich_text: read_bool(mb, "m_isRichText", true),
        horizontal_overflow,
        vertical_overflow,
        is_tmp: true,
    }
}

fn parse_mask(mb: &MonoBehaviour) -> UiMask {
    UiMask {
        enabled: mb.enabled,
        show_mask_graphic: read_bool(mb, "m_ShowMaskGraphic", true),
    }
}

fn parse_rect_mask_2d(mb: &MonoBehaviour) -> UiRectMask2D {
    let padding = mb
        .field("m_Padding")
        .and_then(|v| Vec4::from_val(v).ok())
        .unwrap_or(Vec4::ZERO);
    UiRectMask2D {
        enabled: mb.enabled,
        padding,
    }
}

fn parse_linear_layout_group(mb: &MonoBehaviour) -> UiLinearLayoutGroup {
    UiLinearLayoutGroup {
        enabled: mb.enabled,
        padding: read_padding(mb),
        child_alignment: text_alignment_from_anchor(read_i32(mb, "m_ChildAlignment", 0)),
        spacing: read_f32(mb, "m_Spacing", 0.0),
        child_force_expand_width: read_bool(mb, "m_ChildForceExpandWidth", true),
        child_force_expand_height: read_bool(mb, "m_ChildForceExpandHeight", true),
        child_control_width: read_bool(mb, "m_ChildControlWidth", false),
        child_control_height: read_bool(mb, "m_ChildControlHeight", false),
        child_scale_width: read_bool(mb, "m_ChildScaleWidth", false),
        child_scale_height: read_bool(mb, "m_ChildScaleHeight", false),
        reverse_arrangement: read_bool(mb, "m_ReverseArrangement", false),
    }
}

fn parse_grid_layout_group(mb: &MonoBehaviour) -> UiGridLayoutGroup {
    UiGridLayoutGroup {
        enabled: mb.enabled,
        padding: read_padding(mb),
        child_alignment: text_alignment_from_anchor(read_i32(mb, "m_ChildAlignment", 0)),
        cell_size: read_vec2(mb, "m_CellSize", Vec2::new(100.0, 100.0)),
        spacing: read_vec2(mb, "m_Spacing", Vec2::new(0.0, 0.0)),
        start_corner: read_i32(mb, "m_StartCorner", 0),
        start_axis: read_i32(mb, "m_StartAxis", 0),
        constraint: read_i32(mb, "m_Constraint", 0),
        constraint_count: read_i32(mb, "m_ConstraintCount", 2),
    }
}

fn parse_layout_element(mb: &MonoBehaviour) -> UiLayoutElement {
    UiLayoutElement {
        enabled: mb.enabled,
        ignore_layout: read_bool(mb, "m_IgnoreLayout", false),
        min_width: read_f32(mb, "m_MinWidth", -1.0),
        min_height: read_f32(mb, "m_MinHeight", -1.0),
        preferred_width: read_f32(mb, "m_PreferredWidth", -1.0),
        preferred_height: read_f32(mb, "m_PreferredHeight", -1.0),
        flexible_width: read_f32(mb, "m_FlexibleWidth", -1.0),
        flexible_height: read_f32(mb, "m_FlexibleHeight", -1.0),
    }
}

fn parse_selectable(mb: &MonoBehaviour, kind: SelectableKind) -> UiSelectable {
    const HIGHLIGHTED_DEFAULT: Color = Color {
        r: 245.0 / 255.0,
        g: 245.0 / 255.0,
        b: 245.0 / 255.0,
        a: 1.0,
    };
    const PRESSED_DEFAULT: Color = Color {
        r: 200.0 / 255.0,
        g: 200.0 / 255.0,
        b: 200.0 / 255.0,
        a: 1.0,
    };
    const DISABLED_DEFAULT: Color = Color {
        r: 200.0 / 255.0,
        g: 200.0 / 255.0,
        b: 200.0 / 255.0,
        a: 128.0 / 255.0,
    };

    let colors = mb.field("m_Colors");
    let color_field = |name: &str, default: Color| {
        colors
            .and_then(|c| c.get(name))
            .and_then(read_color_val)
            .unwrap_or(default)
    };
    let normal_color = color_field("m_NormalColor", WHITE);
    let highlighted_color = color_field("m_HighlightedColor", HIGHLIGHTED_DEFAULT);
    let pressed_color = color_field("m_PressedColor", PRESSED_DEFAULT);
    let selected_color = color_field("m_SelectedColor", highlighted_color);
    let disabled_color = color_field("m_DisabledColor", DISABLED_DEFAULT);
    let color_multiplier = colors
        .and_then(|c| c.get("m_ColorMultiplier"))
        .and_then(Val::as_f32)
        .unwrap_or(1.0);

    let is_on = if kind == SelectableKind::Toggle {
        Some(read_bool(mb, "m_IsOn", false))
    } else {
        None
    };
    let slider_value = if kind == SelectableKind::Slider {
        Some((
            read_f32(mb, "m_Value", 0.0),
            read_f32(mb, "m_MinValue", 0.0),
            read_f32(mb, "m_MaxValue", 1.0),
        ))
    } else {
        None
    };

    UiSelectable {
        enabled: mb.enabled,
        kind,
        interactable: read_bool(mb, "m_Interactable", true),
        transition: read_i32(mb, "m_Transition", 1),
        normal_color,
        highlighted_color,
        pressed_color,
        selected_color,
        disabled_color,
        color_multiplier,
        target_graphic: read_pptr(mb, "m_TargetGraphic"),
        is_on,
        slider_value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::{i, obj, u, Residual};

    fn make_mb(enabled: bool, extra: Vec<(&str, Val)>) -> MonoBehaviour {
        let mut fields = vec![
            (
                "m_GameObject",
                PPtr {
                    file_id: 0,
                    path_id: 1,
                }
                .to_val(),
            ),
            ("m_Enabled", Val::Bool(enabled)),
            (
                "m_Script",
                PPtr {
                    file_id: 1,
                    path_id: 2,
                }
                .to_val(),
            ),
        ];
        fields.extend(extra);
        MonoBehaviour::from_val(&obj(fields)).expect("build MonoBehaviour")
    }

    fn make_script(namespace: &str, class_name: &str) -> MonoScript {
        MonoScript {
            name: class_name.to_owned(),
            class_name: class_name.to_owned(),
            namespace: namespace.to_owned(),
            assembly_name: String::new(),
            rest: Residual::default(),
        }
    }

    #[test]
    fn parse_canvas_scaler_with_and_without_script() {
        let mb = make_mb(
            true,
            vec![
                ("m_UiScaleMode", i(1)),
                ("m_ScaleFactor", Val::F32(2.0)),
                ("m_ReferenceResolution", Vec2::new(1920.0, 1080.0).to_val()),
                ("m_ScreenMatchMode", i(0)),
                ("m_MatchWidthOrHeight", Val::F32(0.5)),
                ("m_ReferencePixelsPerUnit", Val::F32(100.0)),
            ],
        );
        let script = make_script("UnityEngine.UI", "CanvasScaler");
        for s in [Some(&script), None] {
            let Some(UguiComponent::CanvasScaler(cs)) = parse_ugui_component(&mb, s) else {
                panic!("expected CanvasScaler");
            };
            assert_eq!(cs.ui_scale_mode, UiScaleMode::ScaleWithScreenSize);
            assert_eq!(cs.scale_factor, 2.0);
            assert_eq!(cs.reference_resolution, Vec2::new(1920.0, 1080.0));
            assert_eq!(cs.screen_match_mode, ScreenMatchMode::MatchWidthOrHeight);
            assert_eq!(cs.match_width_or_height, 0.5);
            assert_eq!(cs.reference_pixels_per_unit, 100.0);
        }
    }

    #[test]
    fn parse_image_sliced_and_filled() {
        let mb_sliced = make_mb(
            true,
            vec![
                (
                    "m_Color",
                    Color {
                        r: 0.2,
                        g: 0.4,
                        b: 0.6,
                        a: 0.8,
                    }
                    .to_val(),
                ),
                (
                    "m_Material",
                    PPtr {
                        file_id: 0,
                        path_id: 10,
                    }
                    .to_val(),
                ),
                ("m_RaycastTarget", Val::Bool(false)),
                (
                    "m_Sprite",
                    PPtr {
                        file_id: 0,
                        path_id: 20,
                    }
                    .to_val(),
                ),
                ("m_Type", i(1)),
                ("m_PreserveAspect", Val::Bool(true)),
                ("m_FillCenter", Val::Bool(false)),
                ("m_PixelsPerUnitMultiplier", Val::F32(2.5)),
            ],
        );
        let Some(UguiComponent::Image(img)) = parse_ugui_component(&mb_sliced, None) else {
            panic!("expected Image");
        };
        assert!(img.enabled);
        assert_eq!(img.sprite.path_id, 20);
        assert_eq!(img.material.path_id, 10);
        assert!(!img.raycast_target);
        assert_eq!(img.image_type, ImageType::Sliced);
        assert!(img.preserve_aspect);
        assert!(!img.fill_center);
        assert_eq!(img.pixels_per_unit_multiplier, 2.5);

        let mb_filled = make_mb(
            true,
            vec![
                ("m_Sprite", PPtr::default().to_val()),
                ("m_Type", i(3)),
                ("m_FillMethod", i(2)),
                ("m_FillAmount", Val::F32(0.75)),
                ("m_FillClockwise", Val::Bool(false)),
                ("m_FillOrigin", i(1)),
            ],
        );
        let script = make_script("UnityEngine.UI", "Image");
        let Some(UguiComponent::Image(filled)) = parse_ugui_component(&mb_filled, Some(&script))
        else {
            panic!("expected Filled Image");
        };
        assert_eq!(filled.image_type, ImageType::Filled);
        assert_eq!(filled.fill_method, FillMethod::Radial90);
        assert_eq!(filled.fill_amount, 0.75);
        assert!(!filled.fill_clockwise);
        assert_eq!(filled.fill_origin, 1);
    }

    #[test]
    fn parse_raw_image() {
        let mb = make_mb(
            false,
            vec![
                ("m_Color", WHITE.to_val()),
                (
                    "m_Texture",
                    PPtr {
                        file_id: 0,
                        path_id: 55,
                    }
                    .to_val(),
                ),
                (
                    "m_UVRect",
                    Rect {
                        x: 0.1,
                        y: 0.2,
                        width: 0.5,
                        height: 0.5,
                    }
                    .to_val(),
                ),
            ],
        );
        let Some(UguiComponent::RawImage(ri)) = parse_ugui_component(&mb, None) else {
            panic!("expected RawImage");
        };
        assert!(!ri.enabled);
        assert_eq!(ri.texture.path_id, 55);
        assert_eq!(ri.uv_rect.x, 0.1);
        assert_eq!(ri.uv_rect.width, 0.5);
    }

    #[test]
    fn parse_legacy_text_and_tmp_text() {
        let legacy_mb = make_mb(
            true,
            vec![
                (
                    "m_Color",
                    Color {
                        r: 1.0,
                        g: 0.0,
                        b: 0.0,
                        a: 1.0,
                    }
                    .to_val(),
                ),
                ("m_RaycastTarget", Val::Bool(true)),
                (
                    "m_FontData",
                    obj(vec![
                        (
                            "m_Font",
                            PPtr {
                                file_id: 0,
                                path_id: 77,
                            }
                            .to_val(),
                        ),
                        ("m_FontSize", i(20)),
                        ("m_FontStyle", i(1)),
                        ("m_Alignment", i(4)),
                        ("m_LineSpacing", Val::F32(1.2)),
                        ("m_RichText", Val::Bool(false)),
                        ("m_HorizontalOverflow", i(1)),
                        ("m_VerticalOverflow", i(1)),
                    ]),
                ),
                ("m_Text", Val::Str("Hello Legacy".into())),
            ],
        );
        let Some(UguiComponent::Text(t)) = parse_ugui_component(&legacy_mb, None) else {
            panic!("expected legacy Text");
        };
        assert!(!t.is_tmp);
        assert_eq!(t.text, "Hello Legacy");
        assert_eq!(t.font.path_id, 77);
        assert_eq!(t.font_size, 20.0);
        assert_eq!(t.font_style, 1);
        assert_eq!(t.alignment, TextAlignment::MiddleCenter);
        assert_eq!(t.line_spacing, 1.2);
        assert!(!t.rich_text);
        assert_eq!(t.horizontal_overflow, HorizontalOverflow::Overflow);
        assert_eq!(t.vertical_overflow, VerticalOverflow::Overflow);

        // TMP with combined m_textAlignment and m_enableWordWrapping
        let tmp_old_mb = make_mb(
            true,
            vec![
                ("m_text", Val::Str("Hello TMP".into())),
                ("m_fontColor32", obj(vec![("rgba", u(0xff0080ffu32))])),
                (
                    "m_fontAsset",
                    PPtr {
                        file_id: 0,
                        path_id: 88,
                    }
                    .to_val(),
                ),
                ("m_fontSize", Val::F32(32.0)),
                ("m_fontStyle", i(2)),
                ("m_textAlignment", i(1028)), // BottomRight = 0x404
                ("m_lineSpacing", Val::F32(2.5)),
                ("m_isRichText", Val::Bool(true)),
                ("m_enableWordWrapping", Val::Bool(false)),
                ("m_overflowMode", i(3)), // Truncate
            ],
        );
        let Some(UguiComponent::Text(tmp1)) = parse_ugui_component(&tmp_old_mb, None) else {
            panic!("expected TMP Text");
        };
        assert!(tmp1.is_tmp);
        assert_eq!(tmp1.text, "Hello TMP");
        assert_eq!(tmp1.font.path_id, 88);
        assert_eq!(tmp1.font_size, 32.0);
        assert_eq!(tmp1.alignment, TextAlignment::LowerRight);
        assert_eq!(tmp1.horizontal_overflow, HorizontalOverflow::Overflow);
        assert_eq!(tmp1.vertical_overflow, VerticalOverflow::Truncate);
        assert!((tmp1.color.r - 1.0).abs() < 1e-5);
        assert!((tmp1.color.g - 128.0 / 255.0).abs() < 1e-5);
        assert!((tmp1.color.b - 0.0).abs() < 1e-5);
        assert!((tmp1.color.a - 1.0).abs() < 1e-5);

        // TMP with split m_HorizontalAlignment / m_VerticalAlignment and m_TextWrappingMode
        let tmp_new_mb = make_mb(
            true,
            vec![
                ("m_text", Val::Str("TMP Split".into())),
                (
                    "m_fontColor",
                    Color {
                        r: 0.1,
                        g: 0.2,
                        b: 0.3,
                        a: 1.0,
                    }
                    .to_val(),
                ),
                ("m_fontSize", Val::F32(24.0)),
                ("m_HorizontalAlignment", i(2)), // Center
                ("m_VerticalAlignment", i(512)), // Middle
                ("m_TextWrappingMode", i(1)),    // Normal -> Wrap
                ("m_overflowMode", i(0)),        // Overflow
            ],
        );
        let tmp_script = make_script("TMPro", "TextMeshProUGUI");
        let Some(UguiComponent::Text(tmp2)) = parse_ugui_component(&tmp_new_mb, Some(&tmp_script))
        else {
            panic!("expected TMP TextMeshProUGUI");
        };
        assert!(tmp2.is_tmp);
        assert_eq!(tmp2.alignment, TextAlignment::MiddleCenter);
        assert_eq!(tmp2.horizontal_overflow, HorizontalOverflow::Wrap);
        assert_eq!(tmp2.vertical_overflow, VerticalOverflow::Overflow);
        assert_eq!(tmp2.color.g, 0.2);
    }

    #[test]
    fn parse_masks_and_layout_groups() {
        let mask_mb = make_mb(true, vec![("m_ShowMaskGraphic", Val::Bool(false))]);
        let Some(UguiComponent::Mask(m)) = parse_ugui_component(&mask_mb, None) else {
            panic!("expected Mask");
        };
        assert!(!m.show_mask_graphic);

        let rect_mask_mb = make_mb(
            true,
            vec![("m_Padding", Vec4::new(1.0, 2.0, 3.0, 4.0).to_val())],
        );
        let Some(UguiComponent::RectMask2D(rm)) = parse_ugui_component(&rect_mask_mb, None) else {
            panic!("expected RectMask2D");
        };
        assert_eq!(rm.padding, Vec4::new(1.0, 2.0, 3.0, 4.0));

        let linear_mb = make_mb(
            true,
            vec![
                (
                    "m_Padding",
                    obj(vec![
                        ("m_Left", i(4)),
                        ("m_Right", i(8)),
                        ("m_Top", i(12)),
                        ("m_Bottom", i(16)),
                    ]),
                ),
                ("m_ChildAlignment", i(5)),
                ("m_Spacing", Val::F32(10.0)),
                ("m_ChildForceExpandWidth", Val::Bool(false)),
                ("m_ChildForceExpandHeight", Val::Bool(true)),
                ("m_ChildControlWidth", Val::Bool(true)),
                ("m_ChildControlHeight", Val::Bool(true)),
                ("m_ChildScaleWidth", Val::Bool(false)),
                ("m_ChildScaleHeight", Val::Bool(true)),
                ("m_ReverseArrangement", Val::Bool(true)),
            ],
        );
        let h_script = make_script("UnityEngine.UI", "HorizontalLayoutGroup");
        let Some(UguiComponent::HorizontalLayoutGroup(hlg)) =
            parse_ugui_component(&linear_mb, Some(&h_script))
        else {
            panic!("expected HorizontalLayoutGroup");
        };
        assert_eq!(hlg.padding, [4, 8, 12, 16]);
        assert_eq!(hlg.child_alignment, TextAlignment::MiddleRight);
        assert_eq!(hlg.spacing, 10.0);
        assert!(!hlg.child_force_expand_width);
        assert!(hlg.child_control_width);
        assert!(hlg.reverse_arrangement);

        // Fallback without script still parses linear layout group cleanly (not RectMask2D).
        assert!(matches!(
            parse_ugui_component(&linear_mb, None),
            Some(UguiComponent::VerticalLayoutGroup(_))
        ));

        let grid_mb = make_mb(
            true,
            vec![
                (
                    "m_Padding",
                    obj(vec![
                        ("m_Left", i(2)),
                        ("m_Right", i(2)),
                        ("m_Top", i(4)),
                        ("m_Bottom", i(4)),
                    ]),
                ),
                ("m_ChildAlignment", i(0)),
                ("m_CellSize", Vec2::new(64.0, 64.0).to_val()),
                ("m_Spacing", Vec2::new(8.0, 12.0).to_val()),
                ("m_StartCorner", i(1)),
                ("m_StartAxis", i(1)),
                ("m_Constraint", i(1)),
                ("m_ConstraintCount", i(4)),
            ],
        );
        let Some(UguiComponent::GridLayoutGroup(glg)) = parse_ugui_component(&grid_mb, None) else {
            panic!("expected GridLayoutGroup");
        };
        assert_eq!(glg.cell_size, Vec2::new(64.0, 64.0));
        assert_eq!(glg.spacing, Vec2::new(8.0, 12.0));
        assert_eq!(glg.constraint, 1);
        assert_eq!(glg.constraint_count, 4);

        let le_mb = make_mb(
            true,
            vec![
                ("m_IgnoreLayout", Val::Bool(false)),
                ("m_MinWidth", Val::F32(50.0)),
                ("m_MinHeight", Val::F32(25.0)),
                ("m_PreferredWidth", Val::F32(120.0)),
                ("m_PreferredHeight", Val::F32(40.0)),
                ("m_FlexibleWidth", Val::F32(1.0)),
                ("m_FlexibleHeight", Val::F32(0.0)),
            ],
        );
        let Some(UguiComponent::LayoutElement(le)) = parse_ugui_component(&le_mb, None) else {
            panic!("expected LayoutElement");
        };
        assert_eq!(le.min_width, 50.0);
        assert_eq!(le.preferred_width, 120.0);
        assert_eq!(le.flexible_width, 1.0);
    }

    #[test]
    fn parse_selectable_variants_and_reject_unrelated_script() {
        let colors = obj(vec![
            ("m_NormalColor", WHITE.to_val()),
            (
                "m_HighlightedColor",
                Color {
                    r: 0.9,
                    g: 0.9,
                    b: 0.9,
                    a: 1.0,
                }
                .to_val(),
            ),
            (
                "m_PressedColor",
                Color {
                    r: 0.7,
                    g: 0.7,
                    b: 0.7,
                    a: 1.0,
                }
                .to_val(),
            ),
            (
                "m_SelectedColor",
                Color {
                    r: 0.8,
                    g: 0.8,
                    b: 1.0,
                    a: 1.0,
                }
                .to_val(),
            ),
            (
                "m_DisabledColor",
                Color {
                    r: 0.5,
                    g: 0.5,
                    b: 0.5,
                    a: 0.5,
                }
                .to_val(),
            ),
            ("m_ColorMultiplier", Val::F32(1.5)),
        ]);

        // Button
        let btn_mb = make_mb(
            true,
            vec![
                ("m_Interactable", Val::Bool(true)),
                ("m_Transition", i(1)),
                ("m_Colors", colors.clone()),
                (
                    "m_TargetGraphic",
                    PPtr {
                        file_id: 0,
                        path_id: 300,
                    }
                    .to_val(),
                ),
                ("m_OnClick", obj(vec![])),
            ],
        );
        let Some(UguiComponent::Selectable(btn)) = parse_ugui_component(&btn_mb, None) else {
            panic!("expected Button");
        };
        assert_eq!(btn.kind, SelectableKind::Button);
        assert!(btn.interactable);
        assert_eq!(btn.target_graphic.path_id, 300);
        assert_eq!(btn.color_multiplier, 1.5);
        assert_eq!(btn.selected_color.b, 1.0);
        assert_eq!(btn.is_on, None);
        assert_eq!(btn.slider_value, None);

        // Toggle
        let toggle_mb = make_mb(
            true,
            vec![
                ("m_Interactable", Val::Bool(false)),
                ("m_Transition", i(1)),
                ("m_Colors", colors.clone()),
                ("m_IsOn", Val::Bool(true)),
            ],
        );
        let Some(UguiComponent::Selectable(tog)) = parse_ugui_component(&toggle_mb, None) else {
            panic!("expected Toggle");
        };
        assert_eq!(tog.kind, SelectableKind::Toggle);
        assert!(!tog.interactable);
        assert_eq!(tog.is_on, Some(true));
        assert_eq!(tog.slider_value, None);

        // Slider
        let slider_mb = make_mb(
            true,
            vec![
                ("m_Interactable", Val::Bool(true)),
                ("m_Colors", colors),
                ("m_MinValue", Val::F32(-10.0)),
                ("m_MaxValue", Val::F32(10.0)),
                ("m_Value", Val::F32(2.5)),
            ],
        );
        let Some(UguiComponent::Selectable(sl)) = parse_ugui_component(&slider_mb, None) else {
            panic!("expected Slider");
        };
        assert_eq!(sl.kind, SelectableKind::Slider);
        assert_eq!(sl.is_on, None);
        assert_eq!(sl.slider_value, Some((2.5, -10.0, 10.0)));

        // Unrelated user script with matching field name must NOT match.
        let custom_script = make_script("MyGame", "Image");
        let custom_mb = make_mb(
            true,
            vec![("m_Sprite", PPtr::default().to_val()), ("m_Type", i(0))],
        );
        assert!(parse_ugui_component(&custom_mb, Some(&custom_script)).is_none());
    }
}
