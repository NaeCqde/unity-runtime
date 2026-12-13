//! Unity uGUI layout solver: `CanvasScaler`, `RectTransform`, `CanvasGroup` and layout groups.

use super::{
    CanvasRenderMode, CanvasScalerConfig, RectTransformData, ScreenMatchMode, UguiCanvas,
    UguiGridLayout, UguiLayoutGroup, UguiLinearLayout, UguiMask, UguiNode, UguiScene, UiScaleMode,
};

/// The Unity `CanvasScaler` scale computation. [`CanvasScalerConfig`] lives in
/// `unity-render-core` with the rest of the canvas data model, so the solver hangs its one method
/// off a local extension trait instead of an inherent impl.
pub trait CanvasScalerExt {
    /// Compute the Unity scale factor (screen pixels per canvas unit) for a `width × height`
    /// viewport.
    fn compute_scale(&self, width: f32, height: f32) -> f32;
}

impl CanvasScalerExt for CanvasScalerConfig {
    fn compute_scale(&self, width: f32, height: f32) -> f32 {
        if width <= 0.0 || height <= 0.0 {
            return self.scale_factor.max(1e-4);
        }
        match self.ui_scale_mode {
            UiScaleMode::ConstantPixelSize | UiScaleMode::ConstantPhysicalSize => {
                self.scale_factor.max(1e-4)
            }
            UiScaleMode::ScaleWithScreenSize => {
                let ref_w = self.reference_resolution[0].max(1.0);
                let ref_h = self.reference_resolution[1].max(1.0);
                let scale = match self.screen_match_mode {
                    ScreenMatchMode::MatchWidthOrHeight => {
                        let log_w = (width / ref_w).log2();
                        let log_h = (height / ref_h).log2();
                        let m = self.match_width_or_height.clamp(0.0, 1.0);
                        2.0_f32.powf(log_w * (1.0 - m) + log_h * m)
                    }
                    ScreenMatchMode::Expand => (width / ref_w).min(height / ref_h),
                    ScreenMatchMode::Shrink => (width / ref_w).max(height / ref_h),
                };
                scale.max(1e-4)
            }
        }
    }
}

/// One resolved [`UguiNode`] in back-to-front draw order.
#[derive(Debug, Clone)]
pub struct ResolvedNode {
    /// Canvas-space rect minimum `[min_x, min_y]` (Unity bottom-left Y-up).
    pub min: [f32; 2],
    /// Canvas-space rect maximum `[max_x, max_y]` (Unity bottom-left Y-up).
    pub max: [f32; 2],
    /// Canvas-space pivot position `[x, y]` (Y-up).
    pub pivot_world: [f32; 2],
    /// Screen-space rect minimum `[x0, y0]` (top-left Y-down, physical pixels).
    pub screen_min: [f32; 2],
    /// Screen-space rect maximum `[x1, y1]` (top-left Y-down, physical pixels).
    pub screen_max: [f32; 2],
    /// Screen-space pivot position `[x, y]` (top-left Y-down, physical pixels).
    pub pivot_screen: [f32; 2],
    /// Cumulative 2D Z rotation angle in radians (CCW in Y-up canvas space).
    pub rotation_z: f32,
    /// Cumulative `[scale_x, scale_y]` along the hierarchy.
    pub scale: [f32; 2],
    /// Canvas scaler factor (`screen_px / canvas_unit`, `1.0` for WorldSpace).
    pub canvas_scale: f32,
    /// Effective opacity after multiplying ancestor [`CanvasGroupData::alpha`].
    pub alpha: f32,
    /// Effective interactability after ancestor [`CanvasGroupData::interactable`].
    pub interactable: bool,
    /// Effective raycast blocking after ancestor [`CanvasGroupData::blocks_raycasts`].
    pub blocks_raycasts: bool,
    /// Active screen-space scissor clip rect `[x0, y0, x1, y1]` (Y-down), if any ancestor mask is active.
    pub clip_rect: Option<[f32; 4]>,
    /// Active canvas-space clip rect `[min_x, min_y, max_x, max_y]` (Y-up), used for WorldSpace clipping.
    pub canvas_clip_rect: Option<[f32; 4]>,
    /// Owning canvas index in [`UguiScene::canvases`].
    pub canvas_index: usize,
    /// Node index in [`UguiScene::nodes`].
    pub node_index: usize,
    /// Parent node index in [`UguiScene::nodes`], if any.
    pub parent_node: Option<usize>,
}

