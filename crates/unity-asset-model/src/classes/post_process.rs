//! Typed readers for post-processing `MonoBehaviour`s: Post Processing Stack v2
//! (Built-in RP, `UnityEngine.Rendering.PostProcessing`) and URP volumes
//! (`UnityEngine.Rendering.Universal`).
//!
//! Neither stack uses native engine classes: the volume component, the profile
//! asset and every effect setting are C# `MonoBehaviour`s (class 114, the
//! profile and the effects as `ScriptableObject`s), so they are parsed from a
//! [`MonoBehaviour`] plus its optional [`MonoScript`], exactly like the uGUI
//! components in [`super::ugui`]. When the `MonoScript` is absent,
//! [`parse_post_process_component`] falls back to recognizing components by
//! their distinctive serialized field names.
//!
//! Effect parameters serialize as parameter overrides — `{ overrideState,
//! value }` in PPv2, `{ m_OverrideState, m_Value }` in URP. The readers below
//! unwrap both spellings (and a plain value, for hand-built trees). The
//! override flag itself is not modelled: a profile is the authored source of
//! truth here, and a parameter that was never overridden still serializes the
//! effect's default as its value, which is what a lone global volume would
//! apply anyway. Blending several volumes parameter-by-parameter is a
//! consumer concern; the volume's `weight` / `priority` / `is_global` are
//! carried so a consumer can rank volumes.

use super::mono_behaviour::MonoBehaviour;
use super::mono_script::MonoScript;
use crate::fields::Model;
use crate::math::Vec2;
use crate::types::{Color, PPtr};
use unity_asset_io::Val;

/// Which post-processing stack a component was authored for. The two stacks
/// share effect names (`Bloom`, `Vignette`) but not field spellings or
/// defaults, so the distinction is kept on every parsed component that needs
/// it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PostProcessStack {
    /// Post Processing Stack v2 (Built-in render pipeline): plain field
    /// names, `{ overrideState, value }` parameters.
    #[default]
    PostProcessingV2,
    /// URP volumes: `m_`-prefixed volume fields, `{ m_OverrideState,
    /// m_Value }` parameters, tonemapping and colour adjustments split into
    /// their own effects.
    UniversalRp,
}

/// A recognized post-processing component parsed from a [`MonoBehaviour`].
#[derive(Clone, Debug, PartialEq)]
pub enum PostProcessComponent {
    /// `PostProcessVolume` (PPv2) or `Volume` (URP) on a GameObject.
    Volume(PostProcessVolume),
    /// `PostProcessProfile` (PPv2) or `VolumeProfile` (URP) asset: the list
    /// of effect-setting objects it references.
    Profile(PostProcessProfile),
    /// `Bloom` effect settings (either stack).
    Bloom(Bloom),
    /// PPv2 `ColorGrading` effect settings (tonemapper plus adjustments).
    ColorGrading(ColorGrading),
    /// URP `Tonemapping` effect settings.
    Tonemapping(Tonemapping),
    /// URP `ColorAdjustments` effect settings.
    ColorAdjustments(ColorAdjustments),
    /// `Vignette` effect settings (either stack).
    Vignette(Vignette),
}

/// Parsed fields of `PostProcessVolume` / URP `Volume`.
#[derive(Clone, Debug, PartialEq)]
pub struct PostProcessVolume {
    /// Which stack authored it.
    pub stack: PostProcessStack,
    /// `m_Enabled` of the component itself.
    pub enabled: bool,
    /// `isGlobal` / `m_IsGlobal`: the volume applies everywhere instead of
    /// only inside its collider.
    pub is_global: bool,
    /// `weight` / `m_Weight` (default `1.0`): blend weight of the profile.
    pub weight: f32,
    /// `priority` / `m_Priority` (default `0.0`): higher wins when volumes
    /// overlap.
    pub priority: f32,
    /// `blendDistance` / `m_BlendDistance` (default `0.0`): local-volume
    /// falloff distance; irrelevant for a global volume.
    pub blend_distance: f32,
    /// `sharedProfile` / `m_SharedProfile`: the profile asset.
    pub profile: PPtr,
}

/// Parsed fields of `PostProcessProfile` / URP `VolumeProfile`.
#[derive(Clone, Debug, PartialEq)]
pub struct PostProcessProfile {
    /// Which stack authored it.
    pub stack: PostProcessStack,
    /// `settings` (PPv2) / `components` (URP): the effect-setting objects,
    /// in authored order. Null entries are kept so indices stay stable.
    pub settings: Vec<PPtr>,
}

