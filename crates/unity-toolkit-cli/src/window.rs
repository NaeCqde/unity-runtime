//! The interactive window: a live, animated view of the model, the way Unity's play mode shows it.
//!
//! The loop is a plain redraw-per-frame one: no vsync chain to build up, the key light's shadow cascade passes (none at the low tier) and one
//! colour pass per frame into the window's own surface. Nothing is read back from the GPU, so a
//! window frame costs two small uniform uploads plus the draws.
//!
//! # Screen modes
//!
//! Three modes, switchable at runtime, because they fail differently on weak machines:
//!
//! - [`ScreenMode::Exclusive`] — true exclusive fullscreen. The window owns the display, so the OS
//!   window manager is out of the path: no composition, no dynamic resolution switching by the
//!   desktop, which is what makes it the stable choice on a low-spec PC. It is also the mode that
//!   can blank the screen for a moment when it switches. Chosen with [`ScreenMode::Exclusive`] or
//!   `Alt+Enter`.
//! - [`ScreenMode::Borderless`] — a borderless window the size of the display. The window manager
//!   still composites it (Windows adds one copy), but switching costs nothing and nothing can fail.
//!   The `F11` key.
//! - [`ScreenMode::Windowed`] — a normal resizable window. The default (`F10`).
//!
//! # Controls
//!
//! - `W`/`A`/`S`/`D`, `Q`/`E`: fly camera (`Shift` ×4 faster, `Ctrl` ×0.25 slower)
//! - `[` / `]` (or `-` / `=`): adjust movement speed
//! - `1`..`7`: camera viewpoint presets (Front, Back, Left, Right, Top, Bottom, Isometric)
//! - Left drag: orbit; Right / Middle / Shift+Left drag: pan; Wheel: zoom; `R`: refocus
//! - `P`: toggle shader (`Pbr` <-> `Lite`) on top of the quality tier's default; `F`: toggle
//!   foveated rendering (World only); `U`: toggle uGUI
//! - `C`: toggle frustum culling; `L`: toggle distance LOD; `I`: print render stats
//! - `F11` borderless, `Alt+Enter` exclusive, `F10` windowed, `Space` pause, `Esc` quit

use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use unity_render_core::camera::{Camera, CameraPreset};
use unity_render_core::culling::LodSettings;
use unity_render_core::model::RenderScene;
use unity_render_core::ui::UiDrawList;
use unity_render_gpu::renderer::GpuScene;
#[cfg(feature = "vr")]
use unity_render_gpu::FoveationConfig;
use unity_render_gpu::{wgpu, FrameStats, QualityTier, Renderer, ShaderMode, SkinningMode};

use crate::backend::{Backend, BackendConfig, BackendFeature};
use unity_scene::ugui::{UguiEvent, UguiInteractionState};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

/// How the window occupies the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenMode {
    /// A normal resizable window, with the OS decorations.
    Windowed,
    /// Undecorated and covering the display, still composited by the window manager.
    Borderless,
    /// True exclusive fullscreen: the window owns the display, no window manager in the path.
    Exclusive,
}

