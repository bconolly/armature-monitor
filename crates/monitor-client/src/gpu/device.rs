//! The WebGPU adapter behind [`Renderer`](super::Renderer), through wgpu. Browser only.
//!
//! Nothing here logs or sends adapter information, and no error text is surfaced: a failure
//! becomes an [`Unavailable`] and the page shows its banner.

use super::{
    acquire, beam, crab, prop, shaders, shelf, FrameView, Renderer, Stage, Unavailable, MAX_AGENTS,
};
use monitor_core::anim::frame_due;
use monitor_core::palette::STAGE_BG;
use std::{cell::RefCell, rc::Rc};
use wasm_bindgen::{prelude::Closure, JsCast};
use web_sys::HtmlCanvasElement;

/// The page background the crabs are drawn over.
const CLEAR: wgpu::Color = wgpu::Color {
    r: STAGE_BG.0 as f64 / 255.0,
    g: STAGE_BG.1 as f64 / 255.0,
    b: STAGE_BG.2 as f64 / 255.0,
    a: 1.0,
};

/// A frame callback that can hold itself, so it can ask for the next frame.
type FrameCallback = Rc<RefCell<Option<Closure<dyn FnMut(f64)>>>>;

pub struct WgpuRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    instances: wgpu::Buffer,
    beam_pipeline: wgpu::RenderPipeline,
    beams: wgpu::Buffer,
    shelf_pipeline: wgpu::RenderPipeline,
    shelf: wgpu::Buffer,
    prop_pipeline: wgpu::RenderPipeline,
    props: wgpu::Buffer,
}

pub fn navigator_gpu_present() -> bool {
    web_sys::window()
        .map(|w| w.navigator())
        .and_then(|n| js_sys::Reflect::get(&n, &"gpu".into()).ok())
        .is_some_and(|g| !g.is_undefined() && !g.is_null())
}

impl WgpuRenderer {
    /// Asks the browser for a GPU. Never panics: every failure maps to [`Unavailable`].
    pub async fn init(canvas: HtmlCanvasElement) -> Result<Self, Unavailable> {
        let (width, height) = (canvas.width().max(1), canvas.height().max(1));
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(|_| Unavailable::NoDevice)?;
        let (adapter, device, queue) = acquire(
            navigator_gpu_present(),
            || {
                instance.request_adapter(&wgpu::RequestAdapterOptions {
                    compatible_surface: Some(&surface),
                    ..Default::default()
                })
            },
            |adapter| async {
                let (d, q) = adapter
                    .request_device(&wgpu::DeviceDescriptor::default())
                    .await?;
                Ok::<_, wgpu::RequestDeviceError>((adapter, d, q))
            },
        )
        .await?;
        let config = surface
            .get_default_config(&adapter, width, height)
            .ok_or(Unavailable::NoDevice)?;
        surface.configure(&device, &config);
        let crab_attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4, 7 => Float32x4];
        let beam_attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4];
        let pipeline = pipeline_for(
            &device,
            config.format,
            "crab",
            &shaders::crab(),
            crab::STRIDE,
            &crab_attrs,
        );
        let beam_pipeline = pipeline_for(
            &device,
            config.format,
            "beam",
            shaders::BEAM,
            beam::STRIDE,
            &beam_attrs,
        );
        let shelf_pipeline = pipeline_for(
            &device,
            config.format,
            "shelf",
            shaders::SHELF,
            shelf::STRIDE,
            &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4],
        );
        let prop_pipeline = pipeline_for(
            &device,
            config.format,
            "prop",
            &shaders::prop(),
            prop::STRIDE,
            &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4],
        );
        let buffer = |label, count: usize, stride: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: (count * stride) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let props = buffer("props", MAX_AGENTS, prop::STRIDE);
        let (instances, beams, shelf) = (
            buffer("crab instances", MAX_AGENTS, crab::STRIDE),
            buffer("beams", beam::MAX_SEGMENTS, beam::STRIDE),
            buffer("shelf", 1, shelf::STRIDE),
        );
        Ok(Self {
            surface,
            device,
            queue,
            pipeline,
            instances,
            beam_pipeline,
            beams,
            shelf_pipeline,
            shelf,
            prop_pipeline,
            props,
        })
    }
}

/// One instanced-quad pipeline: a strip of four vertices per instance, alpha blended.
fn pipeline_for(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    label: &'static str,
    source: &str,
    stride: usize,
    attrs: &[wgpu::VertexAttribute],
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: stride as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: attrs,
            })],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

