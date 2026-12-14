//! `unity-toolkit render`: load any Unity input into a render scene and draw it.
//!
//! This is the former `unity-render` CLI, moved unchanged in flags and behaviour
//! under the `render` subcommand.
//!
//! With a window it opens a play-mode-like view of the input and animates it, in a window, a
//! borderless fullscreen or an exclusive fullscreen. With `--png` or `--gif` it renders offscreen
//! (single still, numbered PNG frame sequence, or animated GIF), which also runs headless.
//!
//! The window is behind the `window` feature, the texture decoders behind `textures` and the
//! animation behind `animation` (all on by default). A build with `--no-default-features` still
//! loads and renders stills/GIFs: `cargo build --no-default-features` keeps winit out of the binary.

use std::path::{Path, PathBuf};

use anyhow::bail;
use clap::Args;
use unity_render_core::{CameraPreset, LodSettings, camera, load};
#[cfg(feature = "vr")]
use unity_render_gpu::FoveationConfig;
use unity_render_gpu::{QualityTier, Renderer, ShaderMode, SkinningMode};
use unity_toolkit_cli::backend::{Backend, BackendConfig, BackendFeature};

/// Load a Unity input and render it, in a window, to PNG(s) or to an animated GIF.
#[derive(Args)]
#[command(about = "Render any Unity input like Unity's play mode")]
pub struct RenderArgs {
    /// Print exactly one JSON document on stdout when done (data only; humans
    /// read stderr). Global in effect: `unity-toolkit --json render ...` and
    /// `unity-toolkit render ... --json` are the same command.
    #[arg(long, global = true)]
    pub json: bool,

    /// What to render: one or more .vrca, .bundle, .assets, .unitypackage, .unity scenes or project
    /// directories. Everything after the first is placed beside the rest, so a world and several
    /// avatars can be shown in one view.
    #[arg(required = true, num_args = 1..)]
    inputs: Vec<PathBuf>,

    /// Write a still PNG (or a numbered PNG sequence when `--frames > 1`) instead of opening a
    /// window. Use `{}` in the path to control where the frame number is placed (e.g. `frame_{}.png`);
    /// otherwise `_0000`, `_0001`, ... is inserted before the extension.
    #[arg(long)]
    pub png: Option<PathBuf>,

    /// Write a looping animated GIF instead of opening a window (defaults to 24 frames at 15 fps).
    #[arg(long)]
    pub gif: Option<PathBuf>,

    /// Number of frames to render for `--png` (default 1) or `--gif` (default 24).
    #[arg(long)]
    frames: Option<u32>,

    /// Frame rate for multi-frame `--png` sequences and `--gif` exports.
    #[arg(long, default_value_t = 15.0)]
    fps: f32,

    /// Orbit the camera a full 360 degrees across multi-frame `--png` / `--gif` output.
    #[arg(long)]
    turntable: bool,

    /// The starting frame time, in seconds, for `--png` / `--gif`.
    #[arg(long, default_value_t = 0.0)]
    time: f32,

    /// The frame size, as WIDTHxHEIGHT: the offscreen size with `--png`/`--gif`, the starting
    /// window size otherwise.
    #[arg(long, default_value = "1280x720")]
    size: String,

    /// Fragment shader override: `pbr` (metallic-roughness GGX + normal/mask/emission) or `lite`
    /// (lightweight Lambert + Blinn-Phong plus up to two scene lights). When absent the
    /// [`--quality`] tier decides — lite at low and medium, pbr only at high — so this flag is an
    /// explicit override that wins over the tier. Toggle at runtime in the window with `P`.
    #[arg(long)]
    shader: Option<String>,

    /// Reproduction-path quality tier: `low`, `medium` or `high`. The reproduction path is the one
    /// meant for low-spec machines, so it defaults to `low`: two extra lights, no shadow map,
    /// no post-process and lite shading for every material family. `medium` adds two shadow
    /// cascades, up to two spot and one point shadow map, lightmaps and four lights; `high`
    /// carries all eight lights, four shadow cascades, up to four spot and two point shadow
    /// maps and lets PBR-capable surface shaders use the
    /// heavy metallic-roughness path. Post-process stays off at every tier until bloom and tone
    /// mapping land.
    #[arg(long, default_value = "low")]
    quality: String,

