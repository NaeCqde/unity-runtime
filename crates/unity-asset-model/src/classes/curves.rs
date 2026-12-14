//! The serialized `AnimationCurve` and `Gradient` value types shared by the
//! renderer components (`LineRenderer` / `TrailRenderer` width curves and colour
//! gradients, and wherever else Unity embeds them).
//!
//! These are the *editor* curve types, not the baked clip payload of
//! [`super::animation_curves`]: an `AnimationCurve` is a list of keyframes with
//! Hermite tangents, and a `Gradient` is up to eight colour keys plus up to eight
//! alpha keys over `0..=1`. Both evaluate on the CPU here so a renderer does not
//! need to know the serialized layout.

use crate::fields::{get_models, i, models_val, obj, opt_f32, opt_i32, Model, Residual};
use crate::types::Color;
use anyhow::Result;
use unity_asset_io::Val;

/// The `WrapMode` values serialized into `m_PreInfinity` / `m_PostInfinity`.
pub mod wrap_mode {
    /// Hold the end value outside the key range.
    pub const CLAMP: i32 = 0;
    /// Repeat the key range.
    pub const LOOP: i32 = 1;
    /// Repeat the key range back and forth.
    pub const PING_PONG: i32 = 2;
}

/// One `Keyframe` of an [`AnimationCurve`].
#[derive(Clone, Debug, PartialEq)]
pub struct Keyframe {
    /// `time`.
    pub time: f32,
    /// `value`.
    pub value: f32,
    /// `inSlope`: tangent arriving at this key (`inf` makes a stepped segment).
    pub in_slope: f32,
    /// `outSlope`: tangent leaving this key (`inf` makes a stepped segment).
    pub out_slope: f32,
    /// `inWeight` (weighted tangents; `1/3` is the unweighted default).
    pub in_weight: f32,
    /// `outWeight`.
    pub out_weight: f32,
    /// `weightedMode`, absent in older serialized versions.
    pub weighted_mode: Option<i32>,
    /// Fields not modelled above.
    pub rest: Residual,
}

const KEYFRAME_MODELLED: &[&str] = &[
    "time",
    "value",
    "inSlope",
    "outSlope",
    "inWeight",
    "outWeight",
    "weightedMode",
];

