use super::*;
use unity_render_core::math::Mat4;
use unity_render_core::model::{RenderLayer, RenderScene, Surface};
use unity_render_core::ui::{UiDrawList, UiTexture};

fn approx(a: f32, b: f32, eps: f32) -> bool {
    (a - b).abs() <= eps
}

fn approx2(a: [f32; 2], b: [f32; 2], eps: f32) -> bool {
    approx(a[0], b[0], eps) && approx(a[1], b[1], eps)
}

// ---------------------------------------------------------------------------
// 1. CanvasScaler
// ---------------------------------------------------------------------------

#[test]
fn canvas_scaler_all_modes() {
    // ConstantPixelSize
    let constant = CanvasScalerConfig {
        ui_scale_mode: UiScaleMode::ConstantPixelSize,
        scale_factor: 1.5,
        ..Default::default()
    };
    assert!(approx(constant.compute_scale(1920.0, 1080.0), 1.5, 1e-5));
    assert!(approx(constant.compute_scale(800.0, 600.0), 1.5, 1e-5));

    // ScaleWithScreenSize: MatchWidthOrHeight (width=0, height=1, mid=0.5)
    let mut match_cfg = CanvasScalerConfig {
        ui_scale_mode: UiScaleMode::ScaleWithScreenSize,
        reference_resolution: [1920.0, 1080.0],
        screen_match_mode: ScreenMatchMode::MatchWidthOrHeight,
        match_width_or_height: 0.0,
        ..Default::default()
    };
    // 960x1080 -> width ratio 0.5, height ratio 1.0
    assert!(approx(match_cfg.compute_scale(960.0, 1080.0), 0.5, 1e-5));
    match_cfg.match_width_or_height = 1.0;
    assert!(approx(match_cfg.compute_scale(960.0, 1080.0), 1.0, 1e-5));
    match_cfg.match_width_or_height = 0.5;
    assert!(approx(
        match_cfg.compute_scale(960.0, 1080.0),
        (0.5_f32).sqrt(),
        1e-5
    ));

    // Expand = min(w/ref_w, h/ref_h)
    let expand = CanvasScalerConfig {
        ui_scale_mode: UiScaleMode::ScaleWithScreenSize,
        reference_resolution: [800.0, 600.0],
        screen_match_mode: ScreenMatchMode::Expand,
        ..Default::default()
    };
    // 1600/800 = 2.0, 900/600 = 1.5 -> min = 1.5
    assert!(approx(expand.compute_scale(1600.0, 900.0), 1.5, 1e-5));

    // Shrink = max(w/ref_w, h/ref_h)
    let shrink = CanvasScalerConfig {
        ui_scale_mode: UiScaleMode::ScaleWithScreenSize,
        reference_resolution: [800.0, 600.0],
        screen_match_mode: ScreenMatchMode::Shrink,
        ..Default::default()
    };
    assert!(approx(shrink.compute_scale(1600.0, 900.0), 2.0, 1e-5));
}

// ---------------------------------------------------------------------------
// 2. RectTransform layout math (stretch, corner pin, nested)
// ---------------------------------------------------------------------------

#[test]
fn rect_transform_stretch_corner_pin_and_nested() {
    let mut scene = UguiScene::default();
    // Node 0: full stretch with 20px horizontal margin, 40px vertical margin on 800x600 canvas.
    scene.nodes.push(UguiNode {
        id: 1,
        name: "StretchPanel".into(),
        rect: RectTransformData {
            anchor_min: [0.0, 0.0],
            anchor_max: [1.0, 1.0],
            anchored_position: [0.0, 0.0],
            size_delta: [-40.0, -80.0],
            pivot: [0.5, 0.5],
            ..Default::default()
        },
        children: vec![1],
        ..Default::default()
    });
    // Node 1: child pinned to top-left corner of StretchPanel, 100x50, offset (10, -15).
    scene.nodes.push(UguiNode {
        id: 2,
        name: "TopLeftBadge".into(),
        rect: RectTransformData {
            anchor_min: [0.0, 1.0],
            anchor_max: [0.0, 1.0],
            anchored_position: [10.0, -15.0],
            size_delta: [100.0, 50.0],
            pivot: [0.0, 1.0],
            ..Default::default()
        },
        ..Default::default()
    });
    scene.canvases.push(UguiCanvas {
        name: "Canvas".into(),
        root_nodes: vec![0],
        ..Default::default()
    });

    let layout = layout::compute_screen_layout(&scene, 800, 600);
    assert_eq!(layout.nodes.len(), 2);

    // StretchPanel: canvas [20, 40]..[780, 560], screen [20, 40]..[780, 560]
    let p = &layout.nodes[0];
    assert!(approx2(p.min, [20.0, 40.0], 1e-4));
    assert!(approx2(p.max, [780.0, 560.0], 1e-4));
    assert!(approx2(p.screen_min, [20.0, 40.0], 1e-4));
    assert!(approx2(p.screen_max, [780.0, 560.0], 1e-4));

    // TopLeftBadge: parent top-left is (20, 560) in Y-up -> pivot (30, 545), size (100, 50)
    // Canvas Y-up: [30, 495]..[130, 545]; Screen Y-down: [30, 55]..[130, 105].
    let c = &layout.nodes[1];
    assert!(approx2(c.min, [30.0, 495.0], 1e-4));
    assert!(approx2(c.max, [130.0, 545.0], 1e-4));
    assert!(approx2(c.screen_min, [30.0, 55.0], 1e-4));
    assert!(approx2(c.screen_max, [130.0, 105.0], 1e-4));
}

