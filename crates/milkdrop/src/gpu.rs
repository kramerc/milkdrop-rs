//! wgpu resources: the two canvas textures (`m_lpVS[0..1]`), blur textures, samplers,
//! built-in and disk textures, preset shader programs and simple-geometry pipelines.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use shader_xlat::{MAX_TEXSIZES, ShaderKind, UNIFORM_MATS, UNIFORM_VEC4S, UNIFORMS_SIZE};

use crate::geom::{Blend, Prim, SimpleVertex};
use crate::mesh::MeshVertex;

pub const CANVAS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

pub struct Tex {
    #[allow(dead_code)]
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub w: u32,
    pub h: u32,
}

fn create_target(device: &wgpu::Device, w: u32, h: u32, label: &str) -> Tex {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: CANVAS_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&Default::default());
    Tex {
        texture,
        view,
        w,
        h,
    }
}

fn upload_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    w: u32,
    h: u32,
    d: u32,
    rgba: &[u8],
    label: &str,
) -> Tex {
    let dim3 = d > 1;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: d,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: if dim3 {
            wgpu::TextureDimension::D3
        } else {
            wgpu::TextureDimension::D2
        },
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w * 4),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: d,
        },
    );
    let view = texture.create_view(&Default::default());
    Tex {
        texture,
        view,
        w,
        h,
    }
}

/// Small xorshift RNG used for noise and randomisation (the original used `rand()`).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed | 1)
    }
    pub fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        (x >> 32) as u32
    }
    /// `FRAND`: [0, 1).
    pub fn frand(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 / (1u32 << 24) as f32
    }
}

fn cubic(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let t2 = t * t;
    let a0 = y3 - y2 - y0 + y1;
    let a1 = y0 - y1 - a0;
    let a2 = y2 - y0;
    a0 * t * t2 + a1 * t2 + a2 * t + y1
}

fn cubic_px(p: [[u8; 4]; 4], t: f32) -> [u8; 4] {
    std::array::from_fn(|c| {
        let f = cubic(
            p[0][c] as f32 / 255.0,
            p[1][c] as f32 / 255.0,
            p[2][c] as f32 / 255.0,
            p[3][c] as f32 / 255.0,
            t,
        );
        (f.clamp(0.0, 1.0) * 255.0) as u8
    })
}

/// `AddNoiseTex`/`AddNoiseVol`: random texels with optional cubic smoothing along each axis.
fn noise_data(rng: &mut Rng, size: usize, depth: usize, zoom: usize) -> Vec<u8> {
    let range = if zoom > 1 { 216 } else { 256 };
    let mut px = vec![[0u8; 4]; size * size * depth];
    for p in px.iter_mut() {
        // Each channel is `rand % RANGE + RANGE/2` (up to 383), shifted into an A8R8G8B8 DWORD
        // and OR'd: values >= 256 wrap within their byte and carry a bit into the next channel's
        // LSB (A's carry falls off). Don't clamp; that skews noise_lq to [128, 255] and its
        // `tex*2-1` to mostly positive, washing feedback presets out to white.
        let mut ch = || (rng.next_u32() % range) + range / 2;
        let (a, r, g, b) = (ch(), ch(), ch(), ch());
        let dw = (a << 24) | (r << 16) | (g << 8) | b;
        let [b, g, r, a] = dw.to_le_bytes();
        *p = [r, g, b, a];
    }
    if zoom > 1 {
        let idx = |x: usize, y: usize, z: usize| (z * size + y) * size + x;
        let axes: &[usize] = if depth > 1 { &[0, 1, 2] } else { &[0, 1] };
        for &axis in axes {
            for z in 0..depth {
                for y in 0..size {
                    for x in 0..size {
                        let p = [x, y, z];
                        let coord = p[axis];
                        // Pass k fills lines whose later coordinates lie on the coarse lattice
                        // (x pass: lattice rows/slices; y pass: lattice slices; z pass: all).
                        let later_on_lattice = (axis + 1..axes.len()).all(|a| p[a] % zoom == 0);
                        if coord % zoom == 0 || !later_on_lattice {
                            continue;
                        }
                        let base = (coord / zoom) * zoom + size;
                        let at = |k: isize| {
                            let c = ((base as isize + k * zoom as isize) as usize) % size;
                            let mut p = [x, y, z];
                            p[axis] = c;
                            px[idx(p[0], p[1], p[2])]
                        };
                        let t = (coord % zoom) as f32 / zoom as f32;
                        let v = cubic_px([at(-1), at(0), at(1), at(2)], t);
                        px[idx(x, y, z)] = v;
                    }
                }
            }
        }
    }
    px.into_iter().flatten().collect()
}

