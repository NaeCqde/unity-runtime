//! The render-scene data model: the GPU-free description of everything the renderer draws.
//!
//! A [`RenderScene`] is the single output of every loader in [`crate::load`] and the single input
//! of the [`unity-render-gpu`] renderer. It holds the drawable meshes with their vertices,
//! submeshes and materials, the bone hierarchy, the animation clips and the camera framing.

/// A whole render scene: every drawable mesh, the materials and textures they reference, and the
/// scene name. This is the single output of the loaders and the single input of the renderer.
#[derive(Debug, Clone, Default)]
pub struct RenderScene {
    /// The drawable meshes, each with its own vertex stream, submeshes, bones and clips.
    pub meshes: Vec<RenderMesh>,
    /// The scene's materials, indexed by [`SubMesh::material`].
    pub materials: Vec<Material>,
    /// The scene's textures, indexed by the [`Material`] texture slots.
    pub textures: Vec<Texture>,
    /// Unity uGUI canvases, node hierarchy and embedded fonts.
    pub ugui: crate::ugui::UguiScene,
    /// The scene-wide lights, fog, ambient light and skybox material, when the `world` feature is on
    /// and the input carried them.
    #[cfg(feature = "world")]
    pub world: crate::world::WorldLights,
    /// A human-readable name for the scene, taken from the input file or archive.
    pub name: String,
}