/// What the window should show, from the command line or an embedding host.
#[derive(Debug, Clone)]
pub struct Options {
    /// The starting screen mode.
    pub mode: ScreenMode,
    /// The window size, in physical pixels, when windowed.
    pub size: (u32, u32),
    /// The animation speed multiplier.
    pub speed: f32,
    /// Whether the built-in keyboard and mouse bindings are active.
    ///
    /// A host that embeds the viewer — a game, a tool with its own input — sets this to `false` and
    /// drives [`Camera`] and the renderer itself; the window then only opens, resizes and draws.
    pub controls: bool,
    /// Initial shading model override (`ShaderMode::Pbr` or `ShaderMode::Lite`), or `None`
    /// to let [`Self::quality`] decide. An explicit override wins over the tier's default
    /// mode and keeps every material on the reproduction path (the real-shader path draws
    /// only without one).
    pub shader: Option<ShaderMode>,
    /// Initial reproduction-path quality tier: how many scene lights a frame may carry, how many
    /// shadow cascades are rendered and whether PBR shading is allowed at all. Defaults to
    /// [`QualityTier::Low`] because this path is the one meant for low-spec machines.
    pub quality: QualityTier,
    /// Initial frustum culling and distance LOD settings.
    pub lod: LodSettings,
    /// The VR device to enter VR mode on, by name, or `None` for the plain desktop view.
    /// VR mode is never entered automatically: a connected headset (e.g. via SteamVR) does
    /// not switch the viewer into VR mode unless the host explicitly names a device here.
    #[cfg(feature = "vr")]
    pub vr_device: Option<String>,
    /// Initial foveated rendering configuration (applied to `RenderLayer::World` only; UI stays
    /// at full native resolution). Only takes effect in VR mode ([`Self::vr_device`] set);
    /// on the desktop view it is ignored and the `F` toggle does nothing.
    #[cfg(feature = "vr")]
    pub foveation: FoveationConfig,
    /// Whether screen-space Unity uGUI canvases are rendered and interactive (`U` key toggles at
    /// runtime).
    pub ugui: bool,
    /// Whether the real-shader path may draw converted Unity programs (needs the
    /// `real-shaders` feature, a tier above Low, and no shader override).
    pub real_shaders: bool,
    /// Per-feature compute-backend choices (`--backend <feature>=<chip>`):
    /// which chip runs hidden-mesh closing, texture super-resolution and
    /// skinning. Defaults to `auto` for every feature; unavailable
    /// requests fall back with a warning instead of failing.
    pub backends: BackendConfig,
    /// User-selected precision level for approximation paths
    /// (skinning influences, texture mip skipping, LOD thresholds).
    /// Defaults to `Precision::Exact`, preserving historical output.
    pub precision: unity_render_core::Precision,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mode: ScreenMode::Windowed,
            size: (1280, 720),
            speed: 1.0,
            controls: true,
            shader: None,
            quality: QualityTier::Low,
            lod: LodSettings::default(),
            #[cfg(feature = "vr")]
            vr_device: None,
            #[cfg(feature = "vr")]
            foveation: FoveationConfig::disabled(),
            ugui: true,
            real_shaders: true,
            backends: BackendConfig::default(),
            precision: unity_render_core::Precision::default(),
        }
    }
}

/// Per-frame context passed to a custom UI callback in [`run_with_ui`].
///
/// Populate [`Self::ui`] to draw crisp full-resolution 2D rectangles/sprites/text quads, or use
/// [`Self::renderer`] + [`Self::target`] directly to submit a custom `wgpu` UI pass (such as
/// `egui-wgpu` or a game's own HUD renderer) on top of the 3D frame.
pub struct UiContext<'a> {
    /// Built-in 2D screen-space UI draw list rendered at native resolution right after the callback.
    pub ui: &'a mut UiDrawList,
    /// Mutable interaction state for Unity screen-space uGUI canvases (hover/press/toggle/slider).
    pub ugui_state: &'a mut UguiInteractionState,
    /// High-level uGUI events (button clicks, toggles, slider changes) collected since the previous
    /// frame.
    pub ugui_events: &'a [UguiEvent],
    /// The underlying wgpu renderer (`device()`, `queue()`, `upload_ui_texture()`, etc.).
    pub renderer: &'a Renderer,
    /// The uploaded GPU scene.
    pub gpu: &'a GpuScene,
    /// Current swapchain frame texture view (world + 3D UI + screen-space uGUI already drawn into it).
    pub target: &'a wgpu::TextureView,
    /// Surface texture format.
    pub format: wgpu::TextureFormat,
    /// Current physical pixel dimensions `(width, height)`.
    pub size: (u32, u32),
    /// Per-frame render statistics from the world + 3D UI + uGUI passes.
    pub stats: FrameStats,
    /// Active camera (mutable so host UI controls can inspect or move it).
    pub camera: &'a mut Camera,
    /// Elapsed animation time in seconds.
    pub elapsed: f32,
}

/// Context passed to [`CustomUiHandler::on_window_event`] before uGUI or camera controls see the
/// event.
pub struct UiEventContext<'a> {
    /// Native OS window (useful for integrations such as `egui-winit`).
    pub window: &'a Window,
    /// Current physical pixel dimensions `(width, height)`.
    pub size: (u32, u32),
    /// Active camera (mutable so custom UI controls can move it directly).
    pub camera: &'a mut Camera,
    /// Mutable interaction state of Unity ScreenSpace uGUI canvases.
    pub ugui_state: &'a mut UguiInteractionState,
    /// Latest cursor position in physical pixels, if known.
    pub cursor_pos: Option<(f32, f32)>,
}

/// Host-supplied custom UI integration with strict top priority over Unity uGUI and built-in
/// camera controls.
///
/// Priority order for both rendering and input:
/// 1. **Custom UI** (drawn last = always on top; receives input first and blocks uGUI/camera)
/// 2. **Unity uGUI** (drawn below custom UI; receives pointer input only when custom UI did not
///    claim it)
/// 3. **3D Camera / window controls** (receives input only when neither UI claimed it)
pub trait CustomUiHandler {
    /// Inspect or handle a raw `winit` [`WindowEvent`] BEFORE Unity uGUI and camera controls.
    ///
    /// Return `true` if the custom UI consumed the event; input events (`KeyboardInput`,
    /// `MouseInput`, `CursorMoved`, `MouseWheel`) will then be blocked from reaching uGUI or
    /// camera controls, and any underlying uGUI hover/press state will be cleared.
    fn on_window_event(&mut self, _event: &WindowEvent, _ctx: &mut UiEventContext<'_>) -> bool {
        false
    }

