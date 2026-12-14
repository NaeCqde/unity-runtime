//! The window loop and the offscreen render mode: each frame steps the simulation, moves every dynamic instance through the [`GpuScene`] setters, follows it with an orbit camera and draws into the window surface (or a PNG).

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

use unity_render_core::camera::{Camera, View};
use unity_render_core::load::load_any;
use unity_render_core::math::Mat4;
use unity_render_core::model::RenderScene;
use unity_render_core::ui::UiDrawList;
use unity_render_gpu::renderer::GpuScene;
use unity_render_gpu::{wgpu, Renderer};
use unity_scene::ugui::UguiInteractionState;

use crate::game::{GameState, Input};
use crate::world::{self, Handles};

/// Sensitivity of mouse-drag orbiting, radians per pixel.
const ORBIT_SENS: f32 = 0.005;
/// Clamp on the orbit pitch so the camera never flips over the top.
const PITCH_LIMIT: f32 = 1.35;
/// Closest and furthest orbit distance in world units.
const DIST_MIN: f32 = 3.0;
const DIST_MAX: f32 = 40.0;

/// Build the arena scene, optionally appending an animated avatar as the player body at skinned ordinal 0.
fn build_scene(seed: u64, avatar: Option<&Path>) -> Result<(RenderScene, Handles)> {
    let (mut scene, mut handles) = world::build(seed);
    if let Some(path) = avatar {
        match load_any(path) {
            Ok(av) => {
                scene.append(av, Mat4::identity());
                handles.player_skinned = true;
            }
            Err(e) => eprintln!("unity-render-game: avatar load failed ({e:#}), using capsule"),
        }
    }
    // World-space canvases on the avatar are baked by the evaluation layer, not by the loader.
    unity_scene::ugui::bake_world_canvases(&mut scene);
    Ok((scene, handles))
}

/// A yaw-only quaternion for spinning orbs.
fn quat_yaw(a: f32) -> [f32; 4] {
    [0.0, (a * 0.5).sin(), 0.0, (a * 0.5).cos()]
}

/// Move every dynamic instance to where `state` says it is at time `time`: the player (capsule or avatar), bobbing and spinning orbs, and chasing enemies. Collected orbs are scaled to zero so they vanish.
pub fn move_instances(gpu: &mut GpuScene, state: &GameState, handles: &Handles, time: f32) {
    let p = state.player;
    // The capsule body was built at 0.8 x 1.6 x 0.8; an appended avatar root moves at unit scale.
    let player_scale = if handles.player_skinned {
        [1.0, 1.0, 1.0]
    } else {
        [0.8, 1.6, 0.8]
    };
    let player_model = Mat4::from_trs(p, [0.0, 0.0, 0.0, 1.0], player_scale);
    if handles.player_skinned {
        gpu.set_skinned_model(0, player_model);
    } else {
        gpu.set_static_instance_model(handles.player_geo, 0, player_model);
    }

    for (i, orb) in handles.orbs.iter().enumerate() {
        if state.orb_taken[i] {
            gpu.set_static_instance_model(
                orb.geometry_id,
                0,
                Mat4::from_trs(orb.home, quat_yaw(0.0), [0.0, 0.0, 0.0]),
            );
            continue;
        }
        let bob = (time * 2.0 + orb.phase).sin() * 0.25;
        let spin = time * 1.5 + orb.phase;
        let pulse = 1.0 + (time * 3.0 + orb.phase).sin() * 0.1;
        let model = Mat4::from_trs(
            [orb.home[0], orb.home[1] + bob, orb.home[2]],
            quat_yaw(spin),
            [0.6 * pulse, 0.6 * pulse, 0.6 * pulse],
        );
        gpu.set_static_instance_model(orb.geometry_id, 0, model);
    }

    for (i, enemy) in handles.enemies.iter().enumerate() {
        let model = Mat4::from_trs(state.enemy_pos[i], [0.0, 0.0, 0.0, 1.0], [0.8, 1.6, 0.8]);
        gpu.set_static_instance_model(enemy.geometry_id, 0, model);
    }
}

/// Everything that exists once the GPU and the window are up.
struct SurfaceState {
    window: Arc<Window>,
    renderer: Renderer,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    gpu: GpuScene,
    depth: Option<wgpu::TextureView>,
    size: (u32, u32),
}

/// The whole game: world handles, match state, camera orbit and input, plus the GPU surface once created.
struct App {
    scene: RenderScene,
    handles: Handles,
    state: GameState,
    camera: Camera,
    home: Camera,
    keys: HashSet<KeyCode>,
    dragging: bool,
    last_cursor: Option<(f64, f64)>,
    jump_requested: bool,
    time: f32,
    last_frame: Instant,
    ui_list: UiDrawList,
    ugui_state: UguiInteractionState,
    surface_state: Option<SurfaceState>,
}