/// Resolved layout of all visible uGUI nodes in back-to-front draw order.
#[derive(Debug, Clone, Default)]
pub struct UguiLayout {
    pub viewport: (u32, u32),
    pub nodes: Vec<ResolvedNode>,
}

impl UguiLayout {
    /// Find the resolved node for a given `node_index` (first match).
    pub fn find_node(&self, node_index: usize) -> Option<&ResolvedNode> {
        self.nodes.iter().find(|n| n.node_index == node_index)
    }
}

/// Lay out all enabled screen-space canvases (`ScreenSpaceOverlay` and `ScreenSpaceCamera`) in
/// sorted `(sorting_layer_id, sorting_order)` order.
pub fn compute_screen_layout(scene: &UguiScene, width: u32, height: u32) -> UguiLayout {
    let mut layout = UguiLayout {
        viewport: (width, height),
        nodes: Vec::new(),
    };
    if width == 0 || height == 0 {
        return layout;
    }

    let mut order: Vec<usize> = scene
        .canvases
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            c.enabled
                && matches!(
                    c.render_mode,
                    CanvasRenderMode::ScreenSpaceOverlay | CanvasRenderMode::ScreenSpaceCamera
                )
        })
        .map(|(i, _)| i)
        .collect();
    order.sort_by_key(|&i| {
        let c = &scene.canvases[i];
        (c.sorting_layer_id, c.sorting_order, i)
    });

    let vw = width as f32;
    let vh = height as f32;
    for canvas_idx in order {
        let canvas = &scene.canvases[canvas_idx];
        let scale = canvas.scaler.compute_scale(vw, vh);
        let canvas_w = vw / scale;
        let canvas_h = vh / scale;
        let ctx = CanvasWalkContext {
            canvas_index: canvas_idx,
            canvas_scale: scale,
            canvas_height: canvas_h,
            is_world_space: false,
        };
        let root_state = InheritedState {
            parent_min: [0.0, 0.0],
            parent_max: [canvas_w, canvas_h],
            parent_scale: [1.0, 1.0],
            rotation_z: 0.0,
            alpha: 1.0,
            interactable: true,
            blocks_raycasts: true,
            canvas_clip: None,
            parent_node: None,
        };
        for &root_idx in &canvas.root_nodes {
            walk_node(
                scene,
                root_idx,
                &ctx,
                &root_state,
                None,
                &mut layout.nodes,
                0,
            );
        }
    }

    layout
}

/// Lay out one `WorldSpace` canvas in its local Y-up coordinates (centered at origin).
pub fn compute_world_canvas_layout(scene: &UguiScene, canvas_index: usize) -> UguiLayout {
    let mut layout = UguiLayout {
        viewport: (0, 0),
        nodes: Vec::new(),
    };
    let Some(canvas) = scene.canvases.get(canvas_index) else {
        return layout;
    };
    if !canvas.enabled || canvas.render_mode != CanvasRenderMode::WorldSpace {
        return layout;
    }
    let hw = canvas.world_size[0] * 0.5;
    let hh = canvas.world_size[1] * 0.5;
    let ctx = CanvasWalkContext {
        canvas_index,
        canvas_scale: 1.0,
        canvas_height: canvas.world_size[1],
        is_world_space: true,
    };
    let root_state = InheritedState {
        parent_min: [-hw, -hh],
        parent_max: [hw, hh],
        parent_scale: [1.0, 1.0],
        rotation_z: 0.0,
        alpha: 1.0,
        interactable: true,
        blocks_raycasts: true,
        canvas_clip: None,
        parent_node: None,
    };
    for &root_idx in &canvas.root_nodes {
        walk_node(
            scene,
            root_idx,
            &ctx,
            &root_state,
            None,
            &mut layout.nodes,
            0,
        );
    }
    layout
}