// ---------------------------------------------------------------------------
// 3. Layout groups (Horizontal, Vertical, Grid) + LayoutElement
// ---------------------------------------------------------------------------

#[test]
fn horizontal_vertical_and_grid_layout_groups_with_layout_element() {
    // --- HorizontalLayoutGroup with flexible LayoutElement & ignored child ---
    let mut scene = UguiScene::default();
    scene.nodes.push(UguiNode {
        id: 1,
        name: "HBox".into(),
        rect: RectTransformData {
            anchor_min: [0.0, 0.0],
            anchor_max: [0.0, 0.0],
            pivot: [0.0, 0.0],
            size_delta: [320.0, 100.0],
            ..Default::default()
        },
        children: vec![1, 2, 3],
        layout_group: Some(UguiLayoutGroup::Horizontal(UguiLinearLayout {
            padding: [10.0, 10.0, 5.0, 5.0], // inner: 300 x 90
            spacing: 10.0,                   // 2 active children -> available = 290
            child_control_width: true,
            child_control_height: true,
            child_force_expand_width: false,
            child_force_expand_height: true,
            child_alignment: UguiTextAlignment::UpperLeft,
            reverse_arrangement: false,
        })),
        ..Default::default()
    });
    // Child 1: fixed preferred width 90, flex 0
    scene.nodes.push(UguiNode {
        id: 2,
        name: "Fixed".into(),
        layout_element: Some(UguiLayoutElement {
            preferred_width: 90.0,
            flexible_width: 0.0,
            ..Default::default()
        }),
        ..Default::default()
    });
    // Child 2: preferred width 50, flex 1 -> gets remaining 200 -> width 200
    scene.nodes.push(UguiNode {
        id: 3,
        name: "Flex".into(),
        layout_element: Some(UguiLayoutElement {
            preferred_width: 50.0,
            flexible_width: 1.0,
            ..Default::default()
        }),
        ..Default::default()
    });
    // Child 3: ignored by layout
    scene.nodes.push(UguiNode {
        id: 4,
        name: "Ignored".into(),
        rect: RectTransformData {
            anchor_min: [0.0, 0.0],
            anchor_max: [0.0, 0.0],
            pivot: [0.0, 0.0],
            anchored_position: [5.0, 5.0],
            size_delta: [20.0, 20.0],
            ..Default::default()
        },
        layout_element: Some(UguiLayoutElement {
            ignore_layout: true,
            ..Default::default()
        }),
        ..Default::default()
    });
    scene.canvases.push(UguiCanvas {
        root_nodes: vec![0],
        ..Default::default()
    });

    let layout = layout::compute_screen_layout(&scene, 800, 600);
    let fixed = layout.find_node(1).unwrap();
    let flex = layout.find_node(2).unwrap();
    let ignored = layout.find_node(3).unwrap();
    assert!(approx2(fixed.min, [10.0, 5.0], 1e-4));
    assert!(approx2(fixed.max, [100.0, 95.0], 1e-4));
    assert!(approx2(flex.min, [110.0, 5.0], 1e-4));
    assert!(approx2(flex.max, [310.0, 95.0], 1e-4));
    assert!(approx2(ignored.min, [5.0, 5.0], 1e-4));
    assert!(approx2(ignored.max, [25.0, 25.0], 1e-4));

    // --- VerticalLayoutGroup (grows top-to-bottom) ---
    let mut vscene = UguiScene::default();
    vscene.nodes.push(UguiNode {
        id: 10,
        name: "VBox".into(),
        rect: RectTransformData {
            anchor_min: [0.0, 0.0],
            anchor_max: [0.0, 0.0],
            pivot: [0.0, 0.0],
            size_delta: [200.0, 300.0],
            ..Default::default()
        },
        children: vec![1, 2],
        layout_group: Some(UguiLayoutGroup::Vertical(UguiLinearLayout {
            padding: [10.0, 10.0, 20.0, 10.0],
            spacing: 15.0,
            child_control_width: true,
            child_control_height: false,
            child_force_expand_width: true,
            child_force_expand_height: false,
            child_alignment: UguiTextAlignment::UpperLeft,
            reverse_arrangement: false,
        })),
        ..Default::default()
    });
    vscene.nodes.push(UguiNode {
        id: 11,
        rect: RectTransformData {
            size_delta: [50.0, 40.0],
            ..Default::default()
        },
        ..Default::default()
    });
    vscene.nodes.push(UguiNode {
        id: 12,
        rect: RectTransformData {
            size_delta: [50.0, 60.0],
            ..Default::default()
        },
        ..Default::default()
    });
    vscene.canvases.push(UguiCanvas {
        root_nodes: vec![0],
        ..Default::default()
    });

    let vlayout = layout::compute_screen_layout(&vscene, 800, 600);
    let top_child = vlayout.find_node(1).unwrap();
    let second_child = vlayout.find_node(2).unwrap();
    // VBox top = 300, pad_t = 20 -> first child y in [240..280], spacing 15 -> second [165..225].
    assert!(approx2(top_child.min, [10.0, 240.0], 1e-4));
    assert!(approx2(top_child.max, [190.0, 280.0], 1e-4));
    assert!(approx2(second_child.min, [10.0, 165.0], 1e-4));
    assert!(approx2(second_child.max, [190.0, 225.0], 1e-4));

    // --- GridLayoutGroup (FixedColumnCount = 2, 4 items) ---
    let mut gscene = UguiScene::default();
    gscene.nodes.push(UguiNode {
        id: 20,
        name: "Grid".into(),
        rect: RectTransformData {
            anchor_min: [0.0, 0.0],
            anchor_max: [0.0, 0.0],
            pivot: [0.0, 0.0],
            size_delta: [200.0, 200.0],
            ..Default::default()
        },
        children: vec![1, 2, 3, 4],
        layout_group: Some(UguiLayoutGroup::Grid(UguiGridLayout {
            padding: [10.0, 10.0, 10.0, 10.0],
            child_alignment: UguiTextAlignment::UpperLeft,
            cell_size: [40.0, 30.0],
            spacing: [10.0, 5.0],
            start_corner: 0,
            start_axis: 0,
            constraint: 1, // FixedColumnCount
            constraint_count: 2,
        })),
        ..Default::default()
    });
    for i in 1..=4 {
        gscene.nodes.push(UguiNode {
            id: 20 + i,
            ..Default::default()
        });
    }
    gscene.canvases.push(UguiCanvas {
        root_nodes: vec![0],
        ..Default::default()
    });

    let glayout = layout::compute_screen_layout(&gscene, 800, 600);
    // Row 0 (top = 190..160): col 0 x=[10..50], col 1 x=[60..100]
    // Row 1 (top = 155..125): col 0 x=[10..50], col 1 x=[60..100]
    assert!(approx2(
        glayout.find_node(1).unwrap().min,
        [10.0, 160.0],
        1e-4
    ));
    assert!(approx2(
        glayout.find_node(2).unwrap().min,
        [60.0, 160.0],
        1e-4
    ));
    assert!(approx2(
        glayout.find_node(3).unwrap().min,
        [10.0, 125.0],
        1e-4
    ));
    assert!(approx2(
        glayout.find_node(4).unwrap().min,
        [60.0, 125.0],
        1e-4
    ));
}