impl App {
    fn new(scene: RenderScene, handles: Handles) -> Self {
        let camera = Camera {
            target: [0.0, 1.6, 0.0],
            yaw: 0.6,
            pitch: 0.35,
            distance: 12.0,
            ..Default::default()
        };
        let home = camera;
        let state = GameState::new(&handles);
        Self {
            scene,
            handles,
            state,
            camera,
            home,
            keys: HashSet::new(),
            dragging: false,
            last_cursor: None,
            jump_requested: false,
            time: 0.0,
            last_frame: Instant::now(),
            ui_list: UiDrawList::new(),
            ugui_state: UguiInteractionState::new(),
            surface_state: None,
        }
    }

    /// Resize the surface and its depth target to `(width, height)`.
    fn resize(&mut self, width: u32, height: u32) {
        let Some(s) = self.surface_state.as_mut() else {
            return;
        };
        if width == 0 || height == 0 || s.size == (width, height) {
            return;
        }
        s.size = (width, height);
        s.renderer
            .configure_surface(&s.surface, &mut s.config, width, height);
        s.depth = Some(s.renderer.depth_texture(width.max(1), height.max(1)).1);
    }

    /// One frame of input turned into world-space movement relative to the camera heading.
    fn input(&self) -> Input {
        let held = |k: KeyCode| self.keys.contains(&k);
        let fwd = self.camera.forward();
        let right = self.camera.right();
        let mut fx = [fwd[0], 0.0, fwd[2]];
        let mut rx = [right[0], 0.0, right[2]];
        for v in [&mut fx, &mut rx] {
            let l = (v[0] * v[0] + v[2] * v[2]).sqrt();
            if l > 1e-5 {
                v[0] /= l;
                v[2] /= l;
            }
        }
        let z = f32::from(held(KeyCode::KeyW)) - f32::from(held(KeyCode::KeyS));
        let x = f32::from(held(KeyCode::KeyD)) - f32::from(held(KeyCode::KeyA));
        Input {
            move_x: rx[0] * x + fx[0] * z,
            move_z: rx[2] * x + fx[2] * z,
            jump: self.jump_requested,
            sprint: held(KeyCode::ShiftLeft) || held(KeyCode::ShiftRight),
        }
    }

    /// Step the match, move the instances and follow with the camera; returns nothing, draws happen in `draw`.
    fn advance(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;
        self.time += dt;
        let input = self.input();
        self.state.step(dt, &input, &self.handles);
        self.jump_requested = false;

        // Third-person follow cam: keep the orbit angles/distance the player set, retarget at the head.
        self.camera.target = [
            self.state.player[0],
            self.state.player[1] + 0.6,
            self.state.player[2],
        ];

        if let Some(s) = self.surface_state.as_mut() {
            move_instances(&mut s.gpu, &self.state, &self.handles, self.time);
            s.renderer.prepare(&s.gpu, self.time);
        }
    }

