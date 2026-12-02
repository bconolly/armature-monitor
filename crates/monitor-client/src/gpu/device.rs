//! The WebGPU adapter behind [`Renderer`](super::Renderer), through wgpu. Browser only.
//!
//! Nothing here logs or sends adapter information, and no error text is surfaced: a failure
//! becomes an [`Unavailable`] and the page shows its banner.

use super::{acquire, crab, FrameView, Renderer, Unavailable, MAX_AGENTS};
use web_sys::HtmlCanvasElement;

/// The page background the crabs are drawn over.
const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.059,
    g: 0.102,
    b: 0.141,
    a: 1.0,
};

pub struct WgpuRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    instances: wgpu::Buffer,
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
        let pipeline = pipeline(&device, config.format);
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("crab instances"),
            size: (MAX_AGENTS * crab::STRIDE) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self {
            surface,
            device,
            queue,
            pipeline,
            instances,
        })
    }
}

fn pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("crab"),
        source: wgpu::ShaderSource::Wgsl(include_str!("../../shaders/crab.wgsl").into()),
    });
    let attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4];
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("crab"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: crab::STRIDE as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &attrs,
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
        self.queue.write_buffer(&self.instances, 0, &bytes);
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
            // A zero-length vertex slice is a wgpu panic, and a panic leaves the wasm module
            // unusable, so an empty scene is only cleared.
            if !view.instances.is_empty() {
                pass.set_pipeline(&self.pipeline);
                pass.set_vertex_buffer(0, self.instances.slice(..bytes.len() as u64));
                pass.draw(0..4, 0..view.instances.len() as u32);
            }
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(texture);
    }
}
