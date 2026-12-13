//! Terrain evaluation: turning a [`Terrain`]'s heightmap into drawable
//! chunks and placing its tree instances.
//!
//! The heightmap grid is sampled at a step the quality tier chooses (the
//! renderer passes its resolution cap in), split into chunks the renderer
//! frustum-culls individually, and each chunk carries three index sets —
//! full, half and quarter density over the same vertices — so a distant
//! chunk draws a quarter of the triangles without a second vertex upload.
//! Normals come from the height gradient, so the surface shades correctly
//! even where a layer has no normal map. Nothing here touches a GPU and
//! nothing parses a Unity file, matching the rest of the evaluation layer.
//! Behind the `world` feature, like [`super::components`].

use unity_render_core::math::{cross, length, normalize, Mat4};
use unity_render_core::world::{Terrain, TerrainDetailPrototype, TerrainTreeInstance};

/// Cells per chunk side at the sampled step. 64 keeps a chunk at ~8k
/// triangles full-density while a 1025-sample terrain stays at 256 chunks.
pub const CHUNK_CELLS: u32 = 64;

/// One drawable piece of a terrain surface, in terrain-local space.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerrainChunk {
    /// Interleaved `position, normal, tangent, uv` stream (11 floats per
    /// vertex); `uv` is the normalised terrain coordinate the splat maps
    /// sample with.
    pub vertex_data: Vec<f32>,
    /// Vertex count.
    pub vertex_count: u32,
    /// Second UV set (the same normalised coordinates; the lightmap
    /// scale/offset maps them into the atlas page).
    pub uv2: Vec<[f32; 2]>,
    /// Index sets by density: `[full, half, quarter]` (fewer when the chunk
    /// is too small to thin further).
    pub index_lods: Vec<Vec<u32>>,
    /// World-space bounding sphere centre (terrain transform applied).
    pub center: [f32; 3],
    /// World-space bounding sphere radius.
    pub radius: f32,
}

/// A terrain surface evaluated into chunks, ready for the renderer to upload.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerrainMesh {
    /// The chunks, row-major over the terrain.
    pub chunks: Vec<TerrainChunk>,
    /// The sample step the grid was evaluated at (1 = every height sample).
    pub step: u32,
}

impl TerrainMesh {
    /// Whether there is anything to draw.
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Total triangles at full density.
    pub fn triangle_count(&self) -> usize {
        self.chunks
            .iter()
            .map(|c| c.index_lods.first().map(|i| i.len() / 3).unwrap_or(0))
            .sum()
    }
}

/// The sample step that brings `resolution` under `max_resolution`:
/// the smallest power of two whose sampled grid fits the cap. A cap of 0
/// (or one above the resolution) samples every height.
pub fn terrain_step(resolution: u32, max_resolution: u32) -> u32 {
    if max_resolution == 0 || resolution <= max_resolution {
        return 1;
    }
    let mut step = 1u32;
    while (resolution - 1) / step + 1 > max_resolution {
        step *= 2;
    }
    step
}

