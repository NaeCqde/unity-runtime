//! The input dispatch and the per-format loaders.
//!
//! [`load_bytes`] / [`load_any`] look at the leading bytes and pick the loader: a UnityFS bundle
//! (`.bundle`, `.assets`, `.vrca`, or any file whose first bytes are the UnityFS header). Each
//! loader fills a [`crate::model::RenderScene`] and drops the input bytes behind it.
//!
//! The bundle loader is the workhorse: it reads the [`unity_asset_io::Bundle`], builds the scene
//! node tree with [`unity_asset_model::scene::Scene::build`], walks every
//! [`MeshRenderer`] / [`SkinnedMeshRenderer`], and turns each into a [`RenderMesh`] with its
//! vertices, submeshes, bones, skin weights and animation clips. Materials and textures are
//! decoded to the flat RGBA8 the renderer samples.
//!
//! # Features
//!
//! Every loader is behind its own feature (`bundle`, `textures`, `animation`) and the filesystem
//! entry point is behind `fs`, so a consumer that only needs one input, or that cannot pay for the
//! texture decoders, leaves the rest of the parsing code out of the binary.
//!
//! # Where the parsing lives
//!
//! This module only turns already-parsed Unity objects into the render scene. Anything that reads a
//! Unity structure — the mesh vertex channels, the skin weights, the texture formats, the
//! animation-path hashes — belongs to the `unity-asset` crates, and is called from here
//! (`Mesh::vertex_stream`, `Mesh::skin_weights`, `Scene::path_hashes`, `unity_asset_textures`).

#[cfg(feature = "bundle")]
use std::collections::{HashMap, HashSet};
#[cfg(feature = "fs")]
use std::path::Path;

#[cfg(any(feature = "fs", feature = "bundle"))]
use anyhow::Context;
use anyhow::{bail, Result};

#[cfg(feature = "bundle")]
use unity_asset_io::Bundle;
#[cfg(feature = "animation")]
use unity_asset_model::classes::animation_clip::AnimationClip;
#[cfg(feature = "textures")]
use unity_asset_model::classes::texture::Texture2D;
#[cfg(feature = "bundle")]
use unity_asset_model::{
    classes::{
        ids,
        material::Material,
        mesh::Mesh,
        renderer::{MeshFilter, Renderer},
    },
    math::{Quat, Vec3},
    object::Resolver,
    scene::Scene,
};
#[cfg(feature = "textures")]
use unity_asset_textures::{decode as decode_texture, Format};

#[cfg(feature = "bundle")]
use crate::math::Mat4;
use crate::model::RenderScene;
#[cfg(feature = "textures")]
use crate::model::Texture;
#[cfg(feature = "animation")]
use crate::model::{
    Animation, BlendShapeKey, BlendShapeTrack, BoneTrack, CurveKey, MuscleTrack, RootTrack,
};
#[cfg(feature = "bundle")]
use crate::model::{
    BlendShape, BlendShapeDelta, BlendShapeFrame, Bone, Material as RenderMaterial, RenderLayer,
    RenderMesh, ShaderFamily, SkinWeights, SubMesh as RenderSubMesh, Surface,
};

/// The UnityFS magic: the first four bytes of every UnityFS bundle are `UnityFS`.
const UNITYFS_MAGIC: &[u8; 7] = b"UnityFS";

/// Load any supported Unity input from the filesystem into a render scene.
///
/// `path` is a file. The format is detected from the leading bytes, so a `.vrca`, a `.bundle` and a
/// bare `.assets` all load the same way.
#[cfg(feature = "fs")]
pub fn load_any(path: &Path) -> Result<RenderScene> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    load_bytes(&name, &bytes)
}

/// Load a render scene from in-memory bytes, when the caller already holds the file.
///
/// `name` is the input's file name, used only for the scene's human-readable name. The format is
/// detected from the leading bytes, so this is the entry point a WebAssembly build uses.
pub fn load_bytes(name: &str, bytes: &[u8]) -> Result<RenderScene> {
    if is_unityfs(bytes) {
        return load_bundle(name, bytes);
    }
    // Not a bundle. The other containers (.unitypackage, .unity, a project directory) are separate
    // loaders that land later; say which one this looks like instead of failing vaguely.
    if is_unitypackage(bytes) {
        bail!("the .unitypackage loader is not implemented yet")
    }
    bail!("unrecognised input: not a UnityFS bundle")
}

/// Whether `bytes` start with the UnityFS header.
fn is_unityfs(bytes: &[u8]) -> bool {
    bytes.len() >= UNITYFS_MAGIC.len() && &bytes[..UNITYFS_MAGIC.len()] == UNITYFS_MAGIC
}

/// Whether `bytes` look like a `.unitypackage` (a tar archive whose first entry is a directory or
/// a `asset` file). A tar header has the magic `ustar` at offset 257.
fn is_unitypackage(bytes: &[u8]) -> bool {
    bytes.len() > 262 && &bytes[257..262] == b"ustar"
}

// ---------------------------------------------------------------------------
// The bundle loader
// ---------------------------------------------------------------------------

/// Load a render scene from a UnityFS bundle.
///
/// This is the general path: every `.vrca`, `.bundle`, `.assets` and bare SerializedFile bundle
/// goes through here. The bundle is parsed, the scene node tree is built, and every renderer in
/// the scene becomes a [`RenderMesh`].
#[cfg(feature = "bundle")]
#[derive(Default)]
struct LoadCache {
    materials: HashMap<(usize, i32, i64), usize>,
    /// Resolved Shader assets by material-shader reference, for the real-shader path:
    /// the typed shader plus its extracted SPIR-V programs, shared by every material
    /// using that shader (their keyword variants still differ per material).
    #[cfg(feature = "real-shaders")]
    shaders: HashMap<(usize, i32, i64), Option<std::rc::Rc<CachedShader>>>,
    #[cfg(feature = "textures")]
    textures: HashMap<(usize, i32, i64, bool), usize>,
    meshes: HashMap<(usize, i32, i64), CachedMesh>,
}

#[cfg(feature = "bundle")]
#[derive(Clone)]
struct CachedMesh {
    vertex_data: Vec<f32>,
    vertex_count: u32,
    indices: Vec<u32>,
    submesh_counts: Vec<u32>,
    geometry_id: u64,
    /// The second UV set (lightmap UVs), empty when the mesh has none or the `world` feature
    /// that consumes it is off.
    uv2: Vec<[f32; 2]>,
}

/// The lightmap assignment and second UV set one renderer/mesh pair carries into the scene.
///
/// Both halves are needed to shade from a lightmap: the renderer's `m_LightmapIndex` /
/// `m_LightmapScaleOffset` select and place the atlas page, and the mesh's `TexCoord1` channel
/// addresses it. A renderer assigned a page whose mesh has no second UV set keeps its assignment
/// but no UVs, and [`crate::model::RenderMesh::lightmap_assignment`] turns that into the
/// ordinary-lighting fallback. Without the `world` feature neither half is extracted, so an
/// avatar-only build pays for neither the parsing nor the memory.
#[cfg(all(feature = "bundle", feature = "world"))]
fn lightmap_parts(
    renderer: &Renderer,
    mesh: &Mesh,
) -> (Option<crate::model::LightmapAssignment>, Vec<[f32; 2]>) {
    let Some(index) = renderer.lightmap_index() else {
        return (None, Vec::new());
    };
    let scale_offset = renderer
        .lightmap_scale_offset
        .map(|st| [st.x, st.y, st.z, st.w])
        .unwrap_or([1.0, 1.0, 0.0, 0.0]);
    let uv2 = mesh.uv2_stream().ok().flatten().unwrap_or_default();
    (
        Some(crate::model::LightmapAssignment {
            index,
            scale_offset,
        }),
        uv2,
    )
}

/// Without the `world` feature there are no lightmap pages to sample, so nothing is extracted.
#[cfg(all(feature = "bundle", not(feature = "world")))]
fn lightmap_parts(
    _renderer: &Renderer,
    _mesh: &Mesh,
) -> (Option<crate::model::LightmapAssignment>, Vec<[f32; 2]>) {
    (None, Vec::new())
}

/// If `ptr` points into Unity's external `Library/unity default resources` (or
/// `Resources/unity_builtin_extra`), map its fixed `path_id` to a built-in procedural primitive.
#[cfg(feature = "bundle")]
fn builtin_primitive(
    resolver: &Resolver<'_>,
    from_file: usize,
    ptr: unity_asset_model::types::PPtr,
) -> Option<crate::primitives::Primitive> {
    if ptr.file_id <= 0 {
        return None;
    }
    let file = resolver.bundle().files().get(from_file)?;
    let ext = file.externals().get((ptr.file_id - 1) as usize)?;
    if !crate::primitives::is_builtin_resources_path(&ext.path) {
        return None;
    }
    crate::primitives::Primitive::from_unity_path_id(ptr.path_id)
}

#[cfg(feature = "bundle")]
fn load_bundle(name: &str, bytes: &[u8]) -> Result<RenderScene> {
    let bundle = Bundle::from_bytes(bytes).context("parsing the UnityFS bundle")?;
    let resolver = Resolver::new(&bundle);
    let scene = Scene::build(&resolver).context("building the scene node tree")?;

    let mut out = RenderScene {
        name: name.to_string(),
        ..Default::default()
    };
    let mut cache = LoadCache::default();

    // Every renderer object in the bundle, in table order.
    let mut renderer_objects = resolver.of_class(ids::MESH_RENDERER);
    renderer_objects.extend(resolver.of_class(ids::SKINNED_MESH_RENDERER));

    // Renderer object -> the mesh it produced, so LODGroup membership (which
    // references renderers) can tag meshes after loading.
    let mut renderer_meshes: HashMap<(usize, i64), usize> = HashMap::new();
    // Each mesh's animation path (its renderer's node, relative to the
    // scene root), so a clip's blend-shape curves can find the mesh they
    // drive. Parallel to `out.meshes` while renderers are being added.
    let mut mesh_anim_paths: Vec<Option<String>> = Vec::new();
    // Each mesh's scene node, parallel to `mesh_anim_paths`: the
    // Animator evaluation resolves a clip's `m_IsActive` curves to
    // nodes and applies them to the meshes under them.
    let mut mesh_nodes: Vec<Option<usize>> = Vec::new();
    // Each mesh's renderer `m_Enabled`, parallel to `mesh_nodes`:
    // kept apart from `RenderMesh::active` so the Animator
    // evaluation can tell a disabled renderer from an inactive
    // GameObject when a clip toggles one of them.
    let mut mesh_enabled: Vec<bool> = Vec::new();
    // Terrain tree/detail prototype prefabs are instancing assets, not scene
    // objects; their renderers are extracted as prototype parts instead.
    #[cfg(feature = "world")]
    let prototype_renderers = terrain_prototype_renderers(&resolver);
    #[cfg(not(feature = "world"))]
    let prototype_renderers: HashSet<(usize, i64)> = HashSet::new();
    for obj in &renderer_objects {
        if prototype_renderers.contains(&(obj.file_index, obj.path_id())) {
            continue;
        }
        let renderer = obj
            .typed::<Renderer>()
            .with_context(|| format!("reading renderer {}", obj.path_id()))?;
        // A disabled renderer still becomes a mesh, marked inactive:
        // the Animator's initial state may enable it (an FX toggle),
        // and dropping it here would lose that. The renderer skips
        // inactive meshes at upload, so the cost is the parse only.
        let before = out.meshes.len();
        match add_renderer(
            &resolver,
            &scene,
            &mut out,
            &mut cache,
            &renderer,
            obj.file_index,
        ) {
            Ok(()) => {
                if out.meshes.len() > before {
                    renderer_meshes.insert((obj.file_index, obj.path_id()), before);
                    mesh_anim_paths.resize(out.meshes.len(), None);
                    mesh_nodes.resize(out.meshes.len(), None);
                    mesh_enabled.resize(out.meshes.len(), true);
                    mesh_enabled[before] = renderer.enabled;
                    let node = resolver
                        .resolve_opt(obj.file_index, renderer.game_object)
                        .and_then(|go| scene.by_game_object(go.file_index, go.path_id()));
                    mesh_nodes[before] = node;
                    mesh_anim_paths[before] = node.map(|node| scene.nodes[node].anim_path.clone());
                }
            }
            Err(e) => {
                // A malformed renderer should not sink the whole scene; skip it and keep going.
                eprintln!("unity-render: skipping renderer {}: {e:#}", obj.path_id());
            }
        }
    }

    // Animations: every AnimationClip in the bundle, bound to the bones of the meshes they
    // drive and to the blend-shape channels their curves drive.
    add_animations(
        &resolver,
        &scene,
        &mut out,
        &mesh_anim_paths,
        &mesh_nodes,
        &mesh_enabled,
    );

    // Unity uGUI canvases (ScreenSpace & WorldSpace) + WorldSpace 3D baking.
    add_ugui_canvases(&resolver, &scene, &mut out, &mut cache);

    // Scene-wide lighting and atmosphere: every Light component plus the single RenderSettings.
    #[cfg(feature = "world")]
    add_world(&resolver, &mut out, &mut cache);

    // World renderer components: LODGroups, lines, trails and sprites.
    #[cfg(feature = "world")]
    add_components(&resolver, &mut out, &mut cache, &renderer_meshes);
    #[cfg(not(feature = "world"))]
    let _ = &renderer_meshes;

    Ok(out)
}

/// The bundle loader, when this build has no bundle support.
#[cfg(not(feature = "bundle"))]
fn load_bundle(_name: &str, _bytes: &[u8]) -> Result<RenderScene> {
    bail!("this build has no UnityFS bundle support (enable the `bundle` feature)")
}

/// A mesh's blend-shape channels (`m_Shapes`) in the render model: each
/// channel's frames with their sparse deltas. A frame's normal/tangent
/// deltas are zeroed when the frame does not carry them, and a frame weight
/// the file does not state reads as 100 (Unity's single-frame default).
/// Malformed ranges (a frame or delta past the stored data) are clamped
/// away rather than failing the load: the rest of the mesh still draws.
#[cfg(feature = "bundle")]
fn blend_shapes_of(mesh: &Mesh) -> Vec<BlendShape> {
    let data = &mesh.shapes;
    data.channels
        .iter()
        .map(|channel| {
            let first = channel.frame_index.max(0) as usize;
            let count = channel.frame_count.max(0) as usize;
            let frames = (first..first.saturating_add(count))
                .filter_map(|frame_idx| {
                    let frame = data.shapes.get(frame_idx)?;
                    let start = frame.first_vertex as usize;
                    let end = start.saturating_add(frame.vertex_count as usize);
                    let deltas = data
                        .vertices
                        .get(start..end.min(data.vertices.len()))
                        .unwrap_or(&[])
                        .iter()
                        .map(|d| BlendShapeDelta {
                            index: d.index,
                            position: [d.vertex.x, d.vertex.y, d.vertex.z],
                            normal: if frame.has_normals {
                                [d.normal.x, d.normal.y, d.normal.z]
                            } else {
                                [0.0; 3]
                            },
                            tangent: if frame.has_tangents {
                                [d.tangent.x, d.tangent.y, d.tangent.z]
                            } else {
                                [0.0; 3]
                            },
                        })
                        .collect();
                    Some(BlendShapeFrame {
                        weight: data.full_weights.get(frame_idx).copied().unwrap_or(100.0),
                        deltas,
                    })
                })
                .collect();
            BlendShape {
                name: channel.name.clone(),
                frames,
            }
        })
        .collect()
}

/// Normalize a mesh's skin channels to the render model's four
/// influences per vertex. Unity stores as many influences as the
/// mesh was imported with — commonly two for a face or a wing — in
/// channels 12/13, so the flat arrays are `influences` long per
/// vertex, not four. Reading them as four shifts every later
/// vertex onto another vertex's bones and tears the mesh apart
/// (a head floating off the body, one wing folded onto the other).
/// Fewer than four influences pad with zero weight; more keep the
/// four strongest, renormalized.
#[cfg(feature = "bundle")]
fn normalize_skin(indices: Vec<u32>, weights: Vec<f32>, vertex_count: usize) -> SkinWeights {
    if vertex_count == 0 || indices.len() == vertex_count * 4 && weights.len() == vertex_count * 4 {
        return SkinWeights { indices, weights };
    }
    let influences = indices.len().checked_div(vertex_count).unwrap_or(0);
    if influences == 0 || !indices.len().is_multiple_of(vertex_count) {
        eprintln!(
            "unity-render: skin channels hold {} indices for {vertex_count} vertices;              keeping them as stored",
            indices.len()
        );
        return SkinWeights { indices, weights };
    }
    let mut out_indices = Vec::with_capacity(vertex_count * 4);
    let mut out_weights = Vec::with_capacity(vertex_count * 4);
    for vertex in 0..vertex_count {
        let mut pairs: Vec<(u32, f32)> = (0..influences)
            .map(|k| {
                (
                    indices[vertex * influences + k],
                    weights.get(vertex * influences + k).copied().unwrap_or(0.0),
                )
            })
            .collect();
        if pairs.len() > 4 {
            pairs.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            pairs.truncate(4);
            let sum: f32 = pairs.iter().map(|(_, w)| *w).sum();
            if sum > 0.0 {
                for pair in &mut pairs {
                    pair.1 /= sum;
                }
            }
        }
        for k in 0..4 {
            let (index, weight) = pairs.get(k).copied().unwrap_or((0, 0.0));
            out_indices.push(index);
            out_weights.push(weight);
        }
    }
    SkinWeights {
        indices: out_indices,
        weights: out_weights,
    }
}

/// Turn one [`Renderer`] into a [`RenderMesh`] and push it (plus its materials and textures) into
/// the scene.
#[cfg(feature = "bundle")]
fn add_renderer(
    resolver: &Resolver<'_>,
    scene: &Scene,
    out: &mut RenderScene,
    cache: &mut LoadCache,
    renderer: &Renderer,
    from_file: usize,
) -> Result<()> {
    // The mesh: the renderer's own mesh, or the mesh of a MeshFilter on the same game object.
    let mesh_ptr = match renderer.mesh {
        Some(p) if !p.is_null() => Some(p),
        _ => mesh_filter_mesh(resolver, renderer.game_object, from_file)?,
    };
    let mesh_ptr = match mesh_ptr {
        Some(p) => p,
        None => return Ok(()), // no mesh, nothing to draw
    };

    let skinned = renderer.class_id == ids::SKINNED_MESH_RENDERER;
    // Unity draws a renderer only while its GameObject is
    // activeInHierarchy (its own `m_IsActive` and every ancestor's)
    // and the renderer itself is enabled. The mesh is kept either
    // way, marked inactive, so the Animator's initial state can
    // still turn it on; see `RenderMesh::active`.
    let active =
        renderer.enabled && game_object_active(resolver, scene, renderer.game_object, from_file);
    let transform = world_matrix(resolver, renderer.game_object, from_file)?;

    // Built-in Unity primitives (`Library/unity default resources`): synthesize geometry from the
    // fixed pathID when the mesh lives in Unity's external default resources file.
    if let Some(primitive) = builtin_primitive(resolver, from_file, mesh_ptr) {
        let prim_mesh = crate::primitives::build(primitive);
        let material = match renderer.materials.first() {
            Some(p) if !p.is_null() => add_material(resolver, out, cache, p, from_file)?,
            _ => out.materials.len(),
        };
        let index_count = prim_mesh.indices.len() as u32;
        out.meshes.push(RenderMesh {
            vertex_data: prim_mesh.vertex_data,
            vertex_count: prim_mesh.vertex_count,
            indices: prim_mesh.indices,
            submeshes: vec![RenderSubMesh {
                index_start: 0,
                index_count,
                material,
            }],
            bones: Vec::new(),
            skin: None,
            blend_shapes: Vec::new(),
            blend_shape_weights: Vec::new(),
            animations: Vec::new(),
            bind_poses: Vec::new(),
            transform,
            geometry_id: Some(primitive.geometry_id()),
            layer: game_object_layer(resolver, renderer.game_object, from_file),
            // A synthesized primitive has no second UV set, so it is never lightmapped.
            uv2: Vec::new(),
            lightmap: None,
            lod: None,
            active,
        });
        return Ok(());
    }

    // Read (and cache for static meshes) the vertex and index streams so repeated props in a world
    // parse once and share a geometry_id for GPU instancing.
    let cache_key = (from_file, mesh_ptr.file_id, mesh_ptr.path_id);
    let (cached, bind_poses, skin, blend_shapes) = if !skinned {
        let cached = if let Some(hit) = cache.meshes.get(&cache_key) {
            hit.clone()
        } else {
            let mesh = resolver
                .typed::<Mesh>(from_file, mesh_ptr)
                .with_context(|| "reading the mesh")?;
            let vertex_data = mesh.vertex_stream()?;
            let vertex_count = mesh.vertex_data.vertex_count;
            let indices = mesh.indices().context("reading the index buffer")?;
            let submesh_counts: Vec<u32> = mesh.sub_meshes.iter().map(|s| s.index_count).collect();
            // The UV2 half of the lightmap assignment is a property of the mesh, so it caches
            // with the geometry; the index/scale-offset half is per renderer and read below.
            let (_, uv2) = lightmap_parts(renderer, &mesh);
            let tmp = RenderMesh {
                vertex_data,
                vertex_count,
                indices,
                uv2: uv2.clone(),
                ..Default::default()
            };
            let geometry_id = tmp.content_geometry_id();
            let entry = CachedMesh {
                vertex_data: tmp.vertex_data,
                vertex_count: tmp.vertex_count,
                indices: tmp.indices,
                submesh_counts,
                geometry_id,
                uv2,
            };
            cache.meshes.insert(cache_key, entry.clone());
            entry
        };
        (cached, Vec::new(), None, Vec::new())
    } else {
        let mesh = resolver
            .typed::<Mesh>(from_file, mesh_ptr)
            .with_context(|| "reading the mesh")?;
        let vertex_data = mesh.vertex_stream()?;
        let vertex_count = mesh.vertex_data.vertex_count;
        let indices = mesh.indices().context("reading the index buffer")?;
        let submesh_counts: Vec<u32> = mesh.sub_meshes.iter().map(|s| s.index_count).collect();
        let bind_poses = mesh
            .bind_pose
            .iter()
            .map(|m| m.m)
            .collect::<Vec<[f32; 16]>>();
        let skin = mesh
            .skin_weights()?
            .map(|(indices, weights)| normalize_skin(indices, weights, vertex_count as usize));
        let blend_shapes = blend_shapes_of(&mesh);
        let (_, uv2) = lightmap_parts(renderer, &mesh);
        let entry = CachedMesh {
            vertex_data,
            vertex_count,
            indices,
            submesh_counts,
            geometry_id: 0,
            uv2,
        };
        (entry, bind_poses, skin, blend_shapes)
    };

    let mut submeshes = Vec::new();
    let mut index_start = 0u32;
    for (sub_idx, &count) in cached.submesh_counts.iter().enumerate() {
        let mat_ptr = renderer
            .materials
            .get(sub_idx)
            .or_else(|| renderer.materials.last());
        let material = match mat_ptr {
            Some(p) if !p.is_null() => add_material(resolver, out, cache, p, from_file)?,
            _ => out.materials.len(),
        };
        submeshes.push(RenderSubMesh {
            index_start,
            index_count: count,
            material,
        });
        index_start += count;
    }
    // If the mesh has no submeshes but has indices, one submesh covering everything.
    if submeshes.is_empty() && !cached.indices.is_empty() {
        let material = match renderer.materials.first() {
            Some(p) if !p.is_null() => add_material(resolver, out, cache, p, from_file)?,
            _ => out.materials.len(),
        };
        submeshes.push(RenderSubMesh {
            index_start: 0,
            index_count: cached.indices.len() as u32,
            material,
        });
    }

    let bones = if skinned {
        build_bones(resolver, scene, renderer, from_file, &transform)?
    } else {
        Vec::new()
    };
    // `build_bones` appends ancestor transforms past the renderer's
    // own bones; their bind-pose entries are the identity (no vertex
    // skins to them), keeping `bind_poses` parallel to `bones`.
    let mut bind_poses = bind_poses;
    bind_poses.resize(bones.len(), Mat4::identity().0);

    // The assignment half is per renderer; the UV2 half came with the (possibly cached)
    // geometry. When this renderer is assigned a page but the cached geometry was first read
    // through an unassigned renderer — so no UV2 was extracted — read the mesh once more for
    // its second UV set rather than silently dropping this renderer's baked lighting.
    #[cfg(feature = "world")]
    let lightmap = renderer
        .lightmap_index()
        .map(|index| crate::model::LightmapAssignment {
            index,
            scale_offset: renderer
                .lightmap_scale_offset
                .map(|st| [st.x, st.y, st.z, st.w])
                .unwrap_or([1.0, 1.0, 0.0, 0.0]),
        });
    #[cfg(not(feature = "world"))]
    let lightmap = None;
    let mut uv2 = cached.uv2;
    let mut geometry_id = (!skinned).then_some(cached.geometry_id);
    if lightmap.is_some() && uv2.is_empty() {
        if let Ok(mesh) = resolver.typed::<Mesh>(from_file, mesh_ptr) {
            let (_, fresh) = lightmap_parts(renderer, &mesh);
            if !fresh.is_empty() {
                uv2 = fresh;
                // The cached geometry id was hashed without this UV2; drop it so the renderer
                // hashes the full vertex content (UV2 included) and does not share a GPU
                // buffer whose UV2 stream is zeros.
                geometry_id = None;
            }
        }
    }

    out.meshes.push(RenderMesh {
        vertex_data: cached.vertex_data,
        vertex_count: cached.vertex_count,
        indices: cached.indices,
        submeshes,
        bones,
        skin,
        blend_shapes,
        // The weights are the renderer's, parallel to the mesh's channels.
        blend_shape_weights: if skinned {
            renderer.blend_shape_weights.clone()
        } else {
            Vec::new()
        },
        animations: Vec::new(),
        bind_poses,
        transform,
        geometry_id,
        layer: game_object_layer(resolver, renderer.game_object, from_file),
        uv2,
        lightmap,
        lod: None,
        active,
    });
    Ok(())
}

/// Whether a GameObject is active in the hierarchy: its own
/// `m_IsActive` and every ancestor's, Unity's `activeInHierarchy`.
/// A GameObject the scene tree does not know (a renderer outside the
/// hierarchy) reads as active, matching the transform fallback.
#[cfg(feature = "bundle")]
fn game_object_active(
    resolver: &Resolver<'_>,
    scene: &Scene,
    go: unity_asset_model::types::PPtr,
    from_file: usize,
) -> bool {
    if go.is_null() {
        return true;
    }
    let Some(node) = resolver
        .resolve_opt(from_file, go)
        .and_then(|obj| scene.by_game_object(obj.file_index, obj.path_id()))
    else {
        return true;
    };
    active_in_hierarchy(scene, node)
}

/// `activeInHierarchy` for a scene node: the node and every ancestor
/// carry `m_IsActive`.
#[cfg(feature = "bundle")]
fn active_in_hierarchy(scene: &Scene, mut node: usize) -> bool {
    loop {
        if !scene.nodes[node].is_active {
            return false;
        }
        match scene.nodes[node].parent {
            Some(parent) => node = parent,
            None => return true,
        }
    }
}

/// Unity's built-in `UI` GameObject layer index (`m_Layer == 5`).
#[cfg(feature = "bundle")]
const UNITY_UI_LAYER: u32 = 5;

/// Map a Unity `GameObject`'s `m_Layer` to [`RenderLayer::Ui`] (layer 5) or [`RenderLayer::World`].
#[cfg(feature = "bundle")]
fn game_object_layer(
    resolver: &Resolver<'_>,
    go: unity_asset_model::types::PPtr,
    from_file: usize,
) -> RenderLayer {
    if go.is_null() {
        return RenderLayer::World;
    }
    let Some(obj) = resolver.resolve_opt(from_file, go) else {
        return RenderLayer::World;
    };
    match obj.typed::<unity_asset_model::classes::game_object::GameObject>() {
        Ok(game_object) if game_object.layer == UNITY_UI_LAYER => RenderLayer::Ui,
        _ => RenderLayer::World,
    }
}