impl RenderScene {
    /// The scene's axis-aligned bounding box as `min, max`, over every mesh's bind-pose vertices.
    ///
    /// Skinned meshes contribute their vertices in bind space (the bind-pose palette is the
    /// identity, so the bind-pose positions are the drawn positions); static meshes contribute the
    /// world-space positions the loader baked in. Returns the default box when the scene is empty.
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let mut min = [f32::MAX; 3];
        let mut max = [f32::MIN; 3];
        let mut any = false;
        for mesh in &self.meshes {
            let mut v = [0.0f32; 3];
            for chunk in mesh.vertex_data.as_chunks::<11>().0 {
                let p = mesh
                    .transform
                    .transform_point([chunk[0], chunk[1], chunk[2]]);
                v[0] = p[0];
                v[1] = p[1];
                v[2] = p[2];
                for k in 0..3 {
                    min[k] = min[k].min(v[k]);
                    max[k] = max[k].max(v[k]);
                }
                any = true;
            }
        }
        // Terrain surfaces contribute their world bounds, so a terrain-only
        // scene still frames and fits shadow cascades.
        #[cfg(feature = "world")]
        for terrain in &self.world.terrains {
            if !terrain.heightmap.is_usable() {
                continue;
            }
            let (tmin, tmax) = terrain.world_bounds();
            for k in 0..3 {
                min[k] = min[k].min(tmin[k]);
                max[k] = max[k].max(tmax[k]);
            }
            any = true;
        }
        if !any {
            return ([0.0; 3], [0.0; 3]);
        }
        (min, max)
    }

    /// Bounds with the extreme vertices trimmed away, for framing the camera.
    ///
    /// [`Self::bounds`] is the true extent of every vertex, and one stray vertex — a degenerate
    /// triangle, a helper mesh drawn far away — makes a model fill a fraction of the view. Trimming
    /// the outermost two percent of each axis leaves the shape the viewer actually sees.
    ///
    /// When the scene contains both [`RenderLayer::World`] and [`RenderLayer::Ui`] meshes, only
    /// world meshes contribute to framing so world-space UI panels do not pull the camera off-centre.
    pub fn framing_bounds(&self) -> ([f32; 3], [f32; 3]) {
        let has_world = self.meshes.iter().any(|m| m.layer == RenderLayer::World);
        let mesh_points =
            self.meshes
                .iter()
                .filter(|m| !has_world || m.layer == RenderLayer::World)
                .flat_map(|m| {
                    m.vertex_data.as_chunks::<11>().0.iter().map(move |chunk| {
                        m.transform.transform_point([chunk[0], chunk[1], chunk[2]])
                    })
                });
        #[cfg(feature = "world")]
        let terrain_points = self.world.terrains.iter().flat_map(|terrain| {
            let (min, max) = terrain.world_bounds();
            [min, max, [min[0], max[1], min[2]], [max[0], min[1], max[2]]].into_iter()
        });
        #[cfg(feature = "world")]
        {
            trimmed_bounds(mesh_points.chain(terrain_points))
        }
        #[cfg(not(feature = "world"))]
        {
            trimmed_bounds(mesh_points)
        }
    }

    /// Whether the scene has no drawable meshes, no uGUI canvases and (under the
    /// `world` feature) no line/trail/sprite components.
    pub fn is_empty(&self) -> bool {
        #[cfg(feature = "world")]
        let no_components = !self.world.has_components() && !self.world.has_skybox();
        #[cfg(not(feature = "world"))]
        let no_components = true;
        self.meshes.is_empty() && self.ugui.is_empty() && no_components
    }

    /// Merge another scene into this one, placing everything it holds at `placement`.
    ///
    /// Material and texture indices are renumbered, so a caller can load a world and any number of
    /// avatars separately and draw them as one scene. The placement is folded into each mesh's own
    /// [`RenderMesh::transform`], so a skinned mesh is moved as a whole (its bones stay in its own
    /// space) and a static mesh keeps the placement it had inside its own scene.
    pub fn append(&mut self, mut other: RenderScene, placement: crate::math::Mat4) {
        let material_offset = self.materials.len();
        let texture_offset = self.textures.len();
        for material in &mut other.materials {
            let slots = [
                &mut material.main_texture,
                &mut material.normal_map,
                &mut material.mask_map,
                &mut material.emission_map,
            ];
            for index in slots.into_iter().flatten() {
                *index += texture_offset;
            }
            // The real-shader property sheet indexes the same texture list.
            for property in &mut material.properties {
                if let MaterialPropertyValue::Texture {
                    index: Some(index), ..
                } = &mut property.value
                {
                    *index += texture_offset;
                }
            }
        }
        // Lightmap pages merge with the textures they index: renumber the incoming pages'
        // texture slots and every mesh assignment that selects one, so an appended world keeps
        // its baked lighting instead of sampling this scene's first page.
        #[cfg(feature = "world")]
        let lightmap_offset = self.world.lightmaps.len();
        #[cfg(feature = "world")]
        {
            if self.world.lightmaps.is_empty() {
                self.world.lightmap_mode = other.world.lightmap_mode;
            }
            for page in &mut other.world.lightmaps {
                for index in [
                    &mut page.color_texture,
                    &mut page.direction_texture,
                    &mut page.shadow_mask_texture,
                ]
                .into_iter()
                .flatten()
                {
                    *index += texture_offset;
                }
            }
            self.world.lightmaps.append(&mut other.world.lightmaps);
        }
        // Reflection probes merge with the cubemaps they index, and both probe kinds move
        // with the placement: positions transform as points, the influence box scales by
        // the placement's axis lengths (a rotated box stays axis-aligned here, which is
        // the approximation the box model itself makes).
        #[cfg(feature = "world")]
        let cubemap_offset = self.world.cubemaps.len();
        #[cfg(feature = "world")]
        {
            let axis_scale = [
                crate::math::length([placement.0[0], placement.0[1], placement.0[2]]),
                crate::math::length([placement.0[4], placement.0[5], placement.0[6]]),
                crate::math::length([placement.0[8], placement.0[9], placement.0[10]]),
            ];
            for probe in &mut other.world.reflection_probes {
                probe.position = placement.transform_point(probe.position);
                for k in 0..3 {
                    probe.box_size[k] *= axis_scale[k];
                    probe.box_offset[k] *= axis_scale[k];
                }
                if let Some(index) = &mut probe.cubemap {
                    *index += cubemap_offset;
                }
            }
            self.world
                .reflection_probes
                .append(&mut other.world.reflection_probes);
            self.world.cubemaps.append(&mut other.world.cubemaps);
            let probe_offset = self.world.light_probes.positions.len() as u32;
            for position in &mut other.world.light_probes.positions {
                *position = placement.transform_point(*position);
            }
            for tetra in &mut other.world.light_probes.tetrahedra {
                for index in tetra.iter_mut() {
                    *index += probe_offset;
                }
            }
            self.world
                .light_probes
                .positions
                .append(&mut other.world.light_probes.positions);
            self.world
                .light_probes
                .coefficients
                .append(&mut other.world.light_probes.coefficients);
            self.world
                .light_probes
                .tetrahedra
                .append(&mut other.world.light_probes.tetrahedra);
        }
        // The world components merge like the probes: material/texture indices renumber,
        // transforms and world-space points move with the placement, and LOD group
        // indices shift by the groups already here.
        #[cfg(feature = "world")]
        let lod_offset = self.world.lod_groups.len();
        #[cfg(feature = "world")]
        {
            let axis_scale = [
                crate::math::length([placement.0[0], placement.0[1], placement.0[2]]),
                crate::math::length([placement.0[4], placement.0[5], placement.0[6]]),
                crate::math::length([placement.0[8], placement.0[9], placement.0[10]]),
            ];
            let max_scale = axis_scale[0].max(axis_scale[1]).max(axis_scale[2]);
            for group in &mut other.world.lod_groups {
                group.center = placement.transform_point(group.center);
                group.radius *= max_scale;
            }
            self.world.lod_groups.append(&mut other.world.lod_groups);
            for line in &mut other.world.lines {
                line.material += material_offset;
                if line.use_world_space {
                    for position in &mut line.positions {
                        *position = placement.transform_point(*position);
                    }
                }
                line.transform = placement.mul(&line.transform);
            }
            self.world.lines.append(&mut other.world.lines);
            for trail in &mut other.world.trails {
                trail.material += material_offset;
                trail.transform = placement.mul(&trail.transform);
            }
            self.world.trails.append(&mut other.world.trails);
            for sprite in &mut other.world.sprites {
                sprite.material += material_offset;
                if let Some(texture) = &mut sprite.texture {
                    *texture += texture_offset;
                }
                sprite.transform = placement.mul(&sprite.transform);
            }
            self.world.sprites.append(&mut other.world.sprites);
            for particle in &mut other.world.particles {
                particle.material += material_offset;
                if let Some(texture) = &mut particle.texture {
                    *texture += texture_offset;
                }
                particle.transform = placement.mul(&particle.transform);
            }
            self.world.particles.append(&mut other.world.particles);
            // Terrains merge like the other components: layer/alpha/detail
            // texture indices and tree-part material indices renumber, the
            // lightmap page shifts, and the placement folds into the
            // terrain transform (tree instances are terrain-local, so they
            // move with it).
            for terrain in &mut other.world.terrains {
                terrain.transform = placement.mul(&terrain.transform);
                for layer in &mut terrain.layers {
                    for index in [&mut layer.diffuse, &mut layer.normal, &mut layer.mask]
                        .into_iter()
                        .flatten()
                    {
                        *index += texture_offset;
                    }
                }
                for index in &mut terrain.alpha_maps {
                    // `usize::MAX` marks a missing alpha map; it stays
                    // missing after the merge.
                    if *index != usize::MAX {
                        *index += texture_offset;
                    }
                }
                for detail in &mut terrain.detail_prototypes {
                    if let Some(index) = &mut detail.texture {
                        *index += texture_offset;
                    }
                    for part in &mut detail.parts {
                        for submesh in &mut part.submeshes {
                            submesh.material += material_offset;
                        }
                    }
                }
                for prototype in &mut terrain.tree_prototypes {
                    if let Some(index) = &mut prototype.billboard_texture {
                        *index += texture_offset;
                    }
                    for part in &mut prototype.parts {
                        for submesh in &mut part.submeshes {
                            submesh.material += material_offset;
                        }
                    }
                }
                if let Some(assignment) = &mut terrain.lightmap {
                    assignment.index += lightmap_offset;
                }
                if let Some(material) = &mut terrain.material {
                    *material += material_offset;
                }
            }
            self.world.terrains.append(&mut other.world.terrains);
            // Post-processing is scene-wide: the first scene that authored
            // an effective profile keeps it (a world plus avatars keeps the
            // world's grading); an appended scene only fills the gap.
            if !self.world.has_post_process() && other.world.post_process.is_some() {
                self.world.post_process = other.world.post_process;
            }
            // The skybox is scene-wide like the post-processing: the first
            // scene that authored one keeps it, an appended scene only
            // fills the gap (its texture/cubemap indices renumbered).
            if self.world.skybox.is_none() {
                if let Some(mut skybox) = other.world.skybox.take() {
                    match &mut skybox.kind {
                        crate::world::SkyboxKind::Cubemap { cubemap } => {
                            *cubemap += cubemap_offset;
                        }
                        crate::world::SkyboxKind::SixSided { faces } => {
                            for face in faces.iter_mut().flatten() {
                                *face += texture_offset;
                            }
                        }
                        crate::world::SkyboxKind::Panoramic { texture } => {
                            *texture += texture_offset;
                        }
                        crate::world::SkyboxKind::Procedural
                        | crate::world::SkyboxKind::Gradient => {}
                    }
                    self.world.skybox = Some(skybox);
                    if let Some(material) = other.world.skybox_material {
                        self.world.skybox_material = Some(material + material_offset);
                    }
                }
            }
        }
        for mesh in &mut other.meshes {
            for submesh in &mut mesh.submeshes {
                submesh.material += material_offset;
            }
            #[cfg(feature = "world")]
            if let Some(assignment) = &mut mesh.lightmap {
                assignment.index += lightmap_offset;
            }
            #[cfg(feature = "world")]
            if let Some(assignment) = &mut mesh.lod {
                assignment.group += lod_offset;
            }
            mesh.transform = placement.mul(&mesh.transform);
        }
        for canvas in &mut other.ugui.canvases {
            if canvas.render_mode == crate::ugui::CanvasRenderMode::WorldSpace {
                canvas.world_transform = placement.mul(&canvas.world_transform);
            }
        }
        self.meshes.append(&mut other.meshes);
        self.materials.append(&mut other.materials);
        self.textures.append(&mut other.textures);
        self.ugui.append(other.ugui, texture_offset);
        if self.name.is_empty() {
            self.name = other.name;
        } else if !other.name.is_empty() {
            self.name = format!("{} + {}", self.name, other.name);
        }
    }

    /// Merge another scene in beside this one along +X, for showing several models at once.
    ///
    /// The models are lined up left to right with a small gap, which is what a viewer wants when
    /// handed a world and a handful of avatars: nothing overlaps and every one is drawn.
    pub fn append_beside(&mut self, other: RenderScene) {
        let (min, max) = self.framing_bounds();
        let (other_min, other_max) = other.framing_bounds();
        // The gap is a tenth of the wider model, so it looks the same for a 1.7 m avatar and a
        // 30 m world.
        let span = (max[0] - min[0]).max(other_max[0] - other_min[0]).max(0.01);
        let offset = [max[0] - other_min[0] + span * 0.1, 0.0, 0.0];
        let placement = crate::math::Mat4::from_trs(offset, [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);
        self.append(other, placement);
    }
}