/// Evaluate `terrain`'s heightmap into chunks sampled at most
/// `max_resolution` samples per side (the quality tier's cap; 0 = full).
///
/// Grid points always include both edges: when the step does not divide the
/// grid evenly the last row/column clamps onto the edge sample, so chunks
/// tile the whole surface with no gap at the far side.
pub fn build_terrain(terrain: &Terrain, max_resolution: u32) -> TerrainMesh {
    let map = &terrain.heightmap;
    if !map.is_usable() {
        return TerrainMesh::default();
    }
    let res = map.resolution;
    let step = terrain_step(res, max_resolution);
    // Sampled grid coordinates per axis, edges included.
    let mut coords: Vec<u32> = (0..res).step_by(step as usize).collect();
    if *coords.last().unwrap_or(&0) != res - 1 {
        coords.push(res - 1);
    }
    let size = map.size();
    let axis_scale = [
        length([
            terrain.transform.0[0],
            terrain.transform.0[1],
            terrain.transform.0[2],
        ]),
        length([
            terrain.transform.0[4],
            terrain.transform.0[5],
            terrain.transform.0[6],
        ]),
        length([
            terrain.transform.0[8],
            terrain.transform.0[9],
            terrain.transform.0[10],
        ]),
    ];
    let max_axis_scale = axis_scale[0]
        .max(axis_scale[1])
        .max(axis_scale[2])
        .max(1e-6);

    let mut chunks = Vec::new();
    let cells = coords.len() - 1;
    let mut cz = 0usize;
    while cz < cells {
        let z_cells = CHUNK_CELLS.min((cells - cz) as u32) as usize;
        let mut cx = 0usize;
        while cx < cells {
            let x_cells = CHUNK_CELLS.min((cells - cx) as u32) as usize;
            chunks.push(build_chunk(
                terrain,
                &coords,
                cx,
                cz,
                x_cells,
                z_cells,
                size,
                max_axis_scale,
            ));
            cx += x_cells;
        }
        cz += z_cells;
    }
    TerrainMesh { chunks, step }
}

/// Build one chunk covering sampled cells `[cx, cx + x_cells) x [cz, cz + z_cells)`.
#[allow(clippy::too_many_arguments)]
fn build_chunk(
    terrain: &Terrain,
    coords: &[u32],
    cx: usize,
    cz: usize,
    x_cells: usize,
    z_cells: usize,
    size: [f32; 3],
    max_axis_scale: f32,
) -> TerrainChunk {
    let map = &terrain.heightmap;
    let res = map.resolution;
    let steps = (res - 1) as f32;
    let width = x_cells + 1;
    let height = z_cells + 1;
    let mut vertex_data = Vec::with_capacity(width * height * 11);
    let mut uv2 = Vec::with_capacity(width * height);
    let mut min = [f32::MAX; 3];
    let mut max = [f32::MIN; 3];
    for gz in 0..height {
        let z = coords[cz + gz];
        for gx in 0..width {
            let x = coords[cx + gx];
            let u = x as f32 / steps;
            let v = z as f32 / steps;
            let pos = [
                u * size[0],
                map.sample(x as i32, z as i32) * size[1],
                v * size[2],
            ];
            // Normal from the height gradient in world units: central
            // differences over one height sample each way.
            let dhdx = (map.sample(x as i32 + 1, z as i32) - map.sample(x as i32 - 1, z as i32))
                * size[1]
                / (2.0 * map.scale[0].max(1e-6));
            let dhdz = (map.sample(x as i32, z as i32 + 1) - map.sample(x as i32, z as i32 - 1))
                * size[1]
                / (2.0 * map.scale[2].max(1e-6));
            let normal = normalize([-dhdx, 1.0, -dhdz]);
            // Tangent along +x projected onto the surface, for normal maps.
            let tangent = {
                let t = [1.0, dhdx, 0.0];
                let d = t[0] * normal[0] + t[1] * normal[1] + t[2] * normal[2];
                normalize([
                    t[0] - normal[0] * d,
                    t[1] - normal[1] * d,
                    t[2] - normal[2] * d,
                ])
            };
            vertex_data.extend_from_slice(&pos);
            vertex_data.extend_from_slice(&normal);
            vertex_data.extend_from_slice(&tangent);
            vertex_data.extend_from_slice(&[u, v]);
            uv2.push([u, v]);
            for k in 0..3 {
                min[k] = min[k].min(pos[k]);
                max[k] = max[k].max(pos[k]);
            }
        }
    }
    // Index sets at full, half and quarter density over the same vertices.
    // A thinned set strides the vertex grid and always lands on the chunk's
    // far edge, so neighbouring chunks at different densities share the edge
    // vertices (cracks can still open along the edge where heights differ —
    // the usual chunk-LOD trade-off, hidden by the heightfield's continuity
    // at the distances the thinner sets are chosen).
    let mut index_lods = Vec::new();
    for stride in [1usize, 2, 4] {
        if stride > 1 && (x_cells < stride * 2 || z_cells < stride * 2) {
            break;
        }
        let xs = strided_axis(x_cells, stride);
        let zs = strided_axis(z_cells, stride);
        let mut indices = Vec::with_capacity((xs.len() - 1) * (zs.len() - 1) * 6);
        for zi in 0..zs.len() - 1 {
            for xi in 0..xs.len() - 1 {
                let i0 = (zs[zi] * width + xs[xi]) as u32;
                let i1 = (zs[zi] * width + xs[xi + 1]) as u32;
                let i2 = (zs[zi + 1] * width + xs[xi]) as u32;
                let i3 = (zs[zi + 1] * width + xs[xi + 1]) as u32;
                // Same winding as the render core's plane: CCW from +Y.
                indices.extend_from_slice(&[i0, i2, i3, i0, i3, i1]);
            }
        }
        if !indices.is_empty() {
            index_lods.push(indices);
        }
    }
    let local_center = [
        (min[0] + max[0]) * 0.5,
        (min[1] + max[1]) * 0.5,
        (min[2] + max[2]) * 0.5,
    ];
    let local_radius = length([
        (max[0] - min[0]) * 0.5,
        (max[1] - min[1]) * 0.5,
        (max[2] - min[2]) * 0.5,
    ]);
    TerrainChunk {
        vertex_count: (width * height) as u32,
        vertex_data,
        uv2,
        index_lods,
        center: terrain.transform.transform_point(local_center),
        radius: local_radius * max_axis_scale,
    }
}

