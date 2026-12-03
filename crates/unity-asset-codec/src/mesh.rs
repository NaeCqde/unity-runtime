//! The `Mesh` view the codec works on, built from the generic [`Val`] tree of a Mesh object.
//!
//! Only the buffers a caller rewrites are kept: the vertex channels, the raw vertex data
//! (`m_VertexData.m_DataSize`, all streams concatenated), the index buffer and the submeshes.
//! [`Mesh::patch_val`] writes changed buffers back into a `Val` that was read from the same object,
//! so everything else in the object (shapes, bind poses, bounds, ...) stays exactly as it was.

use anyhow::{anyhow, bail, Result};
use unity_asset_io::Val;

/// One entry of `m_VertexData.m_Channels`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Channel {
    pub stream: u8,
    pub offset: u8,
    pub format: u8,
    pub dimension: u8,
}

/// One entry of `m_SubMeshes` (the bounds are not needed).
#[derive(Clone, Debug)]
pub struct SubMesh {
    pub first_byte: u32,
    pub index_count: u32,
    pub topology: i32,
    pub base_vertex: u32,
    pub first_vertex: u32,
    pub vertex_count: u32,
}

/// A Mesh object, reduced to what the decoder reads.
#[derive(Clone, Debug)]
pub struct Mesh {
    /// Index of the SerializedFile inside the bundle.
    pub file: usize,
    pub path_id: i64,
    pub name: String,
    pub vertex_count: usize,
    pub channels: Vec<Channel>,
    /// `m_VertexData.m_DataSize`: all streams concatenated.
    pub data: Vec<u8>,
    pub index_format: i32,
    pub index_buffer: Vec<u8>,
    pub submeshes: Vec<SubMesh>,
}

fn field<'a>(v: &'a Val, path: &[&str]) -> Result<&'a Val> {
    v.dig(path)
        .ok_or_else(|| anyhow!("Mesh has no field {}", path.join(".")))
}

fn num(v: &Val, path: &[&str]) -> Result<i64> {
    field(v, path)?
        .as_i64()
        .ok_or_else(|| anyhow!("Mesh field {} is not a number", path.join(".")))
}

fn bytes_of(v: &Val, path: &[&str]) -> Result<Vec<u8>> {
    match field(v, path)? {
        Val::Bytes(b) | Val::Typeless(b) => Ok(b.clone()),
        Val::Arr(a) => a
            .iter()
            .map(|x| x.as_u32().map(|u| u as u8))
            .collect::<Option<Vec<u8>>>()
            .ok_or_else(|| anyhow!("Mesh field {} is not a byte array", path.join("."))),
        _ => bail!("Mesh field {} is not a byte buffer", path.join(".")),
    }
}

impl Mesh {
    /// Build the view from the `Val` of a Mesh object.
    pub fn from_val(file: usize, path_id: i64, v: &Val) -> Result<Mesh> {
        let name = field(v, &["m_Name"])?.as_str().unwrap_or("").to_string();
        let mut submeshes = Vec::new();
        for s in field(v, &["m_SubMeshes"])?.as_arr().unwrap_or(&[]) {
            submeshes.push(SubMesh {
                first_byte: num(s, &["firstByte"])? as u32,
                index_count: num(s, &["indexCount"])? as u32,
                topology: num(s, &["topology"])? as i32,
                base_vertex: num(s, &["baseVertex"])? as u32,
                first_vertex: num(s, &["firstVertex"])? as u32,
                vertex_count: num(s, &["vertexCount"])? as u32,
            });
        }
        let mut channels = Vec::new();
        for c in field(v, &["m_VertexData", "m_Channels"])?
            .as_arr()
            .unwrap_or(&[])
        {
            channels.push(Channel {
                stream: num(c, &["stream"])? as u8,
                offset: num(c, &["offset"])? as u8,
                format: num(c, &["format"])? as u8,
                dimension: num(c, &["dimension"])? as u8,
            });
        }
        Ok(Mesh {
            file,
            path_id,
            name,
            vertex_count: num(v, &["m_VertexData", "m_VertexCount"])? as u32 as usize,
            channels,
            data: bytes_of(v, &["m_VertexData", "m_DataSize"])?,
            index_format: num(v, &["m_IndexFormat"])? as i32,
            index_buffer: bytes_of(v, &["m_IndexBuffer"])?,
            submeshes,
        })
    }