/// Sort enabled `WorldSpace` canvas indices by `(sorting_layer_id, sorting_order, index)`.
pub(crate) fn sorted_world_canvas_indices(scene: &UguiScene) -> Vec<usize> {
    let mut order: Vec<usize> = scene
        .canvases
        .iter()
        .enumerate()
        .filter(|(_, c)| c.enabled && c.render_mode == CanvasRenderMode::WorldSpace)
        .map(|(i, _)| i)
        .collect();
    order.sort_by_key(|&i| {
        let c = &scene.canvases[i];
        (c.sorting_layer_id, c.sorting_order, i)
    });
    order
}

/// Helper to read `UguiCanvas` safely when computing borders/scaling.
pub(crate) fn canvas_ref(scene: &UguiScene, index: usize) -> Option<&UguiCanvas> {
    scene.canvases.get(index)
}

#[derive(Clone, Copy)]
struct CanvasWalkContext {
    canvas_index: usize,
    canvas_scale: f32,
    canvas_height: f32,
    is_world_space: bool,
}

#[derive(Clone, Copy)]
struct InheritedState {
    parent_min: [f32; 2],
    parent_max: [f32; 2],
    parent_scale: [f32; 2],
    rotation_z: f32,
    alpha: f32,
    interactable: bool,
    blocks_raycasts: bool,
    canvas_clip: Option<[f32; 4]>,
    parent_node: Option<usize>,
}

const MAX_DEPTH: usize = 256;