/// Grid offsets `0, stride, 2*stride, ..., cells` (the far edge included).
fn strided_axis(cells: usize, stride: usize) -> Vec<usize> {
    let mut axis: Vec<usize> = (0..=cells).step_by(stride).collect();
    if *axis.last().unwrap_or(&0) != cells {
        axis.push(cells);
    }
    axis
}

/// Which index set of a chunk a camera at `eye` draws: full density while
/// the chunk fills a good part of the screen, thinning with distance.
/// `proj_y = 1 / tan(fov_y / 2)`, as in [`super::components::screen_fraction`].
pub fn chunk_lod(
    center: [f32; 3],
    radius: f32,
    lod_count: usize,
    eye: [f32; 3],
    proj_y: f32,
) -> usize {
    let fraction = super::components::screen_fraction(center, radius, eye, proj_y);
    let wanted = if fraction >= 0.35 {
        0
    } else if fraction >= 0.08 {
        1
    } else {
        2
    };
    wanted.min(lod_count.saturating_sub(1))
}

/// The terrain-local matrix of one tree instance: positioned on the surface
/// at its normalised coordinates, yawed, and scaled. The renderer folds the
/// terrain transform and the prototype part transform around it.
pub fn tree_instance_matrix(terrain: &Terrain, instance: &TerrainTreeInstance) -> Mat4 {
    let size = terrain.heightmap.size();
    let position = [
        instance.position[0].clamp(0.0, 1.0) * size[0],
        // The authored y is the normalised height at placement; sampling the
        // heightmap instead keeps trees glued to the drawn surface even when
        // the two disagree slightly.
        terrain
            .heightmap
            .sample_uv(instance.position[0], instance.position[2])
            * size[1],
        instance.position[2].clamp(0.0, 1.0) * size[2],
    ];
    let (sin, cos) = (instance.rotation * 0.5).sin_cos();
    Mat4::from_trs(
        position,
        [0.0, sin, 0.0, cos],
        [
            instance.width_scale.max(0.0),
            instance.height_scale.max(0.0),
            instance.width_scale.max(0.0),
        ],
    )
}