    /// Return `true` if custom UI currently owns pointer input at physical pixel `(x, y)` (for
    /// example `egui::Context::is_pointer_over_area()`).
    ///
    /// Note that any input-blocking quads drawn into [`UiContext::ui`] (`UiDrawList`) are also
    /// hit-tested automatically, so simple `UiDrawList` panels block uGUI without needing to
    /// override this method.
    fn wants_pointer(&self, _x: f32, _y: f32) -> bool {
        false
    }

    /// Return `true` if custom UI currently owns keyboard input (e.g. a focused text field).
    fn wants_keyboard(&self) -> bool {
        false
    }

    /// Draw custom UI for the current frame. Runs AFTER world, 3D UI and ScreenSpace uGUI have
    /// rendered, so custom UI always appears on top at full native resolution.
    fn on_draw(&mut self, ctx: &mut UiContext<'_>);
}

struct FnUiHandler<F>(F);

impl<F: FnMut(&mut UiContext<'_>)> CustomUiHandler for FnUiHandler<F> {
    fn on_draw(&mut self, ctx: &mut UiContext<'_>) {
        (self.0)(ctx);
    }
}

/// Run the window loop until the user closes it.
pub fn run(scene: &RenderScene, camera: Camera, options: Options) -> Result<()> {
    run_with_ui(scene, camera, options, |_| {})
}

/// Run the window loop with a custom per-frame UI overlay callback.
///
/// The callback runs every frame after the (optionally foveated) 3D world, depth-occluded 3D UI
/// and ScreenSpace uGUI have rendered, so custom UI is always drawn on top at full native
/// resolution. Any non-passthrough geometry drawn into [`UiContext::ui`] also automatically blocks
/// pointer events from reaching uGUI or camera controls underneath.
pub fn run_with_ui<F>(scene: &RenderScene, camera: Camera, options: Options, on_ui: F) -> Result<()>
where
    F: FnMut(&mut UiContext<'_>),
{
    run_with_custom_ui(scene, camera, options, FnUiHandler(on_ui))
}

/// Run the window loop with a full [`CustomUiHandler`] that receives window events before Unity
/// uGUI and draws on top of Unity uGUI at native resolution.
pub fn run_with_custom_ui<H>(
    scene: &RenderScene,
    camera: Camera,
    options: Options,
    handler: H,
) -> Result<()>
where
    H: CustomUiHandler,
{
    let event_loop = EventLoop::new()?;
    // Poll, so the animation advances even when no input arrives.
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App {
        scene,
        camera,
        options: options.clone(),
        mode: options.mode,
        shader: options
            .shader
            .unwrap_or_else(|| options.quality.default_shader_mode()),
        shader_override: options.shader,
        quality: options.quality,
        lod: options.lod,
        #[cfg(feature = "vr")]
        vr_device: options.vr_device.clone(),
        #[cfg(feature = "vr")]
        foveation: options.foveation,
        ugui_enabled: options.ugui,
        ugui_state: UguiInteractionState::new(),
        ugui_events: Vec::new(),
        ui_list: UiDrawList::new(),
        handler,
        state: None,
        home: camera,
        started: Instant::now(),
        elapsed: 0.0,
        paused: false,
        dragging: false,
        panning: false,
        modifiers: ModifiersState::empty(),
        cursor_pos: None,
        last_cursor: None,
        keys: std::collections::HashSet::new(),
        last_frame: Instant::now(),
    };
    event_loop.run_app(&mut app)?;
    Ok(())
}

/// Everything that exists once the GPU and the window are up.
struct State {
    window: Arc<Window>,
    renderer: Renderer,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    gpu: GpuScene,
    /// The depth target, rebuilt whenever the size changes.
    depth: Option<wgpu::TextureView>,
    size: (u32, u32),
}

struct App<'a, H> {
    scene: &'a RenderScene,
    camera: Camera,
    options: Options,
    mode: ScreenMode,
    shader: ShaderMode,
    shader_override: Option<ShaderMode>,
    quality: QualityTier,
    lod: LodSettings,
    #[cfg(feature = "vr")]
    vr_device: Option<String>,
    #[cfg(feature = "vr")]
    foveation: FoveationConfig,
    ugui_enabled: bool,
    ugui_state: UguiInteractionState,
    ugui_events: Vec<UguiEvent>,
    ui_list: UiDrawList,
    handler: H,
    state: Option<State>,
    /// The camera the window opened with, restored by the `R` key.
    home: Camera,
    started: Instant,
    elapsed: f32,
    paused: bool,
    dragging: bool,
    /// Moving the view sideways instead of orbiting, from the right or middle button.
    panning: bool,
    modifiers: ModifiersState,
    /// Latest cursor position in physical pixels, kept even while not dragging for uGUI hit-testing.
    cursor_pos: Option<(f32, f32)>,
    last_cursor: Option<(f64, f64)>,
    /// The movement keys currently held, so WASD keeps flying while the frame draws.
    keys: std::collections::HashSet<KeyCode>,
    /// The previous frame's time, for frame-rate independent movement.
    last_frame: Instant,
}

impl<H: CustomUiHandler> App<'_, H> {
    fn window_title(&self) -> String {
        // The tier is shown beside the mode because at low and medium the mode is forced to lite by
        // the tier, and a reader of the title bar should be able to tell an override from a default.
        #[cfg_attr(not(feature = "vr"), allow(unused_mut, clippy::useless_vec))]
        let mut parts = vec![
            format!("quality={}", self.quality),
            format!("shader={}", self.shader.as_str()),
        ];
        #[cfg(feature = "vr")]
        if let Some(device) = &self.vr_device {
            parts.push(format!("vr={device}"));
            if self.foveation.is_active() {
                parts.push(format!(
                    "foveated {:.0}%",
                    self.foveation.outer_scale * 100.0
                ));
            }
        }
        format!("unity-render — {} [{}]", self.scene.name, parts.join(" | "))
    }

