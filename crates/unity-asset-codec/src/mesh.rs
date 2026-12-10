//! The `Mesh` view the codec works on, built from the generic [`Val`] tree of a Mesh object.
//!
//! Only the buffers a caller rewrites are kept: the vertex channels, the raw vertex data
//! (`m_VertexData.m_DataSize`, all streams concatenated), the index buffer and the submeshes.
//! [`Mesh::patch_val`] writes changed buffers back into a `Val` that was read from the same object,
//! so everything else in the object (shapes, bind poses, the mesh's own bounds, ...) stays exactly
//! as it was. A channel list that a caller grew or shrank is written too, count included.

use anyhow::{anyhow, bail, Result};
use unity_asset_io::{Reader, Val};

/// The most channels Unity accepts (position, normal and ten texcoords).
pub const MAX_CHANNELS: usize = 12;

/// One entry of `m_VertexData.m_Channels`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Channel {
    pub stream: u8,
    pub offset: u8,
    pub format: u8,
    pub dimension: u8,
}

impl Channel {
    /// The slot Unity writes for "no channel here": stream 0, offset 0, format 0, dimension 0.
    pub const UNUSED: Channel = Channel {
        stream: 0,
        offset: 0,
        format: 0,
        dimension: 0,
    };
}

/// Bytes one component of a vertex `format` takes (`None` for a format Unity does not use).
fn format_size(format: u8) -> Option<usize> {
    match format {
        0 => Some(4),
        1 => Some(2),
        2..=3 | 6..=7 => Some(1),
        4..=5 | 8..=9 => Some(2),
        10..=11 => Some(4),
        _ => None,
    }
}

/// Bytes one vertex of `channel` takes.
fn channel_size(channel: Channel) -> Option<usize> {
    format_size(channel.format).map(|size| size * (channel.dimension & 0xF) as usize)
}

/// Per-stream (base, stride) computed from `channels` (Unity layout: stream bases are 16-byte
/// aligned). Returns None if the channels are inconsistent.
fn streams_for(channels: &[Channel], vertex_count: usize) -> Option<Vec<(usize, usize)>> {
    let nstreams = channels
        .iter()
        .filter(|c| c.dimension & 0xF != 0)
        .map(|c| c.stream as usize + 1)
        .max()?;
    let mut stride = vec![0usize; nstreams];
    for c in channels.iter().filter(|c| c.dimension & 0xF != 0) {
        let end = c.offset as usize + channel_size(*c)?;
        let s = &mut stride[c.stream as usize];
        *s = (*s).max(end);
    }
    let mut base = 0;
    let mut out = Vec::new();
    for s in stride {
        out.push((base, s));
        base = (base + s * vertex_count).div_ceil(16) * 16;
    }
    Some(out)
}

/// One entry of `m_SubMeshes`.
#[derive(Clone, Debug)]
pub struct SubMesh {
    pub first_byte: u32,
    pub index_count: u32,
    pub topology: i32,
    pub base_vertex: u32,
    pub first_vertex: u32,
    pub vertex_count: u32,
    /// `m_LocalAABB` as `(center, extent)`. Kept because a caller that checks a geometric edit
    /// against the file has nothing else to check it with.
    pub local_aabb: ([f32; 3], [f32; 3]),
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

/// Where one Mesh body's mutable buffers sit inside the object body, for a caller that patches
/// the bytes in place instead of copying them. The offsets index the body passed to
/// [`Mesh::from_body`], not [`Mesh::data`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeshOffsets {
    /// Offset of the first vertex byte inside the body.
    pub data: usize,
    /// `m_VertexData.m_DataSize`.
    pub data_len: usize,
    /// Offset where `m_Channels` starts (just after its count).
    pub channels_at: usize,
    /// Offset of the `m_DataSize` field.
    pub data_size_at: usize,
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

fn f32_of(v: &Val, path: &[&str]) -> Result<f32> {
    field(v, path)?
        .as_f32()
        .ok_or_else(|| anyhow!("Mesh field {} is not a number", path.join(".")))
}

/// A three-component vector (`x`, `y`, `z`) below `path`.
fn vec3_at(v: &Val, path: &[&str]) -> Result<[f32; 3]> {
    let mut out = [0.0f32; 3];
    for (axis, name) in ["x", "y", "z"].into_iter().enumerate() {
        let mut full = path.to_vec();
        full.push(name);
        out[axis] = f32_of(v, &full)?;
    }
    Ok(out)
}

/// Three little-endian `f32` values.
fn vec3_of(r: &mut Reader<'_>) -> Result<[f32; 3]> {
    let mut out = [0.0f32; 3];
    for value in &mut out {
        *value = r.f32()?;
    }
    Ok(out)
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
                local_aabb: (
                    vec3_at(s, &["localAABB", "m_Center"])?,
                    vec3_at(s, &["localAABB", "m_Extent"])?,
                ),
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
        Self::from_body(file, path_id, body).map(|(mesh, _)| mesh)
    }

