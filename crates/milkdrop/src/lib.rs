//! MilkDrop 2 visualizer engine on wgpu.
//!
//! [`Engine`] owns the per-frame pipeline of the original's `RenderFrame`: per-frame
//! equations, motion vectors, per-vertex mesh and warp pass, blur, shapes and waves, borders,
//! then the composite pass into the caller's target. Presets are switched with
//! [`Engine::load_preset`]. While a blend is running, both presets render as in the original.

// The original's approximate literals (6.28, 3.1416, ...) are kept for fidelity.
#![allow(clippy::approx_constant)]

mod geom;
mod gpu;
mod mesh;
mod runtime;

use std::collections::HashMap;
use std::path::PathBuf;

use audio_analysis::{Analyzer, NUM_SAMPLES};
use shader_xlat::ShaderKind;

use gpu::{Gpu, Program, UniformValues};
use mesh::{CompGrid, Mesh, MeshVertex};
use runtime::{FrameInfo, FrameVals, Motion, Runtime};

pub use preset::Preset;

/// Engine settings (the relevant subset of `milk2.ini`).
#[derive(Clone, Debug)]
pub struct Settings {
    pub mesh_x: usize,
    pub mesh_y: usize,
    /// Seconds between automatic preset changes (plus up to `preset_duration_rand`).
    pub preset_duration: f32,
    pub preset_duration_rand: f32,
    /// Blend time for automatic switches.
    pub blend_time: f32,
    pub hard_cuts: bool,
    pub hard_cut_loudness: f32,
    pub hard_cut_halflife: f32,
    /// Directories searched for disk textures (`textures\` and the like).
    pub texture_dirs: Vec<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mesh_x: 48,
            mesh_y: 36,
            preset_duration: 16.0,
            preset_duration_rand: 10.0,
            blend_time: 2.7,
            hard_cuts: false,
            hard_cut_loudness: 2.5,
            hard_cut_halflife: 60.0,
            texture_dirs: Vec::new(),
        }
    }
}

/// What the engine asks the host to do after a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    /// Time for the next preset, blending over the given seconds (0 = hard cut).
    NextPreset { blend: f32 },
}

struct Loaded {
    rt: Runtime,
    warp: Program,
    comp: Program,
    start_time: f64,
    vals: FrameVals,
    motion: Motion,
}

pub struct Engine {
    gpu: Gpu,
    settings: Settings,
    globals: eel::Globals,
    analyzer: Analyzer,
    width: u32,
    height: u32,
    aspect: (f32, f32),
    mesh: Mesh,
    comp: CompGrid,
    cur: Option<Loaded>,
    old: Option<Loaded>,
    blend_start: f64,
    blend_duration: f64,
    blend_progress: f32,
    time: f64,
    frame: u64,
    fps: f32,
    next_preset_time: f64,
    preset_start: f64,
    hard_cut_thresh: f32,
    rand_start: [f32; 4],
    warp_buf: wgpu::Buffer,
    comp_buf: wgpu::Buffer,
    comp_ibuf: wgpu::Buffer,
    simple_buf: wgpu::Buffer,
    warp_verts: Vec<MeshVertex>,
    fl: [f32; 576],
    fr: [f32; 576],
    pending_request: Option<Request>,
}

fn aspect_for(w: u32, h: u32) -> (f32, f32) {
    let ax = if h > w { w as f32 / h as f32 } else { 1.0 };
    let ay = if w > h { h as f32 / w as f32 } else { 1.0 };
    (ax, ay)
}

fn buffer(
    device: &wgpu::Device,
    size: u64,
    usage: wgpu::BufferUsages,
    label: &str,
) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: size.max(16),
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn cosine_interp(x: f32) -> f32 {
    0.5 - 0.5 * (x * std::f32::consts::PI).cos()
}

