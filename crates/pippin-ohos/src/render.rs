//! Pure `wgpu` YUV canvas renderer targeting OpenHarmony `OHNativeWindow`.
//!
//! Runs on a dedicated render thread woken only by `RenderCmd` messages, so
//! idle frames cost zero CPU/GPU wakeups.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;
use std::thread;

use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, Sender};
use parking_lot::Mutex;
use pippin_core::session::FrameStore;
use pippin_core::video::decoder::{Layout, Picture, PlaneRef};
use raw_window_handle::{
    OhosDisplayHandle, OhosNdkWindowHandle, RawDisplayHandle, RawWindowHandle,
};

const SHADER: &str = r#"
@group(0) @binding(0) var y_tex: texture_2d<f32>;
@group(0) @binding(1) var u_tex: texture_2d<f32>;
@group(0) @binding(2) var v_tex: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

override y_ch: u32 = 0u;
override u_ch: u32 = 0u;
override v_ch: u32 = 0u;

struct Out {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> Out {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var o: Out;
    o.pos = vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
    o.uv = vec2<f32>(p.x, 1.0 - p.y);
    return o;
}

// BT.709, full range.
fn rgb_at(i: Out) -> vec4<f32> {
    let y = textureSample(y_tex, samp, i.uv)[y_ch];
    let cb = textureSample(u_tex, samp, i.uv)[u_ch] - 0.5;
    let cr = textureSample(v_tex, samp, i.uv)[v_ch] - 0.5;
    let rgb = vec3<f32>(
        y + 1.5748 * cr,
        y - 0.187324 * cb - 0.468124 * cr,
        y + 1.8556 * cb,
    );
    return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

@fragment
fn fs(i: Out) -> @location(0) vec4<f32> {
    return rgb_at(i);
}

@fragment
fn fs_dim(i: Out) -> @location(0) vec4<f32> {
    let c = rgb_at(i);
    return vec4<f32>(c.rgb * 0.35, 1.0);
}
"#;

const LAYOUTS: [(Layout, [f64; 3]); 3] = [
    (Layout::Planar, [0.0, 0.0, 0.0]),
    (Layout::SemiPlanar, [0.0, 0.0, 1.0]),
    (Layout::Vuyx, [2.0, 1.0, 0.0]),
];

fn layout_index(layout: Layout) -> usize {
    LAYOUTS.iter().position(|(l, _)| *l == layout).unwrap()
}

#[derive(Clone, Copy, Debug)]
pub struct Viewport {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Default)]
pub struct RenderShared {
    pub surface_size: Mutex<(u32, u32)>,
    pub gpu_backend: Mutex<String>,
    pub viewport: Mutex<Option<(Viewport, (u32, u32))>>,
}

pub enum RenderCmd {
    SurfaceCreated { window: usize, width: u32, height: u32 },
    SurfaceResized { width: u32, height: u32 },
    SurfaceDestroyed,
    SetFrames(Option<Arc<FrameStore>>),
    Canvas { width: u32, height: u32 },
    Frame,
    Dimmed(bool),
    Clear,
    Sync(Sender<()>),
}

struct Planes {
    width: u32,
    height: u32,
    layout: Layout,
    sizes: Vec<(u32, u32)>,
    textures: Vec<wgpu::Texture>,
    bind_group: wgpu::BindGroup,
}

struct GpuRenderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    view_format: wgpu::TextureFormat,
    pipelines: Vec<(wgpu::RenderPipeline, wgpu::RenderPipeline)>,
    dimmed: bool,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    planes: Option<Planes>,
    canvas: Option<(u32, u32)>,
    backend_name: String,
    first_presented: bool,
}