    /// [`Mesh::from_bytes`] that also reports where the buffers it copied came from.
    ///
    /// The offsets index `body`, so a caller that patches the body in place writes the vertex
    /// bytes at [`MeshOffsets::data`] and `m_DataSize` at [`MeshOffsets::data_size_at`] without
    /// looking for them again.
    pub fn from_body(file: usize, path_id: i64, body: &[u8]) -> Result<(Mesh, MeshOffsets)> {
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
            let local_aabb = (vec3_of(&mut r)?, vec3_of(&mut r)?);
            submeshes.push(SubMesh {
                first_byte,
                index_count,
                topology,
                base_vertex,
                first_vertex,
                vertex_count,
                local_aabb,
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
        let channels_at = r.pos();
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
        let data_size_at = r.pos();
        let n = count(&mut r)?;
        let data = r.take(n)?.to_vec();
        let mesh = Mesh {
            file,
            path_id,
            name,
            vertex_count,
            channels,
            data,
            index_format,
            index_buffer,
            submeshes,
        };
        let offsets = MeshOffsets {
            // `m_DataSize` is an i32 count, so the bytes start right behind it.
            data: data_size_at + 4,
            data_len: n,
            channels_at,
            data_size_at,
        };
        Ok((mesh, offsets))
    }

    /// Write this mesh's vertex data, index buffer and channel list into `v` (a `Val` read from
    /// the same object). Everything else in `v` is left untouched; the buffer kinds (`Bytes` or
    /// `Typeless`) are preserved.
    ///
    /// The channel list is written as an array, and its length is the count the writer emits in
    /// front of it — so a channel that [`Mesh::add_channel`] added is not silently dropped.
    pub fn patch_val(&self, v: &mut Val) -> Result<()> {
        set_bytes(v, &["m_VertexData", "m_DataSize"], &self.data)?;
        set_bytes(v, &["m_IndexBuffer"], &self.index_buffer)?;
        let channels = self
            .channels
            .iter()
            .map(|c| {
                Val::Obj(vec![
                    ("stream".to_string(), Val::Int(i64::from(c.stream))),
                    ("offset".to_string(), Val::Int(i64::from(c.offset))),
                    ("format".to_string(), Val::Int(i64::from(c.format))),
                    ("dimension".to_string(), Val::Int(i64::from(c.dimension))),
                ])
            })
            .collect();
        set_val(v, &["m_VertexData", "m_Channels"], Val::Arr(channels))
    }

    /// `m_SubMeshes[0].m_LocalAABB`, or `None` when the mesh has no sub-mesh.
    pub fn bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        self.submeshes.first().map(|submesh| submesh.local_aabb)
    }

    /// Indices of every float32 channel of `dimension` components, in declaration order.
    pub fn float_channels(&self, dimension: u8) -> Vec<usize> {
        self.channels
            .iter()
            .enumerate()
            .filter(|(_, c)| c.format == 0 && c.dimension & 0xF == dimension)
            .map(|(index, _)| index)
            .collect()
    }

    /// `width` f32 components of channel `channel` at `vertex`, or `None` when the channel is not
    /// float32 or the vertex lies outside the stream. `width` is capped at the channel's dimension.
    pub fn read_channel(&self, channel: usize, vertex: usize, width: usize) -> Option<Vec<f32>> {
        let ch = *self.channels.get(channel)?;
        if ch.format != 0 {
            return None; // only float32 channels (position, normal, the texcoords)
        }
        let width = width.min((ch.dimension & 0xF) as usize);
        let (base, stride) = *self.declared_streams()?.get(ch.stream as usize)?;
        let start = base
            .checked_add(vertex.checked_mul(stride)?)?
            .checked_add(ch.offset as usize)?;
        let bytes = self.data.get(start..start.checked_add(4 * width)?)?;
        Some(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect(),
        )
    }

    /// Write `values` into channel `channel` at `vertex`, exactly as [`Mesh::read_channel`] reads
    /// them. `None` when the channel is not float32 or the vertex lies outside the stream. Values
    /// past the channel's dimension are ignored.
    pub fn write_channel(&mut self, channel: usize, vertex: usize, values: &[f32]) -> Option<()> {
        let ch = *self.channels.get(channel)?;
        if ch.format != 0 {
            return None;
        }
        let dimension = (ch.dimension & 0xF) as usize;
        let values = &values[..values.len().min(dimension)];
        let (base, stride) = *self.declared_streams()?.get(ch.stream as usize)?;
        let start = base
            .checked_add(vertex.checked_mul(stride)?)?
            .checked_add(ch.offset as usize)?;
        let bytes = self
            .data
            .get_mut(start..start.checked_add(4 * values.len())?)?;
        for (slot, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(values) {
            slot.copy_from_slice(&value.to_le_bytes());
        }
        Some(())
    }

    /// Two channel slots that are free (dimension 0) or can be added: `preferred` when both are
    /// free, otherwise the first two free slots, otherwise two new slots when the mesh has room.
    ///
    /// A slot is free when its dimension is 0, which is how Unity spells "no channel here".
    /// Unity stops at [`MAX_CHANNELS`], so a mesh that uses all of them cannot take two more
    /// without replacing a texcoord.
    pub fn free_channel_slots(&self, preferred: [usize; 2]) -> Result<[usize; 2]> {
        let free = |slot: usize| {
            self.channels
                .get(slot)
                .is_some_and(|c| c.dimension & 0xF == 0)
        };
        if preferred[0] != preferred[1] && free(preferred[0]) && free(preferred[1]) {
            return Ok(preferred);
        }
        let mut slots = (0..self.channels.len()).filter(|slot| free(*slot));
        if let (Some(first), Some(second)) = (slots.next(), slots.next()) {
            return Ok([first, second]);
        }
        if self.channels.len() + 2 <= MAX_CHANNELS {
            return Ok([self.channels.len(), self.channels.len() + 1]);
        }
        bail!(
            "the mesh uses all {} channels, so there is no free slot",
            MAX_CHANNELS
        )
    }

    /// Put `channel` in `slot`, growing the stream that holds it (and only that stream) by `pad`
    /// bytes per vertex. Existing channels keep their bytes; only that stream's stride changes.
    ///
    /// The channel lands after those `pad` reserved bytes, so a stream that was `stride` bytes wide
    /// becomes `stride + pad + channel` bytes wide and [`Mesh::declared_streams`] still describes
    /// the buffer exactly (the reserved bytes belong to no channel). With `pad` 0 the channel sits
    /// at the stream's old stride. `channel.offset` is replaced; `channel.stream` is kept.
    pub fn add_channel(&mut self, slot: usize, channel: Channel, pad: usize) -> Result<()> {
        let streams = self
            .declared_streams()
            .ok_or_else(|| anyhow!("inconsistent vertex channels"))?;
        let target = channel.stream as usize;
        let (_, stride) = *streams
            .get(target)
            .ok_or_else(|| anyhow!("no stream {target}"))?;
        let size = channel_size(channel)
            .ok_or_else(|| anyhow!("unknown vertex format {}", channel.format))?;
        let offset = stride.checked_add(pad).ok_or_else(|| anyhow!("overflow"))?;
        let end = offset
            .checked_add(size)
            .ok_or_else(|| anyhow!("overflow"))?;
        // An offset is a `u8`, so a stream whose end does not fit cannot take another channel.
        if end > u8::MAX as usize {
            bail!("stream {target} is too wide to grow ({stride} bytes)");
        }
        let mut channels = self.channels.clone();
        match channels.get(slot) {
            Some(c) if c.dimension & 0xF == 0 => {}
            Some(_) => bail!("channel {slot} is in use, so the offsets would replace it"),
            // A slot past the ones the mesh declares is a new channel, which the count grows for.
            None if slot <= channels.len() + 1 => channels.resize(slot + 1, Channel::UNUSED),
            None => bail!(
                "the mesh declares {} channels, so it has no room for {slot}",
                channels.len()
            ),
        }
        channels[slot] = Channel {
            offset: offset as u8,
            ..channel
        };
        self.relayout(channels)
    }

    /// The inverse of [`Mesh::add_channel`]: clear the two channels `slots` and cut the bytes they
    /// held off the end of their stream.
    pub fn drop_channels(&mut self, slots: [usize; 2]) -> Result<()> {
        let streams = self
            .declared_streams()
            .ok_or_else(|| anyhow!("inconsistent vertex channels"))?;
        let (Some(first), Some(second)) = (
            self.channels.get(slots[0]).copied(),
            self.channels.get(slots[1]).copied(),
        ) else {
            bail!("the mesh declares no channel {}/{}", slots[0], slots[1]);
        };
        // The pair has to be the last bytes of one stream's stride, which is where
        // `add_channel` put it; cutting anywhere else would take real vertex data with it.
        let stride = streams
            .get(first.stream as usize)
            .map(|(_, stride)| *stride)
            .unwrap_or(0);
        let first_end = first.offset as usize + channel_size(first).unwrap_or(0);
        let second_end = second.offset as usize + channel_size(second).unwrap_or(0);
        if first.stream != second.stream
            || first_end != second.offset as usize
            || second_end != stride
        {
            bail!(
                "channels {}/{} are not the two the offsets were added in",
                slots[0],
                slots[1]
            );
        }
        let mut channels = self.channels.clone();
        if slots[0] > 0 && slots[1] + 1 == channels.len() && slots[0] + 1 == slots[1] {
            // The two channels were appended, so dropping them gives back the original count.
            channels.truncate(slots[0]);
        } else {
            for slot in slots {
                channels[slot] = Channel::UNUSED;
            }
        }
        self.relayout(channels)
    }

    /// Rebuild `data` for `channels`, copying each stream's bytes from its start.
    pub fn relayout(&mut self, channels: Vec<Channel>) -> Result<()> {
        let old = streams_for(&self.channels, self.vertex_count)
            .ok_or_else(|| anyhow!("inconsistent vertex channels"))?;
        let new = streams_for(&channels, self.vertex_count)
            .ok_or_else(|| anyhow!("inconsistent vertex channels after the change"))?;
        // `vertex_count` comes from the body. Make sure the streams it describes actually fit
        // the vertex buffer before sizing the new one: otherwise a tiny body could claim
        // billions of vertices and make the allocation below enormous.
        let old_len = old
            .last()
            .map(|&(base, stride)| {
                stride
                    .checked_mul(self.vertex_count)
                    .and_then(|n| base.checked_add(n))
                    .ok_or(())
            })
            .transpose()
            .map_err(|_| anyhow!("the vertex layout overflows"))?
            .unwrap_or(0);
        if old_len > self.data.len() {
            bail!(
                "{} vertices need {} bytes but the mesh holds {}",
                self.vertex_count,
                old_len,
                self.data.len()
            );
        }
        let new_len = new
            .last()
            .map(|&(base, stride)| {
                stride
                    .checked_mul(self.vertex_count)
                    .and_then(|n| base.checked_add(n))
                    .ok_or(())
            })
            .transpose()
            .map_err(|_| anyhow!("the vertex layout overflows"))?
            .unwrap_or(0);
        let mut buffer = vec![0u8; new_len];
        for (index, (old_base, old_stride)) in old.iter().enumerate() {
            let Some((new_base, new_stride)) = new.get(index).copied() else {
                continue;
            };
            let take = (*old_stride).min(new_stride);
            for vertex in 0..self.vertex_count {
                let from = old_base + vertex * old_stride;
                let to = new_base + vertex * new_stride;
                let source = self
                    .data
                    .get(from..from + take)
                    .ok_or_else(|| anyhow!("vertex {vertex} lies outside the mesh"))?;
                buffer[to..to + take].copy_from_slice(source);
            }
        }
        self.data = buffer;
        self.channels = channels;
        Ok(())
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
        streams_for(&self.channels, self.vertex_count)
    }
}

/// The mutable `Val` at `path`, which must be a field of an object.
fn slot<'a>(v: &'a mut Val, path: &[&str]) -> Result<&'a mut Val> {
    let (last, parents) = path.split_last().ok_or_else(|| anyhow!("empty path"))?;
    let mut cur = v;
    for name in parents {
        cur = match cur {
            Val::Obj(f) => f.iter_mut().find(|(n, _)| n == name).map(|(_, x)| x),
            _ => None,
        }
        .ok_or_else(|| anyhow!("Mesh has no field {}", path.join(".")))?;
    }
    let found = match cur {
        Val::Obj(f) => f.iter_mut().find(|(n, _)| n == last).map(|(_, x)| x),
        _ => None,
    };
    found.ok_or_else(|| anyhow!("Mesh has no field {}", path.join(".")))
}