/// D3DX-style row-major rotation/translation product used for the `rot_*` matrices.
fn rot_matrix(ang: [f32; 3], xl: [f32; 3]) -> [[f32; 4]; 4] {
    type M = [[f32; 4]; 4];
    let mul = |a: &M, b: &M| -> M {
        std::array::from_fn(|i| std::array::from_fn(|j| (0..4).map(|k| a[i][k] * b[k][j]).sum()))
    };
    let (sx, cx) = ang[0].sin_cos();
    let (sy, cy) = ang[1].sin_cos();
    let (sz, cz) = ang[2].sin_cos();
    let mx: M = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, cx, sx, 0.0],
        [0.0, -sx, cx, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let my: M = [
        [cy, 0.0, -sy, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [sy, 0.0, cy, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let mz: M = [
        [cz, sz, 0.0, 0.0],
        [-sz, cz, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let mt: M = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [xl[0], xl[1], xl[2], 1.0],
    ];
    mul(&mul(&mul(&mx, &mt), &mz), &my)
}

/// `GetSafeBlurMinMax`.
fn safe_blur_min_max(v: &FrameVals) -> ([f32; 3], [f32; 3]) {
    let (mut lo, mut hi) = (v.blur_min, v.blur_max);
    const MIN_DIST: f32 = 0.1;
    for i in 0..3 {
        if i > 0 {
            hi[i] = hi[i - 1].min(hi[i]);
            lo[i] = lo[i - 1].max(lo[i]);
        }
        if hi[i] - lo[i] < MIN_DIST {
            let avg = (lo[i] + hi[i]) * 0.5;
            lo[i] = avg - MIN_DIST * 0.5;
            hi[i] = avg - MIN_DIST * 0.5;
        }
    }
    (lo, hi)
}

impl Engine {
    /// Create an engine rendering at `width`x`height` into targets of `out_format`.
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        out_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        settings: Settings,
    ) -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x1234_5678);
        let (width, height) = (width.max(16), height.max(16));
        let device_c = device.clone();
        device.on_uncaptured_error(std::sync::Arc::new(|e: wgpu::Error| {
            log::error!("wgpu: {e}")
        }));
        let mut gpu = Gpu::new(device, queue, out_format, width, height, seed);
        let aspect = aspect_for(width, height);
        let mesh = Mesh::new(settings.mesh_x, settings.mesh_y, aspect.0, aspect.1);
        let comp = CompGrid::new(aspect.0, aspect.1);
        let warp_n = settings.mesh_x * settings.mesh_y * 6;
        let vtx = wgpu::BufferUsages::VERTEX;
        let warp_buf = buffer(
            &device_c,
            (warp_n * std::mem::size_of::<MeshVertex>()) as u64,
            vtx,
            "warp mesh",
        );
        let comp_buf = buffer(
            &device_c,
            (comp.verts.len() * std::mem::size_of::<MeshVertex>()) as u64,
            vtx,
            "comp mesh",
        );
        let comp_ibuf = buffer(
            &device_c,
            (comp.indices.len() * 4) as u64,
            wgpu::BufferUsages::INDEX,
            "comp idx",
        );
        gpu.queue
            .write_buffer(&comp_ibuf, 0, bytemuck::cast_slice(&comp.indices));
        let simple_buf = buffer(&device_c, 1 << 20, vtx, "simple geometry");
        let rand_start = [
            (gpu.rng.next_u32() % 64841) as f32 * 0.01,
            (gpu.rng.next_u32() % 53751) as f32 * 0.01,
            (gpu.rng.next_u32() % 42661) as f32 * 0.01,
            (gpu.rng.next_u32() % 31571) as f32 * 0.01,
        ];
        let hard_cut_thresh = settings.hard_cut_loudness * 2.0;
        Engine {
            gpu,
            settings,
            globals: eel::Globals::default(),
            analyzer: Analyzer::new(),
            width,
            height,
            aspect,
            mesh,
            comp,
            cur: None,
            old: None,
            blend_start: 0.0,
            blend_duration: 0.0,
            blend_progress: 1.0,
            time: 0.0,
            frame: 0,
            fps: 60.0,
            next_preset_time: -1.0,
            preset_start: 0.0,
            hard_cut_thresh,
            rand_start,
            warp_buf,
            comp_buf,
            comp_ibuf,
            simple_buf,
            warp_verts: Vec::new(),
            fl: [0.0; 576],
            fr: [0.0; 576],
            pending_request: None,
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let (width, height) = (width.max(16), height.max(16));
        if (width, height) == (self.width, self.height) {
            return;
        }
        self.width = width;
        self.height = height;
        self.aspect = aspect_for(width, height);
        self.gpu.resize(width, height);
        let (a, c) = (self.mesh.blend_a.clone(), self.mesh.blend_c.clone());
        self.mesh = Mesh::new(
            self.settings.mesh_x,
            self.settings.mesh_y,
            self.aspect.0,
            self.aspect.1,
        );
        self.mesh.blend_a = a;
        self.mesh.blend_c = c;
        self.comp = CompGrid::new(self.aspect.0, self.aspect.1);
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Smoothed frames per second.
    pub fn fps(&self) -> f32 {
        self.fps
    }

    pub fn preset_name(&self) -> Option<&str> {
        self.cur.as_ref().map(|l| l.rt.preset.name.as_str())
    }

    fn frame_info(&self) -> FrameInfo {
        let s = &self.analyzer.sound;
        let progress = if self.next_preset_time > self.preset_start {
            (self.time - self.preset_start) / (self.next_preset_time - self.preset_start)
        } else {
            0.0
        };
        FrameInfo {
            time: self.time,
            fps: self.fps as f64,
            frame: self.frame as f64,
            progress,
            bass: s.imm_rel[0] as f64,
            mid: s.imm_rel[1] as f64,
            treb: s.imm_rel[2] as f64,
            bass_att: s.avg_rel[0] as f64,
            mid_att: s.avg_rel[1] as f64,
            treb_att: s.avg_rel[2] as f64,
            meshx: self.settings.mesh_x as f64,
            meshy: self.settings.mesh_y as f64,
            pixelsx: self.width as f64,
            pixelsy: self.height as f64,
            aspectx: 1.0 / self.aspect.0 as f64,
            aspecty: 1.0 / self.aspect.1 as f64,
        }
    }

    fn program_or_fallback(
        &mut self,
        kind: ShaderKind,
        text: &str,
        dirs: &[PathBuf],
        name: &str,
    ) -> Program {
        match self.gpu.build_program(kind, text, dirs) {
            Ok(p) => p,
            Err(e) => {
                log::warn!("preset \"{name}\": {kind:?} shader failed, using fallback: {e}");
                let fallback = match kind {
                    ShaderKind::Warp => shader_xlat::DEFAULT_WARP,
                    ShaderKind::Comp => shader_xlat::DEFAULT_COMP,
                };
                self.gpu
                    .build_program(kind, fallback, dirs)
                    .expect("fallback shader must build")
            }
        }
    }

    /// Load a preset, blending from the current one over `blend_seconds` (0 = cut).
    /// `preset_dir` is searched for textures in addition to [`Settings::texture_dirs`].
    pub fn load_preset(
        &mut self,
        preset: Preset,
        preset_dir: Option<&std::path::Path>,
        blend_seconds: f32,
    ) {
        let mut dirs = self.settings.texture_dirs.clone();
        if let Some(d) = preset_dir {
            dirs.push(d.to_owned());
            dirs.push(d.join("textures"));
        }
        let name = preset.name.clone();
        let warp_text = if preset.warp_ps_version > 0 {
            preset.warp_shader_or_generated(shader_xlat::DEFAULT_WARP)
        } else {
            shader_xlat::BUILTIN_WARP.to_owned()
        };
        let comp_text = if preset.comp_ps_version > 0 {
            preset.comp_shader_or_generated(shader_xlat::DEFAULT_COMP)
        } else {
            shader_xlat::BUILTIN_COMP.to_owned()
        };
        let warp = self.program_or_fallback(ShaderKind::Warp, &warp_text, &dirs, &name);
        let comp = self.program_or_fallback(ShaderKind::Comp, &comp_text, &dirs, &name);
        let fi = self.frame_info();
        let rng = &mut self.gpu.rng;
        let rt = Runtime::new(preset, &fi, &mut self.globals, &mut || rng.frand());
        let loaded = Loaded {
            rt,
            warp,
            comp,
            start_time: self.time,
            vals: FrameVals::default(),
            motion: Motion::default(),
        };
        let prev = self.cur.replace(loaded);
        if blend_seconds > 0.0 && prev.is_some() {
            self.old = prev;
            self.blend_start = self.time;
            self.blend_duration = blend_seconds as f64;
            self.blend_progress = 0.0;
            let rng = &mut self.gpu.rng;
            self.mesh.randomize_blend_pattern(&mut || rng.frand());
        } else {
            self.old = None;
            self.blend_progress = 1.0;
        }
        self.preset_start = self.time;
        let r = self.gpu.rng.frand();
        self.next_preset_time = self.time
            + (self.settings.blend_time
                + self.settings.preset_duration
                + self.settings.preset_duration_rand * r) as f64;
        self.pending_request = None;
    }

    /// Render one frame. `left`/`right` hold the newest audio samples in `[-1, 1]` (576 are
    /// used); `dt` is the frame time in seconds. Returns a request for the host, if any.
    pub fn render(
        &mut self,
        left: &[f32],
        right: &[f32],
        dt: f32,
        target: &wgpu::TextureView,
    ) -> Option<Request> {
        let dt = if dt.is_finite() && dt > 0.0 {
            dt.min(0.25)
        } else {
            1.0 / 60.0
        };
        self.time += dt as f64;
        self.fps = if self.frame < 4 {
            1.0 / dt
        } else {
            self.fps * 0.95 + 0.05 / dt
        };

        // sound
        let mut l = [0.0; NUM_SAMPLES];
        let mut r = [0.0; NUM_SAMPLES];
        audio_analysis::to_winamp_units(left, &mut l);
        audio_analysis::to_winamp_units(right, &mut r);
        self.analyzer.analyze(&l, &r, self.fps);

        if self.cur.is_none() {
            self.clear(target);
            self.frame += 1;
            return None;
        }

        // blend progress
        if self.old.is_some() {
            self.blend_progress = ((self.time - self.blend_start) / self.blend_duration) as f32;
            if self.blend_progress > 1.0 {
                self.old = None;
                self.blend_progress = 1.0;
            }
        }

        // auto switch / hard cuts
        let mut request = None;
        if self.pending_request.is_none() {
            if self.next_preset_time > 0.0 && self.time > self.next_preset_time {
                request = Some(Request::NextPreset {
                    blend: self.settings.blend_time,
                });
            }
            let s = &self.analyzer.sound;
            if self.settings.hard_cuts && self.fps > 1.0 {
                if s.imm_rel.iter().sum::<f32>() > self.hard_cut_thresh * 3.0 {
                    request = Some(Request::NextPreset { blend: 0.0 });
                    self.hard_cut_thresh *= 2.0;
                } else {
                    let k = -1.3863 / (self.settings.hard_cut_halflife * self.fps);
                    self.hard_cut_thresh = (self.hard_cut_thresh - self.settings.hard_cut_loudness)
                        * k.exp()
                        + self.settings.hard_cut_loudness;
                }
            }
            self.pending_request = request;
        }

        // display waveform: scale & smooth (RenderFrame)
        {
            let p = &self.cur.as_ref().unwrap().rt.preset.params;
            let s = &self.analyzer.sound;
            let scale = p.wave_scale / 128.0;
            let mix2 = p.wave_smoothing;
            let mix1 = scale * (1.0 - mix2);
            self.fl[0] = s.wave[0][0] * scale;
            self.fr[0] = s.wave[1][0] * scale;
            for i in 1..576 {
                self.fl[i] = s.wave[0][i] * mix1 + self.fl[i - 1] * mix2;
                self.fr[i] = s.wave[1][i] * mix1 + self.fr[i - 1] * mix2;
            }
        }

        // per-frame equations
        let fi = self.frame_info();
        let mix = cosine_interp(self.blend_progress);
        {
            let cur = self.cur.as_mut().unwrap();
            let (v, m) = cur.rt.run_per_frame(&fi, &mut self.globals);
            cur.vals = v;
            cur.motion = m;
        }
        let mut blended = self.cur.as_ref().unwrap().vals;
        if let Some(old) = self.old.as_mut() {
            let (v, m) = old.rt.run_per_frame(&fi, &mut self.globals);
            old.vals = v;
            old.motion = m;
            let cur = self.cur.as_ref().unwrap();
            let snap = match (old.rt.uses_comp_shader(), cur.rt.uses_comp_shader()) {
                (true, false) => -0.01,
                (false, true) => 1.01,
                _ => 0.5,
            };
            blended = cur.vals.blend(&old.vals, mix, snap);
            blended.q = cur.vals.q;
        }

        let ctx = geom::Ctx {
            tex_w: self.width as f32,
            tex_h: self.height as f32,
            aspect_x: self.aspect.0,
            aspect_y: self.aspect.1,
        };

        // motion vectors use last frame's mesh
        let mut pre_draws = Vec::new();
        geom::motion_vectors(&ctx, &blended, &self.mesh, &mut pre_draws);

        // per-vertex mesh
        {
            let cur = self.cur.as_mut().unwrap();
            let cur_m = cur.motion;
            let old = self.old.as_mut().map(|o| {
                let m = o.motion;
                (&mut o.rt, m)
            });
            match old {
                Some((ort, om)) => self.mesh.compute(
                    self.time as f32,
                    (&mut cur.rt, &cur_m),
                    Some((ort, &om)),
                    self.blend_progress,
                    &mut self.globals,
                ),
                None => self.mesh.compute(
                    self.time as f32,
                    (&mut cur.rt, &cur_m),
                    None,
                    self.blend_progress,
                    &mut self.globals,
                ),
            }
        }

        // shapes & waves (both presets while blending)
        let mut draws = Vec::new();
        let sound = self.analyzer.sound.clone();
        let spectrum: [[f32; 512]; 2] = {
            let mut s = [0.0f32; 512];
            let n = sound.spectrum.len().min(512);
            s[..n].copy_from_slice(&sound.spectrum[..n]);
            [s, s]
        };
        let blending = self.old.is_some();
        for rep in 0..(1 + usize::from(blending)) {
            let alpha_mult = if !blending {
                1.0
            } else if rep == 0 {
                self.blend_progress
            } else {
                1.0 - self.blend_progress
            };
            let l = if rep == 0 {
                self.cur.as_mut().unwrap()
            } else {
                self.old.as_mut().unwrap()
            };
            let shapes = l.rt.eval_shapes(&fi, &mut self.globals);
            geom::shapes(&ctx, &shapes, alpha_mult, &mut draws);
        }
        for rep in 0..(1 + usize::from(blending)) {
            let alpha_mult = if !blending {
                1.0
            } else if rep == 0 {
                self.blend_progress
            } else {
                1.0 - self.blend_progress
            };
            let l = if rep == 0 {
                self.cur.as_mut().unwrap()
            } else {
                self.old.as_mut().unwrap()
            };
            let wave_scale = l.rt.preset.params.wave_scale;
            for i in 0..preset::MAX_CUSTOM_WAVES {
                if let Some(pts) = l.rt.eval_wave(
                    i,
                    &fi,
                    &sound.wave,
                    &spectrum,
                    wave_scale,
                    &mut self.globals,
                ) {
                    let w = l.rt.preset.waves[i].clone();
                    geom::custom_wave(&ctx, &w, &pts, alpha_mult, &mut draws);
                }
            }
        }
        {
            let cur = self.cur.as_ref().unwrap();
            let mw = geom::MainWave {
                vals: &blended,
                params: &cur.rt.preset.params,
                fl: &self.fl,
                fr: &self.fr,
                spectrum_left: &spectrum[0],
                imm: sound.imm,
                imm_rel: sound.imm_rel,
                time: self.time as f32,
                blending,
            };
            geom::main_wave(&ctx, &mw, &mut draws);
        }
        geom::borders(&ctx, &blended, &mut draws);

        self.encode_frame(&blended, pre_draws, draws, target);

        // swap VS[0] and VS[1]
        self.gpu.canvas.swap(0, 1);
        self.frame += 1;
        request
    }

    fn clear(&self, target: &wgpu::TextureView) {
        let mut enc = self.gpu.device.create_command_encoder(&Default::default());
        {
            let _ = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        self.gpu.queue.submit([enc.finish()]);
    }

    /// The `_c0`..`_c13`, q, rand and rotation uniforms for one preset (`ApplyShaderParams`).
    fn uniforms(&mut self, which_old: bool, vals: &FrameVals) -> UniformValues {
        let l = if which_old {
            self.old.as_ref().unwrap()
        } else {
            self.cur.as_ref().unwrap()
        };
        let s = &self.analyzer.sound;
        let since = (self.time - l.start_time) as f32;
        let since_wrapped = since - (since / 10000.0).trunc() * 10000.0;
        let time = self.time as f32;
        let progress = self.frame_info().progress as f32;
        let mip = (self.width as f32).log2();
        let (aspect_x, aspect_y) = if self.width > self.height {
            (1.0, self.height as f32 / self.width as f32)
        } else {
            (self.width as f32 / self.height as f32, 1.0)
        };
        let (lo, hi) = safe_blur_min_max(vals);
        let mut v: HashMap<&'static str, [f32; 4]> = HashMap::new();
        let rf = &mut self.gpu.rng;
        v.insert(
            "rand_frame",
            [rf.frand(), rf.frand(), rf.frand(), rf.frand()],
        );
        v.insert("rand_preset", l.rt.rand_preset);
        v.insert("_c0", [aspect_x, aspect_y, 1.0 / aspect_x, 1.0 / aspect_y]);
        v.insert(
            "_c2",
            [since_wrapped, self.fps, self.frame as f32, progress],
        );
        // (the original's `0.3333f*(a, b, c)` is a comma expression: it yields 0.3333*c)
        v.insert(
            "_c3",
            [
                s.imm_rel[0],
                s.imm_rel[1],
                s.imm_rel[2],
                0.3333 * s.imm_rel[2],
            ],
        );
        v.insert(
            "_c4",
            [
                s.avg_rel[0],
                s.avg_rel[1],
                s.avg_rel[2],
                0.3333 * s.avg_rel[2],
            ],
        );
        v.insert("_c5", [hi[0] - lo[0], lo[0], hi[1] - lo[1], lo[1]]);
        v.insert("_c6", [hi[2] - lo[2], lo[2], lo[0], hi[0]]);
        v.insert(
            "_c7",
            [
                self.width as f32,
                self.height as f32,
                1.0 / self.width as f32,
                1.0 / self.height as f32,
            ],
        );
        let cc = |k: f32, o: f32| 0.5 + 0.5 * (time * k + o).cos();
        let ss = |k: f32, o: f32| 0.5 + 0.5 * (time * k + o).sin();
        v.insert(
            "_c8",
            [
                cc(0.329, 1.2),
                cc(1.293, 3.9),
                cc(5.070, 2.5),
                cc(20.051, 5.4),
            ],
        );
        v.insert(
            "_c9",
            [
                ss(0.329, 1.2),
                ss(1.293, 3.9),
                ss(5.070, 2.5),
                ss(20.051, 5.4),
            ],
        );
        v.insert(
            "_c10",
            [
                cc(0.0050, 2.7),
                cc(0.0085, 5.3),
                cc(0.0133, 4.5),
                cc(0.0217, 3.8),
            ],
        );
        v.insert(
            "_c11",
            [
                ss(0.0050, 2.7),
                ss(0.0085, 5.3),
                ss(0.0133, 4.5),
                ss(0.0217, 3.8),
            ],
        );
        v.insert("_c12", [mip, mip, mip, 0.0]);
        v.insert("_c13", [lo[1], hi[1], lo[2], hi[2]]);
        const Q: [&str; 8] = ["_qa", "_qb", "_qc", "_qd", "_qe", "_qf", "_qg", "_qh"];
        for (i, n) in Q.iter().enumerate() {
            v.insert(
                n,
                [
                    vals.q[i * 4],
                    vals.q[i * 4 + 1],
                    vals.q[i * 4 + 2],
                    vals.q[i * 4 + 3],
                ],
            );
        }
        // built-in shaders for presets without pixel shaders
        let orient = (vals.echo_orient as i32).rem_euclid(4);
        let p = &l.rt.preset.params;
        v.insert(
            "_mdA",
            [vals.decay, vals.wrap, vals.echo_zoom, vals.echo_alpha],
        );
        v.insert(
            "_mdB",
            [
                p.shader,
                vals.gamma,
                if orient % 2 == 1 { -1.0 } else { 1.0 },
                if orient >= 2 { -1.0 } else { 1.0 },
            ],
        );
        let f = |x: f32| if x != 0.0 { 1.0 } else { 0.0 };
        v.insert(
            "_mdC",
            [
                f(vals.brighten),
                f(vals.darken),
                f(vals.solarize),
                f(vals.invert),
            ],
        );

        let mut mats = HashMap::new();
        let rot_names = shader_xlat::UNIFORM_MATS;
        for (i, name) in rot_names.iter().enumerate() {
            let m = if i < 20 {
                let (base, speed, xl) = l.rt.rot[i];
                rot_matrix(std::array::from_fn(|k| base[k] + speed[k] * time), xl)
            } else {
                let rf = &mut self.gpu.rng;
                let ang = [rf.frand() * 6.28, rf.frand() * 6.28, rf.frand() * 6.28];
                let xl = [rf.frand(), rf.frand(), rf.frand()];
                rot_matrix(ang, xl)
            };
            mats.insert(*name, m);
        }
        UniformValues { vec4: v, mats }
    }

    fn encode_frame(
        &mut self,
        vals: &FrameVals,
        pre_draws: Vec<geom::Draw>,
        draws: Vec<geom::Draw>,
        target: &wgpu::TextureView,
    ) {
        let blending = self.old.is_some();
        let old_vals = self.old.as_ref().map(|o| o.vals);

        // uniforms: slot 0 = new warp, 1 = old warp, 2 = new comp, 3 = old comp
        let u_new = self.uniforms(false, vals).to_bytes();
        let u_old = old_vals.map(|ov| self.uniforms(true, &ov).to_bytes());
        for slot in [0, 2] {
            self.gpu
                .queue
                .write_buffer(&self.gpu.slots[slot].ubuf, 0, &u_new);
        }
        if let Some(u) = &u_old {
            for slot in [1, 3] {
                self.gpu
                    .queue
                    .write_buffer(&self.gpu.slots[slot].ubuf, 0, u);
            }
        }

        // geometry
        self.mesh.warp_vertices(&mut self.warp_verts);
        self.gpu
            .queue
            .write_buffer(&self.warp_buf, 0, bytemuck::cast_slice(&self.warp_verts));
        self.update_comp_verts();

        let mut simple: Vec<geom::SimpleVertex> = Vec::new();
        let mut ranges = Vec::new();
        for d in pre_draws.iter().chain(draws.iter()) {
            let start = simple.len() as u32;
            simple.extend_from_slice(&d.verts);
            ranges.push(start..simple.len() as u32);
        }
        let needed = (simple.len() * std::mem::size_of::<geom::SimpleVertex>()) as u64;
        if needed > self.simple_buf.size() {
            self.simple_buf = buffer(
                &self.gpu.device,
                needed.next_power_of_two(),
                wgpu::BufferUsages::VERTEX,
                "simple geometry",
            );
        }
        if !simple.is_empty() {
            self.gpu
                .queue
                .write_buffer(&self.simple_buf, 0, bytemuck::cast_slice(&simple));
        }
        for d in pre_draws.iter().chain(draws.iter()) {
            self.gpu.simple_pipeline(d.prim, d.blend, d.textured);
        }

        let cur = self.cur.as_ref().unwrap();
        let old = self.old.as_ref();
        // texsizes per slot
        self.gpu.write_texsizes(0, &cur.warp, 0);
        self.gpu.write_texsizes(2, &cur.comp, 1);
        if let Some(o) = old {
            self.gpu.write_texsizes(1, &o.warp, 0);
            self.gpu.write_texsizes(3, &o.comp, 1);
        }

        let gpu = &self.gpu;
        let mut enc = gpu.device.create_command_encoder(&Default::default());
        let pass = |enc: &mut wgpu::CommandEncoder,
                    view: &wgpu::TextureView,
                    clear: bool|
         -> wgpu::RenderPass<'static> {
            enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: if clear {
                            wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                        } else {
                            wgpu::LoadOp::Load
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            })
            .forget_lifetime()
        };
        let n_pre = pre_draws.len();

        // 1. motion vectors into VS0
        if n_pre > 0 {
            let bg = gpu.simple_bind_group(1);
            let mut rp = pass(&mut enc, &gpu.canvas[0].view, self.frame == 0);
            rp.set_vertex_buffer(0, self.simple_buf.slice(..));
            rp.set_bind_group(0, &bg, &[]);
            for (d, r) in pre_draws.iter().zip(&ranges) {
                rp.set_pipeline(gpu.simple_pipes_get(d.prim, d.blend, d.textured));
                rp.draw(r.clone(), 0..1);
            }
        }

        // 2. warp VS0 -> VS1
        {
            let n = self.warp_verts.len() as u32;
            let mut rp = pass(&mut enc, &gpu.canvas[1].view, true);
            rp.set_vertex_buffer(0, self.warp_buf.slice(..));
            if let Some(o) = old {
                let bg1 = gpu.program_bind_group(&o.warp, 0);
                rp.set_pipeline(&o.warp.pipe_opaque);
                rp.set_bind_group(0, &gpu.slots[1].bg0, &[]);
                rp.set_bind_group(1, &bg1, &[]);
                rp.draw(0..n, 0..1);
            }
            let bg1 = gpu.program_bind_group(&cur.warp, 0);
            rp.set_pipeline(if blending {
                &cur.warp.pipe_blend
            } else {
                &cur.warp.pipe_opaque
            });
            rp.set_bind_group(0, &gpu.slots[0].bg0, &[]);
            rp.set_bind_group(1, &bg1, &[]);
            rp.draw(0..n, 0..1);
        }

        // 3. blur passes. BlurPasses reads m_lpVS[0], the warp's *input* (last frame's final
        // image), not the warp output: the warp shader then sees a blur two frames older than
        // sampler_main, which sharpening presets depend on.
        let max_blur = [
            Some(&cur.warp),
            Some(&cur.comp),
            old.map(|o| &o.warp),
            old.map(|o| &o.comp),
        ]
        .into_iter()
        .flatten()
        .map(|p| p.max_blur)
        .max()
        .unwrap_or(0) as usize;
        let passes = (max_blur * 2).min(6);
        if passes > 0 {
            let w = [4.0f32, 3.8, 3.5, 2.9, 1.9, 1.2, 0.7, 0.3];
            let (lo, hi) = safe_blur_min_max(vals);
            let mut fscale = [0.0f32; 3];
            let mut fbias = [0.0f32; 3];
            fscale[0] = 1.0 / (hi[0] - lo[0]);
            fbias[0] = -lo[0] * fscale[0];
            let tmin = (lo[1] - lo[0]) / (hi[0] - lo[0]);
            let tmax = (hi[1] - lo[0]) / (hi[0] - lo[0]);
            fscale[1] = 1.0 / (tmax - tmin);
            fbias[1] = -tmin * fscale[1];
            let tmin = (lo[2] - lo[1]) / (hi[1] - lo[1]);
            let tmax = (hi[2] - lo[1]) / (hi[1] - lo[1]);
            fscale[2] = 1.0 / (tmax - tmin);
            fbias[2] = -tmin * fscale[2];
            let edge = vals.blur1_edge_darken;
            for i in 0..passes {
                let (sw, sh) = if i == 0 {
                    (self.width, self.height)
                } else {
                    (gpu.blur[i - 1].w, gpu.blur[i - 1].h)
                };
                let src = [sw as f32, sh as f32, 1.0 / sw as f32, 1.0 / sh as f32];
                let data: [f32; 16] = if i % 2 == 0 {
                    let w1 = w[0] + w[1];
                    let w2 = w[2] + w[3];
                    let w3 = w[4] + w[5];
                    let w4 = w[6] + w[7];
                    let d1 = 2.0 * w[1] / w1;
                    let d2 = 2.0 + 2.0 * w[3] / w2;
                    let d3 = 4.0 + 2.0 * w[5] / w3;
                    let d4 = 6.0 + 2.0 * w[7] / w4;
                    let w_div = 0.5 / (w1 + w2 + w3 + w4);
                    [
                        src[0],
                        src[1],
                        src[2],
                        src[3],
                        w1,
                        w2,
                        w3,
                        w4,
                        d1,
                        d2,
                        d3,
                        d4,
                        fscale[i / 2],
                        fbias[i / 2],
                        w_div,
                        0.0,
                    ]
                } else {
                    let w1 = w[0] + w[1] + w[2] + w[3];
                    let w2 = w[4] + w[5] + w[6] + w[7];
                    let d1 = 2.0 * ((w[2] + w[3]) / w1);
                    let d2 = 2.0 + 2.0 * ((w[6] + w[7]) / w2);
                    let w_div = 1.0 / ((w1 + w2) * 2.0);
                    let (c1, c2) = if i == 1 {
                        (1.0 - edge, edge)
                    } else {
                        (1.0, 0.0)
                    };
                    [
                        src[0], src[1], src[2], src[3], w1, w2, d1, d2, w_div, c1, c2, 5.0, 0.0,
                        0.0, 0.0, 0.0,
                    ]
                };
                gpu.queue
                    .write_buffer(&gpu.blur_ubufs[i], 0, bytemuck::cast_slice(&data));
                let src_view = if i == 0 {
                    &gpu.canvas[0].view
                } else {
                    &gpu.blur[i - 1].view
                };
                let bg = gpu.blur_bind_group(i, src_view);
                let mut rp = pass(&mut enc, &gpu.blur[i].view, false);
                rp.set_pipeline(gpu.blur_pipeline(i % 2 == 1));
                rp.set_bind_group(0, &bg, &[]);
                rp.draw(0..3, 0..1);
            }
        }

        // 4. shapes, waves, borders into VS1 (textured shapes sample VS0)
        if !draws.is_empty() {
            let bg = gpu.simple_bind_group(0);
            let mut rp = pass(&mut enc, &gpu.canvas[1].view, false);
            rp.set_vertex_buffer(0, self.simple_buf.slice(..));
            rp.set_bind_group(0, &bg, &[]);
            for (d, r) in draws.iter().zip(&ranges[n_pre..]) {
                if r.is_empty() {
                    continue;
                }
                rp.set_pipeline(gpu.simple_pipes_get(d.prim, d.blend, d.textured));
                rp.draw(r.clone(), 0..1);
            }
        }

        // 5. composite VS1 -> target
        {
            let n = self.comp.indices.len() as u32;
            let mut rp = pass(&mut enc, target, true);
            rp.set_vertex_buffer(0, self.comp_buf.slice(..));
            rp.set_index_buffer(self.comp_ibuf.slice(..), wgpu::IndexFormat::Uint32);
            if let Some(o) = old {
                let bg1 = gpu.program_bind_group(&o.comp, 1);
                rp.set_pipeline(&o.comp.pipe_opaque);
                rp.set_bind_group(0, &gpu.slots[3].bg0, &[]);
                rp.set_bind_group(1, &bg1, &[]);
                rp.draw_indexed(0..n, 0, 0..1);
            }
            let bg1 = gpu.program_bind_group(&cur.comp, 1);
            rp.set_pipeline(if blending {
                &cur.comp.pipe_blend
            } else {
                &cur.comp.pipe_opaque
            });
            rp.set_bind_group(0, &gpu.slots[2].bg0, &[]);
            rp.set_bind_group(1, &bg1, &[]);
            rp.draw_indexed(0..n, 0, 0..1);
        }
        gpu.queue.submit([enc.finish()]);
    }

    /// Hue-shader colors and blend alphas for the composite grid (`ShowToUser_Shaders`).
    fn update_comp_verts(&mut self) {
        let t = self.time as f32;
        let mut shade = [[1.0f32; 3]; 4];
        for (i, sh) in shade.iter_mut().enumerate() {
            let fi = i as f32;
            sh[0] = 0.6 + 0.3 * (t * 30.0 * 0.0143 + 3.0 + fi * 21.0 + self.rand_start[3]).sin();
            sh[1] = 0.6 + 0.3 * (t * 30.0 * 0.0107 + 1.0 + fi * 13.0 + self.rand_start[1]).sin();
            sh[2] = 0.6 + 0.3 * (t * 30.0 * 0.0129 + 6.0 + fi * 9.0 + self.rand_start[2]).sin();
            let mx = sh[0].max(sh[1]).max(sh[2]);
            for c in sh.iter_mut() {
                *c = 0.5 + 0.5 * (*c / mx);
            }
        }
        let blending = self.old.is_some();
        for vtx in self.comp.verts.iter_mut() {
            let x = vtx.pos[0] * 0.5 + 0.5;
            let y = vtx.pos[1] * 0.5 + 0.5;
            let col: [f32; 3] = std::array::from_fn(|c| {
                shade[0][c] * x * y
                    + shade[1][c] * (1.0 - x) * y
                    + shade[2][c] * x * (1.0 - y)
                    + shade[3][c] * (1.0 - x) * (1.0 - y)
            });
            let alpha = if blending {
                self.mesh.alpha_at(x, y)
            } else {
                1.0
            };
            vtx.color = [col[0], col[1], col[2], alpha];
        }
        self.gpu
            .queue
            .write_buffer(&self.comp_buf, 0, bytemuck::cast_slice(&self.comp.verts));
    }
}
