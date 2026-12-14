//! Mesh → Wavefront OBJ + MTL.
//!
//! Unity is left-handed and OBJ right-handed: x is negated and the triangle winding
//! reversed, so the model looks the same in common viewers.

use crate::classes::mesh::Mesh;
use crate::classes::mesh_data::ChannelValues;
use anyhow::{bail, Result};
use std::fmt::Write;

/// A material entry of the MTL file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjMaterial {
    /// `newmtl` name.
    pub name: String,
    /// Diffuse texture file name (`map_Kd`), relative to the MTL file.
    pub diffuse_texture: Option<String>,
}

fn floats(mesh: &Mesh, channel: usize) -> Option<(Vec<f32>, usize)> {
    let dim = (mesh.vertex_data.channels.get(channel)?.dimension & 0xf) as usize;
    match mesh.channel_values(channel).ok()? {
        ChannelValues::F32(v) if dim > 0 => Some((v, dim)),
        _ => None,
    }
}

/// Render `mesh` as OBJ text referencing `mtl_file`; sub-mesh `i` uses `materials[i]`
/// (or no material when the list is shorter). Returns `(obj, mtl)`.
pub fn mesh_to_obj(
    mesh: &Mesh,
    materials: &[ObjMaterial],
    mtl_file: &str,
) -> Result<(String, String)> {
    let Some((pos, pdim)) = floats(mesh, 0) else {
        bail!("mesh `{}` has no float position channel", mesh.name);
    };
    if pdim < 3 {
        bail!("position channel has {pdim} components");
    }
    let mut obj = String::new();
    let _ = writeln!(obj, "# unity-asset export of mesh `{}`", mesh.name);
    let _ = writeln!(obj, "mtllib {mtl_file}");
    let _ = writeln!(obj, "o {}", mesh.name.replace(char::is_whitespace, "_"));
    for p in pos.chunks(pdim) {
        let _ = writeln!(obj, "v {} {} {}", -p[0], p[1], p[2]);
    }
    let uv = floats(mesh, 4).filter(|(_, d)| *d >= 2);
    if let Some((uv, d)) = &uv {
        for t in uv.chunks(*d) {
            let _ = writeln!(obj, "vt {} {}", t[0], t[1]);
        }
    }
    let normals = floats(mesh, 1).filter(|(_, d)| *d >= 3);
    if let Some((n, d)) = &normals {
        for n in n.chunks(*d) {
            let _ = writeln!(obj, "vn {} {} {}", -n[0], n[1], n[2]);
        }
    }
    let face = |i: u32| {
        let k = i + 1;
        match (uv.is_some(), normals.is_some()) {
            (true, true) => format!("{k}/{k}/{k}"),
            (true, false) => format!("{k}/{k}"),
            (false, true) => format!("{k}//{k}"),
            (false, false) => format!("{k}"),
        }
    };
    for (si, sub) in mesh.sub_meshes.iter().enumerate() {
        let _ = writeln!(obj, "g submesh{si}");
        if let Some(m) = materials.get(si) {
            let _ = writeln!(obj, "usemtl {}", m.name);
        }
        for t in mesh.triangles(sub)? {
            let _ = writeln!(obj, "f {} {} {}", face(t[0]), face(t[2]), face(t[1]));
        }
    }
    let mut mtl = String::new();
    for m in materials {
        let _ = writeln!(mtl, "newmtl {}\nKd 1 1 1", m.name);
        if let Some(t) = &m.diffuse_texture {
            let _ = writeln!(mtl, "map_Kd {t}");
        }
        mtl.push('\n');
    }
    Ok((obj, mtl))
}
