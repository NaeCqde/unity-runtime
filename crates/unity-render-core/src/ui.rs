//! GPU-free UI builders for both 2D screen-space overlays and 3D world-space UI panels.
//!
//! Two complementary UI workflows are supported, both excluded from foveated rendering:
//!
//! 1. **2D screen-space overlays ([`UiDrawList`])**: pixel-coordinate quads, outlines, textured
//!    sprites/glyphs and custom 2D meshes with scissor clipping. Rendered at native resolution
//!    either on top of the 3D scene (desktop HUD) or into a separate transparent texture (VR
//!    OpenXR `XrCompositionLayerQuad`).
//! 2. **3D world-space UI ([`make_world_panel`])**: standard [`RenderMesh`] quads tagged with
//!    [`RenderLayer::Ui`]. Rendered at native resolution after the (optionally foveated) world
//!    pass, with depth testing enabled against the world depth buffer so hands, avatars and
//!    geometry in front of the panel occlude it cleanly.

use crate::math::Mat4;
use crate::model::{Material, RenderLayer, RenderMesh, SubMesh, Surface};

/// Which texture a 2D UI draw command samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum UiTexture {
    /// Built-in 1×1 opaque white texture (tinted by vertex colour).
    #[default]
    White,
    /// A custom UI texture uploaded via `Renderer::upload_ui_texture`.
    Custom(u32),
    /// A texture already uploaded with the active scene (index into `RenderScene::textures`).
    Scene(usize),
}

/// One 2D screen-space UI vertex in pixel coordinates (`(0, 0)` top-left, `(width, height)`
/// bottom-right) with UV coordinates and linear RGBA colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiVertex {
    /// Pixel coordinates on the target surface.
    pub position: [f32; 2],
    /// Texture coordinates (`(0, 0)` top-left, `(1, 1)` bottom-right).
    pub uv: [f32; 2],
    /// Linear RGBA tint colour.
    pub color: [f32; 4],
}

/// One batched 2D UI draw call inside a [`UiDrawList`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UiDrawCommand {
    /// Starting index inside [`UiDrawList::indices`].
    pub index_start: u32,
    /// Number of indices to draw.
    pub index_count: u32,
    /// Texture bound for this batch.
    pub texture: UiTexture,
    /// Optional scissor rectangle `[x, y, width, height]` in physical pixels.
    pub clip_rect: Option<[u32; 4]>,
    /// Whether pointer input over this batch is captured by the custom UI (preventing clicks and
    /// hovers from passing through to underlying uGUI or 3D camera controls). Defaults to `true`;
    /// decorative overlays (such as crosshairs) can opt out with [`UiDrawList::push_passthrough`].
    pub blocks_input: bool,
}

/// A CPU-built list of 2D UI geometry and draw commands for one frame.
///
/// Adjacent calls sharing the same `(texture, clip_rect, blocks_input)` are merged into a single
/// draw command.
#[derive(Debug, Clone, Default)]
pub struct UiDrawList {
    pub vertices: Vec<UiVertex>,
    pub indices: Vec<u32>,
    pub commands: Vec<UiDrawCommand>,
    clip_stack: Vec<Option<[u32; 4]>>,
    passthrough_depth: usize,
}

impl UiDrawList {
    /// Create an empty draw list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear all geometry and commands, retaining allocated capacity for the next frame.
    pub fn clear(&mut self) {
        self.vertices.clear();
        self.indices.clear();
        self.commands.clear();
        self.clip_stack.clear();
        self.passthrough_depth = 0;
    }

    /// Whether there are no UI triangles to draw.
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Begin a decorative / input-passthrough section: geometry drawn until the matching
    /// [`Self::pop_passthrough`] still renders on top of uGUI, but [`Self::hit_test`] ignores it
    /// so pointer events pass through to uGUI and 3D camera controls underneath.
    pub fn push_passthrough(&mut self) {
        self.passthrough_depth += 1;
    }