/// Per-vertex skinning data for a skinned mesh: up to four bone indices and weights per vertex.
#[derive(Debug, Clone, Default)]
pub struct SkinWeights {
    /// Four bone indices per vertex, into the mesh's [`RenderMesh::bones`].
    pub indices: Vec<u32>,
    /// Four bone weights per vertex, summing to one for a normalised skin.
    pub weights: Vec<f32>,
}

/// One sparse delta vertex of a blend-shape frame: the offset added to the
/// bind-pose vertex `index` when the frame is at full strength. A frame that
/// carries no normal/tangent deltas stores zeros there.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BlendShapeDelta {
    /// Index of the mesh vertex this delta applies to.
    pub index: u32,
    /// Position delta, in mesh local (bind) space.
    pub position: [f32; 3],
    /// Normal delta.
    pub normal: [f32; 3],
    /// Tangent delta (xyz; the tangent w sign is not morphed).
    pub tangent: [f32; 3],
}

/// One frame of a blend shape: the deltas in full at `weight` (Unity's
/// 0..=100 scale). A channel with several frames interpolates between the
/// neighbouring frames; see `unity_scene::skin::apply_blend_shapes_into`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlendShapeFrame {
    /// The channel weight at which these deltas apply in full.
    pub weight: f32,
    /// The sparse delta vertices of this frame.
    pub deltas: Vec<BlendShapeDelta>,
}

/// A named blend-shape channel of a mesh (one `MeshBlendShapeChannel`):
/// frames in ascending weight order, driven by the matching entry of
/// [`RenderMesh::blend_shape_weights`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlendShape {
    /// Channel name, e.g. a facial expression name.
    pub name: String,
    /// The channel's frames, ascending by [`BlendShapeFrame::weight`].
    pub frames: Vec<BlendShapeFrame>,
}

/// Which render pass a [`RenderMesh`] belongs to.
///
/// Separating [`RenderLayer::World`] from [`RenderLayer::Ui`] allows foveated rendering (or
/// resolution scaling) to apply exclusively to the 3D world while keeping 3D world-space UI crisp
/// at native full resolution — still depth-tested against the world so hands and objects occlude it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RenderLayer {
    /// Standard 3D scene geometry (subject to shadows, distance LOD and foveated rendering).
    #[default]
    World,
    /// 3D world-space UI geometry (excluded from foveated rendering, shadow casting and LOD
    /// simplification; rendered at full native resolution with depth testing against `World`).
    Ui,
}

/// One drawable object in the scene.
#[derive(Debug, Clone)]
pub struct RenderMesh {
    /// The vertices, in the mesh's local space, as a flat `position, normal, tangent, uv` stream
    /// (11 floats per vertex).
    pub vertex_data: Vec<f32>,
    /// The vertex count (the number of vertices, not the number of floats).
    pub vertex_count: u32,
    /// The index buffer, as 32-bit indices into `vertex_data`.
    pub indices: Vec<u32>,
    /// The submeshes (material slots) of this mesh.
    pub submeshes: Vec<SubMesh>,
    /// The bone hierarchy this mesh is skinned to, if it is skinned.
    /// The first entries are the renderer's `m_Bones` in order (the
    /// indices skin weights name); ancestor transforms that are not
    /// themselves bones are appended after them so the palette
    /// accumulates the full hierarchy above the root bones.
    pub bones: Vec<Bone>,
    /// The per-vertex skinning weights and bone indices, if the mesh is skinned.
    pub skin: Option<SkinWeights>,
    /// The mesh's blend-shape channels, in the source mesh's channel order.
    /// Empty for a mesh without blend shapes.
    pub blend_shapes: Vec<BlendShape>,
    /// The current weight of each [`Self::blend_shapes`] channel (Unity's
    /// 0..=100 scale, from the renderer's `m_BlendShapeWeights`), parallel
    /// to `blend_shapes`; a shorter list reads as zero for the rest. Change
    /// through [`Self::set_blend_shape_weight`] before upload, or through
    /// the renderer's runtime API after it.
    pub blend_shape_weights: Vec<f32>,
    /// The animation clips that drive `bones`, if any. When the loader
    /// could evaluate an Animator (or a descriptor's playable layers),
    /// the first entry is the composed initial pose — every layer's
    /// entry/default state merged in layer order — and the remaining
    /// entries are the bundle's individual clips; playback uses the
    /// first entry.
    pub animations: Vec<Animation>,
    /// The bind-pose bone matrices (the inverse of the bind-pose bone transforms), used by
    /// [`crate::skin`] to build the bone palette. Parallel to `bones`;
    /// entries past the source mesh's bind poses (the ancestor
    /// transforms the loader appends to `bones`, which no vertex skins
    /// to) are the identity.
    pub bind_poses: Vec<[f32; 16]>,
    /// The mesh's own transform: local space to the scene's world space, from the Transform
    /// hierarchy the mesh sits in. [`crate::math::Mat4::identity`] when the mesh is at the origin.
    pub transform: crate::math::Mat4,
    /// Optional shared geometry identifier. Static meshes with the same identifier (and matching
    /// submesh material bindings) share one GPU vertex/index buffer and draw via GPU instancing.
    pub geometry_id: Option<u64>,
    /// Which render layer this mesh belongs to ([`RenderLayer::World`] or [`RenderLayer::Ui`]).
    pub layer: RenderLayer,
    /// The second UV set (Unity `TexCoord1`), one `[u, v]` per vertex: the lightmap UVs. Empty
    /// when the source mesh carried no second UV set, in which case the mesh cannot be
    /// lightmapped however it was assigned (see [`RenderMesh::lightmap_assignment`]).
    pub uv2: Vec<[f32; 2]>,
    /// The baked-lightmap page this mesh samples, from its renderer's `m_LightmapIndex` /
    /// `m_LightmapScaleOffset`; `None` when the renderer was not lightmapped. Only populated
    /// under the `world` feature, which is also where the pages themselves live.
    pub lightmap: Option<LightmapAssignment>,
    /// The authored `LODGroup` level this mesh belongs to, when it is a member of one. Only
    /// populated under the `world` feature, which is also where the groups themselves live;
    /// a member mesh is drawn only while its level is the group's chosen level, instead of
    /// the renderer's automatic distance-LOD simplification.
    pub lod: Option<LodAssignment>,
    /// Whether the mesh is drawn: Unity's `activeInHierarchy` for the
    /// renderer's GameObject (its own `m_IsActive` and every
    /// ancestor's), after the Animator's initial state has been
    /// evaluated over it (an FX toggle whose default state turns the
    /// object on or off wins over the authored flag). Inactive meshes
    /// stay in the scene — a later toggle could show them — but the
    /// renderer and the framing skip them.
    pub active: bool,
}