impl Renderer for WgpuRenderer {
    fn frame(&mut self, view: &FrameView) {
        let bytes = crab::to_bytes(&view.instances);
        let beam_count = view.beams.len().min(beam::MAX_SEGMENTS);
        let beam_bytes = beam::to_bytes(&view.beams[..beam_count]);
        let prop_bytes = prop::to_bytes(&view.props);
        // Writes are skipped when empty; each buffer holds as many entries as the view can have,
        // so a write never overruns.
        if !bytes.is_empty() {
            self.queue.write_buffer(&self.instances, 0, &bytes);
        }
        if !beam_bytes.is_empty() {
            self.queue.write_buffer(&self.beams, 0, &beam_bytes);
        }
        if !prop_bytes.is_empty() {
            self.queue.write_buffer(&self.props, 0, &prop_bytes);
        }
        self.queue
            .write_buffer(&self.shelf, 0, &view.shelf.to_bytes());
        let texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            // Skip a frame the browser cannot give; the next state change draws again.
            _ => return,
        };
        let target = texture
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("crabs"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(CLEAR),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.shelf_pipeline);
            pass.set_vertex_buffer(0, self.shelf.slice(..));
            pass.draw(0..4, 0..1);
            // A zero-length vertex slice is a wgpu panic, and a panic leaves the wasm module
            // unusable, so an empty list is never bound. Beams go before the crabs, under them.
            if beam_count > 0 {
                pass.set_pipeline(&self.beam_pipeline);
                pass.set_vertex_buffer(0, self.beams.slice(..beam_bytes.len() as u64));
                pass.draw(0..4, 0..beam_count as u32);
            }
            if !view.instances.is_empty() {
                pass.set_pipeline(&self.pipeline);
                pass.set_vertex_buffer(0, self.instances.slice(..bytes.len() as u64));
                pass.draw(0..4, 0..view.instances.len() as u32);
            }
            if !view.props.is_empty() {
                pass.set_pipeline(&self.prop_pipeline);
                pass.set_vertex_buffer(0, self.props.slice(..prop_bytes.len() as u64));
                pass.draw(0..4, 0..view.props.len() as u32);
            }
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(texture);
    }
}

/// True when the viewer asked the system for less motion. Read at each update, so a change in
/// the setting applies without a reload.
pub fn reduced_motion() -> bool {
    web_sys::window()
        .and_then(|w| {
            w.match_media("(prefers-reduced-motion: reduce)")
                .ok()
                .flatten()
        })
        .is_some_and(|m| m.matches())
}

fn now_ms() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now())
}

/// Hands the stage the latest crabs with the current time and motion preference, then makes
/// sure a frame loop runs if anything is animating.
pub fn update(stage: &Rc<RefCell<Stage<WgpuRenderer>>>, specs: Vec<super::CrabSpec>) {
    {
        let mut s = stage.borrow_mut();
        s.set_reduced(reduced_motion());
        s.set_specs_at(specs, now_ms());
    }
    kick(stage);
}

/// Starts the frame loop unless one is running. It stops itself once nothing animates, so an
/// idle page, and any page under reduced motion, schedules no frames.
pub fn kick(stage: &Rc<RefCell<Stage<WgpuRenderer>>>) {
    {
        let mut s = stage.borrow_mut();
        s.set_reduced(reduced_motion());
        if s.looping || !s.animating() {
            return;
        }
        s.looping = true;
    }
    let slot: FrameCallback = Rc::new(RefCell::new(None));
    let (looped, again) = (stage.clone(), slot.clone());
    let mut drawn = None;
    *slot.borrow_mut() = Some(Closure::new(move |t: f64| {
        if !frame_due(drawn, t) {
            next_frame(&looped, &again);
            return;
        }
        drawn = Some(t);
        let more = {
            let mut s = looped.borrow_mut();
            s.set_reduced(reduced_motion());
            let more = s.tick(t);
            s.looping = more;
            more
        };
        if more {
            next_frame(&looped, &again);
        } else {
            // Drop the closure, which also drops its own handle on `again`.
            again.borrow_mut().take();
        }
    }));
    next_frame(stage, &slot);
}

/// Asks for the next frame. If the browser refuses, the loop is over: the callback, which holds
/// a handle on its own slot, is dropped so it does not leak.
fn next_frame(stage: &RefCell<Stage<WgpuRenderer>>, slot: &FrameCallback) {
    let accepted = request_frame(slot.borrow().as_ref());
    if !stage.borrow_mut().frame_requested(accepted) {
        slot.borrow_mut().take();
    }
}

/// True when the browser took the request.
fn request_frame(cb: Option<&Closure<dyn FnMut(f64)>>) -> bool {
    let (Some(w), Some(cb)) = (web_sys::window(), cb) else {
        return false;
    };
    w.request_animation_frame(cb.as_ref().unchecked_ref())
        .is_ok()
}