fn set_bytes(v: &mut Val, path: &[&str], data: &[u8]) -> Result<()> {
    match slot(v, path)? {
        Val::Bytes(b) | Val::Typeless(b) => *b = data.to_vec(),
        Val::Arr(a) => *a = data.iter().map(|&x| Val::UInt(u64::from(x))).collect(),
        _ => bail!("Mesh field {} is not a byte buffer", path.join(".")),
    }
    Ok(())
}

/// Replace the field at `path` with `value`, keeping the tree's field order.
fn set_val(v: &mut Val, path: &[&str], value: Val) -> Result<()> {
    *slot(v, path)? = value;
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

    /// One submesh with a box nothing else in the fixture has, so its bounds are unmistakable.
    fn submesh() -> SubMesh {
        SubMesh {
            first_byte: 0,
            index_count: 3,
            topology: 0,
            base_vertex: 0,
            first_vertex: 0,
            vertex_count: 3,
            local_aabb: ([-1.0, 0.5, 2.0], [3.0, 1.5, 0.25]),
        }
    }

    /// Position, normal and two texcoords, all float32 in stream 0: 3 + 3 + 2 + 2 = 40 bytes per
    /// vertex, which is the layout Unity writes for a 2022 mesh.
    fn four_channels() -> Vec<Channel> {
        vec![
            Channel {
                stream: 0,
                offset: 0,
                format: 0,
                dimension: 3,
            },
            Channel {
                stream: 0,
                offset: 12,
                format: 0,
                dimension: 3,
            },
            Channel {
                stream: 0,
                offset: 24,
                format: 0,
                dimension: 2,
            },
            Channel {
                stream: 0,
                offset: 32,
                format: 0,
                dimension: 2,
            },
        ]
    }

    const STRIDE: usize = 40;

    /// Vertex data for `vertices` vertices: every component holds a different number.
    fn sample_data(vertices: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for vertex in 0..vertices {
            for component in 0..STRIDE / 4 {
                let value = (vertex * STRIDE / 4 + component) as f32 * 0.25;
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
        out
    }

    /// A Mesh body in Unity's field order: an empty name, `submeshes`, every list the codec skips
    /// left empty, no indices, then `m_VertexData` with `channels` and `data`.
    fn body_of(
        submeshes: &[SubMesh],
        channels: &[Channel],
        vertex_count: usize,
        data: &[u8],
    ) -> Vec<u8> {
        let mut out = vec![0u8; 4]; // m_Name: length 0, already 4-byte aligned
        out.extend_from_slice(&(submeshes.len() as i32).to_le_bytes());
        for s in submeshes {
            for value in [
                s.first_byte,
                s.index_count,
                s.topology as u32,
                s.base_vertex,
                s.first_vertex,
                s.vertex_count,
            ] {
                out.extend_from_slice(&value.to_le_bytes());
            }
            for axis in s.local_aabb.0.iter().chain(&s.local_aabb.1) {
                out.extend_from_slice(&axis.to_le_bytes());
            }
        }
        out.extend_from_slice(&[0u8; 4 * 4]); // m_Shapes: four empty lists
        out.extend_from_slice(&[0u8; 4]); // m_BindPose
        out.extend_from_slice(&[0u8; 4]); // m_BoneNameHashes
        out.extend_from_slice(&[0u8; 4]); // m_RootBoneNameHash
        out.extend_from_slice(&[0u8; 4]); // m_BonesAABB
        out.extend_from_slice(&[0u8; 4]); // m_VariableBoneCountWeights
        out.extend_from_slice(&[0u8; 8]); // the four compression flags and m_IndexFormat
        out.extend_from_slice(&[0u8; 4]); // m_IndexBuffer: empty, so still aligned
        out.extend_from_slice(&(vertex_count as u32).to_le_bytes());
        out.extend_from_slice(&(channels.len() as i32).to_le_bytes());
        for c in channels {
            out.extend_from_slice(&[c.stream, c.offset, c.format, c.dimension]);
        }
        out.extend_from_slice(&(data.len() as i32).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    fn vec3_val(v: [f32; 3]) -> Val {
        Val::Obj(vec![
            ("x".to_string(), Val::F32(v[0])),
            ("y".to_string(), Val::F32(v[1])),
            ("z".to_string(), Val::F32(v[2])),
        ])
    }

    /// The `Val` tree of a Mesh object with `channels` and `data` (the fields `from_val` and
    /// `patch_val` touch, in Unity's order).
    fn val_of(channels: &[Channel], data: &[u8]) -> Val {
        let channel = |c: &Channel| {
            Val::Obj(vec![
                ("stream".to_string(), Val::UInt(u64::from(c.stream))),
                ("offset".to_string(), Val::UInt(u64::from(c.offset))),
                ("format".to_string(), Val::UInt(u64::from(c.format))),
                ("dimension".to_string(), Val::UInt(u64::from(c.dimension))),
            ])
        };
        let submesh = Val::Obj(vec![
            ("firstByte".to_string(), Val::Int(0)),
            ("indexCount".to_string(), Val::Int(3)),
            ("topology".to_string(), Val::Int(0)),
            ("baseVertex".to_string(), Val::Int(0)),
            ("firstVertex".to_string(), Val::Int(0)),
            ("vertexCount".to_string(), Val::Int(3)),
            (
                "localAABB".to_string(),
                Val::Obj(vec![
                    ("m_Center".to_string(), vec3_val([-1.0, 0.5, 2.0])),
                    ("m_Extent".to_string(), vec3_val([3.0, 1.5, 0.25])),
                ]),
            ),
        ]);
        Val::Obj(vec![
            ("m_Name".to_string(), Val::Str("Body".to_string())),
            ("m_SubMeshes".to_string(), Val::Arr(vec![submesh])),
            ("m_IndexFormat".to_string(), Val::Int(0)),
            ("m_IndexBuffer".to_string(), Val::Bytes(Vec::new())),
            (
                "m_VertexData".to_string(),
                Val::Obj(vec![
                    ("m_VertexCount".to_string(), Val::Int(3)),
                    (
                        "m_Channels".to_string(),
                        Val::Arr(channels.iter().map(channel).collect()),
                    ),
                    ("m_DataSize".to_string(), Val::Typeless(data.to_vec())),
                ]),
            ),
        ])
    }

    #[test]
    fn from_body_offsets_index_the_body() {
        let channels = four_channels();
        let data = sample_data(4);
        let body = body_of(&[submesh()], &channels, 4, &data);
        let (mesh, offsets) = Mesh::from_body(0, 1, &body).expect("mesh");

        let size = body[offsets.data_size_at..offsets.data_size_at + 4]
            .try_into()
            .unwrap();
        assert_eq!(u32::from_le_bytes(size) as usize, offsets.data_len);
        assert_eq!(offsets.data_len, mesh.data.len());
        assert_eq!(
            &body[offsets.data..offsets.data + offsets.data_len],
            &data[..]
        );
        assert_eq!(
            &body[offsets.channels_at..offsets.channels_at + 16],
            &[0, 0, 0, 3, 0, 12, 0, 3, 0, 24, 0, 2, 0, 32, 0, 2],
            "m_Channels starts where the offsets say it does"
        );
        // An in-place patcher writes the new size where the old one sat.
        assert_eq!(offsets.data, offsets.data_size_at + 4);
    }

    #[test]
    fn read_and_write_channel_agree_with_data() {
        let channels = four_channels();
        let data = sample_data(3);
        let mut mesh =
            Mesh::from_bytes(0, 1, &body_of(&[submesh()], &channels, 3, &data)).expect("mesh");
        assert_eq!(mesh.declared_streams(), Some(vec![(0, STRIDE)]));

        // Vertex 1's position is the three components at 40, 44 and 48.
        assert_eq!(mesh.read_channel(0, 1, 3), Some(vec![2.5, 2.75, 3.0]));
        // A wider read is capped at the channel's dimension.
        assert_eq!(mesh.read_channel(0, 1, 9), Some(vec![2.5, 2.75, 3.0]));
        assert_eq!(mesh.read_channel(2, 2, 2), Some(vec![6.5, 6.75]));

        let before = mesh.data.clone();
        // The fourth value is past the dimension of channel 0 and is ignored.
        mesh.write_channel(0, 1, &[99.0, 98.0, 97.0, 96.0])
            .expect("write");
        assert_eq!(mesh.read_channel(0, 1, 3), Some(vec![99.0, 98.0, 97.0]));
        let mut written = Vec::new();
        for value in [99.0f32, 98.0, 97.0] {
            written.extend_from_slice(&value.to_le_bytes());
        }
        assert_eq!(&mesh.data[40..52], &written[..]);
        assert_eq!(mesh.data[..40], before[..40], "only that vertex moved");
        assert_eq!(mesh.data[52..], before[52..]);

        assert_eq!(mesh.read_channel(0, 3, 3), None, "past the last vertex");
        assert_eq!(mesh.write_channel(0, 3, &[0.0; 3]), None);
        assert_eq!(mesh.read_channel(9, 0, 3), None, "no such channel");
        assert_eq!(mesh.write_channel(9, 0, &[0.0; 3]), None);
    }

    #[test]
    fn float_channels_come_in_declaration_order() {
        let mesh = Mesh::from_bytes(
            0,
            1,
            &body_of(&[submesh()], &four_channels(), 1, &sample_data(1)),
        )
        .expect("mesh");
        assert_eq!(mesh.float_channels(3), vec![0, 1]);
        assert_eq!(mesh.float_channels(2), vec![2, 3]);
        assert_eq!(mesh.float_channels(4), Vec::<usize>::new());
    }

    #[test]
    fn bounds_come_from_the_first_submesh() {
        let mesh =
            Mesh::from_bytes(0, 1, &body_of(&[submesh(), submesh()], &[], 0, &[])).expect("mesh");
        assert_eq!(mesh.bounds(), Some(([-1.0, 0.5, 2.0], [3.0, 1.5, 0.25])));
        assert_eq!(
            Mesh::from_bytes(0, 1, &empty_body())
                .expect("mesh")
                .bounds(),
            None
        );
    }

    #[test]
    fn from_val_keeps_the_bounds() {
        let val = val_of(&four_channels(), &sample_data(3));
        let mesh = Mesh::from_val(0, 1, &val).expect("mesh");
        assert_eq!(mesh.bounds(), Some(([-1.0, 0.5, 2.0], [3.0, 1.5, 0.25])));
        assert_eq!(mesh.channels, four_channels());
    }

    #[test]
    fn patch_val_writes_the_channel_list_and_its_count() {
        let mut mesh = Mesh::from_bytes(
            0,
            1,
            &body_of(&[submesh()], &four_channels(), 3, &sample_data(3)),
        )
        .expect("mesh");
        let float2 = Channel {
            stream: 0,
            offset: 0,
            format: 0,
            dimension: 2,
        };
        mesh.add_channel(4, float2, 0).expect("add");

        let mut val = val_of(&four_channels(), &sample_data(3));
        mesh.patch_val(&mut val).expect("patch");

        let patched = Mesh::from_val(0, 1, &val).expect("the patched tree reads back");
        assert_eq!(patched.channels.len(), 5, "the count grew with the list");
        assert_eq!(
            patched.channels[4],
            Channel {
                offset: 40,
                ..float2
            }
        );
        assert_eq!(patched.data, mesh.data);
        // The channel list is the array itself: its length is the count the writer emits.
        let channels = val
            .dig(&["m_VertexData", "m_Channels"])
            .and_then(Val::as_arr)
            .expect("m_Channels");
        assert_eq!(channels.len(), 5);
    }

    #[test]
    fn adding_and_dropping_channels_gives_the_body_back() {
        let channels = four_channels();
        let data = sample_data(4);
        let body = body_of(&[submesh()], &channels, 4, &data);
        let mut mesh = Mesh::from_bytes(0, 1, &body).expect("mesh");
        assert_eq!(mesh.free_channel_slots([10, 11]).expect("slots"), [4, 5]);

        let float2 = Channel {
            stream: 0,
            offset: 0,
            format: 0,
            dimension: 2,
        };
        // Four bytes reserved in front of the first channel, none in front of the second.
        mesh.add_channel(4, float2, 4).expect("first channel");
        assert_eq!(mesh.channels.len(), 5, "one channel was added");
        assert_eq!(
            mesh.channels[4],
            Channel {
                offset: 44,
                ..float2
            }
        );
        mesh.add_channel(5, float2, 0).expect("second channel");
        assert_eq!(mesh.channels.len(), 6);
        assert_eq!(
            mesh.channels[5],
            Channel {
                offset: 52,
                ..float2
            }
        );
        assert_eq!(mesh.declared_streams(), Some(vec![(0, 60)]));

        // Only the stride of that stream grew: the old stream bytes sit where they were, and the
        // channels the mesh had still read the same values.
        for vertex in 0..4 {
            assert_eq!(
                &mesh.data[vertex * 60..vertex * 60 + STRIDE],
                &data[vertex * STRIDE..(vertex + 1) * STRIDE],
                "the old stream bytes sit where they were"
            );
            for channel in [0, 1] {
                let expected: Vec<f32> = data
                    [vertex * STRIDE + channel * 12..vertex * STRIDE + channel * 12 + 12]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| f32::from_le_bytes(*b))
                    .collect();
                assert_eq!(
                    mesh.read_channel(channel, vertex, 3),
                    Some(expected),
                    "channel {channel} of vertex {vertex}"
                );
            }
            for channel in [2, 3] {
                let expected: Vec<f32> = data[vertex * STRIDE + 24 + (channel - 2) * 8
                    ..vertex * STRIDE + 32 + (channel - 2) * 8]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| f32::from_le_bytes(*b))
                    .collect();
                assert_eq!(
                    mesh.read_channel(channel, vertex, 2),
                    Some(expected),
                    "channel {channel} of vertex {vertex}"
                );
            }
        }

        mesh.drop_channels([4, 5]).expect("drop");
        assert_eq!(mesh.channels, channels, "the channel list came back");
        assert_eq!(mesh.data, data, "the vertex buffer is back bit for bit");
    }

    /// A body with a huge `m_VertexCount` and a tiny buffer must not make `relayout` allocate
    /// a buffer for those vertices.
    #[test]
    fn a_vertex_count_beyond_the_buffer_is_rejected() {
        let mut mesh = Mesh::from_bytes(
            0,
            1,
            &body_of(
                &[submesh()],
                &four_channels(),
                4_000_000_000,
                &sample_data(1),
            ),
        )
        .expect("mesh");
        let float2 = Channel {
            stream: 0,
            offset: 0,
            format: 0,
            dimension: 2,
        };
        let error = mesh
            .add_channel(4, float2, 0)
            .expect_err("no room for the vertices");
        assert!(error.to_string().contains("need"), "{error}");
    }

    #[test]
    fn free_channel_slots_prefers_free_slots_then_appends() {
        let mut channels = four_channels();
        channels[2] = Channel::UNUSED;
        channels[3] = Channel::UNUSED;
        let mesh = Mesh::from_bytes(0, 1, &body_of(&[submesh()], &channels, 1, &sample_data(1)))
            .expect("mesh");
        assert_eq!(mesh.free_channel_slots([10, 11]).expect("slots"), [2, 3]);
        // A free `preferred` pair is used as it is given.
        assert_eq!(mesh.free_channel_slots([3, 2]).expect("slots"), [3, 2]);

        let used = Mesh::from_bytes(
            0,
            1,
            &body_of(&[submesh()], &four_channels(), 1, &sample_data(1)),
        )
        .expect("mesh");
        // Every declared slot is in use, so two channels are appended.
        assert_eq!(used.free_channel_slots([10, 11]).expect("slots"), [4, 5]);

        let full: Vec<Channel> = (0..MAX_CHANNELS)
            .map(|offset| Channel {
                stream: 0,
                offset: (offset * 4) as u8,
                format: 0,
                dimension: 2,
            })
            .collect();
        let full = Mesh::from_bytes(
            0,
            1,
            &body_of(&[submesh()], &full, 1, &[0u8; MAX_CHANNELS * 4]),
        )
        .expect("mesh");
        assert!(full.free_channel_slots([10, 11]).is_err());
    }

    /// The behaviour `apu`'s `protect_leaves_the_uvs_alone_and_uses_free_slots` relies on: two
    /// float2 channels on a four-channel mesh take slots 4 and 5, at 40 and 48 of a stream that
    /// was 40 bytes wide, and the texcoords they sit behind are untouched.
    #[test]
    fn two_float2_channels_take_the_free_slots_after_the_uvs() {
        let channels = four_channels();
        let data = sample_data(4);
        let body = body_of(&[submesh()], &channels, 4, &data);
        let mut mesh = Mesh::from_bytes(0, 1, &body).expect("mesh");

        let slots = mesh.free_channel_slots([10, 11]).expect("slots");
        assert_eq!(
            slots,
            [4, 5],
            "position, normal and two texcoords are in use"
        );
        let float2 = Channel {
            stream: 0,
            offset: 0,
            format: 0,
            dimension: 2,
        };
        mesh.add_channel(slots[0], float2, 0).expect("first");
        mesh.add_channel(slots[1], float2, 0).expect("second");

        let raw: Vec<[u8; 4]> = mesh
            .channels
            .iter()
            .map(|c| [c.stream, c.offset, c.format, c.dimension])
            .collect();
        assert_eq!(raw.len(), 6, "two channels were added");
        assert_eq!(raw[4], [0, 40, 0, 2], "a float2 at the end of stream 0");
        assert_eq!(raw[5], [0, 48, 0, 2]);
        for (channel, index) in mesh.float_channels(2).into_iter().take(2).enumerate() {
            for vertex in 0..4 {
                let read = mesh.read_channel(index, vertex, 2).expect("vertex");
                let expected = &data[vertex * STRIDE + 24 + 8 * channel..];
                assert_eq!(
                    read,
                    vec![
                        f32::from_le_bytes(expected[..4].try_into().unwrap()),
                        f32::from_le_bytes(expected[4..8].try_into().unwrap()),
                    ],
                    "texcoord {channel} of vertex {vertex} is unchanged"
                );
            }
        }
        // The two added channels are zero until a caller writes them.
        for slot in slots {
            assert_eq!(mesh.read_channel(slot, 3, 2), Some(vec![0.0, 0.0]));
        }
    }
}
