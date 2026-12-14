//! The `m_MuscleClip.m_Clip` payload of an `AnimationClip`: streamed, dense and constant
//! curve data (`StreamedClip`, `DenseClip`, `ConstantClip`).

use crate::fields::{
    f32s_val, field, get_f32, get_f32s, get_i32, get_model, get_u32, get_u32s, i, obj, u, u32s_val,
    Model, Residual,
};
use anyhow::Result;
use unity_asset_io::Val;

/// One key of a streamed frame: curve index and the four coefficients Unity stores.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StreamedKey {
    /// Curve index (into the binding table, see `AnimationClip::bindings`).
    pub curve: u32,
    /// Segment polynomial coefficients `[a, b, c, d]` as stored: the value
    /// `s` seconds after the key is `a s^3 + b s^2 + c s + d`, so `d` is the
    /// value at the key and `c` the outgoing slope.
    pub coeff: [f32; 4],
}

/// One streamed frame: a time and the keys that change at that time.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamedFrame {
    /// Time in seconds (the first frame is the `-inf`-like start marker).
    pub time: f32,
    /// The keys of this frame.
    pub keys: Vec<StreamedKey>,
}

/// `StreamedClip`: key frames packed as `u32` words.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamedClip {
    /// `curveCount`.
    pub curve_count: u32,
    /// `data`: the packed words.
    pub data: Vec<u32>,
    /// Fields not modelled above (`discreteCurveCount`).
    pub rest: Residual,
}

/// `DenseClip`: uniformly sampled curves.
#[derive(Clone, Debug, PartialEq)]
pub struct DenseClip {
    /// `m_FrameCount`.
    pub frame_count: i32,
    /// `m_CurveCount`.
    pub curve_count: u32,
    /// `m_SampleRate`.
    pub sample_rate: f32,
    /// `m_BeginTime`.
    pub begin_time: f32,
    /// `m_SampleArray`: `frameCount × curveCount` values.
    pub samples: Vec<f32>,
}

/// `ConstantClip`: curves with a single value.
#[derive(Clone, Debug, PartialEq)]
pub struct ConstantClip {
    /// `data`.
    pub data: Vec<f32>,
}

/// `m_MuscleClip.m_Clip`: the three curve stores.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    /// `m_StreamedClip`.
    pub streamed: StreamedClip,
    /// `m_DenseClip`.
    pub dense: DenseClip,
    /// `m_ConstantClip`.
    pub constant: ConstantClip,
    /// Fields of `data` not modelled above.
    pub rest: Residual,
}

impl StreamedClip {
    /// Unpack the frames. Fails when the words do not tile exactly.
    pub fn frames(&self) -> Result<Vec<StreamedFrame>> {
        let d = &self.data;
        let mut p = 0usize;
        let mut out = Vec::new();
        while p < d.len() {
            let time = f32::from_bits(d[p]);
            let n = *d
                .get(p + 1)
                .ok_or_else(|| anyhow::anyhow!("streamed clip truncated at word {p}"))?
                as usize;
            let end = p + 2 + n * 5;
            let words = d
                .get(p + 2..end)
                .ok_or_else(|| anyhow::anyhow!("streamed clip frame at word {p} overruns"))?;
            let keys = words
                .as_chunks::<5>()
                .0
                .iter()
                .map(|k| StreamedKey {
                    curve: k[0],
                    coeff: [
                        f32::from_bits(k[1]),
                        f32::from_bits(k[2]),
                        f32::from_bits(k[3]),
                        f32::from_bits(k[4]),
                    ],
                })
                .collect();
            out.push(StreamedFrame { time, keys });
            p = end;
        }
        Ok(out)
    }
}

impl Model for StreamedClip {
    fn from_val(v: &Val) -> Result<StreamedClip> {
        Ok(StreamedClip {
            curve_count: get_u32(v, "curveCount")?,
            data: get_u32s(v, "data")?,
            rest: Residual::split(v, &["curveCount", "data"])?,
        })
    }
    fn to_val(&self) -> Val {
        self.rest.assemble(vec![
            ("curveCount", u(self.curve_count)),
            ("data", u32s_val(&self.data)),
        ])
    }
}