    /// Initial camera viewpoint preset: `front`, `back`, `left`, `right`, `top`, `bottom` or `iso`.
    #[arg(long)]
    view: Option<String>,

    /// Initial WASD camera fly speed multiplier (adjust in the window with `[` and `]`).
    #[arg(long, default_value_t = 1.0)]
    move_speed: f32,

    /// Disable frustum culling (draw all instances regardless of view bounds).
    #[arg(long)]
    no_culling: bool,

    /// Disable distance-based LOD switching and sub-pixel culling (always draw LOD 0).
    #[arg(long)]
    no_lod: bool,

    /// Enter VR mode on the named VR device (e.g. `--vr quest3`, `--vr index`). Without this
    /// flag the viewer always stays on the desktop view: a connected headset (e.g. via
    /// SteamVR) never switches it into VR mode automatically, and with several devices
    /// connected this flag is how the one to use is chosen.
    #[cfg(feature = "vr")]
    #[arg(long, value_name = "DEVICE")]
    vr: Option<String>,

    /// Foveated rendering mode for `RenderLayer::World` (`off`, `balanced`, `aggressive`, or a
    /// peripheral scale float in `0.2..=1.0`). 3D and 2D UI are always excluded and drawn at
    /// native resolution. Toggle at runtime in the window with `F`. VR mode only: requires
    /// `--vr <device>`.
    #[cfg(feature = "vr")]
    #[arg(long)]
    foveation: Option<String>,

    /// Disable screen-space Unity uGUI canvas overlays (3D world-space canvases remain part of
    /// the scene). Toggle at runtime in the window with `U`.
    #[arg(long)]
    no_ugui: bool,

    /// Disable the real-shader path (converted Unity SPIR-V programs; needs a build with the
    /// `real-shaders` feature and `--quality medium` or `high`, and no explicit `--shader`).
    /// Every material then draws through the reproduction path, as in a build without the
    /// feature. With `--stats`, the per-material route labels say which path drew what.
    #[arg(long)]
    no_real_shaders: bool,

    /// Print scene batching, instancing, culling and LOD statistics to stderr.
    #[arg(long)]
    stats: bool,

    /// The screen mode the window opens in: `windowed`, `borderless` or `exclusive`.
    /// Switch at runtime with F11, F10 and Alt+Enter.
    #[arg(long, default_value = "windowed")]
    fullscreen: String,

    /// The animation speed multiplier (for the window and multi-frame exports).
    #[arg(long, default_value_t = 1.0)]
    speed: f32,

    /// Do not bind any key or mouse button: the window only shows the scene. For embedding the
    /// window in a program that does its own input, and for a kiosk-style display.
    #[arg(long)]
    no_controls: bool,

    /// Choose which chip runs a feature: `--backend <feature>=<chip>`, repeatable.
    /// Features: `hidden-mesh` (hidden-mesh closing) and `skinning`
    /// (skinned-vertex evaluation). Chips: `auto` (default), `cpu`,
    /// `gpu` or `npu`. Examples:
    /// `--backend hidden-mesh=gpu --backend skinning=cpu`,
    /// `--backend skinning=npu`. A chip this build or machine cannot run
    /// for that feature falls back with a warning instead of failing.
    #[arg(long = "backend", value_name = "FEATURE=CHIP")]
    backends: Vec<String>,

    /// Which GPU renders: `auto` (default, discrete GPU first),
    /// `dgpu`, `igpu`, an enumeration index, or `name:<substring>`.
    /// Background compute can go to the other GPU per feature, e.g.
    /// `--backend hidden-mesh=gpu:igpu`, or split across both with
    /// `--backend hidden-mesh=gpu:dual` (the ratio preset
    /// `gpu:dgpu@74+gpu:igpu@26`).
    #[arg(long = "gpu-device", value_name = "DEVICE", default_value = "auto")]
    gpu_device: String,