/// The surface normal at normalised terrain coordinates, in terrain-local
/// space (for detail placement and slope checks).
pub fn surface_normal(terrain: &Terrain, u: f32, v: f32) -> [f32; 3] {
    let map = &terrain.heightmap;
    if map.resolution < 2 {
        return [0.0, 1.0, 0.0];
    }
    let steps = (map.resolution - 1) as f32;
    let x = (u.clamp(0.0, 1.0) * steps).round() as i32;
    let z = (v.clamp(0.0, 1.0) * steps).round() as i32;
    let size = map.size();
    let dhdx =
        (map.sample(x + 1, z) - map.sample(x - 1, z)) * size[1] / (2.0 * map.scale[0].max(1e-6));
    let dhdz =
        (map.sample(x, z + 1) - map.sample(x, z - 1)) * size[1] / (2.0 * map.scale[2].max(1e-6));
    // cross of the z-tangent with the x-tangent points up.
    normalize(cross([0.0, dhdz, 1.0], [1.0, dhdx, 0.0]))
}

/// One evaluated detail (grass) instance, in terrain-local space, ready
/// for the renderer to instance. `random01` is the instance's stable
/// density-threshold value: a quality tier that draws a fraction of the
/// painted density keeps the instances below that fraction, so thinning
/// is spatially even instead of clumping at one corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DetailInstance {
    /// Terrain-local position on the surface.
    pub position: [f32; 3],
    /// Index into [`Terrain::detail_prototypes`].
    pub prototype: usize,
    /// Quad/mesh width in terrain-local units.
    pub width: f32,
    /// Quad/mesh height in terrain-local units.
    pub height: f32,
    /// Yaw in radians (crossed-quad and mesh details; billboards ignore
    /// it and face the camera).
    pub rotation: f32,
    /// Healthy/dry colour mix at this spot, linear RGBA.
    pub color: [f32; 4],
    /// Stable per-instance value in `0..1` for density thinning.
    pub random01: f32,
}

/// The most instances one painted cell may spawn, whatever density byte
/// it carries: bounds a corrupt or extreme paint job.
pub const MAX_DETAIL_PER_CELL: u32 = 16;

/// A splitmix64 hash of a few integers, as a value in `0..1`. Detail
/// placement is a pure function of the painted data, so every frame (and
/// every machine) grows the same grass.
fn detail_hash(seed: u64) -> f32 {
    let mut z = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 24) as f32
}

fn detail_seed(layer: usize, x: u32, z: u32, ordinal: u32, salt: u64) -> u64 {
    ((layer as u64) << 56)
        ^ ((x as u64) << 32)
        ^ ((z as u64) << 12)
        ^ (ordinal as u64)
        ^ salt.wrapping_mul(0x2545_f491_4f6c_dd1d)
}

/// The healthy/dry mix at normalised terrain coordinates: smooth value
/// noise at the prototype's `noise_spread` scale, so dry patches form
/// instead of per-instance salt-and-pepper.
fn detail_color(prototype: &TerrainDetailPrototype, u: f32, v: f32) -> [f32; 4] {
    let spread = prototype.noise_spread.abs().max(0.01);
    let (x, z) = (u / spread, v / spread);
    let (x0, z0) = (x.floor(), z.floor());
    let (fx, fz) = (x - x0, z - z0);
    let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
    let corner = |cx: f32, cz: f32| {
        detail_hash(detail_seed(
            0,
            cx as i32 as u32,
            cz as i32 as u32,
            0,
            0xC010,
        ))
    };
    let noise = {
        let a = corner(x0, z0);
        let b = corner(x0 + 1.0, z0);
        let c = corner(x0, z0 + 1.0);
        let d = corner(x0 + 1.0, z0 + 1.0);
        let (sx, sz) = (smooth(fx), smooth(fz));
        (a * (1.0 - sx) + b * sx) * (1.0 - sz) + (c * (1.0 - sx) + d * sx) * sz
    };
    let mut color = [0.0; 4];
    for k in 0..4 {
        color[k] = prototype.healthy_color[k] * (1.0 - noise) + prototype.dry_color[k] * noise;
    }
    color
}

