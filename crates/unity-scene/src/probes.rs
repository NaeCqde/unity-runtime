//! Probe evaluation: choosing a reflection probe for an object and interpolating baked
//! light-probe spherical harmonics at a point.
//!
//! This is the per-object CPU half of probe sampling, in the evaluation layer where the
//! rest of the per-frame work lives: the renderer asks here which reflection probe an
//! object samples and what SH coefficients a dynamic object carries, uploads those answers
//! (a bind group index and seven packed `vec4`s per instance), and the shaders only do the
//! final per-fragment polynomial / cubemap fetch. The data itself — probe boxes, cubemaps,
//! positions, coefficients, tetrahedra — is [`unity_render_core::world`]'s.
//!
//! Behind the crate's `world` feature, which is also what turns the data model on in
//! `unity-render-core`; a build that only draws avatars never compiles this.

use unity_render_core::world::{CubeTexture, LightProbes, ReflectionProbe};

/// The reflection probe an object at `point` samples: among usable probes (a decoded
/// cubemap) whose influence box contains the point, the highest importance wins, then the
/// smallest box (the most local capture), then the nearest centre. When no box contains
/// the point, the nearest probe still within its blend distance of the point applies;
/// beyond every blend distance there is no probe and the caller keeps its analytic
/// environment term, as Unity falls back to the skybox.
pub fn select_reflection_probe(
    probes: &[ReflectionProbe],
    cubemaps: &[CubeTexture],
    point: [f32; 3],
) -> Option<usize> {
    let usable = probes
        .iter()
        .enumerate()
        .filter(|(_, p)| p.is_usable(cubemaps));
    let containing: Vec<(usize, &ReflectionProbe)> =
        usable.clone().filter(|(_, p)| p.contains(point)).collect();
    if !containing.is_empty() {
        return containing
            .into_iter()
            .min_by(|(_, a), (_, b)| {
                b.importance
                    .cmp(&a.importance)
                    .then_with(|| a.box_volume().total_cmp(&b.box_volume()))
                    .then_with(|| {
                        distance2(a.box_center(), point)
                            .total_cmp(&distance2(b.box_center(), point))
                    })
            })
            .map(|(i, _)| i);
    }
    usable
        .filter(|(_, p)| p.distance_to_box(point) <= p.blend_distance.max(0.0))
        .min_by(|(_, a), (_, b)| {
            b.importance.cmp(&a.importance).then_with(|| {
                a.distance_to_box(point)
                    .total_cmp(&b.distance_to_box(point))
            })
        })
        .map(|(i, _)| i)
}

/// The light-probe SH coefficients at `point`: barycentric interpolation inside the
/// tetrahedron containing the point when the tetrahedralization covers it, otherwise the
/// nearest probe's coefficients (Unity's outside-the-hull behaviour is hull-ray based;
/// nearest is the documented fallback here). `None` when there are no usable probes.
pub fn sample_light_probes(probes: &LightProbes, point: [f32; 3]) -> Option<[f32; 27]> {
    let count = probes.len();
    if count == 0 {
        return None;
    }
    for tetra in &probes.tetrahedra {
        let idx = tetra.map(|i| i as usize);
        if idx.iter().any(|&i| i >= count) {
            continue;
        }
        let corners = idx.map(|i| probes.positions[i]);
        if let Some(weights) = barycentric(corners, point) {
            if weights.iter().all(|&w| w >= -1e-4) {
                let mut sh = [0.0f32; 27];
                for (k, &i) in idx.iter().enumerate() {
                    let w = weights[k].max(0.0);
                    for (slot, &c) in sh.iter_mut().zip(probes.coefficients[i].iter()) {
                        *slot += w * c;
                    }
                }
                return Some(sh);
            }
        }
    }
    let nearest = (0..count).min_by(|&a, &b| {
        distance2(probes.positions[a], point).total_cmp(&distance2(probes.positions[b], point))
    })?;
    Some(probes.coefficients[nearest])
}

/// Barycentric weights of `point` in the tetrahedron `corners`, or `None` for a degenerate
/// (zero-volume) cell. Weights sum to one; a point inside the cell has all weights in
/// `0..=1`.
fn barycentric(corners: [[f32; 3]; 4], point: [f32; 3]) -> Option<[f32; 4]> {
    let [a, b, c, d] = corners;
    let e0 = sub(b, a);
    let e1 = sub(c, a);
    let e2 = sub(d, a);
    let rhs = sub(point, a);
    // Solve [e0 e1 e2] * (w1, w2, w3) = rhs by Cramer's rule.
    let det = dot(e0, cross(e1, e2));
    if det.abs() < 1e-12 {
        return None;
    }
    let w1 = dot(rhs, cross(e1, e2)) / det;
    let w2 = dot(e0, cross(rhs, e2)) / det;
    let w3 = dot(e0, cross(e1, rhs)) / det;
    Some([1.0 - w1 - w2 - w3, w1, w2, w3])
}