    /// Precision level for approximation paths: `exact` (default,
    /// historical output), `balanced` or `fast`. Lower levels trade
    /// small display error for speed/memory: fewer CPU skinning
    /// influences, texture mip levels skipped at upload, earlier
    /// LOD switching, and (in VR, unless --foveation is given)
    /// balanced/aggressive foveation.
    #[arg(long)]
    precision: Option<String>,
}

/// The input could not be read or parsed (exit code 3, kind `input`).
#[derive(Debug)]
pub struct InputError(pub anyhow::Error);

impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:#}", self.0)
    }
}

impl std::error::Error for InputError {}

impl RenderArgs {
    /// The `--json` success document's fields, as (key, JSON value text) pairs
    /// in sorted key order. Built by hand so a render-only build needs no
    /// JSON dependency.
    pub fn summary_json(&self) -> String {
        fn esc(s: &str) -> String {
            let mut out = String::with_capacity(s.len() + 2);
            out.push('"');
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }
        let inputs: Vec<String> = self
            .inputs
            .iter()
            .map(|p| esc(&p.to_string_lossy()))
            .collect();
        let opt = |p: &Option<PathBuf>| match p {
            Some(p) => esc(&p.to_string_lossy()),
            None => "null".to_string(),
        };
        format!(
            "{{\"command\":\"render\",\"gif\":{},\"inputs\":[{}],\"png\":{}}}",
            opt(&self.gif),
            inputs.join(","),
            opt(&self.png)
        )
    }
}