impl Model for DenseClip {
    fn from_val(v: &Val) -> Result<DenseClip> {
        Ok(DenseClip {
            frame_count: get_i32(v, "m_FrameCount")?,
            curve_count: get_u32(v, "m_CurveCount")?,
            sample_rate: get_f32(v, "m_SampleRate")?,
            begin_time: get_f32(v, "m_BeginTime")?,
            samples: get_f32s(v, "m_SampleArray")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("m_FrameCount", i(self.frame_count)),
            ("m_CurveCount", u(self.curve_count)),
            ("m_SampleRate", Val::F32(self.sample_rate)),
            ("m_BeginTime", Val::F32(self.begin_time)),
            ("m_SampleArray", f32s_val(&self.samples)),
        ])
    }
}

impl Model for ConstantClip {
    fn from_val(v: &Val) -> Result<ConstantClip> {
        Ok(ConstantClip {
            data: get_f32s(v, "data")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![("data", f32s_val(&self.data))])
    }
}

const CLIP: &[&str] = &["m_StreamedClip", "m_DenseClip", "m_ConstantClip"];

impl Model for Clip {
    /// Reads the `m_Clip` struct (`{ data: { m_StreamedClip, ... } }`).
    fn from_val(v: &Val) -> Result<Clip> {
        let d = field(v, "data")?;
        Ok(Clip {
            streamed: get_model(d, "m_StreamedClip")?,
            dense: get_model(d, "m_DenseClip")?,
            constant: get_model(d, "m_ConstantClip")?,
            rest: Residual::split(d, CLIP)?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![(
            "data",
            self.rest.assemble(vec![
                ("m_StreamedClip", self.streamed.to_val()),
                ("m_DenseClip", self.dense.to_val()),
                ("m_ConstantClip", self.constant.to_val()),
            ]),
        )])
    }
}

/// One key of a [`SampledCurve`]: the cubic polynomial of the segment that
/// starts at `time`, `coeff[0] s^3 + coeff[1] s^2 + coeff[2] s + coeff[3]`
/// with `s` the time since the key. `coeff[3]` is the value at the key and
/// `coeff[2]` its outgoing slope; a segment whose upper coefficients are all
/// zero holds its value until the next key (a stepped segment).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CurveKey {
    /// Key time in seconds.
    pub time: f32,
    /// Polynomial coefficients `[a, b, c, d]` as above.
    pub coeff: [f32; 4],
}

impl CurveKey {
    /// A key holding `value` flat from `time` on.
    pub fn constant(time: f32, value: f32) -> CurveKey {
        CurveKey {
            time,
            coeff: [0.0, 0.0, 0.0, value],
        }
    }

    /// The segment's value at time `t` (at or after [`Self::time`]).
    /// Evaluated in double precision: short segments carry huge coefficients
    /// that cancel.
    pub fn value_at(&self, t: f32) -> f32 {
        let s = f64::from(t - self.time);
        let [a, b, c, d] = self.coeff.map(f64::from);
        (((a * s + b) * s + c) * s + d) as f32
    }
}

/// One curve of a clip read into a uniform shape, whichever store it came
/// from: the streamed keys as stored, the dense samples as linear segments,
/// or a constant as [`Self::initial`] with no keys.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SampledCurve {
    /// The value before the first key (the streamed clip's leading frame, or
    /// the constant value). `None` reads as the first key's value.
    pub initial: Option<f32>,
    /// Keys in ascending time order.
    pub keys: Vec<CurveKey>,
}

impl SampledCurve {
    /// The curve's value at time `t`. Before the first key this is
    /// [`Self::initial`]; after the last key the last segment's polynomial
    /// continues (flat for dense and constant curves, and for the final key
    /// Unity bakes at a clip's stop time).
    pub fn value(&self, t: f32) -> f32 {
        let n = self.keys.partition_point(|k| k.time <= t);
        match n.checked_sub(1) {
            Some(i) => self.keys[i].value_at(t),
            None => self
                .initial
                .unwrap_or_else(|| self.keys.first().map_or(0.0, |k| k.coeff[3])),
        }
    }

    /// Whether the curve holds one value for its whole range.
    pub fn is_constant(&self) -> bool {
        self.keys.iter().all(|k| k.coeff[..3] == [0.0, 0.0, 0.0])
            && self.keys.windows(2).all(|w| w[0].coeff[3] == w[1].coeff[3])
    }
}

impl Clip {
    /// How many curves the three stores hold together. Curves are numbered
    /// consecutively across the stores — streamed first, then dense, then
    /// constant — and the clip's bindings own consecutive runs of them in
    /// binding order (see `AnimationClip::curve_ranges`).
    pub fn curve_count(&self) -> usize {
        self.streamed.curve_count as usize
            + self.dense.curve_count as usize
            + self.constant.data.len()
    }

