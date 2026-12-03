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
    /// Hermite coefficients `[out slope, coeff 1, coeff 2, value]` as stored.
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