pub fn run(cli: RenderArgs) -> anyhow::Result<()> {
    // Only the render subcommand initialises logging (as the former
    // unity-render binary did); `asset` keeps stderr for its own contract.
    env_logger::init();
    let quality = QualityTier::from_name(&cli.quality).ok_or_else(|| {
        anyhow::anyhow!(
            "unknown --quality {:?}: use low, medium or high",
            cli.quality
        )
    })?;
    // Omitted --precision uses the first preset compiled into this
    // binary; an excluded preset is a clear error naming the presets
    // this build carries (see precision-* Cargo features).
    let precision_name = cli
        .precision
        .clone()
        .unwrap_or_else(|| unity_render_core::Precision::default().as_str().to_string());
    let precision = unity_render_core::Precision::from_name(&precision_name).ok_or_else(|| {
        anyhow::anyhow!(
            "unknown --precision {:?}: this build carries {}",
            precision_name,
            unity_render_core::Precision::ALL
                .iter()
                .map(|p| p.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    })?;
    // An explicit --shader overrides the tier's default mode (and keeps every
    // material on the reproduction path); without one the tier decides and
    // the real-shader path may draw.
    let shader = match &cli.shader {
        Some(name) => Some(
            ShaderMode::from_name(name)
                .ok_or_else(|| anyhow::anyhow!("unknown --shader {name:?}: use pbr or lite"))?,
        ),
        None => None,
    };
    #[cfg(feature = "vr")]
    let foveation = {
        // Unspecified --foveation follows --precision in VR:
        // exact -> off, balanced -> balanced, fast -> aggressive.
        let foveation_name = cli.foveation.clone().unwrap_or_else(|| {
            match precision {
                #[cfg(any(
                    feature = "precision-exact",
                    not(any(feature = "precision-balanced", feature = "precision-fast"))
                ))]
                unity_render_core::Precision::Exact => "off",
                #[cfg(any(
                    feature = "precision-balanced",
                    not(any(feature = "precision-exact", feature = "precision-fast"))
                ))]
                unity_render_core::Precision::Balanced => "balanced",
                #[cfg(any(
                    feature = "precision-fast",
                    not(any(feature = "precision-exact", feature = "precision-balanced"))
                ))]
                unity_render_core::Precision::Fast => "aggressive",
            }
            .to_string()
        });
        if cli.vr.is_none() && cli.foveation.is_some() && foveation_name != "off" {
            bail!("--foveation needs VR mode: pass --vr <device> to choose the VR device");
        }
        if let Some(device) = &cli.vr {
            if device.trim().is_empty() {
                bail!("--vr needs a device name, e.g. --vr quest3");
            }
        }
        if cli.vr.is_none() {
            FoveationConfig::disabled()
        } else {
            FoveationConfig::from_name(&foveation_name).ok_or_else(|| {
                anyhow::anyhow!(
                    "unknown --foveation {:?}: use off, balanced, aggressive or a scale in 0.2..=1.0",
                    foveation_name
                )
            })?
        }
    };
    let mut backends =
        BackendConfig::parse_assignments(&cli.backends).map_err(|e| anyhow::anyhow!(e))?;
    backends.gpu_device = unity_render_gpu::GpuDeviceSelector::parse(&cli.gpu_device);
    for warning in backends.warnings() {
        eprintln!("unity-toolkit render: warning: {warning}");
    }
    let mut lod = precision.apply_lod(LodSettings::default());
    if cli.no_culling {
        lod.frustum_culling = false;
    }
    if cli.no_lod {
        lod.lod_enabled = false;
    }

    let mut scene =
        load::load_any(&cli.inputs[0]).map_err(|e| anyhow::Error::new(InputError(e)))?;
    for path in &cli.inputs[1..] {
        let other = load::load_any(path).map_err(|e| anyhow::Error::new(InputError(e)))?;
        scene.append_beside(other);
    }
    // World-space canvases are baked by the evaluation layer, not by the loader.
    unity_scene::ugui::bake_world_canvases(&mut scene);
    // Frame the camera before the upload: the bounds are read from the CPU scene, which is dropped
    // once the GPU copy exists. The distance is fitted for the output's real aspect ratio, so a
    // portrait or square render is not cropped on the narrow axis.
    let (width, height) = parse_size(&cli.size)?;
    let aspect = width as f32 / height as f32;
    let mut camera = unity_scene::framing::frame_scene_at(&scene, cli.time, aspect);
    camera.move_speed = cli.move_speed.clamp(0.05, 20.0);
    if let Some(ref view_name) = cli.view {
        let preset = CameraPreset::from_name(view_name).ok_or_else(|| {
            anyhow::anyhow!(
                "unknown --view {view_name:?}: use front, back, left, right, top, bottom or iso"
            )
        })?;
        camera.apply_preset(preset);
    }

    if cli.png.is_some() || cli.gif.is_some() {
        let renderer = Renderer::new_with_device(&backends.gpu_device)?;
        renderer.set_quality(quality);
        renderer.set_precision(precision);
        if let Some(shader) = shader {
            renderer.set_shader_mode(shader);
        }
        renderer.set_real_shaders_enabled(!cli.no_real_shaders);
        renderer.set_lod_settings(lod);
        #[cfg(feature = "vr")]
        if cli.vr.is_some() {
            renderer.set_foveation(foveation);
        }
        renderer.set_ugui_enabled(!cli.no_ugui);
        renderer.set_skinning_mode(match backends.resolve(BackendFeature::Skinning).used {
            Backend::Cpu => SkinningMode::Cpu,
            _ => SkinningMode::Gpu,
        });
        let gpu = renderer.upload(&scene)?;

        if let Some(ref path) = cli.png {
            let count = cli.frames.unwrap_or(1).max(1);
            if count == 1 && !cli.turntable {
                renderer.render_to_png(&gpu, &camera, cli.time, width, height, path)?;
            } else {
                let schedule = build_frame_schedule(
                    camera,
                    cli.time,
                    count,
                    cli.fps,
                    cli.speed,
                    cli.turntable,
                );
                renderer.render_frames(&gpu, &schedule, width, height, |idx, pixels| {
                    let frame_path = sequence_path(path, idx);
                    Renderer::write_png(&frame_path, width, height, &pixels)
                })?;
            }
        }

        if let Some(ref path) = cli.gif {
            let count = cli.frames.unwrap_or(24).max(1);
            let schedule =
                build_frame_schedule(camera, cli.time, count, cli.fps, cli.speed, cli.turntable);
            renderer.render_to_gif(&gpu, &schedule, width, height, cli.fps, path)?;
        }

        if cli.stats {
            let st = renderer.last_stats();
            eprintln!(
                "unity-toolkit render: shader={} static_batches={} static_instances={} drawn={}/{} frustum_culled={} distance_culled={} draw_calls={} real_draw_calls={} tris={} lod={:?} ugui_canvases={}",
                shader
                    .map(|mode| mode.as_str())
                    .unwrap_or_else(|| quality.default_shader_mode().as_str()),
                gpu.static_batch_count(),
                gpu.static_instance_count(),
                st.drawn_instances,
                st.total_instances,
                st.frustum_culled,
                st.distance_culled,
                st.draw_calls,
                st.real_draw_calls,
                st.triangles,
                st.lod_counts,
                gpu.ugui_canvas_count(),
            );
            for label in renderer.material_route_labels(&gpu) {
                eprintln!("unity-toolkit render: {label}");
            }
        }
        return Ok(());
    }

    // Window path: open a winit window and run the renderer's frame loop.
    #[cfg(feature = "window")]
    {
        let mode = match cli.fullscreen.as_str() {
            "windowed" => unity_toolkit_cli::ScreenMode::Windowed,
            "borderless" => unity_toolkit_cli::ScreenMode::Borderless,
            "exclusive" => unity_toolkit_cli::ScreenMode::Exclusive,
            other => bail!("unknown --fullscreen {other:?}: use windowed, borderless or exclusive"),
        };
        let options = unity_toolkit_cli::Options {
            mode,
            size: (width, height),
            speed: cli.speed,
            controls: !cli.no_controls,
            shader,
            quality,
            lod,
            real_shaders: !cli.no_real_shaders,
            #[cfg(feature = "vr")]
            vr_device: cli.vr.clone(),
            #[cfg(feature = "vr")]
            foveation,
            ugui: !cli.no_ugui,
            backends,
            precision,
        };
        unity_toolkit_cli::run(&scene, camera, options)?;
        Ok(())
    }
    #[cfg(not(feature = "window"))]
    {
        let _ = (
            &scene,
            &camera,
            cli.speed,
            &cli.fullscreen,
            cli.no_controls,
            shader,
            quality,
            lod,
            cli.no_ugui,
            cli.no_real_shaders,
            backends,
            precision,
        );
        bail!(
            "this build has no window support (enable the `window` feature, or pass --png / --gif)"
        )
    }
}