    /// Every curve in curve-index order, read into [`SampledCurve`]s.
    /// Fails when the streamed words do not tile exactly; a dense store
    /// whose samples run short is clamped to the frames it does hold.
    pub fn curves(&self) -> Result<Vec<SampledCurve>> {
        let n_stream = self.streamed.curve_count as usize;
        let n_dense = self.dense.curve_count as usize;
        let mut out = vec![SampledCurve::default(); self.curve_count()];

        for frame in self.streamed.frames()? {
            for key in frame.keys {
                let Some(curve) = out.get_mut(key.curve as usize) else {
                    continue;
                };
                if frame.time <= f32::MIN {
                    // The leading frame holds the value before the first key.
                    curve.initial = Some(key.coeff[3]);
                } else if frame.time.is_finite() {
                    curve.keys.push(CurveKey {
                        time: frame.time,
                        coeff: key.coeff,
                    });
                }
            }
        }

        let dense = &self.dense;
        if n_dense > 0 && dense.sample_rate > 0.0 {
            let frames =
                (dense.frame_count.max(0) as usize).min(dense.samples.len() / n_dense.max(1));
            for c in 0..n_dense {
                let curve = &mut out[n_stream + c];
                for f in 0..frames {
                    let value = dense.samples[f * n_dense + c];
                    let slope = if f + 1 < frames {
                        (dense.samples[(f + 1) * n_dense + c] - value) * dense.sample_rate
                    } else {
                        0.0
                    };
                    curve.keys.push(CurveKey {
                        time: dense.begin_time + f as f32 / dense.sample_rate,
                        coeff: [0.0, 0.0, slope, value],
                    });
                }
            }
        }

        for (i, &value) in self.constant.data.iter().enumerate() {
            out[n_stream + n_dense + i].initial = Some(value);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip() -> Clip {
        // One streamed curve (0 -> 100 over 1s, smooth), one dense curve
        // (0, 50, 100 at 2 Hz), one constant (42).
        let word = f32::to_bits;
        let mut data = Vec::new();
        // Leading frame: initial value 0.
        data.extend([
            word(f32::MIN),
            1,
            0,
            word(0.0),
            word(0.0),
            word(0.0),
            word(0.0),
        ]);
        // Key at t=0: value 0, slope 0, rising to 100 at t=1 with slope 0:
        // -200 s^3 + 300 s^2.
        data.extend([
            word(0.0),
            1,
            0,
            word(-200.0),
            word(300.0),
            word(0.0),
            word(0.0),
        ]);
        // Key at t=1: flat at 100.
        data.extend([
            word(1.0),
            1,
            0,
            word(0.0),
            word(0.0),
            word(0.0),
            word(100.0),
        ]);
        Clip {
            streamed: StreamedClip {
                curve_count: 1,
                data,
                rest: Residual::default(),
            },
            dense: DenseClip {
                frame_count: 3,
                curve_count: 1,
                sample_rate: 2.0,
                begin_time: 0.0,
                samples: vec![0.0, 50.0, 100.0],
            },
            constant: ConstantClip { data: vec![42.0] },
            rest: Residual::default(),
        }
    }

    #[test]
    fn curves_read_all_three_stores_in_index_order() {
        let clip = clip();
        assert_eq!(clip.curve_count(), 3);
        let curves = clip.curves().unwrap();
        assert_eq!(curves.len(), 3);
        // Streamed: smoothstep 0 -> 100.
        assert_eq!(curves[0].value(-1.0), 0.0);
        assert_eq!(curves[0].value(0.0), 0.0);
        assert!((curves[0].value(0.5) - 50.0).abs() < 1e-4);
        assert_eq!(curves[0].value(1.0), 100.0);
        assert_eq!(curves[0].value(2.0), 100.0);
        // Dense: linear between the 2 Hz samples, flat after the last.
        assert_eq!(curves[1].value(0.25), 25.0);
        assert_eq!(curves[1].value(0.75), 75.0);
        assert_eq!(curves[1].value(9.0), 100.0);
        // Constant.
        assert_eq!(curves[2].value(0.0), 42.0);
        assert_eq!(curves[2].value(9.0), 42.0);
        assert!(curves[2].is_constant());
        assert!(!curves[0].is_constant());
    }

    #[test]
    fn stepped_segment_holds_until_the_next_key() {
        let curve = SampledCurve {
            initial: Some(0.0),
            keys: vec![CurveKey::constant(0.0, 0.0), CurveKey::constant(0.5, 100.0)],
        };
        assert_eq!(curve.value(0.49), 0.0);
        assert_eq!(curve.value(0.5), 100.0);
    }
}