/// The tonemapping operator (`ColorGrading.tonemapper` in PPv2,
/// `Tonemapping.mode` in URP; both serialize `None = 0`, `Neutral = 1`,
/// `ACES = 2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tonemapper {
    /// `0`: no tonemapping; colours clamp.
    #[default]
    None,
    /// `1`: Khronos PBR Neutral (Unity's "Neutral").
    Neutral,
    /// `2`: ACES filmic approximation.
    Aces,
}

impl Tonemapper {
    /// Map the serialized enum value; unknown values become [`Tonemapper::None`]
    /// so a newer stack degrades to "no tonemapping" rather than to a wrong
    /// curve.
    pub fn from_unity(value: i32) -> Tonemapper {
        match value {
            1 => Tonemapper::Neutral,
            2 => Tonemapper::Aces,
            _ => Tonemapper::None,
        }
    }
}

/// Parsed fields of the `Bloom` effect (either stack).
#[derive(Clone, Debug, PartialEq)]
pub struct Bloom {
    /// Which stack authored it.
    pub stack: PostProcessStack,
    /// `active` (the effect's own toggle in the profile).
    pub active: bool,
    /// `m_Enabled` (PPv2 effect toggle; URP effects have only `active`, so
    /// this is `true` there unless the object itself is disabled).
    pub enabled: bool,
    /// `intensity` (default `0.0`): strength of the bloom added back.
    pub intensity: f32,
    /// `threshold` (PPv2 default `1.0`, URP `0.9`): luminance above which a
    /// pixel blooms.
    pub threshold: f32,
    /// `softKnee` (PPv2 only, default `0.5`): softness of the threshold
    /// transition, `0..=1`. URP has no knee; this stays `0.0` there.
    pub soft_knee: f32,
    /// `clamp` (PPv2 only, default `65472.0` — half-float max): ceiling on
    /// a single pixel's bloom contribution. `f32::MAX`-ish (no clamp) for URP.
    pub clamp: f32,
    /// `diffusion` (PPv2 only, default `7.0`): blur spread, roughly the
    /// number of downsample levels. `0.0` for URP, which uses `scatter`.
    pub diffusion: f32,
    /// `scatter` (URP only, default `0.7`): blur spread `0..=1`. `0.0` for
    /// PPv2, which uses `diffusion`.
    pub scatter: f32,
    /// `color` (PPv2) / `tint` (URP), default white.
    pub color: Color,
    /// `fastMode` (PPv2 only, default `false`): the cheaper half-resolution
    /// bloom path.
    pub fast_mode: bool,
}

impl Bloom {
    /// Whether this effect would change the image at all.
    pub fn is_effective(&self) -> bool {
        self.active && self.enabled && self.intensity > 0.0
    }
}

/// Parsed fields of PPv2 `ColorGrading`.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorGrading {
    /// `active`.
    pub active: bool,
    /// `m_Enabled`.
    pub enabled: bool,
    /// `tonemapper`.
    pub tonemapper: Tonemapper,
    /// `postExposure` (default `0.0`, in stops).
    pub post_exposure: f32,
    /// `temperature` (default `0.0`, `-100..=100`).
    pub temperature: f32,
    /// `tint` (default `0.0`, `-100..=100`).
    pub tint: f32,
    /// `hueShift` (default `0.0`, degrees `-180..=180`).
    pub hue_shift: f32,
    /// `saturation` (default `0.0`, `-100..=100`).
    pub saturation: f32,
    /// `contrast` (default `0.0`, `-100..=100`).
    pub contrast: f32,
    /// `colorFilter` (default white).
    pub color_filter: Color,
}

/// Parsed fields of URP `Tonemapping`.
#[derive(Clone, Debug, PartialEq)]
pub struct Tonemapping {
    /// `active`.
    pub active: bool,
    /// `m_Enabled` (see [`Bloom::enabled`]).
    pub enabled: bool,
    /// `mode`.
    pub mode: Tonemapper,
}