fn walk_node(
    scene: &UguiScene,
    node_idx: usize,
    ctx: &CanvasWalkContext,
    inherited: &InheritedState,
    layout_override: Option<([f32; 2], [f32; 2])>,
    out: &mut Vec<ResolvedNode>,
    depth: usize,
) {
    if depth >= MAX_DEPTH {
        return;
    }
    let Some(node) = scene.nodes.get(node_idx) else {
        return;
    };
    if !node.active {
        return;
    }

    let local_scale = [node.rect.local_scale[0], node.rect.local_scale[1]];
    let cum_scale = [
        inherited.parent_scale[0] * local_scale[0],
        inherited.parent_scale[1] * local_scale[1],
    ];
    let local_rot_z = quat_z_angle(node.rect.local_rotation);
    let rotation_z = inherited.rotation_z + local_rot_z;

    let (min, max, pivot_world) = match layout_override {
        Some((omin, omax)) => {
            let pw = omax[0] - omin[0];
            let ph = omax[1] - omin[1];
            let pivot = [
                omin[0] + pw * node.rect.pivot[0],
                omin[1] + ph * node.rect.pivot[1],
            ];
            let sx = local_scale[0];
            let sy = local_scale[1];
            let x0 = pivot[0] - node.rect.pivot[0] * pw * sx;
            let x1 = pivot[0] + (1.0 - node.rect.pivot[0]) * pw * sx;
            let y0 = pivot[1] - node.rect.pivot[1] * ph * sy;
            let y1 = pivot[1] + (1.0 - node.rect.pivot[1]) * ph * sy;
            ([x0.min(x1), y0.min(y1)], [x0.max(x1), y0.max(y1)], pivot)
        }
        None => resolve_rect_transform(
            inherited.parent_min,
            inherited.parent_max,
            inherited.parent_scale,
            &node.rect,
        ),
    };

    let (alpha, interactable, blocks_raycasts) = if let Some(cg) = node.canvas_group {
        if cg.ignore_parent_groups {
            (
                cg.alpha.clamp(0.0, 1.0),
                cg.interactable,
                cg.blocks_raycasts,
            )
        } else {
            (
                (inherited.alpha * cg.alpha).clamp(0.0, 1.0),
                inherited.interactable && cg.interactable,
                inherited.blocks_raycasts && cg.blocks_raycasts,
            )
        }
    } else {
        (
            inherited.alpha,
            inherited.interactable,
            inherited.blocks_raycasts,
        )
    };

    let (screen_min, screen_max, pivot_screen) = if ctx.is_world_space {
        (min, max, pivot_world)
    } else {
        (
            canvas_to_screen_min(min, max, ctx.canvas_scale, ctx.canvas_height),
            canvas_to_screen_max(min, max, ctx.canvas_scale, ctx.canvas_height),
            canvas_point_to_screen(pivot_world, ctx.canvas_scale, ctx.canvas_height),
        )
    };

    let clip_rect = inherited.canvas_clip.map(|c| {
        if ctx.is_world_space {
            c
        } else {
            canvas_rect_to_screen(c, ctx.canvas_scale, ctx.canvas_height)
        }
    });

    out.push(ResolvedNode {
        min,
        max,
        pivot_world,
        screen_min,
        screen_max,
        pivot_screen,
        rotation_z,
        scale: cum_scale,
        canvas_scale: ctx.canvas_scale,
        alpha,
        interactable,
        blocks_raycasts,
        clip_rect,
        canvas_clip_rect: inherited.canvas_clip,
        canvas_index: ctx.canvas_index,
        node_index: node_idx,
        parent_node: inherited.parent_node,
    });

    // Compute child clip rect if this node introduces a mask.
    let child_canvas_clip = match node.mask {
        Some(UguiMask::RectMask2D { padding }) => {
            // padding: [left, bottom, right, top] in canvas units.
            let mask_rect = [
                min[0] + padding[0],
                min[1] + padding[1],
                max[0] - padding[2],
                max[1] - padding[3],
            ];
            Some(match inherited.canvas_clip {
                Some(prev) => intersect_f32_rect(prev, mask_rect),
                None => mask_rect,
            })
        }
        Some(UguiMask::Mask { .. }) => {
            let mask_rect = [min[0], min[1], max[0], max[1]];
            Some(match inherited.canvas_clip {
                Some(prev) => intersect_f32_rect(prev, mask_rect),
                None => mask_rect,
            })
        }
        None => inherited.canvas_clip,
    };

    let child_inherited = InheritedState {
        parent_min: min,
        parent_max: max,
        parent_scale: cum_scale,
        rotation_z,
        alpha,
        interactable,
        blocks_raycasts,
        canvas_clip: child_canvas_clip,
        parent_node: Some(node_idx),
    };

    if let Some(group) = node.layout_group {
        let overrides = compute_layout_group(scene, node, min, max, group);
        for (&child_idx, ov) in node.children.iter().zip(overrides) {
            walk_node(scene, child_idx, ctx, &child_inherited, ov, out, depth + 1);
        }
    } else {
        for &child_idx in &node.children {
            walk_node(
                scene,
                child_idx,
                ctx,
                &child_inherited,
                None,
                out,
                depth + 1,
            );
        }
    }
}

