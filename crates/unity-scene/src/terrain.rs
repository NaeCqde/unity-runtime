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
use unity_render_core::world::{Terrain, TerrainTreeInstance};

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

#[cfg(test)]
mod tests {
    use super::{build_terrain, chunk_lod, surface_normal, terrain_step, tree_instance_matrix};
    use unity_render_core::world::{Terrain, TerrainHeightmap, TerrainTreeInstance};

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
}
