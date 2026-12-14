//! 2D screen-space tessellation into [`UiDrawList`] and 3D world-space baking into [`RenderMesh`].

use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_2, PI, TAU};

use unity_render_core::model::{
    Material, RenderLayer, RenderMesh, RenderScene, SubMesh, Surface, Texture,
};
use unity_render_core::ui::{UiDrawList, UiTexture, UiVertex};

use super::font::GlyphAtlas;
use super::interact::UguiInteractionState;
use super::layout::{
    canvas_ref, compute_world_canvas_layout, sorted_world_canvas_indices, ResolvedNode, UguiLayout,
};
use super::{
    UguiFillMethod, UguiGraphic, UguiImage, UguiImageType, UguiMask, UguiRawImage, UguiScene,
    UguiText,
};

const MAX_TILED_CELLS_PER_AXIS: usize = 256;
const WORLD_Z_STEP: f32 = -0.0002;

// ---------------------------------------------------------------------------
// 2D ScreenSpace emission into UiDrawList
// ---------------------------------------------------------------------------

/// Emit all laid-out screen-space uGUI nodes into `out`.
pub fn emit_screen_ui(
    scene: &UguiScene,
    layout: &UguiLayout,
    state: &UguiInteractionState,
    atlas: &mut GlyphAtlas,
    atlas_texture: UiTexture,
    out: &mut UiDrawList,
) {
    let (vw, vh) = layout.viewport;
    if vw == 0 || vh == 0 {
        return;
    }

    for resolved in &layout.nodes {
        let Some(node) = scene.nodes.get(resolved.node_index) else {
            continue;
        };
        if resolved.alpha <= 1e-4 {
            continue;
        }
        // `Mask` with `show_mask_graphic == false` suppresses drawing the mask node's own graphic.
        if matches!(
            node.mask,
            Some(UguiMask::Mask {
                show_mask_graphic: false
            })
        ) {
            continue;
        }
        let Some(graphic) = &node.graphic else {
            continue;
        };

        let pushed_clip = if let Some(clip) = resolved.clip_rect {
            let Some(scissor) = clamp_scissor_rect(clip, vw, vh) else {
                continue;
            };
            out.push_clip(scissor);
            true
        } else {
            false
        };

        let tint = state.color_tint_for(scene, resolved.node_index, resolved.interactable);
        let ref_ppu = canvas_ref(scene, resolved.canvas_index)
            .map(|c| c.scaler.reference_pixels_per_unit)
            .unwrap_or(100.0);

        match graphic {
            UguiGraphic::Image(img) => {
                let color = apply_tint_and_alpha(img.color, tint, resolved.alpha);
                if color[3] > 1e-4 {
                    emit_image_2d(img, resolved, ref_ppu, color, out);
                }
            }
            UguiGraphic::RawImage(raw) => {
                let color = apply_tint_and_alpha(raw.color, tint, resolved.alpha);
                if color[3] > 1e-4 {
                    emit_raw_image_2d(raw, resolved, color, out);
                }
            }
            UguiGraphic::Text(txt) => {
                emit_text_2d(txt, &scene.fonts, resolved, tint, atlas, atlas_texture, out);
            }
        }

        if pushed_clip {
            out.pop_clip();
        }
    }
}

