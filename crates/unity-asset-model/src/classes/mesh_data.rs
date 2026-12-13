//! Decoding of a [`Mesh`]'s interleaved vertex streams and index buffer.
//!
//! Layout (Unity 2017+): streams are stored one after another; every stream holds
//! `vertexCount` records of `stride` bytes and starts on a 16-byte boundary. A channel is
//! `dimension` components of `format` at `offset` inside a record of its stream.

use super::mesh::{ChannelInfo, Mesh, SubMesh};
use crate::math::Vec3;
use anyhow::{anyhow, bail, Result};

/// Where one stream lives inside `m_DataSize`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamLayout {
    /// Stream index.
    pub stream: usize,
    /// Bytes per vertex record.
    pub stride: usize,
    /// Byte offset of the stream inside the vertex data.
    pub offset: usize,
    /// `stride × vertexCount`: the byte length of the stream (without padding).
    pub byte_len: usize,
}

/// Decoded values of one channel, typed by its source format.
#[derive(Clone, Debug, PartialEq)]
pub enum ChannelValues {
    /// Float, half, unorm and snorm formats, converted to `f32`.
    F32(Vec<f32>),
    /// `UInt8` format.
    U8(Vec<u8>),
    /// `UInt16` / `UInt32` formats.
    U32(Vec<u32>),
    /// `SInt8` / `SInt16` / `SInt32` formats.
    I32(Vec<i32>),
}

impl ChannelValues {
    /// Total number of scalar values.
    pub fn len(&self) -> usize {
        match self {
            ChannelValues::F32(v) => v.len(),
            ChannelValues::U8(v) => v.len(),
            ChannelValues::U32(v) => v.len(),
            ChannelValues::I32(v) => v.len(),
        }
    }

    /// `true` when there are no values.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The JSON type name (`f32`, `u8`, `u32`, `i32`).
    pub fn type_name(&self) -> &'static str {
        match self {
            ChannelValues::F32(_) => "f32",
            ChannelValues::U8(_) => "u8",
            ChannelValues::U32(_) => "u32",
            ChannelValues::I32(_) => "i32",
        }
    }
}

/// Name of vertex channel `index` (Unity 2018+ order).
pub fn channel_name(index: usize) -> String {
    const NAMES: [&str; 14] = [
        "Position",
        "Normal",
        "Tangent",
        "Color",
        "TexCoord0",
        "TexCoord1",
        "TexCoord2",
        "TexCoord3",
        "TexCoord4",
        "TexCoord5",
        "TexCoord6",
        "TexCoord7",
        "BlendWeight",
        "BlendIndices",
    ];
    NAMES
        .get(index)
        .map_or_else(|| format!("Channel{index}"), |n| (*n).to_owned())
}

/// Bytes per component of a `VertexAttributeFormat`.
pub fn format_size(format: u8) -> Result<usize> {
    Ok(match format {
        0 | 10 | 11 => 4,
        1 | 4 | 5 | 8 | 9 => 2,
        2 | 3 | 6 | 7 => 1,
        _ => bail!("unknown vertex attribute format {format}"),
    })
}

/// Name of a `VertexAttributeFormat`.
pub fn format_name(format: u8) -> &'static str {
    match format {
        0 => "Float32",
        1 => "Float16",
        2 => "UNorm8",
        3 => "SNorm8",
        4 => "UNorm16",
        5 => "SNorm16",
        6 => "UInt8",
        7 => "SInt8",
        8 => "UInt16",
        9 => "SInt16",
        10 => "UInt32",
        11 => "SInt32",
        _ => "Unknown",
    }
}

/// IEEE half → single precision.
pub fn half_to_f32(h: u16) -> f32 {
    let sign = u32::from(h >> 15) << 31;
    let exp = u32::from((h >> 10) & 0x1f);
    let frac = u32::from(h & 0x3ff);
    let bits = match (exp, frac) {
        (0, 0) => sign,
        (0, _) => {
            // Subnormal half: normalise.
            let mut e = 127 - 15 + 1;
            let mut f = frac;
            while f & 0x400 == 0 {
                f <<= 1;
                e -= 1;
            }
            sign | (e << 23) | ((f & 0x3ff) << 13)
        }
        (31, _) => sign | 0x7f80_0000 | (frac << 13),
        _ => sign | ((exp + 127 - 15) << 23) | (frac << 13),
    };
    f32::from_bits(bits)
}