/// Parsed fields of URP `ColorAdjustments`.
#[derive(Clone, Debug, PartialEq)]
pub struct ColorAdjustments {
    /// `active`.
    pub active: bool,
    /// `m_Enabled` (see [`Bloom::enabled`]).
    pub enabled: bool,
    /// `postExposure` (default `0.0`, in stops).
    pub post_exposure: f32,
    /// `contrast` (default `0.0`, `-100..=100`).
    pub contrast: f32,
    /// `colorFilter` (default white).
    pub color_filter: Color,
    /// `hueShift` (default `0.0`, degrees `-180..=180`).
    pub hue_shift: f32,
    /// `saturation` (default `0.0`, `-100..=100`).
    pub saturation: f32,
}

/// Parsed fields of the `Vignette` effect (either stack).
#[derive(Clone, Debug, PartialEq)]
pub struct Vignette {
    /// Which stack authored it.
    pub stack: PostProcessStack,
    /// `active`.
    pub active: bool,
    /// `m_Enabled` (see [`Bloom::enabled`]).
    pub enabled: bool,
    /// `color` (default black).
    pub color: Color,
    /// `center` (default `(0.5, 0.5)` in viewport UV).
    pub center: Vec2,
    /// `intensity` (default `0.0`): how far the darkening reaches in.
    pub intensity: f32,
    /// `smoothness` (default `0.2`): softness of the falloff edge.
    pub smoothness: f32,
    /// `roundness` (PPv2 only, default `1.0`): `0` follows the frame
    /// rectangle, `1` is circular. URP has no roundness; this stays `1.0`.
    pub roundness: f32,
    /// `rounded` (default `false`): force a circular vignette regardless of
    /// aspect.
    pub rounded: bool,
}

impl Vignette {
    /// Whether this effect would change the image at all.
    pub fn is_effective(&self) -> bool {
        self.active && self.enabled && self.intensity > 0.0
    }
}

/// Recognize a post-processing component from its `MonoBehaviour` and, when
/// available, its `MonoScript`. Returns `None` for anything else (including
/// post-processing effects this module does not model, such as depth of
/// field or motion blur).
pub fn parse_post_process_component(
    mb: &MonoBehaviour,
    script: Option<&MonoScript>,
) -> Option<PostProcessComponent> {
    if let Some(s) = script.filter(|s| !s.class_name.is_empty()) {
        return parse_by_script(mb, s);
    }
    parse_by_fields(mb)
}

fn stack_of(script: &MonoScript) -> Option<PostProcessStack> {
    let ns = script.namespace.as_str();
    if ns.is_empty() || ns.contains("PostProcessing") {
        Some(PostProcessStack::PostProcessingV2)
    } else if ns.contains("Universal") || ns.contains("HighDefinition") {
        // HDRP shares URP's volume system and parameter spelling.
        Some(PostProcessStack::UniversalRp)
    } else {
        None
    }
}

fn parse_by_script(mb: &MonoBehaviour, script: &MonoScript) -> Option<PostProcessComponent> {
    let stack = stack_of(script)?;
    // With an empty namespace the class name alone decides, and the shared
    // effect names (`Bloom`, `Vignette`) get their stack from their fields.
    let stack = if script.namespace.is_empty() {
        stack_from_fields(mb)
    } else {
        stack
    };
    match script.class_name.as_str() {
        "PostProcessVolume" => Some(PostProcessComponent::Volume(parse_volume(
            mb,
            PostProcessStack::PostProcessingV2,
        ))),
        "Volume" => Some(PostProcessComponent::Volume(parse_volume(
            mb,
            PostProcessStack::UniversalRp,
        ))),
        "PostProcessProfile" => Some(PostProcessComponent::Profile(parse_profile(
            mb,
            PostProcessStack::PostProcessingV2,
        ))),
        "VolumeProfile" => Some(PostProcessComponent::Profile(parse_profile(
            mb,
            PostProcessStack::UniversalRp,
        ))),
        "Bloom" => Some(PostProcessComponent::Bloom(parse_bloom(mb, stack))),
        "ColorGrading" => Some(PostProcessComponent::ColorGrading(parse_color_grading(mb))),
        "Tonemapping" => Some(PostProcessComponent::Tonemapping(parse_tonemapping(mb))),
        "ColorAdjustments" => Some(PostProcessComponent::ColorAdjustments(
            parse_color_adjustments(mb),
        )),
        "Vignette" => Some(PostProcessComponent::Vignette(parse_vignette(mb, stack))),
        _ => None,
    }
}