/// A mesh's authored-LOD assignment: which group (index into the world data's
/// `lod_groups`) and which level of it this mesh draws at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LodAssignment {
    /// Index into `WorldLights::lod_groups` (under the `world` feature).
    pub group: usize,
    /// Level within the group, 0 = highest detail.
    pub level: usize,
}

/// A mesh's baked-lightmap assignment: which atlas page it samples and how its second UV set
/// maps into that page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightmapAssignment {
    /// Index into the scene's lightmap pages (`WorldLights::lightmaps` under the `world`
    /// feature), from the renderer's `m_LightmapIndex`.
    pub index: usize,
    /// `x, y` scale and `z, w` offset (`m_LightmapScaleOffset`): the sampled lightmap UV is
    /// `uv2 * scale + offset`.
    pub scale_offset: [f32; 4],
}

impl LightmapAssignment {
    /// The identity assignment for page `index`: the whole page, unscaled.
    pub fn identity(index: usize) -> LightmapAssignment {
        LightmapAssignment {
            index,
            scale_offset: [1.0, 1.0, 0.0, 0.0],
        }
    }

    /// Map one second-UV-set coordinate into the atlas page.
    pub fn apply(&self, uv2: [f32; 2]) -> [f32; 2] {
        [
            uv2[0] * self.scale_offset[0] + self.scale_offset[2],
            uv2[1] * self.scale_offset[1] + self.scale_offset[3],
        ]
    }
}

impl Default for LightmapAssignment {
    fn default() -> Self {
        LightmapAssignment::identity(0)
    }
}

impl RenderMesh {
    /// Stable geometry key for instancing: returns [`Self::geometry_id`] when set, otherwise a
    /// deterministic FNV-1a hash of the mesh's vertex and index streams.
    pub fn content_geometry_id(&self) -> u64 {
        if let Some(id) = self.geometry_id {
            return id;
        }
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mix = |h: &mut u64, v: u64| {
            *h ^= v;
            *h = h.wrapping_mul(0x0000_0100_0000_01b3);
        };
        mix(&mut h, u64::from(self.vertex_count));
        mix(&mut h, self.indices.len() as u64);
        for &f in &self.vertex_data {
            mix(&mut h, u64::from(f.to_bits()));
        }
        for &i in &self.indices {
            mix(&mut h, u64::from(i));
        }
        // The second UV set is part of the geometry a lightmapped draw uploads: two meshes that
        // differ only there must not share a GPU buffer.
        mix(&mut h, self.uv2.len() as u64);
        for uv in &self.uv2 {
            mix(&mut h, u64::from(uv[0].to_bits()));
            mix(&mut h, u64::from(uv[1].to_bits()));
        }
        h
    }

    /// The current weight of blend-shape channel `index` (0 when the
    /// channel or its weight entry is absent).
    pub fn blend_shape_weight(&self, index: usize) -> f32 {
        self.blend_shape_weights.get(index).copied().unwrap_or(0.0)
    }

    /// Set the weight of blend-shape channel `index` (Unity's 0..=100
    /// scale; values outside extrapolate). Returns `false` when the mesh
    /// has no such channel. The next evaluation (CPU skinning, or the
    /// renderer's per-frame update after upload through its own setter)
    /// picks the new weight up.
    pub fn set_blend_shape_weight(&mut self, index: usize, weight: f32) -> bool {
        if index >= self.blend_shapes.len() {
            return false;
        }
        if self.blend_shape_weights.len() < self.blend_shapes.len() {
            self.blend_shape_weights
                .resize(self.blend_shapes.len(), 0.0);
        }
        self.blend_shape_weights[index] = weight;
        true
    }

    /// Set a blend-shape channel's weight by name; `false` when no channel
    /// carries that name.
    pub fn set_blend_shape_weight_by_name(&mut self, name: &str, weight: f32) -> bool {
        match self.blend_shapes.iter().position(|c| c.name == name) {
            Some(index) => self.set_blend_shape_weight(index, weight),
            None => false,
        }
    }

    /// Whether any blend-shape channel currently moves a vertex.
    pub fn blend_shapes_active(&self) -> bool {
        !self.blend_shapes.is_empty()
            && self
                .blend_shape_weights
                .iter()
                .any(|w| *w != 0.0 && w.is_finite())
    }

    /// Whether this mesh carries a usable second UV set (one coordinate per vertex).
    pub fn has_uv2(&self) -> bool {
        self.vertex_count > 0 && self.uv2.len() == self.vertex_count as usize
    }

    /// The lightmap assignment that can actually shade this mesh: the renderer's assignment,
    /// but only when the mesh has the second UV set to sample with. A mesh assigned a page
    /// without UV2 (or with a truncated set) falls back to ordinary lighting, which is what
    /// `None` means to the renderer.
    pub fn lightmap_assignment(&self) -> Option<LightmapAssignment> {
        self.lightmap.filter(|_| self.has_uv2())
    }

    /// The mesh's local-space bounding sphere.
    pub fn local_bounds(&self) -> crate::culling::BoundingSphere {
        crate::culling::BoundingSphere::from_vertices(&self.vertex_data)
    }
}