/// The world matrix of a game object: its Transform chain, local TRS multiplied from the root down.
///
/// A scene places its objects through Transform components, so a renderer drawn without this puts
/// every mesh of a world at the origin, stacked. A bundle whose objects sit at the origin (a plain
/// avatar) gets the identity, which is the common case.
#[cfg(feature = "bundle")]
fn world_matrix(
    resolver: &Resolver<'_>,
    go: unity_asset_model::types::PPtr,
    from_file: usize,
) -> Result<Mat4> {
    use unity_asset_model::classes::transform::Transform;

    if go.is_null() {
        return Ok(Mat4::identity());
    }
    let Ok(game_object) = resolver
        .resolve_opt(from_file, go)
        .ok_or_else(|| anyhow::anyhow!("game object is missing"))?
        .typed::<unity_asset_model::classes::game_object::GameObject>()
    else {
        return Ok(Mat4::identity());
    };

    // The first Transform of the game object starts the chain.
    let mut next = None;
    for component in &game_object.components {
        if component.is_null() {
            continue;
        }
        if resolver.typed::<Transform>(from_file, *component).is_ok() {
            next = Some(*component);
            break;
        }
    }

    // Walk up to the root, collecting each local TRS.
    let mut chain = Vec::new();
    let mut guard = 0;
    while let Some(ptr) = next {
        guard += 1;
        if guard > 512 {
            // A cycle in a corrupt hierarchy: stop rather than hang.
            break;
        }
        let Some(object) = resolver.resolve_opt(from_file, ptr) else {
            break;
        };
        let transform = object.typed::<Transform>()?;
        chain.push(Mat4::from_trs(
            [
                transform.local_position.x,
                transform.local_position.y,
                transform.local_position.z,
            ],
            [
                transform.local_rotation.x,
                transform.local_rotation.y,
                transform.local_rotation.z,
                transform.local_rotation.w,
            ],
            [
                transform.local_scale.x,
                transform.local_scale.y,
                transform.local_scale.z,
            ],
        ));
        next = (!transform.father.is_null()).then_some(transform.father);
    }

    let mut world = Mat4::identity();
    for local in chain.iter().rev() {
        world = world.mul(local);
    }
    Ok(world)
}

/// The mesh of a [`MeshFilter`] on the game object `go`, when there is one.
#[cfg(feature = "bundle")]
fn mesh_filter_mesh(
    resolver: &Resolver<'_>,
    go: unity_asset_model::types::PPtr,
    from_file: usize,
) -> Result<Option<unity_asset_model::types::PPtr>> {
    if go.is_null() {
        return Ok(None);
    }
    let go_obj = match resolver.resolve_opt(from_file, go) {
        Some(o) => o,
        None => return Ok(None),
    };
    let go = go_obj.typed::<unity_asset_model::classes::game_object::GameObject>()?;
    for comp in &go.components {
        if comp.is_null() {
            continue;
        }
        if let Ok(filter) = resolver.typed::<MeshFilter>(from_file, *comp) {
            if !filter.mesh.is_null() {
                return Ok(Some(filter.mesh));
            }
        }
    }
    Ok(None)
}

/// Build the bone hierarchy of a skinned mesh from its [`Renderer::bones`].
///
/// The renderer's bones keep their order and indices — skin weights
/// and bind poses name them by index — so a null or unresolvable
/// entry stays as an identity placeholder instead of shifting every
/// later bone. Parent resolution is a separate pass over the whole
/// list, so a bone whose parent appears after it in `m_Bones` still
/// links to that parent.
///
/// A bone's father is often not itself a bone (the `Armature` above
/// the hips, an intermediate transform between two bones). Cutting
/// the chain there drops that ancestor's transform from the palette:
/// the bind-pose palette is then not the identity and the mesh draws
/// rotated or split apart. Ancestor transforms are therefore
/// appended after the renderer's bones (deduplicated, no vertex
/// skins to them) and the chain links through them, so the palette
/// accumulates the full hierarchy and a clip driving an intermediate
/// transform moves the bones under it.
///
/// The palette is `global × bind_pose` and the draw applies the
/// renderer's own world matrix (`RenderMesh::transform`) after it,
/// so at the bind pose the palette must be the identity: `global`
/// has to be the bone's world matrix relative to the renderer. When
/// the renderer's world matrix is not the identity, one shared
/// synthetic root carrying its inverse parents every chain top,
/// which normalizes the whole hierarchy into renderer space.
#[cfg(feature = "bundle")]
fn build_bones(
    resolver: &Resolver<'_>,
    scene: &Scene,
    renderer: &Renderer,
    from_file: usize,
    renderer_transform: &Mat4,
) -> Result<Vec<Bone>> {
    let mut builder = BoneBuilder {
        resolver,
        scene,
        from_file,
        bones: Vec::new(),
        filled: Vec::new(),
        index_of: HashMap::new(),
        renderer_space_root: None,
        renderer_transform: *renderer_transform,
    };
    // Reserve the renderer's bone slots first, in order, so ancestor
    // transforms appended during parent resolution never shift them.
    for (idx, bone_ptr) in renderer.bones.iter().enumerate() {
        builder.bones.push(Bone {
            parent: u32::MAX,
            name: format!("bone_{idx}"),
            path: String::new(),
            bind_local: Mat4::identity().0,
        });
        builder.filled.push(false);
        if bone_ptr.is_null() {
            eprintln!(
                "unity-render: skinned mesh bone {idx} is null; keeping an identity placeholder"
            );
            builder.filled[idx] = true;
            continue;
        }
        match resolver.resolve_opt(from_file, *bone_ptr) {
            Some(obj) => {
                builder
                    .index_of
                    .entry((obj.file_index, obj.path_id()))
                    .or_insert(idx as u32);
            }
            None => {
                eprintln!(
                    "unity-render: skinned mesh bone {idx} does not resolve; keeping an identity placeholder"
                );
                builder.filled[idx] = true;
            }
        }
    }
    for (idx, bone_ptr) in renderer.bones.iter().enumerate() {
        if !builder.filled[idx] {
            builder.fill(idx as u32, *bone_ptr, 0)?;
        }
    }
    Ok(builder.bones)
}

/// The state [`build_bones`] accumulates while resolving parents.
#[cfg(feature = "bundle")]
struct BoneBuilder<'a> {
    resolver: &'a Resolver<'a>,
    scene: &'a Scene,
    from_file: usize,
    bones: Vec<Bone>,
    /// Whether each bone's fields have been read from its Transform
    /// (a placeholder inserted before its parent resolves, so a
    /// hierarchy cycle terminates instead of recursing forever).
    filled: Vec<bool>,
    /// Transform identity (file index, path id) -> bone index, for
    /// the renderer's bones and every appended ancestor.
    index_of: HashMap<(usize, i64), u32>,
    /// The shared synthetic root carrying the inverse renderer
    /// transform, created on first use when that transform is not
    /// the identity.
    renderer_space_root: Option<u32>,
    renderer_transform: Mat4,
}

#[cfg(feature = "bundle")]
impl BoneBuilder<'_> {
    /// The bone index for the Transform `ptr` points at, appending it
    /// (and, recursively, its own ancestors) when it is not one of
    /// the renderer's bones. `None` when the pointer does not
    /// resolve.
    fn ensure(&mut self, ptr: unity_asset_model::types::PPtr, depth: usize) -> Result<Option<u32>> {
        if ptr.is_null() || depth > 512 {
            return Ok(None);
        }
        let Some(obj) = self.resolver.resolve_opt(self.from_file, ptr) else {
            return Ok(None);
        };
        let key = (obj.file_index, obj.path_id());
        if let Some(&idx) = self.index_of.get(&key) {
            if !self.filled[idx as usize] {
                self.fill(idx, ptr, depth)?;
            }
            return Ok(Some(idx));
        }
        let idx = self.bones.len() as u32;
        self.bones.push(Bone {
            parent: u32::MAX,
            name: format!("bone_{idx}"),
            path: String::new(),
            bind_local: Mat4::identity().0,
        });
        self.filled.push(false);
        self.index_of.insert(key, idx);
        self.fill(idx, ptr, depth)?;
        Ok(Some(idx))
    }

    /// Read bone `idx`'s name, animation path and bind-local matrix
    /// from its Transform, and link its parent: the father's bone
    /// (appended when the father is not itself a bone), or the
    /// renderer-space root at the top of the hierarchy.
    fn fill(&mut self, idx: u32, ptr: unity_asset_model::types::PPtr, depth: usize) -> Result<()> {
        // Mark first: a father chain that cycles back to this bone
        // finds it filled and stops.
        self.filled[idx as usize] = true;
        let Some(obj) = self.resolver.resolve_opt(self.from_file, ptr) else {
            return Ok(());
        };
        let transform = obj.typed::<unity_asset_model::classes::transform::Transform>()?;
        let path = self
            .scene
            .by_transform(obj.file_index, obj.path_id())
            .map(|node| self.scene.nodes[node].anim_path.clone())
            .unwrap_or_default();
        let name = self
            .resolver
            .resolve_opt(self.from_file, transform.game_object)
            .and_then(|o| o.name())
            .unwrap_or_else(|| format!("bone_{idx}"));
        let bind_local = trs_to_matrix(
            transform.local_position,
            transform.local_rotation,
            transform.local_scale,
        );
        let parent = if transform.father.is_null() {
            self.renderer_space_root()
        } else {
            match self.ensure(transform.father, depth + 1)? {
                Some(parent) if parent != idx => parent,
                _ => self.renderer_space_root(),
            }
        };
        let bone = &mut self.bones[idx as usize];
        bone.parent = parent;
        bone.name = name;
        bone.path = path;
        bone.bind_local = bind_local;
        Ok(())
    }

    /// The synthetic root that normalizes the hierarchy into
    /// renderer space, or `u32::MAX` when the renderer's world
    /// matrix already is the identity and no normalization is due.
    fn renderer_space_root(&mut self) -> u32 {
        if let Some(idx) = self.renderer_space_root {
            return idx;
        }
        let identity = Mat4::identity().0;
        let is_identity = self
            .renderer_transform
            .0
            .iter()
            .zip(identity.iter())
            .all(|(a, b)| (a - b).abs() <= 1e-6);
        if is_identity {
            return u32::MAX;
        }
        let idx = self.bones.len() as u32;
        self.bones.push(Bone {
            parent: u32::MAX,
            name: "(renderer space)".to_owned(),
            path: "(renderer space)".to_owned(),
            bind_local: self.renderer_transform.inverse().0,
        });
        self.filled.push(true);
        self.renderer_space_root = Some(idx);
        idx
    }
}

/// Build a column-major 4x4 from a local TRS.
#[cfg(feature = "bundle")]
fn trs_to_matrix(t: Vec3, r: Quat, s: Vec3) -> [f32; 16] {
    let m = crate::math::Mat4::from_trs([t.x, t.y, t.z], [r.x, r.y, r.z, r.w], [s.x, s.y, s.z]);
    m.0
}

// ---------------------------------------------------------------------------
// Materials and textures
// ---------------------------------------------------------------------------

/// Add a material (and its textures) to the scene, returning its index.
#[cfg(feature = "bundle")]
fn add_material(
    resolver: &Resolver<'_>,
    out: &mut RenderScene,
    cache: &mut LoadCache,
    ptr: &unity_asset_model::types::PPtr,
    from_file: usize,
) -> Result<usize> {
    use unity_asset_model::classes::material::{SurfaceMode, TexSlot};

    if ptr.is_null() {
        return Ok(out.materials.len());
    }
    let key = (from_file, ptr.file_id, ptr.path_id);
    if let Some(&existing) = cache.materials.get(&key) {
        return Ok(existing);
    }
    let mat: &Material = &resolver
        .typed::<Material>(from_file, *ptr)
        .with_context(|| "reading the material")?;

    // Every Unity property-name rule lives on `Material` in unity-asset; this side only resolves the
    // texture references it hands back and assembles the render-scene record. Resolve each slot into a
    // local option first so the push below owns `out` exclusively.
    let main_texture = mat
        .texture_slot(TexSlot::Main)
        .and_then(|t| add_texture(resolver, out, cache, &t, from_file, true).ok());
    let normal_map = mat
        .texture_slot(TexSlot::Normal)
        .and_then(|t| add_texture(resolver, out, cache, &t, from_file, false).ok());
    let mask_map = mat
        .texture_slot(TexSlot::Mask)
        .and_then(|t| add_texture(resolver, out, cache, &t, from_file, false).ok());
    let emission_map = if mat.emission_enabled() {
        mat.texture_slot(TexSlot::Emission)
            .and_then(|t| add_texture(resolver, out, cache, &t, from_file, true).ok())
    } else {
        None
    };

    // The real-shader path's half: the material's own compiled program (the keyword
    // variant its valid keywords select) and its full saved property sheet. Without
    // the feature neither is extracted and the material carries neither.
    #[cfg(feature = "real-shaders")]
    let (program, properties) = real_shader_parts(resolver, out, cache, mat, from_file);
    #[cfg(not(feature = "real-shaders"))]
    let (program, properties) = (None, Vec::new());

    // A depth-based shadow-blob shader (the head-pat shadow spheres
    // on avatars): its saved properties carry the depth curve it
    // fades by, and the reproduction path has no depth texture to
    // fade with. Drawing it as its saved opaque black colour puts
    // solid black spheres over the head and hands, so fall back to
    // fully transparent and say so.
    let depth_shadow =
        mat.saved.float("_DepthCurve").is_some() && mat.saved.float("_DepthTrend").is_some();
    if depth_shadow {
        eprintln!(
            "unity-render: material {:?} is a depth-shadow shader the reproduction path cannot fade; drawing it transparent",
            mat.name
        );
    }
    let mut color = mat.base_color();
    if depth_shadow {
        color[3] = 0.0;
    }
    out.materials.push(RenderMaterial {
        color,
        main_texture,
        normal_map,
        mask_map,
        emission_map,
        emission_color: mat.emission_color(),
        metallic: mat.metallic(),
        smoothness: mat.smoothness(),
        cutoff: mat.cutoff(),
        shader: mat.shader_family().to_string(),
        family: ShaderFamily::from_shader_name(mat.shader_family()),
        surface: if depth_shadow {
            Surface::Transparent
        } else {
            match mat.surface_mode() {
                SurfaceMode::Opaque => Surface::Opaque,
                SurfaceMode::Cutout => Surface::Cutout,
                SurfaceMode::Transparent => Surface::Transparent,
            }
        },
        queue: mat.render_queue(),
        name: mat.name.clone(),
        unlit: false,
        program,
        properties,
    });
    let idx = out.materials.len() - 1;
    cache.materials.insert(key, idx);
    Ok(idx)
}

/// One resolved Shader asset, cached across the materials that use it.
#[cfg(feature = "real-shaders")]
struct CachedShader {
    /// The typed shader (parsed form: keyword names, properties, sub-shaders/passes).
    shader: unity_asset_model::classes::shader::Shader,
    /// Its extracted SPIR-V programs (SMOL-V ones decoded), by platform row and
    /// segment index.
    spirv: Vec<unity_asset_model::classes::shader::ExtractedProgram>,
}

/// Resolve a material's own compiled shader program and property sheet (the
/// `real-shaders` feature), or `(None, [])` when there is no usable SPIR-V program:
/// the shader reference does not resolve inside the bundle (a built-in/external
/// shader), the Shader object carries no parsed form this loader can read, the
/// selected keyword variant has no compiled program, or the program bytes hold no
/// SPIR-V (DXBC-only, source text; SMOL-V programs arrive decoded). Every such case is the
/// reproduction path's material, never a load error.
#[cfg(feature = "real-shaders")]
fn real_shader_parts(
    resolver: &Resolver<'_>,
    out: &mut RenderScene,
    cache: &mut LoadCache,
    mat: &Material,
    from_file: usize,
) -> (
    Option<crate::model::RealShaderPass>,
    Vec<crate::model::MaterialProperty>,
) {
    use unity_asset_model::classes::shader::{select_variant, Shader, ShaderStage};

    if mat.shader.is_null() {
        return (None, Vec::new());
    }
    let key = (from_file, mat.shader.file_id, mat.shader.path_id);
    let cached = cache.shaders.entry(key).or_insert_with(|| {
        let object = resolver.resolve_opt(from_file, mat.shader)?;
        if object.class_id() != ids::SHADER {
            return None;
        }
        let shader = object.typed::<Shader>().ok()?;
        let body = object.file.object_bytes(object.entry)?;
        let spirv = Shader::spirv_programs_from_bytes(body).ok()?;
        if spirv.is_empty() {
            return None;
        }
        Some(std::rc::Rc::new(CachedShader { shader, spirv }))
    });
    let Some(cached) = cached.clone() else {
        return (None, Vec::new());
    };
    let shader = &cached.shader;
    let keyword_names = &shader.parsed_form.keyword_names;
    let enabled = &mat.valid_keywords;

    // Passes that do not draw colour into the frame are never the pass a renderer
    // shades with; the forward passes are preferred, an untagged pass is next.
    // Tag keys and values come back upper-cased from player bundles
    // (`LIGHTMODE` = `FORWARDBASE`), so both compare case-insensitively.
    let pass_rank = |pass: &unity_asset_model::classes::shader::PassInfo| -> Option<u8> {
        let light_mode = pass
            .render_state()
            .tags
            .into_iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("LightMode"))
            .map(|(_, value)| value);
        let rank = match light_mode.as_deref() {
            Some(value)
                if [
                    "ForwardBase",
                    "UniversalForward",
                    "UniversalForwardOnly",
                    "SRPDefaultUnlit",
                    "Always",
                ]
                .iter()
                .any(|want| value.eq_ignore_ascii_case(want)) =>
            {
                Some(0)
            }
            None => Some(1),
            Some(value) if value.eq_ignore_ascii_case("ForwardAdd") => Some(2),
            Some(_) => None,
        }?;
        // An outline pass carries the same LightMode as the pass it outlines;
        // it must never be the one a material shades with.
        let outline = pass.name.to_ascii_uppercase().contains("OUTLINE");
        Some(rank + if outline { 10 } else { 0 })
    };
    let mut program = None;
    // The first sub-shader is the one Unity renders with (later ones are
    // lower-LOD fallbacks); a usable pass in a later one does not replace it.
    if let Some(sub_shader) = shader.parsed_form.sub_shaders.first() {
        let mut passes = sub_shader.passes();
        passes.sort_by_key(|pass| pass_rank(pass).unwrap_or(u8::MAX));
        'passes: for pass in &passes {
            if pass_rank(pass).is_none() {
                continue;
            }
            let vertex = select_variant(
                pass.stage_programs(ShaderStage::Vertex),
                keyword_names,
                enabled,
            );
            let fragment = select_variant(
                pass.stage_programs(ShaderStage::Fragment),
                keyword_names,
                enabled,
            );
            let (Some(vertex), Some(fragment)) = (vertex, fragment) else {
                continue;
            };
            if vertex.blob_index < 0 || fragment.blob_index < 0 {
                continue;
            }
            // `m_BlobIndex` is the sub-blob index within a platform row's
            // segment: both stages must come from the same row (the same
            // platform compile).
            let mut rows: Vec<usize> = cached.spirv.iter().map(|p| p.platform_row).collect();
            rows.sort_unstable();
            rows.dedup();
            let find = |row: usize, blob_index: i64| {
                cached
                    .spirv
                    .iter()
                    .find(|p| p.platform_row == row && p.blob_index as i64 == blob_index)
            };
            for row in rows {
                let (Some(v), Some(f)) =
                    (find(row, vertex.blob_index), find(row, fragment.blob_index))
                else {
                    continue;
                };
                let mut keywords = vertex.keywords(keyword_names);
                for keyword in fragment.keywords(keyword_names) {
                    if !keywords.contains(&keyword) {
                        keywords.push(keyword);
                    }
                }
                program = Some(crate::model::RealShaderPass {
                    shader_name: shader.parsed_form.name.clone(),
                    pass_name: pass.name.clone(),
                    keywords,
                    vertex_spirv: v.bytes.clone(),
                    fragment_spirv: f.bytes.clone(),
                    channels: vertex.channels.clone(),
                    state: convert_pass_state(&pass.render_state()),
                });
                break 'passes;
            }
        }
    }
    let Some(program) = program else {
        return (None, Vec::new());
    };

    // The full saved property sheet, by name, with the shader's declared defaults
    // filling the properties the material saved no value for. Texture slots decode
    // through the same cache as the reproduction slots, so a texture both paths use
    // uploads once (the sRGB guess below matches the reproduction slots' for the
    // common names; a mismatch only costs a second decode of that texture).
    use crate::model::{MaterialProperty, MaterialPropertyValue};
    let default_name = |name: &str| -> String {
        shader
            .parsed_form
            .props
            .iter()
            .find(|p| p.name == name)
            .map(|p| p.def_texture_name.clone())
            .unwrap_or_default()
    };
    let mut properties: Vec<MaterialProperty> = Vec::new();
    for (name, tex) in &mat.saved.tex_envs {
        let lower = name.to_ascii_lowercase();
        let srgb = !(lower.contains("normal")
            || lower.contains("bump")
            || lower.contains("mask")
            || lower.contains("metallic")
            || lower.contains("rough")
            || lower.contains("occlusion")
            || lower.contains("height"));
        let index = if tex.texture.is_null() {
            None
        } else {
            add_texture(resolver, out, cache, &tex.texture, from_file, srgb)
                .ok()
                .filter(|&i| i < out.textures.len())
        };
        properties.push(MaterialProperty {
            name: name.clone(),
            value: MaterialPropertyValue::Texture {
                index,
                scale: [tex.scale.x, tex.scale.y],
                offset: [tex.offset.x, tex.offset.y],
                default_name: default_name(name),
            },
        });
    }
    for (name, value) in &mat.saved.floats {
        properties.push(MaterialProperty {
            name: name.clone(),
            value: MaterialPropertyValue::Float(*value),
        });
    }
    for (name, value) in &mat.saved.ints {
        properties.push(MaterialProperty {
            name: name.clone(),
            value: MaterialPropertyValue::Int(*value),
        });
    }
    for (name, color) in &mat.saved.colors {
        properties.push(MaterialProperty {
            name: name.clone(),
            value: MaterialPropertyValue::Color([color.r, color.g, color.b, color.a]),
        });
    }
    for prop in &shader.parsed_form.props {
        if properties.iter().any(|p| p.name == prop.name) {
            continue;
        }
        // `m_Type`: 0 colour, 1 vector, 2 float, 3 range, 4 texture, 5 int.
        let value = match prop.prop_type {
            0 | 1 => MaterialPropertyValue::Color(prop.def_value),
            2 | 3 => MaterialPropertyValue::Float(prop.def_value[0]),
            4 => MaterialPropertyValue::Texture {
                index: None,
                scale: [1.0, 1.0],
                offset: [0.0, 0.0],
                default_name: prop.def_texture_name.clone(),
            },
            5 => MaterialPropertyValue::Int(prop.def_value[0] as i32),
            _ => continue,
        };
        properties.push(MaterialProperty {
            name: prop.name.clone(),
            value,
        });
    }
    (Some(program), properties)
}

/// Unity-asset's typed pass render state in the core model's renderer terms.
#[cfg(feature = "real-shaders")]
fn convert_pass_state(
    state: &unity_asset_model::classes::shader::PassRenderState,
) -> crate::model::PassRenderState {
    use crate::model::{BlendFactor as Factor, BlendOp as Op, BlendState, CullMode, DepthCompare};
    use unity_asset_model::classes::shader::{
        BlendFactor as UnityFactor, BlendOp as UnityOp, CompareFunction, CullMode as UnityCull,
    };
    let factor = |f: UnityFactor| match f {
        UnityFactor::Zero => Factor::Zero,
        UnityFactor::One => Factor::One,
        UnityFactor::DstColor => Factor::DstColor,
        UnityFactor::SrcColor => Factor::SrcColor,
        UnityFactor::OneMinusDstColor => Factor::OneMinusDstColor,
        UnityFactor::SrcAlpha => Factor::SrcAlpha,
        UnityFactor::OneMinusSrcAlpha => Factor::OneMinusSrcAlpha,
        UnityFactor::DstAlpha => Factor::DstAlpha,
        UnityFactor::OneMinusDstAlpha => Factor::OneMinusDstAlpha,
        UnityFactor::SrcAlphaSaturate => Factor::SrcAlphaSaturate,
        UnityFactor::OneMinusSrcColor => Factor::OneMinusSrcColor,
    };
    let op = |o: UnityOp| match o {
        UnityOp::Add => Op::Add,
        UnityOp::Sub => Op::Sub,
        UnityOp::RevSub => Op::RevSub,
        UnityOp::Min => Op::Min,
        UnityOp::Max => Op::Max,
    };
    let blend = match (state.blend.src_blend, state.blend.dst_blend) {
        (Some(src), Some(dst)) => Some(BlendState {
            src: factor(src),
            dst: factor(dst),
            op: state.blend.blend_op.map(op).unwrap_or(Op::Add),
        }),
        _ => None,
    };
    let blend_alpha = match (state.blend.src_blend_alpha, state.blend.dst_blend_alpha) {
        (Some(src), Some(dst)) => Some(BlendState {
            src: factor(src),
            dst: factor(dst),
            op: state.blend.blend_op_alpha.map(op).unwrap_or(Op::Add),
        }),
        _ => None,
    };
    crate::model::PassRenderState {
        blend,
        blend_alpha,
        color_mask: state.blend.color_mask,
        depth_test: state.depth_test.map(|c| match c {
            CompareFunction::Disabled => DepthCompare::Disabled,
            CompareFunction::Never => DepthCompare::Never,
            CompareFunction::Less => DepthCompare::Less,
            CompareFunction::Equal => DepthCompare::Equal,
            CompareFunction::LessEqual => DepthCompare::LessEqual,
            CompareFunction::Greater => DepthCompare::Greater,
            CompareFunction::NotEqual => DepthCompare::NotEqual,
            CompareFunction::GreaterEqual => DepthCompare::GreaterEqual,
            CompareFunction::Always => DepthCompare::Always,
        }),
        depth_write: state.depth_write,
        cull: state.cull.map(|c| match c {
            UnityCull::Off => CullMode::Off,
            UnityCull::Front => CullMode::Front,
            UnityCull::Back => CullMode::Back,
        }),
        offset: state.offset,
        alpha_to_mask: state.alpha_to_mask,
    }
}

/// Add a texture (and decode it to RGBA8) to the scene, returning its index.
#[cfg(feature = "textures")]
fn add_texture(
    resolver: &Resolver<'_>,
    out: &mut RenderScene,
    cache: &mut LoadCache,
    ptr: &unity_asset_model::types::PPtr,
    from_file: usize,
    srgb: bool,
) -> Result<usize> {
    if ptr.is_null() {
        return Ok(out.textures.len());
    }
    let key = (from_file, ptr.file_id, ptr.path_id, srgb);
    if let Some(&existing) = cache.textures.get(&key) {
        return Ok(existing);
    }
    let tex: &Texture2D = &resolver
        .typed::<Texture2D>(from_file, *ptr)
        .with_context(|| "reading the texture")?;

    let format = Format::from_unity_texture_format(tex.texture_format)
        .ok_or_else(|| anyhow::anyhow!("unknown texture format {}", tex.texture_format))?;
    // The pixel bytes are inline (`image data`) for small textures and streamed into a `.resS`
    // resource for the rest: a streamed Texture2D carries an empty `image_data` and a
    // `m_StreamData` {offset, size, path} instead. Read whichever the texture actually carries.
    let pixels: &[u8] = if !tex.image_data.is_empty() {
        &tex.image_data
    } else if tex.stream_data.size > 0 && !tex.stream_data.path.is_empty() {
        let start = tex.stream_data.offset as usize;
        let end = start.saturating_add(tex.stream_data.size as usize);
        resolver
            .resource(&tex.stream_data.path)
            .and_then(|res| res.get(start..end))
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "streamed texture {} ({} bytes at offset {} in {:?}) is not in the bundle",
                    tex.name,
                    tex.stream_data.size,
                    tex.stream_data.offset,
                    tex.stream_data.path
                )
            })?
    } else {
        &[]
    };
    let data = decode_texture(format, tex.width as u32, tex.height as u32, pixels)
        .context("decoding the texture")?;

    out.textures.push(Texture {
        width: tex.width as u32,
        height: tex.height as u32,
        data,
        name: tex.name.clone(),
        srgb,
    });
    let idx = out.textures.len() - 1;
    cache.textures.insert(key, idx);
    Ok(idx)
}

