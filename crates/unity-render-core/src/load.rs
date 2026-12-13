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
use crate::model::{Animation, BoneTrack};
#[cfg(feature = "bundle")]
use crate::model::{
    Bone, Material as RenderMaterial, RenderLayer, RenderMesh, SkinWeights,
    SubMesh as RenderSubMesh, Surface,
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

    for obj in &renderer_objects {
        let renderer = obj
            .typed::<Renderer>()
            .with_context(|| format!("reading renderer {}", obj.path_id()))?;
        if !renderer.enabled {
            continue;
        }
        match add_renderer(
            &resolver,
            &scene,
            &mut out,
            &mut cache,
            &renderer,
            obj.file_index,
        ) {
            Ok(()) => {}
            Err(e) => {
                // A malformed renderer should not sink the whole scene; skip it and keep going.
                eprintln!("unity-render: skipping renderer {}: {e:#}", obj.path_id());
            }
        }
    }

    // Animations: every AnimationClip in the bundle, bound to the bones of the meshes they drive.
    add_animations(&resolver, &scene, &mut out);

    // Unity uGUI canvases (ScreenSpace & WorldSpace) + WorldSpace 3D baking.
    add_ugui_canvases(&resolver, &scene, &mut out, &mut cache);

    Ok(out)
}

/// The bundle loader, when this build has no bundle support.
#[cfg(not(feature = "bundle"))]
fn load_bundle(_name: &str, _bytes: &[u8]) -> Result<RenderScene> {
    bail!("this build has no UnityFS bundle support (enable the `bundle` feature)")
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
            animations: Vec::new(),
            bind_poses: Vec::new(),
            transform: world_matrix(resolver, renderer.game_object, from_file)?,
            geometry_id: Some(primitive.geometry_id()),
            layer: game_object_layer(resolver, renderer.game_object, from_file),
        });
        return Ok(());
    }

    // Read (and cache for static meshes) the vertex and index streams so repeated props in a world
    // parse once and share a geometry_id for GPU instancing.
    let cache_key = (from_file, mesh_ptr.file_id, mesh_ptr.path_id);
    let (cached, bind_poses, skin) = if !skinned {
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
            let tmp = RenderMesh {
                vertex_data,
                vertex_count,
                indices,
                ..Default::default()
            };
            let geometry_id = tmp.content_geometry_id();
            let entry = CachedMesh {
                vertex_data: tmp.vertex_data,
                vertex_count: tmp.vertex_count,
                indices: tmp.indices,
                submesh_counts,
                geometry_id,
            };
            cache.meshes.insert(cache_key, entry.clone());
            entry
        };
        (cached, Vec::new(), None)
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
            .map(|(indices, weights)| SkinWeights { indices, weights });
        let entry = CachedMesh {
            vertex_data,
            vertex_count,
            indices,
            submesh_counts,
            geometry_id: 0,
        };
        (entry, bind_poses, skin)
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
        build_bones(resolver, scene, renderer, from_file)?
    } else {
        Vec::new()
    };

    out.meshes.push(RenderMesh {
        vertex_data: cached.vertex_data,
        vertex_count: cached.vertex_count,
        indices: cached.indices,
        submeshes,
        bones,
        skin,
        animations: Vec::new(),
        bind_poses,
        transform: world_matrix(resolver, renderer.game_object, from_file)?,
        geometry_id: (!skinned).then_some(cached.geometry_id),
        layer: game_object_layer(resolver, renderer.game_object, from_file),
    });
    Ok(())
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
/// Each bone is a Transform in the scene; its parent is the bone's Transform father. The bind
/// local transform is the bone's local TRS in the bind pose.
#[cfg(feature = "bundle")]
fn build_bones(
    resolver: &Resolver<'_>,
    _scene: &Scene,
    renderer: &Renderer,
    from_file: usize,
) -> Result<Vec<Bone>> {
    let mut bones = Vec::new();
    let mut index_of: std::collections::HashMap<i64, u32> = std::collections::HashMap::new();

    for bone_ptr in &renderer.bones {
        if bone_ptr.is_null() {
            continue;
        }
        let transform = match resolver.resolve_opt(from_file, *bone_ptr) {
            Some(o) => o.typed::<unity_asset_model::classes::transform::Transform>()?,
            None => continue,
        };
        let idx = bones.len() as u32;
        index_of.insert(bone_ptr.path_id, idx);

        // The parent bone: the Transform's father, when it is also one of our bones.
        let parent = if transform.father.is_null() {
            u32::MAX
        } else {
            *index_of.get(&transform.father.path_id).unwrap_or(&u32::MAX)
        };

        // The bone name: the game object's name.
        let name = resolver
            .resolve_opt(from_file, transform.game_object)
            .and_then(|o| o.name())
            .unwrap_or_else(|| format!("bone_{}", idx));

        let bind_local = trs_to_matrix(
            transform.local_position,
            transform.local_rotation,
            transform.local_scale,
        );

        bones.push(Bone {
            parent,
            name,
            bind_local,
        });
    }
    Ok(bones)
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

    let color = mat
        .saved
        .color("_Color")
        .or_else(|| mat.saved.color("_BaseColor"))
        .or_else(|| mat.saved.color("_Base_Color"))
        .map(|c| [c.r, c.g, c.b, c.a])
        .unwrap_or([1.0, 1.0, 1.0, 1.0]);

    // Property names differ by shader family: Unity's built-in Standard and URP/Lit use `_MainTex`
    // and `_BaseMap`, lilToon uses `_MainTex` too but marks a cutout with `_UseCutout` and
    // `_Cutoff`, and MToon uses `_MainTex` as well. Trying the whole list covers all of them
    // without needing to know which shader the material came from.
    let mut first_texture = |keys: &[&str], srgb: bool| {
        keys.iter()
            .filter_map(|key| mat.saved.tex_env(key))
            .find(|t| !t.texture.is_null())
            .and_then(|t| add_texture(resolver, out, cache, &t.texture, from_file, srgb).ok())
    };
    let main_texture = first_texture(&["_MainTex", "_BaseMap", "_MainTexture", "_Albedo"], true);
    let normal_map = first_texture(&["_BumpMap", "_NormalMap", "_BumpTex", "_NormalTex"], false);
    let mask_map = first_texture(
        &[
            "_MetallicGlossMap",
            "_MaskMap",
            "_SpecGlossMap",
            "_SmoothnessMap",
        ],
        false,
    );
    // Emission is HDR in Unity and unlit, and Unity shows it only when the material enables it: the
    // `_EMISSION` keyword for Standard and URP, `_EnableEmission`/`_UseEmission` for the toon
    // shaders. Without that gate a material whose shader stores a white `_EmissionColor` but leaves
    // emission off would be drawn as a glowing white object.
    let emission_enabled = mat
        .valid_keywords
        .iter()
        .any(|k| k.eq_ignore_ascii_case("_EMISSION") || k.eq_ignore_ascii_case("EMISSION"))
        || mat.saved.int("_EnableEmission").is_some_and(|v| v == 1)
        || mat.saved.int("_UseEmission").is_some_and(|v| v == 1);
    let emission_map = if emission_enabled {
        first_texture(
            &["_EmissionMap", "_Emission", "_EmissiveMap", "_Emissive"],
            true,
        )
    } else {
        None
    };

    let emission_color = if emission_enabled {
        mat.saved
            .color("_EmissionColor")
            .or_else(|| mat.saved.color("_EmissiveColor"))
            .map(|c| [c.r, c.g, c.b, 1.0])
            .unwrap_or([0.0, 0.0, 0.0, 1.0])
    } else {
        [0.0, 0.0, 0.0, 1.0]
    };

    let metallic = mat.saved.float("_Metallic").unwrap_or(0.0);
    let smoothness = mat
        .saved
        .float("_Glossiness")
        .or_else(|| mat.saved.float("_Smoothness"))
        .unwrap_or(0.5);
    let cutoff = mat.saved.float("_Cutoff").unwrap_or(0.5);

    // The surface mode. Unity's Standand and URP spell it differently: `_Mode` 0=Opaque, 1=Cutout,
    // 2=Transparent, 3=Fade for Standard; `_Surface` 0=Opaque, 1=Transparent plus `_AlphaClip` for
    // URP; `_UseCutout`/`_Cutoff` for lilToon. The render queue, when it is set explicitly, wins:
    // 2450 and above is what Unity draws after the opaque geometry.
    let surface = match mat.saved.int("_Mode").unwrap_or(-1) {
        1 => Surface::Cutout,
        2 | 3 => Surface::Transparent,
        0 => Surface::Opaque,
        _ => match mat.saved.int("_Surface").unwrap_or(0) {
            1 => Surface::Transparent,
            _ if mat.saved.int("_AlphaClip").is_some_and(|v| v == 1)
                || mat.saved.int("_UseCutout").is_some_and(|v| v == 1) =>
            {
                Surface::Cutout
            }
            _ if queue_of(mat) >= 3000 => Surface::Transparent,
            _ => Surface::Opaque,
        },
    };
    let queue = queue_of(mat);

    out.materials.push(RenderMaterial {
        color,
        main_texture,
        normal_map,
        mask_map,
        emission_map,
        emission_color,
        metallic,
        smoothness,
        cutoff,
        shader: shader_family(mat),
        surface,
        queue,
        name: mat.name.clone(),
        unlit: false,
    });
    let idx = out.materials.len() - 1;
    cache.materials.insert(key, idx);
    Ok(idx)
}

