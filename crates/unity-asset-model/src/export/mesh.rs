//! Mesh → neutral JSON: typed channel arrays, indices, sub-meshes, bounds, blend shapes.

use crate::classes::mesh::Mesh;
use crate::classes::mesh_data::{channel_name, format_name, ChannelValues};
use crate::classes::mesh_shapes::BlendShapeData;
use crate::math::Vec3;
use crate::types::Aabb;
use anyhow::Result;
use serde_json::{json, Value};

fn vec3(v: Vec3) -> Value {
    json!([v.x, v.y, v.z])
}

fn aabb(a: &Aabb) -> Value {
    json!({ "center": vec3(a.center), "extent": vec3(a.extent) })
}

fn values_json(v: &ChannelValues) -> Value {
    match v {
        ChannelValues::F32(a) => json!(a),
        ChannelValues::U8(a) => json!(a),
        ChannelValues::U32(a) => json!(a),
        ChannelValues::I32(a) => json!(a),
    }
}

/// The channel report: one entry per active channel with its layout, without the values.
pub fn channel_report(mesh: &Mesh) -> Result<Value> {
    let count = mesh.vertex_data.vertex_count as usize;
    let layouts = mesh.stream_layouts()?;
    let channels: Vec<Value> = mesh
        .active_channels()
        .iter()
        .map(|(i, c)| {
            let dim = (c.dimension & 0xf) as usize;
            json!({
                "index": i,
                "name": channel_name(*i),
                "stream": c.stream,
                "offset": c.offset,
                "format": c.format,
                "formatName": format_name(c.format),
                "dimension": dim,
                "count": count * dim,
            })
        })
        .collect();
    let streams: Vec<Value> = layouts
        .iter()
        .map(|s| {
            json!({
                "stream": s.stream,
                "stride": s.stride,
                "offset": s.offset,
                "byteLength": s.byte_len,
                "vertexCount": count,
                "strideTimesVertexCount": s.stride * count,
            })
        })
        .collect();
    Ok(json!({
        "vertexCount": count,
        "dataSize": mesh.vertex_data.data.len(),
        "channels": channels,
        "streams": streams,
    }))
}

/// Blend shape data as flat typed arrays per shape.
pub fn blend_shapes_json(b: &BlendShapeData) -> Value {
    let flat = |sel: &dyn Fn(&crate::classes::mesh_shapes::BlendShapeVertex) -> Vec3,
                first: usize,
                n: usize| {
        b.vertices
            .iter()
            .skip(first)
            .take(n)
            .flat_map(|v| sel(v).to_array())
            .collect::<Vec<f32>>()
    };
    let shapes: Vec<Value> = b
        .shapes
        .iter()
        .map(|s| {
            let (first, n) = (s.first_vertex as usize, s.vertex_count as usize);
            let indices: Vec<u32> = b
                .vertices
                .iter()
                .skip(first)
                .take(n)
                .map(|v| v.index)
                .collect();
            json!({
                "firstVertex": s.first_vertex,
                "vertexCount": s.vertex_count,
                "hasNormals": s.has_normals,
                "hasTangents": s.has_tangents,
                "indices": indices,
                "deltaVertices": flat(&|v| v.vertex, first, n),
                "deltaNormals": flat(&|v| v.normal, first, n),
                "deltaTangents": flat(&|v| v.tangent, first, n),
            })
        })
        .collect();
    let channels: Vec<Value> = b
        .channels
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "nameHash": c.name_hash,
                "frameIndex": c.frame_index,
                "frameCount": c.frame_count,
            })
        })
        .collect();
    json!({ "channels": channels, "shapes": shapes, "fullWeights": b.full_weights })
}

/// The whole mesh as neutral JSON. Channels carry typed values (`f32`/`u8`/`u32`/`i32`
/// flat arrays of `vertexCount × dimension`), indices are `u32` with `baseVertex` *not*
/// applied (sub-meshes carry it), plus sub-meshes, bounds, blend shapes and bind poses.
pub fn mesh_json(mesh: &Mesh) -> Result<Value> {
    let report = channel_report(mesh)?;
    let mut channels = Vec::new();
    for (i, c) in mesh.active_channels() {
        let values = mesh.channel_values(i)?;
        channels.push(json!({
            "index": i,
            "name": channel_name(i),
            "type": values.type_name(),
            "dimension": c.dimension & 0xf,
            "format": format_name(c.format),
            "values": values_json(&values),
        }));
    }
    let indices = mesh.indices()?;
    let sub_meshes: Vec<Value> = mesh
        .sub_meshes
        .iter()
        .map(|s| {
            json!({
                "firstByte": s.first_byte,
                "indexCount": s.index_count,
                "topology": s.topology,
                "baseVertex": s.base_vertex,
                "firstVertex": s.first_vertex,
                "vertexCount": s.vertex_count,
                "bounds": aabb(&s.local_aabb),
            })
        })
        .collect();
    let bind_pose: Vec<Value> = mesh.bind_pose.iter().map(|m| m.to_json()).collect();
    Ok(json!({
        "name": mesh.name,
        "layout": report,
        "channels": channels,
        "indexFormat": if mesh.index_format == 0 { "u16" } else { "u32" },
        "indexCount": indices.len(),
        "indices": indices,
        "subMeshes": sub_meshes,
        "bounds": aabb(&mesh.local_aabb),
        "blendShapes": blend_shapes_json(&mesh.shapes),
        "bindPose": bind_pose,
        "boneNameHashes": mesh.bone_name_hashes,
    }))
}