/// A build without animation: a scene carries no clips, so the viewer draws the bind pose and no
/// time is spent walking the clip curve data.
#[cfg(all(feature = "bundle", not(feature = "animation")))]
fn add_animations(
    _resolver: &Resolver<'_>,
    _scene: &Scene,
    _out: &mut RenderScene,
    _mesh_anim_paths: &[Option<String>],
    _mesh_nodes: &[Option<usize>],
    _mesh_enabled: &[bool],
) {
}

/// A build without the texture decoders: any texture the material points at is skipped, so the
/// surface is drawn with its tint colour only.
#[cfg(all(feature = "bundle", not(feature = "textures")))]
fn add_texture(
    _resolver: &Resolver<'_>,
    out: &mut RenderScene,
    _cache: &mut LoadCache,
    _ptr: &unity_asset_model::types::PPtr,
    _from_file: usize,
    _srgb: bool,
) -> Result<usize> {
    Ok(out.textures.len())
}

// ---------------------------------------------------------------------------
// Animations
// ---------------------------------------------------------------------------

/// Add every AnimationClip in the bundle to the scene, bound to the bones of the meshes they
/// drive and to the blend-shape channels their `blendShape.<name>` curves drive.
///
/// A non-legacy clip's generic bindings carry a `path` hash (the CRC-32 of the animated
/// object's animation path relative to the Animator root) and, for a blend-shape weight, an
/// `attribute` hash that is the CRC-32 of the channel name; a Transform binding (typeID 4)
/// instead carries the property number in `attribute` (1 position, 2 rotation, 3 scale,
/// 4 Euler angles) and owns that vector's curves. A legacy clip's `m_FloatCurves` carry the
/// same information as strings (`path`, `blendShape.<name>`, `m_LocalPosition.x`, ...).
/// Either way a curve is attached to the mesh whose renderer or bone sits at that path; when
/// no mesh matches the full path (the Animator sits below the scene root, so binding paths
/// are relative to it), a unique suffix match is used instead. The clip itself is attached
/// to every mesh with bones (the common avatar case: one skeleton) and to any mesh it drives
/// blend shapes on, with only that mesh's own bone and blend-shape tracks.
///
/// A humanoid clip's Animator bindings (customType 8) decode against the bundle's Avatar:
/// muscle curves (attribute 42..=136) group onto the human bones they rotate, carrying the
/// avatar axes that turn them into local rotations, and the root-motion curves
/// (attribute 7..=13) resolve onto the hips bone with a calibration that reproduces the
/// bind pose at the reference root pose. The IK-goal curves (attribute 14..=41) are not
/// applied — there is no IK solver to feed yet — and a generic Transform track on a
/// humanoid bone wins over its muscle/root pose at sample time.
///
/// After the individual clips, the Animator's initial state is evaluated (see the
/// Animator section below) and merged into a composed animation at the head of each
/// mesh's list, where playback reads it, with the initial visibility and blend-shape
/// weights baked into the mesh.
#[cfg(feature = "animation")]
fn add_animations(
    resolver: &Resolver<'_>,
    scene: &Scene,
    out: &mut RenderScene,
    mesh_anim_paths: &[Option<String>],
    mesh_nodes: &[Option<usize>],
    mesh_enabled: &[bool],
) {
    // The avatar a humanoid clip's muscle and root curves decode
    // against, when the bundle carries one.
    let rig = humanoid_rig(resolver);
    // Each mesh's bones' path hashes (exact, then every suffix), computed
    // once: a clip's Transform bindings resolve against them per mesh.
    let bone_hashes: Vec<Vec<(u32, Vec<u32>)>> = out
        .meshes
        .iter()
        .map(|mesh| {
            mesh.bones
                .iter()
                .map(|bone| path_hashes(&bone.path))
                .collect()
        })
        .collect();
    // Where each clip landed in each mesh's animation list, and each
    // clip's visibility curves: the Animator evaluation below picks
    // clips by object identity and merges them.
    let mut clip_index: Vec<HashMap<(usize, i64), usize>> = vec![HashMap::new(); out.meshes.len()];
    let mut clip_active_curves: HashMap<(usize, i64), Vec<ActiveCurve>> = HashMap::new();
    let mut clip_count = 0usize;
    for obj in &resolver.of_class(ids::ANIMATION_CLIP) {
        let clip = match obj.typed::<AnimationClip>() {
            Ok(c) => c,
            Err(_) => continue,
        };
        clip_count += 1;
        let key = (obj.file_index, obj.path_id());
        let curves = active_curves(&clip);
        if !curves.is_empty() {
            clip_active_curves.insert(key, curves);
        }
        let decoded = decode_bone_tracks(&clip);
        let humanoid = rig.as_ref().map(|rig| decode_humanoid(&clip, rig));
        let blend_tracks = blend_shape_tracks(&clip, out, mesh_anim_paths);
        for (mesh_idx, mesh) in out.meshes.iter_mut().enumerate() {
            let blend = blend_tracks.get(mesh_idx).cloned().unwrap_or_default();
            if mesh.bones.is_empty() && blend.is_empty() {
                continue;
            }
            let tracks = resolve_bone_tracks(&decoded, mesh, &bone_hashes[mesh_idx]);
            let (muscle_tracks, root_track) = match (&rig, &humanoid) {
                (Some(rig), Some(humanoid)) => (
                    resolve_muscle_tracks(humanoid, mesh),
                    resolve_root_track(humanoid, rig, scene, mesh),
                ),
                _ => (Vec::new(), None),
            };
            clip_index[mesh_idx].insert(key, mesh.animations.len());
            mesh.animations.push(Animation {
                name: clip.name.clone(),
                length: clip_length(&clip),
                tracks,
                muscle_tracks,
                root_track,
                blend_shape_tracks: blend,
            });
        }
    }

    // The Animator's initial state, merged over the individual
    // clips: without it playback would take the first clip in the
    // bundle, which for an avatar is an empty proxy and the bind
    // pose. A bundle with clips but no controller to evaluate keeps
    // that first-clip playback, with a warning.
    let selected = animator_initial_clips(resolver);
    if selected.is_empty() {
        if clip_count > 0 {
            eprintln!(
                "unity-render: no Animator controller to evaluate; playing the first animation clip"
            );
        }
        return;
    }

    // Bake the initial visibility: each selected clip's `m_IsActive`
    // curves set their node's own flag (a partial blend weight
    // interpolates against the authored flag), `m_Enabled` curves
    // set their meshes' renderer flag, and a mesh is then active
    // only while its whole hierarchy is.
    let mut node_self_active: Vec<bool> = scene.nodes.iter().map(|n| n.is_active).collect();
    let mut enabled_state: Vec<bool> = (0..out.meshes.len())
        .map(|i| mesh_enabled.get(i).copied().unwrap_or(true))
        .collect();
    for clip in &selected {
        let Some(curves) = clip_active_curves.get(&clip.key) else {
            continue;
        };
        for curve in curves {
            let Some(value) = curve_value_at(&curve.keys, 0.0) else {
                continue;
            };
            for target in active_curve_targets(scene, curve) {
                if std::env::var_os("UNITY_RENDER_DEBUG_ANIMATOR").is_some() {
                    eprintln!(
                        "animator-debug: active curve path={:?} hash={:?} value={} weight={} role={:?} target={:?}",
                        curve.path,
                        curve.path_hash,
                        value,
                        clip.weight,
                        clip.role,
                        scene.nodes.get(target).map(|n| n.anim_path.as_str()),
                    );
                }
                if curve.renderer_enabled {
                    for (mesh_idx, node) in mesh_nodes.iter().enumerate() {
                        if *node == Some(target) && mesh_idx < enabled_state.len() {
                            let authored = if enabled_state[mesh_idx] { 1.0 } else { 0.0 };
                            let effective =
                                authored + clip.weight.clamp(0.0, 1.0) * (value - authored);
                            enabled_state[mesh_idx] = effective > 0.5;
                        }
                    }
                } else if let Some(slot) = node_self_active.get_mut(target) {
                    let authored = if *slot { 1.0 } else { 0.0 };
                    let effective = authored + clip.weight.clamp(0.0, 1.0) * (value - authored);
                    *slot = effective > 0.5;
                }
            }
        }
    }
    for (mesh_idx, mesh) in out.meshes.iter_mut().enumerate() {
        let hierarchy_active = match mesh_nodes.get(mesh_idx).copied().flatten() {
            Some(mut node) => loop {
                if !node_self_active.get(node).copied().unwrap_or(true) {
                    break false;
                }
                match scene.nodes[node].parent {
                    Some(parent) => node = parent,
                    None => break true,
                }
            },
            None => true,
        };
        mesh.active = enabled_state.get(mesh_idx).copied().unwrap_or(true) && hierarchy_active;
    }

    // Each mesh's humanoid bone indices, for the FX mask above.
    let humanoid_bones: Vec<std::collections::HashSet<usize>> = out
        .meshes
        .iter()
        .map(|mesh| match &rig {
            Some(rig) => rig
                .bones
                .iter()
                .flat_map(|bone| bones_at_path(mesh, &bone.path))
                .collect(),
            None => std::collections::HashSet::new(),
        })
        .collect();

    // Merge the selected clips in layer order into one composed
    // animation per mesh and put it first, where playback reads it.
    // Bone, muscle and blend-shape tracks append in order, so a
    // later layer's track wins the axes it drives when sampled; the
    // root track is a single slot and the later layer replaces it.
    for (mesh_idx, mesh) in out.meshes.iter_mut().enumerate() {
        let mut composed = Animation {
            name: "(animator initial state)".to_owned(),
            length: 0.0,
            tracks: Vec::new(),
            muscle_tracks: Vec::new(),
            root_track: None,
            blend_shape_tracks: Vec::new(),
        };
        for clip in &selected {
            let Some(&index) = clip_index[mesh_idx].get(&clip.key) else {
                continue;
            };
            let source = &mesh.animations[index];
            if source.length.is_finite() && source.length <= 60.0 {
                composed.length = composed.length.max(source.length);
            }
            match clip.role {
                PlayableRole::Full => {
                    composed.tracks.extend(source.tracks.iter().cloned());
                    composed
                        .muscle_tracks
                        .extend(source.muscle_tracks.iter().cloned());
                    if source.root_track.is_some() {
                        composed.root_track = source.root_track.clone();
                    }
                }
                PlayableRole::Gesture => {
                    composed.tracks.extend(source.tracks.iter().cloned());
                    composed
                        .muscle_tracks
                        .extend(source.muscle_tracks.iter().cloned());
                }
                PlayableRole::Fx => {
                    // Humanoid muscle/root curves are masked out on
                    // the FX layer; Transform tracks on humanoid
                    // bones are too, but tracks on other bones
                    // (wings, hair, props) play.
                    composed.tracks.extend(
                        source
                            .tracks
                            .iter()
                            .filter(|track| {
                                !humanoid_bones[mesh_idx].contains(&(track.bone as usize))
                            })
                            .cloned(),
                    );
                }
            }
            for track in &source.blend_shape_tracks {
                let mut track = track.clone();
                let weight = clip.weight.clamp(0.0, 1.0);
                if weight < 1.0 {
                    // A partial-weight blend-shape clip interpolates
                    // between the authored weight and the curve.
                    let authored = mesh
                        .blend_shape_weights
                        .get(track.channel as usize)
                        .copied()
                        .unwrap_or(0.0);
                    for key in &mut track.keys {
                        key.coeff = [
                            key.coeff[0] * weight,
                            key.coeff[1] * weight,
                            key.coeff[2] * weight,
                            authored + weight * (key.coeff[3] - authored),
                        ];
                    }
                }
                composed.blend_shape_tracks.push(track);
            }
        }
        // Bake the blend-shape weights the initial state holds at
        // t = 0, so the mesh is correct even before (or without)
        // animation sampling; the tracks above keep driving them.
        for track in &composed.blend_shape_tracks {
            if let Some(value) = curve_value_at(&track.keys, 0.0) {
                let channel = track.channel as usize;
                if channel < mesh.blend_shapes.len() {
                    if mesh.blend_shape_weights.len() <= channel {
                        mesh.blend_shape_weights.resize(channel + 1, 0.0);
                    }
                    mesh.blend_shape_weights[channel] = value;
                }
            }
        }
        mesh.animations.insert(0, composed);
    }
}

// ---------------------------------------------------------------------------
// Animator initial-state evaluation
// ---------------------------------------------------------------------------
//
// Playback used to take the first AnimationClip in the bundle, which
// for an avatar is typically an empty proxy clip: the bind (T) pose,
// with every FX toggle at its authored state. Instead the loader
// evaluates the Animator the way Unity starts it: for each
// controller — a descriptor's playable layers in order (Base,
// Additive, Gesture, Action, FX; the special Sitting/TPose/IKPose
// layers are not standing play), or the Animator component's own
// controller — each layer's entry transitions are tested against
// the parameter defaults, the state they select (or the layer's
// default state) is followed through any immediately-true
// transitions, and its blend tree is resolved to clips at the
// default parameter values. The selected clips merge in layer
// order into one composed animation per mesh, which becomes
// `animations[0]`, the clip playback uses; the bundle's individual
// clips follow it.
//
// Parameter defaults come from the controller's own default values,
// overridden by the descriptor's expression-parameter defaults,
// overridden by the standing values of the well-known locomotion
// parameters a runtime would drive (upright, grounded, local, no
// velocity, no gesture). This is an initial-state evaluation, not a
// state machine: transitions that need time or later parameter
// changes are not followed, additive layers and layer masks are not
// blended (additive layers are skipped with a warning), and a
// blend tree's partial weights merge last-clip-wins per property
// instead of interpolating poses.

/// Which playable layer a selected clip came from. The descriptor's
/// layers carry masks a plain AnimatorController does not: the FX
/// layer may toggle objects and blend shapes and animate
/// non-humanoid transforms, but its humanoid muscle and root curves
/// are masked out by the runtime (the controllers themselves carry
/// all-ones body masks, so without this an FX face clip would
/// override the Base pose); the Gesture layer drives the hands and
/// likewise never the root.
#[cfg(feature = "animation")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlayableRole {
    /// Base / Action / a plain Animator component: everything plays.
    Full,
    /// Gesture: no root motion.
    Gesture,
    /// FX: no humanoid muscle or root curves, and no Transform
    /// tracks on humanoid bones.
    Fx,
}

/// One clip the Animator evaluation selected, in layer order.
#[cfg(feature = "animation")]
struct SelectedClip {
    /// The clip object: (file index, path id).
    key: (usize, i64),
    /// The blend weight it was selected at (layer weight × blend
    /// tree weight), in `0..=1` for the common cases.
    weight: f32,
    /// The playable layer it came from (see [`PlayableRole`]).
    role: PlayableRole,
}

/// A clip curve that toggles a GameObject's `m_IsActive` (or a
/// renderer's `m_Enabled`), decoded for the initial-state bake.
#[cfg(feature = "animation")]
struct ActiveCurve {
    path_hash: Option<u32>,
    path: Option<String>,
    /// `true` for a renderer `m_Enabled` curve, `false` for a
    /// GameObject `m_IsActive` curve.
    renderer_enabled: bool,
    keys: Vec<CurveKey>,
}

/// Decode a clip's `m_IsActive` / `m_Enabled` curves.
#[cfg(feature = "animation")]
fn active_curves(clip: &AnimationClip) -> Vec<ActiveCurve> {
    use unity_asset_model::hash::crc32;
    let mut out = Vec::new();
    if clip.legacy {
        for fc in &clip.float_curves {
            let renderer_enabled = match (fc.class_id, fc.attribute.as_str()) {
                (ids::GAME_OBJECT, "m_IsActive") => false,
                (ids::MESH_RENDERER | ids::SKINNED_MESH_RENDERER, "m_Enabled") => true,
                _ => continue,
            };
            out.push(ActiveCurve {
                path_hash: None,
                path: Some(fc.path.clone()),
                renderer_enabled,
                keys: legacy_curve_keys(&fc.curve),
            });
        }
        return out;
    }
    let bindings: Vec<_> = clip
        .curve_ranges()
        .into_iter()
        .filter(|(binding, _)| {
            !binding.is_pptr_curve
                && ((binding.type_id == ids::GAME_OBJECT
                    && binding.attribute == crc32("m_IsActive"))
                    || ((binding.type_id == ids::MESH_RENDERER
                        || binding.type_id == ids::SKINNED_MESH_RENDERER)
                        && binding.attribute == crc32("m_Enabled")))
        })
        .collect();
    if bindings.is_empty() {
        return out;
    }
    if let Ok(curves) = clip.muscle.clip.curves() {
        for (binding, range) in bindings {
            let Some(curve) = curves.get(range.start) else {
                continue;
            };
            out.push(ActiveCurve {
                path_hash: Some(binding.path),
                path: None,
                renderer_enabled: binding.type_id != ids::GAME_OBJECT,
                keys: sampled_curve_keys(curve, clip.muscle.start_time, clip.muscle.stop_time),
            });
        }
    }
    out
}

/// One curve's value at `t`, clamped to its end keys (the same
/// sampling `unity-scene` applies to bone and blend-shape tracks).
#[cfg(feature = "animation")]
fn curve_value_at(keys: &[CurveKey], t: f32) -> Option<f32> {
    let first = keys.first()?;
    if t <= first.time {
        return Some(first.coeff[3]);
    }
    let last = keys[keys.len() - 1];
    if t >= last.time {
        return Some(last.coeff[3]);
    }
    let n = keys.partition_point(|k| k.time <= t);
    let key = keys[n - 1];
    let s = f64::from(t - key.time);
    let [a, b, c, d] = key.coeff.map(f64::from);
    Some((((a * s + b) * s + c) * s + d) as f32)
}

/// The scene nodes an active curve targets: an exact animation-path
/// match, else a unique suffix match (the binding path relative to
/// a nested Animator root). An ambiguous suffix targets nothing
/// rather than toggling every object that shares the name.
#[cfg(feature = "animation")]
fn active_curve_targets(scene: &Scene, curve: &ActiveCurve) -> Vec<usize> {
    use unity_asset_model::hash::crc32;
    let exact: Vec<usize> = scene
        .nodes
        .iter()
        .filter(|node| match (&curve.path_hash, &curve.path) {
            (Some(hash), _) => crc32(&node.anim_path) == *hash,
            (None, Some(path)) => &node.anim_path == path,
            (None, None) => false,
        })
        .map(|node| node.index)
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    let suffix: Vec<usize> = scene
        .nodes
        .iter()
        .filter(|node| match (&curve.path_hash, &curve.path) {
            (Some(hash), _) => node.anim_path.split('/').enumerate().skip(1).any(|(i, _)| {
                crc32(
                    &node
                        .anim_path
                        .split('/')
                        .skip(i)
                        .collect::<Vec<_>>()
                        .join("/"),
                ) == *hash
            }),
            (None, Some(path)) => {
                !path.is_empty()
                    && node
                        .anim_path
                        .strip_suffix(path.as_str())
                        .is_some_and(|head| head.ends_with('/'))
            }
            (None, None) => false,
        })
        .map(|node| node.index)
        .collect();
    if suffix.len() == 1 {
        suffix
    } else {
        Vec::new()
    }
}

/// A `Val` field as `f32`, accepting the numeric and bool spellings
/// Unity serializes.
#[cfg(feature = "animation")]
fn val_f32(v: Option<&unity_asset_io::Val>) -> Option<f32> {
    use unity_asset_io::Val;
    match v {
        Some(Val::F32(f)) => Some(*f),
        Some(Val::F64(f)) => Some(*f as f32),
        Some(Val::Int(i)) => Some(*i as f32),
        Some(Val::UInt(u)) => Some(*u as f32),
        Some(Val::Bool(b)) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// A `Val` field as `i64`.
#[cfg(feature = "animation")]
fn val_i64(v: Option<&unity_asset_io::Val>) -> Option<i64> {
    v.and_then(|v| v.as_i64())
}

/// The struct inside a serialized constant: Unity wraps most
/// Animator constants in a `data` field.
#[cfg(feature = "animation")]
fn val_data(v: &unity_asset_io::Val) -> &unity_asset_io::Val {
    v.get("data").unwrap_or(v)
}

/// An array field of a serialized constant, empty when absent.
#[cfg(feature = "animation")]
fn val_arr<'a>(v: &'a unity_asset_io::Val, field: &str) -> &'a [unity_asset_io::Val] {
    val_data(v)
        .get(field)
        .and_then(|a| a.as_arr())
        .unwrap_or(&[])
}