    /// Create the window, the surface and the GPU copy of the scene.
    fn create(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        let attributes = Window::default_attributes()
            .with_title(self.window_title())
            .with_inner_size(LogicalSize::new(
                f64::from(self.options.size.0),
                f64::from(self.options.size.1),
            ));
        let window = Arc::new(event_loop.create_window(attributes)?);
        let (renderer, surface, mut config) =
            Renderer::for_surface_with_device(window.clone(), &self.options.backends.gpu_device)?;
        renderer.set_quality(self.quality);
        renderer.set_precision(self.options.precision);
        if let Some(shader) = self.options.shader {
            renderer.set_shader_mode(shader);
        }
        renderer.set_real_shaders_enabled(self.options.real_shaders);
        renderer.set_lod_settings(self.lod);
        #[cfg(feature = "vr")]
        if self.vr_device.is_some() {
            renderer.set_foveation(self.foveation);
        }
        renderer.set_ugui_enabled(self.ugui_enabled);
        for warning in self.options.backends.warnings() {
            eprintln!("unity-toolkit render: warning: {warning}");
        }
        renderer.set_skinning_mode(
            match self.options.backends.resolve(BackendFeature::Skinning).used {
                Backend::Cpu => SkinningMode::Cpu,
                _ => SkinningMode::Gpu,
            },
        );
        let size = window.inner_size();
        renderer.configure_surface(&surface, &mut config, size.width, size.height);
        let gpu = renderer.upload(self.scene)?;
        let depth = renderer
            .depth_texture(size.width.max(1), size.height.max(1))
            .1;
        if self.options.controls {
            print_controls();
        }
        self.state = Some(State {
            window,
            renderer,
            surface,
            config,
            gpu,
            depth: Some(depth),
            size: (size.width.max(1), size.height.max(1)),
        });
        self.apply_mode()?;
        Ok(())
    }

    /// Put the window into the current [`ScreenMode`].
    fn apply_mode(&mut self) -> Result<()> {
        let Some(state) = self.state.as_ref() else {
            return Ok(());
        };
        let fullscreen = match self.mode {
            ScreenMode::Windowed => None,
            ScreenMode::Borderless => Some(Fullscreen::Borderless(None)),
            ScreenMode::Exclusive => {
                let monitor = state
                    .window
                    .current_monitor()
                    .or_else(|| state.window.primary_monitor())
                    .ok_or_else(|| anyhow::anyhow!("no monitor to go fullscreen on"))?;
                let current = monitor.size();
                let mut modes: Vec<_> = monitor.video_modes().collect();
                modes.sort_by_key(|m| {
                    let size = m.size();
                    (
                        size.width != current.width || size.height != current.height,
                        std::cmp::Reverse(m.refresh_rate_millihertz()),
                    )
                });
                match modes.first() {
                    Some(mode) => Some(Fullscreen::Exclusive(mode.clone())),
                    None => Some(Fullscreen::Borderless(None)),
                }
            }
        };
        state.window.set_fullscreen(fullscreen);
        Ok(())
    }