fn component(bytes: &[u8], format: u8) -> Result<(f32, i64, bool)> {
    // Returns (as float, as integer, is_float_like).
    let b = |n: usize| -> Result<&[u8]> {
        bytes
            .get(..n)
            .ok_or_else(|| anyhow!("vertex data ends early"))
    };
    Ok(match format {
        0 => {
            let v = f32::from_le_bytes(b(4)?.try_into()?);
            (v, 0, true)
        }
        1 => (half_to_f32(u16::from_le_bytes(b(2)?.try_into()?)), 0, true),
        2 => (f32::from(b(1)?[0]) / 255.0, 0, true),
        3 => ((f32::from(b(1)?[0] as i8) / 127.0).max(-1.0), 0, true),
        4 => (
            f32::from(u16::from_le_bytes(b(2)?.try_into()?)) / 65535.0,
            0,
            true,
        ),
        5 => (
            (f32::from(i16::from_le_bytes(b(2)?.try_into()?)) / 32767.0).max(-1.0),
            0,
            true,
        ),
        6 => (0.0, i64::from(b(1)?[0]), false),
        7 => (0.0, i64::from(b(1)?[0] as i8), false),
        8 => (0.0, i64::from(u16::from_le_bytes(b(2)?.try_into()?)), false),
        9 => (0.0, i64::from(i16::from_le_bytes(b(2)?.try_into()?)), false),
        10 => (0.0, i64::from(u32::from_le_bytes(b(4)?.try_into()?)), false),
        11 => (0.0, i64::from(i32::from_le_bytes(b(4)?.try_into()?)), false),
        _ => bail!("unknown vertex attribute format {format}"),
    })
}

impl Mesh {
    /// Active channels (those with a non-zero dimension) with their index.
    pub fn active_channels(&self) -> Vec<(usize, ChannelInfo)> {
        self.vertex_data
            .channels
            .iter()
            .enumerate()
            .filter(|(_, c)| c.dimension & 0xf != 0)
            .map(|(i, c)| (i, *c))
            .collect()
    }

    /// The layout of every non-empty stream. Fails when the streams do not exactly tile
    /// `m_DataSize` (allowing 15 bytes of trailing alignment padding).
    pub fn stream_layouts(&self) -> Result<Vec<StreamLayout>> {
        let count = self.vertex_data.vertex_count as usize;
        let active = self.active_channels();
        let max_stream = active.iter().map(|(_, c)| c.stream as usize).max();
        let mut out = Vec::new();
        let mut offset = 0usize;
        for stream in 0..=max_stream.unwrap_or(0) {
            let mut stride = 0usize;
            let mut used = false;
            for (_, c) in active.iter().filter(|(_, c)| c.stream as usize == stream) {
                used = true;
                let end = c.offset as usize + (c.dimension & 0xf) as usize * format_size(c.format)?;
                stride = stride.max(end);
            }
            if !used {
                continue;
            }
            let byte_len = stride * count;
            out.push(StreamLayout {
                stream,
                stride,
                offset,
                byte_len,
            });
            offset = (offset + byte_len).next_multiple_of(16);
        }
        let data_len = self.vertex_data.data.len();
        let end = out.last().map_or(0, |s| s.offset + s.byte_len);
        if end > data_len || data_len - end >= 16 {
            bail!("streams span {end} bytes but the vertex data holds {data_len}");
        }
        Ok(out)
    }

    /// Decode channel `index` into typed values (`vertexCount × dimension` scalars).
    pub fn channel_values(&self, index: usize) -> Result<ChannelValues> {
        let ch = *self
            .vertex_data
            .channels
            .get(index)
            .ok_or_else(|| anyhow!("no channel {index}"))?;
        let dim = (ch.dimension & 0xf) as usize;
        if dim == 0 {
            bail!("channel {index} is not present");
        }
        if self.mesh_compression != 0 {
            bail!(
                "compressed meshes (m_MeshCompression={}) are not supported",
                self.mesh_compression
            );
        }
        let layouts = self.stream_layouts()?;
        let s = layouts
            .iter()
            .find(|l| l.stream == ch.stream as usize)
            .ok_or_else(|| anyhow!("channel {index} points at an empty stream"))?;
        let size = format_size(ch.format)?;
        let count = self.vertex_data.vertex_count as usize;
        let data = &self.vertex_data.data;
        let mut floats = Vec::new();
        let mut ints: Vec<i64> = Vec::new();
        let mut float_like = true;
        for v in 0..count {
            let base = s.offset + v * s.stride + ch.offset as usize;
            for d in 0..dim {
                let at = base + d * size;
                let slice = data
                    .get(at..)
                    .ok_or_else(|| anyhow!("vertex {v} lies outside the vertex data"))?;
                let (f, n, fl) = component(slice, ch.format)?;
                float_like = fl;
                if fl {
                    floats.push(f);
                } else {
                    ints.push(n);
                }
            }
        }
        let _ = float_like;
        Ok(match ch.format {
            0..=5 => ChannelValues::F32(floats),
            6 => ChannelValues::U8(ints.iter().map(|&n| n as u8).collect()),
            8 | 10 => ChannelValues::U32(ints.iter().map(|&n| n as u32).collect()),
            _ => ChannelValues::I32(ints.iter().map(|&n| n as i32).collect()),
        })
    }