/// The standing values of the well-known parameters a runtime
/// drives before the first frame: standing upright on the ground,
/// local, desktop tracking, no velocity and no gesture. Everything
/// else defaults to the controller's and descriptor's values.
#[cfg(feature = "animation")]
fn standing_parameters() -> HashMap<String, f32> {
    [
        ("Upright", 1.0),
        ("Grounded", 1.0),
        ("IsLocal", 1.0),
        ("VRMode", 0.0),
        ("TrackingType", 3.0),
        ("VelocityX", 0.0),
        ("VelocityY", 0.0),
        ("VelocityZ", 0.0),
        ("VelocityMagnitude", 0.0),
        ("AngularY", 0.0),
        ("GestureLeft", 0.0),
        ("GestureRight", 0.0),
        ("GestureLeftWeight", 0.0),
        ("GestureRightWeight", 0.0),
        ("AFK", 0.0),
        ("Seated", 0.0),
        ("InStation", 0.0),
        ("MuteSelf", 0.0),
        ("VRCEmote", 0.0),
        ("VRCFaceBlendH", 0.0),
        ("VRCFaceBlendV", 0.0),
        ("EyeHeightAsMeters", 1.6),
        ("ScaleFactor", 1.0),
        ("ScaleFactorInverse", 1.0),
        ("AvatarVersion", 3.0),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect()
}

/// The controllers to evaluate, in play order, with the descriptor's
/// expression-parameter defaults: a descriptor's base playable
/// layers when the bundle carries one (the special sitting/TPose/
/// IKPose layers are not standing play and are left out), else the
/// enabled Animator components' controllers.
/// The controllers to evaluate with their playable roles, and the
/// descriptor's expression-parameter defaults.
#[cfg(feature = "animation")]
type AnimatorSelection = (
    Vec<(usize, unity_asset_model::types::PPtr, PlayableRole)>,
    HashMap<String, f32>,
);

#[cfg(feature = "animation")]
fn animator_controllers(resolver: &Resolver<'_>) -> AnimatorSelection {
    let mut controllers = Vec::new();
    let mut parameters = HashMap::new();
    for obj in resolver.of_class(ids::MONO_BEHAVIOUR) {
        let Ok(raw) = obj.read() else { continue };
        let Some(layers) = raw.get("baseAnimationLayers").and_then(|v| v.as_arr()) else {
            continue;
        };
        for layer in layers {
            if let Some(ptr) = layer.get("animatorController") {
                let pptr = unity_asset_model::types::PPtr {
                    file_id: val_i64(ptr.get("m_FileID")).unwrap_or(0) as i32,
                    path_id: val_i64(ptr.get("m_PathID")).unwrap_or(0),
                };
                if !pptr.is_null() {
                    // Descriptor layer types: 3 Gesture, 5 FX; the
                    // rest (Base, Additive, Action) play in full.
                    let role = match val_i64(layer.get("type")).unwrap_or(0) {
                        3 => PlayableRole::Gesture,
                        5 => PlayableRole::Fx,
                        _ => PlayableRole::Full,
                    };
                    controllers.push((obj.file_index, pptr, role));
                }
            }
        }
        if let Some(ptr) = raw.get("expressionParameters") {
            let pptr = unity_asset_model::types::PPtr {
                file_id: val_i64(ptr.get("m_FileID")).unwrap_or(0) as i32,
                path_id: val_i64(ptr.get("m_PathID")).unwrap_or(0),
            };
            if let Some(params_obj) = resolver.resolve_opt(obj.file_index, pptr) {
                if let Ok(params) = params_obj.read() {
                    if let Some(list) = params.get("parameters").and_then(|v| v.as_arr()) {
                        for param in list {
                            if let (Some(name), Some(value)) = (
                                param.get("name").and_then(|v| v.as_str()),
                                val_f32(param.get("defaultValue")),
                            ) {
                                parameters.insert(name.to_owned(), value);
                            }
                        }
                    }
                }
            }
        }
        if !controllers.is_empty() {
            return (controllers, parameters);
        }
    }
    for obj in resolver.of_class(ids::ANIMATOR) {
        if let Ok(animator) = obj.typed::<unity_asset_model::classes::animator::Animator>() {
            if animator.enabled && !animator.controller.is_null() {
                controllers.push((obj.file_index, animator.controller, PlayableRole::Full));
            }
        }
    }
    (controllers, parameters)
}

/// Whether one transition condition holds at the parameter values.
/// Modes are Unity's `AnimatorConditionMode`: 1 If, 2 IfNot,
/// 3 Greater, 4 Less, 6 Equals, 7 NotEqual. An unknown parameter
/// reads as 0, its controller default.
#[cfg(feature = "animation")]
fn condition_holds(
    condition: &unity_asset_io::Val,
    controller: &unity_asset_model::classes::animator::AnimatorController,
    parameters: &HashMap<String, f32>,
) -> bool {
    let data = val_data(condition);
    let mode = val_i64(data.get("m_ConditionMode")).unwrap_or(0);
    let event = data.get("m_EventID").and_then(|v| v.as_u32()).unwrap_or(0);
    let value = controller
        .name_of(event)
        .and_then(|name| parameters.get(name).copied())
        .unwrap_or(0.0);
    let threshold = val_f32(data.get("m_EventThreshold")).unwrap_or(0.0);
    match mode {
        1 => value != 0.0,
        2 => value == 0.0,
        3 => value > threshold,
        4 => value < threshold,
        6 => value == threshold,
        7 => value != threshold,
        _ => false,
    }
}

/// Whether every condition of a transition holds.
#[cfg(feature = "animation")]
fn transition_holds(
    transition: &unity_asset_io::Val,
    controller: &unity_asset_model::classes::animator::AnimatorController,
    parameters: &HashMap<String, f32>,
) -> bool {
    val_arr(transition, "m_ConditionConstantArray")
        .iter()
        .all(|condition| condition_holds(condition, controller, parameters))
}

/// Resolve a transition destination to a state index in the layer's
/// state machine. A destination of `30000 + n` names selector `n`
/// (a sub-state-machine entry/exit): its transitions are tested in
/// order and the first that holds resolves further. `u32::MAX` is
/// the exit, which resolves to no state.
#[cfg(feature = "animation")]
fn resolve_destination(
    destination: i64,
    state_machine: &unity_asset_io::Val,
    controller: &unity_asset_model::classes::animator::AnimatorController,
    parameters: &HashMap<String, f32>,
    depth: usize,
) -> Option<usize> {
    if destination < 0 || destination == i64::from(u32::MAX) || depth > 32 {
        return None;
    }
    if destination >= 30000 {
        let selectors = val_arr(state_machine, "m_SelectorStateConstantArray");
        let selector = selectors.get((destination - 30000) as usize)?;
        for transition in val_arr(selector, "m_TransitionConstantArray") {
            if transition_holds(transition, controller, parameters) {
                let next = val_i64(val_data(transition).get("m_Destination"))?;
                return resolve_destination(next, state_machine, controller, parameters, depth + 1);
            }
        }
        return None;
    }
    Some(destination as usize)
}

/// The state a layer starts in: the entry selector's first
/// transition whose conditions hold, else the layer's default
/// state; then any immediately-true transitions (no exit time, or
/// an exit time already reached at `t = 0`) and any-state
/// transitions are followed, each state at most once.
#[cfg(feature = "animation")]
fn initial_state(
    state_machine: &unity_asset_io::Val,
    controller: &unity_asset_model::classes::animator::AnimatorController,
    parameters: &HashMap<String, f32>,
) -> Option<usize> {
    let states = val_arr(state_machine, "m_StateConstantArray");
    if states.is_empty() {
        return None;
    }
    let default_state = val_i64(val_data(state_machine).get("m_DefaultState"))
        .unwrap_or(0)
        .clamp(0, states.len() as i64 - 1) as usize;
    let mut current = None;
    if let Some(entry) = val_arr(state_machine, "m_SelectorStateConstantArray").first() {
        for transition in val_arr(entry, "m_TransitionConstantArray") {
            if transition_holds(transition, controller, parameters) {
                if let Some(destination) = val_i64(val_data(transition).get("m_Destination")) {
                    current =
                        resolve_destination(destination, state_machine, controller, parameters, 0);
                }
                break;
            }
        }
    }
    let mut current = current.unwrap_or(default_state);
    let mut visited = HashSet::new();
    loop {
        if !visited.insert(current) || visited.len() > 64 {
            return Some(current);
        }
        // Any-state transitions first, as Unity evaluates them
        // before the current state's own.
        let mut next = None;
        for transition in val_arr(state_machine, "m_AnyStateTransitionConstantArray") {
            let data = val_data(transition);
            let immediate = data.get("m_HasExitTime") != Some(&unity_asset_io::Val::Bool(true))
                || val_f32(data.get("m_ExitTime")).unwrap_or(0.0) <= 0.0;
            if immediate && transition_holds(transition, controller, parameters) {
                if let Some(destination) = val_i64(data.get("m_DestinationState")) {
                    next =
                        resolve_destination(destination, state_machine, controller, parameters, 0);
                }
                break;
            }
        }
        if next.is_none() {
            if let Some(state) = states.get(current) {
                for transition in val_arr(state, "m_TransitionConstantArray") {
                    let data = val_data(transition);
                    let immediate = data.get("m_HasExitTime")
                        != Some(&unity_asset_io::Val::Bool(true))
                        || val_f32(data.get("m_ExitTime")).unwrap_or(0.0) <= 0.0;
                    if immediate && transition_holds(transition, controller, parameters) {
                        if let Some(destination) = val_i64(data.get("m_DestinationState")) {
                            next = resolve_destination(
                                destination,
                                state_machine,
                                controller,
                                parameters,
                                0,
                            );
                        }
                        break;
                    }
                }
            }
        }
        match next {
            Some(state) if state != current && state < states.len() => current = state,
            _ => return Some(current),
        }
    }
}

/// Collect a blend-tree node's clips at the parameter values, with
/// their weights. A leaf node is one clip. A 1D tree interpolates
/// between the two thresholds bracketing the parameter; a direct
/// tree weights each child by its own parameter (the toggle layers
/// merged into one direct tree keep every child that is on); a 2D
/// tree takes its nearest child, which at a standing parameter
/// value is the idle clip the tree is built around.
#[cfg(feature = "animation")]
#[allow(clippy::too_many_arguments)]
fn collect_blend_node(
    nodes: &[unity_asset_io::Val],
    index: usize,
    weight: f32,
    role: PlayableRole,
    controller: &unity_asset_model::classes::animator::AnimatorController,
    controller_file: usize,
    resolver: &Resolver<'_>,
    parameters: &HashMap<String, f32>,
    out: &mut Vec<SelectedClip>,
    depth: usize,
) {
    if weight <= 0.001 || depth > 32 {
        return;
    }
    let Some(node) = nodes.get(index) else { return };
    let data = val_data(node);
    let children: Vec<usize> = val_arr(node, "m_ChildIndices")
        .iter()
        .filter_map(|v| v.as_i64())
        .filter(|i| *i >= 0)
        .map(|i| i as usize)
        .collect();
    if children.is_empty() {
        let clip_id = val_i64(data.get("m_ClipID")).unwrap_or(-1);
        if clip_id >= 0 {
            if let Some(ptr) = controller.animation_clips.get(clip_id as usize) {
                if let Some(obj) = resolver.resolve_opt(controller_file, *ptr) {
                    out.push(SelectedClip {
                        key: (obj.file_index, obj.path_id()),
                        weight,
                        role,
                    });
                }
            }
        }
        return;
    }
    let parameter = |field: &str| -> f32 {
        data.get(field)
            .and_then(|v| v.as_u32())
            .and_then(|event| controller.name_of(event))
            .and_then(|name| parameters.get(name).copied())
            .unwrap_or(0.0)
    };
    let blend_type = val_i64(data.get("m_BlendType")).unwrap_or(0);
    match blend_type {
        // Direct: each child carries its own weight parameter.
        4 => {
            let events = data
                .get("m_BlendDirectData")
                .map(|d| val_arr(d, "m_ChildBlendEventIDArray"))
                .unwrap_or(&[]);
            for (child, event) in children.iter().zip(events.iter()) {
                let child_weight = event
                    .as_u32()
                    .and_then(|event| controller.name_of(event))
                    .and_then(|name| parameters.get(name).copied())
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0);
                collect_blend_node(
                    nodes,
                    *child,
                    weight * child_weight,
                    role,
                    controller,
                    controller_file,
                    resolver,
                    parameters,
                    out,
                    depth + 1,
                );
            }
        }
        // 2D trees: the nearest child position wins.
        1..=3 => {
            let point = [parameter("m_BlendEventID"), parameter("m_BlendEventYID")];
            let positions = data
                .get("m_Blend2dData")
                .map(|d| val_arr(d, "m_ChildPositionArray"))
                .unwrap_or(&[]);
            let nearest = children
                .iter()
                .enumerate()
                .min_by(|(a, _), (b, _)| {
                    let distance = |i: usize| -> f32 {
                        let pos = positions.get(i);
                        let x = val_f32(pos.and_then(|p| p.get("x"))).unwrap_or(0.0);
                        let y = val_f32(pos.and_then(|p| p.get("y"))).unwrap_or(0.0);
                        (x - point[0]).powi(2) + (y - point[1]).powi(2)
                    };
                    distance(*a).total_cmp(&distance(*b))
                })
                .map(|(_, child)| *child);
            if let Some(child) = nearest {
                collect_blend_node(
                    nodes,
                    child,
                    weight,
                    role,
                    controller,
                    controller_file,
                    resolver,
                    parameters,
                    out,
                    depth + 1,
                );
            }
        }
        // Simple 1D (and anything unrecognised): interpolate
        // between the bracketing thresholds.
        _ => {
            let value = parameter("m_BlendEventID");
            let thresholds: Vec<f32> = data
                .get("m_Blend1dData")
                .map(|d| val_arr(d, "m_ChildThresholdArray"))
                .unwrap_or(&[])
                .iter()
                .map(|v| val_f32(Some(v)).unwrap_or(0.0))
                .collect();
            if thresholds.len() != children.len() || children.len() == 1 {
                collect_blend_node(
                    nodes,
                    children[0],
                    weight,
                    role,
                    controller,
                    controller_file,
                    resolver,
                    parameters,
                    out,
                    depth + 1,
                );
                return;
            }
            if value <= thresholds[0] {
                collect_blend_node(
                    nodes,
                    children[0],
                    weight,
                    role,
                    controller,
                    controller_file,
                    resolver,
                    parameters,
                    out,
                    depth + 1,
                );
                return;
            }
            if value >= thresholds[thresholds.len() - 1] {
                collect_blend_node(
                    nodes,
                    children[children.len() - 1],
                    weight,
                    role,
                    controller,
                    controller_file,
                    resolver,
                    parameters,
                    out,
                    depth + 1,
                );
                return;
            }
            for i in 0..children.len() - 1 {
                let (lo, hi) = (thresholds[i], thresholds[i + 1]);
                if value >= lo && value <= hi {
                    let span = hi - lo;
                    let t = if span.abs() > f32::EPSILON {
                        (value - lo) / span
                    } else {
                        0.0
                    };
                    collect_blend_node(
                        nodes,
                        children[i],
                        weight * (1.0 - t),
                        role,
                        controller,
                        controller_file,
                        resolver,
                        parameters,
                        out,
                        depth + 1,
                    );
                    collect_blend_node(
                        nodes,
                        children[i + 1],
                        weight * t,
                        role,
                        controller,
                        controller_file,
                        resolver,
                        parameters,
                        out,
                        depth + 1,
                    );
                    return;
                }
            }
        }
    }
}

/// The clips the Animator starts with, in layer order: every
/// controller's every weighted, non-additive layer's initial state,
/// resolved through its blend tree at the parameter defaults.
#[cfg(feature = "animation")]
fn animator_initial_clips(resolver: &Resolver<'_>) -> Vec<SelectedClip> {
    let (controllers, expression_parameters) = animator_controllers(resolver);
    let mut selected = Vec::new();
    let mut warned_additive = false;
    for (controller_file, controller_ptr, role) in controllers {
        let Some(controller_obj) = resolver.resolve_opt(controller_file, controller_ptr) else {
            continue;
        };
        let Ok(controller) =
            controller_obj.typed::<unity_asset_model::classes::animator::AnimatorController>()
        else {
            continue;
        };
        let Ok(raw) = controller_obj.read() else {
            continue;
        };
        let Some(constant) = raw.get("m_Controller") else {
            continue;
        };
        // Parameter defaults: the controller's own, then the
        // descriptor's expression defaults, then the standing
        // values of the runtime-driven parameters.
        let mut parameters: HashMap<String, f32> = HashMap::new();
        let defaults = constant.get("m_DefaultValues");
        let default_list = |field: &str| -> Vec<f32> {
            defaults
                .map(|d| val_arr(d, field))
                .unwrap_or(&[])
                .iter()
                .map(|v| val_f32(Some(v)).unwrap_or(0.0))
                .collect()
        };
        let float_defaults = default_list("m_FloatValues");
        let int_defaults = default_list("m_IntValues");
        let bool_defaults = default_list("m_BoolValues");
        if let Some(values) = constant.get("m_Values") {
            for value in val_arr(values, "m_ValueArray") {
                let data = val_data(value);
                let Some(name) = data
                    .get("m_ID")
                    .and_then(|v| v.as_u32())
                    .and_then(|id| controller.name_of(id))
                else {
                    continue;
                };
                let index = val_i64(data.get("m_Index")).unwrap_or(-1);
                if index < 0 {
                    continue;
                }
                // m_Type: 1 float, 3 int, 4 bool.
                let list = match val_i64(data.get("m_Type")).unwrap_or(0) {
                    1 => &float_defaults,
                    3 => &int_defaults,
                    4 => &bool_defaults,
                    _ => continue,
                };
                if let Some(default) = list.get(index as usize) {
                    parameters.insert(name.to_owned(), *default);
                }
            }
        }
        parameters.extend(expression_parameters.clone());
        parameters.extend(standing_parameters());

        let state_machines = val_arr(constant, "m_StateMachineArray");
        for (layer_index, layer) in val_arr(constant, "m_LayerArray").iter().enumerate() {
            let data = val_data(layer);
            // Unity forces the first layer's weight to 1.
            let weight = if layer_index == 0 {
                1.0
            } else {
                val_f32(data.get("m_DefaultWeight")).unwrap_or(0.0)
            };
            if weight <= 0.001 {
                continue;
            }
            let blending = val_i64(
                data.get("(int&)m_LayerBlendingMode")
                    .or_else(|| data.get("m_LayerBlendingMode")),
            )
            .unwrap_or(0);
            if blending != 0 {
                if !warned_additive {
                    eprintln!(
                        "unity-render: additive Animator layers are not blended in the initial-state evaluation; skipping them"
                    );
                    warned_additive = true;
                }
                continue;
            }
            let Some(state_machine) = val_i64(data.get("m_StateMachineIndex"))
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|i| state_machines.get(i))
            else {
                continue;
            };
            let Some(state_index) = initial_state(state_machine, &controller, &parameters) else {
                continue;
            };
            let states = val_arr(state_machine, "m_StateConstantArray");
            let Some(state) = states.get(state_index) else {
                continue;
            };
            if std::env::var_os("UNITY_RENDER_DEBUG_ANIMATOR").is_some() {
                let layer_name = data
                    .get("m_Binding")
                    .and_then(|v| v.as_u32())
                    .and_then(|id| controller.name_of(id))
                    .unwrap_or("?");
                let state_name = val_data(state)
                    .get("m_NameID")
                    .and_then(|v| v.as_u32())
                    .and_then(|id| controller.name_of(id))
                    .unwrap_or("?");
                eprintln!(
                    "animator-debug: controller={:?} layer={} {:?} weight={} blending={} body_mask={:?} skeleton_mask={:?} state={:?}",
                    controller.name,
                    layer_index,
                    layer_name,
                    weight,
                    blending,
                    data.get("m_BodyMask"),
                    data.get("m_SkeletonMask"),
                    state_name,
                );
            }
            for blend_tree in val_arr(state, "m_BlendTreeConstantArray") {
                let nodes = val_arr(blend_tree, "m_NodeArray");
                if !nodes.is_empty() {
                    collect_blend_node(
                        nodes,
                        0,
                        weight,
                        role,
                        &controller,
                        controller_obj.file_index,
                        resolver,
                        &parameters,
                        &mut selected,
                        0,
                    );
                }
            }
        }
    }
    selected
}

/// A clip's length in seconds: the muscle clip's stop time, or the last
/// legacy float-curve key.
#[cfg(feature = "animation")]
fn clip_length(clip: &AnimationClip) -> f32 {
    if clip.legacy {
        clip.float_curves
            .iter()
            .filter_map(|fc| fc.curve.keys.last().map(|k| k.time))
            .fold(0.0f32, f32::max)
    } else {
        clip.muscle.stop_time.max(clip.muscle.start_time)
    }
}

/// The CRC-32 of an animation path and of each of its suffixes (the path
/// with leading components dropped, as a binding relative to a nested
/// Animator root would name it).
#[cfg(feature = "animation")]
fn path_hashes(path: &str) -> (u32, Vec<u32>) {
    use unity_asset_model::hash::crc32;
    let suffixes = path
        .split('/')
        .enumerate()
        .skip(1)
        .map(|(i, _)| crc32(&path.split('/').skip(i).collect::<Vec<_>>().join("/")))
        .collect();
    (crc32(path), suffixes)
}

/// One decoded bone track before it is assigned to a mesh's bone: the path
/// it drives (a generic binding's hash, or a legacy curve's path string)
/// and its curves, with `track.bone` still unset.
#[cfg(feature = "animation")]
struct DecodedBoneTrack {
    path_hash: Option<u32>,
    path: Option<String>,
    track: BoneTrack,
}

/// Decode a clip's Transform curves into bone tracks, one per animated
/// path: the generic Transform bindings of a non-legacy clip, or the
/// legacy `m_LocalPosition` / `m_LocalRotation` / `m_LocalScale` / Euler
/// float curves of a legacy one. Humanoid muscle bindings are skipped
/// (see [`add_animations`]).
#[cfg(feature = "animation")]
fn decode_bone_tracks(clip: &AnimationClip) -> Vec<DecodedBoneTrack> {
    let mut decoded: Vec<DecodedBoneTrack> = Vec::new();
    if clip.legacy {
        for fc in &clip.float_curves {
            if fc.class_id != ids::TRANSFORM {
                continue;
            }
            let Some((property, axis)) = legacy_transform_property(&fc.attribute) else {
                continue;
            };
            let entry = match decoded
                .iter_mut()
                .find(|d| d.path.as_deref() == Some(fc.path.as_str()))
            {
                Some(entry) => entry,
                None => {
                    decoded.push(DecodedBoneTrack {
                        path_hash: None,
                        path: Some(fc.path.clone()),
                        track: BoneTrack::default(),
                    });
                    decoded.last_mut().expect("just pushed")
                }
            };
            set_track_curve(
                &mut entry.track,
                property,
                axis,
                legacy_curve_keys(&fc.curve),
            );
        }
    } else {
        let transform_bindings: Vec<_> = clip
            .curve_ranges()
            .into_iter()
            .filter(|(binding, _)| {
                binding.type_id == ids::TRANSFORM
                    && !binding.is_pptr_curve
                    && (1..=4).contains(&binding.attribute)
            })
            .collect();
        if !transform_bindings.is_empty() {
            if let Ok(curves) = clip.muscle.clip.curves() {
                for (binding, range) in transform_bindings {
                    let Some(track) = build_track(
                        binding.attribute,
                        &curves[range.start.min(curves.len())..range.end.min(curves.len())],
                        clip.muscle.start_time,
                        clip.muscle.stop_time,
                    ) else {
                        continue;
                    };
                    // Position, rotation and scale of one bone arrive as
                    // separate bindings; merge them into one track.
                    match decoded
                        .iter_mut()
                        .find(|d| d.path_hash == Some(binding.path))
                    {
                        Some(entry) => merge_track(&mut entry.track, track),
                        None => decoded.push(DecodedBoneTrack {
                            path_hash: Some(binding.path),
                            path: None,
                            track,
                        }),
                    }
                }
            }
        }
    }
    decoded.retain(|d| !d.track.is_empty());
    decoded
}

/// Which transform property a curve drives.
#[cfg(feature = "animation")]
#[derive(Clone, Copy)]
enum TransformProperty {
    Position,
    Rotation,
    Euler,
    Scale,
}

/// A legacy float curve's attribute as a transform property and axis:
/// `m_LocalPosition.x`, `m_LocalRotation.w`, `m_LocalScale.y`,
/// `localEulerAnglesRaw.z`, ...
#[cfg(feature = "animation")]
fn legacy_transform_property(attribute: &str) -> Option<(TransformProperty, usize)> {
    let (property, axis) = attribute.rsplit_once('.')?;
    let axis = match axis {
        "x" => 0,
        "y" => 1,
        "z" => 2,
        "w" => 3,
        _ => return None,
    };
    let property = match property {
        "m_LocalPosition" => TransformProperty::Position,
        "m_LocalRotation" if axis < 4 => TransformProperty::Rotation,
        "m_LocalScale" => TransformProperty::Scale,
        "localEulerAnglesRaw" | "m_LocalEulerAnglesRaw" | "localEulerAngles" => {
            TransformProperty::Euler
        }
        _ => return None,
    };
    if axis == 3 && !matches!(property, TransformProperty::Rotation) {
        return None;
    }
    Some((property, axis))
}

/// Store one axis curve of a track.
#[cfg(feature = "animation")]
fn set_track_curve(
    track: &mut BoneTrack,
    property: TransformProperty,
    axis: usize,
    keys: Vec<CurveKey>,
) {
    match property {
        TransformProperty::Position => track.position[axis] = keys,
        TransformProperty::Rotation => track.rotation[axis] = keys,
        TransformProperty::Euler => track.euler[axis] = keys,
        TransformProperty::Scale => track.scale[axis] = keys,
    }
}

/// Merge `other`'s driven axes into `track` (the later binding wins an
/// axis both drive, which Unity does not produce).
#[cfg(feature = "animation")]
fn merge_track(track: &mut BoneTrack, other: BoneTrack) {
    for (dst, src) in track.position.iter_mut().zip(other.position) {
        if !src.is_empty() {
            *dst = src;
        }
    }
    for (dst, src) in track.rotation.iter_mut().zip(other.rotation) {
        if !src.is_empty() {
            *dst = src;
        }
    }
    for (dst, src) in track.euler.iter_mut().zip(other.euler) {
        if !src.is_empty() {
            *dst = src;
        }
    }
    for (dst, src) in track.scale.iter_mut().zip(other.scale) {
        if !src.is_empty() {
            *dst = src;
        }
    }
}

/// Build one [`BoneTrack`] from a generic Transform binding: `attribute`
/// names the property (1 position, 2 rotation, 3 scale, 4 Euler angles)
/// and `curves` are the binding's baked curves in axis order, read as
/// cubic keys spanning the clip's `start..=stop`.
#[cfg(feature = "animation")]
fn build_track(
    attribute: u32,
    curves: &[unity_asset_model::classes::animation_curves::SampledCurve],
    start: f32,
    stop: f32,
) -> Option<BoneTrack> {
    let property = match attribute {
        1 => TransformProperty::Position,
        2 => TransformProperty::Rotation,
        3 => TransformProperty::Scale,
        4 => TransformProperty::Euler,
        _ => return None,
    };
    let mut track = BoneTrack::default();
    for (axis, curve) in curves.iter().enumerate() {
        set_track_curve(
            &mut track,
            property,
            axis,
            sampled_curve_keys(curve, start, stop),
        );
    }
    (!track.is_empty()).then_some(track)
}

/// Attach decoded bone tracks to `mesh`'s bones: an exact path match wins
/// (every bone at that path, should a skeleton list one transform twice);
/// a suffix match — the binding path relative to a nested Animator root —
/// is used only when it names exactly one bone, so two bones sharing a
/// suffix never both take a curve meant for one of them.
#[cfg(feature = "animation")]
fn resolve_bone_tracks(
    decoded: &[DecodedBoneTrack],
    mesh: &RenderMesh,
    bone_hashes: &[(u32, Vec<u32>)],
) -> Vec<BoneTrack> {
    let mut tracks = Vec::new();
    for entry in decoded {
        let exact: Vec<usize> = mesh
            .bones
            .iter()
            .enumerate()
            .filter(|(i, bone)| match (&entry.path_hash, &entry.path) {
                (Some(hash), _) => bone_hashes[*i].0 == *hash,
                (None, Some(path)) => &bone.path == path,
                (None, None) => false,
            })
            .map(|(i, _)| i)
            .collect();
        let chosen: Vec<usize> = if !exact.is_empty() {
            exact
        } else {
            let suffix: Vec<usize> = mesh
                .bones
                .iter()
                .enumerate()
                .filter(|(i, bone)| match (&entry.path_hash, &entry.path) {
                    (Some(hash), _) => bone_hashes[*i].1.contains(hash),
                    (None, Some(path)) => {
                        !path.is_empty()
                            && bone
                                .path
                                .strip_suffix(path.as_str())
                                .is_some_and(|head| head.ends_with('/'))
                    }
                    (None, None) => false,
                })
                .map(|(i, _)| i)
                .collect();
            if suffix.len() == 1 {
                suffix
            } else {
                Vec::new()
            }
        };
        for bone in chosen {
            tracks.push(BoneTrack {
                bone: bone as u32,
                ..entry.track.clone()
            });
        }
    }
    tracks
}

/// One human bone of the bundle's avatar, as muscle decoding needs it:
/// where it sits, which slot it is, and the axes that turn its muscle
/// values into a local rotation.
#[cfg(feature = "animation")]
struct HumanoidRigBone {
    path: String,
    human_name: String,
    pre_rotation: [f32; 4],
    post_rotation: [f32; 4],
    sign: [f32; 3],
    limit_min: [f32; 3],
    limit_max: [f32; 3],
}

/// The bundle's humanoid rig: the avatar's human bones and its human
/// scale (the unit a clip's root-motion position is measured in).
#[cfg(feature = "animation")]
struct HumanoidRig {
    bones: Vec<HumanoidRigBone>,
    scale: f32,
    hips_path: Option<String>,
}

/// The humanoid rig of the bundle's avatar: the one an `Animator`
/// references, or the first `Avatar` in the bundle when no Animator
/// names one. `None` when the bundle has no avatar or its human
/// skeleton carries no axes (a generic rig), in which case humanoid
/// bindings have nothing to decode against.
#[cfg(feature = "animation")]
fn humanoid_rig(resolver: &Resolver<'_>) -> Option<HumanoidRig> {
    use unity_asset_model::classes::{animator::Animator, avatar::Avatar};

    let avatar = resolver
        .of_class(ids::ANIMATOR)
        .iter()
        .find_map(|obj| {
            let animator = obj.typed::<Animator>().ok()?;
            if animator.avatar.is_null() {
                return None;
            }
            resolver
                .resolve_opt(obj.file_index, animator.avatar)
                .and_then(|avatar| avatar.typed::<Avatar>().ok())
        })
        .or_else(|| {
            resolver
                .of_class(ids::AVATAR)
                .iter()
                .find_map(|obj| obj.typed::<Avatar>().ok())
        })?;
    let bones: Vec<HumanoidRigBone> = avatar
        .humanoid_bones()
        .into_iter()
        .filter_map(|bone| {
            let (path, human_name, axes) = (bone.path?, bone.human_name?, bone.axes?);
            Some(HumanoidRigBone {
                path: path.to_owned(),
                human_name: human_name.to_owned(),
                pre_rotation: [axes.pre_q.x, axes.pre_q.y, axes.pre_q.z, axes.pre_q.w],
                post_rotation: [axes.post_q.x, axes.post_q.y, axes.post_q.z, axes.post_q.w],
                sign: axes.sgn.to_array(),
                limit_min: axes.limit.min.to_array(),
                limit_max: axes.limit.max.to_array(),
            })
        })
        .collect();
    if bones.is_empty() {
        return None;
    }
    let hips_path = bones
        .iter()
        .find(|bone| bone.human_name == "Hips")
        .map(|bone| bone.path.clone());
    Some(HumanoidRig {
        bones,
        scale: avatar.avatar.human.scale,
        hips_path,
    })
}

/// One decoded muscle track before it is assigned to a mesh's bone: the
/// human bone's animation path and its track, with `track.bone` unset.
#[cfg(feature = "animation")]
struct DecodedMuscleTrack {
    path: String,
    track: MuscleTrack,
}

/// A clip's decoded humanoid curves before they are assigned to a
/// mesh's bones.
#[cfg(feature = "animation")]
#[derive(Default)]
struct DecodedHumanoid {
    muscle: Vec<DecodedMuscleTrack>,
    root_position: [Vec<CurveKey>; 3],
    root_rotation: [Vec<CurveKey>; 4],
}

#[cfg(feature = "animation")]
impl DecodedHumanoid {
    fn has_root(&self) -> bool {
        self.root_position.iter().any(|curve| !curve.is_empty())
            || self.root_rotation.iter().any(|curve| !curve.is_empty())
    }
}

/// Decode a clip's humanoid bindings against `rig`: muscle curves
/// grouped onto the human bone each muscle rotates (with that bone's
/// avatar axes), and the root-motion position/rotation curves. IK-goal
/// curves are skipped (no IK solver yet); a legacy clip has no
/// humanoid bindings.
#[cfg(feature = "animation")]
fn decode_humanoid(clip: &AnimationClip, rig: &HumanoidRig) -> DecodedHumanoid {
    use unity_asset_model::classes::animation_clip::HumanoidValue;
    use unity_asset_model::classes::humanoid::muscle;

    let mut decoded = DecodedHumanoid::default();
    if clip.legacy {
        return decoded;
    }
    let humanoid_bindings: Vec<_> = clip
        .curve_ranges()
        .into_iter()
        .filter_map(|(binding, range)| binding.humanoid_value().map(|value| (value, range)))
        .collect();
    if humanoid_bindings.is_empty() {
        return decoded;
    }
    let Ok(curves) = clip.muscle.clip.curves() else {
        return decoded;
    };
    for (value, range) in humanoid_bindings {
        let Some(curve) = curves.get(range.start) else {
            continue;
        };
        let keys = sampled_curve_keys(curve, clip.muscle.start_time, clip.muscle.stop_time);
        match value {
            HumanoidValue::RootPosition(axis) => decoded.root_position[axis] = keys,
            HumanoidValue::RootRotation(axis) => decoded.root_rotation[axis] = keys,
            HumanoidValue::IkGoal { .. } => {}
            HumanoidValue::Muscle(index) => {
                let Some(def) = muscle(index) else { continue };
                let Some(bone) = rig
                    .bones
                    .iter()
                    .find(|bone| bone.human_name == def.human_name)
                else {
                    continue;
                };
                let entry = match decoded
                    .muscle
                    .iter_mut()
                    .find(|entry| entry.path == bone.path)
                {
                    Some(entry) => entry,
                    None => {
                        decoded.muscle.push(DecodedMuscleTrack {
                            path: bone.path.clone(),
                            track: MuscleTrack {
                                pre_rotation: bone.pre_rotation,
                                post_rotation: bone.post_rotation,
                                sign: bone.sign,
                                limit_min: bone.limit_min,
                                limit_max: bone.limit_max,
                                ..Default::default()
                            },
                        });
                        decoded.muscle.last_mut().expect("just pushed")
                    }
                };
                entry.track.curves[def.axis] = keys;
            }
        }
    }
    decoded.muscle.retain(|entry| !entry.track.is_empty());
    decoded
}