/// Where a shader's texture binding gets its texture.
#[derive(Clone)]
pub enum TexSource {
    Main,
    Blur(usize),
    Named(Arc<Tex>),
}

pub struct Program {
    pub pipe_opaque: wgpu::RenderPipeline,
    pub pipe_blend: wgpu::RenderPipeline,
    pub bgl1: wgpu::BindGroupLayout,
    pub textures: Vec<TexSource>,
    pub texsizes: Vec<TexSource>,
    pub max_blur: u8,
}

/// Uniform/texsize buffers for one program draw.
pub struct Slot {
    pub ubuf: wgpu::Buffer,
    pub tsbuf: wgpu::Buffer,
    pub bg0: wgpu::BindGroup,
}

pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub out_format: wgpu::TextureFormat,
    pub canvas: [Tex; 2],
    pub blur: Vec<Tex>,
    samplers: [wgpu::Sampler; 4],
    bgl0: wgpu::BindGroupLayout,
    pub slots: Vec<Slot>,
    simple_bgl: wgpu::BindGroupLayout,
    simple_layout: wgpu::PipelineLayout,
    simple_module: wgpu::ShaderModule,
    simple_pipes: HashMap<(Prim, Blend, bool), wgpu::RenderPipeline>,
    blur_bgl: wgpu::BindGroupLayout,
    blur_pipes: [wgpu::RenderPipeline; 2],
    pub blur_ubufs: Vec<wgpu::Buffer>,
    builtin: HashMap<String, Arc<Tex>>,
    disk_cache: HashMap<PathBuf, Arc<Tex>>,
    black: [Arc<Tex>; 2],
    pub rng: Rng,
}

// Shapes, waves, borders and motion vectors go through D3D9's fixed-function pipeline in
// the original, whose projection is `D3DXMatrixOrthoLH(2, -2, 0, 1)` (PrepareFor2DDrawing,
// support.cpp): it negates y, so y = -1 is the top of the canvas. Texture coordinates are
// not affected.
const SIMPLE_WGSL: &str = r#"
struct VIn { @location(0) pos: vec2<f32>, @location(1) color: vec4<f32>, @location(2) uv: vec2<f32> }
struct VOut { @builtin(position) p: vec4<f32>, @location(0) color: vec4<f32>, @location(1) uv: vec2<f32> }
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var s: sampler;
@vertex fn vs(v: VIn) -> VOut {
    var o: VOut;
    o.p = vec4<f32>(v.pos.x, -v.pos.y, 0.0, 1.0);
    o.color = v.color;
    o.uv = v.uv;
    return o;
}
@fragment fn fs_color(i: VOut) -> @location(0) vec4<f32> { return i.color; }
@fragment fn fs_tex(i: VOut) -> @location(0) vec4<f32> {
    let c = textureSampleLevel(t, s, i.uv, 0.0);
    return vec4<f32>(c.rgb * i.color.rgb, i.color.a);
}
"#;