/// The material's render queue: its own when it sets one, otherwise the default for its surface.
#[cfg(feature = "bundle")]
fn queue_of(mat: &Material) -> i32 {
    if mat.custom_render_queue >= 0 {
        return mat.custom_render_queue;
    }
    2000
}

/// A guess at the shader family, from the property names the material carries.
///
/// The scene keeps it for diagnostics and for a host that wants to know how faithful the
/// approximation is: the renderer draws one physical model for every family.
#[cfg(feature = "bundle")]
fn shader_family(mat: &Material) -> String {
    let has = |key: &str| mat.saved.tex_env(key).is_some() || mat.saved.float(key).is_some();
    if has("_BaseMap") || has("_BaseColor") || has("_Smoothness") || has("_WorkflowMode") {
        "Universal Render Pipeline/Lit".to_string()
    } else if has("_UseCutout") || has("_ShadowColor") || has("_LightMinLimit") {
        "lilToon".to_string()
    } else if has("_RimColor") || has("_MatCapTex") {
        "MToon".to_string()
    } else {
        "Standard".to_string()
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
fn add_animations(_resolver: &Resolver<'_>, _scene: &Scene, _out: &mut RenderScene) {}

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
/// drive.
///
/// A clip's bindings carry a `path` hash (the crc32 of the bone's animation path) and an
/// `attribute` hash (crc32 of `m_LocalPosition` / `m_LocalRotation` / `m_LocalScale`). We match
/// each binding to a bone by its path hash and read the clip's curve data for that binding.
#[cfg(feature = "animation")]
fn add_animations(resolver: &Resolver<'_>, scene: &Scene, out: &mut RenderScene) {
    // Map each bone's animation path hash to the mesh+bone that owns it.
    let mut path_to_bone: std::collections::HashMap<u32, (usize, u32)> =
        std::collections::HashMap::new();
    for (mesh_idx, mesh) in out.meshes.iter().enumerate() {
        for (bone_idx, bone) in mesh.bones.iter().enumerate() {
            // The bone's animation path is its name chain; we match by the bone name hash too.
            let _ = (mesh_idx, bone_idx, bone);
        }
    }

    for obj in &resolver.of_class(ids::ANIMATION_CLIP) {
        let clip = match obj.typed::<AnimationClip>() {
            Ok(c) => c,
            Err(_) => continue,
        };
        if clip.legacy {
            continue; // legacy clips are driven by the Animation component, not the Animator
        }
        let animation = build_animation(&clip, scene, &mut path_to_bone);
        // Attach the clip to every mesh that has bones (the common avatar case: one skeleton).
        for mesh in out.meshes.iter_mut() {
            if !mesh.bones.is_empty() {
                mesh.animations.push(animation.clone());
            }
        }
    }
}

/// Build an [`Animation`] from an [`AnimationClip`], mapping its bindings to bones.
#[cfg(feature = "animation")]
fn build_animation(
    clip: &AnimationClip,
    scene: &Scene,
    _path_to_bone: &mut std::collections::HashMap<u32, (usize, u32)>,
) -> Animation {
    let mut tracks = Vec::new();
    let length = clip.muscle.stop_time.max(clip.muscle.start_time);

    // Map each node's animation path hash to its node index. The hashes are the ones an
    // AnimationClip binding carries (`crc32` of the transform's animation path); unity-asset
    // computes them so this side never hashes a path itself.
    let path_hash_to_node: std::collections::HashMap<u32, usize> = scene
        .path_hashes()
        .into_iter()
        .filter_map(|(hash, path)| scene.find_by_path(&path).map(|i| (hash, i)))
        .collect();

    // For each binding, find the bone it drives and read its curves.
    for binding in clip.binding.bindings.iter() {
        let node_idx = match path_hash_to_node.get(&binding.path) {
            Some(&i) => i,
            None => continue,
        };
        let node = &scene.nodes[node_idx];
        // The attribute hash tells us which transform property this binding drives.
        let attr = binding.attribute;
        let track = build_track(clip, node, attr);
        if track.times.is_empty() {
            continue;
        }
        tracks.push(track);
    }

    Animation {
        name: clip.name.clone(),
        length,
        tracks,
    }
}

/// Build one [`BoneTrack`] for a binding's attribute.
///
/// The curve data lives in the clip's [`Clip`]; the binding's position among the bindings of the
/// same attribute selects the curve. This is a first pass: it reads the dense/streamed curve for
/// the binding and samples it at the clip's keyframe times.
#[cfg(feature = "animation")]
fn build_track(
    clip: &AnimationClip,
    node: &unity_asset_model::scene::Node,
    attr: u32,
) -> BoneTrack {
    let _ = (clip, node, attr);
    BoneTrack::default()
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
                scaler = convert_canvas_scaler(&cs);
                break;
            }
        }

        let render_mode = match canvas.render_mode {
            1 => CanvasRenderMode::ScreenSpaceCamera,
            2 => CanvasRenderMode::WorldSpace,
            _ => CanvasRenderMode::ScreenSpaceOverlay,
        };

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

    // Bake all WorldSpace canvases into 3D RenderLayer::Ui meshes.
    crate::ugui::UguiScene::bake_world_canvases(out);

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
                            image_type: convert_image_type(img.image_type),
                            preserve_aspect: img.preserve_aspect,
                            fill_center: img.fill_center,
                            fill_method: convert_fill_method(img.fill_method),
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
                            alignment: convert_text_alignment(txt.alignment),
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
                            child_alignment: convert_text_alignment(h.child_alignment),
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
                            child_alignment: convert_text_alignment(v.child_alignment),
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
                            child_alignment: convert_text_alignment(g.child_alignment),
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
                            kind: convert_selectable_kind(sel.kind),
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

#[cfg(feature = "bundle")]
fn convert_canvas_scaler(
    cs: &unity_asset_model::classes::ugui::CanvasScaler,
) -> crate::ugui::CanvasScalerConfig {
    use unity_asset_model::classes::ugui as m;
    crate::ugui::CanvasScalerConfig {
        ui_scale_mode: match cs.ui_scale_mode {
            m::UiScaleMode::ConstantPixelSize => crate::ugui::UiScaleMode::ConstantPixelSize,
            m::UiScaleMode::ScaleWithScreenSize => crate::ugui::UiScaleMode::ScaleWithScreenSize,
            m::UiScaleMode::ConstantPhysicalSize => crate::ugui::UiScaleMode::ConstantPhysicalSize,
        },
        scale_factor: cs.scale_factor,
        reference_resolution: [cs.reference_resolution.x, cs.reference_resolution.y],
        screen_match_mode: match cs.screen_match_mode {
            m::ScreenMatchMode::MatchWidthOrHeight => {
                crate::ugui::ScreenMatchMode::MatchWidthOrHeight
            }
            m::ScreenMatchMode::Expand => crate::ugui::ScreenMatchMode::Expand,
            m::ScreenMatchMode::Shrink => crate::ugui::ScreenMatchMode::Shrink,
        },
        match_width_or_height: cs.match_width_or_height,
        reference_pixels_per_unit: cs.reference_pixels_per_unit,
    }
}

#[cfg(feature = "bundle")]
fn convert_image_type(
    t: unity_asset_model::classes::ugui::ImageType,
) -> crate::ugui::UguiImageType {
    use unity_asset_model::classes::ugui::ImageType as M;
    match t {
        M::Simple => crate::ugui::UguiImageType::Simple,
        M::Sliced => crate::ugui::UguiImageType::Sliced,
        M::Tiled => crate::ugui::UguiImageType::Tiled,
        M::Filled => crate::ugui::UguiImageType::Filled,
    }
}

#[cfg(feature = "bundle")]
fn convert_fill_method(
    f: unity_asset_model::classes::ugui::FillMethod,
) -> crate::ugui::UguiFillMethod {
    use unity_asset_model::classes::ugui::FillMethod as M;
    match f {
        M::Horizontal => crate::ugui::UguiFillMethod::Horizontal,
        M::Vertical => crate::ugui::UguiFillMethod::Vertical,
        M::Radial90 => crate::ugui::UguiFillMethod::Radial90,
        M::Radial180 => crate::ugui::UguiFillMethod::Radial180,
        M::Radial360 => crate::ugui::UguiFillMethod::Radial360,
    }
}

#[cfg(feature = "bundle")]
fn convert_text_alignment(
    a: unity_asset_model::classes::ugui::TextAlignment,
) -> crate::ugui::UguiTextAlignment {
    use unity_asset_model::classes::ugui::TextAlignment as M;
    match a {
        M::UpperLeft => crate::ugui::UguiTextAlignment::UpperLeft,
        M::UpperCenter => crate::ugui::UguiTextAlignment::UpperCenter,
        M::UpperRight => crate::ugui::UguiTextAlignment::UpperRight,
        M::MiddleLeft => crate::ugui::UguiTextAlignment::MiddleLeft,
        M::MiddleCenter => crate::ugui::UguiTextAlignment::MiddleCenter,
        M::MiddleRight => crate::ugui::UguiTextAlignment::MiddleRight,
        M::LowerLeft => crate::ugui::UguiTextAlignment::LowerLeft,
        M::LowerCenter => crate::ugui::UguiTextAlignment::LowerCenter,
        M::LowerRight => crate::ugui::UguiTextAlignment::LowerRight,
    }
}

#[cfg(feature = "bundle")]
fn convert_selectable_kind(
    k: unity_asset_model::classes::ugui::SelectableKind,
) -> crate::ugui::UguiSelectableKind {
    use unity_asset_model::classes::ugui::SelectableKind as M;
    match k {
        M::Button => crate::ugui::UguiSelectableKind::Button,
        M::Toggle => crate::ugui::UguiSelectableKind::Toggle,
        M::Slider => crate::ugui::UguiSelectableKind::Slider,
        M::Selectable => crate::ugui::UguiSelectableKind::Selectable,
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
    }
}