/// The bones of `mesh` at animation `path`: every exact match, or the
/// unique suffix match (the path relative to a nested Animator root)
/// when there is no exact one — the same rule generic Transform tracks
/// resolve by.
#[cfg(feature = "animation")]
fn bones_at_path(mesh: &RenderMesh, path: &str) -> Vec<usize> {
    let exact: Vec<usize> = mesh
        .bones
        .iter()
        .enumerate()
        .filter(|(_, bone)| bone.path == path)
        .map(|(i, _)| i)
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    let suffix: Vec<usize> = mesh
        .bones
        .iter()
        .enumerate()
        .filter(|(_, bone)| {
            !path.is_empty()
                && bone
                    .path
                    .strip_suffix(path)
                    .is_some_and(|head| head.ends_with('/'))
        })
        .map(|(i, _)| i)
        .collect();
    if suffix.len() == 1 {
        suffix
    } else {
        Vec::new()
    }
}

/// Attach decoded muscle tracks to `mesh`'s bones by animation path.
#[cfg(feature = "animation")]
fn resolve_muscle_tracks(decoded: &DecodedHumanoid, mesh: &RenderMesh) -> Vec<MuscleTrack> {
    let mut tracks = Vec::new();
    for entry in &decoded.muscle {
        for bone in bones_at_path(mesh, &entry.path) {
            tracks.push(MuscleTrack {
                bone: bone as u32,
                ..entry.track.clone()
            });
        }
    }
    tracks
}

/// Resolve a clip's root-motion curves onto `mesh`'s hips bone,
/// calibrated so the reference root pose (position `(0, 1, 0)`,
/// identity rotation) reproduces the hips' bind pose: `to_local` is
/// the inverse of the hips parent's bind world matrix (from the scene
/// hierarchy) and `bind_offset` the hips bind world matrix relative to
/// the reference root pose. `None` when the clip has no root curves,
/// the avatar has no hips or no usable human scale, or the mesh does
/// not skin the hips bone.
#[cfg(feature = "animation")]
fn resolve_root_track(
    decoded: &DecodedHumanoid,
    rig: &HumanoidRig,
    scene: &Scene,
    mesh: &RenderMesh,
) -> Option<RootTrack> {
    if !decoded.has_root() || !(rig.scale > 0.0 && rig.scale.is_finite()) {
        return None;
    }
    let hips_path = rig.hips_path.as_deref()?;
    let bone = *bones_at_path(mesh, hips_path).first()?;
    let node = scene
        .nodes
        .iter()
        .find(|node| node.anim_path == mesh.bones[bone].path)?;
    let parent_world = node
        .parent
        .map(|parent| Mat4(scene.nodes[parent].world_matrix.m))
        .unwrap_or_else(Mat4::identity);
    let hips_world = Mat4(node.world_matrix.m);
    let reference = Mat4::from_trs([0.0, rig.scale, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0; 3]);
    Some(RootTrack {
        bone: bone as u32,
        position: decoded.root_position.clone(),
        rotation: decoded.root_rotation.clone(),
        scale: rig.scale,
        to_local: parent_world.inverse().0,
        bind_offset: reference.inverse().mul(&hips_world).0,
    })
}

/// One blend-shape curve of a clip before it is assigned to a mesh: the
/// meshes it could drive (`(mesh, channel, exact path match)`) and its keys.
#[cfg(feature = "animation")]
struct BlendCurveCandidate {
    targets: Vec<(usize, u32, bool)>,
    keys: Vec<BlendShapeKey>,
}

/// The blend-shape tracks of `clip`, per mesh index into `out.meshes`:
/// every `blendShape.<name>` curve (generic binding or legacy float curve)
/// resolved to the mesh at its path that carries that channel.
#[cfg(feature = "animation")]
fn blend_shape_tracks(
    clip: &AnimationClip,
    out: &RenderScene,
    mesh_anim_paths: &[Option<String>],
) -> Vec<Vec<BlendShapeTrack>> {
    use unity_asset_model::hash::crc32;

    let mut candidates: Vec<BlendCurveCandidate> = Vec::new();
    if clip.legacy {
        for fc in &clip.float_curves {
            let Some(name) = fc.blend_shape_name() else {
                continue;
            };
            let targets = out
                .meshes
                .iter()
                .enumerate()
                .filter_map(|(mesh_idx, mesh)| {
                    let channel = mesh.blend_shapes.iter().position(|c| c.name == name)?;
                    let path = mesh_anim_paths.get(mesh_idx)?.as_deref()?;
                    let exact = path == fc.path;
                    let suffix = !fc.path.is_empty()
                        && path
                            .strip_suffix(&fc.path)
                            .is_some_and(|head| head.ends_with('/'));
                    (exact || suffix).then_some((mesh_idx, channel as u32, exact))
                })
                .collect();
            candidates.push(BlendCurveCandidate {
                targets,
                keys: legacy_curve_keys(&fc.curve),
            });
        }
    } else {
        let blend_bindings: Vec<_> = clip
            .curve_ranges()
            .into_iter()
            .filter(|(binding, _)| binding.is_blend_shape())
            .collect();
        if !blend_bindings.is_empty() {
            if let Ok(curves) = clip.muscle.clip.curves() {
                for (binding, range) in blend_bindings {
                    let Some(curve) = curves.get(range.start) else {
                        continue;
                    };
                    let targets = out
                        .meshes
                        .iter()
                        .enumerate()
                        .filter_map(|(mesh_idx, mesh)| {
                            let channel = mesh
                                .blend_shapes
                                .iter()
                                .position(|c| crc32(&c.name) == binding.attribute)?;
                            let path = mesh_anim_paths.get(mesh_idx)?.as_deref()?;
                            // The binding path is relative to the Animator
                            // root: the mesh's full animation path, or a
                            // suffix of it when the Animator is nested.
                            let exact = crc32(path) == binding.path;
                            let suffix = !exact
                                && path.split('/').enumerate().skip(1).any(|(i, _)| {
                                    let suffix =
                                        path.split('/').skip(i).collect::<Vec<_>>().join("/");
                                    crc32(&suffix) == binding.path
                                });
                            (exact || suffix).then_some((mesh_idx, channel as u32, exact))
                        })
                        .collect();
                    candidates.push(BlendCurveCandidate {
                        targets,
                        keys: sampled_curve_keys(
                            curve,
                            clip.muscle.start_time,
                            clip.muscle.stop_time,
                        ),
                    });
                }
            }
        }
    }

    let mut per_mesh: Vec<Vec<BlendShapeTrack>> = vec![Vec::new(); out.meshes.len()];
    for candidate in candidates {
        if candidate.keys.is_empty() {
            continue;
        }
        // An exact path match wins; a suffix match is used only when it is
        // the sole candidate, so two meshes sharing a suffix and a channel
        // name never both take a curve meant for one of them.
        let exact: Vec<_> = candidate
            .targets
            .iter()
            .filter(|(_, _, exact)| *exact)
            .collect();
        let chosen: Vec<_> = if !exact.is_empty() {
            exact
        } else if candidate.targets.len() == 1 {
            candidate.targets.iter().collect()
        } else {
            Vec::new()
        };
        for (mesh_idx, channel, _) in chosen {
            per_mesh[*mesh_idx].push(BlendShapeTrack {
                channel: *channel,
                keys: candidate.keys.clone(),
            });
        }
    }
    per_mesh
}

/// A baked curve as track keys spanning `start..=stop`: the segment active
/// at `start` re-origined there, the keys inside the range as stored, and
/// a flat key at `stop` holding the end value, so sampling clamps cleanly
/// at both ends of the clip.
#[cfg(feature = "animation")]
fn sampled_curve_keys(
    curve: &unity_asset_model::classes::animation_curves::SampledCurve,
    start: f32,
    stop: f32,
) -> Vec<CurveKey> {
    if stop <= start {
        return vec![CurveKey {
            time: start,
            coeff: [0.0, 0.0, 0.0, curve.value(start)],
        }];
    }
    let mut keys = Vec::new();
    // The segment in effect at `start`, its polynomial shifted to start there.
    match curve.keys.iter().rev().find(|k| k.time <= start) {
        Some(key) => {
            let s = start - key.time;
            let [a, b, c, _] = key.coeff;
            keys.push(CurveKey {
                time: start,
                coeff: [
                    a,
                    3.0 * a * s + b,
                    3.0 * a * s * s + 2.0 * b * s + c,
                    curve.value(start),
                ],
            });
        }
        None => keys.push(CurveKey {
            time: start,
            coeff: [0.0, 0.0, 0.0, curve.value(start)],
        }),
    }
    for key in &curve.keys {
        if key.time > start && key.time < stop {
            keys.push(CurveKey {
                time: key.time,
                coeff: key.coeff,
            });
        }
    }
    keys.push(CurveKey {
        time: stop,
        coeff: [0.0, 0.0, 0.0, curve.value(stop)],
    });
    keys
}

/// A legacy editor curve as track keys: each Hermite segment between
/// keyframes converted to the cubic polynomial the track samples (a
/// stepped segment, infinite tangent, holds its left value), and a flat
/// key at the last keyframe.
#[cfg(feature = "animation")]
fn legacy_curve_keys(curve: &unity_asset_model::classes::curves::AnimationCurve) -> Vec<CurveKey> {
    let mut keys = Vec::new();
    for pair in curve.keys.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let dt = b.time - a.time;
        let coeff = if dt <= 0.0 || !a.out_slope.is_finite() || !b.in_slope.is_finite() {
            [0.0, 0.0, 0.0, a.value]
        } else {
            // Cubic Hermite in s (seconds since a): d = va, c = ma, and
            // a / b from the end value and slope at s = dt.
            let cubic =
                (2.0 * a.value - 2.0 * b.value + dt * (a.out_slope + b.in_slope)) / (dt * dt * dt);
            let quad = (-3.0 * a.value + 3.0 * b.value - dt * (2.0 * a.out_slope + b.in_slope))
                / (dt * dt);
            [cubic, quad, a.out_slope, a.value]
        };
        keys.push(CurveKey {
            time: a.time,
            coeff,
        });
    }
    if let Some(last) = curve.keys.last() {
        keys.push(CurveKey {
            time: last.time,
            coeff: [0.0, 0.0, 0.0, last.value],
        });
    }
    keys
}

// ---------------------------------------------------------------------------
// Unity uGUI extraction
// ---------------------------------------------------------------------------

/// Extract every root `Canvas` hierarchy in the bundle into `out.ugui`, resolving `RectTransform`,
/// `CanvasGroup`, `CanvasScaler`, `Image`/`Sprite`, `RawImage`, `Text`/`Font`, `Mask`, `RectMask2D`,
/// layout groups, `LayoutElement` and `Selectable` components, then bake `WorldSpace` canvases into
/// 3D [`RenderLayer::Ui`] meshes.
#[cfg(feature = "bundle")]
fn add_ugui_canvases(
    resolver: &Resolver<'_>,
    _scene: &Scene,
    out: &mut RenderScene,
    cache: &mut LoadCache,
) {
    use unity_asset_model::classes::{
        canvas::Canvas,
        game_object::GameObject,
        mono_behaviour::MonoBehaviour,
        mono_script::MonoScript,
        rect_transform::RectTransform,
        transform::Transform,
        ugui::{parse_ugui_component, UguiComponent},
    };
    use unity_asset_model::types::PPtr;

    use crate::ugui::{CanvasRenderMode, CanvasScalerConfig, UguiCanvas};

    let canvas_objects = resolver.of_class(ids::CANVAS);
    if canvas_objects.is_empty() {
        return;
    }

    // Collect every GameObject that owns a Canvas so we can identify root Canvases and avoid
    // duplicating subtrees owned by nested child Canvases.
    let mut canvas_game_objects: HashSet<(usize, i64)> = HashSet::new();
    let mut parsed_canvases: Vec<(usize, i64, Canvas)> = Vec::new();
    for obj in &canvas_objects {
        let Ok(canvas) = obj.typed::<Canvas>() else {
            continue;
        };
        if let Some(go_obj) = resolver.resolve_opt(obj.file_index, canvas.game_object) {
            canvas_game_objects.insert((go_obj.file_index, go_obj.path_id()));
        }
        parsed_canvases.push((obj.file_index, obj.path_id(), canvas));
    }

    let mut ctx = UguiLoadContext {
        font_cache: HashMap::new(),
        component_to_node: HashMap::new(),
        pending_targets: Vec::new(),
        visited: HashSet::new(),
    };

    for (canvas_file, _canvas_path_id, canvas) in parsed_canvases {
        if !canvas.enabled {
            continue;
        }
        let Some(go_obj) = resolver.resolve_opt(canvas_file, canvas.game_object) else {
            continue;
        };
        let Ok(go) = go_obj.typed::<GameObject>() else {
            continue;
        };
        if !go.is_active {
            continue;
        }

        // Find the Canvas GameObject's RectTransform.
        let mut root_rt_obj = None;
        for &comp_ptr in &go.components {
            if comp_ptr.is_null() {
                continue;
            }
            if let Some(comp_obj) = resolver.resolve_opt(go_obj.file_index, comp_ptr) {
                if comp_obj.class_id() == ids::RECT_TRANSFORM {
                    root_rt_obj = Some(comp_obj);
                    break;
                }
            }
        }
        let Some(root_rt_obj) = root_rt_obj else {
            continue;
        };
        let Ok(root_rt) = root_rt_obj.typed::<RectTransform>() else {
            continue;
        };

        // Skip nested Canvases whose Transform/RectTransform ancestor already has a Canvas so we
        // do not duplicate their subtrees.
        if has_ancestor_canvas(
            resolver,
            root_rt_obj.file_index,
            root_rt.father,
            &canvas_game_objects,
        ) {
            continue;
        }

        // Look for an optional CanvasScaler MonoBehaviour on the Canvas GameObject.
        let mut scaler = CanvasScalerConfig::default();
        for &comp_ptr in &go.components {
            if comp_ptr.is_null() {
                continue;
            }
            let Some(comp_obj) = resolver.resolve_opt(go_obj.file_index, comp_ptr) else {
                continue;
            };
            if comp_obj.class_id() != ids::MONO_BEHAVIOUR {
                continue;
            }
            let Ok(mb) = comp_obj.typed::<MonoBehaviour>() else {
                continue;
            };
            if !mb.enabled {
                continue;
            }
            let script = resolver
                .resolve_opt(comp_obj.file_index, mb.script)
                .and_then(|s| s.typed::<MonoScript>().ok());
            if let Some(UguiComponent::CanvasScaler(cs)) =
                parse_ugui_component(&mb, script.as_ref())
            {
                scaler = CanvasScalerConfig {
                    ui_scale_mode: cs.ui_scale_mode,
                    scale_factor: cs.scale_factor,
                    reference_resolution: [cs.reference_resolution.x, cs.reference_resolution.y],
                    screen_match_mode: cs.screen_match_mode,
                    match_width_or_height: cs.match_width_or_height,
                    reference_pixels_per_unit: cs.reference_pixels_per_unit,
                };
                break;
            }
        }

        let render_mode = canvas.render_mode_kind();

        let (world_transform, world_size) = if render_mode == CanvasRenderMode::WorldSpace {
            let xform = world_matrix(resolver, canvas.game_object, canvas_file)
                .unwrap_or_else(|_| Mat4::identity());
            (xform, [root_rt.size_delta.x, root_rt.size_delta.y])
        } else {
            (
                Mat4::identity(),
                [root_rt.size_delta.x, root_rt.size_delta.y],
            )
        };

        let root_node_idx = walk_rect_transform(
            resolver,
            out,
            cache,
            &mut ctx,
            root_rt_obj.file_index,
            root_rt_obj.path_id(),
            &root_rt,
            true,
            render_mode == CanvasRenderMode::WorldSpace,
            0,
        );

        let root_nodes = match root_node_idx {
            Some(idx) => vec![idx],
            None => Vec::new(),
        };

        out.ugui.canvases.push(UguiCanvas {
            name: go.name,
            enabled: canvas.enabled,
            render_mode,
            sorting_layer_id: canvas.sorting_layer_id,
            sorting_order: canvas.sorting_order,
            plane_distance: canvas.plane_distance,
            world_transform,
            world_size,
            scaler,
            root_nodes,
        });
    }

    // Second pass: resolve Selectable.m_TargetGraphic PPtrs to UguiNode indices.
    for (node_idx, from_file, target_ptr) in ctx.pending_targets {
        if target_ptr.is_null() {
            continue;
        }
        let Some(target_obj) = resolver.resolve_opt(from_file, target_ptr) else {
            continue;
        };
        if let Some(&target_node_idx) = ctx
            .component_to_node
            .get(&(target_obj.file_index, target_obj.path_id()))
        {
            if let Some(sel) = out
                .ugui
                .nodes
                .get_mut(node_idx)
                .and_then(|n| n.selectable.as_mut())
            {
                sel.target_graphic_node = Some(target_node_idx);
            }
        }
    }

    fn has_ancestor_canvas(
        resolver: &Resolver<'_>,
        mut cur_file: usize,
        mut next_ptr: PPtr,
        canvas_gos: &HashSet<(usize, i64)>,
    ) -> bool {
        let mut guard = 0usize;
        while !next_ptr.is_null() && guard < 256 {
            guard += 1;
            let Some(tr_obj) = resolver.resolve_opt(cur_file, next_ptr) else {
                break;
            };
            let Ok(tr) = tr_obj.typed::<Transform>() else {
                break;
            };
            if let Some(go_obj) = resolver.resolve_opt(tr_obj.file_index, tr.game_object) {
                if canvas_gos.contains(&(go_obj.file_index, go_obj.path_id())) {
                    return true;
                }
            }
            cur_file = tr_obj.file_index;
            next_ptr = tr.father;
        }
        false
    }
}

#[cfg(feature = "bundle")]
struct UguiLoadContext {
    font_cache: HashMap<(usize, i64), usize>,
    component_to_node: HashMap<(usize, i64), usize>,
    pending_targets: Vec<(usize, usize, unity_asset_model::types::PPtr)>,
    visited: HashSet<(usize, i64)>,
}