    /// Draw one frame into the window surface and overlay the HUD.
    fn draw(&mut self) -> Result<()> {
        let Some(s) = self.surface_state.as_mut() else {
            return Ok(());
        };
        let (width, height) = s.size;
        let SurfaceState {
            renderer,
            surface,
            config,
            gpu,
            depth,
            ..
        } = s;
        let aspect = width as f32 / height.max(1) as f32;
        let view = View::mono(&self.camera, aspect);

        let frame = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) => f,
            wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            _ => return Ok(()),
        };
        let target = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let depth =
            depth.get_or_insert_with(|| renderer.depth_texture(width.max(1), height.max(1)).1);

        renderer.draw_into_with_ugui(
            gpu,
            &view,
            &self.ugui_state,
            None,
            &target,
            config.format,
            depth,
            width,
            height,
        )?;

        self.ui_list.clear();
        crate::hud::draw_hud(&mut self.ui_list, &self.state, width as f32, height as f32);
        if !self.ui_list.is_empty() {
            renderer.draw_ui_2d_into(
                Some(gpu),
                &self.ui_list,
                &target,
                config.format,
                width,
                height,
                None,
            )?;
        }
        drop(frame);
        Ok(())
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.surface_state.is_some() {
            return;
        }
        let attributes = winit::window::Window::default_attributes()
            .with_title("orb-runner")
            .with_inner_size(winit::dpi::LogicalSize::new(1280.0f64, 720.0f64));
        let window = match event_loop.create_window(attributes) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("unity-render-game: window create failed: {e:#}");
                event_loop.exit();
                return;
            }
        };
        let (renderer, surface, mut config) = match Renderer::for_surface(window.clone()) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("unity-render-game: surface create failed: {e:#}");
                event_loop.exit();
                return;
            }
        };
        let size = window.inner_size();
        renderer.configure_surface(&surface, &mut config, size.width.max(1), size.height.max(1));
        let gpu = match renderer.upload(&self.scene) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("unity-render-game: upload failed: {e:#}");
                event_loop.exit();
                return;
            }
        };
        let depth = renderer
            .depth_texture(size.width.max(1), size.height.max(1))
            .1;
        eprintln!("{}", crate::hud::legend());
        eprintln!("controls: WASD move, drag orbit, wheel zoom, Space jump, Shift sprint, R reset, Esc quit");
        self.surface_state = Some(SurfaceState {
            window,
            renderer,
            surface,
            config,
            gpu,
            depth: Some(depth),
            size: (size.width.max(1), size.height.max(1)),
        });
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested | WindowEvent::Destroyed => event_loop.exit(),
            WindowEvent::Resized(size) => self.resize(size.width.max(1), size.height.max(1)),
            WindowEvent::RedrawRequested => {
                self.advance();
                if let Err(e) = self.draw() {
                    eprintln!("unity-render-game: draw failed: {e:#}");
                }
                if let Some(s) = self.surface_state.as_ref() {
                    s.window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    match event.state {
                        ElementState::Pressed => {
                            self.keys.insert(code);
                        }
                        ElementState::Released => {
                            self.keys.remove(&code);
                        }
                    }
                    if event.state == ElementState::Pressed && !event.repeat {
                        match code {
                            KeyCode::Space => self.jump_requested = true,
                            KeyCode::KeyR => {
                                self.state.reset(&self.handles);
                                self.camera = self.home;
                            }
                            KeyCode::Escape => event_loop.exit(),
                            _ => {}
                        }
                    }
                } else if let winit::keyboard::PhysicalKey::Code(_) = event.physical_key {
                    // named keys handled above only by code; nothing extra here
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.dragging {
                    if let Some(prev) = self.last_cursor {
                        let dx = (position.x - prev.0) as f32;
                        let dy = (position.y - prev.1) as f32;
                        self.camera.yaw -= dx * ORBIT_SENS;
                        self.camera.pitch =
                            (self.camera.pitch + dy * ORBIT_SENS).clamp(-PITCH_LIMIT, PITCH_LIMIT);
                    }
                    self.last_cursor = Some(position.into());
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let amount = match delta {
                    MouseScrollDelta::LineDelta(_, lines) => lines * 1.5,
                    MouseScrollDelta::PixelDelta(px) => px.y as f32 * 0.02,
                };
                self.camera.distance = (self.camera.distance - amount).clamp(DIST_MIN, DIST_MAX);
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } => {
                self.dragging = matches!(state, ElementState::Pressed);
                self.last_cursor = None;
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(s) = self.surface_state.as_ref() {
            s.window.request_redraw();
        }
    }
}

/// Open the window and run the match until it closes. `avatar` optionally replaces the capsule player with an animated body.
pub fn run_window(seed: u64, avatar: Option<&Path>) -> Result<()> {
    let (scene, handles) = build_scene(seed, avatar)?;
    let event_loop = EventLoop::new().context("creating the winit event loop")?;
    // Poll so the simulation keeps advancing even when no input arrives.
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App::new(scene, handles);
    event_loop.run_app(&mut app)?;
    Ok(())
}

/// Render one posed frame to a PNG without opening a window: builds the world, runs a few simulation steps so enemies have moved off their spawns, then draws through [`Renderer::render_to_png`].
pub fn run_offscreen(
    path: &Path,
    width: u32,
    height: u32,
    time: f32,
    seed: u64,
    avatar: Option<&Path>,
) -> Result<()> {
    let (scene, handles) = build_scene(seed, avatar)?;
    let mut state = GameState::new(&handles);
    for _ in 0..90 {
        state.step(1.0 / 60.0, &Input::default(), &handles);
    }
    let renderer = Renderer::new()?;
    let mut gpu = renderer.upload(&scene)?;
    move_instances(&mut gpu, &state, &handles, time.max(0.5));
    renderer.prepare(&gpu, time.max(0.5));
    let aspect = width as f32 / height.max(1) as f32;
    let camera = unity_scene::framing::frame_scene_at(&scene, time.max(0.5), aspect);
    renderer.render_to_png(&gpu, &camera, time.max(0.5), width, height, path)?;
    eprintln!(
        "unity-render-game: wrote {} ({}x{})",
        path.display(),
        width,
        height
    );
    Ok(())
}