// ---------------------------------------------------------------------------
// 4. Image modes: Simple (with preserve_aspect & UV check), Sliced (9 quads = 54 indices),
//    Tiled, Filled (Horizontal, Vertical, Radial360)
// ---------------------------------------------------------------------------

fn single_image_scene(img: UguiImage, size: [f32; 2]) -> UguiScene {
    let mut scene = UguiScene::default();
    scene.nodes.push(UguiNode {
        id: 1,
        name: "Img".into(),
        rect: RectTransformData {
            anchor_min: [0.0, 1.0],
            anchor_max: [0.0, 1.0],
            pivot: [0.0, 1.0],
            size_delta: size,
            ..Default::default()
        },
        graphic: Some(UguiGraphic::Image(img)),
        ..Default::default()
    });
    scene.canvases.push(UguiCanvas {
        root_nodes: vec![0],
        ..Default::default()
    });
    scene
}

#[test]
fn image_simple_uv_orientation_and_preserve_aspect() {
    // Unity sprite with uv_min = [0.25, 0.1], uv_max = [0.75, 0.9] (bottom-up V).
    let sprite = UguiSprite {
        texture: Some(3),
        uv_min: [0.25, 0.1],
        uv_max: [0.75, 0.9],
        border: [0.0; 4],
        rect_size: [100.0, 50.0], // 2:1 aspect
        pixels_per_unit: 100.0,
    };
    let scene = single_image_scene(
        UguiImage {
            sprite: Some(sprite),
            image_type: UguiImageType::Simple,
            preserve_aspect: true,
            ..Default::default()
        },
        [200.0, 200.0], // 1:1 box -> 2:1 sprite fits as 200x100 centered at y=[50..150]
    );
    let mut atlas = GlyphAtlas::new();
    let mut out = UiDrawList::new();
    let state = UguiInteractionState::new();
    build_screen_ui(
        &scene,
        800,
        600,
        &state,
        &mut atlas,
        UiTexture::Custom(0),
        &mut out,
    );

    assert_eq!(out.commands.len(), 1);
    assert_eq!(out.commands[0].texture, UiTexture::Scene(3));
    assert_eq!(out.indices.len(), 6);
    // Top-left vertex: pos (0, 50), uv = [u_min, v_max] = [0.25, 0.9]!
    assert!(approx2(out.vertices[0].position, [0.0, 50.0], 1e-4));
    assert!(approx2(out.vertices[0].uv, [0.25, 0.9], 1e-5));
    // Bottom-right vertex: pos (200, 150), uv = [u_max, v_min] = [0.75, 0.1]!
    assert!(approx2(out.vertices[2].position, [200.0, 150.0], 1e-4));
    assert!(approx2(out.vertices[2].uv, [0.75, 0.1], 1e-5));
}

