//! Texture decoding and mesh invariants on the sample bundles.

mod common;

use unity_asset_model::classes::ids;
use unity_asset_model::classes::mesh::Mesh;
use unity_asset_model::classes::texture::Texture2D;
use unity_asset_model::export::mesh::mesh_json;
use unity_asset_model::export::texture::texture_png;
use unity_asset_model::Resolver;

/// Decode every texture to PNG and compare the IHDR size with the declared size.
fn textures(name: &str, expected: usize) {
    let Some(bundle) = common::open(name) else {
        return;
    };
    let resolver = Resolver::new(&bundle);
    let objects = resolver.of_class(ids::TEXTURE_2D);
    assert_eq!(objects.len(), expected, "{name}: texture count");
    let (mut streamed, mut crunch) = (0, 0);
    for o in objects {
        let tex: Texture2D = o.typed().expect("texture");
        streamed += usize::from(tex.stream_data.size > 0);
        crunch += usize::from(matches!(tex.texture_format, 28 | 29 | 64 | 65));
        let png = texture_png(&resolver, &tex).unwrap_or_else(|e| {
            panic!(
                "{name}: {} (format {}): {e:#}",
                tex.name, tex.texture_format
            )
        });
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
        let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
        assert_eq!(
            i64::from(w),
            i64::from(tex.width),
            "{name}: {} width",
            tex.name
        );
        assert_eq!(
            i64::from(h),
            i64::from(tex.height),
            "{name}: {} height",
            tex.name
        );
    }
    eprintln!("{name}: {expected} textures decoded ({streamed} streamed, {crunch} crunch)");
}

/// Check the vertex-buffer and index invariants of every mesh.
fn meshes(name: &str) {
    let Some(bundle) = common::open(name) else {
        return;
    };
    let resolver = Resolver::new(&bundle);
    let objects = resolver.of_class(ids::MESH);
    assert!(!objects.is_empty());
    let mut checked = 0;
    for o in &objects {
        let mesh: Mesh = o.typed().expect("mesh");
        let count = mesh.vertex_data.vertex_count as usize;
        let layouts = mesh.stream_layouts().expect("layouts");
        let mut end = 0usize;
        for s in &layouts {
            assert_eq!(
                s.offset,
                end.next_multiple_of(16),
                "{name}: {} stream offset",
                mesh.name
            );
            end = s.offset + s.byte_len;
            assert_eq!(
                s.stride * count,
                s.byte_len,
                "{name}: {} stream {} stride×count",
                mesh.name,
                s.stream
            );
        }
        if count > 0 {
            // The streams tile the buffer up to at most 15 bytes of alignment padding.
            let len = mesh.vertex_data.data.len();
            assert!(
                end <= len && len - end < 16,
                "{name}: {} data size",
                mesh.name
            );
            let pos = mesh.positions().expect("positions");
            assert_eq!(pos.len(), count);
            assert!(
                pos.iter()
                    .all(|p| p.x.is_finite() && p.y.is_finite() && p.z.is_finite()),
                "{name}: {} has a non-finite position",
                mesh.name
            );
        }
        for sub in &mesh.sub_meshes {
            let idx = mesh.submesh_indices(sub).expect("indices");
            assert_eq!(idx.len(), sub.index_count as usize);
            if sub.topology == 0 {
                let tris = mesh.triangles(sub).expect("triangles");
                assert_eq!(
                    idx.len(),
                    3 * tris.len(),
                    "{name}: {} indexCount",
                    mesh.name
                );
                assert!(tris
                    .iter()
                    .flatten()
                    .all(|&i| (i as usize) < count.max(1) + sub.base_vertex as usize));
            }
        }
        let json = mesh_json(&mesh).expect("mesh json");
        assert!(json.is_object());
        checked += 1;
    }
    eprintln!("{name}: {checked} meshes satisfy the invariants");
}

#[test]
fn sample_b_textures() {
    textures("sample_b.bundle", 141);
}

#[test]
fn sample_a_textures() {
    textures("sample_a.bundle", 222);
}

#[test]
fn sample_b_meshes() {
    meshes("sample_b.bundle");
}

#[test]
fn sample_a_meshes() {
    meshes("sample_a.bundle");
}