    /// Write this mesh's vertex data and index buffer into `v` (a `Val` read from the same
    /// object). Everything else in `v` is left untouched; the buffer kinds (`Bytes` or
    /// `Typeless`) are preserved.
    pub fn patch_val(&self, v: &mut Val) -> Result<()> {
        set_bytes(v, &["m_VertexData", "m_DataSize"], &self.data)?;
        set_bytes(v, &["m_IndexBuffer"], &self.index_buffer)
    }

    /// Triangle indices of all submeshes with triangle topology (0), widened to u32.
    pub fn triangle_indices(&self) -> Vec<u32> {
        let w = if self.index_format == 0 { 2 } else { 4 };
        let mut out = Vec::new();
        let read = |i: usize| -> Option<u32> {
            let o = i * w;
            let b = self.index_buffer.get(o..o + w)?;
            Some(if w == 2 {
                u16::from_le_bytes([b[0], b[1]]) as u32
            } else {
                u32::from_le_bytes([b[0], b[1], b[2], b[3]])
            })
        };
        for sm in &self.submeshes {
            if sm.topology != 0 {
                continue;
            }
            let first = sm.first_byte as usize / w;
            for i in first..first + sm.index_count as usize {
                match read(i) {
                    Some(x) => out.push(x.wrapping_add(sm.base_vertex)),
                    None => break,
                }
            }
        }
        out
    }

    /// Per-stream (base, stride) computed from the declared channels (Unity layout:
    /// stream bases are 16-byte aligned). Returns None if the channels are inconsistent.
    pub fn declared_streams(&self) -> Option<Vec<(usize, usize)>> {
        let fmt_size = |f: u8| match f {
            0 => Some(4),
            1 => Some(2),
            2..=3 | 6..=7 => Some(1),
            4..=5 | 8..=9 => Some(2),
            10..=11 => Some(4),
            _ => None,
        };
        let nstreams = self
            .channels
            .iter()
            .filter(|c| c.dimension & 0xF != 0)
            .map(|c| c.stream as usize + 1)
            .max()?;
        let mut stride = vec![0usize; nstreams];
        for c in self.channels.iter().filter(|c| c.dimension & 0xF != 0) {
            let end = c.offset as usize + (c.dimension & 0xF) as usize * fmt_size(c.format)?;
            let s = &mut stride[c.stream as usize];
            *s = (*s).max(end);
        }
        let mut base = 0;
        let mut out = Vec::new();
        for s in stride {
            out.push((base, s));
            base = (base + s * self.vertex_count).div_ceil(16) * 16;
        }
        Some(out)
    }
}

fn set_bytes(v: &mut Val, path: &[&str], data: &[u8]) -> Result<()> {
    let (last, parents) = path.split_last().ok_or_else(|| anyhow!("empty path"))?;
    let mut cur = v;
    for name in parents {
        cur = match cur {
            Val::Obj(f) => f.iter_mut().find(|(n, _)| n == name).map(|(_, x)| x),
            _ => None,
        }
        .ok_or_else(|| anyhow!("Mesh has no field {}", path.join(".")))?;
    }
    let slot = match cur {
        Val::Obj(f) => f.iter_mut().find(|(n, _)| n == last).map(|(_, x)| x),
        _ => None,
    }
    .ok_or_else(|| anyhow!("Mesh has no field {}", path.join(".")))?;
    match slot {
        Val::Bytes(b) | Val::Typeless(b) => *b = data.to_vec(),
        Val::Arr(a) => *a = data.iter().map(|&x| Val::UInt(u64::from(x))).collect(),
        _ => bail!("Mesh field {} is not a byte buffer", path.join(".")),
    }
    Ok(())
}