    /// Resize the surface and its depth target.
    fn resize(&mut self, width: u32, height: u32) {
        let Some(state) = self.state.as_mut() else {
            return;
        };
        if width == 0 || height == 0 {
            return;
        }
        if state.size == (width, height) {
            return;
        }
        state.size = (width, height);
        state
            .renderer
            .configure_surface(&state.surface, &mut state.config, width, height);
        state.depth = Some(state.renderer.depth_texture(width, height).1);
    }

    /// Draw one frame into the window's surface.
    fn draw(&mut self) -> Result<()> {
        let time = self.time();
        self.advance();
        let Some(state) = &mut self.state else {
            return Ok(());
        };
        let (width, height) = state.size;
        state.renderer.prepare(&state.gpu, time);
        let view = unity_render_core::camera::View::mono(
            &self.camera,
            width as f32 / height.max(1) as f32,
        );
        {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            if std::env::var_os("UNITY_RENDER_DEBUG").is_some()
                && N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 5
            {
                eprintln!(
                    "draw {}x{} fmt={:?} cam yaw={:.2} pitch={:.2} dist={:.2} eye={:?}",
                    width,
                    height,
                    state.config.format,
                    self.camera.yaw,
                    self.camera.pitch,
                    self.camera.distance,
                    view.eye,
                );
            }
        }
        let frame = match state.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                state
                    .renderer
                    .configure_surface(&state.surface, &mut state.config, width, height);
                frame
            }
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation => return Ok(()),
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                state
                    .renderer
                    .configure_surface(&state.surface, &mut state.config, width, height);
                return Ok(());
            }
        };
        let target = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let depth = state
            .depth
            .get_or_insert_with(|| state.renderer.depth_texture(width, height).1);
        state.renderer.draw_into_with_ugui(
            &state.gpu,
            &view,
            &self.ugui_state,
            None,
            &target,
            state.config.format,
            depth,
            width,
            height,
        )?;
        {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            if std::env::var_os("UNITY_RENDER_DEBUG").is_some()
                && N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 5
            {
                let st = state.renderer.last_stats();
                eprintln!(
                    "draw stats total={} drawn={} frustum_culled={} distance_culled={} draws={}",
                    st.total_instances,
                    st.drawn_instances,
                    st.frustum_culled,
                    st.distance_culled,
                    st.draw_calls,
                );
            }
        }
        self.ui_list.clear();
        {
            let mut ctx = UiContext {
                ui: &mut self.ui_list,
                ugui_state: &mut self.ugui_state,
                ugui_events: &self.ugui_events,
                renderer: &state.renderer,
                gpu: &state.gpu,
                target: &target,
                format: state.config.format,
                size: (width, height),
                stats: state.renderer.last_stats(),
                camera: &mut self.camera,
                elapsed: time,
            };
            self.handler.on_draw(&mut ctx);
        }
        self.ugui_events.clear();
        if !self.ui_list.is_empty() {
            state.renderer.draw_ui_2d_into(
                Some(&state.gpu),
                &self.ui_list,
                &target,
                state.config.format,
                width,
                height,
                None,
            )?;
        }
        drop(frame);
        Ok(())
    }

    /// Move the camera for the frame: one step of WASD, Q/E, shift (fast) and ctrl (slow).
    fn advance(&mut self) {
        let now = Instant::now();
        let seconds = (now - self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;
        if !self.options.controls || self.keys.is_empty() {
            return;
        }
        let axis = |plus: KeyCode, minus: KeyCode| {
            f32::from(u8::from(self.keys.contains(&plus)))
                - f32::from(u8::from(self.keys.contains(&minus)))
        };
        let forward = axis(KeyCode::KeyW, KeyCode::KeyS);
        let right = axis(KeyCode::KeyD, KeyCode::KeyA);
        let rise = axis(KeyCode::KeyE, KeyCode::KeyQ);
        if forward == 0.0 && right == 0.0 && rise == 0.0 {
            return;
        }
        let multiplier = if self.modifiers.shift_key() {
            4.0
        } else if self.modifiers.control_key() {
            0.25
        } else {
            1.0
        };
        self.camera
            .fly_scaled(forward, right, rise, seconds, multiplier);
    }

    /// The animation time for this frame, wrapped into the clip length.
    fn time(&mut self) -> f32 {
        if self.paused {
            return self.elapsed;
        }
        let elapsed = self.started.elapsed().as_secs_f32() * self.options.speed;
        let length = self
            .state
            .as_ref()
            .map_or(0.0, |s| s.gpu.animation_length());
        self.elapsed = if length > 0.0 {
            elapsed % length
        } else {
            elapsed
        };
        self.elapsed
    }

    fn sync_renderer_settings(&self) {
        if let Some(state) = self.state.as_ref() {
            state.renderer.set_quality(self.quality);
            // Only an explicit override (Options or the P toggle) pins the
            // reproduction shader; otherwise the tier decides and the
            // real-shader path may draw.
            match self.shader_override {
                Some(shader) => state.renderer.set_shader_mode(shader),
                None => state.renderer.clear_shader_override(),
            }
            state.renderer.set_lod_settings(self.lod);
            #[cfg(feature = "vr")]
            if self.vr_device.is_some() {
                state.renderer.set_foveation(self.foveation);
            }
            state.renderer.set_ugui_enabled(self.ugui_enabled);
            state.window.set_title(&self.window_title());
        }
    }

    fn record_ugui_events(&mut self, events: Vec<UguiEvent>) {
        for ev in events {
            eprintln!("unity-toolkit render: uGUI {ev:?}");
            self.ugui_events.push(ev);
        }
    }

    fn custom_ui_owns_pointer(&self, x: f32, y: f32) -> bool {
        self.handler.wants_pointer(x, y) || self.ui_list.hit_test(x, y)
    }
}

