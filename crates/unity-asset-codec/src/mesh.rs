//! The `Mesh` view the codec works on, built from the generic [`Val`] tree of a Mesh object.
//!
//! Only the buffers a caller rewrites are kept: the vertex channels, the raw vertex data
//! (`m_VertexData.m_DataSize`, all streams concatenated), the index buffer and the submeshes.
//! [`Mesh::patch_val`] writes changed buffers back into a `Val` that was read from the same object,
//! so everything else in the object (shapes, bind poses, bounds, ...) stays exactly as it was.

use anyhow::{anyhow, bail, Result};
use unity_asset_io::{Reader, Val};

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

fn count(r: &mut Reader<'_>) -> Result<usize> {
    let n = r.i32()?;
    // Reject negative counts and counts larger than the whole body: a body is untrusted and
    // a count only scales allocations and loop lengths, so it must never exceed the input.
    if n < 0 || n as usize > r.len() {
        bail!("implausible count {n}");
    }
    Ok(n as usize)
}

/// Unity "aligned string": i32 length, bytes, align 4.
fn astr(r: &mut Reader<'_>) -> Result<String> {
    let n = count(r)?;
    let s = String::from_utf8_lossy(r.take(n)?).into_owned();
    r.align(4);
    Ok(s)
}

fn skip_array(r: &mut Reader<'_>, elem: usize) -> Result<()> {
    let n = count(r)?;
    r.skip(n.checked_mul(elem).ok_or_else(|| anyhow!("overflow"))?)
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

    /// Build the view from a Mesh object's raw body, walking Unity's fixed field order.
    ///
    /// Use this when the bundle carries no type tree (a VRChat upload, for example), where
    /// [`Mesh::from_val`] has nothing to walk. The order below is the one Unity writes for
    /// `Mesh` up to and including `m_VertexData.m_DataSize`.
    pub fn from_bytes(file: usize, path_id: i64, body: &[u8]) -> Result<Mesh> {
        let mut r = Reader::new(body);
        let name = astr(&mut r)?;
        let nsub = count(&mut r)?;
        // A submesh takes at least 48 bytes, so the body bounds the useful capacity too.
        let mut submeshes = Vec::with_capacity(nsub.min(r.remaining() / 48));
        for _ in 0..nsub {
            let first_byte = r.u32()?;
            let index_count = r.u32()?;
            let topology = r.i32()?;
            let base_vertex = r.u32()?;
            let first_vertex = r.u32()?;
            let vertex_count = r.u32()?;
            r.skip(24)?; // local AABB
            submeshes.push(SubMesh {
                first_byte,
                index_count,
                topology,
                base_vertex,
                first_vertex,
                vertex_count,
            });
        }
        skip_array(&mut r, 40)?; // m_Shapes.m_Vertices
        skip_array(&mut r, 12)?; // m_Shapes.m_Shapes
        for _ in 0..count(&mut r)? {
            astr(&mut r)?;
            r.skip(12)?; // nameHash, frameIndex, frameCount
        }
        skip_array(&mut r, 4)?; // m_Shapes.m_FullWeights
        skip_array(&mut r, 64)?; // m_BindPose
        skip_array(&mut r, 4)?; // m_BoneNameHashes
        r.skip(4)?; // m_RootBoneNameHash
        skip_array(&mut r, 24)?; // m_BonesAABB
        skip_array(&mut r, 4)?; // m_VariableBoneCountWeights.m_Data
        r.skip(4)?; // m_MeshCompression, m_IsReadable, m_KeepVertices, m_KeepIndices
        let index_format = r.i32()?;
        let n = count(&mut r)?;
        let index_buffer = r.take(n)?.to_vec();
        r.align(4);
        let vertex_count = r.u32()? as usize;
        let nch = count(&mut r)?;
        // A channel takes 4 bytes, so the body bounds the useful capacity too.
        let mut channels = Vec::with_capacity(nch.min(r.remaining() / 4));
        for _ in 0..nch {
            let b = r.take(4)?;
            channels.push(Channel {
                stream: b[0],
                offset: b[1],
                format: b[2],
                dimension: b[3],
            });
        }
        let n = count(&mut r)?;
        let data = r.take(n)?.to_vec();
        Ok(Mesh {
            file,
            path_id,
            name,
            vertex_count,
            channels,
            data,
            index_format,
            index_buffer,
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The shortest body `from_bytes` accepts: an empty name and every list empty.
    fn empty_body() -> Vec<u8> {
        vec![0u8; 68]
    }

    #[test]
    fn reads_an_empty_mesh() {
        let m = Mesh::from_bytes(0, 1, &empty_body()).expect("empty mesh");
        assert_eq!(m.name, "");
        assert_eq!(m.vertex_count, 0);
        assert_eq!(m.index_format, 0);
        assert!(m.submeshes.is_empty());
        assert!(m.channels.is_empty());
        assert!(m.data.is_empty());
        assert!(m.index_buffer.is_empty());
    }

    #[test]
    fn rejects_a_runaway_submesh_count() {
        let mut body = vec![0u8; 4]; // empty name
        body.extend_from_slice(&0x7fff_ffffi32.to_le_bytes());
        assert!(Mesh::from_bytes(0, 1, &body).is_err());
    }

    #[test]
    fn rejects_a_runaway_channel_count() {
        let mut body = empty_body();
        body[60..64].copy_from_slice(&0x7fff_ffffi32.to_le_bytes());
        assert!(Mesh::from_bytes(0, 1, &body).is_err());
    }
}