impl Default for RenderMesh {
    fn default() -> Self {
        Self {
            vertex_data: Vec::new(),
            vertex_count: 0,
            indices: Vec::new(),
            submeshes: Vec::new(),
            bones: Vec::new(),
            skin: None,
            blend_shapes: Vec::new(),
            blend_shape_weights: Vec::new(),
            animations: Vec::new(),
            bind_poses: Vec::new(),
            transform: crate::math::Mat4::identity(),
            geometry_id: None,
            layer: RenderLayer::World,
            uv2: Vec::new(),
            lightmap: None,
            lod: None,
            active: true,
        }
    }
}

/// One material slot of a mesh: a range of indices plus the material that draws them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SubMesh {
    /// The index into the mesh's index buffer where this submesh starts.
    pub index_start: u32,
    /// The number of indices this submesh draws.
    pub index_count: u32,
    /// The index of the material in the scene's material list.
    pub material: usize,
}

/// A material: the surface description the renderer shades with.
#[derive(Debug, Clone, Default)]
pub struct Material {
    /// The base colour, linear RGBA.
    pub color: [f32; 4],
    /// The base-colour texture, if the material has one.
    pub main_texture: Option<usize>,
    /// The normal map, if any.
    pub normal_map: Option<usize>,
    /// The metallic-roughness or smoothness texture, if any.
    pub mask_map: Option<usize>,
    /// The emission texture, if any.
    pub emission_map: Option<usize>,
    /// The emission colour, linear RGB (alpha unused).
    pub emission_color: [f32; 4],
    /// The metallic factor, 0 to 1: how much of the base colour is a metal.
    pub metallic: f32,
    /// The smoothness factor, 0 to 1: how sharp the specular highlight is.
    pub smoothness: f32,
    /// The alpha cutoff for [`Surface::Cutout`], from the material's `_Cutoff`.
    pub cutoff: f32,
    /// The shader name the material came from, e.g. `Universal Render Pipeline/Lit` or
    /// `lilToon` — kept so a caller can see how faithfully the material is being approximated.
    pub shader: String,
    /// The family [`ShaderFamily::from_shader_name`] classified [`Self::shader`] into. The quality
    /// tiers and the reproduction path use this to decide whether a material gets the heavy
    /// metallic-roughness shader or the lightweight one; [`ShaderFamily::Other`] (the default) is
    /// treated as lite unless a caller forces the heavy path.
    pub family: ShaderFamily,
    /// Whether the surface is opaque, cutout or transparent.
    pub surface: Surface,
    /// The render queue, used to sort transparent surfaces.
    pub queue: i32,
    /// The material name, for debugging and for matching Unity's shader names.
    pub name: String,
    /// When `true`, bypasses scene lighting and shadow attenuation and outputs `color * main_texture
    /// + emission` directly. Ideal for 3D world-space UI panels and unlit shaders.
    pub unlit: bool,
    /// The asset's own compiled shader program for this material, when the loader resolved one
    /// (the `real-shaders` feature): the keyword variant the material's valid keywords select,
    /// as raw SPIR-V for both stages. `None` — the default, and every material in a build
    /// without the feature — means the reproduction path draws this material. The renderer
    /// transpiles and binds this; the core only carries it.
    pub program: Option<RealShaderPass>,
    /// Every saved property of the material by name (floats, ints, colours, textures with
    /// their scale/offset), filled by the loader only under the `real-shaders` feature: the
    /// real-shader path binds uniform members and texture slots by these names. Empty in a
    /// build without the feature, where the reproduction slots above are all that is kept.
    pub properties: Vec<MaterialProperty>,
}

/// One material property by Unity property name (`_Color`, `_MainTex`, ...).
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialProperty {
    /// The property name as the shader declares it.
    pub name: String,
    /// The saved value (or the shader's declared default, when the material saved none).
    pub value: MaterialPropertyValue,
}

/// A saved material property value, in the shape the real-shader path binds it.
#[derive(Debug, Clone, PartialEq)]
pub enum MaterialPropertyValue {
    /// A float property (`m_Floats`).
    Float(f32),
    /// An int property (`m_Ints`).
    Int(i32),
    /// A colour / vector property (`m_Colors`), linear RGBA.
    Color([f32; 4]),
    /// A texture property (`m_TexEnvs`): the scene texture index when one decoded, plus
    /// the scale/offset the shader's `<name>_ST` uniform carries and the shader's
    /// declared default texture name (`white`, `black`, `bump`, ...) for when the slot
    /// is empty.
    Texture {
        /// Index into [`RenderScene::textures`], when the slot named a decoded texture.
        index: Option<usize>,
        /// `m_Scale` of the texture environment.
        scale: [f32; 2],
        /// `m_Offset` of the texture environment.
        offset: [f32; 2],
        /// The shader property's `m_DefTexture.m_DefaultName` (empty when undeclared).
        default_name: String,
    },
}

impl Material {
    /// One saved property by name, when the loader kept it (the `real-shaders` feature).
    pub fn property(&self, name: &str) -> Option<&MaterialPropertyValue> {
        self.properties
            .iter()
            .find(|p| p.name == name)
            .map(|p| &p.value)
    }
}

/// The compiled program of one shader pass, resolved for one material: the keyword
/// variant its valid keywords select, for both stages, as raw SPIR-V modules.
///
/// Only the first usable pass is carried (the forward pass a renderer draws; shadow,
/// depth and meta passes are the reproduction path's business). A material whose shader
/// has no SPIR-V variant for its keywords — DXBC-only, an external built-in
/// shader — carries no program at all and falls back. (SMOL-V-encoded Vulkan
/// programs are decoded to SPIR-V during extraction, so they do carry one.)
#[derive(Debug, Clone, PartialEq)]
pub struct RealShaderPass {
    /// The shader asset's name (`m_ParsedForm.m_Name`), for debug display.
    pub shader_name: String,
    /// The pass name (`m_State.m_Name`, empty for an unnamed pass).
    pub pass_name: String,
    /// The keywords of the selected variant (the material's valid keywords it matched).
    pub keywords: Vec<String>,
    /// The vertex stage's SPIR-V module bytes.
    pub vertex_spirv: Vec<u8>,
    /// The fragment stage's SPIR-V module bytes.
    pub fragment_spirv: Vec<u8>,
    /// The vertex bind channels of the selected vertex variant: `(source, target)`
    /// pairs mapping a mesh vertex channel (0 position, 1 normal, 2 tangent, 3 colour,
    /// 4..=11 TexCoord0..7, 12 blend weights, 13 blend indices) to the shader input
    /// location that reads it.
    pub channels: Vec<(i64, i64)>,
    /// The pass render state (blend, depth, cull, ...), as far as the file stated it.
    pub state: PassRenderState,
}