#[cfg(feature = "bundle")]
#[allow(clippy::too_many_arguments)]
fn walk_rect_transform(
    resolver: &Resolver<'_>,
    out: &mut RenderScene,
    cache: &mut LoadCache,
    ctx: &mut UguiLoadContext,
    rt_file: usize,
    rt_path_id: i64,
    rt: &unity_asset_model::classes::rect_transform::RectTransform,
    is_canvas_root: bool,
    is_world_space: bool,
    depth: usize,
) -> Option<usize> {
    use unity_asset_model::classes::{
        canvas::{CanvasGroup, CanvasRenderer},
        font::Font,
        game_object::GameObject,
        mono_behaviour::MonoBehaviour,
        mono_script::MonoScript,
        rect_transform::RectTransform,
        sprite::Sprite,
        ugui::{self as model_ugui, parse_ugui_component, UguiComponent},
    };

    use crate::ugui::{
        CanvasGroupData, RectTransformData, UguiFont, UguiGraphic, UguiGridLayout, UguiImage,
        UguiLayoutElement, UguiLayoutGroup, UguiLinearLayout, UguiMask, UguiNode, UguiRawImage,
        UguiSelectable, UguiSprite, UguiText,
    };

    if depth >= 256 || !ctx.visited.insert((rt_file, rt_path_id)) {
        return None;
    }

    let go_obj = resolver.resolve_opt(rt_file, rt.game_object)?;
    let Ok(go) = go_obj.typed::<GameObject>() else {
        return None;
    };

    let rect = if is_canvas_root {
        // The Canvas drives the root RectTransform's extents. For WorldSpace canvases with an
        // off-center pivot, shift the stretched root rect so the pivot sits at local (0, 0).
        let anchored_position = if is_world_space {
            [
                (0.5 - rt.pivot.x) * rt.size_delta.x,
                (0.5 - rt.pivot.y) * rt.size_delta.y,
            ]
        } else {
            [0.0, 0.0]
        };
        RectTransformData {
            anchor_min: [0.0, 0.0],
            anchor_max: [1.0, 1.0],
            anchored_position,
            size_delta: [0.0, 0.0],
            pivot: [0.5, 0.5],
            local_position: [0.0, 0.0, 0.0],
            local_rotation: [0.0, 0.0, 0.0, 1.0],
            local_scale: [1.0, 1.0, 1.0],
        }
    } else {
        RectTransformData {
            anchor_min: [rt.anchor_min.x, rt.anchor_min.y],
            anchor_max: [rt.anchor_max.x, rt.anchor_max.y],
            anchored_position: [rt.anchored_position.x, rt.anchored_position.y],
            size_delta: [rt.size_delta.x, rt.size_delta.y],
            pivot: [rt.pivot.x, rt.pivot.y],
            local_position: [
                rt.local_position.x,
                rt.local_position.y,
                rt.local_position.z,
            ],
            local_rotation: [
                rt.local_rotation.x,
                rt.local_rotation.y,
                rt.local_rotation.z,
                rt.local_rotation.w,
            ],
            local_scale: [rt.local_scale.x, rt.local_scale.y, rt.local_scale.z],
        }
    };

    let node_idx = out.ugui.nodes.len();
    out.ugui.nodes.push(UguiNode {
        id: go_obj.path_id() as u64,
        name: go.name.clone(),
        active: go.is_active,
        rect,
        ..Default::default()
    });

    let mut canvas_group: Option<CanvasGroupData> = None;
    let mut graphic: Option<UguiGraphic> = None;
    let mut mask: Option<UguiMask> = None;
    let mut layout_group: Option<UguiLayoutGroup> = None;
    let mut layout_element: Option<UguiLayoutElement> = None;
    let mut selectable: Option<UguiSelectable> = None;

    for &comp_ptr in &go.components {
        if comp_ptr.is_null() {
            continue;
        }
        let Some(comp_obj) = resolver.resolve_opt(go_obj.file_index, comp_ptr) else {
            continue;
        };
        match comp_obj.class_id() {
            ids::CANVAS_GROUP => {
                if let Ok(cg) = comp_obj.typed::<CanvasGroup>() {
                    if cg.enabled {
                        canvas_group = Some(CanvasGroupData {
                            alpha: cg.alpha,
                            interactable: cg.interactable,
                            blocks_raycasts: cg.blocks_raycasts,
                            ignore_parent_groups: cg.ignore_parent_groups,
                        });
                    }
                }
            }
            ids::CANVAS_RENDERER => {
                let _ = comp_obj.typed::<CanvasRenderer>();
            }
            ids::MONO_BEHAVIOUR => {
                let Ok(mb) = comp_obj.typed::<MonoBehaviour>() else {
                    continue;
                };
                let script = resolver
                    .resolve_opt(comp_obj.file_index, mb.script)
                    .and_then(|s| s.typed::<MonoScript>().ok());
                let Some(comp) = parse_ugui_component(&mb, script.as_ref()) else {
                    continue;
                };
                match comp {
                    UguiComponent::CanvasScaler(_) => {}
                    UguiComponent::Image(img) if img.enabled => {
                        ctx.component_to_node
                            .insert((comp_obj.file_index, comp_obj.path_id()), node_idx);
                        let sprite = if !img.sprite.is_null() {
                            resolver
                                .resolve_opt(comp_obj.file_index, img.sprite)
                                .and_then(|sp_obj| {
                                    let sp = sp_obj.typed::<Sprite>().ok()?;
                                    let (texture, uv_min, uv_max) = resolve_sprite_texture(
                                        resolver,
                                        out,
                                        cache,
                                        sp_obj.file_index,
                                        &sp,
                                    );
                                    Some(UguiSprite {
                                        texture,
                                        uv_min,
                                        uv_max,
                                        border: [
                                            sp.border.x,
                                            sp.border.y,
                                            sp.border.z,
                                            sp.border.w,
                                        ],
                                        rect_size: [sp.rect.width, sp.rect.height],
                                        pixels_per_unit: sp.pixels_to_units,
                                    })
                                })
                        } else {
                            None
                        };
                        graphic = Some(UguiGraphic::Image(UguiImage {
                            color: [img.color.r, img.color.g, img.color.b, img.color.a],
                            sprite,
                            image_type: img.image_type,
                            preserve_aspect: img.preserve_aspect,
                            fill_center: img.fill_center,
                            fill_method: img.fill_method,
                            fill_amount: img.fill_amount,
                            fill_clockwise: img.fill_clockwise,
                            fill_origin: img.fill_origin,
                            pixels_per_unit_multiplier: img.pixels_per_unit_multiplier,
                            raycast_target: img.raycast_target,
                        }));
                    }
                    UguiComponent::RawImage(raw) if raw.enabled => {
                        ctx.component_to_node
                            .insert((comp_obj.file_index, comp_obj.path_id()), node_idx);
                        let texture = resolve_ugui_texture(
                            resolver,
                            out,
                            cache,
                            comp_obj.file_index,
                            &raw.texture,
                        );
                        graphic = Some(UguiGraphic::RawImage(UguiRawImage {
                            color: [raw.color.r, raw.color.g, raw.color.b, raw.color.a],
                            texture,
                            uv_rect: [
                                raw.uv_rect.x,
                                raw.uv_rect.y,
                                raw.uv_rect.width,
                                raw.uv_rect.height,
                            ],
                            raycast_target: raw.raycast_target,
                        }));
                    }
                    UguiComponent::Text(txt) if txt.enabled => {
                        ctx.component_to_node
                            .insert((comp_obj.file_index, comp_obj.path_id()), node_idx);
                        let font = if !txt.font.is_null() {
                            resolver
                                .resolve_opt(comp_obj.file_index, txt.font)
                                .and_then(|f_obj| {
                                    let fkey = (f_obj.file_index, f_obj.path_id());
                                    if let Some(&existing) = ctx.font_cache.get(&fkey) {
                                        return Some(existing);
                                    }
                                    let font_asset = f_obj.typed::<Font>().ok()?;
                                    let f_idx = out.ugui.fonts.len();
                                    out.ugui.fonts.push(UguiFont {
                                        name: font_asset.name,
                                        data: font_asset.font_data,
                                    });
                                    ctx.font_cache.insert(fkey, f_idx);
                                    Some(f_idx)
                                })
                        } else {
                            None
                        };
                        let line_spacing = if txt.is_tmp {
                            (1.0 + txt.line_spacing / 100.0).max(0.5)
                        } else {
                            txt.line_spacing.max(0.1)
                        };
                        graphic = Some(UguiGraphic::Text(UguiText {
                            text: txt.text,
                            color: [txt.color.r, txt.color.g, txt.color.b, txt.color.a],
                            font,
                            font_size: txt.font_size,
                            alignment: txt.alignment,
                            line_spacing,
                            rich_text: txt.rich_text,
                            wrap: txt.horizontal_overflow == model_ugui::HorizontalOverflow::Wrap,
                            overflow_truncate: txt.vertical_overflow
                                == model_ugui::VerticalOverflow::Truncate,
                            raycast_target: txt.raycast_target,
                        }));
                    }
                    UguiComponent::Mask(m) if m.enabled => {
                        mask = Some(UguiMask::Mask {
                            show_mask_graphic: m.show_mask_graphic,
                        });
                    }
                    UguiComponent::RectMask2D(rm) if rm.enabled => {
                        mask = Some(UguiMask::RectMask2D {
                            padding: [rm.padding.x, rm.padding.y, rm.padding.z, rm.padding.w],
                        });
                    }
                    UguiComponent::HorizontalLayoutGroup(h) if h.enabled => {
                        layout_group = Some(UguiLayoutGroup::Horizontal(UguiLinearLayout {
                            padding: [
                                h.padding[0] as f32,
                                h.padding[1] as f32,
                                h.padding[2] as f32,
                                h.padding[3] as f32,
                            ],
                            child_alignment: h.child_alignment,
                            spacing: h.spacing,
                            child_force_expand_width: h.child_force_expand_width,
                            child_force_expand_height: h.child_force_expand_height,
                            child_control_width: h.child_control_width,
                            child_control_height: h.child_control_height,
                            reverse_arrangement: h.reverse_arrangement,
                        }));
                    }
                    UguiComponent::VerticalLayoutGroup(v) if v.enabled => {
                        layout_group = Some(UguiLayoutGroup::Vertical(UguiLinearLayout {
                            padding: [
                                v.padding[0] as f32,
                                v.padding[1] as f32,
                                v.padding[2] as f32,
                                v.padding[3] as f32,
                            ],
                            child_alignment: v.child_alignment,
                            spacing: v.spacing,
                            child_force_expand_width: v.child_force_expand_width,
                            child_force_expand_height: v.child_force_expand_height,
                            child_control_width: v.child_control_width,
                            child_control_height: v.child_control_height,
                            reverse_arrangement: v.reverse_arrangement,
                        }));
                    }
                    UguiComponent::GridLayoutGroup(g) if g.enabled => {
                        layout_group = Some(UguiLayoutGroup::Grid(UguiGridLayout {
                            padding: [
                                g.padding[0] as f32,
                                g.padding[1] as f32,
                                g.padding[2] as f32,
                                g.padding[3] as f32,
                            ],
                            child_alignment: g.child_alignment,
                            cell_size: [g.cell_size.x, g.cell_size.y],
                            spacing: [g.spacing.x, g.spacing.y],
                            start_corner: g.start_corner,
                            start_axis: g.start_axis,
                            constraint: g.constraint,
                            constraint_count: g.constraint_count,
                        }));
                    }
                    UguiComponent::LayoutElement(le) if le.enabled => {
                        layout_element = Some(UguiLayoutElement {
                            ignore_layout: le.ignore_layout,
                            min_width: le.min_width,
                            min_height: le.min_height,
                            preferred_width: le.preferred_width,
                            preferred_height: le.preferred_height,
                            flexible_width: le.flexible_width,
                            flexible_height: le.flexible_height,
                        });
                    }
                    UguiComponent::Selectable(sel) if sel.enabled => {
                        let (slider_value, slider_min, slider_max) =
                            sel.slider_value.unwrap_or((0.0, 0.0, 1.0));
                        selectable = Some(UguiSelectable {
                            kind: sel.kind,
                            interactable: sel.interactable,
                            normal_color: [
                                sel.normal_color.r,
                                sel.normal_color.g,
                                sel.normal_color.b,
                                sel.normal_color.a,
                            ],
                            highlighted_color: [
                                sel.highlighted_color.r,
                                sel.highlighted_color.g,
                                sel.highlighted_color.b,
                                sel.highlighted_color.a,
                            ],
                            pressed_color: [
                                sel.pressed_color.r,
                                sel.pressed_color.g,
                                sel.pressed_color.b,
                                sel.pressed_color.a,
                            ],
                            selected_color: [
                                sel.selected_color.r,
                                sel.selected_color.g,
                                sel.selected_color.b,
                                sel.selected_color.a,
                            ],
                            disabled_color: [
                                sel.disabled_color.r,
                                sel.disabled_color.g,
                                sel.disabled_color.b,
                                sel.disabled_color.a,
                            ],
                            color_multiplier: sel.color_multiplier,
                            target_graphic_node: None,
                            is_on: sel.is_on.unwrap_or(false),
                            slider_value,
                            slider_min,
                            slider_max,
                        });
                        if !sel.target_graphic.is_null() {
                            ctx.pending_targets.push((
                                node_idx,
                                comp_obj.file_index,
                                sel.target_graphic,
                            ));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    {
        let node = &mut out.ugui.nodes[node_idx];
        node.canvas_group = canvas_group;
        node.graphic = graphic;
        node.mask = mask;
        node.layout_group = layout_group;
        node.layout_element = layout_element;
        node.selectable = selectable;
    }

    let mut children = Vec::new();
    for &child_ptr in &rt.children {
        if child_ptr.is_null() {
            continue;
        }
        let Some(child_obj) = resolver.resolve_opt(rt_file, child_ptr) else {
            continue;
        };
        let Ok(child_rt) = child_obj.typed::<RectTransform>() else {
            continue;
        };
        if let Some(child_idx) = walk_rect_transform(
            resolver,
            out,
            cache,
            ctx,
            child_obj.file_index,
            child_obj.path_id(),
            &child_rt,
            false,
            is_world_space,
            depth + 1,
        ) {
            children.push(child_idx);
        }
    }
    out.ugui.nodes[node_idx].children = children;
    Some(node_idx)
}

#[cfg(feature = "bundle")]
fn resolve_ugui_texture(
    resolver: &Resolver<'_>,
    out: &mut RenderScene,
    cache: &mut LoadCache,
    from_file: usize,
    ptr: &unity_asset_model::types::PPtr,
) -> Option<usize> {
    if ptr.is_null() {
        return None;
    }
    #[cfg(feature = "textures")]
    {
        match add_texture(resolver, out, cache, ptr, from_file, true) {
            Ok(idx) if idx < out.textures.len() => Some(idx),
            _ => None,
        }
    }
    #[cfg(not(feature = "textures"))]
    {
        let _ = (resolver, out, cache, from_file);
        None
    }
}

#[cfg(feature = "bundle")]
fn resolve_sprite_texture(
    resolver: &Resolver<'_>,
    out: &mut RenderScene,
    cache: &mut LoadCache,
    sprite_file: usize,
    sprite: &unity_asset_model::classes::sprite::Sprite,
) -> (Option<usize>, [f32; 2], [f32; 2]) {
    let tex = resolve_ugui_texture(resolver, out, cache, sprite_file, &sprite.texture);
    if let Some(idx) = tex {
        let t = &out.textures[idx];
        let (uv_min, uv_max) = sprite.uv_bounds(t.width, t.height);
        (Some(idx), uv_min, uv_max)
    } else {
        (None, [0.0, 0.0], [1.0, 1.0])
    }
}

/// Extract the world renderer components: `LODGroup`s (tagging their member
/// meshes), `LineRenderer`s, `TrailRenderer`s, `SpriteRenderer`s,
/// `ParticleSystem`s and `Terrain`s.
/// `renderer_meshes` maps a renderer object `(file, path id)` to the index of
/// the mesh it produced, which is how a group's renderer references find
/// their meshes. A malformed component is skipped, never fatal.
#[cfg(feature = "world")]
fn add_components(
    resolver: &Resolver<'_>,
    out: &mut RenderScene,
    cache: &mut LoadCache,
    renderer_meshes: &HashMap<(usize, i64), usize>,
) {
    use unity_asset_model::classes::curves::{AnimationCurve, Gradient};
    use unity_asset_model::classes::line_renderer::LineRenderer;
    use unity_asset_model::classes::lod_group::LodGroup as UnityLodGroup;
    use unity_asset_model::classes::sprite::Sprite as UnitySprite;
    use unity_asset_model::classes::sprite_renderer::SpriteRenderer;
    use unity_asset_model::classes::trail_renderer::TrailRenderer;

    fn curve(c: &AnimationCurve) -> crate::world::Curve {
        crate::world::Curve {
            keys: c
                .keys
                .iter()
                .map(|k| [k.time, k.value, k.in_slope, k.out_slope])
                .collect(),
        }
    }
    fn gradient(g: &Gradient) -> crate::world::Gradient {
        crate::world::Gradient {
            color_keys: g
                .color_keys
                .iter()
                .map(|(t, c)| (*t, [c.r, c.g, c.b]))
                .collect(),
            alpha_keys: g.alpha_keys.clone(),
            fixed: g.mode == unity_asset_model::classes::curves::gradient_mode::FIXED,
        }
    }
    // The material a component draws with (the first slot) and its tint; a
    // missing/null material is the scene's trailing default slot, white.
    fn component_material(
        resolver: &Resolver<'_>,
        out: &mut RenderScene,
        cache: &mut LoadCache,
        materials: &[unity_asset_model::types::PPtr],
        from_file: usize,
    ) -> (usize, [f32; 4]) {
        match materials.first() {
            Some(p) if !p.is_null() => match add_material(resolver, out, cache, p, from_file) {
                Ok(index) => {
                    let tint = out
                        .materials
                        .get(index)
                        .map(|m| m.color)
                        .unwrap_or([1.0; 4]);
                    (index, tint)
                }
                Err(_) => (out.materials.len(), [1.0; 4]),
            },
            _ => (out.materials.len(), [1.0; 4]),
        }
    }

    // LODGroups first: they tag meshes that are already loaded.
    for obj in resolver.of_class(ids::LOD_GROUP) {
        let group = match obj.typed::<UnityLodGroup>() {
            Ok(g) if g.enabled && !g.lods.is_empty() => g,
            _ => continue,
        };
        let group_index = out.world.lod_groups.len();
        let transform = world_matrix(resolver, group.game_object, obj.file_index)
            .unwrap_or_else(|_| Mat4::identity());
        let center = match group.local_reference_point {
            Some(p) => transform.transform_point([p.x, p.y, p.z]),
            None => transform.transform_point([0.0, 0.0, 0.0]),
        };
        // Radius from the member meshes' world bounds when they loaded (the
        // authored m_Size is a diameter in local space, scaled by the
        // transform); the larger of the two keeps screen height honest for
        // groups whose members sit away from the reference point.
        let mut radius = group.size.map(|s| s * 0.5).unwrap_or(0.0);
        let axis_scale = [
            crate::math::length([transform.0[0], transform.0[1], transform.0[2]]),
            crate::math::length([transform.0[4], transform.0[5], transform.0[6]]),
            crate::math::length([transform.0[8], transform.0[9], transform.0[10]]),
        ];
        radius *= axis_scale[0]
            .max(axis_scale[1])
            .max(axis_scale[2])
            .max(1e-6);
        for (level, lod) in group.lods.iter().enumerate() {
            for renderer_ptr in &lod.renderers {
                let Some(target) = resolver.resolve_opt(obj.file_index, *renderer_ptr) else {
                    continue;
                };
                let Some(&mesh_index) = renderer_meshes.get(&(target.file_index, target.path_id()))
                else {
                    continue;
                };
                if let Some(mesh) = out.meshes.get_mut(mesh_index) {
                    if mesh.lod.is_none() {
                        mesh.lod = Some(crate::model::LodAssignment {
                            group: group_index,
                            level,
                        });
                    }
                    let bounds = mesh.local_bounds().transformed(&mesh.transform);
                    let reach = crate::math::length(crate::math::sub(bounds.center, center))
                        + bounds.radius;
                    radius = radius.max(reach);
                }
            }
        }
        out.world.lod_groups.push(crate::world::LodGroup {
            center,
            radius: radius.max(1e-4),
            levels: group
                .lods
                .iter()
                .map(|lod| crate::world::LodLevel {
                    screen_relative_height: lod.screen_relative_height,
                    fade_transition_width: lod.fade_transition_width,
                })
                .collect(),
            fade_mode: crate::world::LodFadeMode::from_unity(group.fade_mode),
            animate_cross_fading: group.animate_cross_fading,
        });
    }

    for obj in resolver.of_class(ids::LINE_RENDERER) {
        let line = match obj.typed::<LineRenderer>() {
            Ok(l) if l.enabled => l,
            _ => continue,
        };
        let (material, tint) =
            component_material(resolver, out, cache, &line.materials, obj.file_index);
        out.world.lines.push(crate::world::Line {
            positions: line.positions.iter().map(|p| [p.x, p.y, p.z]).collect(),
            use_world_space: line.use_world_space,
            loop_: line.loop_,
            width_curve: curve(&line.width_curve),
            width_multiplier: line.width_multiplier,
            gradient: gradient(&line.color_gradient),
            alignment: crate::world::RibbonAlignment::from_unity(line.parameters.alignment),
            texture_mode: crate::world::RibbonTextureMode::from_unity(line.parameters.texture_mode),
            texture_scale: [
                line.parameters.texture_scale.x,
                line.parameters.texture_scale.y,
            ],
            num_corner_vertices: line.parameters.num_corner_vertices,
            num_cap_vertices: line.parameters.num_cap_vertices,
            material,
            tint,
            transform: world_matrix(resolver, line.game_object, obj.file_index)
                .unwrap_or_else(|_| Mat4::identity()),
        });
    }

    for obj in resolver.of_class(ids::TRAIL_RENDERER) {
        let trail = match obj.typed::<TrailRenderer>() {
            Ok(t) if t.enabled => t,
            _ => continue,
        };
        let (material, tint) =
            component_material(resolver, out, cache, &trail.materials, obj.file_index);
        out.world.trails.push(crate::world::Trail {
            time: trail.time,
            min_vertex_distance: trail.min_vertex_distance,
            emitting: trail.emitting,
            width_curve: curve(&trail.width_curve),
            width_multiplier: trail.width_multiplier,
            gradient: gradient(&trail.color_gradient),
            alignment: crate::world::RibbonAlignment::from_unity(trail.parameters.alignment),
            texture_mode: crate::world::RibbonTextureMode::from_unity(
                trail.parameters.texture_mode,
            ),
            texture_scale: [
                trail.parameters.texture_scale.x,
                trail.parameters.texture_scale.y,
            ],
            num_corner_vertices: trail.parameters.num_corner_vertices,
            num_cap_vertices: trail.parameters.num_cap_vertices,
            material,
            tint,
            transform: world_matrix(resolver, trail.game_object, obj.file_index)
                .unwrap_or_else(|_| Mat4::identity()),
        });
    }

    for obj in resolver.of_class(ids::SPRITE_RENDERER) {
        let renderer = match obj.typed::<SpriteRenderer>() {
            Ok(r) if r.enabled => r,
            _ => continue,
        };
        let Some(sprite_ptr) = renderer.sprite.filter(|p| !p.is_null()) else {
            continue; // no sprite assigned: Unity draws nothing
        };
        let sprite = match resolver.typed::<UnitySprite>(obj.file_index, sprite_ptr) {
            Ok(s) => s,
            Err(_) => continue,
        };
        let sprite_file = resolver
            .resolve_opt(obj.file_index, sprite_ptr)
            .map(|o| o.file_index)
            .unwrap_or(obj.file_index);
        let (texture, uv_min, uv_max) =
            resolve_sprite_texture(resolver, out, cache, sprite_file, &sprite);
        let (material, tint) =
            component_material(resolver, out, cache, &renderer.materials, obj.file_index);
        let ppu = if sprite.pixels_to_units > 0.0 {
            sprite.pixels_to_units
        } else {
            100.0
        };
        out.world.sprites.push(crate::world::Sprite {
            transform: world_matrix(resolver, renderer.game_object, obj.file_index)
                .unwrap_or_else(|_| Mat4::identity()),
            color: [
                renderer.color.r * tint[0],
                renderer.color.g * tint[1],
                renderer.color.b * tint[2],
                renderer.color.a * tint[3],
            ],
            flip_x: renderer.flip_x,
            flip_y: renderer.flip_y,
            draw_mode: crate::world::SpriteDrawMode::from_unity(renderer.draw_mode),
            size: [renderer.size.x, renderer.size.y],
            adaptive_mode_threshold: renderer.adaptive_mode_threshold,
            sorting_order: renderer.sorting_order.unwrap_or(0),
            texture,
            uv_min,
            uv_max,
            sprite_size: [sprite.rect.width / ppu, sprite.rect.height / ppu],
            pivot: [sprite.pivot.x, sprite.pivot.y],
            border: [
                sprite.border.x / ppu,
                sprite.border.y / ppu,
                sprite.border.z / ppu,
                sprite.border.w / ppu,
            ],
            material,
        });
    }

    // ParticleSystems, paired with their renderers.
    add_particles(resolver, out, cache);

    // Terrains: heightmap surface, splat layers, trees and detail prototypes.
    add_terrains(resolver, out, cache);
}

/// Extract every `ParticleSystem` in the bundle, paired with the
/// `ParticleSystemRenderer` on the same GameObject (material, render mode,
/// sorting). A system without a renderer draws as a default billboard; a
/// malformed component is skipped, never fatal.
#[cfg(feature = "world")]
fn add_particles(resolver: &Resolver<'_>, out: &mut RenderScene, cache: &mut LoadCache) {
    use crate::world as w;
    use unity_asset_model::classes::curves::{AnimationCurve, Gradient};
    use unity_asset_model::classes::material::SurfaceMode;
    use unity_asset_model::classes::mesh::Mesh as UnityMesh;
    use unity_asset_model::classes::particle_system::{
        MinMaxCurve as UnityMinMaxCurve, MinMaxGradient as UnityMinMaxGradient, ParticleSystem,
        ParticleSystemRenderer,
    };

    fn curve(c: &AnimationCurve) -> w::Curve {
        w::Curve {
            keys: c
                .keys
                .iter()
                .map(|k| [k.time, k.value, k.in_slope, k.out_slope])
                .collect(),
        }
    }
    fn gradient(g: &Gradient) -> w::Gradient {
        w::Gradient {
            color_keys: g
                .color_keys
                .iter()
                .map(|(t, c)| (*t, [c.r, c.g, c.b]))
                .collect(),
            alpha_keys: g.alpha_keys.clone(),
            fixed: g.mode == unity_asset_model::classes::curves::gradient_mode::FIXED,
        }
    }
    fn min_max_curve(c: &UnityMinMaxCurve) -> w::MinMaxCurve {
        w::MinMaxCurve {
            mode: w::CurveMode::from_unity(c.state),
            scalar: c.scalar,
            min_scalar: c.min_scalar,
            max_curve: curve(&c.max_curve),
            min_curve: curve(&c.min_curve),
        }
    }
    fn min_max_gradient(g: &UnityMinMaxGradient) -> w::MinMaxGradient {
        w::MinMaxGradient {
            mode: w::GradientMode::from_unity(g.state),
            min_color: [g.min_color.r, g.min_color.g, g.min_color.b, g.min_color.a],
            max_color: [g.max_color.r, g.max_color.g, g.max_color.b, g.max_color.a],
            min_gradient: gradient(&g.min_gradient),
            max_gradient: gradient(&g.max_gradient),
        }
    }

    // Renderers by owning GameObject, so a system finds its renderer.
    let mut renderers: HashMap<(usize, i64), (usize, ParticleSystemRenderer)> = HashMap::new();
    for obj in resolver.of_class(ids::PARTICLE_SYSTEM_RENDERER) {
        if let Ok(renderer) = obj.typed::<ParticleSystemRenderer>() {
            if renderer.enabled {
                renderers.insert(
                    (obj.file_index, renderer.game_object.path_id),
                    (obj.file_index, renderer),
                );
            }
        }
    }

    for obj in resolver.of_class(ids::PARTICLE_SYSTEM) {
        let system = match obj.typed::<ParticleSystem>() {
            Ok(s) if s.enabled => s,
            _ => continue,
        };
        let renderer = renderers
            .get(&(obj.file_index, system.game_object.path_id))
            .map(|(_, r)| r.clone());
        let renderer_file = renderers
            .get(&(obj.file_index, system.game_object.path_id))
            .map(|(f, _)| *f)
            .unwrap_or(obj.file_index);

        // Material, tint and blend mode. The blend is decided here, where
        // the material's blend factors are still visible: an additive
        // destination factor (Unity BlendMode.One) is the additive
        // particle shader family; a transparent surface is alpha; anything
        // else is opaque. A missing material is Unity's default particle
        // material, which alpha-blends.
        let (material, tint, blend) = match renderer
            .as_ref()
            .and_then(|r| r.materials.first())
            .filter(|p| !p.is_null())
        {
            Some(ptr) => {
                let blend = resolver
                    .typed::<Material>(renderer_file, *ptr)
                    .map(|mat| {
                        let dst = mat.saved.int("_DstBlend").unwrap_or(-1);
                        if dst == 1 {
                            w::ParticleBlend::Additive
                        } else if mat.surface_mode() == SurfaceMode::Transparent
                            || mat.render_queue() >= 3000
                        {
                            w::ParticleBlend::Alpha
                        } else {
                            w::ParticleBlend::Opaque
                        }
                    })
                    .unwrap_or(w::ParticleBlend::Alpha);
                match add_material(resolver, out, cache, ptr, renderer_file) {
                    Ok(index) => {
                        let tint = out
                            .materials
                            .get(index)
                            .map(|m| m.color)
                            .unwrap_or([1.0; 4]);
                        (index, tint, blend)
                    }
                    Err(_) => (out.materials.len(), [1.0; 4], w::ParticleBlend::Alpha),
                }
            }
            None => (out.materials.len(), [1.0; 4], w::ParticleBlend::Alpha),
        };
        let texture = out.materials.get(material).and_then(|m| m.main_texture);

        // The instanced mesh for mesh render mode.
        let mesh = renderer
            .as_ref()
            .and_then(|r| r.mesh)
            .and_then(|ptr| resolver.typed::<UnityMesh>(renderer_file, ptr).ok())
            .and_then(|mesh| {
                let positions = mesh.positions().ok()?;
                if positions.is_empty() || positions.len() > 100_000 {
                    return None;
                }
                let stream = mesh.vertex_stream().unwrap_or_default();
                let uvs = (0..positions.len())
                    .map(|v| {
                        [
                            stream.get(v * 11 + 9).copied().unwrap_or(0.0),
                            stream.get(v * 11 + 10).copied().unwrap_or(0.0),
                        ]
                    })
                    .collect();
                let indices = mesh
                    .sub_meshes
                    .first()
                    .and_then(|sub| mesh.submesh_indices(sub).ok())
                    .unwrap_or_else(|| mesh.indices().unwrap_or_default());
                let particle_mesh = w::ParticleMesh {
                    positions: positions.iter().map(|p| [p.x, p.y, p.z]).collect(),
                    uvs,
                    indices,
                };
                particle_mesh.is_usable().then_some(particle_mesh)
            });

        let (shape_kind, shape_shell) = w::ParticleShapeKind::from_unity(system.shape.shape_type);
        // A stable seed when Unity would randomize: the component's own
        // identity, so the same bundle renders the same particles.
        let seed = if system.auto_random_seed {
            let mut h = (obj.path_id() as u64) ^ ((obj.file_index as u64) << 32);
            h ^= h >> 33;
            h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
            h ^= h >> 33;
            h as u32
        } else {
            system.random_seed
        };

        out.world.particles.push(w::ParticleSystem {
            transform: world_matrix(resolver, system.game_object, obj.file_index)
                .unwrap_or_else(|_| Mat4::identity()),
            duration: system.duration,
            looping: system.looping,
            prewarm: system.prewarm,
            start_delay: min_max_curve(&system.start_delay),
            start_lifetime: min_max_curve(&system.start_lifetime),
            start_speed: min_max_curve(&system.start_speed),
            start_size: min_max_curve(&system.start_size),
            start_size_axes: [
                min_max_curve(&system.start_size_x),
                min_max_curve(&system.start_size_y),
                min_max_curve(&system.start_size_z),
            ],
            start_size_3d: system.start_size_3d,
            start_rotation: min_max_curve(&system.start_rotation),
            start_rotation_axes: [
                min_max_curve(&system.start_rotation_x),
                min_max_curve(&system.start_rotation_y),
                min_max_curve(&system.start_rotation_z),
            ],
            start_rotation_3d: system.start_rotation_3d,
            randomize_rotation_direction: system.randomize_rotation_direction,
            start_color: min_max_gradient(&system.start_color),
            gravity_modifier: min_max_curve(&system.gravity_modifier),
            simulation_space: w::ParticleSimulationSpace::from_unity(system.simulation_space),
            simulation_speed: system.simulation_speed,
            max_particles: system.max_particles.max(0) as usize,
            play_on_awake: system.play_on_awake,
            seed,
            emission: w::ParticleEmission {
                enabled: system.emission.enabled,
                rate_over_time: min_max_curve(&system.emission.rate_over_time),
                rate_over_distance: min_max_curve(&system.emission.rate_over_distance),
                bursts: system
                    .emission
                    .bursts
                    .iter()
                    .map(|b| w::ParticleBurst {
                        time: b.time,
                        count: min_max_curve(&b.count),
                        cycle_count: b.cycle_count,
                        repeat_interval: b.repeat_interval,
                        probability: b.probability,
                    })
                    .collect(),
            },
            shape: w::ParticleShape {
                enabled: system.shape.enabled,
                kind: shape_kind,
                shell: shape_shell,
                angle_deg: system.shape.angle,
                radius: system.shape.radius,
                radius_thickness: system.shape.radius_thickness,
                arc_deg: system.shape.arc,
                arc_mode: system.shape.arc_mode,
                arc_spread: system.shape.arc_spread,
                length: system.shape.length,
                box_thickness: [
                    system.shape.box_thickness.x,
                    system.shape.box_thickness.y,
                    system.shape.box_thickness.z,
                ],
                donut_radius: system.shape.donut_radius,
                position: [
                    system.shape.position.x,
                    system.shape.position.y,
                    system.shape.position.z,
                ],
                rotation_deg: [
                    system.shape.rotation.x,
                    system.shape.rotation.y,
                    system.shape.rotation.z,
                ],
                scale: [
                    system.shape.scale.x,
                    system.shape.scale.y,
                    system.shape.scale.z,
                ],
                align_to_direction: system.shape.align_to_direction,
                random_direction_amount: system.shape.random_direction_amount,
                spherical_direction_amount: system.shape.spherical_direction_amount,
                random_position_amount: system.shape.random_position_amount,
                normal_offset: system.shape.normal_offset,
            },
            velocity_over_lifetime: system.velocity_over_lifetime.enabled.then(|| {
                let v = &system.velocity_over_lifetime;
                w::ParticleVelocity {
                    linear: [
                        min_max_curve(&v.x),
                        min_max_curve(&v.y),
                        min_max_curve(&v.z),
                    ],
                    orbital: [
                        min_max_curve(&v.orbital_x),
                        min_max_curve(&v.orbital_y),
                        min_max_curve(&v.orbital_z),
                    ],
                    radial: min_max_curve(&v.radial),
                    speed_modifier: min_max_curve(&v.speed_modifier),
                    in_world_space: v.in_world_space,
                }
            }),
            color_over_lifetime: system
                .color_over_lifetime
                .enabled
                .then(|| min_max_gradient(&system.color_over_lifetime.color)),
            size_over_lifetime: system.size_over_lifetime.enabled.then(|| {
                let s = &system.size_over_lifetime;
                w::ParticleSizeOverLifetime {
                    size: min_max_curve(&s.size),
                    axes: [
                        min_max_curve(&s.x),
                        min_max_curve(&s.y),
                        min_max_curve(&s.z),
                    ],
                    separate_axes: s.separate_axes,
                }
            }),
            rotation_over_lifetime: system.rotation_over_lifetime.enabled.then(|| {
                let r = &system.rotation_over_lifetime;
                w::ParticleRotationOverLifetime {
                    axes: [
                        min_max_curve(&r.x),
                        min_max_curve(&r.y),
                        min_max_curve(&r.z),
                    ],
                    separate_axes: r.separate_axes,
                }
            }),
            force_over_lifetime: system.force_over_lifetime.enabled.then(|| {
                let f = &system.force_over_lifetime;
                w::ParticleForce {
                    axes: [
                        min_max_curve(&f.x),
                        min_max_curve(&f.y),
                        min_max_curve(&f.z),
                    ],
                    in_world_space: f.in_world_space,
                }
            }),
            render_mode: renderer
                .as_ref()
                .map(|r| w::ParticleRenderMode::from_unity(r.render_mode))
                .unwrap_or_default(),
            sort_mode: renderer
                .as_ref()
                .map(|r| w::ParticleSortMode::from_unity(r.sort_mode))
                .unwrap_or_default(),
            sorting_order: renderer.as_ref().map(|r| r.sorting_order).unwrap_or(0),
            sorting_fudge: renderer.as_ref().map(|r| r.sorting_fudge).unwrap_or(0.0),
            velocity_scale: renderer.as_ref().map(|r| r.velocity_scale).unwrap_or(0.0),
            length_scale: renderer.as_ref().map(|r| r.length_scale).unwrap_or(2.0),
            camera_velocity_scale: renderer
                .as_ref()
                .map(|r| r.camera_velocity_scale)
                .unwrap_or(0.0),
            min_particle_size: renderer
                .as_ref()
                .map(|r| r.min_particle_size)
                .unwrap_or(0.0),
            max_particle_size: renderer
                .as_ref()
                .map(|r| r.max_particle_size)
                .unwrap_or(0.5),
            flip: renderer
                .as_ref()
                .map(|r| [r.flip.x, r.flip.y, r.flip.z])
                .unwrap_or([0.0; 3]),
            pivot: renderer
                .as_ref()
                .map(|r| [r.pivot.x, r.pivot.y, r.pivot.z])
                .unwrap_or([0.0; 3]),
            mesh,
            blend,
            material,
            tint,
            texture,
        });
    }
}

/// Extract the world's post-processing (Phase 4-1): the winning global
/// volume's profile, merged into [`crate::world::PostProcess`].
///
/// Both stacks store this as `MonoBehaviour`s — PPv2 `PostProcessVolume` /
/// `PostProcessProfile` / effect settings, URP `Volume` / `VolumeProfile` /
/// effect settings — recognized by
/// `unity_asset_model::classes::post_process`. Only enabled *global*
/// volumes compete (a local volume needs a camera position inside its
/// collider, which a static scene load does not have); among them the
/// highest `priority` wins, matching Unity's volume ordering, and its
/// `weight` scales the effect strengths. A world with no such volume keeps
/// `post_process: None` and renders exactly as before.
#[cfg(feature = "world")]
fn add_post_process(resolver: &Resolver<'_>, out: &mut RenderScene) {
    use unity_asset_model::classes::mono_behaviour::MonoBehaviour;
    use unity_asset_model::classes::mono_script::MonoScript;
    use unity_asset_model::classes::post_process::{
        parse_post_process_component, PostProcessComponent, PostProcessStack,
    };

    let parse = |obj: &unity_asset_model::object::Object<'_>| {
        let mb = obj.typed::<MonoBehaviour>().ok()?;
        let script = resolver
            .resolve_opt(obj.file_index, mb.script)
            .and_then(|s| s.typed::<MonoScript>().ok());
        parse_post_process_component(&mb, script.as_ref())
            .map(|component| (obj.file_index, component))
    };

    // The winning volume: enabled, global, weighted, highest priority.
    let mut winner: Option<(
        usize,
        unity_asset_model::classes::post_process::PostProcessVolume,
    )> = None;
    for obj in resolver.of_class(ids::MONO_BEHAVIOUR) {
        let Some((file, PostProcessComponent::Volume(volume))) = parse(&obj) else {
            continue;
        };
        if !volume.enabled || !volume.is_global || volume.weight <= 0.0 || volume.profile.is_null()
        {
            continue;
        }
        let better = winner
            .as_ref()
            .is_none_or(|(_, current)| volume.priority > current.priority);
        if better {
            winner = Some((file, volume));
        }
    }
    let Some((volume_file, volume)) = winner else {
        return;
    };
    let Some(profile_obj) = resolver.resolve_opt(volume_file, volume.profile) else {
        return;
    };
    let Some((profile_file, PostProcessComponent::Profile(profile))) = parse(&profile_obj) else {
        return;
    };

    let weight = volume.weight.clamp(0.0, 1.0);
    let mut post = crate::world::PostProcess {
        weight,
        ..Default::default()
    };
    let mut any = false;
    for setting in &profile.settings {
        if setting.is_null() {
            continue;
        }
        let Some(effect_obj) = resolver.resolve_opt(profile_file, *setting) else {
            continue;
        };
        let Some((_, component)) = parse(&effect_obj) else {
            continue;
        };
        match component {
            PostProcessComponent::Bloom(bloom) if bloom.active && bloom.enabled => {
                any = true;
                // URP spells the spread as `scatter` (0..=1); map it onto
                // the PPv2-style diffusion level count the renderer uses.
                let diffusion = if bloom.stack == PostProcessStack::UniversalRp {
                    1.0 + bloom.scatter.clamp(0.0, 1.0) * 6.0
                } else {
                    bloom.diffusion
                };
                post.bloom = Some(crate::world::BloomSettings {
                    intensity: bloom.intensity * weight,
                    threshold: bloom.threshold,
                    soft_knee: bloom.soft_knee.clamp(0.0, 1.0),
                    clamp: bloom.clamp,
                    diffusion,
                    color: [bloom.color.r, bloom.color.g, bloom.color.b, bloom.color.a],
                    fast_mode: bloom.fast_mode,
                });
            }
            PostProcessComponent::ColorGrading(grading) if grading.active && grading.enabled => {
                any = true;
                post.tonemapper = tonemapper_of(grading.tonemapper);
                post.exposure = grading.post_exposure * weight;
                post.temperature = grading.temperature * weight;
                post.tint = grading.tint * weight;
                post.hue_shift = grading.hue_shift * weight;
                post.saturation = grading.saturation * weight;
                post.contrast = grading.contrast * weight;
                post.color_filter = lerp_color_filter(grading.color_filter, weight);
            }
            PostProcessComponent::Tonemapping(tonemapping)
                if tonemapping.active && tonemapping.enabled =>
            {
                any = true;
                post.tonemapper = tonemapper_of(tonemapping.mode);
            }
            PostProcessComponent::ColorAdjustments(adjustments)
                if adjustments.active && adjustments.enabled =>
            {
                any = true;
                post.exposure = adjustments.post_exposure * weight;
                post.contrast = adjustments.contrast * weight;
                post.hue_shift = adjustments.hue_shift * weight;
                post.saturation = adjustments.saturation * weight;
                post.color_filter = lerp_color_filter(adjustments.color_filter, weight);
            }
            PostProcessComponent::Vignette(vignette) if vignette.active && vignette.enabled => {
                any = true;
                post.vignette = Some(crate::world::VignetteSettings {
                    color: [
                        vignette.color.r,
                        vignette.color.g,
                        vignette.color.b,
                        vignette.color.a,
                    ],
                    center: [vignette.center.x, vignette.center.y],
                    intensity: vignette.intensity * weight,
                    smoothness: vignette.smoothness,
                    roundness: vignette.roundness,
                    rounded: vignette.rounded,
                });
            }
            _ => {}
        }
    }
    if any {
        out.world.post_process = Some(post);
    }
}

/// Map the asset layer's tonemapper onto the render-scene one.
#[cfg(feature = "world")]
fn tonemapper_of(
    tonemapper: unity_asset_model::classes::post_process::Tonemapper,
) -> crate::world::Tonemapper {
    use unity_asset_model::classes::post_process::Tonemapper as Asset;
    match tonemapper {
        Asset::None => crate::world::Tonemapper::None,
        Asset::Neutral => crate::world::Tonemapper::Neutral,
        Asset::Aces => crate::world::Tonemapper::Aces,
    }
}

/// Blend a colour filter toward white by the volume weight, so a
/// half-weight volume half-applies its filter.
#[cfg(feature = "world")]
fn lerp_color_filter(color: unity_asset_model::types::Color, weight: f32) -> [f32; 4] {
    let lerp = |c: f32| 1.0 + (c - 1.0) * weight;
    [lerp(color.r), lerp(color.g), lerp(color.b), color.a]
}

#[cfg(feature = "world")]
fn add_world(resolver: &Resolver<'_>, out: &mut RenderScene, cache: &mut LoadCache) {
    use unity_asset_model::classes::light::Light;
    use unity_asset_model::classes::render_settings::RenderSettings;

    // Post-processing first: it must be extracted even when the bundle has
    // no RenderSettings (the atmosphere early-return below).
    add_post_process(resolver, out);

    // Lights: every enabled Light component, positioned through its GameObject's transform chain so a
    // light parented under a moving rig still ends up where the rig puts it.
    for obj in resolver.of_class(ids::LIGHT) {
        let light = match obj.typed::<Light>() {
            Ok(light) => light,
            Err(e) => {
                eprintln!("unity-render: skipping light {}: {e:#}", obj.path_id());
                continue;
            }
        };
        if !light.enabled {
            continue;
        }
        let from_file = obj.file_index;
        let go_ptr = light.game_object;
        // Position and orientation come from the same decomposition the mesh placement uses, so a
        // light under a moving rig lands where the rig puts it.
        let (position, rotation, _) = world_matrix(resolver, go_ptr, from_file)
            .map(|m| crate::math::decompose_trs(&m))
            .unwrap_or(([0.0; 3], [0.0, 0.0, 0.0, 1.0], [1.0; 3]));
        out.world.lights.push(crate::world::Light {
            kind: crate::world::LightKind::from_unity(light.light_type),
            color: [light.color.r, light.color.g, light.color.b, light.color.a],
            intensity: light.intensity,
            range: light.range,
            spot_angle_deg: light.spot_angle,
            inner_spot_angle_deg: light.inner_spot_angle,
            position,
            rotation,
            shadow: crate::world::LightShadowSettings {
                shadow_type: crate::world::ShadowType::from_unity(light.shadows.shadow_type),
                resolution: light.shadows.resolution,
                custom_resolution: light.shadows.custom_resolution,
                strength: light.shadows.strength,
                bias: light.shadows.bias,
                normal_bias: light.shadows.normal_bias,
                near_plane: light.shadows.near_plane,
                radius: light.shadow_radius.unwrap_or(0.0),
                angle: light.shadow_angle.unwrap_or(0.0),
            },
            bake_mode: crate::world::LightBakeMode::from_unity(light.lightmapping),
        });
    }

    // Baked lightmaps: the single LightmapSettings object of the bundle, when there is one.
    // Read before the atmosphere so a bundle with lightmaps but no RenderSettings still gets
    // its baked lighting.
    add_lightmaps(resolver, out, cache);

    // Reflection and light probes, likewise before the atmosphere early-return below: a
    // bundle with probes but no RenderSettings still gets its baked environment.
    add_probes(resolver, out);

    // Atmosphere: the single RenderSettings object of the bundle, when there is one.
    let settings_objects = resolver.of_class(ids::RENDER_SETTINGS);
    let Some(settings_obj) = settings_objects.first() else {
        return;
    };
    let settings = match settings_obj.typed::<RenderSettings>() {
        Ok(settings) => settings,
        Err(e) => {
            eprintln!("unity-render: skipping render settings: {e:#}");
            return;
        }
    };
    let from_file = settings_obj.file_index;
    out.world.fog = crate::world::Fog {
        enabled: settings.fog_enabled,
        mode: crate::world::FogMode::from_unity(settings.fog_mode),
        color: [
            settings.fog_color.r,
            settings.fog_color.g,
            settings.fog_color.b,
            settings.fog_color.a,
        ],
        density: settings.fog_density,
        linear_start: settings.linear_fog_start,
        linear_end: settings.linear_fog_end,
    };
    out.world.ambient = crate::world::Ambient {
        sky_color: [
            settings.ambient_sky_color.r,
            settings.ambient_sky_color.g,
            settings.ambient_sky_color.b,
            settings.ambient_sky_color.a,
        ],
        equator_color: [
            settings.ambient_equator_color.r,
            settings.ambient_equator_color.g,
            settings.ambient_equator_color.b,
            settings.ambient_equator_color.a,
        ],
        ground_color: [
            settings.ambient_ground_color.r,
            settings.ambient_ground_color.g,
            settings.ambient_ground_color.b,
            settings.ambient_ground_color.a,
        ],
        intensity: settings.ambient_intensity,
        mode: crate::world::AmbientMode::from_unity(settings.ambient_mode),
    };
    if !settings.skybox_material.is_null() {
        // The skybox material also joins the scene's material list (reuse
        // the cache so a skybox that also appears on a mesh shares one
        // entry), and is resolved into the background the renderer draws.
        match add_material(resolver, out, cache, &settings.skybox_material, from_file) {
            Ok(index) => out.world.skybox_material = Some(index),
            Err(e) => eprintln!("unity-render: skipping skybox material: {e:#}"),
        }
        add_skybox(resolver, out, cache, &settings.skybox_material, from_file);
    }
}

/// Resolve the skybox material into [`crate::world::WorldLights::skybox`]:
/// the asset layer interprets the property sheet
/// (`Material::skybox`), this side decodes the textures it names. A
/// texture that fails to decode downgrades the sky to the gradient form
/// (the material's own colours) rather than dropping the background.
#[cfg(feature = "world")]
fn add_skybox(
    resolver: &Resolver<'_>,
    out: &mut RenderScene,
    cache: &mut LoadCache,
    ptr: &unity_asset_model::types::PPtr,
    from_file: usize,
) {
    use unity_asset_model::classes::material::SkyboxKind as AssetKind;

    let material = match resolver.typed::<Material>(from_file, *ptr) {
        Ok(material) => material,
        Err(e) => {
            eprintln!("unity-render: skipping skybox: {e:#}");
            return;
        }
    };
    let interpreted = material.skybox();
    // A 2D sky texture, decoded sRGB; `None` when absent/undecodable or
    // this build has no texture decoders.
    let mut texture = |ptr: &Option<unity_asset_model::types::PPtr>| -> Option<usize> {
        let ptr = (*ptr)?;
        match add_texture(resolver, out, cache, &ptr, from_file, true) {
            Ok(index) if index < out.textures.len() => Some(index),
            _ => None,
        }
    };
    let kind = match interpreted.kind {
        AssetKind::Cubemap => interpreted
            .cubemap
            .and_then(|ptr| add_cubemap(resolver, out, from_file, &ptr).ok())
            .map(|cubemap| crate::world::SkyboxKind::Cubemap { cubemap })
            .unwrap_or(crate::world::SkyboxKind::Gradient),
        AssetKind::SixSided => {
            let faces = interpreted.faces.map(|face| texture(&face));
            if faces.iter().any(Option::is_some) {
                crate::world::SkyboxKind::SixSided { faces }
            } else {
                crate::world::SkyboxKind::Gradient
            }
        }
        AssetKind::Panoramic => texture(&interpreted.texture)
            .map(|texture| crate::world::SkyboxKind::Panoramic { texture })
            .unwrap_or(crate::world::SkyboxKind::Gradient),
        AssetKind::Procedural => crate::world::SkyboxKind::Procedural,
        AssetKind::Gradient => crate::world::SkyboxKind::Gradient,
    };
    out.world.skybox = Some(crate::world::Skybox {
        kind,
        tint: interpreted.tint,
        exposure: interpreted.exposure,
        rotation: interpreted.rotation_degrees.to_radians(),
        sky_color: interpreted.sky_color,
        horizon_color: interpreted.horizon_color,
        ground_color: interpreted.ground_color,
        atmosphere_thickness: interpreted.atmosphere_thickness,
        sun_size: interpreted.sun_size,
        sun_size_convergence: interpreted.sun_size_convergence,
    });
}

/// Extract the baked lightmap pages from the bundle's `LightmapSettings` object.
///
/// Page order is preserved exactly as serialized — a renderer's `m_LightmapIndex` is an index
/// into this array — so a page whose colour texture is missing or fails to decode still occupies
/// its slot (with `color_texture: None`) and only its own meshes fall back to ordinary lighting.
///
/// Lightmap textures are decoded through the same RGBA8 path as material textures. That clamps
/// HDR encodings (BC6H, RGBM) to LDR range; the decode multiplier Unity applies per encoding is
/// not modelled yet, so very bright baked areas saturate instead of blooming.
#[cfg(feature = "world")]
fn add_lightmaps(resolver: &Resolver<'_>, out: &mut RenderScene, cache: &mut LoadCache) {
    use unity_asset_model::classes::lightmap_settings::LightmapSettings;

    let settings_objects = resolver.of_class(ids::LIGHTMAP_SETTINGS);
    let Some(settings_obj) = settings_objects.first() else {
        return;
    };
    let settings = match settings_obj.typed::<LightmapSettings>() {
        Ok(settings) => settings,
        Err(e) => {
            eprintln!("unity-render: skipping lightmap settings: {e:#}");
            return;
        }
    };
    let from_file = settings_obj.file_index;
    out.world.lightmap_mode = crate::world::LightmapMode::from_unity(settings.mode());
    // A lightmap colour/direction/shadow-mask texture, decoded linear (lightmaps are data, not
    // sRGB colour). Null or undecodable references become `None`, never an error: one broken
    // page must not sink the scene.
    let mut texture = |ptr: &Option<unity_asset_model::types::PPtr>| -> Option<usize> {
        let ptr = (*ptr)?;
        if ptr.is_null() {
            return None;
        }
        match add_texture(resolver, out, cache, &ptr, from_file, false) {
            // `add_texture` reports the would-be index even in a build without texture
            // decoders; only a real entry in the texture list counts as decoded.
            Ok(index) if index < out.textures.len() => Some(index),
            Ok(_) => None,
            Err(e) => {
                eprintln!("unity-render: skipping lightmap texture: {e:#}");
                None
            }
        }
    };
    let mut pages = Vec::with_capacity(settings.lightmaps.len());
    for page in &settings.lightmaps {
        let color_texture = texture(&page.color);
        let direction_texture = texture(&page.direction);
        let shadow_mask_texture = texture(&page.shadow_mask);
        pages.push(crate::world::Lightmap {
            color_texture,
            direction_texture,
            shadow_mask_texture,
        });
    }
    out.world.lightmaps = pages;
}

/// Extract the reflection probes (with their cubemaps decoded) and the baked light probes.
///
/// A probe whose cubemap is missing, realtime-only or in a format the texture decoders
/// cannot read keeps its box and importance with `cubemap: None`, so selection simply
/// never picks it; one broken probe must not sink the scene. Cubemap faces decode through
/// the same RGBA8 path as material textures (six face slices of the pixel bytes, each
/// face's mip chain contiguous), which clamps HDR encodings (BC6H, RGBM) to LDR range —
/// the decode multiplier Unity applies per encoding is not modelled yet, so very bright
/// captures saturate instead of blooming, as with the lightmaps.
#[cfg(feature = "world")]
fn add_probes(resolver: &Resolver<'_>, out: &mut RenderScene) {
    use unity_asset_model::classes::light_probes::LightProbes;
    use unity_asset_model::classes::reflection_probe::ReflectionProbe;

    // Reflection probes: every enabled probe component, positioned through its GameObject's
    // transform chain like the lights. Probes sharing one cubemap decode it once.
    let mut cubemap_cache: std::collections::HashMap<(usize, i32, i64), Option<usize>> =
        std::collections::HashMap::new();
    for obj in resolver.of_class(ids::REFLECTION_PROBE) {
        let probe = match obj.typed::<ReflectionProbe>() {
            Ok(probe) => probe,
            Err(e) => {
                eprintln!(
                    "unity-render: skipping reflection probe {}: {e:#}",
                    obj.path_id()
                );
                continue;
            }
        };
        if !probe.enabled {
            continue;
        }
        let from_file = obj.file_index;
        let position = world_matrix(resolver, probe.game_object, from_file)
            .map(|m| crate::math::decompose_trs(&m).0)
            .unwrap_or([0.0; 3]);
        let cubemap = probe.cubemap().and_then(|ptr| {
            let key = (from_file, ptr.file_id, ptr.path_id);
            if let Some(&cached) = cubemap_cache.get(&key) {
                return cached;
            }
            let decoded = match add_cubemap(resolver, out, from_file, &ptr) {
                Ok(index) => Some(index),
                Err(e) => {
                    eprintln!("unity-render: skipping reflection cubemap: {e:#}");
                    None
                }
            };
            cubemap_cache.insert(key, decoded);
            decoded
        });
        out.world
            .reflection_probes
            .push(crate::world::ReflectionProbe {
                position,
                box_size: probe.box_size.map(|v| [v.x, v.y, v.z]).unwrap_or([10.0; 3]),
                box_offset: probe
                    .box_offset
                    .map(|v| [v.x, v.y, v.z])
                    .unwrap_or([0.0; 3]),
                importance: probe.effective_importance(),
                intensity: probe.effective_intensity(),
                blend_distance: probe.blend_distance.unwrap_or(0.0),
                box_projection: probe.box_projection.unwrap_or(false),
                cubemap,
            });
    }

    // Light probes: the object LightmapSettings points at, else the first LightProbes
    // object in the bundle (a bundle whose settings object is missing still shades its
    // dynamic objects from the baked probes it carries).
    let mut light_probes: Option<LightProbes> = None;
    if let Some(settings_obj) = resolver.of_class(ids::LIGHTMAP_SETTINGS).first() {
        if let Ok(settings) =
            settings_obj.typed::<unity_asset_model::classes::lightmap_settings::LightmapSettings>()
        {
            if let Some(ptr) = settings.light_probes.filter(|p| !p.is_null()) {
                match resolver.typed::<LightProbes>(settings_obj.file_index, ptr) {
                    Ok(probes) => light_probes = Some(probes),
                    Err(e) => eprintln!("unity-render: skipping light probes: {e:#}"),
                }
            }
        }
    }
    if light_probes.is_none() {
        for obj in resolver.of_class(ids::LIGHT_PROBES) {
            match obj.typed::<LightProbes>() {
                Ok(probes) if probes.is_usable() => {
                    light_probes = Some(probes);
                    break;
                }
                Ok(_) => {}
                Err(e) => eprintln!("unity-render: skipping light probes: {e:#}"),
            }
        }
    }
    if let Some(probes) = light_probes {
        let count = probes
            .probe_positions
            .len()
            .min(probes.baked_coefficients.len());
        out.world.light_probes = crate::world::LightProbes {
            positions: probes.probe_positions[..count]
                .iter()
                .map(|v| [v.x, v.y, v.z])
                .collect(),
            coefficients: probes.baked_coefficients[..count]
                .iter()
                .map(|sh| sh.sh)
                .collect(),
            // Only cells Unity marked valid (or left unmarked) with in-range indices:
            // hull cells would interpolate across the outside of the probe volume.
            tetrahedra: probes
                .tetrahedra()
                .iter()
                .filter(|t| t.valid != Some(false))
                .filter(|t| t.indices.iter().all(|&i| i >= 0 && (i as usize) < count))
                .map(|t| t.indices.map(|i| i as u32))
                .collect(),
        };
    }
}

/// Decode one cubemap's six faces to RGBA8 and add it to the scene, returning its index
/// into [`crate::world::WorldLights::cubemaps`].
#[cfg(all(feature = "world", feature = "textures"))]
fn add_cubemap(
    resolver: &Resolver<'_>,
    out: &mut RenderScene,
    from_file: usize,
    ptr: &unity_asset_model::types::PPtr,
) -> Result<usize> {
    use unity_asset_model::classes::cubemap::Cubemap;

    let cube: &Cubemap = &resolver
        .typed::<Cubemap>(from_file, *ptr)
        .with_context(|| "reading the cubemap")?;
    if !cube.is_usable() || cube.width != cube.height {
        bail!(
            "cubemap {} is {}x{} with {} faces, not a square six-face capture",
            cube.name,
            cube.width,
            cube.height,
            cube.image_count
        );
    }
    let format = Format::from_unity_texture_format(cube.texture_format)
        .ok_or_else(|| anyhow::anyhow!("unknown texture format {}", cube.texture_format))?;
    // Inline or streamed, exactly as a Texture2D: the six faces lie back to back in the
    // pixel bytes, each face's mip chain contiguous, so one face is a sixth of the bytes
    // and decoding it reads its first mip level.
    let pixels: &[u8] = if !cube.image_data.is_empty() {
        &cube.image_data
    } else if let Some(stream) = &cube.stream_data {
        if stream.size == 0 || stream.path.is_empty() {
            &[]
        } else {
            let start = stream.offset as usize;
            let end = start.saturating_add(stream.size as usize);
            resolver
                .resource(&stream.path)
                .and_then(|res| res.get(start..end))
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "streamed cubemap {} ({} bytes at offset {} in {:?}) is not in the bundle",
                        cube.name,
                        stream.size,
                        stream.offset,
                        stream.path
                    )
                })?
        }
    } else {
        &[]
    };
    let face_bytes = pixels.len() / 6;
    if face_bytes == 0 {
        bail!("cubemap {} carries no pixel data", cube.name);
    }
    let mut data = Vec::with_capacity((cube.width as usize) * (cube.height as usize) * 4 * 6);
    for face in 0..6 {
        let raw = pixels
            .get(face * face_bytes..(face + 1) * face_bytes)
            .ok_or_else(|| anyhow::anyhow!("cubemap {} face {face} is truncated", cube.name))?;
        let rgba = decode_texture(format, cube.width as u32, cube.height as u32, raw)
            .with_context(|| format!("decoding cubemap face {face}"))?;
        data.extend_from_slice(&rgba);
    }
    out.world.cubemaps.push(crate::world::CubeTexture {
        size: cube.width as u32,
        data,
        srgb: cube.is_srgb(),
        name: cube.name.clone(),
    });
    Ok(out.world.cubemaps.len() - 1)
}

/// A build without the texture decoders: reflection probes keep their boxes but no cubemap
/// pixels, so selection never picks them and the analytic environment term stays.
#[cfg(all(feature = "world", not(feature = "textures")))]
fn add_cubemap(
    _resolver: &Resolver<'_>,
    _out: &mut RenderScene,
    _from_file: usize,
    _ptr: &unity_asset_model::types::PPtr,
) -> Result<usize> {
    bail!("texture decoders are disabled in this build")
}

/// The renderer objects that belong to a terrain's tree/detail prototype
/// prefabs. Those prefabs are assets the terrain instances from, not scene
/// objects: the main renderer walk skips them (the terrain extraction below
/// reads their geometry as prototype parts instead), so a tree prototype
/// does not also draw once at the prefab's own transform.
#[cfg(feature = "world")]
fn terrain_prototype_renderers(resolver: &Resolver<'_>) -> HashSet<(usize, i64)> {
    use unity_asset_model::classes::terrain::{Terrain, TerrainData};

    let mut renderers = HashSet::new();
    for obj in resolver.of_class(ids::TERRAIN) {
        let Ok(terrain) = obj.typed::<Terrain>() else {
            continue;
        };
        let Some(data_ptr) = terrain.terrain_data.filter(|p| !p.is_null()) else {
            continue;
        };
        let Some(data_obj) = resolver.resolve_opt(obj.file_index, data_ptr) else {
            continue;
        };
        let Ok(data) = data_obj.typed::<TerrainData>() else {
            continue;
        };
        let prefabs = data.tree_prototypes.iter().filter_map(|p| p.prefab).chain(
            data.detail_database
                .detail_prototypes
                .iter()
                .filter_map(|p| p.prototype),
        );
        for prefab in prefabs {
            if prefab.is_null() {
                continue;
            }
            let walk = walk_prefab(resolver, prefab, data_obj.file_index);
            for (file, path_id, _, _) in walk.renderers {
                renderers.insert((file, path_id));
            }
        }
    }
    renderers
}

/// One prefab subtree walk: its renderers with their world matrices, and
/// the renderers an `LODGroup` in the subtree assigns to a level other
/// than the highest (a tree prototype draws its highest level; the other
/// levels are the same tree at lower detail, not extra geometry).
#[cfg(feature = "world")]
struct PrefabWalk {
    /// `(file index, path id, renderer, world matrix)` per renderer found.
    renderers: Vec<(usize, i64, Renderer, Mat4)>,
    /// Renderer `(file, path id)`s excluded as non-highest LOD levels.
    lod_excluded: HashSet<(usize, i64)>,
    /// Renderer `(file, path id)`s in the lowest LOD level, when the
    /// prefab carries an `LODGroup` with more than one level: a tree
    /// prototype's billboard impostor usually lives there.
    lod_lowest: HashSet<(usize, i64)>,
    /// The prefab root's world matrix.
    root_world: Mat4,
}

/// Walk a prefab root `GameObject`'s subtree collecting renderers.
#[cfg(feature = "world")]
fn walk_prefab(
    resolver: &Resolver<'_>,
    root: unity_asset_model::types::PPtr,
    from_file: usize,
) -> PrefabWalk {
    use unity_asset_model::classes::game_object::GameObject;
    use unity_asset_model::classes::lod_group::LodGroup as UnityLodGroup;
    use unity_asset_model::classes::transform::Transform;

    let root_world = world_matrix(resolver, root, from_file).unwrap_or_else(|_| Mat4::identity());
    let mut walk = PrefabWalk {
        renderers: Vec::new(),
        lod_excluded: HashSet::new(),
        lod_lowest: HashSet::new(),
        root_world,
    };
    // Depth-first over GameObjects, bounded so a cyclic hierarchy in a
    // corrupt bundle cannot hang the load.
    let mut stack: Vec<(unity_asset_model::types::PPtr, usize, usize)> = vec![(root, from_file, 0)];
    let mut visited: HashSet<(usize, i64)> = HashSet::new();
    while let Some((go_ptr, go_file, depth)) = stack.pop() {
        if depth > 64 || go_ptr.is_null() {
            continue;
        }
        let Some(go_obj) = resolver.resolve_opt(go_file, go_ptr) else {
            continue;
        };
        if !visited.insert((go_obj.file_index, go_obj.path_id())) {
            continue;
        }
        let Ok(game_object) = go_obj.typed::<GameObject>() else {
            continue;
        };
        for component in &game_object.components {
            if component.is_null() {
                continue;
            }
            let Some(comp_obj) = resolver.resolve_opt(go_obj.file_index, *component) else {
                continue;
            };
            match comp_obj.class_id() {
                ids::TRANSFORM | ids::RECT_TRANSFORM => {
                    if let Ok(transform) = comp_obj.typed::<Transform>() {
                        for child in &transform.children {
                            if let Some(child_obj) =
                                resolver.resolve_opt(comp_obj.file_index, *child)
                            {
                                if let Ok(child_transform) = child_obj.typed::<Transform>() {
                                    stack.push((
                                        child_transform.game_object,
                                        child_obj.file_index,
                                        depth + 1,
                                    ));
                                }
                            }
                        }
                    }
                }
                ids::MESH_RENDERER | ids::SKINNED_MESH_RENDERER => {
                    if let Ok(renderer) = comp_obj.typed::<Renderer>() {
                        let matrix =
                            world_matrix(resolver, renderer.game_object, comp_obj.file_index)
                                .unwrap_or_else(|_| Mat4::identity());
                        walk.renderers.push((
                            comp_obj.file_index,
                            comp_obj.path_id(),
                            renderer,
                            matrix,
                        ));
                    }
                }
                ids::LOD_GROUP => {
                    if let Ok(group) = comp_obj.typed::<UnityLodGroup>() {
                        for (level, lod) in group.lods.iter().enumerate().skip(1) {
                            let lowest = level + 1 == group.lods.len();
                            for renderer_ptr in &lod.renderers {
                                if let Some(target) =
                                    resolver.resolve_opt(comp_obj.file_index, *renderer_ptr)
                                {
                                    let key = (target.file_index, target.path_id());
                                    walk.lod_excluded.insert(key);
                                    if lowest {
                                        walk.lod_lowest.insert(key);
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    walk
}

/// Extract one tree-prototype part from a prefab renderer: its geometry
/// (shared through the load cache) and materials, placed by `transform`
/// inside the prototype. `None` when the renderer has no drawable mesh.
#[cfg(feature = "world")]
fn tree_part(
    resolver: &Resolver<'_>,
    out: &mut RenderScene,
    cache: &mut LoadCache,
    renderer: &Renderer,
    from_file: usize,
    transform: Mat4,
) -> Option<crate::world::TerrainTreePart> {
    let mesh_ptr = match renderer.mesh {
        Some(p) if !p.is_null() => Some(p),
        _ => mesh_filter_mesh(resolver, renderer.game_object, from_file)
            .ok()
            .flatten(),
    }?;
    let material_of = |resolver: &Resolver<'_>,
                       out: &mut RenderScene,
                       cache: &mut LoadCache,
                       sub_idx: usize|
     -> usize {
        let mat_ptr = renderer
            .materials
            .get(sub_idx)
            .or_else(|| renderer.materials.last());
        match mat_ptr {
            Some(p) if !p.is_null() => {
                add_material(resolver, out, cache, p, from_file).unwrap_or(out.materials.len())
            }
            _ => out.materials.len(),
        }
    };
    if let Some(primitive) = builtin_primitive(resolver, from_file, mesh_ptr) {
        let prim = crate::primitives::build(primitive);
        let material = material_of(resolver, out, cache, 0);
        return Some(crate::world::TerrainTreePart {
            vertex_count: prim.vertex_count,
            vertex_data: prim.vertex_data,
            submeshes: vec![RenderSubMesh {
                index_start: 0,
                index_count: prim.indices.len() as u32,
                material,
            }],
            indices: prim.indices,
            transform,
            uv2: Vec::new(),
        });
    }
    let cache_key = (from_file, mesh_ptr.file_id, mesh_ptr.path_id);
    let cached = if let Some(hit) = cache.meshes.get(&cache_key) {
        hit.clone()
    } else {
        let mesh = resolver.typed::<Mesh>(from_file, mesh_ptr).ok()?;
        let vertex_data = mesh.vertex_stream().ok()?;
        let vertex_count = mesh.vertex_data.vertex_count;
        let indices = mesh.indices().ok()?;
        let submesh_counts: Vec<u32> = mesh.sub_meshes.iter().map(|s| s.index_count).collect();
        let uv2 = mesh.uv2_stream().ok().flatten().unwrap_or_default();
        let tmp = RenderMesh {
            vertex_data,
            vertex_count,
            indices,
            uv2: uv2.clone(),
            ..Default::default()
        };
        let entry = CachedMesh {
            geometry_id: tmp.content_geometry_id(),
            vertex_data: tmp.vertex_data,
            vertex_count: tmp.vertex_count,
            indices: tmp.indices,
            submesh_counts,
            uv2,
        };
        cache.meshes.insert(cache_key, entry.clone());
        entry
    };
    if cached.vertex_count == 0 || cached.indices.is_empty() {
        return None;
    }
    let mut submeshes = Vec::new();
    let mut index_start = 0u32;
    for (sub_idx, &count) in cached.submesh_counts.iter().enumerate() {
        if count > 0 {
            submeshes.push(RenderSubMesh {
                index_start,
                index_count: count,
                material: material_of(resolver, out, cache, sub_idx),
            });
        }
        index_start += count;
    }
    if submeshes.is_empty() {
        submeshes.push(RenderSubMesh {
            index_start: 0,
            index_count: cached.indices.len() as u32,
            material: material_of(resolver, out, cache, 0),
        });
    }
    Some(crate::world::TerrainTreePart {
        vertex_data: cached.vertex_data,
        vertex_count: cached.vertex_count,
        indices: cached.indices,
        submeshes,
        transform,
        uv2: cached.uv2,
    })
}

/// Extract every `Terrain` in the bundle: heightmap, splat layers and alpha
/// maps, tree prototypes (prefab geometry) and instances, and the detail
/// prototypes with their painted density layers / explicit instances.
#[cfg(feature = "world")]
fn add_terrains(resolver: &Resolver<'_>, out: &mut RenderScene, cache: &mut LoadCache) {
    use unity_asset_model::classes::terrain::{
        Terrain as UnityTerrain, TerrainData, TerrainLayer as UnityTerrainLayer,
    };

    // A texture reference decoded into the scene, or `None` when it is null,
    // undecodable, or this build has no texture decoders (`add_texture`
    // then reports the would-be index without pushing anything).
    fn texture(
        resolver: &Resolver<'_>,
        out: &mut RenderScene,
        cache: &mut LoadCache,
        ptr: Option<unity_asset_model::types::PPtr>,
        from_file: usize,
        srgb: bool,
    ) -> Option<usize> {
        let ptr = ptr.filter(|p| !p.is_null())?;
        match add_texture(resolver, out, cache, &ptr, from_file, srgb) {
            Ok(index) if index < out.textures.len() => Some(index),
            _ => None,
        }
    }

    for obj in resolver.of_class(ids::TERRAIN) {
        let terrain = match obj.typed::<UnityTerrain>() {
            Ok(t) if t.enabled => t,
            Ok(_) => continue,
            Err(e) => {
                eprintln!("unity-render: skipping terrain {}: {e:#}", obj.path_id());
                continue;
            }
        };
        let Some(data_ptr) = terrain.terrain_data.filter(|p| !p.is_null()) else {
            continue;
        };
        let Some(data_obj) = resolver.resolve_opt(obj.file_index, data_ptr) else {
            continue;
        };
        let data = match data_obj.typed::<TerrainData>() {
            Ok(d) => d,
            Err(e) => {
                eprintln!("unity-render: skipping terrain data: {e:#}");
                continue;
            }
        };
        let data_file = data_obj.file_index;

        // Layers: TerrainLayer assets (2018.3+) or inline splat prototypes.
        let mut layers = Vec::new();
        if !data.splat_database.terrain_layers.is_empty() {
            for layer_ptr in &data.splat_database.terrain_layers {
                let layer = resolver.resolve_opt(data_file, *layer_ptr).and_then(|o| {
                    let file = o.file_index;
                    o.typed::<UnityTerrainLayer>().ok().map(|l| (l, file))
                });
                match layer {
                    Some((layer, layer_file)) => layers.push(crate::world::TerrainLayer {
                        diffuse: texture(
                            resolver,
                            out,
                            cache,
                            layer.diffuse_texture,
                            layer_file,
                            true,
                        ),
                        normal: texture(
                            resolver,
                            out,
                            cache,
                            layer.normal_map_texture,
                            layer_file,
                            false,
                        ),
                        mask: texture(
                            resolver,
                            out,
                            cache,
                            layer.mask_map_texture,
                            layer_file,
                            false,
                        ),
                        tile_size: [layer.tile_size.x, layer.tile_size.y],
                        tile_offset: [layer.tile_offset.x, layer.tile_offset.y],
                        specular: layer
                            .specular
                            .map(|c| [c.r, c.g, c.b, c.a])
                            .unwrap_or([0.04, 0.04, 0.04, 1.0]),
                        smoothness: layer.smoothness,
                        metallic: layer.metallic,
                        normal_scale: layer.normal_scale.unwrap_or(1.0),
                    }),
                    // A missing layer still occupies its alpha channel.
                    None => layers.push(crate::world::TerrainLayer::default()),
                }
            }
        } else {
            for splat in &data.splat_database.splats {
                layers.push(crate::world::TerrainLayer {
                    diffuse: texture(resolver, out, cache, splat.texture, data_file, true),
                    normal: texture(resolver, out, cache, splat.normal_map, data_file, false),
                    mask: None,
                    tile_size: [splat.tile_size.x, splat.tile_size.y],
                    tile_offset: [splat.tile_offset.x, splat.tile_offset.y],
                    specular: splat
                        .specular
                        .map(|c| [c.r, c.g, c.b, c.a])
                        .unwrap_or([0.04, 0.04, 0.04, 1.0]),
                    smoothness: splat.smoothness,
                    metallic: splat.metallic,
                    normal_scale: 1.0,
                });
            }
        }
        // Alpha maps keep their slot even when one fails to decode (the
        // renderer binds its flat fallback for a missing index), so layer
        // channels never shift.
        let alpha_maps: Vec<usize> = data
            .splat_database
            .alpha_textures
            .iter()
            .map(|ptr| {
                texture(resolver, out, cache, Some(*ptr), data_file, false).unwrap_or(usize::MAX)
            })
            .collect();

        // Tree prototypes: the prefab's highest-LOD renderers as parts,
        // plus the authored billboard impostor when the prefab carries
        // one: a billboard-specific material slot anywhere in the
        // prefab, else the main texture of a lowest-LOD renderer (the
        // level Unity itself swaps to a billboard card). Without either,
        // the renderer bakes a billboard from the parts at upload.
        let mut tree_prototypes = Vec::new();
        for prototype in &data.tree_prototypes {
            let mut parts = Vec::new();
            let mut billboard_texture = None;
            let mut billboard_color = [1.0; 4];
            let mut billboard_cutoff = 0.5;
            if let Some(prefab) = prototype.prefab.filter(|p| !p.is_null()) {
                let walk = walk_prefab(resolver, prefab, data_file);
                let root_inverse = walk.root_world.inverse();
                for (file, path_id, renderer, matrix) in &walk.renderers {
                    if !renderer.enabled || walk.lod_excluded.contains(&(*file, *path_id)) {
                        continue;
                    }
                    let transform = root_inverse.mul(matrix);
                    if let Some(part) = tree_part(resolver, out, cache, renderer, *file, transform)
                    {
                        parts.push(part);
                    }
                }
                // Billboard discovery over every renderer material in
                // the prefab, lowest-LOD ones included.
                use unity_asset_model::classes::material::TexSlot;
                let mut lowest_fallback = None;
                for (file, path_id, renderer, _) in &walk.renderers {
                    for material_ptr in &renderer.materials {
                        if material_ptr.is_null() {
                            continue;
                        }
                        let Ok(material) = resolver.typed::<Material>(*file, *material_ptr) else {
                            continue;
                        };
                        if billboard_texture.is_none() {
                            if let Some(ptr) = material.billboard_texture() {
                                if let Some(index) =
                                    texture(resolver, out, cache, Some(ptr), *file, true)
                                {
                                    billboard_texture = Some(index);
                                    billboard_color = material.base_color();
                                    billboard_cutoff = material.cutoff().clamp(0.01, 0.99);
                                }
                            }
                        }
                        if lowest_fallback.is_none() && walk.lod_lowest.contains(&(*file, *path_id))
                        {
                            if let Some(ptr) = material.texture_slot(TexSlot::Main) {
                                if let Some(index) =
                                    texture(resolver, out, cache, Some(ptr), *file, true)
                                {
                                    lowest_fallback = Some((
                                        index,
                                        material.base_color(),
                                        material.cutoff().clamp(0.01, 0.99),
                                    ));
                                }
                            }
                        }
                    }
                }
                if billboard_texture.is_none() {
                    if let Some((index, color, cutoff)) = lowest_fallback {
                        billboard_texture = Some(index);
                        billboard_color = color;
                        billboard_cutoff = cutoff;
                    }
                }
            }
            tree_prototypes.push(crate::world::TerrainTreePrototype {
                parts,
                bend_factor: prototype.bend_factor,
                billboard_texture,
                billboard_color,
                billboard_cutoff,
            });
        }
        let trees = data
            .tree_instances
            .iter()
            .filter(|t| t.prototype_index >= 0)
            .map(|t| crate::world::TerrainTreeInstance {
                position: [t.position.x, t.position.y, t.position.z],
                rotation: t.rotation,
                width_scale: t.width_scale,
                height_scale: t.height_scale,
                color: t.color.to_rgba_f32(),
                prototype: t.prototype_index as usize,
            })
            .collect();

        // Detail prototypes, with the prefab parts of mesh details read
        // the same way tree prototype parts are.
        let mut detail_prototypes = Vec::new();
        for d in &data.detail_database.detail_prototypes {
            let mut parts = Vec::new();
            if let Some(prefab) = d.prototype.filter(|p| !p.is_null()) {
                let walk = walk_prefab(resolver, prefab, data_file);
                let root_inverse = walk.root_world.inverse();
                for (file, path_id, renderer, matrix) in &walk.renderers {
                    if !renderer.enabled || walk.lod_excluded.contains(&(*file, *path_id)) {
                        continue;
                    }
                    let transform = root_inverse.mul(matrix);
                    if let Some(part) = tree_part(resolver, out, cache, renderer, *file, transform)
                    {
                        parts.push(part);
                    }
                }
            }
            detail_prototypes.push(crate::world::TerrainDetailPrototype {
                texture: texture(resolver, out, cache, d.prototype_texture, data_file, true),
                use_prototype_mesh: d.use_prototype_mesh,
                min_width: d.min_width,
                max_width: d.max_width,
                min_height: d.min_height,
                max_height: d.max_height,
                healthy_color: d
                    .healthy_color
                    .map(|c| [c.r, c.g, c.b, c.a])
                    .unwrap_or([1.0; 4]),
                dry_color: d
                    .dry_color
                    .map(|c| [c.r, c.g, c.b, c.a])
                    .unwrap_or([1.0; 4]),
                render_mode: d.render_mode,
                parts,
                noise_spread: d.noise_spread,
                density: d.density.unwrap_or(1.0),
            });
        }

        // The painted detail data: per-patch density grids assembled into
        // one whole-terrain grid per prototype, and/or explicit instances
        // converted to terrain-normalised coordinates. The patch grid is
        // `patch_count` per side (inferred from the patch list when the
        // field is absent); patches are row-major over it.
        let detail_db = &data.detail_database;
        let patch_resolution = detail_db.patch_resolution.unwrap_or(0).max(0) as u32;
        let patch_count = match detail_db.patch_count {
            Some(count) if count > 0 => count as u32,
            _ => (detail_db.patches.len() as f32).sqrt().ceil() as u32,
        };
        let layer_count = detail_prototypes.len();
        let grid_resolution = patch_count * patch_resolution;
        let mut detail_layers: Vec<crate::world::TerrainDetailLayer> = (0..layer_count)
            .map(|prototype| crate::world::TerrainDetailLayer {
                prototype,
                resolution: grid_resolution,
                densities: vec![0; (grid_resolution as usize) * (grid_resolution as usize)],
            })
            .collect();
        let mut detail_instances = Vec::new();
        for (patch_index, patch) in detail_db.patches.iter().enumerate() {
            let patch_x = (patch_index as u32).checked_rem(patch_count).unwrap_or(0);
            let patch_z = (patch_index as u32).checked_div(patch_count).unwrap_or(0);
            match patch.data(patch_resolution as usize, layer_count) {
                unity_asset_model::classes::terrain::DetailPatchData::Density(grids) => {
                    for (layer, grid) in grids.iter().enumerate() {
                        let Some(target) = detail_layers.get_mut(layer) else {
                            continue;
                        };
                        let res = patch_resolution as usize;
                        for z in 0..res {
                            for x in 0..res {
                                let gx = patch_x as usize * res + x;
                                let gz = patch_z as usize * res + z;
                                if gx < grid_resolution as usize && gz < grid_resolution as usize {
                                    target.densities[gz * grid_resolution as usize + gx] =
                                        grid[z * res + x];
                                }
                            }
                        }
                    }
                }
                unity_asset_model::classes::terrain::DetailPatchData::Instances(instances) => {
                    for instance in instances {
                        // Patch-normalised positions (0..=1) place inside
                        // their patch; anything outside is already
                        // terrain-normalised.
                        let axis = |value: f32, patch: u32| -> f32 {
                            if (0.0..=1.0).contains(&value) && patch_count > 0 {
                                (patch as f32 + value) / patch_count as f32
                            } else {
                                value.clamp(0.0, 1.0)
                            }
                        };
                        detail_instances.push(crate::world::TerrainDetailInstance {
                            position: [
                                axis(instance.position.x, patch_x),
                                instance.position.y,
                                axis(instance.position.z, patch_z),
                            ],
                            scale: instance.scale,
                            color: instance.color.to_rgba_f32(),
                            prototype: instance.layer,
                        });
                    }
                }
                unity_asset_model::classes::terrain::DetailPatchData::Empty => {}
            }
        }
        // Layers that painted nothing carry no grass; drop them so the
        // evaluator never walks an empty grid.
        detail_layers.retain(|layer| layer.is_usable());

        let material = terrain
            .material_template
            .filter(|p| !p.is_null())
            .and_then(|p| add_material(resolver, out, cache, &p, obj.file_index).ok())
            .filter(|&index| index < out.materials.len());

        out.world.terrains.push(crate::world::Terrain {
            transform: world_matrix(resolver, terrain.game_object, obj.file_index)
                .unwrap_or_else(|_| Mat4::identity()),
            heightmap: crate::world::TerrainHeightmap {
                resolution: data.heightmap.effective_resolution(),
                scale: [
                    data.heightmap.scale.x,
                    data.heightmap.scale.y,
                    data.heightmap.scale.z,
                ],
                heights: data.heightmap.heights.to_normalized(),
            },
            layers,
            alpha_maps,
            alphamap_resolution: data.splat_database.alphamap_resolution.max(0) as u32,
            tree_prototypes,
            trees,
            detail_prototypes,
            detail_layers,
            detail_instances,
            detail_patch_resolution: patch_resolution,
            detail_patch_count: patch_count,
            detail_density: terrain.detail_object_density.unwrap_or(1.0),
            draw_heightmap: terrain.draw_heightmap,
            draw_trees: terrain.draw_trees_and_foliage,
            casts_shadow: terrain.casts_shadow(),
            tree_distance: terrain.tree_distance.unwrap_or(0.0),
            tree_billboard_distance: terrain.tree_billboard_distance.unwrap_or(0.0),
            tree_cross_fade_length: terrain.tree_cross_fade_length.unwrap_or(0.0),
            detail_distance: terrain.detail_object_distance.unwrap_or(0.0),
            basemap_distance: terrain.splat_map_distance.unwrap_or(0.0),
            lightmap: terrain
                .lightmap_index()
                .map(|index| crate::model::LightmapAssignment {
                    index,
                    scale_offset: terrain
                        .lightmap_scale_offset
                        .map(|st| [st.x, st.y, st.z, st.w])
                        .unwrap_or([1.0, 1.0, 0.0, 0.0]),
                }),
            material,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Sanatia baseline avatar, used to verify the bundle loader end to end.
    const SANATIA: &str =
        "/Volumes/D/work/meshprotect-captures/baseline-sanatia-20261201-2305/Sanatia-baseline.vrca";

    #[test]
    fn loads_the_sanatia_baseline() {
        let path = Path::new(SANATIA);
        if !path.exists() {
            eprintln!("fixture {SANATIA} not present, skipping");
            return;
        }
        let scene = load_any(path).expect("loading the Sanatia baseline");
        eprintln!(
            "meshes={} materials={} textures={} name={}",
            scene.meshes.len(),
            scene.materials.len(),
            scene.textures.len(),
            scene.name
        );
        for (i, m) in scene.meshes.iter().enumerate() {
            eprintln!(
                "  mesh {i}: verts={} indices={} submeshes={} bones={} clips={}",
                m.vertex_count,
                m.indices.len(),
                m.submeshes.len(),
                m.bones.len(),
                m.animations.len()
            );
        }
        assert!(!scene.meshes.is_empty(), "the scene should have meshes");

        // The Animator's initial state is composed into the first
        // animation of every mesh (playback reads it), with the
        // Base pose's muscle and root tracks, and every skin is
        // normalized to four influences per vertex (the face and
        // wing meshes store two, which used to tear them apart).
        for mesh in &scene.meshes {
            if let Some(skin) = &mesh.skin {
                assert_eq!(skin.indices.len(), mesh.vertex_count as usize * 4);
                assert_eq!(skin.weights.len(), mesh.vertex_count as usize * 4);
            }
            if !mesh.bones.is_empty() {
                let first = mesh.animations.first().expect("composed animation");
                assert_eq!(first.name, "(animator initial state)");
            }
        }
        let posed = scene
            .meshes
            .iter()
            .filter_map(|mesh| mesh.animations.first())
            .any(|clip| clip.muscle_tracks.len() >= 10 && clip.root_track.is_some());
        assert!(posed, "the composed initial state carries a Base pose");

        // The wing clip's generic Transform bindings decode into bone
        // tracks on the mesh that skins the wing bones, and its rotation
        // curves actually move over the clip.
        let wing = scene
            .meshes
            .iter()
            .flat_map(|mesh| mesh.animations.iter().map(move |clip| (mesh, clip)))
            .filter(|(_, clip)| clip.name == "Anim_Sanatia_Wing")
            .max_by_key(|(_, clip)| clip.tracks.len())
            .expect("the wing clip is attached to a mesh");
        let (mesh, clip) = wing;
        // Only the wing bones the mesh actually skins get tracks: the
        // clip also drives intermediate wing transforms that are not in
        // this mesh's bone list.
        assert!(
            clip.tracks.len() >= 4,
            "wing bone tracks: {}",
            clip.tracks.len()
        );
        for track in &clip.tracks {
            let bone = &mesh.bones[track.bone as usize];
            assert!(bone.path.contains("Wing"), "track bone path {}", bone.path);
            assert!(!track.is_empty());
        }
        let moves = clip.tracks.iter().any(|track| {
            track.rotation.iter().any(|curve| {
                curve.len() > 1
                    && curve
                        .iter()
                        .any(|key| (key.coeff[3] - curve[0].coeff[3]).abs() > 0.01)
            })
        });
        assert!(moves, "a wing rotation curve changes over the clip");

        // Humanoid clips decode against the avatar: the T-pose proxy
        // clip's muscle bindings group onto the human bones the mesh
        // skins, with a root-motion track on the hips.
        let tpose = scene
            .meshes
            .iter()
            .flat_map(|mesh| mesh.animations.iter().map(move |clip| (mesh, clip)))
            .filter(|(_, clip)| clip.name == "proxy_tpose")
            .max_by_key(|(_, clip)| clip.muscle_tracks.len())
            .expect("the tpose clip is attached to a mesh");
        let (mesh, clip) = tpose;
        assert!(
            clip.muscle_tracks.len() >= 40,
            "tpose muscle tracks: {}",
            clip.muscle_tracks.len()
        );
        for track in &clip.muscle_tracks {
            assert!(!track.is_empty());
            assert!((track.bone as usize) < mesh.bones.len());
        }
        let root = clip.root_track.as_ref().expect("tpose root track");
        assert!(
            mesh.bones[root.bone as usize].path.ends_with("Hips"),
            "root bone path {}",
            mesh.bones[root.bone as usize].path
        );
        assert!(root.scale > 0.0);

        // A hand-pose clip drives only finger muscles, and they land on
        // the finger bones.
        let thumbs_up = scene
            .meshes
            .iter()
            .flat_map(|mesh| mesh.animations.iter().map(move |clip| (mesh, clip)))
            .filter(|(_, clip)| clip.name == "Set5_Hands_ThumbsUp")
            .max_by_key(|(_, clip)| clip.muscle_tracks.len())
            .expect("the thumbs-up clip is attached to a mesh");
        let (mesh, clip) = thumbs_up;
        assert!(
            clip.muscle_tracks.len() >= 20,
            "thumbs-up muscle tracks: {}",
            clip.muscle_tracks.len()
        );
        assert!(clip.muscle_tracks.iter().all(|track| {
            let path = &mesh.bones[track.bone as usize].path;
            path.contains("proximal") || path.contains("intermediate") || path.contains("distal")
        }));

        // Some humanoid clip in the bundle actually animates: a muscle
        // curve whose value changes over the clip's length, so sampling
        // it at two times gives two poses.
        let animated = scene
            .meshes
            .iter()
            .flat_map(|mesh| mesh.animations.iter())
            .find(|clip| {
                clip.length > 0.1
                    && clip.muscle_tracks.iter().any(|track| {
                        track.curves.iter().any(|curve| {
                            curve.len() > 1
                                && curve
                                    .iter()
                                    .any(|key| (key.coeff[3] - curve[0].coeff[3]).abs() > 0.1)
                        })
                    })
            })
            .expect("a humanoid clip with a moving muscle curve");
        eprintln!(
            "animated humanoid clip {:?} length {} muscle tracks {}",
            animated.name,
            animated.length,
            animated.muscle_tracks.len()
        );
    }

    #[test]
    fn normalize_skin_pads_two_influences_to_four() {
        // Two influences per vertex, as a face mesh stores them.
        let skin = normalize_skin(vec![1, 2, 3, 4], vec![0.75, 0.25, 1.0, 0.0], 2);
        assert_eq!(skin.indices, vec![1, 2, 0, 0, 3, 4, 0, 0]);
        assert_eq!(skin.weights, vec![0.75, 0.25, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]);
        // Four influences pass through unchanged.
        let skin = normalize_skin(vec![5, 6, 7, 8], vec![0.4, 0.3, 0.2, 0.1], 1);
        assert_eq!(skin.indices, vec![5, 6, 7, 8]);
        // More than four keep the strongest four, renormalized.
        let skin = normalize_skin(
            vec![1, 2, 3, 4, 5, 6],
            vec![0.1, 0.2, 0.3, 0.4, 0.5, 0.5],
            1,
        );
        assert_eq!(skin.indices.len(), 4);
        let sum: f32 = skin.weights.iter().sum();
        assert!((sum - 1.0).abs() < 1e-6, "weights sum {sum}");
    }
}