/// Which stack an effect's fields spell: URP-only parameter names
/// (`scatter`, `highQualityFiltering`, `m_`-prefixed overrides) versus
/// PPv2-only ones (`softKnee`, `diffusion`, `roundness`).
fn stack_from_fields(mb: &MonoBehaviour) -> PostProcessStack {
    if mb.field("scatter").is_some()
        || mb.field("highQualityFiltering").is_some()
        || mb
            .field("intensity")
            .is_some_and(|v| v.get("m_Value").is_some())
    {
        PostProcessStack::UniversalRp
    } else {
        PostProcessStack::PostProcessingV2
    }
}

fn parse_by_fields(mb: &MonoBehaviour) -> Option<PostProcessComponent> {
    // A profile is just a list of effect references and nothing else
    // distinctive; check it first so its `settings` array is not mistaken
    // for an effect field.
    if is_pptr_list(mb.field("settings")) {
        return Some(PostProcessComponent::Profile(parse_profile(
            mb,
            PostProcessStack::PostProcessingV2,
        )));
    }
    if is_pptr_list(mb.field("components")) {
        return Some(PostProcessComponent::Profile(parse_profile(
            mb,
            PostProcessStack::UniversalRp,
        )));
    }
    if mb.field("sharedProfile").is_some() {
        return Some(PostProcessComponent::Volume(parse_volume(
            mb,
            PostProcessStack::PostProcessingV2,
        )));
    }
    if mb.field("m_SharedProfile").is_some() {
        return Some(PostProcessComponent::Volume(parse_volume(
            mb,
            PostProcessStack::UniversalRp,
        )));
    }
    if mb.field("tonemapper").is_some() {
        return Some(PostProcessComponent::ColorGrading(parse_color_grading(mb)));
    }
    if mb.field("postExposure").is_some()
        && (mb.field("hueShift").is_some() || mb.field("saturation").is_some())
    {
        return Some(PostProcessComponent::ColorAdjustments(
            parse_color_adjustments(mb),
        ));
    }
    if mb.field("threshold").is_some() && mb.field("intensity").is_some() {
        return Some(PostProcessComponent::Bloom(parse_bloom(
            mb,
            stack_from_fields(mb),
        )));
    }
    if mb.field("smoothness").is_some()
        && mb.field("intensity").is_some()
        && (mb.field("roundness").is_some()
            || mb.field("rounded").is_some()
            || mb.field("center").is_some())
    {
        return Some(PostProcessComponent::Vignette(parse_vignette(
            mb,
            stack_from_fields(mb),
        )));
    }
    // URP Tonemapping is a single `mode` parameter and nothing else; require
    // the parameter-override shape so an unrelated `mode` field does not
    // match.
    if mb
        .field("mode")
        .is_some_and(|v| v.get("m_Value").is_some() || v.get("value").is_some())
        && mb.field("intensity").is_none()
    {
        return Some(PostProcessComponent::Tonemapping(parse_tonemapping(mb)));
    }
    None
}

fn is_pptr_list(v: Option<&Val>) -> bool {
    match v.and_then(Val::as_arr) {
        Some(items) => items.iter().all(|item| PPtr::from_val(item).is_ok()),
        None => false,
    }
}

/// Unwrap a parameter override: `{ overrideState, value }` (PPv2),
/// `{ m_OverrideState, m_Value }` (URP), or the plain value itself.
fn param<'a>(mb: &'a MonoBehaviour, name: &str) -> Option<&'a Val> {
    let v = mb.field(name)?;
    if let Some(inner) = v.get("value").or_else(|| v.get("m_Value")) {
        return Some(inner);
    }
    Some(v)
}

fn param_f32(mb: &MonoBehaviour, name: &str, default: f32) -> f32 {
    param(mb, name).and_then(Val::as_f32).unwrap_or(default)
}

fn param_i32(mb: &MonoBehaviour, name: &str, default: i32) -> i32 {
    param(mb, name)
        .and_then(Val::as_i64)
        .map(|n| n as i32)
        .unwrap_or(default)
}

fn param_bool(mb: &MonoBehaviour, name: &str, default: bool) -> bool {
    param(mb, name).and_then(Val::as_bool).unwrap_or(default)
}

fn param_color(mb: &MonoBehaviour, name: &str, default: Color) -> Color {
    param(mb, name)
        .and_then(|v| Color::from_val(v).ok())
        .unwrap_or(default)
}