impl GpuRenderer {
    fn new(window_ptr: *mut c_void, width: u32, height: u32) -> Result<Self> {
        let non_null = NonNull::new(window_ptr).context("null OHNativeWindow")?;
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::VULKAN | wgpu::Backends::GL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let raw_window = RawWindowHandle::OhosNdk(OhosNdkWindowHandle::new(non_null));
        let raw_display = RawDisplayHandle::Ohos(OhosDisplayHandle::new());
        let surface = unsafe {
            instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle: Some(raw_display),
                    raw_window_handle: raw_window,
                })
                .context("creating wgpu surface from OHNativeWindow")?
        };
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .or_else(|_| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::LowPower,
                compatible_surface: Some(&surface),
                ..Default::default()
            }))
        })
        .context("no compatible GPU adapter for OHNativeWindow")?;

        let info = adapter.get_info();
        let backend_name = format!("{:?}", info.backend);
        tracing::info!("GPU: {} ({:?})", info.name, info.backend);

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("pippin-ohos"),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .context("creating GPU device")?;
        device.on_uncaptured_error(Arc::new(|e| {
            tracing::error!("wgpu uncaptured error: {e}");
        }));

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| matches!(f, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm))
            .or_else(|| {
                caps.formats.iter().copied().find(|f| {
                    matches!(
                        f.remove_srgb_suffix(),
                        wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
                    )
                })
            })
            .unwrap_or(caps.formats[0]);
        let can_view_formats = adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::VIEW_FORMATS);
        let non_srgb = format.remove_srgb_suffix();
        let (view_format, view_formats) = if non_srgb != format && can_view_formats {
            (non_srgb, vec![non_srgb])
        } else {
            (format, vec![])
        };
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.max(1),
            height: height.max(1),
            present_mode,
            desired_maximum_frame_latency: 1,
            alpha_mode: caps.alpha_modes[0],
            color_space: wgpu::SurfaceColorSpace::Auto,
            view_formats,
        };
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("yuv"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let tex_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("planes"),
            entries: &[
                tex_entry(0),
                tex_entry(1),
                tex_entry(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("yuv"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let make_pipeline = |fs, ch: [f64; 3]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: &[("y_ch", ch[0]), ("u_ch", ch[1]), ("v_ch", ch[2])],
                        ..Default::default()
                    },
                    targets: &[Some(view_format.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipelines = LAYOUTS
            .iter()
            .map(|&(_, ch)| (make_pipeline("fs", ch), make_pipeline("fs_dim", ch)))
            .collect();
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("planes"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        tracing::info!(
            "Renderer ready: {}x{} format={format:?} view={view_format:?}",
            config.width,
            config.height
        );

        Ok(Self {
            surface,
            device,
            queue,
            config,
            view_format,
            pipelines,
            dimmed: false,
            layout,
            sampler,
            planes: None,
            canvas: None,
            backend_name,
            first_presented: false,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    fn set_canvas(&mut self, width: u32, height: u32) {
        self.canvas = Some((width, height));
        if self
            .planes
            .as_ref()
            .is_some_and(|p| p.width != width || p.height != height)
        {
            self.planes = None;
        }
    }

    fn image_size(&self) -> Option<(u32, u32)> {
        self.planes
            .as_ref()
            .map(|p| (p.width, p.height))
            .or(self.canvas)
    }

    fn viewport(&self) -> Option<Viewport> {
        let (iw, ih) = self.image_size()?;
        let (ww, wh) = (self.config.width as f32, self.config.height as f32);
        let s = (ww / iw as f32).min(wh / ih as f32);
        let (w, h) = (iw as f32 * s, ih as f32 * s);
        Some(Viewport {
            x: ((ww - w) / 2.0).floor(),
            y: ((wh - h) / 2.0).floor(),
            w,
            h,
        })
    }

    fn make_planes(
        &self,
        width: u32,
        height: u32,
        layout: Layout,
        sizes: Vec<(u32, u32)>,
    ) -> Planes {
        let textures: Vec<_> = sizes
            .iter()
            .enumerate()
            .map(|(i, &(w, h))| {
                let (format, fill): (_, &[u8]) = match (layout, i) {
                    (Layout::Vuyx, _) => (wgpu::TextureFormat::Rgba8Unorm, &[0x80, 0x80, 0x00, 0xff]),
                    (_, 0) => (wgpu::TextureFormat::R8Unorm, &[0x00]),
                    (Layout::SemiPlanar, _) => (wgpu::TextureFormat::Rg8Unorm, &[0x80, 0x80]),
                    _ => (wgpu::TextureFormat::R8Unorm, &[0x80]),
                };
                let t = self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("plane"),
                    size: wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                });
                self.queue.write_texture(
                    t.as_image_copy(),
                    &fill.repeat((w * h) as usize),
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(w * fill.len() as u32),
                        rows_per_image: None,
                    },
                    wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                );
                t
            })
            .collect();
        let views: Vec<_> = textures
            .iter()
            .map(|t| t.create_view(&Default::default()))
            .collect();
        let view = |b: usize| wgpu::BindingResource::TextureView(&views[b.min(views.len() - 1)]);
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("planes"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: view(0) },
                wgpu::BindGroupEntry { binding: 1, resource: view(1) },
                wgpu::BindGroupEntry { binding: 2, resource: view(2) },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        Planes {
            width,
            height,
            layout,
            sizes,
            textures,
            bind_group,
        }
    }

    fn upload(&mut self, tile: usize, pic: &Picture) {
        if pic.width == 0 || pic.height == 0 {
            return;
        }
        let tile = tile as u32;
        let height = match self.canvas {
            Some((_, h)) => h,
            None => pic.height * (tile + 1),
        };
        let n = pic.layout.planes();
        let tex_h =
            |p: PlaneRef| (height as u64 * p.height as u64).div_ceil(pic.height as u64) as u32;
        let fits = self.planes.as_ref().is_some_and(|p| {
            p.width == pic.width
                && p.height == height
                && p.layout == pic.layout
                && (0..n).all(|i| p.sizes[i] == (pic.plane(i).width, tex_h(pic.plane(i))))
        });
        if !fits {
            let sizes: Vec<_> = (0..n)
                .map(|i| (pic.plane(i).width, tex_h(pic.plane(i))))
                .collect();
            self.planes = Some(self.make_planes(pic.width, height, pic.layout, sizes));
        }
        let planes = self.planes.as_ref().unwrap();
        for (i, t) in planes.textures.iter().enumerate() {
            let plane = pic.plane(i);
            let (w, h, tex_h) = (plane.width, plane.height, planes.sizes[i].1);
            let y0 = tile * h;
            if y0 >= tex_h {
                continue;
            }
            let rows = h.min(tex_h - y0);
            let row_bytes = w * pic.layout.texel_bytes(i);
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: t,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: y0, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &plane.data[..((rows - 1) * plane.stride + row_bytes) as usize],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(plane.stride),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: w,
                    height: rows,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    fn render(&mut self) {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                match self.surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
                    _ => return,
                }
            }
            _ => return,
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.view_format),
            ..Default::default()
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("canvas"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            if let (Some(p), Some(vp)) = (&self.planes, self.viewport())
                && vp.w >= 1.0
                && vp.h >= 1.0
            {
                pass.set_viewport(vp.x, vp.y, vp.w, vp.h, 0.0, 1.0);
                let (normal, dim) = &self.pipelines[layout_index(p.layout)];
                pass.set_pipeline(if self.dimmed { dim } else { normal });
                pass.set_bind_group(0, &p.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.queue.submit([enc.finish()]);
        self.queue.present(frame);
        if !self.first_presented {
            self.first_presented = true;
            tracing::info!("First surface frame presented");
        }
    }
}

pub fn spawn_render_thread(shared: Arc<RenderShared>) -> Sender<RenderCmd> {
    let (tx, rx) = crossbeam_channel::unbounded();
    thread::Builder::new()
        .name("ohos-render".into())
        .spawn(move || render_loop(rx, shared))
        .expect("spawn render thread");
    tx
}

fn render_loop(rx: Receiver<RenderCmd>, shared: Arc<RenderShared>) {
    let mut gpu: Option<GpuRenderer> = None;
    let mut frames: Option<Arc<FrameStore>> = None;
    let mut pending_canvas: Option<(u32, u32)> = None;
    let mut pending_dimmed = false;

    while let Ok(first) = rx.recv() {
        let mut need_redraw = false;
        let mut sync_waiters: Vec<Sender<()>> = Vec::new();
        let mut handle = |cmd: RenderCmd| match cmd {
            RenderCmd::SurfaceCreated { window, width, height } => {
                *shared.surface_size.lock() = (width, height);
                gpu = None;
                match GpuRenderer::new(window as *mut c_void, width, height) {
                    Ok(mut r) => {
                        *shared.gpu_backend.lock() = r.backend_name.clone();
                        if let Some((cw, ch)) = pending_canvas {
                            r.set_canvas(cw, ch);
                        }
                        r.dimmed = pending_dimmed;
                        gpu = Some(r);
                        need_redraw = true;
                    }
                    Err(e) => {
                        tracing::error!("renderer init failed: {e:#}");
                        *shared.gpu_backend.lock() = format!("error: {e:#}");
                    }
                }
            }
            RenderCmd::SurfaceResized { width, height } => {
                *shared.surface_size.lock() = (width, height);
                if let Some(r) = &mut gpu {
                    r.resize(width, height);
                    need_redraw = true;
                }
            }
            RenderCmd::SurfaceDestroyed => {
                gpu = None;
                *shared.viewport.lock() = None;
            }
            RenderCmd::SetFrames(store) => {
                frames = store;
            }
            RenderCmd::Canvas { width, height } => {
                pending_canvas = Some((width, height));
                if let Some(r) = &mut gpu {
                    r.set_canvas(width, height);
                    need_redraw = true;
                }
            }
            RenderCmd::Frame => {
                need_redraw = true;
            }
            RenderCmd::Dimmed(d) => {
                pending_dimmed = d;
                if let Some(r) = &mut gpu {
                    r.dimmed = d;
                    need_redraw = true;
                }
            }
            RenderCmd::Clear => {
                pending_canvas = None;
                pending_dimmed = false;
                if let Some(r) = &mut gpu {
                    r.planes = None;
                    r.canvas = None;
                    r.dimmed = false;
                    need_redraw = true;
                }
            }
            RenderCmd::Sync(tx) => {
                sync_waiters.push(tx);
            }
        };

        handle(first);
        while let Ok(cmd) = rx.try_recv() {
            handle(cmd);
        }

        if let Some(r) = &mut gpu {
            if let Some(store) = &frames {
                for (tile, pic) in store.take() {
                    r.upload(tile, &pic);
                    need_redraw = true;
                }
            }
            if need_redraw {
                r.render();
                *shared.viewport.lock() = r.viewport().zip(r.image_size());
            }
        }
        for tx in sync_waiters {
            let _ = tx.send(());
        }
    }
}