/// Pack raw SH coefficients into the seven `vec4`s the shaders evaluate (Unity's
/// `unity_SHAr` … `unity_SHC` layout): three L0/L1 records, three L2 records and the
/// final L2 term, whose `w` carries the enabled flag (1 here; the all-zero dummy record
/// a probe-less object uploads reads as disabled).
///
/// The basis constants are folded in here, on the CPU, so the fragment shader is the
/// plain polynomial `dot(shA, (n, 1)) + dot(shB, n.xyzz * n.yzzx) + shC * (n.x² − n.y²)`
/// per channel — the same evaluation [`evaluate_sh`] performs.
pub fn pack_sh(sh: &[f32; 27]) -> [[f32; 4]; 7] {
    // Real-SH basis normalisation: Y0, Y1, Y2 (xy/yz/xz), Y2 (3z²−1), Y2 (x²−y²).
    const K0: f32 = 0.282_095;
    const K1: f32 = 0.488_603;
    const K2: f32 = 1.092_548;
    const K3: f32 = 0.315_392;
    const K4: f32 = 0.546_274;
    let channel = |ch: usize| -> ([f32; 4], [f32; 4], f32) {
        let c = &sh[ch * 9..ch * 9 + 9];
        // Coefficient order: L0, L1 (y, z, x), L2 (xy, yz, 3z²−1, xz, x²−y²). The L1
        // basis carries Condon–Shortley signs (−y, +z, −x), as do the yz/xz L2 terms.
        let a = [-K1 * c[3], -K1 * c[1], K1 * c[2], K0 * c[0] - K3 * c[6]];
        let b = [K2 * c[4], -K2 * c[5], 3.0 * K3 * c[6], -K2 * c[7]];
        (a, b, K4 * c[8])
    };
    let (ar, br, cr) = channel(0);
    let (ag, bg, cg) = channel(1);
    let (ab, bb, cb) = channel(2);
    [ar, ag, ab, br, bg, bb, [cr, cg, cb, 1.0]]
}

/// The packed record for an object with no light probe: all zero, enabled flag off, so
/// the shaders keep their analytic ambient term.
pub fn no_light_probe() -> [[f32; 4]; 7] {
    [[0.0; 4]; 7]
}