/// Resolve one Unity `RectTransform` inside its parent's canvas-space rect (Y-up).
pub fn resolve_rect_transform(
    parent_min: [f32; 2],
    parent_max: [f32; 2],
    parent_scale: [f32; 2],
    rt: &RectTransformData,
) -> ([f32; 2], [f32; 2], [f32; 2]) {
    let pw = parent_max[0] - parent_min[0];
    let ph = parent_max[1] - parent_min[1];

    let a_min_x = parent_min[0] + rt.anchor_min[0] * pw;
    let a_min_y = parent_min[1] + rt.anchor_min[1] * ph;
    let a_max_x = parent_min[0] + rt.anchor_max[0] * pw;
    let a_max_y = parent_min[1] + rt.anchor_max[1] * ph;

    let anchor_span_x = a_max_x - a_min_x;
    let anchor_span_y = a_max_y - a_min_y;

    let width = (anchor_span_x + rt.size_delta[0] * parent_scale[0]) * rt.local_scale[0];
    let height = (anchor_span_y + rt.size_delta[1] * parent_scale[1]) * rt.local_scale[1];

    let anchor_ref_x = a_min_x + anchor_span_x * rt.pivot[0];
    let anchor_ref_y = a_min_y + anchor_span_y * rt.pivot[1];

    let pivot_x = anchor_ref_x + rt.anchored_position[0] * parent_scale[0];
    let pivot_y = anchor_ref_y + rt.anchored_position[1] * parent_scale[1];

    let x0 = pivot_x - rt.pivot[0] * width;
    let x1 = pivot_x + (1.0 - rt.pivot[0]) * width;
    let y0 = pivot_y - rt.pivot[1] * height;
    let y1 = pivot_y + (1.0 - rt.pivot[1]) * height;

    (
        [x0.min(x1), y0.min(y1)],
        [x0.max(x1), y0.max(y1)],
        [pivot_x, pivot_y],
    )
}

/// Extract the Z Euler angle (radians) from a unit quaternion `[x, y, z, w]`.
pub fn quat_z_angle(q: [f32; 4]) -> f32 {
    let [qx, qy, qz, qw] = q;
    (2.0 * (qw * qz + qx * qy)).atan2(1.0 - 2.0 * (qy * qy + qz * qz))
}

#[inline]
fn canvas_point_to_screen(p: [f32; 2], scale: f32, canvas_h: f32) -> [f32; 2] {
    [p[0] * scale, (canvas_h - p[1]) * scale]
}

#[inline]
fn canvas_to_screen_min(min: [f32; 2], max: [f32; 2], scale: f32, canvas_h: f32) -> [f32; 2] {
    [min[0] * scale, (canvas_h - max[1]) * scale]
}

#[inline]
fn canvas_to_screen_max(min: [f32; 2], max: [f32; 2], scale: f32, canvas_h: f32) -> [f32; 2] {
    [max[0] * scale, (canvas_h - min[1]) * scale]
}

#[inline]
fn canvas_rect_to_screen(rect: [f32; 4], scale: f32, canvas_h: f32) -> [f32; 4] {
    [
        rect[0] * scale,
        (canvas_h - rect[3]) * scale,
        rect[2] * scale,
        (canvas_h - rect[1]) * scale,
    ]
}

#[inline]
pub(crate) fn intersect_f32_rect(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = a[2].min(b[2]).max(x0);
    let y1 = a[3].min(b[3]).max(y0);
    [x0, y0, x1, y1]
}

// ---------------------------------------------------------------------------
// Layout groups (Horizontal, Vertical, Grid)
// ---------------------------------------------------------------------------

fn compute_layout_group(
    scene: &UguiScene,
    parent: &UguiNode,
    parent_min: [f32; 2],
    parent_max: [f32; 2],
    group: UguiLayoutGroup,
) -> Vec<Option<([f32; 2], [f32; 2])>> {
    match group {
        UguiLayoutGroup::Horizontal(cfg) => {
            compute_linear_layout(scene, parent, parent_min, parent_max, cfg, true)
        }
        UguiLayoutGroup::Vertical(cfg) => {
            compute_linear_layout(scene, parent, parent_min, parent_max, cfg, false)
        }
        UguiLayoutGroup::Grid(cfg) => {
            compute_grid_layout(scene, parent, parent_min, parent_max, cfg)
        }
    }
}

struct ChildSizeMetrics {
    child_pos_in_parent: usize,
    base: [f32; 2],
    min: [f32; 2],
    pref: [f32; 2],
    flex: [f32; 2],
}