fn param_vec2(mb: &MonoBehaviour, name: &str, default: Vec2) -> Vec2 {
    param(mb, name)
        .and_then(|v| Vec2::from_val(v).ok())
        .unwrap_or(default)
}

fn read_f32(mb: &MonoBehaviour, names: &[&str], default: f32) -> f32 {
    names
        .iter()
        .find_map(|name| mb.field(name).and_then(Val::as_f32))
        .unwrap_or(default)
}

fn read_bool(mb: &MonoBehaviour, names: &[&str], default: bool) -> bool {
    names
        .iter()
        .find_map(|name| mb.field(name).and_then(Val::as_bool))
        .unwrap_or(default)
}

fn read_pptr(mb: &MonoBehaviour, names: &[&str]) -> PPtr {
    names
        .iter()
        .find_map(|name| mb.field(name).and_then(|v| PPtr::from_val(v).ok()))
        .unwrap_or_default()
}

/// The effect toggles every effect setting carries: `active` plus the
/// PPv2-only `m_Enabled`, ANDed with the object's own `m_Enabled`.
fn effect_toggles(mb: &MonoBehaviour) -> (bool, bool) {
    let active = read_bool(mb, &["active"], true);
    let enabled = mb.enabled && read_bool(mb, &["m_Enabled"], true);
    (active, enabled)
}

const WHITE: Color = Color {
    r: 1.0,
    g: 1.0,
    b: 1.0,
    a: 1.0,
};
const BLACK: Color = Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

fn parse_volume(mb: &MonoBehaviour, stack: PostProcessStack) -> PostProcessVolume {
    PostProcessVolume {
        stack,
        enabled: mb.enabled,
        is_global: read_bool(
            mb,
            &["isGlobal", "m_IsGlobal"],
            stack == PostProcessStack::UniversalRp,
        ),
        weight: read_f32(mb, &["weight", "m_Weight"], 1.0),
        priority: read_f32(mb, &["priority", "m_Priority"], 0.0),
        blend_distance: read_f32(mb, &["blendDistance", "m_BlendDistance"], 0.0),
        profile: read_pptr(mb, &["sharedProfile", "m_SharedProfile", "profile"]),
    }
}

fn parse_profile(mb: &MonoBehaviour, stack: PostProcessStack) -> PostProcessProfile {
    let list = mb
        .field("settings")
        .or_else(|| mb.field("components"))
        .and_then(Val::as_arr);
    let settings = list
        .map(|items| {
            items
                .iter()
                .map(|item| PPtr::from_val(item).unwrap_or_default())
                .collect()
        })
        .unwrap_or_default();
    PostProcessProfile { stack, settings }
}

fn parse_bloom(mb: &MonoBehaviour, stack: PostProcessStack) -> Bloom {
    let (active, enabled) = effect_toggles(mb);
    let urp = stack == PostProcessStack::UniversalRp;
    Bloom {
        stack,
        active,
        enabled,
        intensity: param_f32(mb, "intensity", 0.0),
        threshold: param_f32(mb, "threshold", if urp { 0.9 } else { 1.0 }),
        soft_knee: param_f32(mb, "softKnee", if urp { 0.0 } else { 0.5 }),
        clamp: param_f32(mb, "clamp", 65472.0),
        diffusion: param_f32(mb, "diffusion", if urp { 0.0 } else { 7.0 }),
        scatter: param_f32(mb, "scatter", if urp { 0.7 } else { 0.0 }),
        color: param_color(mb, if urp { "tint" } else { "color" }, WHITE),
        fast_mode: param_bool(mb, "fastMode", false),
    }
}

fn parse_color_grading(mb: &MonoBehaviour) -> ColorGrading {
    let (active, enabled) = effect_toggles(mb);
    ColorGrading {
        active,
        enabled,
        tonemapper: Tonemapper::from_unity(param_i32(mb, "tonemapper", 0)),
        post_exposure: param_f32(mb, "postExposure", 0.0),
        temperature: param_f32(mb, "temperature", 0.0),
        tint: param_f32(mb, "tint", 0.0),
        hue_shift: param_f32(mb, "hueShift", 0.0),
        saturation: param_f32(mb, "saturation", 0.0),
        contrast: param_f32(mb, "contrast", 0.0),
        color_filter: param_color(mb, "colorFilter", WHITE),
    }
}