impl<H: CustomUiHandler> ApplicationHandler for App<'_, H> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        if let Err(error) = self.create(event_loop) {
            eprintln!("unity-toolkit render: {error:#}");
            event_loop.exit();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        // Keep essential cursor/modifier tracking up to date even when custom UI consumes an event.
        match &event {
            WindowEvent::ModifiersChanged(modifiers) => self.modifiers = modifiers.state(),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = Some((position.x as f32, position.y as f32));
            }
            _ => {}
        }

        // Priority 1: Custom UI always sees window events before uGUI and camera controls.
        let custom_consumed = if let Some(state) = self.state.as_ref() {
            let mut ctx = UiEventContext {
                window: &state.window,
                size: state.size,
                camera: &mut self.camera,
                ugui_state: &mut self.ugui_state,
                cursor_pos: self.cursor_pos,
            };
            self.handler.on_window_event(&event, &mut ctx)
        } else {
            false
        };

        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Focused(false) => {
                // Losing focus mid-flight must not leave the camera drifting or uGUI stuck.
                self.keys.clear();
                self.dragging = false;
                self.panning = false;
                self.last_cursor = None;
                self.ugui_state.cancel_pointer();
            }
            WindowEvent::Resized(size) => self.resize(size.width, size.height),
            WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(state) = self.state.as_ref() {
                    let size = state.window.inner_size();
                    self.resize(size.width, size.height);
                }
            }
            WindowEvent::ModifiersChanged(_) => {}
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Released {
                    if let PhysicalKey::Code(code) = event.physical_key {
                        self.keys.remove(&code);
                    }
                }
                if custom_consumed || self.handler.wants_keyboard() || !self.options.controls {
                    return;
                }
                // WASD/QE movement is stateful: remember what is held, act in `advance`.
                if let PhysicalKey::Code(code) = event.physical_key {
                    if matches!(
                        code,
                        KeyCode::KeyW
                            | KeyCode::KeyA
                            | KeyCode::KeyS
                            | KeyCode::KeyD
                            | KeyCode::KeyQ
                            | KeyCode::KeyE
                    ) {
                        if event.state == ElementState::Pressed {
                            self.keys.insert(code);
                        } else {
                            self.keys.remove(&code);
                        }
                        return;
                    }
                }
                if event.state != ElementState::Pressed || event.repeat {
                    return;
                }
                match event.logical_key {
                    Key::Named(NamedKey::Escape) => event_loop.exit(),
                    Key::Named(NamedKey::F11) => {
                        self.mode = if self.mode == ScreenMode::Borderless {
                            ScreenMode::Windowed
                        } else {
                            ScreenMode::Borderless
                        };
                        if let Err(error) = self.apply_mode() {
                            eprintln!("unity-toolkit render: {error:#}");
                        }
                    }
                    Key::Named(NamedKey::F10) => {
                        self.mode = ScreenMode::Windowed;
                        if let Err(error) = self.apply_mode() {
                            eprintln!("unity-toolkit render: {error:#}");
                        }
                    }
                    Key::Named(NamedKey::Enter) if self.modifiers.alt_key() => {
                        self.mode = if self.mode == ScreenMode::Exclusive {
                            ScreenMode::Windowed
                        } else {
                            ScreenMode::Exclusive
                        };
                        if let Err(error) = self.apply_mode() {
                            eprintln!("unity-toolkit render: {error:#}");
                        }
                    }
                    Key::Named(NamedKey::Space) => self.paused = !self.paused,
                    // Refocus: back to the camera the window opened with.
                    Key::Character(ref c) if c.eq_ignore_ascii_case("r") => {
                        self.camera = self.home;
                    }
                    // Shader toggle: PBR <-> Lite.
                    Key::Character(ref c) if c.eq_ignore_ascii_case("p") => {
                        self.shader = self.shader.toggled();
                        self.shader_override = Some(self.shader);
                        self.sync_renderer_settings();
                        eprintln!("unity-toolkit render: shader = {}", self.shader.as_str());
                    }
                    // Frustum culling toggle.
                    Key::Character(ref c) if c.eq_ignore_ascii_case("c") => {
                        self.lod.frustum_culling = !self.lod.frustum_culling;
                        self.sync_renderer_settings();
                        eprintln!(
                            "unity-toolkit render: frustum culling = {}",
                            if self.lod.frustum_culling {
                                "on"
                            } else {
                                "off"
                            }
                        );
                    }
                    // Distance LOD toggle.
                    Key::Character(ref c) if c.eq_ignore_ascii_case("l") => {
                        self.lod.lod_enabled = !self.lod.lod_enabled;
                        self.sync_renderer_settings();
                        eprintln!(
                            "unity-toolkit render: distance LOD = {}",
                            if self.lod.lod_enabled { "on" } else { "off" }
                        );
                    }
                    // Foveated rendering toggle (World only; UI stays native resolution).
                    // VR mode only: on the desktop view the key does nothing, so a connected
                    // headset can never pull the viewer into VR behaviour unasked.
                    #[cfg(feature = "vr")]
                    Key::Character(ref c)
                        if c.eq_ignore_ascii_case("f") && self.vr_device.is_some() =>
                    {
                        self.foveation = if self.foveation.is_active() {
                            FoveationConfig::disabled()
                        } else {
                            FoveationConfig::balanced()
                        };
                        self.sync_renderer_settings();
                        eprintln!(
                            "unity-toolkit render: foveation = {}",
                            if self.foveation.is_active() {
                                "balanced"
                            } else {
                                "off"
                            }
                        );
                    }
                    // Screen-space uGUI overlay toggle.
                    Key::Character(ref c) if c.eq_ignore_ascii_case("u") => {
                        self.ugui_enabled = !self.ugui_enabled;
                        self.sync_renderer_settings();
                        eprintln!(
                            "unity-toolkit render: uGUI = {}",
                            if self.ugui_enabled { "on" } else { "off" }
                        );
                    }
                    // Print render & culling stats.
                    Key::Character(ref c) if c.eq_ignore_ascii_case("i") => {
                        if let Some(state) = self.state.as_ref() {
                            let st = state.renderer.last_stats();
                            eprintln!(
                                "unity-toolkit render: shader={} batches={} inst={}/{} (frustum_culled={} dist_culled={}) draws={} tris={} lod={:?}",
                                self.shader.as_str(),
                                state.gpu.static_batch_count(),
                                st.drawn_instances,
                                st.total_instances,
                                st.frustum_culled,
                                st.distance_culled,
                                st.draw_calls,
                                st.triangles,
                                st.lod_counts,
                            );
                        }
                    }
                    // Camera move speed adjustments.
                    Key::Character(ref c) if c == "[" || c == "-" => {
                        self.camera.adjust_speed(1.0 / 1.4);
                        eprintln!(
                            "unity-toolkit render: move speed = {:.2}x",
                            self.camera.move_speed
                        );
                    }
                    Key::Character(ref c) if c == "]" || c == "+" || c == "=" => {
                        self.camera.adjust_speed(1.4);
                        eprintln!(
                            "unity-toolkit render: move speed = {:.2}x",
                            self.camera.move_speed
                        );
                    }
                    // Preset viewpoints 1..7.
                    Key::Character(ref c) => {
                        let preset = match c.as_str() {
                            "1" => Some(CameraPreset::Front),
                            "2" => Some(CameraPreset::Back),
                            "3" => Some(CameraPreset::Left),
                            "4" => Some(CameraPreset::Right),
                            "5" => Some(CameraPreset::Top),
                            "6" => Some(CameraPreset::Bottom),
                            "7" => Some(CameraPreset::Isometric),
                            _ => None,
                        };
                        if let Some(preset) = preset {
                            self.camera.apply_preset(preset);
                        }
                    }
                    _ => {}
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let pressed = state == ElementState::Pressed;
                let custom_owns = custom_consumed
                    || self
                        .cursor_pos
                        .is_some_and(|(x, y)| self.custom_ui_owns_pointer(x, y));
                if custom_owns {
                    if !pressed {
                        self.dragging = false;
                        self.panning = false;
                        self.last_cursor = None;
                    }
                    self.ugui_state.cancel_pointer();
                    return;
                }
                if !self.options.controls {
                    return;
                }
                // Priority 2: Unity uGUI (only reached when custom UI did not claim the pointer).
                if button == MouseButton::Left && self.ugui_enabled {
                    if let (Some((x, y)), Some(st)) = (self.cursor_pos, self.state.as_ref()) {
                        if st.gpu.has_screen_ugui() {
                            if pressed {
                                let (consumed, evs) =
                                    st.gpu.ugui_pointer_down(&mut self.ugui_state, x, y);
                                self.record_ugui_events(evs);
                                if consumed {
                                    return;
                                }
                            } else {
                                let (_consumed, evs) =
                                    st.gpu.ugui_pointer_up(&mut self.ugui_state, x, y);
                                self.record_ugui_events(evs);
                            }
                        }
                    }
                }
                // Priority 3: 3D camera controls.
                match button {
                    // Shift+left drags the view like the middle button does.
                    MouseButton::Left if pressed => {
                        if self.modifiers.shift_key() {
                            self.panning = true;
                        } else {
                            self.dragging = true;
                        }
                    }
                    MouseButton::Middle | MouseButton::Right => self.panning = pressed,
                    _ => {}
                }
                if state == ElementState::Released {
                    self.dragging = false;
                    self.panning = false;
                }
                if !self.dragging && !self.panning {
                    self.last_cursor = None;
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let now = (position.x, position.y);
                let px = position.x as f32;
                let py = position.y as f32;
                if custom_consumed
                    || (!self.dragging && !self.panning && self.custom_ui_owns_pointer(px, py))
                {
                    self.ugui_state.clear_hover();
                    self.last_cursor = Some(now);
                    return;
                }
                if !self.options.controls {
                    return;
                }
                // Priority 2: Unity uGUI.
                if self.ugui_enabled && !self.dragging && !self.panning {
                    if let Some(st) = self.state.as_ref() {
                        if st.gpu.has_screen_ugui() {
                            let (consumed, evs) =
                                st.gpu.ugui_pointer_move(&mut self.ugui_state, px, py);
                            self.record_ugui_events(evs);
                            if consumed {
                                self.last_cursor = Some(now);
                                return;
                            }
                        }
                    }
                }
                // Priority 3: 3D camera orbit / pan.
                if self.dragging || self.panning {
                    if let Some((x, y)) = self.last_cursor {
                        let dx = (now.0 - x) as f32;
                        let dy = (now.1 - y) as f32;
                        if self.dragging {
                            self.camera.yaw -= dx * 0.01;
                            self.camera.pitch = (self.camera.pitch + dy * 0.01).clamp(-1.5, 1.5);
                        } else {
                            let height = self
                                .state
                                .as_ref()
                                .map_or(720.0, |state| state.size.1 as f32);
                            self.camera.pan(dx, dy, height);
                        }
                    }
                }
                self.last_cursor = Some(now);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let custom_owns = custom_consumed
                    || self
                        .cursor_pos
                        .is_some_and(|(x, y)| self.custom_ui_owns_pointer(x, y));
                if custom_owns || !self.options.controls {
                    return;
                }
                let amount = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(position) => position.y as f32 * 0.02,
                };
                // Zoom proportionally, so the step feels the same near and far.
                let factor = (1.0 - amount * 0.1).clamp(0.2, 5.0);
                self.camera.distance = (self.camera.distance * factor).max(0.05);
            }
            WindowEvent::RedrawRequested => {
                if let Err(error) = self.draw() {
                    eprintln!("unity-toolkit render: {error:#}");
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(state) = self.state.as_ref() {
            state.window.request_redraw();
        }
    }
}

fn print_controls() {
    eprintln!(
        "controls: WASD = move, Q/E = down/up, Shift = 4x, Ctrl = 0.25x, [/] = speed, \
         1-7 = preset views, left drag = orbit, right/middle/shift drag = pan, wheel = zoom, \
         R = refocus, P = PBR/Lite shader, F = foveation, U = uGUI, C = culling, L = LOD, I = stats, \
         F11 = borderless, Alt+Enter = exclusive, F10 = windowed, Space = pause, Esc = quit"
    );
}