fn gather_layout_children(
    scene: &UguiScene,
    parent: &UguiNode,
    force_expand_w: bool,
    force_expand_h: bool,
) -> Vec<ChildSizeMetrics> {
    let mut items = Vec::new();
    for (pos, &child_idx) in parent.children.iter().enumerate() {
        let Some(child) = scene.nodes.get(child_idx) else {
            continue;
        };
        if !child.active {
            continue;
        }
        if child
            .layout_element
            .as_ref()
            .is_some_and(|le| le.ignore_layout)
        {
            continue;
        }
        let base_w = child.rect.size_delta[0].max(0.0);
        let base_h = child.rect.size_delta[1].max(0.0);
        let (min_w, pref_w, flex_w, min_h, pref_h, flex_h) = match child.layout_element {
            Some(le) => {
                let min_w = if le.min_width >= 0.0 {
                    le.min_width
                } else if le.preferred_width >= 0.0 {
                    0.0
                } else {
                    base_w
                };
                let pref_w = if le.preferred_width >= 0.0 {
                    le.preferred_width.max(min_w)
                } else {
                    base_w.max(min_w)
                };
                let flex_w = if le.flexible_width >= 0.0 {
                    le.flexible_width
                } else if force_expand_w {
                    1.0
                } else {
                    0.0
                };

                let min_h = if le.min_height >= 0.0 {
                    le.min_height
                } else if le.preferred_height >= 0.0 {
                    0.0
                } else {
                    base_h
                };
                let pref_h = if le.preferred_height >= 0.0 {
                    le.preferred_height.max(min_h)
                } else {
                    base_h.max(min_h)
                };
                let flex_h = if le.flexible_height >= 0.0 {
                    le.flexible_height
                } else if force_expand_h {
                    1.0
                } else {
                    0.0
                };
                (min_w, pref_w, flex_w, min_h, pref_h, flex_h)
            }
            None => (
                base_w,
                base_w,
                if force_expand_w { 1.0 } else { 0.0 },
                base_h,
                base_h,
                if force_expand_h { 1.0 } else { 0.0 },
            ),
        };
        items.push(ChildSizeMetrics {
            child_pos_in_parent: pos,
            base: [base_w, base_h],
            min: [min_w, min_h],
            pref: [pref_w, pref_h],
            flex: [flex_w, flex_h],
        });
    }
    items
}