const BLUR_WGSL: &str = r#"
struct U { src: vec4<f32>, a: vec4<f32>, b: vec4<f32>, c: vec4<f32> }
@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var t: texture_2d<f32>;
@group(0) @binding(2) var s: sampler;
struct VOut { @builtin(position) p: vec4<f32>, @location(0) uv: vec2<f32> }
@vertex fn vs(@builtin(vertex_index) i: u32) -> VOut {
    let x = f32((i << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(i & 2u) * 2.0 - 1.0;
    var o: VOut;
    o.p = vec4<f32>(x, y, 0.0, 1.0);
    o.uv = vec2<f32>(x * 0.5 + 0.5, 0.5 - y * 0.5);
    return o;
}
fn tap(uv: vec2<f32>) -> vec3<f32> { return textureSampleLevel(t, s, uv, 0.0).rgb; }
// horizontal pass: a = w1..w4, b = d1..d4, c = (scale, bias, w_div, 0)
@fragment fn fs_h(i: VOut) -> @location(0) vec4<f32> {
    let dx = u.src.z;
    var b = (tap(i.uv + vec2<f32>(u.b.x * dx, 0.0)) + tap(i.uv - vec2<f32>(u.b.x * dx, 0.0))) * u.a.x
          + (tap(i.uv + vec2<f32>(u.b.y * dx, 0.0)) + tap(i.uv - vec2<f32>(u.b.y * dx, 0.0))) * u.a.y
          + (tap(i.uv + vec2<f32>(u.b.z * dx, 0.0)) + tap(i.uv - vec2<f32>(u.b.z * dx, 0.0))) * u.a.z
          + (tap(i.uv + vec2<f32>(u.b.w * dx, 0.0)) + tap(i.uv - vec2<f32>(u.b.w * dx, 0.0))) * u.a.w;
    b = b * u.c.z;
    b = b * u.c.x + u.c.y;
    return vec4<f32>(b, 1.0);
}
// vertical pass: a = (w1, w2, d1, d2), b = (w_div, edge c1, c2, c3)
@fragment fn fs_v(i: VOut) -> @location(0) vec4<f32> {
    let dy = u.src.w;
    var b = (tap(i.uv + vec2<f32>(0.0, u.a.z * dy)) + tap(i.uv - vec2<f32>(0.0, u.a.z * dy))) * u.a.x
          + (tap(i.uv + vec2<f32>(0.0, u.a.w * dy)) + tap(i.uv - vec2<f32>(0.0, u.a.w * dy))) * u.a.y;
    b = b * u.b.x;
    var e = min(min(i.uv.x, i.uv.y), 1.0 - max(i.uv.x, i.uv.y));
    e = sqrt(max(e, 0.0));
    e = u.b.y + u.b.z * saturate(e * u.b.w);
    return vec4<f32>(b * e, 1.0);
}
"#;

fn uniform_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::VERTEX,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        count: None,
    }
}

fn texture_entry(binding: u32, dim: u8) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: if dim == 3 {
                wgpu::TextureViewDimension::D3
            } else {
                wgpu::TextureViewDimension::D2
            },
            multisampled: false,
        },
        count: None,
    }
}

const ALPHA_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
};

const ADD_BLEND: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    },
};

/// Blur texture sizes for a canvas (`m_nBlurTexW/H`).
fn blur_sizes(w: u32, h: u32) -> Vec<(u32, u32)> {
    let (mut w, mut h) = (w as i32, h as i32);
    (0..6)
        .map(|i| {
            if i & 1 == 0 || i < 2 {
                w = (w / 2).max(16);
                h = (h / 2).max(16);
            }
            ((((w + 3) / 16) * 16) as u32, (((h + 3) / 4) * 4) as u32)
        })
        .collect()
}

