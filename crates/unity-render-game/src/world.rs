//! The procedural arena: floor, perimeter walls and obstacles as shared static geometry, plus one uniquely-identified dynamic mesh per orb, enemy and player so the game can move each of them every frame through [`unity_render_gpu::GpuScene`].

use unity_render_core::math::Mat4;
use unity_render_core::model::{Material, RenderMesh, RenderScene};
use unity_render_core::primitives::{self, Primitive};

/// Half-width of the square arena in world units; the floor spans `[-HALF,+HALF]` on XZ.
pub const ARENA_HALF: f32 = 20.0;

/// Height of a capsule actor's centre above the ground plane.
pub const ACTOR_HEIGHT: f32 = 1.0;

/// A dynamic object the game repositions every frame: the unique geometry id its single instance was uploaded under, where it starts and a per-object phase for bobbing.
#[derive(Clone, Copy)]
pub struct DynamicObject {
    pub geometry_id: u64,
    pub home: [f32; 3],
    pub phase: f32,
}

/// Handles into a built world: the dynamic objects and which player representation to drive (a static capsule by geometry id, or an appended animated avatar at skinned ordinal 0).
pub struct Handles {
    pub orbs: Vec<DynamicObject>,
    pub enemies: Vec<DynamicObject>,
    pub player_geo: u64,
    pub player_skinned: bool,
}

/// Deterministic xorshift64 so a seed always builds the same arena (reproducible runs and tests).
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// A float in `[lo, hi)`.
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        let unit = self.next_u64() as f64 / u64::MAX as f64;
        lo + unit as f32 * (hi - lo)
    }
}

fn mat(
    color: [f32; 4],
    emission: [f32; 4],
    unlit: bool,
    metallic: f32,
    smoothness: f32,
) -> Material {
    Material {
        color,
        emission_color: emission,
        unlit,
        metallic,
        smoothness,
        ..Default::default()
    }
}