#[test]
fn image_sliced_generates_nine_quads_and_respects_fill_center() {
    let sprite = UguiSprite {
        texture: Some(0),
        uv_min: [0.0, 0.0],
        uv_max: [1.0, 1.0],
        border: [10.0, 10.0, 10.0, 10.0],
        rect_size: [64.0, 64.0],
        pixels_per_unit: 100.0,
    };

    // With fill_center = true -> 9 quads = 36 verts, 54 indices.
    let scene = single_image_scene(
        UguiImage {
            sprite: Some(sprite),
            image_type: UguiImageType::Sliced,
            fill_center: true,
            ..Default::default()
        },
        [200.0, 100.0],
    );
    let mut atlas = GlyphAtlas::new();
    let mut out = UiDrawList::new();
    let state = UguiInteractionState::new();
    build_screen_ui(
        &scene,
        800,
        600,
        &state,
        &mut atlas,
        UiTexture::Custom(0),
        &mut out,
    );
    assert_eq!(out.vertices.len(), 36);
    assert_eq!(out.indices.len(), 54);

    // With fill_center = false -> 8 quads = 32 verts, 48 indices.
    let scene_hollow = single_image_scene(
        UguiImage {
            sprite: Some(sprite),
            image_type: UguiImageType::Sliced,
            fill_center: false,
            ..Default::default()
        },
        [200.0, 100.0],
    );
    out.clear();
    build_screen_ui(
        &scene_hollow,
        800,
        600,
        &state,
        &mut atlas,
        UiTexture::Custom(0),
        &mut out,
    );
    assert_eq!(out.vertices.len(), 32);
    assert_eq!(out.indices.len(), 48);
}

#[test]
fn image_tiled_and_filled_modes() {
    let sprite = UguiSprite {
        texture: Some(1),
        uv_min: [0.0, 0.0],
        uv_max: [1.0, 1.0],
        border: [0.0; 4],
        rect_size: [40.0, 50.0],
        pixels_per_unit: 100.0,
    };
    let mut atlas = GlyphAtlas::new();
    let state = UguiInteractionState::new();

    // Tiled: 100x100 rect with 40x50 tile -> 3 cols x 2 rows = 6 quads = 36 indices.
    let tiled = single_image_scene(
        UguiImage {
            sprite: Some(sprite),
            image_type: UguiImageType::Tiled,
            ..Default::default()
        },
        [100.0, 100.0],
    );
    let mut out = UiDrawList::new();
    build_screen_ui(
        &tiled,
        800,
        600,
        &state,
        &mut atlas,
        UiTexture::Custom(0),
        &mut out,
    );
    assert_eq!(out.indices.len(), 36);

    // Filled Horizontal (50% from left -> width 100 of 200, u in 0..0.5).
    let fill_h = single_image_scene(
        UguiImage {
            sprite: Some(sprite),
            image_type: UguiImageType::Filled,
            fill_method: UguiFillMethod::Horizontal,
            fill_amount: 0.5,
            fill_origin: 0,
            ..Default::default()
        },
        [200.0, 100.0],
    );
    out.clear();
    build_screen_ui(
        &fill_h,
        800,
        600,
        &state,
        &mut atlas,
        UiTexture::Custom(0),
        &mut out,
    );
    assert_eq!(out.indices.len(), 6);
    assert!(approx(out.vertices[1].position[0], 100.0, 1e-4));
    assert!(approx(out.vertices[1].uv[0], 0.5, 1e-5));

    // Filled Vertical (25% from bottom -> y in [75..100], v in [0..0.25]).
    let fill_v = single_image_scene(
        UguiImage {
            sprite: Some(sprite),
            image_type: UguiImageType::Filled,
            fill_method: UguiFillMethod::Vertical,
            fill_amount: 0.25,
            fill_origin: 0,
            ..Default::default()
        },
        [200.0, 100.0],
    );
    out.clear();
    build_screen_ui(
        &fill_v,
        800,
        600,
        &state,
        &mut atlas,
        UiTexture::Custom(0),
        &mut out,
    );
    assert_eq!(out.indices.len(), 6);
    assert!(approx(out.vertices[0].position[1], 75.0, 1e-4));
    assert!(approx(out.vertices[2].position[1], 100.0, 1e-4));
    assert!(approx(out.vertices[0].uv[1], 0.25, 1e-5));
    assert!(approx(out.vertices[2].uv[1], 0.0, 1e-5));

    // Filled Radial360 (50% clockwise from Top -> 3 triangles covering the right half).
    let fill_r = single_image_scene(
        UguiImage {
            sprite: Some(sprite),
            image_type: UguiImageType::Filled,
            fill_method: UguiFillMethod::Radial360,
            fill_amount: 0.5,
            fill_clockwise: true,
            fill_origin: 2, // Top
            ..Default::default()
        },
        [100.0, 100.0],
    );
    out.clear();
    build_screen_ui(
        &fill_r,
        800,
        600,
        &state,
        &mut atlas,
        UiTexture::Custom(0),
        &mut out,
    );
    assert_eq!(out.indices.len(), 9); // 3 triangles
    for v in &out.vertices {
        assert!(
            v.position[0] >= 50.0 - 1e-3,
            "expected right half, got {:?}",
            v.position
        );
    }
}