impl Gpu {
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        out_format: wgpu::TextureFormat,
        w: u32,
        h: u32,
        seed: u64,
    ) -> Self {
        let mk_sampler = |filter: wgpu::FilterMode, wrap: wgpu::AddressMode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: None,
                address_mode_u: wrap,
                address_mode_v: wrap,
                address_mode_w: wrap,
                mag_filter: filter,
                min_filter: filter,
                mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                lod_min_clamp: 0.0,
                lod_max_clamp: 32.0,
                compare: None,
                anisotropy_clamp: 1,
                border_color: None,
            })
        };
        use wgpu::{AddressMode as A, FilterMode as F};
        let samplers = [
            mk_sampler(F::Linear, A::Repeat),
            mk_sampler(F::Linear, A::ClampToEdge),
            mk_sampler(F::Nearest, A::Repeat),
            mk_sampler(F::Nearest, A::ClampToEdge),
        ];
        let bgl0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("preset group0"),
            entries: &[
                uniform_entry(0),
                uniform_entry(1),
                sampler_entry(2),
                sampler_entry(3),
                sampler_entry(4),
                sampler_entry(5),
            ],
        });
        let slots = (0..4)
            .map(|_| {
                let ubuf = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("preset uniforms"),
                    size: UNIFORMS_SIZE as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let tsbuf = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("texsizes"),
                    size: (MAX_TEXSIZES * 16) as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                let bg0 = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &bgl0,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: ubuf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: tsbuf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::Sampler(&samplers[0]),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::Sampler(&samplers[1]),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: wgpu::BindingResource::Sampler(&samplers[2]),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: wgpu::BindingResource::Sampler(&samplers[3]),
                        },
                    ],
                });
                Slot { ubuf, tsbuf, bg0 }
            })
            .collect();

        let simple_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("simple"),
            entries: &[texture_entry(0, 2), sampler_entry(1)],
        });
        let simple_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("simple"),
            bind_group_layouts: &[Some(&simple_bgl)],
            immediate_size: 0,
        });
        let simple_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("simple"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(SIMPLE_WGSL)),
        });

        let blur_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blur"),
            entries: &[uniform_entry(0), texture_entry(1, 2), sampler_entry(2)],
        });
        let blur_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("blur"),
            bind_group_layouts: &[Some(&blur_bgl)],
            immediate_size: 0,
        });
        let blur_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("blur"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(BLUR_WGSL)),
        });
        let blur_pipe = |fs: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("blur"),
                layout: Some(&blur_layout),
                vertex: wgpu::VertexState {
                    module: &blur_module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &blur_module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: CANVAS_FORMAT,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let blur_pipes = [blur_pipe("fs_h"), blur_pipe("fs_v")];
        let blur_ubufs = (0..6)
            .map(|_| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("blur uniforms"),
                    size: 64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .collect();

        let mut rng = Rng::new(seed);
        let mut builtin = HashMap::new();
        for (name, size, zoom) in [
            ("noise_lq", 256, 1),
            ("noise_lq_lite", 32, 1),
            ("noise_mq", 256, 4),
            ("noise_hq", 256, 8),
        ] {
            let data = noise_data(&mut rng, size, 1, zoom);
            builtin.insert(
                name.to_owned(),
                Arc::new(upload_texture(
                    &device,
                    &queue,
                    size as u32,
                    size as u32,
                    1,
                    &data,
                    name,
                )),
            );
        }
        for (name, size, zoom) in [("noisevol_lq", 32, 1), ("noisevol_hq", 32, 4)] {
            let data = noise_data(&mut rng, size, size, zoom);
            let s = size as u32;
            builtin.insert(
                name.to_owned(),
                Arc::new(upload_texture(&device, &queue, s, s, s, &data, name)),
            );
        }
        let black = [
            Arc::new(upload_texture(
                &device,
                &queue,
                1,
                1,
                1,
                &[0, 0, 0, 255],
                "black2d",
            )),
            Arc::new(upload_texture(
                &device,
                &queue,
                1,
                1,
                2,
                &[0, 0, 0, 255, 0, 0, 0, 255],
                "black3d",
            )),
        ];

        let canvas = [
            create_target(&device, w, h, "vs0"),
            create_target(&device, w, h, "vs1"),
        ];
        let blur = blur_sizes(w, h)
            .into_iter()
            .map(|(bw, bh)| create_target(&device, bw, bh, "blur"))
            .collect();
        Gpu {
            device,
            queue,
            out_format,
            canvas,
            blur,
            samplers,
            bgl0,
            slots,
            simple_bgl,
            simple_layout,
            simple_module,
            simple_pipes: HashMap::new(),
            blur_bgl,
            blur_pipes,
            blur_ubufs,
            builtin,
            disk_cache: HashMap::new(),
            black,
            rng,
        }
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        self.canvas = [
            create_target(&self.device, w, h, "vs0"),
            create_target(&self.device, w, h, "vs1"),
        ];
        self.blur = blur_sizes(w, h)
            .into_iter()
            .map(|(bw, bh)| create_target(&self.device, bw, bh, "blur"))
            .collect();
    }

    fn load_disk(&mut self, path: &Path) -> Option<Arc<Tex>> {
        if let Some(t) = self.disk_cache.get(path) {
            return Some(t.clone());
        }
        let img = match image::open(path) {
            Ok(i) => i.to_rgba8(),
            Err(e) => {
                log::warn!("could not load texture {}: {e}", path.display());
                return None;
            }
        };
        let (w, h) = img.dimensions();
        let t = Arc::new(upload_texture(
            &self.device,
            &self.queue,
            w,
            h,
            1,
            &img,
            &path.to_string_lossy(),
        ));
        self.disk_cache.insert(path.to_owned(), t.clone());
        Some(t)
    }

    /// Resolve a texture root name (`main`, `blur2`, `noise_hq`, `rand03_smalltiled`, a file
    /// stem) as `CacheParams` does.
    pub fn resolve_texture(&mut self, name: &str, dim: u8, dirs: &[PathBuf]) -> TexSource {
        let name = name.to_ascii_lowercase();
        if name == "main" {
            return TexSource::Main;
        }
        if let Some(n) = name
            .strip_prefix("blur")
            .and_then(|d| d.parse::<usize>().ok())
            && (1..=3).contains(&n)
        {
            return TexSource::Blur(n);
        }
        if let Some(t) = self.builtin.get(&name) {
            return TexSource::Named(t.clone());
        }
        const EXTS: [&str; 6] = ["jpg", "dds", "png", "tga", "bmp", "dib"];
        let files: Vec<PathBuf> = dirs
            .iter()
            .filter_map(|d| std::fs::read_dir(d).ok())
            .flat_map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())))
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| EXTS.contains(&e.to_ascii_lowercase().as_str()))
            })
            .collect();
        let stem = |p: &Path| {
            p.file_stem()
                .map(|s| s.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default()
        };
        let b = name.as_bytes();
        let is_rand = name.starts_with("rand")
            && b.len() >= 6
            && b[4].is_ascii_digit()
            && b[5].is_ascii_digit();
        let chosen = if is_rand {
            let prefix = name
                .get(7..)
                .filter(|_| b.get(6) == Some(&b'_'))
                .unwrap_or("");
            let cands: Vec<&PathBuf> = files
                .iter()
                .filter(|p| stem(p).starts_with(prefix))
                .collect();
            if cands.is_empty() {
                None
            } else {
                Some(cands[self.rng.next_u32() as usize % cands.len()].clone())
            }
        } else {
            EXTS.iter().find_map(|ext| {
                files
                    .iter()
                    .find(|p| {
                        stem(p) == name
                            && p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
                    })
                    .cloned()
            })
        };
        if dim == 2
            && let Some(path) = chosen
            && let Some(t) = self.load_disk(&path)
        {
            return TexSource::Named(t);
        }
        if !is_rand {
            log::warn!("texture not found: {name}");
        }
        TexSource::Named(self.black[usize::from(dim == 3)].clone())
    }

    /// Validate and build a translated preset shader. Errors become `Err` so the caller can
    /// fall back to a default shader.
    pub fn build_program(
        &mut self,
        kind: ShaderKind,
        text: &str,
        dirs: &[PathBuf],
    ) -> Result<Program, String> {
        let t = shader_xlat::translate(kind, text).map_err(|e| e.to_string())?;
        let module =
            naga::front::wgsl::parse_str(&t.wgsl).map_err(|e| e.emit_to_string(&t.wgsl))?;
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .map_err(|e| format!("{:?}", e.into_inner()))?;
        let module = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("preset shader"),
                source: wgpu::ShaderSource::Wgsl(Cow::Owned(t.wgsl)),
            });
        let entries: Vec<_> = t
            .textures
            .iter()
            .map(|b| texture_entry(b.binding, b.dim))
            .collect();
        let bgl1 = self
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("preset textures"),
                entries: &entries,
            });
        let layout = self
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("preset"),
                bind_group_layouts: &[Some(&self.bgl0), Some(&bgl1)],
                immediate_size: 0,
            });
        let format = match kind {
            ShaderKind::Warp => CANVAS_FORMAT,
            ShaderKind::Comp => self.out_format,
        };
        let attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x4, 2 => Float32x4, 3 => Float32x2];
        let mk = |blend: Option<wgpu::BlendState>| {
            self.device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("preset"),
                    layout: Some(&layout),
                    vertex: wgpu::VertexState {
                        module: &module,
                        entry_point: Some("vs_main"),
                        compilation_options: Default::default(),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: std::mem::size_of::<MeshVertex>() as u64,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &attrs,
                        })],
                    },
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &module,
                        entry_point: Some("fs_main"),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            blend,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
        };
        let pipe_opaque = mk(None);
        let pipe_blend = mk(Some(ALPHA_BLEND));
        let textures = t
            .textures
            .iter()
            .map(|b| self.resolve_texture(&b.name, b.dim, dirs))
            .collect();
        let texsizes = t
            .texsizes
            .iter()
            .map(|n| self.resolve_texture(n, 2, dirs))
            .collect();
        Ok(Program {
            pipe_opaque,
            pipe_blend,
            bgl1,
            textures,
            texsizes,
            max_blur: t.max_blur,
        })
    }

    fn source_view<'a>(
        &'a self,
        s: &'a TexSource,
        main: usize,
    ) -> (&'a wgpu::TextureView, u32, u32) {
        match s {
            TexSource::Main => (
                &self.canvas[main].view,
                self.canvas[main].w,
                self.canvas[main].h,
            ),
            TexSource::Blur(n) => {
                let t = &self.blur[n * 2 - 1];
                (&t.view, t.w, t.h)
            }
            TexSource::Named(t) => (&t.view, t.w, t.h),
        }
    }

    /// Bind group 1 for a program, with `main` = canvas index.
    pub fn program_bind_group(&self, p: &Program, main: usize) -> wgpu::BindGroup {
        let entries: Vec<_> = p
            .textures
            .iter()
            .enumerate()
            .map(|(i, s)| wgpu::BindGroupEntry {
                binding: i as u32,
                resource: wgpu::BindingResource::TextureView(self.source_view(s, main).0),
            })
            .collect();
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &p.bgl1,
            entries: &entries,
        })
    }

    pub fn write_texsizes(&self, slot: usize, p: &Program, main: usize) {
        let mut data = [0f32; MAX_TEXSIZES * 4];
        for (i, s) in p.texsizes.iter().enumerate().take(MAX_TEXSIZES) {
            let (_, w, h) = self.source_view(s, main);
            data[i * 4..i * 4 + 4].copy_from_slice(&[
                w as f32,
                h as f32,
                1.0 / w as f32,
                1.0 / h as f32,
            ]);
        }
        self.queue
            .write_buffer(&self.slots[slot].tsbuf, 0, bytemuck::cast_slice(&data));
    }

    pub fn simple_pipeline(
        &mut self,
        prim: Prim,
        blend: Blend,
        textured: bool,
    ) -> &wgpu::RenderPipeline {
        let key = (prim, blend, textured);
        if !self.simple_pipes.contains_key(&key) {
            let attrs = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4, 2 => Float32x2];
            let topology = match prim {
                Prim::Triangles => wgpu::PrimitiveTopology::TriangleList,
                Prim::Lines => wgpu::PrimitiveTopology::LineList,
                Prim::Points => wgpu::PrimitiveTopology::PointList,
            };
            let p = self
                .device
                .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("simple"),
                    layout: Some(&self.simple_layout),
                    vertex: wgpu::VertexState {
                        module: &self.simple_module,
                        entry_point: Some("vs"),
                        compilation_options: Default::default(),
                        buffers: &[Some(wgpu::VertexBufferLayout {
                            array_stride: std::mem::size_of::<SimpleVertex>() as u64,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &attrs,
                        })],
                    },
                    primitive: wgpu::PrimitiveState {
                        topology,
                        ..Default::default()
                    },
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &self.simple_module,
                        entry_point: Some(if textured { "fs_tex" } else { "fs_color" }),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: CANVAS_FORMAT,
                            blend: Some(match blend {
                                Blend::Alpha => ALPHA_BLEND,
                                Blend::Additive => ADD_BLEND,
                            }),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                });
            self.simple_pipes.insert(key, p);
        }
        &self.simple_pipes[&key]
    }

    /// A pipeline previously created with [`Gpu::simple_pipeline`].
    pub fn simple_pipes_get(
        &self,
        prim: Prim,
        blend: Blend,
        textured: bool,
    ) -> &wgpu::RenderPipeline {
        &self.simple_pipes[&(prim, blend, textured)]
    }

    /// Bind group for simple geometry; textured shapes sample canvas `tex`.
    pub fn simple_bind_group(&self, tex: usize) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.simple_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&self.canvas[tex].view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.samplers[0]),
                },
            ],
        })
    }

    pub fn blur_bind_group(&self, pass: usize, src: &wgpu::TextureView) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.blur_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.blur_ubufs[pass].as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(src),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.samplers[1]),
                },
            ],
        })
    }

    pub fn blur_pipeline(&self, vertical: bool) -> &wgpu::RenderPipeline {
        &self.blur_pipes[usize::from(vertical)]
    }
}