/// Build one match's arena and return it together with the handles used to move its dynamic parts.
///
/// Static decor (floor, walls, obstacles) shares the primitives' built-in geometry ids so it batches into a few instanced draws; every orb, enemy and the default capsule player get a fresh unique id from a counter above the sentinel namespace so each is a dedicated single-instance batch the game can address by id.
pub fn build(seed: u64) -> (RenderScene, Handles) {
    let mut rng = Rng(seed | 1);
    let mut scene = RenderScene {
        name: "orb-runner".to_string(),
        ..Default::default()
    };

    // Materials, in the order the meshes below reference them.
    let floor_mat = scene.materials.len();
    scene.materials.push(mat(
        [0.16, 0.17, 0.20, 1.0],
        [0.0, 0.0, 0.0, 1.0],
        false,
        0.0,
        0.35,
    ));
    let wall_mat = scene.materials.len();
    scene.materials.push(mat(
        [0.10, 0.11, 0.14, 1.0],
        [0.0, 0.0, 0.0, 1.0],
        false,
        0.0,
        0.25,
    ));
    let obs_mat = scene.materials.len();
    scene.materials.push(mat(
        [0.24, 0.22, 0.30, 1.0],
        [0.0, 0.0, 0.0, 1.0],
        false,
        0.1,
        0.4,
    ));
    let orb_mat = scene.materials.len();
    scene.materials.push(mat(
        [1.0, 0.85, 0.25, 1.0],
        [1.0, 0.8, 0.2, 1.0],
        true,
        0.0,
        1.0,
    ));
    let enemy_mat = scene.materials.len();
    scene.materials.push(mat(
        [0.85, 0.15, 0.35, 1.0],
        [0.6, 0.05, 0.15, 1.0],
        true,
        0.2,
        0.6,
    ));
    let player_mat = scene.materials.len();
    scene.materials.push(mat(
        [0.25, 0.75, 1.0, 1.0],
        [0.1, 0.4, 0.7, 1.0],
        true,
        0.3,
        0.7,
    ));

    let mut static_meshes: Vec<RenderMesh> = Vec::new();
    let mut dynamic_meshes: Vec<RenderMesh> = Vec::new();
    // Ids for dynamic objects start above the primitive sentinel namespace so they never collide with shared geometry.
    let mut next_id: u64 = 1u64 << 48;

    // Floor: one Plane scaled to cover the arena.
    static_meshes.push(primitives::make_mesh(
        Primitive::Plane,
        floor_mat,
        Mat4::from_trs(
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
            [ARENA_HALF / 5.0, 1.0, ARENA_HALF / 5.0],
        ),
    ));

    // Perimeter walls: four cubes around the border.
    let wall_h = 3.0;
    for (cx, cz, sx, sz) in [
        (0.0, -ARENA_HALF - 0.5, ARENA_HALF + 1.0, 1.0),
        (0.0, ARENA_HALF + 0.5, ARENA_HALF + 1.0, 1.0),
        (-ARENA_HALF - 0.5, 0.0, 1.0, ARENA_HALF + 1.0),
        (ARENA_HALF + 0.5, 0.0, 1.0, ARENA_HALF + 1.0),
    ] {
        static_meshes.push(primitives::make_mesh(
            Primitive::Cube,
            wall_mat,
            Mat4::from_trs(
                [cx, wall_h / 2.0, cz],
                [0.0, 0.0, 0.0, 1.0],
                [sx, wall_h, sz],
            ),
        ));
    }

    // Obstacles: scattered cubes and cylinders inside the arena.
    for _ in 0..12 {
        let x = rng.range(-ARENA_HALF + 4.0, ARENA_HALF - 4.0);
        let z = rng.range(-ARENA_HALF + 4.0, ARENA_HALF - 4.0);
        if x * x + z * z < 16.0 {
            continue; // keep the spawn centre clear
        }
        let kind = if rng.next_u64().is_multiple_of(2) {
            Primitive::Cube
        } else {
            Primitive::Cylinder
        };
        let h = rng.range(2.0, 5.0);
        let r = rng.range(0.8, 1.6);
        static_meshes.push(primitives::make_mesh(
            kind,
            obs_mat,
            Mat4::from_trs(
                [x, h / 2.0, z],
                [0.0, rng.range(0.0, std::f32::consts::PI), 0.0, 1.0],
                [r, h / 2.0, r],
            ),
        ));
    }

    // Orbs: glowing spheres to collect.
    let mut orbs = Vec::new();
    for _ in 0..12 {
        let x = rng.range(-ARENA_HALF + 3.0, ARENA_HALF - 3.0);
        let z = rng.range(-ARENA_HALF + 3.0, ARENA_HALF - 3.0);
        let id = next_id;
        next_id += 1;
        let mut mesh = primitives::make_mesh(
            Primitive::Sphere,
            orb_mat,
            Mat4::from_trs(
                [x, ACTOR_HEIGHT + 0.4, z],
                [0.0, 0.0, 0.0, 1.0],
                [0.6, 0.6, 0.6],
            ),
        );
        mesh.geometry_id = Some(id);
        dynamic_meshes.push(mesh);
        orbs.push(DynamicObject {
            geometry_id: id,
            home: [x, ACTOR_HEIGHT + 0.4, z],
            phase: rng.range(0.0, std::f32::consts::TAU),
        });
    }

    // Enemies: chasing capsules placed around the edges.
    let mut enemies = Vec::new();
    for i in 0..4 {
        let angle = (i as f32) * std::f32::consts::FRAC_PI_2 + 0.4;
        let x = angle.cos() * (ARENA_HALF - 5.0);
        let z = angle.sin() * (ARENA_HALF - 5.0);
        let id = next_id;
        next_id += 1;
        let mut mesh = primitives::make_mesh(
            Primitive::Capsule,
            enemy_mat,
            Mat4::from_trs([x, ACTOR_HEIGHT, z], [0.0, 0.0, 0.0, 1.0], [0.8, 1.6, 0.8]),
        );
        mesh.geometry_id = Some(id);
        dynamic_meshes.push(mesh);
        enemies.push(DynamicObject {
            geometry_id: id,
            home: [x, ACTOR_HEIGHT, z],
            phase: rng.range(0.0, std::f32::consts::TAU),
        });
    }

    // Player: a capsule at the centre by default; an animated avatar can replace it later.
    let player_geo = next_id;
    let mut player = primitives::make_mesh(
        Primitive::Capsule,
        player_mat,
        Mat4::from_trs(
            [0.0, ACTOR_HEIGHT, 0.0],
            [0.0, 0.0, 0.0, 1.0],
            [0.8, 1.6, 0.8],
        ),
    );
    player.geometry_id = Some(player_geo);
    dynamic_meshes.push(player);

    scene.meshes.extend(static_meshes);
    scene.meshes.extend(dynamic_meshes);

    (
        scene,
        Handles {
            orbs,
            enemies,
            player_geo,
            player_skinned: false,
        },
    )
}