/// Evaluate a terrain's painted detail into drawable instances:
/// density-grid cells spawn their painted count (scaled by the terrain
/// and prototype density factors, capped per cell), jittered inside the
/// cell with hashed size/rotation/colour, and explicit instances place
/// as authored. At most `max_instances` come out (0 = no cap): when the
/// paint job exceeds the cap, instances thin by their stable
/// [`DetailInstance::random01`] so the survivors stay evenly spread.
/// The renderer applies the quality tier's density/distance thinning on
/// top of this list per frame.
pub fn build_detail_instances(terrain: &Terrain, max_instances: usize) -> Vec<DetailInstance> {
    if !terrain.has_detail() {
        return Vec::new();
    }
    let size = terrain.heightmap.size();
    let mut out: Vec<DetailInstance> = Vec::new();
    let place = |out: &mut Vec<DetailInstance>,
                 prototype_index: usize,
                 u: f32,
                 v: f32,
                 scale: f32,
                 tint: [f32; 4],
                 seed: u64| {
        let Some(prototype) = terrain.detail_prototypes.get(prototype_index) else {
            return;
        };
        let size_t = detail_hash(seed ^ 0x512E);
        let width = (prototype.min_width
            + (prototype.max_width - prototype.min_width).abs() * size_t)
            * scale;
        let height = (prototype.min_height
            + (prototype.max_height - prototype.min_height).abs() * detail_hash(seed ^ 0xBE17))
            * scale;
        let mut color = detail_color(prototype, u, v);
        for k in 0..4 {
            color[k] *= tint[k];
        }
        out.push(DetailInstance {
            position: [
                u.clamp(0.0, 1.0) * size[0],
                terrain.heightmap.sample_uv(u, v) * size[1],
                v.clamp(0.0, 1.0) * size[2],
            ],
            prototype: prototype_index,
            width: width.max(0.0),
            height: height.max(0.0),
            rotation: detail_hash(seed ^ 0x807A) * std::f32::consts::TAU,
            color,
            random01: detail_hash(seed ^ 0x9A11),
        });
    };

    for layer in &terrain.detail_layers {
        if !layer.is_usable() {
            continue;
        }
        let Some(prototype) = terrain.detail_prototypes.get(layer.prototype) else {
            continue;
        };
        let density_scale = (terrain.detail_density * prototype.density).max(0.0);
        let res = layer.resolution;
        for z in 0..res {
            for x in 0..res {
                let painted = layer.densities[(z * res + x) as usize] as u32;
                if painted == 0 {
                    continue;
                }
                // Density scaling with stochastic rounding, so a 0.5
                // scale halves sparse paint instead of erasing it.
                let scaled = painted as f32 * density_scale;
                let mut count = scaled.floor() as u32;
                if detail_hash(detail_seed(layer.prototype, x, z, 0, 0xDE15)) < scaled.fract() {
                    count += 1;
                }
                let count = count.min(MAX_DETAIL_PER_CELL);
                for ordinal in 0..count {
                    let seed = detail_seed(layer.prototype, x, z, ordinal, 0);
                    let ju = detail_hash(seed ^ 0x1111);
                    let jv = detail_hash(seed ^ 0x2222);
                    let u = (x as f32 + ju) / res as f32;
                    let v = (z as f32 + jv) / res as f32;
                    place(&mut out, layer.prototype, u, v, 1.0, [1.0; 4], seed);
                }
            }
        }
    }
    for (index, instance) in terrain.detail_instances.iter().enumerate() {
        let seed = detail_seed(instance.prototype, index as u32, 0, 0, 0xE991);
        place(
            &mut out,
            instance.prototype,
            instance.position[0],
            instance.position[2],
            instance.scale.max(0.0),
            instance.color,
            seed,
        );
    }

    if max_instances > 0 && out.len() > max_instances {
        let keep = max_instances as f32 / out.len() as f32;
        out.retain(|instance| instance.random01 < keep);
        out.truncate(max_instances);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        build_detail_instances, build_terrain, chunk_lod, surface_normal, terrain_step,
        tree_instance_matrix,
    };
    use unity_render_core::world::{
        Terrain, TerrainDetailInstance, TerrainDetailLayer, TerrainDetailPrototype,
        TerrainHeightmap, TerrainTreeInstance,
    };

    fn make_terrain(resolution: u32) -> Terrain {
        let heights = (0..resolution * resolution)
            .map(|i| {
                let x = (i % resolution) as f32 / (resolution - 1) as f32;
                let z = (i / resolution) as f32 / (resolution - 1) as f32;
                x * 0.5 + z * 0.5
            })
            .collect();
        Terrain {
            heightmap: TerrainHeightmap {
                resolution,
                scale: [1.0, 10.0, 1.0],
                heights,
            },
            ..Default::default()
        }
    }

    #[test]
    fn step_follows_the_resolution_cap() {
        assert_eq!(terrain_step(513, 0), 1);
        assert_eq!(terrain_step(513, 1025), 1);
        assert_eq!(terrain_step(513, 257), 2);
        assert_eq!(terrain_step(513, 129), 4);
        assert_eq!(terrain_step(1025, 129), 8);
        assert_eq!(terrain_step(33, 129), 1);
    }

    #[test]
    fn mesh_covers_the_surface_with_upward_normals() {
        let terrain = make_terrain(65);
        let mesh = build_terrain(&terrain, 0);
        assert_eq!(mesh.step, 1);
        assert_eq!(mesh.chunks.len(), 1, "64 cells fit one chunk");
        let chunk = &mesh.chunks[0];
        assert_eq!(chunk.vertex_count, 65 * 65);
        assert_eq!(chunk.index_lods.len(), 3);
        assert_eq!(chunk.index_lods[0].len(), 64 * 64 * 6);
        assert_eq!(chunk.index_lods[1].len(), 32 * 32 * 6);
        assert_eq!(chunk.index_lods[2].len(), 16 * 16 * 6);
        // Corner vertices sit on the surface corners.
        let v = &chunk.vertex_data;
        assert_eq!(&v[0..3], &[0.0, 0.0, 0.0]);
        let last = (chunk.vertex_count as usize - 1) * 11;
        assert_eq!(&v[last..last + 3], &[64.0, 10.0, 64.0]);
        // The ramp rises toward +x/+z, so normals tilt toward -x/-z and up.
        let n = &v[3..6];
        assert!(n[0] < 0.0 && n[1] > 0.0 && n[2] < 0.0, "normal {n:?}");
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        assert!((len - 1.0).abs() < 1e-5);
        // UVs are the normalised terrain coordinates.
        assert_eq!(&v[9..11], &[0.0, 0.0]);
        assert_eq!(chunk.uv2[chunk.uv2.len() - 1], [1.0, 1.0]);
    }

    #[test]
    fn capped_resolution_thins_and_chunks_tile() {
        let terrain = make_terrain(513);
        let mesh = build_terrain(&terrain, 129);
        assert_eq!(mesh.step, 4);
        // 128 sampled cells per side -> 2x2 chunks of 64.
        assert_eq!(mesh.chunks.len(), 4);
        assert_eq!(mesh.triangle_count(), 128 * 128 * 2);
        // A resolution the step does not divide still reaches the far edge.
        let odd_terrain = make_terrain(100);
        let odd = build_terrain(&odd_terrain, 33);
        assert_eq!(odd.step, 4);
        let max_x = odd
            .chunks
            .iter()
            .flat_map(|c| c.vertex_data.chunks(11).map(|v| v[0]))
            .fold(0.0f32, f32::max);
        assert_eq!(max_x, 99.0);
        // An unusable heightmap builds nothing.
        assert!(build_terrain(&Terrain::default(), 0).is_empty());
    }

    #[test]
    fn chunk_lod_thins_with_distance() {
        let terrain = make_terrain(65);
        let mesh = build_terrain(&terrain, 0);
        let chunk = &mesh.chunks[0];
        assert_eq!(
            chunk_lod(chunk.center, chunk.radius, 3, chunk.center, 2.4),
            0,
            "inside the chunk"
        );
        let far = [chunk.center[0], chunk.center[1] + 5000.0, chunk.center[2]];
        assert_eq!(chunk_lod(chunk.center, chunk.radius, 3, far, 2.4), 2);
    }

    #[test]
    fn trees_sit_on_the_surface_and_normals_agree() {
        let terrain = make_terrain(65);
        let instance = TerrainTreeInstance {
            position: [0.5, 0.0, 0.5],
            rotation: std::f32::consts::FRAC_PI_2,
            width_scale: 2.0,
            height_scale: 3.0,
            ..Default::default()
        };
        let matrix = tree_instance_matrix(&terrain, &instance);
        // Centre of the ramp: height 0.5 of the 10-unit range.
        assert_eq!(matrix.transform_point([0.0, 0.0, 0.0]), [32.0, 5.0, 32.0]);
        // Yawed 90 degrees and scaled: +x local maps to -z world, scaled by width.
        let tip = matrix.transform_point([1.0, 1.0, 0.0]);
        assert!((tip[0] - 32.0).abs() < 1e-4, "tip {tip:?}");
        assert!((tip[1] - 8.0).abs() < 1e-4, "tip {tip:?}");
        assert!((tip[2] - 30.0).abs() < 1e-4, "tip {tip:?}");
        let normal = surface_normal(&terrain, 0.5, 0.5);
        assert!(normal[0] < 0.0 && normal[1] > 0.0 && normal[2] < 0.0);
    }

    #[test]
    fn detail_density_spawns_jittered_instances_deterministically() {
        let mut terrain = make_terrain(17);
        terrain.detail_prototypes.push(TerrainDetailPrototype {
            min_width: 0.5,
            max_width: 1.0,
            min_height: 0.5,
            max_height: 1.5,
            healthy_color: [0.0, 1.0, 0.0, 1.0],
            dry_color: [1.0, 1.0, 0.0, 1.0],
            ..Default::default()
        });
        // 4x4 grid: one cell painted with 3, one with 1, the rest empty.
        let mut densities = vec![0u8; 16];
        densities[5] = 3;
        densities[10] = 1;
        terrain.detail_layers.push(TerrainDetailLayer {
            prototype: 0,
            resolution: 4,
            densities,
        });
        let instances = build_detail_instances(&terrain, 0);
        assert_eq!(instances.len(), 4);
        // Deterministic: the same paint grows the same grass.
        assert_eq!(instances, build_detail_instances(&terrain, 0));
        for instance in &instances {
            assert!(instance.width >= 0.5 && instance.width <= 1.0);
            assert!(instance.height >= 0.5 && instance.height <= 1.5);
            assert!(instance.random01 >= 0.0 && instance.random01 < 1.0);
            // On the surface: y is the heightmap height there.
            let u = instance.position[0] / 16.0;
            let v = instance.position[2] / 16.0;
            let expected = terrain.heightmap.sample_uv(u, v) * 10.0;
            assert!((instance.position[1] - expected).abs() < 1e-4);
        }
        // The cap thins evenly instead of truncating a corner.
        let capped = build_detail_instances(&terrain, 2);
        assert!(capped.len() <= 2 && !capped.is_empty());

        // Explicit instances place as authored, scaled.
        terrain.detail_layers.clear();
        terrain.detail_instances.push(TerrainDetailInstance {
            position: [0.5, 0.0, 0.25],
            scale: 2.0,
            ..Default::default()
        });
        let instances = build_detail_instances(&terrain, 0);
        assert_eq!(instances.len(), 1);
        assert_eq!(instances[0].position[0], 8.0);
        assert_eq!(instances[0].position[2], 4.0);
        assert!(instances[0].width >= 1.0 && instances[0].width <= 2.0);

        // No paint, no grass.
        terrain.detail_instances.clear();
        assert!(build_detail_instances(&terrain, 0).is_empty());
    }
}