fn clamp_scissor_rect(clip: [f32; 4], vw: u32, vh: u32) -> Option<[u32; 4]> {
    let x0 = clip[0].floor().clamp(0.0, vw as f32) as u32;
    let y0 = clip[1].floor().clamp(0.0, vh as f32) as u32;
    let x1 = clip[2].ceil().clamp(0.0, vw as f32) as u32;
    let y1 = clip[3].ceil().clamp(0.0, vh as f32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some([x0, y0, x1 - x0, y1 - y0])
}

#[inline]
fn apply_tint_and_alpha(base: [f32; 4], tint: [f32; 4], alpha: f32) -> [f32; 4] {
    [
        base[0] * tint[0],
        base[1] * tint[1],
        base[2] * tint[2],
        base[3] * tint[3] * alpha,
    ]
}

#[allow(clippy::too_many_arguments)]
fn emit_quad_2d(
    out: &mut UiDrawList,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    uv_tl: [f32; 2],
    uv_tr: [f32; 2],
    uv_br: [f32; 2],
    uv_bl: [f32; 2],
    color: [f32; 4],
    texture: UiTexture,
    rotation_z: f32,
    pivot: [f32; 2],
) {
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let mut positions = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
    if rotation_z.abs() >= 1e-5 {
        // Canvas Y-up CCW rotation becomes -rotation_z in Y-down screen space.
        let (s, c) = (-rotation_z).sin_cos();
        for p in &mut positions {
            let dx = p[0] - pivot[0];
            let dy = p[1] - pivot[1];
            p[0] = pivot[0] + dx * c - dy * s;
            p[1] = pivot[1] + dx * s + dy * c;
        }
    }
    let verts = [
        UiVertex {
            position: positions[0],
            uv: uv_tl,
            color,
        },
        UiVertex {
            position: positions[1],
            uv: uv_tr,
            color,
        },
        UiVertex {
            position: positions[2],
            uv: uv_br,
            color,
        },
        UiVertex {
            position: positions[3],
            uv: uv_bl,
            color,
        },
    ];
    out.add_mesh(&verts, &[0, 1, 2, 0, 2, 3], texture);
}

#[allow(clippy::too_many_arguments)]
fn emit_unity_uv_quad_2d(
    out: &mut UiDrawList,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    u_min: f32,
    v_min: f32,
    u_max: f32,
    v_max: f32,
    color: [f32; 4],
    texture: UiTexture,
    rotation_z: f32,
    pivot: [f32; 2],
) {
    // Unity Texture2D is bottom-up (v_max = visual top, v_min = visual bottom).
    // In 2D Y-down screen space: top vertices get v_max, bottom vertices get v_min.
    emit_quad_2d(
        out,
        x0,
        y0,
        x1,
        y1,
        [u_min, v_max],
        [u_max, v_max],
        [u_max, v_min],
        [u_min, v_min],
        color,
        texture,
        rotation_z,
        pivot,
    );
}

fn emit_image_2d(
    img: &UguiImage,
    resolved: &ResolvedNode,
    ref_ppu: f32,
    color: [f32; 4],
    out: &mut UiDrawList,
) {
    let [x0, y0] = resolved.screen_min;
    let [x1, y1] = resolved.screen_max;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (texture, u_min, v_min, u_max, v_max) = match img.sprite {
        Some(sp) => (
            sp.texture.map_or(UiTexture::White, UiTexture::Scene),
            sp.uv_min[0],
            sp.uv_min[1],
            sp.uv_max[0],
            sp.uv_max[1],
        ),
        None => (UiTexture::White, 0.0, 0.0, 1.0, 1.0),
    };

    match img.image_type {
        UguiImageType::Simple => {
            let (rx0, ry0, rx1, ry1) = if img.preserve_aspect {
                fit_aspect_2d(x0, y0, x1, y1, img.sprite.map(|s| s.rect_size))
            } else {
                (x0, y0, x1, y1)
            };
            emit_unity_uv_quad_2d(
                out,
                rx0,
                ry0,
                rx1,
                ry1,
                u_min,
                v_min,
                u_max,
                v_max,
                color,
                texture,
                resolved.rotation_z,
                resolved.pivot_screen,
            );
        }
        UguiImageType::Sliced => {
            let Some(sp) = img.sprite.filter(|s| {
                s.rect_size[0] > 0.0 && s.rect_size[1] > 0.0 && s.border.iter().any(|&b| b > 0.0)
            }) else {
                emit_unity_uv_quad_2d(
                    out,
                    x0,
                    y0,
                    x1,
                    y1,
                    u_min,
                    v_min,
                    u_max,
                    v_max,
                    color,
                    texture,
                    resolved.rotation_z,
                    resolved.pivot_screen,
                );
                return;
            };

            let ppu = sp.pixels_per_unit.max(1e-4);
            let border_scale =
                (ref_ppu / ppu) * img.pixels_per_unit_multiplier.max(1e-4) * resolved.canvas_scale;
            let [bl_px, bb_px, br_px, bt_px] = sp.border;
            let w = x1 - x0;
            let h = y1 - y0;
            let mut l = bl_px.max(0.0) * border_scale;
            let mut r = br_px.max(0.0) * border_scale;
            let mut t = bt_px.max(0.0) * border_scale;
            let mut b = bb_px.max(0.0) * border_scale;
            if l + r > w && (l + r) > 0.0 {
                let k = w / (l + r);
                l *= k;
                r *= k;
            }
            if t + b > h && (t + b) > 0.0 {
                let k = h / (t + b);
                t *= k;
                b *= k;
            }

            let xs = [x0, x0 + l, x1 - r, x1];
            let ys = [y0, y0 + t, y1 - b, y1];
            let du = u_max - u_min;
            let dv = v_max - v_min;
            let us = [
                u_min,
                u_min + (bl_px / sp.rect_size[0]).clamp(0.0, 1.0) * du,
                u_max - (br_px / sp.rect_size[0]).clamp(0.0, 1.0) * du,
                u_max,
            ];
            // Top-down Y splits map to top-down Unity V splits (v_max -> v_min).
            let vs = [
                v_max,
                v_max - (bt_px / sp.rect_size[1]).clamp(0.0, 1.0) * dv,
                v_min + (bb_px / sp.rect_size[1]).clamp(0.0, 1.0) * dv,
                v_min,
            ];

            for row in 0..3 {
                for col in 0..3 {
                    if row == 1 && col == 1 && !img.fill_center {
                        continue;
                    }
                    let qx0 = xs[col];
                    let qx1 = xs[col + 1];
                    let qy0 = ys[row];
                    let qy1 = ys[row + 1];
                    if qx1 <= qx0 || qy1 <= qy0 {
                        continue;
                    }
                    emit_unity_uv_quad_2d(
                        out,
                        qx0,
                        qy0,
                        qx1,
                        qy1,
                        us[col],
                        vs[row + 1],
                        us[col + 1],
                        vs[row],
                        color,
                        texture,
                        resolved.rotation_z,
                        resolved.pivot_screen,
                    );
                }
            }
        }
        UguiImageType::Tiled => {
            let (tile_w, tile_h) = match img.sprite {
                Some(sp) if sp.rect_size[0] > 0.0 && sp.rect_size[1] > 0.0 => {
                    let ppu = sp.pixels_per_unit.max(1e-4);
                    let s = (ref_ppu / ppu)
                        * img.pixels_per_unit_multiplier.max(1e-4)
                        * resolved.canvas_scale;
                    (
                        (sp.rect_size[0] * s).max(1.0),
                        (sp.rect_size[1] * s).max(1.0),
                    )
                }
                _ => ((x1 - x0).max(1.0), (y1 - y0).max(1.0)),
            };

            let w = x1 - x0;
            let h = y1 - y0;
            let cols = ((w / tile_w).ceil() as usize).clamp(1, MAX_TILED_CELLS_PER_AXIS);
            let rows = ((h / tile_h).ceil() as usize).clamp(1, MAX_TILED_CELLS_PER_AXIS);
            let du = u_max - u_min;
            let dv = v_max - v_min;

            for r in 0..rows {
                let qy0 = y0 + r as f32 * tile_h;
                if qy0 >= y1 {
                    break;
                }
                let qy1 = (qy0 + tile_h).min(y1);
                let fy = ((qy1 - qy0) / tile_h).clamp(0.0, 1.0);
                // Top of tile starts at v_max and advances downward toward v_min.
                let qv_top = v_max;
                let qv_bot = v_max - dv * fy;

                for c in 0..cols {
                    let qx0 = x0 + c as f32 * tile_w;
                    if qx0 >= x1 {
                        break;
                    }
                    let qx1 = (qx0 + tile_w).min(x1);
                    let fx = ((qx1 - qx0) / tile_w).clamp(0.0, 1.0);
                    let qu0 = u_min;
                    let qu1 = u_min + du * fx;

                    emit_unity_uv_quad_2d(
                        out,
                        qx0,
                        qy0,
                        qx1,
                        qy1,
                        qu0,
                        qv_bot,
                        qu1,
                        qv_top,
                        color,
                        texture,
                        resolved.rotation_z,
                        resolved.pivot_screen,
                    );
                }
            }
        }
        UguiImageType::Filled => {
            let amount = img.fill_amount.clamp(0.0, 1.0);
            if amount <= 1e-5 {
                return;
            }
            if amount >= 1.0 - 1e-5 {
                emit_unity_uv_quad_2d(
                    out,
                    x0,
                    y0,
                    x1,
                    y1,
                    u_min,
                    v_min,
                    u_max,
                    v_max,
                    color,
                    texture,
                    resolved.rotation_z,
                    resolved.pivot_screen,
                );
                return;
            }

            let (rx0, ry0, rx1, ry1) = if img.preserve_aspect {
                fit_aspect_2d(x0, y0, x1, y1, img.sprite.map(|s| s.rect_size))
            } else {
                (x0, y0, x1, y1)
            };
            let w = rx1 - rx0;
            let h = ry1 - ry0;
            let du = u_max - u_min;
            let dv = v_max - v_min;

            match img.fill_method {
                UguiFillMethod::Horizontal => {
                    let (fx0, fx1) = if img.fill_origin == 1 {
                        (1.0 - amount, 1.0)
                    } else {
                        (0.0, amount)
                    };
                    emit_unity_uv_quad_2d(
                        out,
                        rx0 + fx0 * w,
                        ry0,
                        rx0 + fx1 * w,
                        ry1,
                        u_min + fx0 * du,
                        v_min,
                        u_min + fx1 * du,
                        v_max,
                        color,
                        texture,
                        resolved.rotation_z,
                        resolved.pivot_screen,
                    );
                }
                UguiFillMethod::Vertical => {
                    // fill_origin == 0 -> Bottom, 1 -> Top.
                    let (fy_bot, fy_top) = if img.fill_origin == 1 {
                        (1.0 - amount, 1.0)
                    } else {
                        (0.0, amount)
                    };
                    // Convert normalized Y-up [fy_bot, fy_top] to 2D Y-down [sy0, sy1].
                    let sy0 = ry1 - fy_top * h;
                    let sy1 = ry1 - fy_bot * h;
                    emit_unity_uv_quad_2d(
                        out,
                        rx0,
                        sy0,
                        rx1,
                        sy1,
                        u_min,
                        v_min + fy_bot * dv,
                        u_max,
                        v_min + fy_top * dv,
                        color,
                        texture,
                        resolved.rotation_z,
                        resolved.pivot_screen,
                    );
                }
                UguiFillMethod::Radial90
                | UguiFillMethod::Radial180
                | UguiFillMethod::Radial360 => {
                    let tris = radial_fill_unit_triangles(
                        img.fill_method,
                        img.fill_origin,
                        amount,
                        img.fill_clockwise,
                    );
                    if tris.is_empty() {
                        return;
                    }
                    let (rot_s, rot_c) = (-resolved.rotation_z).sin_cos();
                    let rotate = resolved.rotation_z.abs() >= 1e-5;
                    let pivot = resolved.pivot_screen;

                    let mut verts = Vec::with_capacity(tris.len() * 3);
                    let mut idxs = Vec::with_capacity(tris.len() * 3);
                    for tri in tris {
                        let base = verts.len() as u32;
                        for [fx, fy] in tri {
                            // fy is 0=bottom..1=top; map to 2D Y-down and Unity bottom-up V.
                            let mut px = rx0 + fx * w;
                            let mut py = ry1 - fy * h;
                            if rotate {
                                let dx = px - pivot[0];
                                let dy = py - pivot[1];
                                px = pivot[0] + dx * rot_c - dy * rot_s;
                                py = pivot[1] + dx * rot_s + dy * rot_c;
                            }
                            verts.push(UiVertex {
                                position: [px, py],
                                uv: [u_min + fx * du, v_min + fy * dv],
                                color,
                            });
                        }
                        idxs.extend_from_slice(&[base, base + 1, base + 2]);
                    }
                    out.add_mesh(&verts, &idxs, texture);
                }
            }
        }
    }
}

fn emit_raw_image_2d(
    raw: &UguiRawImage,
    resolved: &ResolvedNode,
    color: [f32; 4],
    out: &mut UiDrawList,
) {
    let [x0, y0] = resolved.screen_min;
    let [x1, y1] = resolved.screen_max;
    let texture = raw.texture.map_or(UiTexture::White, UiTexture::Scene);
    let [ux, uy, uw, uh] = raw.uv_rect;
    emit_unity_uv_quad_2d(
        out,
        x0,
        y0,
        x1,
        y1,
        ux,
        uy,
        ux + uw,
        uy + uh,
        color,
        texture,
        resolved.rotation_z,
        resolved.pivot_screen,
    );
}

fn emit_text_2d(
    txt: &UguiText,
    fonts: &[super::UguiFont],
    resolved: &ResolvedNode,
    tint: [f32; 4],
    atlas: &mut GlyphAtlas,
    atlas_texture: UiTexture,
    out: &mut UiDrawList,
) {
    let rect_w = (resolved.screen_max[0] - resolved.screen_min[0]).max(0.0);
    let rect_h = (resolved.screen_max[1] - resolved.screen_min[1]).max(0.0);
    let glyphs = atlas.layout_text(txt, fonts, [rect_w, rect_h], resolved.canvas_scale);
    if glyphs.is_empty() {
        return;
    }

    let ox = resolved.screen_min[0];
    let oy = resolved.screen_min[1];
    let rotate = resolved.rotation_z.abs() >= 1e-5;
    let (rot_s, rot_c) = (-resolved.rotation_z).sin_cos();
    let pivot = resolved.pivot_screen;

    let mut verts = Vec::with_capacity(glyphs.len() * 4);
    let mut idxs = Vec::with_capacity(glyphs.len() * 6);
    for g in glyphs {
        let color = apply_tint_and_alpha(g.color, tint, resolved.alpha);
        if color[3] <= 1e-4 {
            continue;
        }
        let gx0 = ox + g.x;
        let gy0 = oy + g.y;
        let gx1 = gx0 + g.w;
        let gy1 = gy0 + g.h;
        let shear = if g.italic { g.h * 0.2 } else { 0.0 };
        let mut corners = [
            [gx0 + shear, gy0],
            [gx1 + shear, gy0],
            [gx1, gy1],
            [gx0, gy1],
        ];
        if rotate {
            for p in &mut corners {
                let dx = p[0] - pivot[0];
                let dy = p[1] - pivot[1];
                p[0] = pivot[0] + dx * rot_c - dy * rot_s;
                p[1] = pivot[1] + dx * rot_s + dy * rot_c;
            }
        }
        let base = verts.len() as u32;
        // GlyphAtlas is top-down: uv_min[1] = visual top, uv_max[1] = visual bottom.
        verts.push(UiVertex {
            position: corners[0],
            uv: [g.uv_min[0], g.uv_min[1]],
            color,
        });
        verts.push(UiVertex {
            position: corners[1],
            uv: [g.uv_max[0], g.uv_min[1]],
            color,
        });
        verts.push(UiVertex {
            position: corners[2],
            uv: [g.uv_max[0], g.uv_max[1]],
            color,
        });
        verts.push(UiVertex {
            position: corners[3],
            uv: [g.uv_min[0], g.uv_max[1]],
            color,
        });
        idxs.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    if !verts.is_empty() {
        out.add_mesh(&verts, &idxs, atlas_texture);
    }
}

fn fit_aspect_2d(
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    sprite_size: Option<[f32; 2]>,
) -> (f32, f32, f32, f32) {
    let Some([sw, sh]) = sprite_size else {
        return (x0, y0, x1, y1);
    };
    if sw <= 0.0 || sh <= 0.0 {
        return (x0, y0, x1, y1);
    }
    let w = x1 - x0;
    let h = y1 - y0;
    if w <= 0.0 || h <= 0.0 {
        return (x0, y0, x1, y1);
    }
    let sprite_aspect = sw / sh;
    let rect_aspect = w / h;
    if sprite_aspect > rect_aspect {
        let new_h = w / sprite_aspect;
        let pad = (h - new_h) * 0.5;
        (x0, y0 + pad, x1, y1 - pad)
    } else {
        let new_w = h * sprite_aspect;
        let pad = (w - new_w) * 0.5;
        (x0 + pad, y0, x1 - pad, y1)
    }
}

// ---------------------------------------------------------------------------
// 3D WorldSpace baking into RenderMesh (RenderLayer::Ui)
// ---------------------------------------------------------------------------

#[derive(Hash, PartialEq, Eq, Clone, Copy)]
struct WorldMatKey {
    texture: Option<usize>,
    color_bits: [u32; 4],
    queue: i32,
}

/// Convert all enabled `WorldSpace` canvases in `scene.ugui` into 3D [`RenderLayer::Ui`] meshes.
pub fn bake_world_canvases(scene: &mut RenderScene) {
    if !scene.ugui.has_world_space_canvases() {
        return;
    }

    let order = sorted_world_canvas_indices(&scene.ugui);
    if order.is_empty() {
        return;
    }

    // Snapshot the UguiScene so we can mutate `scene.materials`, `scene.meshes` and `scene.textures`.
    let ugui = scene.ugui.clone();
    let mut atlas = GlyphAtlas::new();
    let world_atlas_tex_idx = scene.textures.len();
    let mut atlas_used = false;
    let mut mat_cache: HashMap<WorldMatKey, usize> = HashMap::new();

    for canvas_idx in order {
        let canvas = &ugui.canvases[canvas_idx];
        let layout = compute_world_canvas_layout(&ugui, canvas_idx);
        if layout.nodes.is_empty() {
            continue;
        }

        let mut builder = WorldCanvasBuilder::new(3000 + canvas.sorting_order);
        let ref_ppu = canvas.scaler.reference_pixels_per_unit;
        let mut draw_order = 0u32;

        for resolved in &layout.nodes {
            let Some(node) = ugui.nodes.get(resolved.node_index) else {
                continue;
            };
            if resolved.alpha <= 1e-4 {
                continue;
            }
            if matches!(
                node.mask,
                Some(UguiMask::Mask {
                    show_mask_graphic: false
                })
            ) {
                continue;
            }
            let Some(graphic) = &node.graphic else {
                continue;
            };

            let z = WORLD_Z_STEP * draw_order as f32;
            let clip = resolved.canvas_clip_rect;

            match graphic {
                UguiGraphic::Image(img) => {
                    let color = [
                        img.color[0],
                        img.color[1],
                        img.color[2],
                        img.color[3] * resolved.alpha,
                    ];
                    if color[3] > 1e-4 {
                        let tex = img.sprite.and_then(|s| s.texture);
                        let mat_idx = get_or_create_world_material(
                            &mut scene.materials,
                            &mut mat_cache,
                            tex,
                            color,
                            builder.queue,
                        );
                        builder.begin_batch(mat_idx);
                        emit_image_3d(img, resolved, ref_ppu, z, clip, &mut builder);
                        draw_order += 1;
                    }
                }
                UguiGraphic::RawImage(raw) => {
                    let color = [
                        raw.color[0],
                        raw.color[1],
                        raw.color[2],
                        raw.color[3] * resolved.alpha,
                    ];
                    if color[3] > 1e-4 {
                        let mat_idx = get_or_create_world_material(
                            &mut scene.materials,
                            &mut mat_cache,
                            raw.texture,
                            color,
                            builder.queue,
                        );
                        builder.begin_batch(mat_idx);
                        let [ux, uy, uw, uh] = raw.uv_rect;
                        builder.push_clipped_quad(
                            resolved.min[0],
                            resolved.min[1],
                            resolved.max[0],
                            resolved.max[1],
                            ux,
                            uy,
                            ux + uw,
                            uy + uh,
                            z,
                            resolved.rotation_z,
                            resolved.pivot_world,
                            clip,
                        );
                        draw_order += 1;
                    }
                }
                UguiGraphic::Text(txt) => {
                    let rect_w = (resolved.max[0] - resolved.min[0]).max(0.0);
                    let rect_h = (resolved.max[1] - resolved.min[1]).max(0.0);
                    let glyphs = atlas.layout_text(txt, &ugui.fonts, [rect_w, rect_h], 1.0);
                    if !glyphs.is_empty() {
                        atlas_used = true;
                        for g in glyphs {
                            let color = [
                                g.color[0],
                                g.color[1],
                                g.color[2],
                                g.color[3] * resolved.alpha,
                            ];
                            if color[3] <= 1e-4 {
                                continue;
                            }
                            let mat_idx = get_or_create_world_material(
                                &mut scene.materials,
                                &mut mat_cache,
                                Some(world_atlas_tex_idx),
                                color,
                                builder.queue,
                            );
                            builder.begin_batch(mat_idx);

                            // Convert top-down glyph offset (g.x, g.y) into Y-up canvas coords.
                            let gx0 = resolved.min[0] + g.x;
                            let gx1 = gx0 + g.w;
                            let gy_top = resolved.max[1] - g.y;
                            let gy_bot = gy_top - g.h;
                            // GlyphAtlas is top-down: row 0 = top (v_top = uv_min[1]),
                            // row h-1 = bottom (v_bottom = uv_max[1]).
                            // In 3D +Y-up: top (+Y) vertex gets v_top, bottom (-Y) vertex gets v_bottom.
                            builder.push_clipped_quad(
                                gx0,
                                gy_bot,
                                gx1,
                                gy_top,
                                g.uv_min[0],
                                g.uv_max[1], // v_bottom -> bottom (-Y) vertex
                                g.uv_max[0],
                                g.uv_min[1], // v_top -> top (+Y) vertex
                                z,
                                resolved.rotation_z,
                                resolved.pivot_world,
                                clip,
                            );
                        }
                        draw_order += 1;
                    }
                }
            }
        }

        if let Some(mesh) = builder.finish(canvas.world_transform) {
            scene.meshes.push(mesh);
        }
    }

    if atlas_used {
        scene.textures.push(Texture {
            width: atlas.width(),
            height: atlas.height(),
            data: atlas.pixels().to_vec(),
            name: "ugui_world_glyph_atlas".to_string(),
            srgb: true,
        });
    }
}

fn get_or_create_world_material(
    materials: &mut Vec<Material>,
    cache: &mut HashMap<WorldMatKey, usize>,
    texture: Option<usize>,
    color: [f32; 4],
    queue: i32,
) -> usize {
    let key = WorldMatKey {
        texture,
        color_bits: [
            color[0].to_bits(),
            color[1].to_bits(),
            color[2].to_bits(),
            color[3].to_bits(),
        ],
        queue,
    };
    if let Some(&idx) = cache.get(&key) {
        return idx;
    }
    let idx = materials.len();
    materials.push(Material {
        color,
        main_texture: texture,
        surface: Surface::Transparent,
        queue,
        shader: "UI/Default".to_string(),
        name: format!("uGUI World Material {idx}"),
        unlit: true,
        ..Default::default()
    });
    cache.insert(key, idx);
    idx
}

struct WorldCanvasBuilder {
    queue: i32,
    vertex_data: Vec<f32>,
    indices: Vec<u32>,
    submeshes: Vec<SubMesh>,
    current_material: Option<usize>,
}

impl WorldCanvasBuilder {
    fn new(queue: i32) -> Self {
        Self {
            queue,
            vertex_data: Vec::new(),
            indices: Vec::new(),
            submeshes: Vec::new(),
            current_material: None,
        }
    }

    fn begin_batch(&mut self, material: usize) {
        self.current_material = Some(material);
    }

    fn push_vertex(&mut self, pos: [f32; 3], uv: [f32; 2]) -> u32 {
        let idx = (self.vertex_data.len() / 11) as u32;
        self.vertex_data.extend_from_slice(&[
            pos[0], pos[1], pos[2], // position
            0.0, 0.0, 1.0, // normal (+Z)
            1.0, 0.0, 0.0, // tangent (+X)
            uv[0], uv[1], // uv
        ]);
        idx
    }

    fn push_triangle_indices(&mut self, i0: u32, i1: u32, i2: u32) {
        let Some(mat) = self.current_material else {
            return;
        };
        let start = self.indices.len() as u32;
        self.indices.extend_from_slice(&[i0, i1, i2]);
        if let Some(last) = self.submeshes.last_mut() {
            if last.material == mat && last.index_start + last.index_count == start {
                last.index_count += 3;
                return;
            }
        }
        self.submeshes.push(SubMesh {
            index_start: start,
            index_count: 3,
            material: mat,
        });
    }

    /// Push a Y-up quad `[x0, y0]..[x1, y1]` with bottom-edge `v_bot` and top-edge `v_top`,
    /// applying optional rotation around `pivot` and software clipping against `clip`.
    #[allow(clippy::too_many_arguments)]
    fn push_clipped_quad(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        u0: f32,
        v_bot: f32,
        u1: f32,
        v_top: f32,
        z: f32,
        rotation_z: f32,
        pivot: [f32; 2],
        clip: Option<[f32; 4]>,
    ) {
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        // Fast path: axis-aligned quad clipping without rotation.
        if rotation_z.abs() < 1e-5 {
            let (cx0, cy0, cx1, cy1, cu0, cv_bot, cu1, cv_top) = if let Some(c) = clip {
                let nx0 = x0.max(c[0]);
                let ny0 = y0.max(c[1]);
                let nx1 = x1.min(c[2]);
                let ny1 = y1.min(c[3]);
                if nx1 <= nx0 || ny1 <= ny0 {
                    return;
                }
                let inv_w = 1.0 / (x1 - x0);
                let inv_h = 1.0 / (y1 - y0);
                let fx0 = (nx0 - x0) * inv_w;
                let fx1 = (nx1 - x0) * inv_w;
                let fy0 = (ny0 - y0) * inv_h;
                let fy1 = (ny1 - y0) * inv_h;
                (
                    nx0,
                    ny0,
                    nx1,
                    ny1,
                    u0 + (u1 - u0) * fx0,
                    v_bot + (v_top - v_bot) * fy0,
                    u0 + (u1 - u0) * fx1,
                    v_bot + (v_top - v_bot) * fy1,
                )
            } else {
                (x0, y0, x1, y1, u0, v_bot, u1, v_top)
            };

            let v0 = self.push_vertex([cx0, cy0, z], [cu0, cv_bot]);
            let v1 = self.push_vertex([cx1, cy0, z], [cu1, cv_bot]);
            let v2 = self.push_vertex([cx1, cy1, z], [cu1, cv_top]);
            let v3 = self.push_vertex([cx0, cy1, z], [cu0, cv_top]);
            self.push_triangle_indices(v0, v1, v2);
            self.push_triangle_indices(v0, v2, v3);
            return;
        }

        // Rotated quad: build 4 vertices in canvas Y-up space, clip polygon if needed, fan-triangulate.
        let (s, c) = rotation_z.sin_cos();
        let rot = |x: f32, y: f32| -> [f32; 2] {
            let dx = x - pivot[0];
            let dy = y - pivot[1];
            [pivot[0] + dx * c - dy * s, pivot[1] + dx * s + dy * c]
        };
        let poly = vec![
            (rot(x0, y0), [u0, v_bot]),
            (rot(x1, y0), [u1, v_bot]),
            (rot(x1, y1), [u1, v_top]),
            (rot(x0, y1), [u0, v_top]),
        ];
        self.push_clipped_polygon(poly, z, clip);
    }

    fn push_clipped_polygon(
        &mut self,
        mut poly: Vec<([f32; 2], [f32; 2])>,
        z: f32,
        clip: Option<[f32; 4]>,
    ) {
        if let Some(c) = clip {
            poly = clip_polygon_to_rect(poly, c);
        }
        if poly.len() < 3 {
            return;
        }
        let ids: Vec<u32> = poly
            .into_iter()
            .map(|(p, uv)| self.push_vertex([p[0], p[1], z], uv))
            .collect();
        for i in 1..ids.len() - 1 {
            self.push_triangle_indices(ids[0], ids[i], ids[i + 1]);
        }
    }

    fn finish(self, transform: unity_render_core::math::Mat4) -> Option<RenderMesh> {
        if self.indices.is_empty() {
            return None;
        }
        let vertex_count = (self.vertex_data.len() / 11) as u32;
        Some(RenderMesh {
            vertex_data: self.vertex_data,
            vertex_count,
            indices: self.indices,
            submeshes: self.submeshes,
            transform,
            layer: RenderLayer::Ui,
            ..Default::default()
        })
    }
}

fn emit_image_3d(
    img: &UguiImage,
    resolved: &ResolvedNode,
    ref_ppu: f32,
    z: f32,
    clip: Option<[f32; 4]>,
    builder: &mut WorldCanvasBuilder,
) {
    let [x0, y0] = resolved.min;
    let [x1, y1] = resolved.max;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (u_min, v_min, u_max, v_max) = match img.sprite {
        Some(sp) => (sp.uv_min[0], sp.uv_min[1], sp.uv_max[0], sp.uv_max[1]),
        None => (0.0, 0.0, 1.0, 1.0),
    };

    match img.image_type {
        UguiImageType::Simple => {
            let (rx0, ry0, rx1, ry1) = if img.preserve_aspect {
                fit_aspect_2d(x0, y0, x1, y1, img.sprite.map(|s| s.rect_size))
            } else {
                (x0, y0, x1, y1)
            };
            builder.push_clipped_quad(
                rx0,
                ry0,
                rx1,
                ry1,
                u_min,
                v_min,
                u_max,
                v_max,
                z,
                resolved.rotation_z,
                resolved.pivot_world,
                clip,
            );
        }
        UguiImageType::Sliced => {
            let Some(sp) = img.sprite.filter(|s| {
                s.rect_size[0] > 0.0 && s.rect_size[1] > 0.0 && s.border.iter().any(|&b| b > 0.0)
            }) else {
                builder.push_clipped_quad(
                    x0,
                    y0,
                    x1,
                    y1,
                    u_min,
                    v_min,
                    u_max,
                    v_max,
                    z,
                    resolved.rotation_z,
                    resolved.pivot_world,
                    clip,
                );
                return;
            };
            let ppu = sp.pixels_per_unit.max(1e-4);
            let border_scale = (ref_ppu / ppu) * img.pixels_per_unit_multiplier.max(1e-4);
            let [bl_px, bb_px, br_px, bt_px] = sp.border;
            let w = x1 - x0;
            let h = y1 - y0;
            let mut l = bl_px.max(0.0) * border_scale;
            let mut r = br_px.max(0.0) * border_scale;
            let mut b = bb_px.max(0.0) * border_scale;
            let mut t = bt_px.max(0.0) * border_scale;
            if l + r > w && (l + r) > 0.0 {
                let k = w / (l + r);
                l *= k;
                r *= k;
            }
            if t + b > h && (t + b) > 0.0 {
                let k = h / (t + b);
                t *= k;
                b *= k;
            }

            let xs = [x0, x0 + l, x1 - r, x1];
            let ys = [y0, y0 + b, y1 - t, y1];
            let du = u_max - u_min;
            let dv = v_max - v_min;
            let us = [
                u_min,
                u_min + (bl_px / sp.rect_size[0]).clamp(0.0, 1.0) * du,
                u_max - (br_px / sp.rect_size[0]).clamp(0.0, 1.0) * du,
                u_max,
            ];
            let vs = [
                v_min,
                v_min + (bb_px / sp.rect_size[1]).clamp(0.0, 1.0) * dv,
                v_max - (bt_px / sp.rect_size[1]).clamp(0.0, 1.0) * dv,
                v_max,
            ];

            for row in 0..3 {
                for col in 0..3 {
                    if row == 1 && col == 1 && !img.fill_center {
                        continue;
                    }
                    builder.push_clipped_quad(
                        xs[col],
                        ys[row],
                        xs[col + 1],
                        ys[row + 1],
                        us[col],
                        vs[row],
                        us[col + 1],
                        vs[row + 1],
                        z,
                        resolved.rotation_z,
                        resolved.pivot_world,
                        clip,
                    );
                }
            }
        }
        UguiImageType::Tiled => {
            let (tile_w, tile_h) = match img.sprite {
                Some(sp) if sp.rect_size[0] > 0.0 && sp.rect_size[1] > 0.0 => {
                    let ppu = sp.pixels_per_unit.max(1e-4);
                    let s = (ref_ppu / ppu) * img.pixels_per_unit_multiplier.max(1e-4);
                    (
                        (sp.rect_size[0] * s).max(1.0),
                        (sp.rect_size[1] * s).max(1.0),
                    )
                }
                _ => ((x1 - x0).max(1.0), (y1 - y0).max(1.0)),
            };
            let w = x1 - x0;
            let h = y1 - y0;
            let cols = ((w / tile_w).ceil() as usize).clamp(1, MAX_TILED_CELLS_PER_AXIS);
            let rows = ((h / tile_h).ceil() as usize).clamp(1, MAX_TILED_CELLS_PER_AXIS);
            let du = u_max - u_min;
            let dv = v_max - v_min;

            for r in 0..rows {
                let qy0 = y0 + r as f32 * tile_h;
                if qy0 >= y1 {
                    break;
                }
                let qy1 = (qy0 + tile_h).min(y1);
                let fy = ((qy1 - qy0) / tile_h).clamp(0.0, 1.0);
                for c in 0..cols {
                    let qx0 = x0 + c as f32 * tile_w;
                    if qx0 >= x1 {
                        break;
                    }
                    let qx1 = (qx0 + tile_w).min(x1);
                    let fx = ((qx1 - qx0) / tile_w).clamp(0.0, 1.0);
                    builder.push_clipped_quad(
                        qx0,
                        qy0,
                        qx1,
                        qy1,
                        u_min,
                        v_min,
                        u_min + du * fx,
                        v_min + dv * fy,
                        z,
                        resolved.rotation_z,
                        resolved.pivot_world,
                        clip,
                    );
                }
            }
        }
        UguiImageType::Filled => {
            let amount = img.fill_amount.clamp(0.0, 1.0);
            if amount <= 1e-5 {
                return;
            }
            if amount >= 1.0 - 1e-5 {
                builder.push_clipped_quad(
                    x0,
                    y0,
                    x1,
                    y1,
                    u_min,
                    v_min,
                    u_max,
                    v_max,
                    z,
                    resolved.rotation_z,
                    resolved.pivot_world,
                    clip,
                );
                return;
            }
            let (rx0, ry0, rx1, ry1) = if img.preserve_aspect {
                fit_aspect_2d(x0, y0, x1, y1, img.sprite.map(|s| s.rect_size))
            } else {
                (x0, y0, x1, y1)
            };
            let w = rx1 - rx0;
            let h = ry1 - ry0;
            let du = u_max - u_min;
            let dv = v_max - v_min;

            match img.fill_method {
                UguiFillMethod::Horizontal => {
                    let (fx0, fx1) = if img.fill_origin == 1 {
                        (1.0 - amount, 1.0)
                    } else {
                        (0.0, amount)
                    };
                    builder.push_clipped_quad(
                        rx0 + fx0 * w,
                        ry0,
                        rx0 + fx1 * w,
                        ry1,
                        u_min + fx0 * du,
                        v_min,
                        u_min + fx1 * du,
                        v_max,
                        z,
                        resolved.rotation_z,
                        resolved.pivot_world,
                        clip,
                    );
                }
                UguiFillMethod::Vertical => {
                    let (fy0, fy1) = if img.fill_origin == 1 {
                        (1.0 - amount, 1.0)
                    } else {
                        (0.0, amount)
                    };
                    builder.push_clipped_quad(
                        rx0,
                        ry0 + fy0 * h,
                        rx1,
                        ry0 + fy1 * h,
                        u_min,
                        v_min + fy0 * dv,
                        u_max,
                        v_min + fy1 * dv,
                        z,
                        resolved.rotation_z,
                        resolved.pivot_world,
                        clip,
                    );
                }
                UguiFillMethod::Radial90
                | UguiFillMethod::Radial180
                | UguiFillMethod::Radial360 => {
                    let tris = radial_fill_unit_triangles(
                        img.fill_method,
                        img.fill_origin,
                        amount,
                        img.fill_clockwise,
                    );
                    let rotate = resolved.rotation_z.abs() >= 1e-5;
                    let (s, c) = resolved.rotation_z.sin_cos();
                    let pivot = resolved.pivot_world;
                    for tri in tris {
                        let poly: Vec<([f32; 2], [f32; 2])> = tri
                            .into_iter()
                            .map(|[fx, fy]| {
                                let mut px = rx0 + fx * w;
                                let mut py = ry0 + fy * h;
                                if rotate {
                                    let dx = px - pivot[0];
                                    let dy = py - pivot[1];
                                    px = pivot[0] + dx * c - dy * s;
                                    py = pivot[1] + dx * s + dy * c;
                                }
                                ([px, py], [u_min + fx * du, v_min + fy * dv])
                            })
                            .collect();
                        builder.push_clipped_polygon(poly, z, clip);
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Exact radial fill triangulation & Sutherland-Hodgman software clipping
// ---------------------------------------------------------------------------

/// Triangulate a Unity radial fill inside the unit square `[0, 1] × [0, 1]` (Y-up: `0` = bottom,
/// `1` = top). Each returned triangle is `[[fx0, fy0], [fx1, fy1], [fx2, fy2]]`.
fn radial_fill_unit_triangles(
    method: UguiFillMethod,
    origin: i32,
    amount: f32,
    clockwise: bool,
) -> Vec<[[f32; 2]; 3]> {
    let (pivot, start, sweep) = match method {
        UguiFillMethod::Radial90 => {
            let sweep = FRAC_PI_2 * amount;
            match origin.rem_euclid(4) {
                0 => ([0.0, 0.0], if clockwise { FRAC_PI_2 } else { 0.0 }, sweep),
                1 => ([0.0, 1.0], if clockwise { 0.0 } else { -FRAC_PI_2 }, sweep),
                2 => ([1.0, 1.0], if clockwise { -FRAC_PI_2 } else { -PI }, sweep),
                _ => ([1.0, 0.0], if clockwise { PI } else { FRAC_PI_2 }, sweep),
            }
        }
        UguiFillMethod::Radial180 => {
            let sweep = PI * amount;
            match origin.rem_euclid(4) {
                0 => ([0.5, 0.0], if clockwise { PI } else { 0.0 }, sweep),
                1 => (
                    [0.0, 0.5],
                    if clockwise { FRAC_PI_2 } else { -FRAC_PI_2 },
                    sweep,
                ),
                2 => ([0.5, 1.0], if clockwise { 0.0 } else { -PI }, sweep),
                _ => (
                    [1.0, 0.5],
                    if clockwise {
                        3.0 * FRAC_PI_2
                    } else {
                        FRAC_PI_2
                    },
                    sweep,
                ),
            }
        }
        UguiFillMethod::Radial360 => {
            let sweep = TAU * amount;
            let start = match origin.rem_euclid(4) {
                0 => -FRAC_PI_2, // Bottom
                1 => 0.0,        // Right
                2 => FRAC_PI_2,  // Top
                _ => PI,         // Left
            };
            ([0.5, 0.5], start, sweep)
        }
        _ => return Vec::new(),
    };

    if sweep <= 1e-5 {
        return Vec::new();
    }

    let corners = [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let mut deltas = vec![0.0f32, sweep];
    for [cx, cy] in corners {
        let dx = cx - pivot[0];
        let dy = cy - pivot[1];
        if dx * dx + dy * dy < 1e-8 {
            continue;
        }
        let angle = dy.atan2(dx);
        let d = if clockwise {
            (start - angle).rem_euclid(TAU)
        } else {
            (angle - start).rem_euclid(TAU)
        };
        if d > 1e-5 && d < sweep - 1e-5 {
            deltas.push(d);
        }
    }
    deltas.sort_by(|a, b| a.total_cmp(b));
    deltas.dedup_by(|a, b| (*a - *b).abs() < 1e-5);

    let mut tris = Vec::with_capacity(deltas.len());
    for pair in deltas.windows(2) {
        let a0 = if clockwise {
            start - pair[0]
        } else {
            start + pair[0]
        };
        let a1 = if clockwise {
            start - pair[1]
        } else {
            start + pair[1]
        };
        let p0 = ray_unit_square_hit(pivot, a0);
        let p1 = ray_unit_square_hit(pivot, a1);
        if clockwise {
            tris.push([pivot, p1, p0]);
        } else {
            tris.push([pivot, p0, p1]);
        }
    }
    tris
}

/// Intersect a ray from `origin` (inside/on `[0, 1] × [0, 1]`) along `angle` with the square boundary.
fn ray_unit_square_hit(origin: [f32; 2], angle: f32) -> [f32; 2] {
    let (dy, dx) = angle.sin_cos();
    let tx = if dx > 1e-6 {
        (1.0 - origin[0]) / dx
    } else if dx < -1e-6 {
        (0.0 - origin[0]) / dx
    } else {
        f32::INFINITY
    };
    let ty = if dy > 1e-6 {
        (1.0 - origin[1]) / dy
    } else if dy < -1e-6 {
        (0.0 - origin[1]) / dy
    } else {
        f32::INFINITY
    };
    let t = tx.min(ty).max(0.0);
    [
        (origin[0] + dx * t).clamp(0.0, 1.0),
        (origin[1] + dy * t).clamp(0.0, 1.0),
    ]
}

/// Clip a 2D polygon with interpolated UVs against an axis-aligned rectangle `[x0, y0, x1, y1]`.
fn clip_polygon_to_rect(
    mut poly: Vec<([f32; 2], [f32; 2])>,
    rect: [f32; 4],
) -> Vec<([f32; 2], [f32; 2])> {
    let [min_x, min_y, max_x, max_y] = rect;
    if max_x <= min_x || max_y <= min_y {
        return Vec::new();
    }
    // Clip sequentially against x >= min_x, x <= max_x, y >= min_y, y <= max_y.
    poly = clip_half_plane(poly, |p| p[0] - min_x);
    poly = clip_half_plane(poly, |p| max_x - p[0]);
    poly = clip_half_plane(poly, |p| p[1] - min_y);
    poly = clip_half_plane(poly, |p| max_y - p[1]);
    poly
}

fn clip_half_plane(
    poly: Vec<([f32; 2], [f32; 2])>,
    signed_dist: impl Fn([f32; 2]) -> f32,
) -> Vec<([f32; 2], [f32; 2])> {
    if poly.is_empty() {
        return poly;
    }
    let mut out = Vec::with_capacity(poly.len() + 1);
    let n = poly.len();
    for i in 0..n {
        let (a_p, a_uv) = poly[i];
        let (b_p, b_uv) = poly[(i + 1) % n];
        let da = signed_dist(a_p);
        let db = signed_dist(b_p);
        let a_in = da >= 0.0;
        let b_in = db >= 0.0;
        if a_in && b_in {
            out.push((b_p, b_uv));
        } else if a_in && !b_in {
            let t = (da / (da - db)).clamp(0.0, 1.0);
            out.push((lerp2(a_p, b_p, t), lerp2(a_uv, b_uv, t)));
        } else if !a_in && b_in {
            let t = (da / (da - db)).clamp(0.0, 1.0);
            out.push((lerp2(a_p, b_p, t), lerp2(a_uv, b_uv, t)));
            out.push((b_p, b_uv));
        }
    }
    out
}

#[inline]
fn lerp2(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}
