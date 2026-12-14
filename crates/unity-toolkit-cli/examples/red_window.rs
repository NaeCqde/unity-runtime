//! Minimal surface+present test: open a winit window and clear its swapchain texture to solid red
//! every frame, for ~4 seconds, so `screencapture` can tell whether ANY wgpu surface content reaches
//! the screen on this machine. If red shows up, surface+present compositing works and the black
//! viewer window is a rendering difference; if it stays black, nothing composites here at all.
//!
//! `cargo run --release -p unity-toolkit-cli --example red_window`

use std::sync::Arc;

use unity_render_gpu::{wgpu, Renderer};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

struct App {
    state: Option<State>,
}

#[allow(dead_code)]
struct State {
    window: Arc<Window>,
    renderer: Renderer,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("red window")
            .with_inner_size(LogicalSize::new(640.0f64, 360.0f64));
        let window = Arc::new(event_loop.create_window(attributes).unwrap());
        let (renderer, surface, mut config) = Renderer::for_surface(window.clone()).unwrap();
        let size = window.inner_size();
        renderer.configure_surface(&surface, &mut config, size.width.max(1), size.height.max(1));
        eprintln!(
            "red_window: fmt={:?} alpha_mode={:?} present={:?} usage={:?}",
            config.format, config.alpha_mode, config.present_mode, config.usage
        );
        self.state = Some(State {
            window,
            renderer,
            surface,
            config,
        });
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        let Some(state) = self.state.as_mut() else {
            return;
        };
        let frame = match state.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) => f,
            wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            _ => return,
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = state
            .renderer
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("red clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 1.0,
                            g: 0.0,
                            b: 0.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        state.renderer.queue().submit(Some(encoder.finish()));
        drop(frame);
        state.window.request_redraw();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _id: WindowId,
        event: winit::event::WindowEvent,
    ) {
        if matches!(event, winit::event::WindowEvent::CloseRequested) {
            event_loop.exit();
        }
    }
}

fn main() {
    let event_loop = EventLoop::new().unwrap();
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = App { state: None };
    // Run for ~4 seconds then exit by posting a quit from a thread is overkill; instead rely on the
    // caller killing us after screencapture. Keep it simple: run until closed.
    let _ = event_loop.run_app(&mut app);
}