    /// End a decorative / input-passthrough section started by [`Self::push_passthrough`].
    pub fn pop_passthrough(&mut self) {
        self.passthrough_depth = self.passthrough_depth.saturating_sub(1);
    }

    /// Whether newly submitted geometry blocks pointer input (`true` by default).
    pub fn is_blocking_input(&self) -> bool {
        self.passthrough_depth == 0
    }

    /// Test whether physical pixel coordinate `(x, y)` hits any input-blocking triangle in this
    /// draw list (respecting active scissor clip rectangles).
    pub fn hit_test(&self, x: f32, y: f32) -> bool {
        for cmd in self.commands.iter().rev() {
            if !cmd.blocks_input {
                continue;
            }
            if let Some([cx, cy, cw, ch]) = cmd.clip_rect {
                if cw == 0
                    || ch == 0
                    || x < cx as f32
                    || y < cy as f32
                    || x > (cx.saturating_add(cw)) as f32
                    || y > (cy.saturating_add(ch)) as f32
                {
                    continue;
                }
            }
            let start = cmd.index_start as usize;
            let end = start
                .saturating_add(cmd.index_count as usize)
                .min(self.indices.len());
            let mut i = start;
            while i + 2 < end {
                let a = self.vertices.get(self.indices[i] as usize);
                let b = self.vertices.get(self.indices[i + 1] as usize);
                let c = self.vertices.get(self.indices[i + 2] as usize);
                if let (Some(a), Some(b), Some(c)) = (a, b, c) {
                    if point_in_triangle([x, y], a.position, b.position, c.position) {
                        return true;
                    }
                }
                i += 3;
            }
        }
        false
    }

    /// Push a scissor clip rectangle `[x, y, width, height]` in physical pixels.
    ///
    /// Nested clips are intersected with the current active clip rectangle.
    pub fn push_clip(&mut self, rect: [u32; 4]) {
        let clipped = match self.current_clip() {
            Some(prev) => intersect_rect(prev, rect),
            None => rect,
        };
        self.clip_stack.push(Some(clipped));
    }

    /// Pop the most recently pushed clip rectangle.
    pub fn pop_clip(&mut self) {
        self.clip_stack.pop();
    }

    /// The currently active scissor clip rectangle, if any.
    pub fn current_clip(&self) -> Option<[u32; 4]> {
        self.clip_stack.last().copied().flatten()
    }

    /// Append a solid-colour filled rectangle at `(x, y)` of size `(w, h)` pixels.
    pub fn add_rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) {
        self.add_textured_rect(x, y, w, h, [0.0, 0.0], [1.0, 1.0], UiTexture::White, color);
    }

    /// Append a hollow rectangular outline of `thickness` pixels.
    pub fn add_rect_outline(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        thickness: f32,
        color: [f32; 4],
    ) {
        let t = thickness.max(0.0).min(w * 0.5).min(h * 0.5);
        if t <= 0.0 || w <= 0.0 || h <= 0.0 {
            return;
        }
        // Top, bottom, left, right edges (non-overlapping so semi-transparent colours stay uniform).
        self.add_rect(x, y, w, t, color);
        self.add_rect(x, y + h - t, w, t, color);
        let mid_h = (h - 2.0 * t).max(0.0);
        if mid_h > 0.0 {
            self.add_rect(x, y + t, t, mid_h, color);
            self.add_rect(x + w - t, y + t, t, mid_h, color);
        }
    }

    /// Append a textured quad at `(x, y)` of size `(w, h)` pixels with UV bounds and tint colour.
    #[allow(clippy::too_many_arguments)]
    pub fn add_textured_rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        uv_min: [f32; 2],
        uv_max: [f32; 2],
        texture: UiTexture,
        tint: [f32; 4],
    ) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let verts = [
            UiVertex {
                position: [x, y],
                uv: [uv_min[0], uv_min[1]],
                color: tint,
            },
            UiVertex {
                position: [x + w, y],
                uv: [uv_max[0], uv_min[1]],
                color: tint,
            },
            UiVertex {
                position: [x + w, y + h],
                uv: [uv_max[0], uv_max[1]],
                color: tint,
            },
            UiVertex {
                position: [x, y + h],
                uv: [uv_min[0], uv_max[1]],
                color: tint,
            },
        ];
        self.add_mesh(&verts, &[0, 1, 2, 0, 2, 3], texture);
    }

    /// Append arbitrary 2D vertices and triangle indices, coalescing into the previous draw
    /// command when `(texture, clip_rect)` matches.
    pub fn add_mesh(&mut self, vertices: &[UiVertex], indices: &[u32], texture: UiTexture) {
        if vertices.is_empty() || indices.is_empty() {
            return;
        }
        let base_vertex = self.vertices.len() as u32;
        let index_start = self.indices.len() as u32;
        self.vertices.extend_from_slice(vertices);
        self.indices
            .extend(indices.iter().map(|&i| base_vertex + i));
        let index_count = indices.len() as u32;
        let clip_rect = self.current_clip();
        let blocks_input = self.is_blocking_input();

        if let Some(last) = self.commands.last_mut() {
            if last.texture == texture
                && last.clip_rect == clip_rect
                && last.blocks_input == blocks_input
                && last.index_start + last.index_count == index_start
            {
                last.index_count += index_count;
                return;
            }
        }
        self.commands.push(UiDrawCommand {
            index_start,
            index_count,
            texture,
            clip_rect,
            blocks_input,
        });
    }
}