// ---------------------------------------------------------------------------
// 5. Text wrapping, rich-text tags, 9-way alignment, built-in 8x8 rasterization
// ---------------------------------------------------------------------------

#[test]
fn text_rich_text_wrapping_alignment_and_bitmap_atlas() {
    // Rich text parser
    let runs = parse_rich_text(
        "Hello <color=#ff0000><b>Red</b></color> <color=cyan><i>Sky</i></color>",
        [1.0, 1.0, 1.0, 1.0],
        16.0,
    );
    assert_eq!(runs.len(), 4);
    assert_eq!(runs[0].text, "Hello ");
    assert_eq!(runs[1].text, "Red");
    assert!(runs[1].bold);
    assert!(approx(runs[1].color[0], 1.0, 1e-5));
    assert!(approx(runs[1].color[1], 0.0, 1e-5));
    assert_eq!(runs[3].text, "Sky");
    assert!(runs[3].italic);
    assert!(approx(runs[3].color[1], 1.0, 1e-5));
    assert!(approx(runs[3].color[2], 1.0, 1e-5));

    // Built-in bitmap rasterization + wrapping
    let mut atlas = GlyphAtlas::new();
    assert_eq!(atlas.version(), 0);
    let txt = UguiText {
        text: "Hello World from Unity uGUI".into(),
        font_size: 16.0,
        wrap: true,
        overflow_truncate: false,
        alignment: UguiTextAlignment::UpperLeft,
        ..Default::default()
    };
    let glyphs = atlas.layout_text(&txt, &[], [80.0, 200.0], 1.0);
    assert!(!glyphs.is_empty());
    assert!(atlas.version() > 0);
    // Atlas pixels must have non-zero alpha coverage written with white RGB.
    let lit_pixels = atlas
        .pixels()
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[3] > 0)
        .inspect(|px| assert_eq!(&px[..3], &[255, 255, 255]))
        .count();
    assert!(lit_pixels > 0);

    // Must have wrapped onto multiple lines (distinct Y coordinates).
    let min_y = glyphs.iter().map(|g| g.y).fold(f32::MAX, f32::min);
    let max_y = glyphs.iter().map(|g| g.y).fold(f32::MIN, f32::max);
    assert!(
        max_y - min_y > 10.0,
        "expected wrapped lines, span={}",
        max_y - min_y
    );

    // 9-way alignment check: UpperLeft vs MiddleCenter vs LowerRight.
    let short_txt = |alignment| UguiText {
        text: "Hi".into(),
        font_size: 16.0,
        alignment,
        ..Default::default()
    };
    let ul = atlas.layout_text(
        &short_txt(UguiTextAlignment::UpperLeft),
        &[],
        [200.0, 100.0],
        1.0,
    );
    let mc = atlas.layout_text(
        &short_txt(UguiTextAlignment::MiddleCenter),
        &[],
        [200.0, 100.0],
        1.0,
    );
    let lr = atlas.layout_text(
        &short_txt(UguiTextAlignment::LowerRight),
        &[],
        [200.0, 100.0],
        1.0,
    );
    assert!(ul[0].x < mc[0].x && mc[0].x < lr[0].x);
    assert!(ul[0].y < mc[0].y && mc[0].y < lr[0].y);
    // 2D glyph UV convention: top v < bottom v (top-down atlas).
    assert!(ul[0].uv_min[1] < ul[0].uv_max[1]);
}