/// Values for the shader `Uniforms` buffer, by name.
pub struct UniformValues {
    pub vec4: HashMap<&'static str, [f32; 4]>,
    pub mats: HashMap<&'static str, [[f32; 4]; 4]>,
}

impl UniformValues {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out: Vec<f32> = Vec::with_capacity(UNIFORMS_SIZE / 4);
        for n in UNIFORM_VEC4S {
            out.extend(self.vec4.get(n).copied().unwrap_or([0.0; 4]));
        }
        for n in UNIFORM_MATS {
            // HLSL float4x3 row i -> WGSL mat4x3 column i (vec3 padded to 16 bytes)
            let m = self.mats.get(n).copied().unwrap_or([[0.0; 4]; 4]);
            for row in m {
                out.extend([row[0], row[1], row[2], 0.0]);
            }
        }
        debug_assert_eq!(out.len() * 4, UNIFORMS_SIZE);
        bytemuck::cast_slice(&out).to_vec()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsmoothed_noise_covers_full_byte_range() {
        // AddNoiseTex with RANGE 256 wraps each byte, so texels are ~uniform in [0, 255].
        let data = noise_data(&mut Rng::new(1), 256, 1, 1);
        let mean = data.iter().map(|&b| b as f64).sum::<f64>() / data.len() as f64;
        assert!((mean - 127.5).abs() < 2.0, "mean {mean}");
        assert!(data.iter().filter(|&&b| b < 128).count() > data.len() / 3);
    }
}