fn point_in_triangle(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> bool {
    let sign = |p1: [f32; 2], p2: [f32; 2], p3: [f32; 2]| {
        (p1[0] - p3[0]) * (p2[1] - p3[1]) - (p2[0] - p3[0]) * (p1[1] - p3[1])
    };
    let d1 = sign(p, a, b);
    let d2 = sign(p, b, c);
    let d3 = sign(p, c, a);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

fn intersect_rect(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = a[0].saturating_add(a[2]).min(b[0].saturating_add(b[2]));
    let y1 = a[1].saturating_add(a[3]).min(b[1].saturating_add(b[3]));
    [x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0)]
}

/// Build an unlit [`Material`] suited for 3D world-space UI panels.
///
/// Setting `unlit: true` ensures the panel is unaffected by directional lighting or shadow maps
/// while still participating in depth occlusion against [`RenderLayer::World`].
pub fn unlit_ui_material(
    color: [f32; 4],
    main_texture: Option<usize>,
    transparent: bool,
) -> Material {
    Material {
        color,
        main_texture,
        surface: if transparent {
            Surface::Transparent
        } else {
            Surface::Opaque
        },
        queue: if transparent { 3000 } else { 2000 },
        shader: "UI/Default".to_string(),
        name: "UI Panel".to_string(),
        unlit: true,
        ..Default::default()
    }
}

/// Build a 3D world-space UI quad (`width × height` in metres) tagged with [`RenderLayer::Ui`].
///
/// The panel sits in its local XY plane facing `+Z` (and optionally `-Z` when `double_sided` is
/// `true`), ready to be placed anywhere in 3D space with `transform`. Because its layer is
/// [`RenderLayer::Ui`], the GPU renderer draws it at full native resolution (bypassing foveated
/// rendering and distance LOD) while depth-testing it against [`RenderLayer::World`] so hands and
/// objects in front of the panel naturally occlude it.
pub fn make_world_panel(
    width: f32,
    height: f32,
    material: usize,
    transform: Mat4,
    double_sided: bool,
) -> RenderMesh {
    let hw = width * 0.5;
    let hh = height * 0.5;

    // 11 floats per vertex: pos(3), normal(3), tangent(3), uv(2)
    let mut vertex_data: Vec<f32> = Vec::with_capacity(if double_sided { 88 } else { 44 });
    let mut indices: Vec<u32> = Vec::with_capacity(if double_sided { 12 } else { 6 });

    // Front face (+Z normal, CCW looking from +Z toward origin).
    let front: [([f32; 3], [f32; 2]); 4] = [
        ([-hw, -hh, 0.0], [0.0, 1.0]),
        ([hw, -hh, 0.0], [1.0, 1.0]),
        ([hw, hh, 0.0], [1.0, 0.0]),
        ([-hw, hh, 0.0], [0.0, 0.0]),
    ];
    for (p, uv) in front {
        vertex_data
            .extend_from_slice(&[p[0], p[1], p[2], 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, uv[0], uv[1]]);
    }
    indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);

    if double_sided {
        let back: [([f32; 3], [f32; 2]); 4] = [
            ([hw, -hh, 0.0], [0.0, 1.0]),
            ([-hw, -hh, 0.0], [1.0, 1.0]),
            ([-hw, hh, 0.0], [1.0, 0.0]),
            ([hw, hh, 0.0], [0.0, 0.0]),
        ];
        for (p, uv) in back {
            vertex_data.extend_from_slice(&[
                p[0], p[1], p[2], 0.0, 0.0, -1.0, -1.0, 0.0, 0.0, uv[0], uv[1],
            ]);
        }
        indices.extend_from_slice(&[4, 5, 6, 4, 6, 7]);
    }

    let vertex_count = (vertex_data.len() / 11) as u32;
    let index_count = indices.len() as u32;
    RenderMesh {
        vertex_data,
        vertex_count,
        indices,
        submeshes: vec![SubMesh {
            index_start: 0,
            index_count,
            material,
        }],
        transform,
        layer: RenderLayer::Ui,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draw_list_coalesces_adjacent_matching_batches_and_intersects_clips() {
        let mut ui = UiDrawList::new();
        ui.add_rect(10.0, 10.0, 100.0, 40.0, [1.0, 1.0, 1.0, 1.0]);
        ui.add_rect(20.0, 60.0, 80.0, 20.0, [0.2, 0.4, 0.8, 0.9]);
        assert_eq!(ui.commands.len(), 1);
        assert_eq!(ui.commands[0].index_count, 12);
        assert_eq!(ui.vertices.len(), 8);

        ui.push_clip([10, 10, 50, 50]);
        ui.push_clip([30, 20, 100, 100]);
        ui.add_rect(0.0, 0.0, 100.0, 100.0, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(ui.commands.len(), 2);
        assert_eq!(ui.commands[1].clip_rect, Some([30, 20, 30, 40]));
        ui.pop_clip();
        ui.pop_clip();
        assert_eq!(ui.current_clip(), None);
    }

    #[test]
    fn world_panel_uses_ui_layer_and_supports_double_sided() {
        let single = make_world_panel(1.0, 0.5, 0, Mat4::identity(), false);
        assert_eq!(single.layer, RenderLayer::Ui);
        assert_eq!(single.vertex_count, 4);
        assert_eq!(single.indices.len(), 6);

        let double = make_world_panel(1.0, 0.5, 0, Mat4::identity(), true);
        assert_eq!(double.layer, RenderLayer::Ui);
        assert_eq!(double.vertex_count, 8);
        assert_eq!(double.indices.len(), 12);
    }

    #[test]
    fn draw_list_hit_test_respects_clips_and_passthrough() {
        let mut ui = UiDrawList::new();
        ui.add_rect(10.0, 20.0, 100.0, 50.0, [1.0, 1.0, 1.0, 1.0]);
        assert!(ui.hit_test(50.0, 40.0));
        assert!(!ui.hit_test(5.0, 40.0));

        // Clipped quad: only the visible clipped region blocks input.
        ui.push_clip([200, 100, 40, 40]);
        ui.add_rect(180.0, 80.0, 100.0, 100.0, [0.5, 0.5, 0.5, 1.0]);
        ui.pop_clip();
        assert!(ui.hit_test(220.0, 120.0));
        assert!(!ui.hit_test(190.0, 90.0));

        // Passthrough decorative overlay does not block input.
        ui.push_passthrough();
        ui.add_rect(300.0, 300.0, 80.0, 80.0, [1.0, 0.0, 0.0, 0.5]);
        ui.pop_passthrough();
        assert!(!ui.hit_test(340.0, 340.0));
    }
}