/// The render state of one shader pass, in renderer terms. Every field is optional:
/// `None` keeps the renderer's own default for that field (the file did not state it,
/// or stated it as a dynamic material-property reference).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PassRenderState {
    /// Colour blend factors and operation, when the pass blends.
    pub blend: Option<BlendState>,
    /// Separate alpha blend factors/operation, when stated apart from the colour ones.
    pub blend_alpha: Option<BlendState>,
    /// Colour write mask bits (RGBA = `0b1111`), when stated.
    pub color_mask: Option<u32>,
    /// Depth comparison, when stated.
    pub depth_test: Option<DepthCompare>,
    /// Depth write on/off, when stated.
    pub depth_write: Option<bool>,
    /// Face culling, when stated.
    pub cull: Option<CullMode>,
    /// Polygon offset `(factor, units)`, when stated.
    pub offset: Option<(f32, f32)>,
    /// Alpha-to-coverage, when stated.
    pub alpha_to_mask: Option<bool>,
}

impl PassRenderState {
    /// Whether the pass blends with the backdrop (a stated blend that is not replace).
    pub fn blends(&self) -> bool {
        self.blend.is_some_and(|b| !b.is_replace())
    }
}

/// One blend equation: `src * source + dst * destination` under `op`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlendState {
    /// Source factor.
    pub src: BlendFactor,
    /// Destination factor.
    pub dst: BlendFactor,
    /// Blend operation.
    pub op: BlendOp,
}

impl BlendState {
    /// The replace equation (`One, Zero, Add`): no blending.
    pub fn replace() -> BlendState {
        BlendState {
            src: BlendFactor::One,
            dst: BlendFactor::Zero,
            op: BlendOp::Add,
        }
    }

    /// Whether this equation replaces the destination outright.
    pub fn is_replace(&self) -> bool {
        *self == BlendState::replace()
    }
}

/// A blend factor (Unity `BlendMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendFactor {
    Zero,
    One,
    DstColor,
    SrcColor,
    OneMinusDstColor,
    SrcAlpha,
    OneMinusSrcAlpha,
    DstAlpha,
    OneMinusDstAlpha,
    SrcAlphaSaturate,
    OneMinusSrcColor,
}

/// A blend operation (Unity `BlendOp`, the arithmetic subset).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlendOp {
    Add,
    Sub,
    RevSub,
    Min,
    Max,
}

/// A depth comparison (Unity `CompareFunction`); `Disabled` is no depth test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepthCompare {
    Disabled,
    Never,
    Less,
    Equal,
    LessEqual,
    Greater,
    NotEqual,
    GreaterEqual,
    Always,
}

/// Which faces a pass culls (Unity `CullMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CullMode {
    Off,
    Front,
    Back,
}

/// How a surface is rasterised and blended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Surface {
    /// Writes depth, no blending.
    #[default]
    Opaque,
    /// Writes depth, discards fragments below an alpha cutoff.
    Cutout,
    /// Blends with the backdrop, sorted back to front, no depth write.
    Transparent,
}

/// Which family of Unity shader a material came from, decided from its shader name.
///
/// The renderer does not run Unity's own shader code on the reproduction path; it approximates each
/// material with one of its two hand-written shaders. This enum is the input to that decision: the
/// approximation quality tiers map families onto [`crate::model::Material`] shading modes, and the
/// lightweight (lite) reproduction path treats every family except a PBR-capable surface shader as
/// lite by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ShaderFamily {
    /// A lit surface shader: Unity's built-in `Standard`, URP/Lit or an equivalent physically based
    /// surface. The only family the heavy metallic-roughness path is used for.
    #[default]
    Other,
    /// A standard or surface shader (`Standard`, `Universal Render Pipeline/Lit`, legacy diffuse).
    Standard,
    /// An avatar/toon shader family (`lilToon`, NRP and similar): outline passes, toon ramps and
    /// many extra uniforms that the reproduction path does not model, so it stays lite.
    Toon,
    /// A particle shader (`Particles/...`): additive or alpha-blended billboards, never PBR.
    Particle,
    /// uGUI or text rendering (`UI/Default`, TextMeshPro): flat unlit quads with vertex colour.
    UiOrText,
    /// A skybox or cubemap background shader: drawn as environment, never lit like a mesh.
    Skybox,
    /// An explicitly unlit shader: emits its colour and emission only.
    Unlit,
}

impl ShaderFamily {
    /// Classify a Unity shader name into a family.
    ///
    /// Matching is case-insensitive substring matching over the name, most specific pattern first:
    /// toon and particle names are recognised before the generic surface-shader patterns so that
    /// `lilToon/New Lit Instance` does not land in [`ShaderFamily::Standard`] just because it says
    /// "Lit". Anything unrecognised is [`ShaderFamily::Other`], which the tiers treat like a custom
    /// shader: lite unless the caller forces the heavy path.
    pub fn from_shader_name(name: &str) -> ShaderFamily {
        let n = name.to_ascii_lowercase();
        if n.contains("liltoons")
            || n.contains("liltoon")
            || n.contains("nrp/")
            || n.contains("toon")
        {
            return ShaderFamily::Toon;
        }
        if n.starts_with("particles/") || n.contains("particle") || n.contains("billboard") {
            return ShaderFamily::Particle;
        }
        if n.starts_with("ui/")
            || n.contains("textmeshpro")
            || n.contains("ugui")
            || n.contains("screen space - default")
        {
            return ShaderFamily::UiOrText;
        }
        if n.contains("skybox") || n.contains("6 sides") || n.contains("cubemap") {
            return ShaderFamily::Skybox;
        }
        if n.contains("unlit") {
            return ShaderFamily::Unlit;
        }
        if n == "standard"
            || n.starts_with("universal render pipeline/lit")
            || n.starts_with("legacy shaders/")
            || n.contains("/lit")
            || n.contains("specular")
            || n.contains("physically based")
        {
            return ShaderFamily::Standard;
        }
        ShaderFamily::Other
    }
}

/// A texture: the pixels the renderer samples.
#[derive(Debug, Clone)]
pub struct Texture {
    /// The pixel width.
    pub width: u32,
    /// The pixel height.
    pub height: u32,
    /// The pixel data as 8-bit RGBA.
    pub data: Vec<u8>,
    /// The texture name, for debugging.
    pub name: String,
    /// Whether the texture is sRGB (colour) or linear (data such as normals and masks).
    pub srgb: bool,
}

/// One bone of a skeleton, in the hierarchy.
#[derive(Debug, Clone, Default)]
pub struct Bone {
    /// The parent bone's index, or `u32::MAX` for the root.
    pub parent: u32,
    /// The bone's name, for debugging.
    pub name: String,
    /// The bone's Unity animation path relative to the scene root (the
    /// root itself is `""`, e.g. `Armature/Hips/Spine`): what an
    /// AnimationClip binding's path (or its CRC-32) names, so the loader
    /// can attach a clip's Transform curves to this bone. Empty when the
    /// bone was not read from a scene hierarchy.
    pub path: String,
    /// The bone's local transform in the bind pose (column-major 4x4).
    pub bind_local: [f32; 16],
}