// ---------------------------------------------------------------------------
// 6. RectMask2D scissor clipping (2D) & software clipping (3D WorldSpace)
// ---------------------------------------------------------------------------

#[test]
fn rect_mask_2d_scissor_in_2d_and_software_clip_in_world_space() {
    // 2D ScreenSpace RectMask2D with padding [5, 10, 5, 10] -> scissor rect
    let mut scene = UguiScene::default();
    scene.nodes.push(UguiNode {
        id: 1,
        name: "MaskBox".into(),
        rect: RectTransformData {
            anchor_min: [0.0, 1.0],
            anchor_max: [0.0, 1.0],
            pivot: [0.0, 1.0],
            anchored_position: [50.0, -40.0],
            size_delta: [100.0, 80.0],
            ..Default::default()
        },
        mask: Some(UguiMask::RectMask2D {
            padding: [5.0, 10.0, 5.0, 10.0], // L=5, B=10, R=5, T=10
        }),
        children: vec![1],
        ..Default::default()
    });
    scene.nodes.push(UguiNode {
        id: 2,
        name: "ChildImg".into(),
        rect: RectTransformData {
            anchor_min: [0.0, 0.0],
            anchor_max: [1.0, 1.0],
            size_delta: [40.0, 40.0],
            ..Default::default()
        },
        graphic: Some(UguiGraphic::Image(UguiImage::default())),
        ..Default::default()
    });
    scene.canvases.push(UguiCanvas {
        root_nodes: vec![0],
        ..Default::default()
    });

    let mut atlas = GlyphAtlas::new();
    let mut out = UiDrawList::new();
    let state = UguiInteractionState::new();
    build_screen_ui(
        &scene,
        800,
        600,
        &state,
        &mut atlas,
        UiTexture::Custom(0),
        &mut out,
    );
    assert_eq!(out.commands.len(), 1);
    // Mask screen rect is x=[50..150], y=[40..120]; with L=5, R=5, T=10, B=10 -> [55, 50, 90, 60]
    assert_eq!(out.commands[0].clip_rect, Some([55, 50, 90, 60]));

    // 3D WorldSpace software clipping: child overflows mask rect [-20..20]x[-10..10]
    let mut wscene = RenderScene::default();
    wscene.ugui.nodes.push(UguiNode {
        id: 10,
        name: "WorldMask".into(),
        rect: RectTransformData {
            anchor_min: [0.5, 0.5],
            anchor_max: [0.5, 0.5],
            size_delta: [40.0, 20.0],
            ..Default::default()
        },
        mask: Some(UguiMask::RectMask2D { padding: [0.0; 4] }),
        children: vec![1],
        ..Default::default()
    });
    wscene.ugui.nodes.push(UguiNode {
        id: 11,
        name: "OversizedChild".into(),
        rect: RectTransformData {
            anchor_min: [0.5, 0.5],
            anchor_max: [0.5, 0.5],
            size_delta: [200.0, 100.0],
            ..Default::default()
        },
        graphic: Some(UguiGraphic::Image(UguiImage::default())),
        ..Default::default()
    });
    wscene.ugui.canvases.push(UguiCanvas {
        name: "WorldCanvas".into(),
        render_mode: CanvasRenderMode::WorldSpace,
        world_size: [100.0, 100.0],
        root_nodes: vec![0],
        ..Default::default()
    });

    bake_world_canvases(&mut wscene);
    assert_eq!(wscene.meshes.len(), 1);
    let mesh = &wscene.meshes[0];
    assert_eq!(mesh.layer, RenderLayer::Ui);
    // Every vertex must be clipped inside [-20..20] x [-10..10]!
    for v in mesh.vertex_data.as_chunks::<11>().0 {
        assert!(
            v[0] >= -20.0 - 1e-4 && v[0] <= 20.0 + 1e-4,
            "unclipped x={}",
            v[0]
        );
        assert!(
            v[1] >= -10.0 - 1e-4 && v[1] <= 10.0 + 1e-4,
            "unclipped y={}",
            v[1]
        );
    }
}

// ---------------------------------------------------------------------------
// 7. UguiInteractionState: Button, Toggle, Slider, CanvasGroup blocking
// ---------------------------------------------------------------------------