fn compute_linear_layout(
    scene: &UguiScene,
    parent: &UguiNode,
    parent_min: [f32; 2],
    parent_max: [f32; 2],
    cfg: UguiLinearLayout,
    horizontal: bool,
) -> Vec<Option<([f32; 2], [f32; 2])>> {
    let mut results = vec![None; parent.children.len()];
    let mut items = gather_layout_children(
        scene,
        parent,
        cfg.child_force_expand_width,
        cfg.child_force_expand_height,
    );
    if items.is_empty() {
        return results;
    }
    if cfg.reverse_arrangement {
        items.reverse();
    }

    let [pad_l, pad_r, pad_t, pad_b] = cfg.padding;
    let inner_min_x = parent_min[0] + pad_l;
    let inner_max_x = parent_max[0] - pad_r;
    let inner_min_y = parent_min[1] + pad_b;
    let inner_max_y = parent_max[1] - pad_t;
    let inner_w = (inner_max_x - inner_min_x).max(0.0);
    let inner_h = (inner_max_y - inner_min_y).max(0.0);

    let main_axis = usize::from(!horizontal);
    let cross_axis = usize::from(horizontal);
    let inner_main = if horizontal { inner_w } else { inner_h };
    let inner_cross = if horizontal { inner_h } else { inner_w };
    let control_main = if horizontal {
        cfg.child_control_width
    } else {
        cfg.child_control_height
    };
    let control_cross = if horizontal {
        cfg.child_control_height
    } else {
        cfg.child_control_width
    };
    let force_expand_cross = if horizontal {
        cfg.child_force_expand_height
    } else {
        cfg.child_force_expand_width
    };

    let n = items.len();
    let total_spacing = cfg.spacing * (n.saturating_sub(1) as f32);
    let available = (inner_main - total_spacing).max(0.0);

    let mut total_min = 0.0f32;
    let mut total_pref = 0.0f32;
    let mut total_flex = 0.0f32;
    for item in &items {
        let mn = if control_main {
            item.min[main_axis]
        } else {
            item.base[main_axis]
        };
        let pf = if control_main {
            item.pref[main_axis]
        } else {
            item.base[main_axis]
        };
        total_min += mn;
        total_pref += pf;
        total_flex += item.flex[main_axis];
    }

    let (lerp, surplus) = if available <= total_min {
        (0.0, 0.0)
    } else if available < total_pref {
        (
            (available - total_min) / (total_pref - total_min).max(1e-6),
            0.0,
        )
    } else {
        (1.0, available - total_pref)
    };

    let mut slot_sizes = Vec::with_capacity(n);
    let mut child_main_sizes = Vec::with_capacity(n);
    for item in &items {
        let mn = if control_main {
            item.min[main_axis]
        } else {
            item.base[main_axis]
        };
        let pf = if control_main {
            item.pref[main_axis]
        } else {
            item.base[main_axis]
        };
        let flex_extra = if total_flex > 0.0 {
            surplus * (item.flex[main_axis] / total_flex)
        } else {
            0.0
        };
        let slot = mn + (pf - mn) * lerp + flex_extra;
        slot_sizes.push(slot);
        child_main_sizes.push(if control_main {
            slot
        } else {
            item.base[main_axis]
        });
    }

    let total_used: f32 = slot_sizes.iter().sum::<f32>() + total_spacing;
    let main_align = if horizontal {
        cfg.child_alignment.horizontal()
    } else {
        cfg.child_alignment.vertical()
    };
    let cross_align = if horizontal {
        cfg.child_alignment.vertical()
    } else {
        cfg.child_alignment.horizontal()
    };

    let group_offset = match main_align {
        0 => 0.0,
        1 => (inner_main - total_used) * 0.5,
        _ => inner_main - total_used,
    };

    let mut cursor = group_offset;
    for (idx, item) in items.iter().enumerate() {
        let slot = slot_sizes[idx];
        let main_size = child_main_sizes[idx];
        let in_slot_offset = match main_align {
            0 => 0.0,
            1 => (slot - main_size) * 0.5,
            _ => slot - main_size,
        };

        let cross_size = if control_cross {
            if force_expand_cross || item.flex[cross_axis] > 0.0 {
                inner_cross
            } else {
                item.pref[cross_axis].clamp(item.min[cross_axis], inner_cross)
            }
        } else {
            item.base[cross_axis]
        };

        let (cmin, cmax) = if horizontal {
            let x0 = inner_min_x + cursor + in_slot_offset;
            let x1 = x0 + main_size;
            // Horizontal group cross-axis is vertical (Y-up: 0=Upper, 1=Middle, 2=Lower).
            let y1 = match cross_align {
                0 => inner_max_y,
                1 => inner_max_y - (inner_h - cross_size) * 0.5,
                _ => inner_min_y + cross_size,
            };
            let y0 = y1 - cross_size;
            ([x0, y0], [x1, y1])
        } else {
            // Vertical group grows top-to-bottom in canvas Y-up coordinates!
            let y1 = inner_max_y - (cursor + in_slot_offset);
            let y0 = y1 - main_size;
            let x0 = match cross_align {
                0 => inner_min_x,
                1 => inner_min_x + (inner_w - cross_size) * 0.5,
                _ => inner_max_x - cross_size,
            };
            let x1 = x0 + cross_size;
            ([x0, y0], [x1, y1])
        };

        results[item.child_pos_in_parent] = Some((cmin, cmax));
        cursor += slot + cfg.spacing;
    }

    results
}