fn parse_tonemapping(mb: &MonoBehaviour) -> Tonemapping {
    let (active, enabled) = effect_toggles(mb);
    Tonemapping {
        active,
        enabled,
        mode: Tonemapper::from_unity(param_i32(mb, "mode", 0)),
    }
}

fn parse_color_adjustments(mb: &MonoBehaviour) -> ColorAdjustments {
    let (active, enabled) = effect_toggles(mb);
    ColorAdjustments {
        active,
        enabled,
        post_exposure: param_f32(mb, "postExposure", 0.0),
        contrast: param_f32(mb, "contrast", 0.0),
        color_filter: param_color(mb, "colorFilter", WHITE),
        hue_shift: param_f32(mb, "hueShift", 0.0),
        saturation: param_f32(mb, "saturation", 0.0),
    }
}

fn parse_vignette(mb: &MonoBehaviour, stack: PostProcessStack) -> Vignette {
    let (active, enabled) = effect_toggles(mb);
    Vignette {
        stack,
        active,
        enabled,
        color: param_color(mb, "color", BLACK),
        center: param_vec2(mb, "center", Vec2::new(0.5, 0.5)),
        intensity: param_f32(mb, "intensity", 0.0),
        smoothness: param_f32(mb, "smoothness", 0.2),
        roundness: param_f32(mb, "roundness", 1.0),
        rounded: param_bool(mb, "rounded", false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::{i, obj};

    fn mb(fields: Vec<(&str, Val)>) -> MonoBehaviour {
        let mut all = vec![
            (
                "m_GameObject",
                obj(vec![("m_FileID", i(0)), ("m_PathID", i(0))]),
            ),
            ("m_Enabled", Val::Bool(true)),
            (
                "m_Script",
                obj(vec![("m_FileID", i(0)), ("m_PathID", i(7))]),
            ),
        ];
        all.extend(fields);
        MonoBehaviour::from_val(&obj(all)).expect("mono behaviour")
    }

    fn script(class_name: &str, namespace: &str) -> MonoScript {
        MonoScript::from_val(&obj(vec![
            ("m_Name", Val::Str(class_name.into())),
            ("m_ClassName", Val::Str(class_name.into())),
            ("m_Namespace", Val::Str(namespace.into())),
            (
                "m_AssemblyName",
                Val::Str("Unity.Postprocessing.Runtime.dll".into()),
            ),
        ]))
        .expect("mono script")
    }

    /// A PPv2 parameter override: `{ overrideState, value }`.
    fn pp(value: Val) -> Val {
        obj(vec![("overrideState", Val::Bool(true)), ("value", value)])
    }

    /// A URP parameter override: `{ m_OverrideState, m_Value }`.
    fn urp(value: Val) -> Val {
        obj(vec![
            ("m_OverrideState", Val::Bool(true)),
            ("m_Value", value),
        ])
    }

    fn pptr(path_id: i64) -> Val {
        obj(vec![("m_FileID", i(0)), ("m_PathID", i(path_id))])
    }

    fn color(r: f32, g: f32, b: f32, a: f32) -> Val {
        obj(vec![
            ("r", Val::F32(r)),
            ("g", Val::F32(g)),
            ("b", Val::F32(b)),
            ("a", Val::F32(a)),
        ])
    }

    #[test]
    fn ppv2_volume_and_profile_read() {
        let volume = mb(vec![
            ("sharedProfile", pptr(42)),
            ("isGlobal", Val::Bool(true)),
            ("blendDistance", Val::F32(0.0)),
            ("weight", Val::F32(0.8)),
            ("priority", Val::F32(2.0)),
        ]);
        let parsed = parse_post_process_component(
            &volume,
            Some(&script(
                "PostProcessVolume",
                "UnityEngine.Rendering.PostProcessing",
            )),
        );
        let Some(PostProcessComponent::Volume(v)) = parsed else {
            panic!("expected a volume, got {parsed:?}");
        };
        assert_eq!(v.stack, PostProcessStack::PostProcessingV2);
        assert!(v.enabled && v.is_global);
        assert_eq!(v.weight, 0.8);
        assert_eq!(v.priority, 2.0);
        assert_eq!(v.profile.path_id, 42);

        let profile = mb(vec![(
            "settings",
            Val::Arr(vec![pptr(101), pptr(0), pptr(103)]),
        )]);
        let parsed = parse_post_process_component(
            &profile,
            Some(&script(
                "PostProcessProfile",
                "UnityEngine.Rendering.PostProcessing",
            )),
        );
        let Some(PostProcessComponent::Profile(p)) = parsed else {
            panic!("expected a profile, got {parsed:?}");
        };
        assert_eq!(p.settings.len(), 3);
        assert_eq!(p.settings[0].path_id, 101);
        assert!(p.settings[1].is_null());
    }

    #[test]
    fn ppv2_bloom_color_grading_and_vignette_read() {
        let bloom = mb(vec![
            ("active", Val::Bool(true)),
            ("intensity", pp(Val::F32(1.5))),
            ("threshold", pp(Val::F32(0.8))),
            ("softKnee", pp(Val::F32(0.3))),
            ("clamp", pp(Val::F32(100.0))),
            ("diffusion", pp(Val::F32(5.0))),
            ("color", pp(color(1.0, 0.9, 0.8, 1.0))),
            ("fastMode", pp(Val::Bool(true))),
        ]);
        let parsed = parse_post_process_component(
            &bloom,
            Some(&script("Bloom", "UnityEngine.Rendering.PostProcessing")),
        );
        let Some(PostProcessComponent::Bloom(b)) = parsed else {
            panic!("expected bloom, got {parsed:?}");
        };
        assert_eq!(b.stack, PostProcessStack::PostProcessingV2);
        assert!(b.is_effective());
        assert_eq!(b.intensity, 1.5);
        assert_eq!(b.threshold, 0.8);
        assert_eq!(b.soft_knee, 0.3);
        assert_eq!(b.diffusion, 5.0);
        assert_eq!(b.color.g, 0.9);
        assert!(b.fast_mode);

        let grading = mb(vec![
            ("active", Val::Bool(true)),
            ("tonemapper", pp(i(2))),
            ("postExposure", pp(Val::F32(0.5))),
            ("saturation", pp(Val::F32(10.0))),
            ("contrast", pp(Val::F32(-5.0))),
        ]);
        let parsed = parse_post_process_component(
            &grading,
            Some(&script(
                "ColorGrading",
                "UnityEngine.Rendering.PostProcessing",
            )),
        );
        let Some(PostProcessComponent::ColorGrading(g)) = parsed else {
            panic!("expected color grading, got {parsed:?}");
        };
        assert_eq!(g.tonemapper, Tonemapper::Aces);
        assert_eq!(g.post_exposure, 0.5);
        assert_eq!(g.saturation, 10.0);
        assert_eq!(g.temperature, 0.0, "absent parameters take the default");

        let vignette = mb(vec![
            ("active", Val::Bool(true)),
            ("color", pp(color(0.0, 0.0, 0.0, 1.0))),
            (
                "center",
                pp(obj(vec![("x", Val::F32(0.5)), ("y", Val::F32(0.4))])),
            ),
            ("intensity", pp(Val::F32(0.45))),
            ("smoothness", pp(Val::F32(0.6))),
            ("roundness", pp(Val::F32(0.8))),
            ("rounded", pp(Val::Bool(false))),
        ]);
        let parsed = parse_post_process_component(
            &vignette,
            Some(&script("Vignette", "UnityEngine.Rendering.PostProcessing")),
        );
        let Some(PostProcessComponent::Vignette(v)) = parsed else {
            panic!("expected vignette, got {parsed:?}");
        };
        assert!(v.is_effective());
        assert_eq!(v.intensity, 0.45);
        assert_eq!(v.smoothness, 0.6);
        assert_eq!(v.center.y, 0.4);
        assert_eq!(v.roundness, 0.8);
    }

    #[test]
    fn urp_volume_profile_and_effects_read() {
        let volume = mb(vec![
            ("m_SharedProfile", pptr(9)),
            ("m_IsGlobal", Val::Bool(true)),
            ("m_BlendDistance", Val::F32(0.0)),
            ("m_Weight", Val::F32(1.0)),
            ("m_Priority", Val::F32(0.0)),
        ]);
        let parsed = parse_post_process_component(
            &volume,
            Some(&script("Volume", "UnityEngine.Rendering.Universal")),
        );
        let Some(PostProcessComponent::Volume(v)) = parsed else {
            panic!("expected a volume, got {parsed:?}");
        };
        assert_eq!(v.stack, PostProcessStack::UniversalRp);
        assert!(v.is_global);
        assert_eq!(v.profile.path_id, 9);

        let bloom = mb(vec![
            ("active", Val::Bool(true)),
            ("threshold", urp(Val::F32(0.7))),
            ("intensity", urp(Val::F32(0.6))),
            ("scatter", urp(Val::F32(0.85))),
            ("tint", urp(color(1.0, 1.0, 1.0, 1.0))),
        ]);
        let parsed = parse_post_process_component(
            &bloom,
            Some(&script("Bloom", "UnityEngine.Rendering.Universal")),
        );
        let Some(PostProcessComponent::Bloom(b)) = parsed else {
            panic!("expected bloom, got {parsed:?}");
        };
        assert_eq!(b.stack, PostProcessStack::UniversalRp);
        assert_eq!(b.scatter, 0.85);
        assert_eq!(b.soft_knee, 0.0, "URP has no soft knee");

        let tonemapping = mb(vec![("active", Val::Bool(true)), ("mode", urp(i(1)))]);
        let parsed = parse_post_process_component(
            &tonemapping,
            Some(&script("Tonemapping", "UnityEngine.Rendering.Universal")),
        );
        let Some(PostProcessComponent::Tonemapping(t)) = parsed else {
            panic!("expected tonemapping, got {parsed:?}");
        };
        assert_eq!(t.mode, Tonemapper::Neutral);

        let adjustments = mb(vec![
            ("active", Val::Bool(true)),
            ("postExposure", urp(Val::F32(-0.25))),
            ("contrast", urp(Val::F32(15.0))),
            ("hueShift", urp(Val::F32(0.0))),
            ("saturation", urp(Val::F32(20.0))),
        ]);
        let parsed = parse_post_process_component(
            &adjustments,
            Some(&script(
                "ColorAdjustments",
                "UnityEngine.Rendering.Universal",
            )),
        );
        let Some(PostProcessComponent::ColorAdjustments(a)) = parsed else {
            panic!("expected color adjustments, got {parsed:?}");
        };
        assert_eq!(a.post_exposure, -0.25);
        assert_eq!(a.saturation, 20.0);
    }

    #[test]
    fn field_names_alone_recognize_the_components() {
        // No MonoScript (external reference): distinctive fields decide.
        let bloom = mb(vec![
            ("intensity", pp(Val::F32(2.0))),
            ("threshold", pp(Val::F32(1.0))),
            ("softKnee", pp(Val::F32(0.5))),
        ]);
        assert!(matches!(
            parse_post_process_component(&bloom, None),
            Some(PostProcessComponent::Bloom(b)) if b.intensity == 2.0
        ));

        let vignette = mb(vec![
            ("intensity", pp(Val::F32(0.3))),
            ("smoothness", pp(Val::F32(0.4))),
            ("roundness", pp(Val::F32(1.0))),
        ]);
        assert!(matches!(
            parse_post_process_component(&vignette, None),
            Some(PostProcessComponent::Vignette(_))
        ));

        let volume = mb(vec![
            ("sharedProfile", pptr(3)),
            ("isGlobal", Val::Bool(true)),
        ]);
        assert!(matches!(
            parse_post_process_component(&volume, None),
            Some(PostProcessComponent::Volume(_))
        ));

        // An unrelated script is not a post-process component even when its
        // fields happen to look like one: the script name wins.
        let other = mb(vec![
            ("intensity", pp(Val::F32(1.0))),
            ("threshold", pp(Val::F32(1.0))),
        ]);
        assert!(parse_post_process_component(&other, Some(&script("MyEffect", "Game"))).is_none());
        // Unmodelled PPv2 effects are recognized as "not modelled", not
        // misparsed as something else.
        let dof = mb(vec![("focusDistance", pp(Val::F32(5.0)))]);
        assert!(parse_post_process_component(
            &dof,
            Some(&script(
                "DepthOfField",
                "UnityEngine.Rendering.PostProcessing"
            ))
        )
        .is_none());
    }

    #[test]
    fn inactive_effects_are_not_effective() {
        let bloom = mb(vec![
            ("active", Val::Bool(false)),
            ("intensity", pp(Val::F32(3.0))),
            ("threshold", pp(Val::F32(0.5))),
        ]);
        let parsed = parse_post_process_component(&bloom, None);
        let Some(PostProcessComponent::Bloom(b)) = parsed else {
            panic!("expected bloom, got {parsed:?}");
        };
        assert!(!b.is_effective());
    }
}