fn build_frame_schedule(
    base: camera::Camera,
    start_time: f32,
    count: u32,
    fps: f32,
    speed: f32,
    turntable: bool,
) -> Vec<(camera::Camera, f32)> {
    let dt = speed / fps.max(1e-3);
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        let mut cam = base;
        if turntable && count > 1 {
            cam.yaw += std::f32::consts::TAU * (i as f32 / count as f32);
        }
        out.push((cam, start_time + i as f32 * dt));
    }
    out
}

fn sequence_path(template: &Path, index: usize) -> PathBuf {
    let s = template.to_string_lossy();
    if s.contains("{}") {
        return PathBuf::from(s.replacen("{}", &format!("{index:04}"), 1));
    }
    let stem = template
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("frame");
    let ext = template
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("png");
    let file_name = format!("{stem}_{index:04}.{ext}");
    match template.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(file_name),
        _ => PathBuf::from(file_name),
    }
}

fn parse_size(size: &str) -> anyhow::Result<(u32, u32)> {
    let mut parts = size.split('x');
    let width = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow::anyhow!("bad size {size:?}"))?;
    let height = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow::anyhow!("bad size {size:?}"))?;
    Ok((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequence_path_formats_both_placeholder_and_default_patterns() {
        assert_eq!(
            sequence_path(Path::new("/tmp/shot.png"), 7),
            PathBuf::from("/tmp/shot_0007.png")
        );
        assert_eq!(
            sequence_path(Path::new("/tmp/frame_{}.png"), 12),
            PathBuf::from("/tmp/frame_0012.png")
        );
    }

    #[test]
    fn frame_schedule_steps_time_and_turntable_yaw() {
        let base = camera::Camera::default();
        let frames = build_frame_schedule(base, 1.0, 4, 10.0, 1.0, true);
        assert_eq!(frames.len(), 4);
        assert!((frames[0].1 - 1.0).abs() < 1e-6);
        assert!((frames[2].1 - 1.2).abs() < 1e-6);
        assert!((frames[2].0.yaw - (base.yaw + std::f32::consts::PI)).abs() < 1e-5);
    }
}