fn compute_grid_layout(
    scene: &UguiScene,
    parent: &UguiNode,
    parent_min: [f32; 2],
    parent_max: [f32; 2],
    cfg: UguiGridLayout,
) -> Vec<Option<([f32; 2], [f32; 2])>> {
    let mut results = vec![None; parent.children.len()];
    let mut child_positions = Vec::new();
    for (pos, &child_idx) in parent.children.iter().enumerate() {
        let Some(child) = scene.nodes.get(child_idx) else {
            continue;
        };
        if !child.active {
            continue;
        }
        if child
            .layout_element
            .as_ref()
            .is_some_and(|le| le.ignore_layout)
        {
            continue;
        }
        child_positions.push(pos);
    }
    let n = child_positions.len();
    if n == 0 {
        return results;
    }

    let [pad_l, pad_r, pad_t, pad_b] = cfg.padding;
    let inner_min_x = parent_min[0] + pad_l;
    let inner_max_x = parent_max[0] - pad_r;
    let inner_min_y = parent_min[1] + pad_b;
    let inner_max_y = parent_max[1] - pad_t;
    let inner_w = (inner_max_x - inner_min_x).max(0.0);
    let inner_h = (inner_max_y - inner_min_y).max(0.0);

    let cell_w = cfg.cell_size[0].max(0.0);
    let cell_h = cfg.cell_size[1].max(0.0);
    let sp_x = cfg.spacing[0];
    let sp_y = cfg.spacing[1];

    let (cols, rows) = match cfg.constraint {
        1 => {
            let c = cfg.constraint_count.max(1) as usize;
            (c, n.div_ceil(c))
        }
        2 => {
            let r = cfg.constraint_count.max(1) as usize;
            (n.div_ceil(r), r)
        }
        _ => {
            if cfg.start_axis == 0 {
                let c = (((inner_w + sp_x) / (cell_w + sp_x).max(1e-4)).floor() as usize).max(1);
                (c, n.div_ceil(c))
            } else {
                let r = (((inner_h + sp_y) / (cell_h + sp_y).max(1e-4)).floor() as usize).max(1);
                (n.div_ceil(r), r)
            }
        }
    };

    let (actual_cols, actual_rows) = if cfg.start_axis == 0 {
        let c = cols.min(n).max(1);
        (c, n.div_ceil(c))
    } else {
        let r = rows.min(n).max(1);
        (n.div_ceil(r), r)
    };

    let total_w = actual_cols as f32 * cell_w + (actual_cols.saturating_sub(1) as f32) * sp_x;
    let total_h = actual_rows as f32 * cell_h + (actual_rows.saturating_sub(1) as f32) * sp_y;

    let grid_left = match cfg.child_alignment.horizontal() {
        0 => inner_min_x,
        1 => inner_min_x + (inner_w - total_w) * 0.5,
        _ => inner_max_x - total_w,
    };
    let grid_top = match cfg.child_alignment.vertical() {
        0 => inner_max_y,
        1 => inner_max_y - (inner_h - total_h) * 0.5,
        _ => inner_min_y + total_h,
    };

    let right_to_left = (cfg.start_corner & 1) != 0;
    let bottom_to_top = (cfg.start_corner & 2) != 0;

    for (i, &pos) in child_positions.iter().enumerate() {
        let (mut col, mut row) = if cfg.start_axis == 0 {
            (i % actual_cols, i / actual_cols)
        } else {
            (i / actual_rows, i % actual_rows)
        };
        if right_to_left {
            col = actual_cols.saturating_sub(1).saturating_sub(col);
        }
        if bottom_to_top {
            row = actual_rows.saturating_sub(1).saturating_sub(row);
        }

        let x0 = grid_left + col as f32 * (cell_w + sp_x);
        let x1 = x0 + cell_w;
        let y1 = grid_top - row as f32 * (cell_h + sp_y);
        let y0 = y1 - cell_h;
        results[pos] = Some(([x0, y0], [x1, y1]));
    }

    results
}