#[test]
fn interaction_button_toggle_slider_and_canvas_group_blocking() {
    let mut scene = UguiScene::default();
    // Node 0: Button at screen x=[0..100], y=[0..40]
    scene.nodes.push(UguiNode {
        id: 100,
        name: "PlayButton".into(),
        rect: RectTransformData {
            anchor_min: [0.0, 1.0],
            anchor_max: [0.0, 1.0],
            pivot: [0.0, 1.0],
            size_delta: [100.0, 40.0],
            ..Default::default()
        },
        graphic: Some(UguiGraphic::Image(UguiImage::default())),
        selectable: Some(UguiSelectable {
            kind: UguiSelectableKind::Button,
            highlighted_color: [0.9, 0.8, 0.7, 1.0],
            pressed_color: [0.4, 0.3, 0.2, 1.0],
            ..Default::default()
        }),
        ..Default::default()
    });
    // Node 1: Toggle at screen x=[0..100], y=[50..90]
    scene.nodes.push(UguiNode {
        id: 101,
        name: "MuteToggle".into(),
        rect: RectTransformData {
            anchor_min: [0.0, 1.0],
            anchor_max: [0.0, 1.0],
            pivot: [0.0, 1.0],
            anchored_position: [0.0, -50.0],
            size_delta: [100.0, 40.0],
            ..Default::default()
        },
        graphic: Some(UguiGraphic::Image(UguiImage::default())),
        selectable: Some(UguiSelectable {
            kind: UguiSelectableKind::Toggle,
            is_on: false,
            ..Default::default()
        }),
        ..Default::default()
    });
    // Node 2: Slider at screen x=[100..300], y=[100..120], range [0..10]
    scene.nodes.push(UguiNode {
        id: 102,
        name: "VolumeSlider".into(),
        rect: RectTransformData {
            anchor_min: [0.0, 1.0],
            anchor_max: [0.0, 1.0],
            pivot: [0.0, 1.0],
            anchored_position: [100.0, -100.0],
            size_delta: [200.0, 20.0],
            ..Default::default()
        },
        graphic: Some(UguiGraphic::Image(UguiImage::default())),
        selectable: Some(UguiSelectable {
            kind: UguiSelectableKind::Slider,
            slider_value: 0.0,
            slider_min: 0.0,
            slider_max: 10.0,
            ..Default::default()
        }),
        ..Default::default()
    });
    // Node 3: Blocked button under a CanvasGroup with interactable=false at x=[0..100], y=[200..240]
    scene.nodes.push(UguiNode {
        id: 103,
        name: "BlockedGroup".into(),
        rect: RectTransformData {
            anchor_min: [0.0, 1.0],
            anchor_max: [0.0, 1.0],
            pivot: [0.0, 1.0],
            anchored_position: [0.0, -200.0],
            size_delta: [100.0, 40.0],
            ..Default::default()
        },
        canvas_group: Some(CanvasGroupData {
            alpha: 1.0,
            interactable: false,
            blocks_raycasts: true,
            ignore_parent_groups: false,
        }),
        graphic: Some(UguiGraphic::Image(UguiImage::default())),
        selectable: Some(UguiSelectable {
            kind: UguiSelectableKind::Button,
            ..Default::default()
        }),
        ..Default::default()
    });
    scene.canvases.push(UguiCanvas {
        root_nodes: vec![0, 1, 2, 3],
        ..Default::default()
    });

    let layout = layout::compute_screen_layout(&scene, 800, 600);
    let mut state = UguiInteractionState::new();

    // Button hover -> press -> release -> Clicked
    let (consumed, ev) = state.pointer_move(&scene, &layout, 50.0, 20.0);
    assert!(consumed && ev.is_empty());
    assert_eq!(state.hovered_node(), Some(0));
    assert!(approx(state.color_tint_for(&scene, 0, true)[0], 0.9, 1e-5));

    let (consumed, _) = state.pointer_down(&scene, &layout, 50.0, 20.0);
    assert!(consumed);
    assert!(approx(state.color_tint_for(&scene, 0, true)[0], 0.4, 1e-5));

    let (consumed, ev) = state.pointer_up(&scene, &layout, 50.0, 20.0);
    assert!(consumed);
    assert_eq!(
        ev,
        vec![UguiEvent::Clicked {
            node_index: 0,
            node_id: 100,
            name: "PlayButton".into()
        }]
    );

    // Toggle click flips false -> true
    assert_eq!(state.toggle_value(&scene, 1), Some(false));
    state.pointer_down(&scene, &layout, 50.0, 70.0);
    let (_, ev) = state.pointer_up(&scene, &layout, 50.0, 70.0);
    assert_eq!(
        ev,
        vec![UguiEvent::Toggled {
            node_index: 1,
            node_id: 101,
            name: "MuteToggle".into(),
            is_on: true
        }]
    );
    assert_eq!(state.toggle_value(&scene, 1), Some(true));

    // Slider press at 25% (x=150) then drag to 75% (x=250)
    let (consumed, ev) = state.pointer_down(&scene, &layout, 150.0, 110.0);
    assert!(consumed);
    assert_eq!(ev.len(), 1);
    assert!(approx(state.slider_value(&scene, 2).unwrap(), 2.5, 1e-4));
    let (consumed, ev) = state.pointer_move(&scene, &layout, 250.0, 110.0);
    assert!(consumed);
    assert_eq!(ev.len(), 1);
    assert!(approx(state.slider_value(&scene, 2).unwrap(), 7.5, 1e-4));
    state.pointer_up(&scene, &layout, 250.0, 110.0);

    // CanvasGroup interactable=false: consumes raycast, does NOT fire Clicked.
    let (consumed, _) = state.pointer_down(&scene, &layout, 50.0, 220.0);
    assert!(consumed);
    let (consumed, ev) = state.pointer_up(&scene, &layout, 50.0, 220.0);
    assert!(consumed);
    assert!(ev.is_empty());
}