/// An animation clip: a set of curves that drive bones and blend-shape
/// weights over time. A clip is attached to the mesh it drives, so its
/// blend-shape tracks name channels of that mesh.
#[derive(Debug, Clone, Default)]
pub struct Animation {
    /// The clip name, for debugging.
    pub name: String,
    /// The clip length in seconds.
    pub length: f32,
    /// The bone tracks this clip drives.
    pub tracks: Vec<BoneTrack>,
    /// The humanoid muscle tracks this clip drives. A bone a generic
    /// Transform track also drives takes the generic track's values
    /// over the muscle pose (see unity-scene's `sample_bones`).
    pub muscle_tracks: Vec<MuscleTrack>,
    /// The humanoid root-motion track, when the clip carries one and
    /// the mesh skins the hips bone it moves.
    pub root_track: Option<RootTrack>,
    /// The blend-shape weight tracks this clip drives on its mesh.
    pub blend_shape_tracks: Vec<BlendShapeTrack>,
}

/// One blend-shape channel's animated weight over a clip's time range,
/// from the clip's `blendShape.<name>` curve (Unity's 0..=100 scale).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlendShapeTrack {
    /// Index of the channel in the mesh's [`RenderMesh::blend_shapes`].
    pub channel: u32,
    /// The keys, in ascending time order. The weight before the first key
    /// is the first key's value and after the last key the last key's, so
    /// a track the loader built spans the whole clip.
    pub keys: Vec<BlendShapeKey>,
}

/// One key of a baked animation curve: the cubic polynomial of the
/// segment that starts at `time`, `coeff[0] s^3 + coeff[1] s^2 +
/// coeff[2] s + coeff[3]` with `s` the time since the key — the shape
/// Unity bakes a curve segment into, so sampling reproduces its easing
/// exactly. A segment whose upper coefficients are all zero holds its
/// value until the next key (a stepped key). The value before the first
/// key is the first key's and after the last key the last key's, so a
/// track the loader built spans the whole clip.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CurveKey {
    /// Key time in seconds.
    pub time: f32,
    /// Polynomial coefficients `[a, b, c, d]`; `d` is the value at the key.
    pub coeff: [f32; 4],
}

/// One key of a [`BlendShapeTrack`]; see [`CurveKey`].
pub type BlendShapeKey = CurveKey;

/// One bone's animated transform over a clip's time range, as the
/// per-component curves of its Transform bindings (generic bindings
/// `m_LocalPosition` / `m_LocalRotation` / `m_LocalScale` /
/// Euler angles, or the legacy float curves of the same properties).
///
/// Each component is one curve per axis; an empty curve means the clip
/// does not drive that axis, and sampling keeps the bone's bind-pose
/// value for it, so a clip that only rotates a bone leaves its position
/// and scale at the bind pose. `rotation` is a quaternion `x, y, z, w`
/// (normalized when sampled); `euler` is degrees and is only used when
/// no `rotation` axis is driven (Unity stores one or the other).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BoneTrack {
    /// The index of the bone this track drives.
    pub bone: u32,
    /// Local position curves, `x, y, z`.
    pub position: [Vec<CurveKey>; 3],
    /// Local rotation curves, quaternion `x, y, z, w`.
    pub rotation: [Vec<CurveKey>; 4],
    /// Local Euler-angle curves in degrees, `x, y, z`.
    pub euler: [Vec<CurveKey>; 3],
    /// Local scale curves, `x, y, z`.
    pub scale: [Vec<CurveKey>; 3],
}

impl BoneTrack {
    /// Whether the track drives no axis at all.
    pub fn is_empty(&self) -> bool {
        self.position.iter().all(Vec::is_empty)
            && self.rotation.iter().all(Vec::is_empty)
            && self.euler.iter().all(Vec::is_empty)
            && self.scale.iter().all(Vec::is_empty)
    }
}

/// One humanoid bone's muscle curves over a clip's time range, with the
/// avatar axes that turn them into the bone's local rotation.
///
/// `curves` is indexed by muscle axis: 0 twist, 1 secondary motion,
/// 2 primary flexion (front-back, down-up, stretch). An empty curve
/// means the clip does not drive that axis; its muscle value is 0, the
/// reference pose the axes were built from. The rotation is
/// `pre_rotation * (qy * qz * qx) * post_rotation^-1`, where each
/// axis angle is its muscle value scaled to the limit on its side of
/// zero (`+1` is `limit_max`, `-1` is `limit_min`, radians) with the
/// axis `sign` applied, unclamped — the same conversion as
/// `unity_asset_model::classes::avatar::Axes::rotation`, carried here
/// so evaluation needs no avatar.
#[derive(Debug, Clone, PartialEq)]
pub struct MuscleTrack {
    /// The index of the bone this track drives.
    pub bone: u32,
    /// The muscle curves per axis (0 twist, 1 secondary, 2 flexion).
    pub curves: [Vec<CurveKey>; 3],
    /// The axes' pre-rotation, quaternion `x, y, z, w`.
    pub pre_rotation: [f32; 4],
    /// The axes' post-rotation, quaternion `x, y, z, w` (applied inverted).
    pub post_rotation: [f32; 4],
    /// The sign of each axis.
    pub sign: [f32; 3],
    /// The angle a muscle value of -1 reaches per axis, in radians.
    pub limit_min: [f32; 3],
    /// The angle a muscle value of +1 reaches per axis, in radians.
    pub limit_max: [f32; 3],
}

impl Default for MuscleTrack {
    fn default() -> Self {
        MuscleTrack {
            bone: 0,
            curves: Default::default(),
            pre_rotation: [0.0, 0.0, 0.0, 1.0],
            post_rotation: [0.0, 0.0, 0.0, 1.0],
            sign: [1.0; 3],
            limit_min: [0.0; 3],
            limit_max: [0.0; 3],
        }
    }
}

impl MuscleTrack {
    /// Whether the track drives no axis at all.
    pub fn is_empty(&self) -> bool {
        self.curves.iter().all(Vec::is_empty)
    }
}

/// A humanoid clip's root motion: the position and rotation curves of
/// the character root, resolved onto the hips bone of one mesh.
///
/// `position` is in units of the avatar's human `scale` (a standing
/// root is at y = 1) and `rotation` is a quaternion `x, y, z, w`, both
/// in Animator-root space. The loader calibrates the conversion so the
/// reference root pose (position `(0, 1, 0)`, identity rotation)
/// reproduces the hips' bind pose: the hips' local matrix at time `t`
/// is `to_local * T(position * scale) * R(rotation) * bind_offset`,
/// where `to_local` is the inverse of the hips parent's bind world
/// matrix and `bind_offset` is the hips bind world matrix relative to
/// the reference root pose. An axis the clip does not drive keeps the
/// reference pose's value.
#[derive(Debug, Clone, PartialEq)]
pub struct RootTrack {
    /// The index of the hips bone this track moves.
    pub bone: u32,
    /// Root position curves, `x, y, z`, in human-scale units.
    pub position: [Vec<CurveKey>; 3],
    /// Root rotation curves, quaternion `x, y, z, w`.
    pub rotation: [Vec<CurveKey>; 4],
    /// The avatar's human scale, in scene units.
    pub scale: f32,
    /// Inverse hips-parent bind world matrix, column-major.
    pub to_local: [f32; 16],
    /// Hips bind world matrix relative to the reference root pose,
    /// column-major.
    pub bind_offset: [f32; 16],
}