/// Evaluate SH coefficients as irradiance for a unit `normal`, in the same units the
/// shaders produce (a uniform white environment baked into the coefficients evaluates to
/// 1). The CPU twin of the fragment polynomial, for tests and for callers that shade on
/// the CPU.
pub fn evaluate_sh(sh: &[f32; 27], normal: [f32; 3]) -> [f32; 3] {
    let packed = pack_sh(sh);
    let n = normal;
    let vb = [n[0] * n[1], n[1] * n[2], n[2] * n[2], n[2] * n[0]];
    let vc = n[0] * n[0] - n[1] * n[1];
    let mut out = [0.0f32; 3];
    for ch in 0..3 {
        let a = packed[ch];
        let b = packed[3 + ch];
        out[ch] = a[0] * n[0]
            + a[1] * n[1]
            + a[2] * n[2]
            + a[3]
            + b[0] * vb[0]
            + b[1] * vb[1]
            + b[2] * vb[2]
            + b[3] * vb[3]
            + packed[6][ch] * vc;
    }
    out
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn distance2(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = sub(a, b);
    dot(d, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cubemap() -> CubeTexture {
        CubeTexture {
            size: 1,
            data: vec![255; 24],
            srgb: true,
            name: "probe".into(),
        }
    }

    fn probe(position: [f32; 3], size: f32, importance: i32) -> ReflectionProbe {
        ReflectionProbe {
            position,
            box_size: [size; 3],
            importance,
            cubemap: Some(0),
            ..Default::default()
        }
    }

    #[test]
    fn selection_prefers_importance_then_the_smallest_containing_box() {
        let cubemaps = vec![cubemap()];
        let probes = vec![
            probe([0.0; 3], 40.0, 0),
            probe([0.0; 3], 10.0, 0),
            probe([0.0; 3], 20.0, 5),
        ];
        // Highest importance wins even over a smaller box.
        assert_eq!(
            select_reflection_probe(&probes, &cubemaps, [0.0; 3]),
            Some(2)
        );
        // Equal importance: the most local (smallest) containing box.
        let probes = vec![probe([0.0; 3], 40.0, 0), probe([0.0; 3], 10.0, 0)];
        assert_eq!(
            select_reflection_probe(&probes, &cubemaps, [0.0; 3]),
            Some(1)
        );
        // Outside the small box but inside the large one: the large one.
        assert_eq!(
            select_reflection_probe(&probes, &cubemaps, [15.0, 0.0, 0.0]),
            Some(0)
        );
        // Outside every box and blend distance: no probe.
        assert_eq!(
            select_reflection_probe(&probes, &cubemaps, [100.0, 0.0, 0.0]),
            None
        );
        // Within blend distance of the large box: it applies again.
        let mut probes = probes;
        probes[0].blend_distance = 10.0;
        assert_eq!(
            select_reflection_probe(&probes, &cubemaps, [25.0, 0.0, 0.0]),
            Some(0)
        );
        // A probe without a decoded cubemap never wins.
        probes[0].cubemap = None;
        probes[1].cubemap = None;
        assert_eq!(select_reflection_probe(&probes, &cubemaps, [0.0; 3]), None);
    }

    fn light_probes() -> LightProbes {
        // A tetrahedron over the unit corner, each probe a distinct constant colour:
        // red at the origin, green/blue/white at the axis ends (L0 only, scaled so the
        // evaluated irradiance is the colour: c0 = colour / K0).
        let constant = |rgb: [f32; 3]| {
            let mut sh = [0.0f32; 27];
            for ch in 0..3 {
                sh[ch * 9] = rgb[ch] / 0.282_095;
            }
            sh
        };
        LightProbes {
            positions: vec![
                [0.0, 0.0, 0.0],
                [2.0, 0.0, 0.0],
                [0.0, 2.0, 0.0],
                [0.0, 0.0, 2.0],
            ],
            coefficients: vec![
                constant([1.0, 0.0, 0.0]),
                constant([0.0, 1.0, 0.0]),
                constant([0.0, 0.0, 1.0]),
                constant([1.0, 1.0, 1.0]),
            ],
            tetrahedra: vec![[0, 1, 2, 3]],
        }
    }

    #[test]
    fn sampling_interpolates_barycentrically_inside_a_tetrahedron() {
        let probes = light_probes();
        // The centroid averages all four probes equally.
        let sh = sample_light_probes(&probes, [0.5, 0.5, 0.5]).expect("sample");
        let rgb = evaluate_sh(&sh, [0.0, 1.0, 0.0]);
        assert!((rgb[0] - 0.5).abs() < 1e-4, "red {rgb:?}");
        assert!((rgb[1] - 0.5).abs() < 1e-4, "green {rgb:?}");
        assert!((rgb[2] - 0.5).abs() < 1e-4, "blue {rgb:?}");
        // A corner reproduces that probe exactly.
        let sh = sample_light_probes(&probes, [2.0, 0.0, 0.0]).expect("corner");
        let rgb = evaluate_sh(&sh, [0.0, 1.0, 0.0]);
        assert!(rgb[1] > 0.99 && rgb[0] < 0.01, "green corner {rgb:?}");
    }

    #[test]
    fn sampling_outside_the_hull_falls_back_to_the_nearest_probe() {
        let probes = light_probes();
        let sh = sample_light_probes(&probes, [10.0, 0.0, 0.0]).expect("outside");
        let rgb = evaluate_sh(&sh, [0.0, 1.0, 0.0]);
        assert!(rgb[1] > 0.99, "nearest is the green probe: {rgb:?}");
        // No tetrahedra at all: still nearest.
        let mut bare = light_probes();
        bare.tetrahedra.clear();
        let sh = sample_light_probes(&bare, [0.1, 0.0, 0.0]).expect("nearest");
        let rgb = evaluate_sh(&sh, [0.0, 1.0, 0.0]);
        assert!(rgb[0] > 0.99, "nearest is the red probe: {rgb:?}");
        // No probes: nothing.
        assert!(sample_light_probes(&LightProbes::default(), [0.0; 3]).is_none());
    }

    #[test]
    fn a_uniform_environment_evaluates_to_its_colour() {
        // Unity bakes a uniform radiance L into c0 = L * sqrt(4π) (the integral of Y0),
        // and the packed evaluation returns L for every normal.
        let mut sh = [0.0f32; 27];
        for ch in 0..3 {
            sh[ch * 9] = [0.8, 0.4, 0.2][ch] * (4.0 * std::f32::consts::PI).sqrt();
        }
        for n in [[0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]] {
            let rgb = evaluate_sh(&sh, n);
            assert!((rgb[0] - 0.8).abs() < 1e-4, "{n:?} -> {rgb:?}");
            assert!((rgb[1] - 0.4).abs() < 1e-4, "{n:?} -> {rgb:?}");
            assert!((rgb[2] - 0.2).abs() < 1e-4, "{n:?} -> {rgb:?}");
        }
        // The packed record carries the enabled flag; the dummy does not.
        assert_eq!(pack_sh(&sh)[6][3], 1.0);
        assert_eq!(no_light_probe()[6][3], 0.0);
    }

    #[test]
    fn a_directional_gradient_peaks_toward_its_direction() {
        // Light from above baked as an L1 gradient: coefficient for the y basis term.
        // A radiance distribution L(n) = max(n·up, 0)-ish has c1(y) negative under the
        // −y basis; evaluation must be brightest facing up, darkest facing down.
        let mut sh = [0.0f32; 27];
        for ch in 0..3 {
            sh[ch * 9] = 1.0 / 0.282_095 * 0.5;
            sh[ch * 9 + 1] = -1.0;
        }
        let up = evaluate_sh(&sh, [0.0, 1.0, 0.0])[0];
        let side = evaluate_sh(&sh, [1.0, 0.0, 0.0])[0];
        let down = evaluate_sh(&sh, [0.0, -1.0, 0.0])[0];
        assert!(up > side && side > down, "up {up} side {side} down {down}");
    }
}