// ---------------------------------------------------------------------------
// 8. WorldSpace baking: RenderLayer::Ui, unlit transparent materials, glyph atlas & UV order
// ---------------------------------------------------------------------------

#[test]
fn bake_world_canvases_emits_ui_layer_meshes_unlit_materials_and_right_side_up_text_uvs() {
    let mut scene = RenderScene::default();
    let world_xform = Mat4::from_trs([1.0, 2.0, -3.0], [0.0, 0.0, 0.0, 1.0], [0.01, 0.01, 0.01]);
    scene.ugui.nodes.push(UguiNode {
        id: 1,
        name: "Panel".into(),
        rect: RectTransformData {
            anchor_min: [0.0, 0.0],
            anchor_max: [1.0, 1.0],
            ..Default::default()
        },
        graphic: Some(UguiGraphic::Image(UguiImage {
            color: [0.1, 0.2, 0.3, 0.85],
            ..Default::default()
        })),
        children: vec![1],
        ..Default::default()
    });
    scene.ugui.nodes.push(UguiNode {
        id: 2,
        name: "Label".into(),
        rect: RectTransformData {
            anchor_min: [0.0, 0.0],
            anchor_max: [1.0, 1.0],
            ..Default::default()
        },
        graphic: Some(UguiGraphic::Text(UguiText {
            text: "VR".into(),
            color: [1.0, 1.0, 0.0, 1.0],
            font_size: 24.0,
            alignment: UguiTextAlignment::MiddleCenter,
            ..Default::default()
        })),
        ..Default::default()
    });
    scene.ugui.canvases.push(UguiCanvas {
        name: "WorldHUD".into(),
        render_mode: CanvasRenderMode::WorldSpace,
        sorting_order: 5,
        world_transform: world_xform,
        world_size: [200.0, 100.0],
        root_nodes: vec![0],
        ..Default::default()
    });

    assert!(!scene.is_empty());
    bake_world_canvases(&mut scene);

    assert_eq!(scene.meshes.len(), 1);
    assert_eq!(
        scene.textures.len(),
        1,
        "expected baked WorldSpace glyph atlas"
    );
    assert_eq!(scene.textures[0].name, "ugui_world_glyph_atlas");

    let mesh = &scene.meshes[0];
    assert_eq!(mesh.layer, RenderLayer::Ui);
    assert_eq!(mesh.transform, world_xform);
    assert_eq!(mesh.submeshes.len(), 2); // panel quad + text glyphs

    let panel_mat = &scene.materials[mesh.submeshes[0].material];
    assert!(panel_mat.unlit);
    assert_eq!(panel_mat.surface, Surface::Transparent);
    assert_eq!(panel_mat.queue, 3005);
    assert_eq!(panel_mat.main_texture, None);

    let text_mat = &scene.materials[mesh.submeshes[1].material];
    assert!(text_mat.unlit);
    assert_eq!(text_mat.surface, Surface::Transparent);
    assert_eq!(text_mat.main_texture, Some(0));

    // Verify 3D WorldSpace text UV orientation: for each glyph quad, the higher +Y vertex
    // samples a SMALLER V (top of top-down GlyphAtlas) than the lower -Y vertex!
    let text_start = mesh.submeshes[1].index_start as usize;
    let i_bot = mesh.indices[text_start] as usize;
    let i_top = mesh.indices[text_start + 2] as usize;
    let y_bot = mesh.vertex_data[i_bot * 11 + 1];
    let v_bot = mesh.vertex_data[i_bot * 11 + 10];
    let y_top = mesh.vertex_data[i_top * 11 + 1];
    let v_top = mesh.vertex_data[i_top * 11 + 10];
    assert!(y_top > y_bot, "expected +Y up: y_top={y_top} y_bot={y_bot}");
    assert!(
        v_top < v_bot,
        "expected top-down GlyphAtlas UV inversion in 3D: v_top={v_top} v_bot={v_bot}"
    );
}