impl Default for RootTrack {
    fn default() -> Self {
        let identity = [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        RootTrack {
            bone: 0,
            position: Default::default(),
            rotation: Default::default(),
            scale: 1.0,
            to_local: identity,
            bind_offset: identity,
        }
    }
}

/// The trimmed bounds of a set of positions: the outermost two percent of each axis is dropped.
///
/// Used by [`RenderScene::framing_bounds`] and by the camera, which frames the skinned positions.
pub fn trimmed_bounds(positions: impl Iterator<Item = [f32; 3]>) -> ([f32; 3], [f32; 3]) {
    const TRIM: f32 = 0.02;
    let mut axes: [Vec<f32>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for position in positions {
        for (axis, values) in axes.iter_mut().enumerate() {
            values.push(position[axis]);
        }
    }
    let mut min = [0.0f32; 3];
    let mut max = [0.0f32; 3];
    for (axis, values) in axes.iter_mut().enumerate() {
        if values.is_empty() {
            continue;
        }
        values.sort_by(|a, b| a.total_cmp(b));
        let last = values.len() - 1;
        let low = (values.len() as f32 * TRIM) as usize;
        let high = last.saturating_sub(low).max(low);
        min[axis] = values[low];
        max[axis] = values[high];
    }
    (min, max)
}

#[cfg(test)]
mod shader_family_tests {
    use super::ShaderFamily;

    #[test]
    fn toon_families_win_over_the_generic_lit_pattern() {
        // "lilToon/New Lit Instance" contains "Lit", so the specific patterns must come first.
        assert_eq!(
            ShaderFamily::from_shader_name("lilToon/LTC"),
            ShaderFamily::Toon
        );
        assert_eq!(
            ShaderFamily::from_shader_name("lilToon/New Lit Instance"),
            ShaderFamily::Toon
        );
        assert_eq!(
            ShaderFamily::from_shader_name("NRP/Outline"),
            ShaderFamily::Toon
        );
        assert_eq!(
            ShaderFamily::from_shader_name("Custom/Toon Ramp"),
            ShaderFamily::Toon
        );
    }

    #[test]
    fn particles_ui_skybox_and_unlit_are_recognised() {
        assert_eq!(
            ShaderFamily::from_shader_name("Particles/Standard Unlit"),
            ShaderFamily::Particle
        );
        assert_eq!(
            ShaderFamily::from_shader_name("UI/Default"),
            ShaderFamily::UiOrText
        );
        assert_eq!(
            ShaderFamily::from_shader_name("TextMeshPro/Mobile/Distance Field"),
            ShaderFamily::UiOrText
        );
        assert_eq!(
            ShaderFamily::from_shader_name("Skybox/6 Sides"),
            ShaderFamily::Skybox
        );
        assert_eq!(
            ShaderFamily::from_shader_name("Hidden/VRCShadow/Cube Blend"),
            ShaderFamily::Other
        );
        assert_eq!(
            ShaderFamily::from_shader_name("Unlit/Color"),
            ShaderFamily::Unlit
        );
    }

    #[test]
    fn surface_shaders_land_in_standard() {
        assert_eq!(
            ShaderFamily::from_shader_name("Standard"),
            ShaderFamily::Standard
        );
        assert_eq!(
            ShaderFamily::from_shader_name("Universal Render Pipeline/Lit"),
            ShaderFamily::Standard
        );
        assert_eq!(
            ShaderFamily::from_shader_name("Legacy Shaders/Diffuse"),
            ShaderFamily::Standard
        );
    }

    #[test]
    fn unknown_names_fall_back_to_other_and_matching_is_case_insensitive() {
        assert_eq!(ShaderFamily::from_shader_name(""), ShaderFamily::Other);
        assert_eq!(
            ShaderFamily::from_shader_name("mystery/shader 42"),
            ShaderFamily::Other
        );
        assert_eq!(
            ShaderFamily::from_shader_name("STANDARD"),
            ShaderFamily::Standard
        );
        assert_eq!(
            ShaderFamily::from_shader_name("ui/default"),
            ShaderFamily::UiOrText
        );
        // The default variant is Other, so a material literal that forgets the field stays lite.
        assert_eq!(ShaderFamily::default(), ShaderFamily::Other);
    }
}

#[cfg(test)]
mod lightmap_model_tests {
    use super::{LightmapAssignment, RenderMesh};

    fn mesh(vertex_count: u32, uv2: Vec<[f32; 2]>) -> RenderMesh {
        RenderMesh {
            vertex_count,
            uv2,
            lightmap: Some(LightmapAssignment {
                index: 1,
                scale_offset: [0.5, 0.25, 0.125, 0.75],
            }),
            ..Default::default()
        }
    }

    #[test]
    fn scale_offset_maps_uv2_into_the_page() {
        let a = LightmapAssignment {
            index: 0,
            scale_offset: [0.5, 0.25, 0.125, 0.75],
        };
        assert_eq!(a.apply([0.0, 0.0]), [0.125, 0.75]);
        assert_eq!(a.apply([1.0, 1.0]), [0.625, 1.0]);
        assert_eq!(
            LightmapAssignment::identity(3).apply([0.3, 0.7]),
            [0.3, 0.7]
        );
    }

    #[test]
    fn an_assignment_without_uv2_falls_back_to_ordinary_lighting() {
        assert!(mesh(2, vec![[0.0, 0.0], [1.0, 1.0]])
            .lightmap_assignment()
            .is_some());
        // No second UV set at all.
        assert!(mesh(2, Vec::new()).lightmap_assignment().is_none());
        // A truncated set is just as unusable.
        assert!(mesh(2, vec![[0.0, 0.0]]).lightmap_assignment().is_none());
        // And an unassigned mesh stays unassigned however good its UV2 is.
        let mut unassigned = mesh(1, vec![[0.5, 0.5]]);
        unassigned.lightmap = None;
        assert!(unassigned.lightmap_assignment().is_none());
    }

    #[test]
    fn uv2_is_part_of_the_geometry_identity() {
        let a = mesh(1, vec![[0.0, 0.0]]);
        let b = mesh(1, vec![[0.5, 0.5]]);
        assert_ne!(a.content_geometry_id(), b.content_geometry_id());
    }
}