    /// Vertex positions (channel 0), when present and float-like.
    pub fn positions(&self) -> Result<Vec<Vec3>> {
        match self.channel_values(0)? {
            ChannelValues::F32(v) => {
                let dim = (self.vertex_data.channels[0].dimension & 0xf) as usize;
                if dim < 3 {
                    bail!("position channel has {dim} components");
                }
                Ok(v.chunks(dim).map(|c| Vec3::new(c[0], c[1], c[2])).collect())
            }
            _ => bail!("position channel is not float-like"),
        }
    }

    /// The whole index buffer as `u32`.
    pub fn indices(&self) -> Result<Vec<u32>> {
        let buf = &self.index_buffer;
        match self.index_format {
            0 => Ok(buf
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u32::from(u16::from_le_bytes(*c)))
                .collect()),
            1 => Ok(buf
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_le_bytes(*c))
                .collect()),
            f => bail!("unknown index format {f}"),
        }
    }

    /// The indices of one sub-mesh with `baseVertex` applied.
    pub fn submesh_indices(&self, sub: &SubMesh) -> Result<Vec<u32>> {
        let width = if self.index_format == 0 { 2 } else { 4 };
        let first = sub.first_byte as usize / width;
        let all = self.indices()?;
        let slice = all
            .get(first..first + sub.index_count as usize)
            .ok_or_else(|| anyhow!("sub-mesh indices lie outside the index buffer"))?;
        Ok(slice
            .iter()
            .map(|&i| i.wrapping_add(sub.base_vertex))
            .collect())
    }

    /// The triangles of one sub-mesh (strips and quads are expanded; other topologies
    /// yield none).
    pub fn triangles(&self, sub: &SubMesh) -> Result<Vec<[u32; 3]>> {
        let idx = self.submesh_indices(sub)?;
        Ok(match sub.topology {
            0 => idx.as_chunks::<3>().0.to_vec(),
            1 => (0..idx.len().saturating_sub(2))
                .filter_map(|i| {
                    let t = if i % 2 == 0 {
                        [idx[i], idx[i + 1], idx[i + 2]]
                    } else {
                        [idx[i + 1], idx[i], idx[i + 2]]
                    };
                    (t[0] != t[1] && t[1] != t[2] && t[0] != t[2]).then_some(t)
                })
                .collect(),
            2 => idx
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]])
                .collect(),
            _ => Vec::new(),
        })
    }

    /// The interleaved vertex stream a renderer draws: `position, normal, tangent, uv`
    /// (11 floats per vertex). A missing channel is filled with a default (normal up,
    /// tangent +X, uv zero) so every vertex has the same layout.
    ///
    /// This is the mesh-layout parsing a GPU renderer needs; it lives here, with the rest of
    /// the mesh decoding, rather than in the renderer that consumes it.
    pub fn vertex_stream(&self) -> Result<Vec<f32>> {
        let count = self.vertex_data.vertex_count as usize;
        let pos = self.channel_f32(0)?;
        let nrm = self.channel_f32(1)?;
        let tan = self.channel_f32(2)?;
        let uv = self.channel_f32(4)?; // TexCoord0

        let pos_dim = self.channel_dim(0).max(3);
        let nrm_dim = self.channel_dim(1).max(3);
        let tan_dim = self.channel_dim(2).max(3);
        let uv_dim = self.channel_dim(4).max(2);

        let mut out = Vec::with_capacity(count * 11);
        for v in 0..count {
            for k in 0..3 {
                out.push(*pos.get(v * pos_dim + k).unwrap_or(&0.0));
            }
            for k in 0..3 {
                out.push(*nrm.get(v * nrm_dim + k).unwrap_or(&0.0));
            }
            for k in 0..3 {
                out.push(*tan.get(v * tan_dim + k).unwrap_or(&0.0));
            }
            for k in 0..2 {
                out.push(*uv.get(v * uv_dim + k).unwrap_or(&0.0));
            }
        }
        Ok(out)
    }

    /// The second UV set (`TexCoord1`, channel 5) as one `[u, v]` per vertex — the lightmap UVs
    /// a baked-lighting renderer samples with. `None` when the mesh carries no such channel (or
    /// one with fewer than two components): such a mesh cannot be lightmapped and a renderer
    /// must fall back to ordinary lighting for it.
    pub fn uv2_stream(&self) -> Result<Option<Vec<[f32; 2]>>> {
        let dim = self.channel_dim(5);
        if dim < 2 {
            return Ok(None);
        }
        let values = self.channel_f32(5)?;
        let count = self.vertex_data.vertex_count as usize;
        let mut out = Vec::with_capacity(count);
        for v in 0..count {
            out.push([
                *values.get(v * dim).unwrap_or(&0.0),
                *values.get(v * dim + 1).unwrap_or(&0.0),
            ]);
        }
        Ok(Some(out))
    }

    /// The per-vertex skin weights: up to four bone indices and weights per vertex.
    ///
    /// Returns `None` when the mesh has no blend channels. The indices point into the
    /// skeleton a [`crate::classes::renderer::Renderer`] lists in its `bones`.
    pub fn skin_weights(&self) -> Result<Option<(Vec<u32>, Vec<f32>)>> {
        if self.channel_dim(12) == 0 || self.channel_dim(13) == 0 {
            return Ok(None);
        }
        let weights = self.channel_f32(12)?;
        let indices = self.channel_f32(13)?;
        if weights.is_empty() || indices.is_empty() {
            return Ok(None);
        }
        Ok(Some((indices.iter().map(|&x| x as u32).collect(), weights)))
    }

    /// The dimension of channel `index`, or 0 when the channel is absent.
    fn channel_dim(&self, index: usize) -> usize {
        self.vertex_data
            .channels
            .get(index)
            .map(|c| (c.dimension & 0xf) as usize)
            .unwrap_or(0)
    }

    /// Decode channel `index` to `f32`, or an empty vector when the channel is absent.
    fn channel_f32(&self, index: usize) -> Result<Vec<f32>> {
        if self.channel_dim(index) == 0 {
            return Ok(Vec::new());
        }
        match self.channel_values(index)? {
            ChannelValues::F32(v) => Ok(v),
            ChannelValues::U32(v) => Ok(v.iter().map(|&x| x as f32).collect()),
            ChannelValues::I32(v) => Ok(v.iter().map(|&x| x as f32).collect()),
            ChannelValues::U8(v) => Ok(v.iter().map(|&x| x as f32).collect()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::half_to_f32;
    use crate::classes::mesh::{ChannelInfo, Mesh, VertexData};
    use crate::classes::mesh_shapes::BlendShapeData;
    use crate::math::Vec3;
    use crate::types::Aabb;
    use crate::Residual;

    /// A mesh whose only channel is `TexCoord1` (index 5) with `dim` components, or no channels
    /// at all when `dim` is 0. Stream bytes are `values` as little-endian `f32`.
    fn uv2_mesh(dim: u8, values: &[f32]) -> Mesh {
        let mut channels = vec![
            ChannelInfo {
                stream: 0,
                offset: 0,
                format: 0,
                dimension: 0,
            };
            6
        ];
        if dim > 0 {
            channels[5].dimension = dim;
        }
        Mesh {
            name: "uv2".to_string(),
            sub_meshes: Vec::new(),
            shapes: BlendShapeData::default(),
            bind_pose: Vec::new(),
            bone_name_hashes: Vec::new(),
            root_bone_name_hash: 0,
            bones_aabb: Vec::new(),
            mesh_compression: 0,
            is_readable: true,
            keep_vertices: false,
            keep_indices: false,
            index_format: 0,
            index_buffer: Vec::new(),
            vertex_data: VertexData {
                vertex_count: 2,
                channels,
                data: values.iter().flat_map(|f| f.to_le_bytes()).collect(),
            },
            local_aabb: Aabb {
                center: Vec3::new(0.0, 0.0, 0.0),
                extent: Vec3::new(0.0, 0.0, 0.0),
            },
            rest: Residual::default(),
        }
    }

    #[test]
    fn uv2_stream_reads_texcoord1() {
        let mesh = uv2_mesh(2, &[0.0, 0.0, 0.5, 1.0]);
        assert_eq!(
            mesh.uv2_stream().expect("uv2"),
            Some(vec![[0.0, 0.0], [0.5, 1.0]])
        );
    }

    #[test]
    fn uv2_stream_is_none_without_a_second_uv_set() {
        assert_eq!(uv2_mesh(0, &[]).uv2_stream().expect("none"), None);
        // A one-component channel cannot address a lightmap either.
        assert_eq!(uv2_mesh(1, &[0.25, 0.75]).uv2_stream().expect("none"), None);
    }

    #[test]
    fn halves() {
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0xc000), -2.0);
        assert_eq!(half_to_f32(0), 0.0);
        assert!((half_to_f32(0x0001) - 5.960_464_5e-8).abs() < 1e-12);
        assert!(half_to_f32(0x7c00).is_infinite());
    }
}
