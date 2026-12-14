//! [`Model`] impls for the small value types shared by every class: vectors, quaternions,
//! matrices, colours, bounds and `PPtr`.

use crate::fields::{get_f32, get_model, obj, Model};
use crate::math::{Mat4, Quat, Vec2, Vec3, Vec4};
use anyhow::{anyhow, Result};
use unity_asset_io::Val;

/// A typed `PPtr<T>`: a reference to another object by file index and path id.
///
/// `file_id == 0` means "the same SerializedFile"; `n > 0` is `externals[n - 1]`.
/// `path_id == 0` is the null reference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PPtr {
    /// `m_FileID`.
    pub file_id: i32,
    /// `m_PathID`.
    pub path_id: i64,
}

/// An RGBA colour (`ColorRGBA`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    /// Red.
    pub r: f32,
    /// Green.
    pub g: f32,
    /// Blue.
    pub b: f32,
    /// Alpha.
    pub a: f32,
}

/// A 2D rectangle (`Rectf`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    /// X origin.
    pub x: f32,
    /// Y origin.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

/// An axis-aligned box as centre + half extents (`AABB`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    /// `m_Center`.
    pub center: Vec3,
    /// `m_Extent`.
    pub extent: Vec3,
}

/// An axis-aligned box as min/max corners (`MinMaxAABB`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MinMaxAabb {
    /// `m_Min`.
    pub min: Vec3,
    /// `m_Max`.
    pub max: Vec3,
}

impl PPtr {
    /// `true` for the null reference.
    pub fn is_null(&self) -> bool {
        self.path_id == 0
    }
}

impl Model for PPtr {
    fn from_val(v: &Val) -> Result<PPtr> {
        let (f, p) = v.pptr().ok_or_else(|| anyhow!("not a PPtr"))?;
        Ok(PPtr {
            file_id: f as i32,
            path_id: p,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("m_FileID", Val::Int(i64::from(self.file_id))),
            ("m_PathID", Val::Int(self.path_id)),
        ])
    }
}

impl Model for Vec2 {
    fn from_val(v: &Val) -> Result<Vec2> {
        Ok(Vec2::new(get_f32(v, "x")?, get_f32(v, "y")?))
    }
    fn to_val(&self) -> Val {
        obj(vec![("x", Val::F32(self.x)), ("y", Val::F32(self.y))])
    }
}

impl Model for Vec3 {
    fn from_val(v: &Val) -> Result<Vec3> {
        Ok(Vec3::new(
            get_f32(v, "x")?,
            get_f32(v, "y")?,
            get_f32(v, "z")?,
        ))
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("x", Val::F32(self.x)),
            ("y", Val::F32(self.y)),
            ("z", Val::F32(self.z)),
        ])
    }
}

impl Model for Vec4 {
    fn from_val(v: &Val) -> Result<Vec4> {
        Ok(Vec4::new(
            get_f32(v, "x")?,
            get_f32(v, "y")?,
            get_f32(v, "z")?,
            get_f32(v, "w")?,
        ))
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("x", Val::F32(self.x)),
            ("y", Val::F32(self.y)),
            ("z", Val::F32(self.z)),
            ("w", Val::F32(self.w)),
        ])
    }
}

impl Model for Quat {
    fn from_val(v: &Val) -> Result<Quat> {
        Ok(Quat::new(
            get_f32(v, "x")?,
            get_f32(v, "y")?,
            get_f32(v, "z")?,
            get_f32(v, "w")?,
        ))
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("x", Val::F32(self.x)),
            ("y", Val::F32(self.y)),
            ("z", Val::F32(self.z)),
            ("w", Val::F32(self.w)),
        ])
    }
}

impl Model for Color {
    fn from_val(v: &Val) -> Result<Color> {
        Ok(Color {
            r: get_f32(v, "r")?,
            g: get_f32(v, "g")?,
            b: get_f32(v, "b")?,
            a: get_f32(v, "a")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("r", Val::F32(self.r)),
            ("g", Val::F32(self.g)),
            ("b", Val::F32(self.b)),
            ("a", Val::F32(self.a)),
        ])
    }
}

impl Model for Rect {
    fn from_val(v: &Val) -> Result<Rect> {
        Ok(Rect {
            x: get_f32(v, "x")?,
            y: get_f32(v, "y")?,
            width: get_f32(v, "width")?,
            height: get_f32(v, "height")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("x", Val::F32(self.x)),
            ("y", Val::F32(self.y)),
            ("width", Val::F32(self.width)),
            ("height", Val::F32(self.height)),
        ])
    }
}

impl Model for Aabb {
    fn from_val(v: &Val) -> Result<Aabb> {
        Ok(Aabb {
            center: get_model(v, "m_Center")?,
            extent: get_model(v, "m_Extent")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("m_Center", self.center.to_val()),
            ("m_Extent", self.extent.to_val()),
        ])
    }
}

impl Model for MinMaxAabb {
    fn from_val(v: &Val) -> Result<MinMaxAabb> {
        Ok(MinMaxAabb {
            min: get_model(v, "m_Min")?,
            max: get_model(v, "m_Max")?,
        })
    }
    fn to_val(&self) -> Val {
        obj(vec![
            ("m_Min", self.min.to_val()),
            ("m_Max", self.max.to_val()),
        ])
    }
}

/// Field names of `Matrix4x4f` in row-major order (`e{row}{col}`).
const MAT_FIELDS: [&str; 16] = [
    "e00", "e01", "e02", "e03", "e10", "e11", "e12", "e13", "e20", "e21", "e22", "e23", "e30",
    "e31", "e32", "e33",
];

impl Model for Mat4 {
    fn from_val(v: &Val) -> Result<Mat4> {
        let mut m = Mat4::IDENTITY;
        for (idx, name) in MAT_FIELDS.iter().enumerate() {
            m.set(idx / 4, idx % 4, get_f32(v, name)?);
        }
        Ok(m)
    }
    fn to_val(&self) -> Val {
        Val::Obj(
            MAT_FIELDS
                .iter()
                .enumerate()
                .map(|(idx, name)| ((*name).to_owned(), Val::F32(self.at(idx / 4, idx % 4))))
                .collect(),
        )
    }
}

/// Read an optional `PPtr` field (`None` when the field is absent).
pub fn opt_pptr(v: &Val, name: &str) -> Result<Option<PPtr>> {
    match v.get(name) {
        Some(p) => Ok(Some(PPtr::from_val(p)?)),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vec4_and_rect_round_trip() {
        let v4 = Vec4::new(1.5, -2.5, 3.0, 4.25);
        let val = v4.to_val();
        assert_eq!(Vec4::from_val(&val).expect("Vec4"), v4);
        assert!(val.identical(&Vec4::from_val(&val).unwrap().to_val()));

        let rect = Rect {
            x: 10.0,
            y: 20.0,
            width: 320.0,
            height: 240.0,
        };
        let rval = rect.to_val();
        assert_eq!(Rect::from_val(&rval).expect("Rect"), rect);
        assert!(rval.identical(&Rect::from_val(&rval).unwrap().to_val()));
    }
}