impl Model for Keyframe {
    fn from_val(v: &Val) -> Result<Keyframe> {
        Ok(Keyframe {
            time: opt_f32(v, "time")?.unwrap_or(0.0),
            value: opt_f32(v, "value")?.unwrap_or(0.0),
            in_slope: opt_f32(v, "inSlope")?.unwrap_or(0.0),
            out_slope: opt_f32(v, "outSlope")?.unwrap_or(0.0),
            in_weight: opt_f32(v, "inWeight")?.unwrap_or(1.0 / 3.0),
            out_weight: opt_f32(v, "outWeight")?.unwrap_or(1.0 / 3.0),
            weighted_mode: opt_i32(v, "weightedMode")?,
            rest: Residual::split(v, KEYFRAME_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = vec![
            ("time", Val::F32(self.time)),
            ("value", Val::F32(self.value)),
            ("inSlope", Val::F32(self.in_slope)),
            ("outSlope", Val::F32(self.out_slope)),
        ];
        if self.rest.should_emit("inWeight") {
            modelled.push(("inWeight", Val::F32(self.in_weight)));
        }
        if self.rest.should_emit("outWeight") {
            modelled.push(("outWeight", Val::F32(self.out_weight)));
        }
        if let Some(mode) = self.weighted_mode {
            modelled.push(("weightedMode", i(mode)));
        }
        self.rest.assemble(modelled)
    }
}

/// A typed serialized `AnimationCurve`.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimationCurve {
    /// `m_Curve`: the keyframes, in time order as serialized.
    pub keys: Vec<Keyframe>,
    /// `m_PreInfinity`: one of [`wrap_mode`] for times before the first key.
    pub pre_infinity: i32,
    /// `m_PostInfinity`: one of [`wrap_mode`] for times after the last key.
    pub post_infinity: i32,
    /// `m_RotationOrder`, absent in older serialized versions.
    pub rotation_order: Option<i32>,
    /// Fields not modelled above.
    pub rest: Residual,
}

const CURVE_MODELLED: &[&str] = &[
    "m_Curve",
    "m_PreInfinity",
    "m_PostInfinity",
    "m_RotationOrder",
];

impl Default for AnimationCurve {
    /// The constant-1 curve Unity uses as a default width curve.
    fn default() -> AnimationCurve {
        AnimationCurve::constant(1.0)
    }
}

impl AnimationCurve {
    /// A curve holding `value` at both ends of `0..=1`.
    pub fn constant(value: f32) -> AnimationCurve {
        let key = |time: f32| Keyframe {
            time,
            value,
            in_slope: 0.0,
            out_slope: 0.0,
            in_weight: 1.0 / 3.0,
            out_weight: 1.0 / 3.0,
            weighted_mode: None,
            rest: Residual::default(),
        };
        AnimationCurve {
            keys: vec![key(0.0), key(1.0)],
            pre_infinity: wrap_mode::CLAMP,
            post_infinity: wrap_mode::CLAMP,
            rotation_order: None,
            rest: Residual::default(),
        }
    }

    /// Evaluate the curve at `time`, honouring the wrap modes outside the key
    /// range and stepped segments (infinite tangents) inside it. An empty curve
    /// evaluates to 0, which is what a width curve with no keys draws as.
    pub fn evaluate(&self, time: f32) -> f32 {
        let (first, last) = match (self.keys.first(), self.keys.last()) {
            (Some(f), Some(l)) => (f, l),
            _ => return 0.0,
        };
        if self.keys.len() == 1 {
            return first.value;
        }
        let span = last.time - first.time;
        let mut t = time;
        if t < first.time {
            t = wrap_time(t, first.time, span, self.pre_infinity);
        } else if t > last.time {
            t = wrap_time(t, first.time, span, self.post_infinity);
        }
        if t <= first.time {
            return first.value;
        }
        if t >= last.time {
            return last.value;
        }
        // The segment containing t (keys are few; a linear scan is the cheap path).
        let mut seg = 0;
        while seg + 1 < self.keys.len() && self.keys[seg + 1].time < t {
            seg += 1;
        }
        let (a, b) = (&self.keys[seg], &self.keys[seg + 1]);
        let dt = b.time - a.time;
        if dt <= 0.0 {
            return b.value;
        }
        if !a.out_slope.is_finite() || !b.in_slope.is_finite() {
            // A stepped segment holds the left value until the right key.
            return a.value;
        }
        // Cubic Hermite with the tangents scaled by the segment length, which is
        // Unity's unweighted evaluation; weighted tangents approximate to this.
        let u = (t - a.time) / dt;
        let u2 = u * u;
        let u3 = u2 * u;
        let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
        let h10 = u3 - 2.0 * u2 + u;
        let h01 = -2.0 * u3 + 3.0 * u2;
        let h11 = u3 - u2;
        h00 * a.value + h10 * dt * a.out_slope + h01 * b.value + h11 * dt * b.in_slope
    }
}

fn wrap_time(t: f32, start: f32, span: f32, mode: i32) -> f32 {
    if span <= 0.0 {
        return start;
    }
    match mode {
        wrap_mode::LOOP => start + (t - start).rem_euclid(span),
        wrap_mode::PING_PONG => {
            let phase = (t - start).rem_euclid(2.0 * span);
            start
                + if phase <= span {
                    phase
                } else {
                    2.0 * span - phase
                }
        }
        _ => t.clamp(start, start + span),
    }
}

impl Model for AnimationCurve {
    fn from_val(v: &Val) -> Result<AnimationCurve> {
        Ok(AnimationCurve {
            keys: if v.get("m_Curve").is_some() {
                get_models(v, "m_Curve")?
            } else {
                Vec::new()
            },
            pre_infinity: opt_i32(v, "m_PreInfinity")?.unwrap_or(wrap_mode::CLAMP),
            post_infinity: opt_i32(v, "m_PostInfinity")?.unwrap_or(wrap_mode::CLAMP),
            rotation_order: opt_i32(v, "m_RotationOrder")?,
            rest: Residual::split(v, CURVE_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = vec![
            ("m_Curve", models_val(&self.keys)),
            ("m_PreInfinity", i(self.pre_infinity)),
            ("m_PostInfinity", i(self.post_infinity)),
        ];
        if let Some(order) = self.rotation_order {
            modelled.push(("m_RotationOrder", i(order)));
        }
        self.rest.assemble(modelled)
    }
}

/// The `GradientMode` values serialized into `m_Mode`.
pub mod gradient_mode {
    /// Keys blend smoothly into each other.
    pub const BLEND: i32 = 0;
    /// Each key holds until the next one (a stepped gradient).
    pub const FIXED: i32 = 1;
}

/// A typed serialized `Gradient`: colour and alpha keys over `0..=1`, kept as
/// `(time, value)` pairs in serialized order (at most eight of each).
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    /// Colour keys (`key0..key7` with `ctime0..ctime7`); the alpha of each
    /// stored colour is unused, alpha lives in [`Self::alpha_keys`].
    pub color_keys: Vec<(f32, Color)>,
    /// Alpha keys (`atime0..atime7` against the matching `keyN` alpha in older
    /// forms, stored here as plain values).
    pub alpha_keys: Vec<(f32, f32)>,
    /// `m_Mode`: one of [`gradient_mode`].
    pub mode: i32,
    /// `m_ColorSpace`, absent in older serialized versions (0 = gamma, 1 = linear).
    pub color_space: Option<i32>,
    /// Fields not modelled above.
    pub rest: Residual,
}

impl Default for Gradient {
    /// The white-to-white gradient Unity defaults a line/trail to.
    fn default() -> Gradient {
        let white = Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        Gradient {
            color_keys: vec![(0.0, white), (1.0, white)],
            alpha_keys: vec![(0.0, 1.0), (1.0, 1.0)],
            mode: gradient_mode::BLEND,
            color_space: None,
            rest: Residual::default(),
        }
    }
}

impl Gradient {
    /// Evaluate at `t` (clamped to `0..=1`) as linear-ish RGBA: colour keys and
    /// alpha keys interpolate independently, as Unity evaluates them. In
    /// [`gradient_mode::FIXED`] each key holds until the next.
    pub fn evaluate(&self, t: f32) -> [f32; 4] {
        let t = t.clamp(0.0, 1.0);
        let rgb = sample_keys(&self.color_keys, t, self.mode, |c| [c.r, c.g, c.b]);
        let a = sample_keys(&self.alpha_keys, t, self.mode, |a| [*a]);
        [rgb[0], rgb[1], rgb[2], a[0]]
    }
}

fn sample_keys<T: Copy, const N: usize>(
    keys: &[(f32, T)],
    t: f32,
    mode: i32,
    pick: impl Fn(&T) -> [f32; N],
) -> [f32; N] {
    let (first, last) = match (keys.first(), keys.last()) {
        (Some(f), Some(l)) => (f, l),
        _ => return [1.0; N],
    };
    if t <= first.0 || keys.len() == 1 {
        return pick(&first.1);
    }
    if t >= last.0 {
        return pick(&last.1);
    }
    let mut seg = 0;
    while seg + 1 < keys.len() && keys[seg + 1].0 < t {
        seg += 1;
    }
    let (a, b) = (&keys[seg], &keys[seg + 1]);
    if mode == gradient_mode::FIXED {
        return pick(&a.1);
    }
    let span = b.0 - a.0;
    let u = if span > 0.0 { (t - a.0) / span } else { 1.0 };
    let (va, vb) = (pick(&a.1), pick(&b.1));
    let mut out = [0.0; N];
    for k in 0..N {
        out[k] = va[k] + (vb[k] - va[k]) * u;
    }
    out
}

const GRADIENT_MODELLED: &[&str] = &[
    "key0",
    "key1",
    "key2",
    "key3",
    "key4",
    "key5",
    "key6",
    "key7",
    "ctime0",
    "ctime1",
    "ctime2",
    "ctime3",
    "ctime4",
    "ctime5",
    "ctime6",
    "ctime7",
    "atime0",
    "atime1",
    "atime2",
    "atime3",
    "atime4",
    "atime5",
    "atime6",
    "atime7",
    "m_Mode",
    "m_NumColorKeys",
    "m_NumAlphaKeys",
    "m_ColorSpace",
];

/// A serialized gradient key time: `0..=65535` over `0..=1` in the binary form,
/// already normalized in some text forms; accept either.
fn key_time(v: &Val, name: &str) -> Result<Option<f32>> {
    Ok(opt_f32(v, name)?.map(|raw| if raw > 1.0 { raw / 65535.0 } else { raw }))
}

impl Model for Gradient {
    fn from_val(v: &Val) -> Result<Gradient> {
        let mut colors: Vec<Color> = Vec::new();
        for n in 0..8 {
            match crate::fields::opt_model::<Color>(v, &format!("key{n}"))? {
                Some(c) => colors.push(c),
                None => break,
            }
        }
        let num_color = opt_i32(v, "m_NumColorKeys")?
            .map(|n| (n.max(0) as usize).min(colors.len()))
            .unwrap_or(colors.len());
        let num_alpha = opt_i32(v, "m_NumAlphaKeys")?
            .map(|n| (n.max(0) as usize).min(colors.len()))
            .unwrap_or(colors.len());
        let mut color_keys = Vec::new();
        for (n, color) in colors.iter().take(num_color).enumerate() {
            let t = key_time(v, &format!("ctime{n}"))?.unwrap_or(0.0);
            color_keys.push((t, *color));
        }
        let mut alpha_keys = Vec::new();
        for (n, color) in colors.iter().take(num_alpha).enumerate() {
            let t = key_time(v, &format!("atime{n}"))?.unwrap_or(0.0);
            alpha_keys.push((t, color.a));
        }
        Ok(Gradient {
            color_keys,
            alpha_keys,
            mode: opt_i32(v, "m_Mode")?.unwrap_or(gradient_mode::BLEND),
            color_space: opt_i32(v, "m_ColorSpace")?,
            rest: Residual::split(v, GRADIENT_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        // Unity always writes eight key slots; slots past the used keys repeat
        // the last one so a re-read with the counts dropped still ends there.
        let mut modelled: Vec<(String, Val)> = Vec::new();
        let last_color = self.color_keys.last().map(|(_, c)| *c).unwrap_or(Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        });
        for n in 0..8 {
            let mut color = self
                .color_keys
                .get(n)
                .map(|(_, c)| *c)
                .unwrap_or(last_color);
            if let Some((_, a)) = self.alpha_keys.get(n) {
                color.a = *a;
            } else if let Some((_, a)) = self.alpha_keys.last() {
                color.a = *a;
            }
            modelled.push((format!("key{n}"), color.to_val()));
        }
        for n in 0..8 {
            let t = self
                .color_keys
                .get(n)
                .map(|(t, _)| *t)
                .unwrap_or_else(|| self.color_keys.last().map(|(t, _)| *t).unwrap_or(1.0));
            modelled.push((format!("ctime{n}"), i((t.clamp(0.0, 1.0) * 65535.0) as i64)));
        }
        for n in 0..8 {
            let t = self
                .alpha_keys
                .get(n)
                .map(|(t, _)| *t)
                .unwrap_or_else(|| self.alpha_keys.last().map(|(t, _)| *t).unwrap_or(1.0));
            modelled.push((format!("atime{n}"), i((t.clamp(0.0, 1.0) * 65535.0) as i64)));
        }
        modelled.push(("m_Mode".to_string(), i(self.mode)));
        modelled.push((
            "m_NumColorKeys".to_string(),
            i(self.color_keys.len() as i64),
        ));
        modelled.push((
            "m_NumAlphaKeys".to_string(),
            i(self.alpha_keys.len() as i64),
        ));
        if let Some(space) = self.color_space {
            modelled.push(("m_ColorSpace".to_string(), i(space)));
        }
        // Residual::assemble takes &str names; the generated names live in
        // `modelled`, so rebuild through obj() after ordering by the residual.
        let refs: Vec<(&str, Val)> = modelled
            .iter()
            .map(|(name, val)| (name.as_str(), val.clone()))
            .collect();
        let assembled = self.rest.assemble(refs);
        match assembled {
            Val::Obj(_) => assembled,
            other => other,
        }
    }
}

/// Build a gradient value from explicit keys (tests and constructors).
pub fn gradient_val(color_keys: &[(f32, Color)], alpha_keys: &[(f32, f32)], mode: i32) -> Val {
    Gradient {
        color_keys: color_keys.to_vec(),
        alpha_keys: alpha_keys.to_vec(),
        mode,
        color_space: None,
        rest: Residual::default(),
    }
    .to_val()
}

/// A struct value helper re-exported for the component modules' tests.
pub fn obj_val(fields: Vec<(&str, Val)>) -> Val {
    obj(fields)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(time: f32, value: f32, slope: f32) -> Keyframe {
        Keyframe {
            time,
            value,
            in_slope: slope,
            out_slope: slope,
            in_weight: 1.0 / 3.0,
            out_weight: 1.0 / 3.0,
            weighted_mode: None,
            rest: Residual::default(),
        }
    }

    #[test]
    fn curve_evaluates_hermite_and_clamps() {
        let curve = AnimationCurve {
            keys: vec![key(0.0, 0.0, 1.0), key(1.0, 1.0, 1.0)],
            ..AnimationCurve::constant(0.0)
        };
        assert_eq!(curve.evaluate(0.0), 0.0);
        assert_eq!(curve.evaluate(1.0), 1.0);
        assert!((curve.evaluate(0.5) - 0.5).abs() < 1e-6);
        assert_eq!(curve.evaluate(-3.0), 0.0);
        assert_eq!(curve.evaluate(3.0), 1.0);
        assert_eq!(AnimationCurve::default().evaluate(0.25), 1.0);
    }

    #[test]
    fn curve_wrap_modes_and_stepped_segments() {
        let mut curve = AnimationCurve {
            keys: vec![key(0.0, 0.0, 0.0), key(1.0, 2.0, 0.0)],
            ..AnimationCurve::constant(0.0)
        };
        curve.post_infinity = wrap_mode::LOOP;
        assert!((curve.evaluate(1.5) - curve.evaluate(0.5)).abs() < 1e-6);
        curve.post_infinity = wrap_mode::PING_PONG;
        assert!((curve.evaluate(1.5) - curve.evaluate(0.5)).abs() < 1e-6);

        let stepped = AnimationCurve {
            keys: vec![key(0.0, 1.0, f32::INFINITY), key(1.0, 3.0, f32::INFINITY)],
            ..AnimationCurve::constant(0.0)
        };
        assert_eq!(stepped.evaluate(0.99), 1.0);
        assert_eq!(stepped.evaluate(1.0), 3.0);
    }

    #[test]
    fn gradient_blends_colour_and_alpha_independently() {
        let red = Color {
            r: 1.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        };
        let blue = Color {
            r: 0.0,
            g: 0.0,
            b: 1.0,
            a: 0.0,
        };
        let gradient = Gradient {
            color_keys: vec![(0.0, red), (1.0, blue)],
            alpha_keys: vec![(0.0, 1.0), (0.5, 0.0), (1.0, 0.0)],
            mode: gradient_mode::BLEND,
            color_space: None,
            rest: Residual::default(),
        };
        let mid = gradient.evaluate(0.5);
        assert!((mid[0] - 0.5).abs() < 1e-6 && (mid[2] - 0.5).abs() < 1e-6);
        assert_eq!(mid[3], 0.0);
        assert_eq!(gradient.evaluate(-1.0), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(Gradient::default().evaluate(0.3), [1.0, 1.0, 1.0, 1.0]);

        let fixed = Gradient {
            mode: gradient_mode::FIXED,
            ..gradient.clone()
        };
        assert_eq!(fixed.evaluate(0.99)[0], 1.0);
    }

    #[test]
    fn curve_and_gradient_round_trip() {
        let curve = AnimationCurve {
            keys: vec![key(0.0, 0.5, 0.0), key(1.0, 0.0, -1.0)],
            rotation_order: Some(4),
            ..AnimationCurve::constant(0.0)
        };
        let back = AnimationCurve::from_val(&curve.to_val()).expect("curve re-parse");
        assert_eq!(back.keys.len(), 2);
        assert_eq!(back.rotation_order, Some(4));
        assert!((back.evaluate(0.0) - 0.5).abs() < 1e-6);

        let gradient = Gradient::default();
        let back = Gradient::from_val(&gradient.to_val()).expect("gradient re-parse");
        assert_eq!(back.color_keys.len(), 2);
        assert_eq!(back.alpha_keys.len(), 2);
        assert_eq!(back.evaluate(0.5), [1.0, 1.0, 1.0, 1.0]);
    }
}
