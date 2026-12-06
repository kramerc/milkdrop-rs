//! Per-preset expression state: the EEL VMs and the variable flow between them, following
//! `CState::RecompileExpressions`, `LoadPerFrameEvallibVars`, `RunPerFrameEquations` and the
//! custom wave/shape evaluation in `milkdropfs.cpp`.

use eel::{Globals, Program, Var, Vm};
use preset::Preset;

pub const NUM_Q: usize = 32;
pub const NUM_T: usize = 8;

/// Values every VM sees once per frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameInfo {
    pub time: f64,
    pub fps: f64,
    pub frame: f64,
    pub progress: f64,
    pub bass: f64,
    pub mid: f64,
    pub treb: f64,
    pub bass_att: f64,
    pub mid_att: f64,
    pub treb_att: f64,
    pub meshx: f64,
    pub meshy: f64,
    pub pixelsx: f64,
    pub pixelsy: f64,
    /// `m_fInvAspectX/Y`.
    pub aspectx: f64,
    pub aspecty: f64,
}

macro_rules! var_struct {
    ($name:ident { $($field:ident : $s:literal),* $(,)? }) => {
        #[allow(dead_code)]
        struct $name { $($field: Var,)* }
        impl $name {
            fn new(vm: &mut Vm) -> Self {
                Self { $($field: vm.var($s),)* }
            }
        }
    };
}

var_struct!(PfVars {
    zoom: "zoom",
    zoomexp: "zoomexp",
    rot: "rot",
    warp: "warp",
    cx: "cx",
    cy: "cy",
    dx: "dx",
    dy: "dy",
    sx: "sx",
    sy: "sy",
    time: "time",
    fps: "fps",
    bass: "bass",
    mid: "mid",
    treb: "treb",
    bass_att: "bass_att",
    mid_att: "mid_att",
    treb_att: "treb_att",
    frame: "frame",
    decay: "decay",
    wave_a: "wave_a",
    wave_r: "wave_r",
    wave_g: "wave_g",
    wave_b: "wave_b",
    wave_x: "wave_x",
    wave_y: "wave_y",
    wave_mystery: "wave_mystery",
    wave_mode: "wave_mode",
    progress: "progress",
    ob_size: "ob_size",
    ob_r: "ob_r",
    ob_g: "ob_g",
    ob_b: "ob_b",
    ob_a: "ob_a",
    ib_size: "ib_size",
    ib_r: "ib_r",
    ib_g: "ib_g",
    ib_b: "ib_b",
    ib_a: "ib_a",
    mv_x: "mv_x",
    mv_y: "mv_y",
    mv_dx: "mv_dx",
    mv_dy: "mv_dy",
    mv_l: "mv_l",
    mv_r: "mv_r",
    mv_g: "mv_g",
    mv_b: "mv_b",
    mv_a: "mv_a",
    monitor: "monitor",
    echo_zoom: "echo_zoom",
    echo_alpha: "echo_alpha",
    echo_orient: "echo_orient",
    wave_usedots: "wave_usedots",
    wave_thick: "wave_thick",
    wave_additive: "wave_additive",
    wave_brighten: "wave_brighten",
    darken_center: "darken_center",
    gamma: "gamma",
    wrap: "wrap",
    invert: "invert",
    brighten: "brighten",
    darken: "darken",
    solarize: "solarize",
    meshx: "meshx",
    meshy: "meshy",
    pixelsx: "pixelsx",
    pixelsy: "pixelsy",
    aspectx: "aspectx",
    aspecty: "aspecty",
    blur1_min: "blur1_min",
    blur2_min: "blur2_min",
    blur3_min: "blur3_min",
    blur1_max: "blur1_max",
    blur2_max: "blur2_max",
    blur3_max: "blur3_max",
    blur1_edge_darken: "blur1_edge_darken",
});

var_struct!(PvVars {
    zoom: "zoom",
    zoomexp: "zoomexp",
    rot: "rot",
    warp: "warp",
    cx: "cx",
    cy: "cy",
    dx: "dx",
    dy: "dy",
    sx: "sx",
    sy: "sy",
    time: "time",
    fps: "fps",
    bass: "bass",
    mid: "mid",
    treb: "treb",
    bass_att: "bass_att",
    mid_att: "mid_att",
    treb_att: "treb_att",
    frame: "frame",
    x: "x",
    y: "y",
    rad: "rad",
    ang: "ang",
    progress: "progress",
    meshx: "meshx",
    meshy: "meshy",
    pixelsx: "pixelsx",
    pixelsy: "pixelsy",
    aspectx: "aspectx",
    aspecty: "aspecty",
});

var_struct!(WaveFrameVars {
    time: "time",
    fps: "fps",
    frame: "frame",
    progress: "progress",
    bass: "bass",
    mid: "mid",
    treb: "treb",
    bass_att: "bass_att",
    mid_att: "mid_att",
    treb_att: "treb_att",
    r: "r",
    g: "g",
    b: "b",
    a: "a",
    samples: "samples",
});

var_struct!(WavePointVars {
    time: "time",
    fps: "fps",
    frame: "frame",
    progress: "progress",
    bass: "bass",
    mid: "mid",
    treb: "treb",
    bass_att: "bass_att",
    mid_att: "mid_att",
    treb_att: "treb_att",
    sample: "sample",
    value1: "value1",
    value2: "value2",
    x: "x",
    y: "y",
    r: "r",
    g: "g",
    b: "b",
    a: "a",
});

var_struct!(ShapeVars {
    time: "time",
    fps: "fps",
    frame: "frame",
    progress: "progress",
    bass: "bass",
    mid: "mid",
    treb: "treb",
    bass_att: "bass_att",
    mid_att: "mid_att",
    treb_att: "treb_att",
    x: "x",
    y: "y",
    rad: "rad",
    ang: "ang",
    tex_ang: "tex_ang",
    tex_zoom: "tex_zoom",
    sides: "sides",
    textured: "textured",
    instance: "instance",
    num_inst: "num_inst",
    additive: "additive",
    thick: "thick",
    r: "r",
    g: "g",
    b: "b",
    a: "a",
    r2: "r2",
    g2: "g2",
    b2: "b2",
    a2: "a2",
    border_r: "border_r",
    border_g: "border_g",
    border_b: "border_b",
    border_a: "border_a",
});

fn qvars(vm: &mut Vm) -> [Var; NUM_Q] {
    std::array::from_fn(|i| vm.var(&format!("q{}", i + 1)))
}

fn tvars(vm: &mut Vm) -> [Var; NUM_T] {
    std::array::from_fn(|i| vm.var(&format!("t{}", i + 1)))
}

/// Compile `code` (already in EEL form). Errors are logged and yield no program, as in
/// MilkDrop, where a failed block is skipped.
fn compile(vm: &mut Vm, code: &str, what: &str, preset: &str) -> Option<Program> {
    let src = preset::eel_source(code);
    if src.trim().is_empty() {
        return None;
    }
    match vm.compile(&src) {
        Ok(p) => Some(p),
        Err(e) => {
            log::warn!("preset \"{preset}\": error in {what}: {e:?}");
            None
        }
    }
}

macro_rules! set_frame_info {
    ($vm:expr, $v:expr, $fi:expr) => {{
        let (vm, v, fi) = ($vm, $v, $fi);
        vm.set(v.time, fi.time);
        vm.set(v.fps, fi.fps);
        vm.set(v.frame, fi.frame);
        vm.set(v.progress, fi.progress);
        vm.set(v.bass, fi.bass);
        vm.set(v.mid, fi.mid);
        vm.set(v.treb, fi.treb);
        vm.set(v.bass_att, fi.bass_att);
        vm.set(v.mid_att, fi.mid_att);
        vm.set(v.treb_att, fi.treb_att);
    }};
}

/// Per-frame values used for rendering, read back from the per-frame VM after its code ran.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrameVals {
    pub decay: f32,
    pub wave_a: f32,
    pub wave_r: f32,
    pub wave_g: f32,
    pub wave_b: f32,
    pub wave_x: f32,
    pub wave_y: f32,
    pub wave_mystery: f32,
    pub wave_mode: f32,
    pub ob: [f32; 5],
    pub ib: [f32; 5],
    pub mv: [f32; 9],
    pub echo_zoom: f32,
    pub echo_alpha: f32,
    pub echo_orient: f32,
    pub wave_usedots: f32,
    pub wave_thick: f32,
    pub wave_additive: f32,
    pub wave_brighten: f32,
    pub darken_center: f32,
    pub gamma: f32,
    pub wrap: f32,
    pub invert: f32,
    pub brighten: f32,
    pub darken: f32,
    pub solarize: f32,
    pub blur_min: [f32; 3],
    pub blur_max: [f32; 3],
    pub blur1_edge_darken: f32,
    pub q: [f32; NUM_Q],
}

impl FrameVals {
    /// Blend toward `old` as `RunPerFrameEquations` does while blending (`mix` is the cosine
    /// blend weight of the new preset; flags snap at `snap`).
    pub fn blend(&self, old: &FrameVals, mix: f32, snap: f32) -> FrameVals {
        let l = |a: f32, b: f32| a * mix + b * (1.0 - mix);
        let s = |a: f32, b: f32| if mix < snap { b } else { a };
        let la = |a: &[f32], b: &[f32], out: &mut [f32]| {
            for i in 0..out.len() {
                out[i] = l(a[i], b[i]);
            }
        };
        let mut r = *self;
        r.decay = l(self.decay, old.decay);
        r.wave_a = l(self.wave_a, old.wave_a);
        r.wave_r = l(self.wave_r, old.wave_r);
        r.wave_g = l(self.wave_g, old.wave_g);
        r.wave_b = l(self.wave_b, old.wave_b);
        r.wave_x = l(self.wave_x, old.wave_x);
        r.wave_y = l(self.wave_y, old.wave_y);
        r.wave_mystery = l(self.wave_mystery, old.wave_mystery);
        la(&self.ob, &old.ob, &mut r.ob);
        la(&self.ib, &old.ib, &mut r.ib);
        la(&self.mv, &old.mv, &mut r.mv);
        r.echo_zoom = l(self.echo_zoom, old.echo_zoom);
        r.echo_alpha = l(self.echo_alpha, old.echo_alpha);
        r.echo_orient = s(self.echo_orient, old.echo_orient);
        r.wave_usedots = s(self.wave_usedots, old.wave_usedots);
        r.wave_thick = s(self.wave_thick, old.wave_thick);
        r.wave_additive = s(self.wave_additive, old.wave_additive);
        r.wave_brighten = s(self.wave_brighten, old.wave_brighten);
        r.darken_center = s(self.darken_center, old.darken_center);
        r.gamma = l(self.gamma, old.gamma);
        r.wrap = s(self.wrap, old.wrap);
        r.invert = s(self.invert, old.invert);
        r.brighten = s(self.brighten, old.brighten);
        r.darken = s(self.darken, old.darken);
        r.solarize = s(self.solarize, old.solarize);
        la(&self.blur_min, &old.blur_min, &mut r.blur_min);
        la(&self.blur_max, &old.blur_max, &mut r.blur_max);
        r.blur1_edge_darken = l(self.blur1_edge_darken, old.blur1_edge_darken);
        r
    }
}

/// Motion parameters for the per-vertex mesh.
#[derive(Clone, Copy, Debug, Default)]
pub struct Motion {
    pub zoom: f32,
    pub zoomexp: f32,
    pub rot: f32,
    pub warp: f32,
    pub cx: f32,
    pub cy: f32,
    pub dx: f32,
    pub dy: f32,
    pub sx: f32,
    pub sy: f32,
}

struct WaveRt {
    pf_vm: Vm,
    pf: WaveFrameVars,
    pf_q: [Var; NUM_Q],
    pf_t: [Var; NUM_T],
    pf_prog: Option<Program>,
    pp_vm: Vm,
    pp: WavePointVars,
    pp_q: [Var; NUM_Q],
    pp_t: [Var; NUM_T],
    pp_prog: Option<Program>,
    t_after_init: [f64; NUM_T],
}

struct ShapeRt {
    vm: Vm,
    v: ShapeVars,
    q: [Var; NUM_Q],
    t: [Var; NUM_T],
    prog: Option<Program>,
    t_after_init: [f64; NUM_T],
}

/// One evaluated custom-wave point.
#[derive(Clone, Copy, Debug)]
pub struct WavePoint {
    pub x: f32,
    pub y: f32,
    pub color: [f32; 4],
}

/// One evaluated custom-shape instance.
#[derive(Clone, Copy, Debug)]
pub struct ShapeInstance {
    pub sides: i32,
    pub additive: bool,
    pub textured: bool,
    pub thick: bool,
    pub x: f32,
    pub y: f32,
    pub rad: f32,
    pub ang: f32,
    pub tex_ang: f32,
    pub tex_zoom: f32,
    pub inner: [f32; 4],
    pub outer: [f32; 4],
    pub border: [f32; 4],
}

pub struct Runtime {
    pub preset: Preset,
    pf_vm: Vm,
    pf: PfVars,
    pf_q: [Var; NUM_Q],
    pf_prog: Option<Program>,
    pv_vm: Vm,
    pv: PvVars,
    pv_q: [Var; NUM_Q],
    pv_prog: Option<Program>,
    q_after_init: [f64; NUM_Q],
    monitor_after_init: f64,
    waves: Vec<WaveRt>,
    shapes: Vec<ShapeRt>,
    pub rand_preset: [f32; 4],
    /// Per `rot_*` matrix (20 of them): base angles, angular speeds, translation.
    pub rot: [([f32; 3], [f32; 3], [f32; 3]); 20],
}

impl Runtime {
    /// Compile the preset's code and run its init blocks.
    pub fn new(
        preset: Preset,
        fi: &FrameInfo,
        g: &mut Globals,
        rng: &mut impl FnMut() -> f32,
    ) -> Self {
        let name = preset.name.clone();
        let mut pf_vm = Vm::new();
        let pf = PfVars::new(&mut pf_vm);
        let pf_q = qvars(&mut pf_vm);
        let mut pv_vm = Vm::new();
        let pv = PvVars::new(&mut pv_vm);
        let pv_q = qvars(&mut pv_vm);
        let pf_init = compile(
            &mut pf_vm,
            &preset.per_frame_init_code,
            "per-frame init code",
            &name,
        );
        let pf_prog = compile(&mut pf_vm, &preset.per_frame_code, "per-frame code", &name);
        let pv_prog = compile(&mut pv_vm, &preset.per_pixel_code, "per-vertex code", &name);

        let rand_preset = [rng(), rng(), rng(), rng()];
        let rot = std::array::from_fn(|k| {
            let rot_mult = 0.9 * (k as f32 / 8.0).powf(3.2);
            let xl = [rng() * 2.0 - 1.0, rng() * 2.0 - 1.0, rng() * 2.0 - 1.0];
            let base = [rng() * 6.28, rng() * 6.28, rng() * 6.28];
            let speed = [
                (rng() * 2.0 - 1.0) * rot_mult,
                (rng() * 2.0 - 1.0) * rot_mult,
                (rng() * 2.0 - 1.0) * rot_mult,
            ];
            (base, speed, xl)
        });

        let mut rt = Runtime {
            pf_vm,
            pf,
            pf_q,
            pf_prog,
            pv_vm,
            pv,
            pv_q,
            pv_prog,
            q_after_init: [0.0; NUM_Q],
            monitor_after_init: 0.0,
            waves: Vec::new(),
            shapes: Vec::new(),
            rand_preset,
            rot,
            preset,
        };

        // 1. preset init code
        if let Some(init) = pf_init {
            rt.load_per_frame_vars(fi);
            rt.pf_vm.run(&init, g);
            for i in 0..NUM_Q {
                rt.q_after_init[i] = rt.pf_vm.get(rt.pf_q[i]);
            }
            rt.monitor_after_init = rt.pf_vm.get(rt.pf.monitor);
        }

        // 2. custom waves
        for i in 0..preset::MAX_CUSTOM_WAVES {
            let w = &rt.preset.waves[i];
            let mut pf_vm = Vm::new();
            let wf = WaveFrameVars::new(&mut pf_vm);
            let pf_q = qvars(&mut pf_vm);
            let pf_t = tvars(&mut pf_vm);
            let mut pp_vm = Vm::new();
            let pp = WavePointVars::new(&mut pp_vm);
            let pp_q = qvars(&mut pp_vm);
            let pp_t = tvars(&mut pp_vm);
            let init = compile(
                &mut pf_vm,
                &w.init_code,
                &format!("wave {i} init code"),
                &name,
            );
            let pf_prog = compile(
                &mut pf_vm,
                &w.per_frame_code,
                &format!("wave {i} per-frame code"),
                &name,
            );
            let pp_prog = compile(
                &mut pp_vm,
                &w.per_point_code,
                &format!("wave {i} per-point code"),
                &name,
            );
            let mut wrt = WaveRt {
                pf_vm,
                pf: wf,
                pf_q,
                pf_t,
                pf_prog,
                pp_vm,
                pp,
                pp_q,
                pp_t,
                pp_prog,
                t_after_init: [0.0; NUM_T],
            };
            for k in 0..NUM_Q {
                wrt.pf_vm.set(wrt.pf_q[k], rt.q_after_init[k]);
            }
            if let Some(init) = init {
                rt.load_wave_frame_vars(&mut wrt, i, fi, &rt.q_after_init.clone());
                wrt.pf_vm.run(&init, g);
                for k in 0..NUM_T {
                    wrt.t_after_init[k] = wrt.pf_vm.get(wrt.pf_t[k]);
                }
            }
            rt.waves.push(wrt);
        }

        // 3. custom shapes
        for i in 0..preset::MAX_CUSTOM_SHAPES {
            let s = &rt.preset.shapes[i];
            let mut vm = Vm::new();
            let v = ShapeVars::new(&mut vm);
            let q = qvars(&mut vm);
            let t = tvars(&mut vm);
            let init = compile(
                &mut vm,
                &s.init_code,
                &format!("shape {i} init code"),
                &name,
            );
            let prog = compile(
                &mut vm,
                &s.per_frame_code,
                &format!("shape {i} per-frame code"),
                &name,
            );
            let mut srt = ShapeRt {
                vm,
                v,
                q,
                t,
                prog,
                t_after_init: [0.0; NUM_T],
            };
            for k in 0..NUM_Q {
                srt.vm.set(srt.q[k], rt.q_after_init[k]);
            }
            if let Some(init) = init {
                rt.load_shape_vars(&mut srt, i, 0, fi, &rt.q_after_init.clone());
                srt.vm.run(&init, g);
                for k in 0..NUM_T {
                    srt.t_after_init[k] = srt.vm.get(srt.t[k]);
                }
            }
            rt.shapes.push(srt);
        }
        rt
    }

    pub fn uses_comp_shader(&self) -> bool {
        self.preset.comp_ps_version > 0
    }

    fn load_per_frame_vars(&mut self, fi: &FrameInfo) {
        let p = &self.preset.params;
        let vm = &mut self.pf_vm;
        let v = &self.pf;
        let b = |x: bool| if x { 1.0 } else { 0.0 };
        vm.set(v.zoom, p.zoom as f64);
        vm.set(v.zoomexp, p.zoom_exponent as f64);
        vm.set(v.rot, p.rot as f64);
        vm.set(v.warp, p.warp_amount as f64);
        vm.set(v.cx, p.rot_cx as f64);
        vm.set(v.cy, p.rot_cy as f64);
        vm.set(v.dx, p.x_push as f64);
        vm.set(v.dy, p.y_push as f64);
        vm.set(v.sx, p.stretch_x as f64);
        vm.set(v.sy, p.stretch_y as f64);
        set_frame_info!(&mut *vm, v, fi);
        for i in 0..NUM_Q {
            vm.set(self.pf_q[i], self.q_after_init[i]);
        }
        vm.set(v.monitor, self.monitor_after_init);
        vm.set(v.decay, p.decay as f64);
        vm.set(v.wave_a, p.wave_alpha as f64);
        vm.set(v.wave_r, p.wave_r as f64);
        vm.set(v.wave_g, p.wave_g as f64);
        vm.set(v.wave_b, p.wave_b as f64);
        vm.set(v.wave_x, p.wave_x as f64);
        vm.set(v.wave_y, p.wave_y as f64);
        vm.set(v.wave_mystery, p.wave_param as f64);
        vm.set(v.wave_mode, p.wave_mode as f64);
        vm.set(v.ob_size, p.ob_size as f64);
        vm.set(v.ob_r, p.ob_r as f64);
        vm.set(v.ob_g, p.ob_g as f64);
        vm.set(v.ob_b, p.ob_b as f64);
        vm.set(v.ob_a, p.ob_a as f64);
        vm.set(v.ib_size, p.ib_size as f64);
        vm.set(v.ib_r, p.ib_r as f64);
        vm.set(v.ib_g, p.ib_g as f64);
        vm.set(v.ib_b, p.ib_b as f64);
        vm.set(v.ib_a, p.ib_a as f64);
        vm.set(v.mv_x, p.mv_x as f64);
        vm.set(v.mv_y, p.mv_y as f64);
        vm.set(v.mv_dx, p.mv_dx as f64);
        vm.set(v.mv_dy, p.mv_dy as f64);
        vm.set(v.mv_l, p.mv_l as f64);
        vm.set(v.mv_r, p.mv_r as f64);
        vm.set(v.mv_g, p.mv_g as f64);
        vm.set(v.mv_b, p.mv_b as f64);
        vm.set(v.mv_a, p.mv_a as f64);
        vm.set(v.echo_zoom, p.video_echo_zoom as f64);
        vm.set(v.echo_alpha, p.video_echo_alpha as f64);
        vm.set(v.echo_orient, p.video_echo_orientation as f64);
        vm.set(v.wave_usedots, b(p.wave_dots));
        vm.set(v.wave_thick, b(p.wave_thick));
        vm.set(v.wave_additive, b(p.additive_waves));
        vm.set(v.wave_brighten, b(p.maximize_wave_color));
        vm.set(v.darken_center, b(p.darken_center));
        vm.set(v.gamma, p.gamma_adj as f64);
        vm.set(v.wrap, b(p.tex_wrap));
        vm.set(v.invert, b(p.invert));
        vm.set(v.brighten, b(p.brighten));
        vm.set(v.darken, b(p.darken));
        vm.set(v.solarize, b(p.solarize));
        vm.set(v.meshx, fi.meshx);
        vm.set(v.meshy, fi.meshy);
        vm.set(v.pixelsx, fi.pixelsx);
        vm.set(v.pixelsy, fi.pixelsy);
        vm.set(v.aspectx, fi.aspectx);
        vm.set(v.aspecty, fi.aspecty);
        vm.set(v.blur1_min, p.blur1_min as f64);
        vm.set(v.blur2_min, p.blur2_min as f64);
        vm.set(v.blur3_min, p.blur3_min as f64);
        vm.set(v.blur1_max, p.blur1_max as f64);
        vm.set(v.blur2_max, p.blur2_max as f64);
        vm.set(v.blur3_max, p.blur3_max as f64);
        vm.set(v.blur1_edge_darken, p.blur1_edge_darken as f64);
    }

    /// `RunPerFrameEquations` for this preset. Returns the render values and the base motion.
    pub fn run_per_frame(&mut self, fi: &FrameInfo, g: &mut Globals) -> (FrameVals, Motion) {
        self.load_per_frame_vars(fi);
        {
            let vm = &mut self.pv_vm;
            let v = &self.pv;
            set_frame_info!(&mut *vm, v, fi);
            vm.set(v.meshx, fi.meshx);
            vm.set(v.meshy, fi.meshy);
            vm.set(v.pixelsx, fi.pixelsx);
            vm.set(v.pixelsy, fi.pixelsy);
            vm.set(v.aspectx, fi.aspectx);
            vm.set(v.aspecty, fi.aspecty);
        }
        if let Some(p) = &self.pf_prog {
            self.pf_vm.run(p, g);
        }
        self.monitor_after_init = self.pf_vm.get(self.pf.monitor);
        for i in 0..NUM_Q {
            let q = self.pf_vm.get(self.pf_q[i]);
            self.pv_vm.set(self.pv_q[i], q);
        }
        let v = &self.pf;
        let vm = &mut self.pf_vm;
        let gamma = vm.get(v.gamma).clamp(0.0, 8.0);
        vm.set(v.gamma, gamma);
        let ez = vm.get(v.echo_zoom).clamp(0.001, 1000.0);
        vm.set(v.echo_zoom, ez);
        let f = |x: Var| vm.get(x) as f32;
        let vals = FrameVals {
            decay: f(v.decay),
            wave_a: f(v.wave_a),
            wave_r: f(v.wave_r),
            wave_g: f(v.wave_g),
            wave_b: f(v.wave_b),
            wave_x: f(v.wave_x),
            wave_y: f(v.wave_y),
            wave_mystery: f(v.wave_mystery),
            wave_mode: f(v.wave_mode),
            ob: [f(v.ob_size), f(v.ob_r), f(v.ob_g), f(v.ob_b), f(v.ob_a)],
            ib: [f(v.ib_size), f(v.ib_r), f(v.ib_g), f(v.ib_b), f(v.ib_a)],
            mv: [
                f(v.mv_x),
                f(v.mv_y),
                f(v.mv_dx),
                f(v.mv_dy),
                f(v.mv_l),
                f(v.mv_r),
                f(v.mv_g),
                f(v.mv_b),
                f(v.mv_a),
            ],
            echo_zoom: f(v.echo_zoom),
            echo_alpha: f(v.echo_alpha),
            echo_orient: f(v.echo_orient),
            wave_usedots: f(v.wave_usedots),
            wave_thick: f(v.wave_thick),
            wave_additive: f(v.wave_additive),
            wave_brighten: f(v.wave_brighten),
            darken_center: f(v.darken_center),
            gamma: f(v.gamma),
            wrap: f(v.wrap),
            invert: f(v.invert),
            brighten: f(v.brighten),
            darken: f(v.darken),
            solarize: f(v.solarize),
            blur_min: [f(v.blur1_min), f(v.blur2_min), f(v.blur3_min)],
            blur_max: [f(v.blur1_max), f(v.blur2_max), f(v.blur3_max)],
            blur1_edge_darken: f(v.blur1_edge_darken),
            q: std::array::from_fn(|i| vm.get(self.pf_q[i]) as f32),
        };
        let motion = Motion {
            zoom: f(v.zoom),
            zoomexp: f(v.zoomexp),
            rot: f(v.rot),
            warp: f(v.warp),
            cx: f(v.cx),
            cy: f(v.cy),
            dx: f(v.dx),
            dy: f(v.dy),
            sx: f(v.sx),
            sy: f(v.sy),
        };
        (vals, motion)
    }

    pub fn has_per_vertex(&self) -> bool {
        self.pv_prog.is_some()
    }

    /// Run the per-vertex code for one mesh point; returns the adjusted motion.
    pub fn run_per_vertex(
        &mut self,
        base: &Motion,
        x: f32,
        y: f32,
        rad: f32,
        ang: f32,
        g: &mut Globals,
    ) -> Motion {
        let Some(prog) = &self.pv_prog else {
            return *base;
        };
        let vm = &mut self.pv_vm;
        let v = &self.pv;
        vm.set(v.x, x as f64);
        vm.set(v.y, y as f64);
        vm.set(v.rad, rad as f64);
        vm.set(v.ang, ang as f64);
        vm.set(v.zoom, base.zoom as f64);
        vm.set(v.zoomexp, base.zoomexp as f64);
        vm.set(v.rot, base.rot as f64);
        vm.set(v.warp, base.warp as f64);
        vm.set(v.cx, base.cx as f64);
        vm.set(v.cy, base.cy as f64);
        vm.set(v.dx, base.dx as f64);
        vm.set(v.dy, base.dy as f64);
        vm.set(v.sx, base.sx as f64);
        vm.set(v.sy, base.sy as f64);
        vm.run(prog, g);
        let f = |x: Var| vm.get(x) as f32;
        Motion {
            zoom: f(v.zoom),
            zoomexp: f(v.zoomexp),
            rot: f(v.rot),
            warp: f(v.warp),
            cx: f(v.cx),
            cy: f(v.cy),
            dx: f(v.dx),
            dy: f(v.dy),
            sx: f(v.sx),
            sy: f(v.sy),
        }
    }

    fn load_wave_frame_vars(&self, w: &mut WaveRt, i: usize, fi: &FrameInfo, q: &[f64; NUM_Q]) {
        let wp = &self.preset.waves[i];
        let vm = &mut w.pf_vm;
        set_frame_info!(&mut *vm, &w.pf, fi);
        for k in 0..NUM_Q {
            vm.set(w.pf_q[k], q[k]);
        }
        for k in 0..NUM_T {
            vm.set(w.pf_t[k], w.t_after_init[k]);
        }
        vm.set(w.pf.r, wp.r as f64);
        vm.set(w.pf.g, wp.g as f64);
        vm.set(w.pf.b, wp.b as f64);
        vm.set(w.pf.a, wp.a as f64);
        vm.set(w.pf.samples, wp.samples as f64);
    }

    fn load_shape_vars(
        &self,
        s: &mut ShapeRt,
        i: usize,
        instance: i32,
        fi: &FrameInfo,
        q: &[f64; NUM_Q],
    ) {
        let sp = &self.preset.shapes[i];
        let vm = &mut s.vm;
        let v = &s.v;
        let b = |x: bool| if x { 1.0 } else { 0.0 };
        set_frame_info!(&mut *vm, v, fi);
        for k in 0..NUM_Q {
            vm.set(s.q[k], q[k]);
        }
        for k in 0..NUM_T {
            vm.set(s.t[k], s.t_after_init[k]);
        }
        vm.set(v.x, sp.x as f64);
        vm.set(v.y, sp.y as f64);
        vm.set(v.rad, sp.rad as f64);
        vm.set(v.ang, sp.ang as f64);
        vm.set(v.tex_zoom, sp.tex_zoom as f64);
        vm.set(v.tex_ang, sp.tex_ang as f64);
        vm.set(v.sides, sp.sides as f64);
        vm.set(v.additive, b(sp.additive));
        vm.set(v.textured, b(sp.textured));
        vm.set(v.num_inst, sp.instances as f64);
        vm.set(v.instance, instance as f64);
        vm.set(v.thick, b(sp.thick_outline));
        vm.set(v.r, sp.r as f64);
        vm.set(v.g, sp.g as f64);
        vm.set(v.b, sp.b as f64);
        vm.set(v.a, sp.a as f64);
        vm.set(v.r2, sp.r2 as f64);
        vm.set(v.g2, sp.g2 as f64);
        vm.set(v.b2, sp.b2 as f64);
        vm.set(v.a2, sp.a2 as f64);
        vm.set(v.border_r, sp.border_r as f64);
        vm.set(v.border_g, sp.border_g as f64);
        vm.set(v.border_b, sp.border_b as f64);
        vm.set(v.border_a, sp.border_a as f64);
    }

    fn current_q(&self) -> [f64; NUM_Q] {
        std::array::from_fn(|i| self.pf_vm.get(self.pf_q[i]))
    }

    /// Evaluate all instances of all enabled custom shapes (`DrawCustomShapes`, step 1).
    pub fn eval_shapes(&mut self, fi: &FrameInfo, g: &mut Globals) -> Vec<ShapeInstance> {
        let q = self.current_q();
        let mut out = Vec::new();
        let mut shapes = std::mem::take(&mut self.shapes);
        for (i, s) in shapes.iter_mut().enumerate() {
            let sp = &self.preset.shapes[i];
            if !sp.enabled {
                continue;
            }
            for inst in 0..sp.instances.max(0) {
                self.load_shape_vars(s, i, inst, fi, &q);
                if let Some(p) = &s.prog {
                    s.vm.run(p, g);
                }
                let vm = &s.vm;
                let v = &s.v;
                let f = |x: Var| vm.get(x) as f32;
                out.push(ShapeInstance {
                    sides: (vm.get(v.sides) as i32).clamp(3, 100),
                    additive: vm.get(v.additive) as i32 != 0,
                    textured: vm.get(v.textured) as i32 != 0,
                    thick: vm.get(v.thick) as i32 != 0,
                    x: f(v.x),
                    y: f(v.y),
                    rad: f(v.rad),
                    ang: f(v.ang),
                    tex_ang: f(v.tex_ang),
                    tex_zoom: f(v.tex_zoom),
                    inner: [f(v.r), f(v.g), f(v.b), f(v.a)],
                    outer: [f(v.r2), f(v.g2), f(v.b2), f(v.a2)],
                    border: [f(v.border_r), f(v.border_g), f(v.border_b), f(v.border_a)],
                });
            }
        }
        self.shapes = shapes;
        out
    }

    /// Evaluate custom wave `i` (`DrawCustomWaves`, steps 1-2). `wave`/`spectrum` are the raw
    /// sound buffers (two channels each). Returns the points, or nothing if not drawn.
    pub fn eval_wave(
        &mut self,
        i: usize,
        fi: &FrameInfo,
        wave: &[[f32; 576]; 2],
        spectrum: &[[f32; 512]; 2],
        wave_scale: f32,
        g: &mut Globals,
    ) -> Option<Vec<WavePoint>> {
        let wp = self.preset.waves[i].clone();
        if !wp.enabled {
            return None;
        }
        let q = self.current_q();
        let mut w = std::mem::replace(&mut self.waves[i], dummy_wave());
        let result = (|| {
            const NUM_WAVEFORM_SAMPLES: i32 = 480;
            let max_samples = if wp.spectrum {
                512
            } else {
                NUM_WAVEFORM_SAMPLES
            };
            self.load_wave_frame_vars(&mut w, i, fi, &q);
            if let Some(p) = &w.pf_prog {
                w.pf_vm.run(p, g);
            }
            {
                let pp_vm = &mut w.pp_vm;
                set_frame_info!(&mut *pp_vm, &w.pp, fi);
                for k in 0..NUM_Q {
                    pp_vm.set(w.pp_q[k], w.pf_vm.get(w.pf_q[k]));
                }
                for k in 0..NUM_T {
                    pp_vm.set(w.pp_t[k], w.pf_vm.get(w.pf_t[k]));
                }
            }
            let n = (w.pf_vm.get(w.pf.samples) as i32).min(512);
            if !(n >= 2 || (wp.use_dots && n >= 1)) {
                return None;
            }
            let n = n as usize;
            let mult = if wp.spectrum { 0.15 } else { 0.004 } * wp.scaling * wave_scale;
            let (d1, d2): (&[f32], &[f32]) = if wp.spectrum {
                (&spectrum[0], &spectrum[1])
            } else {
                (&wave[0], &wave[1])
            };
            let sep = wp.sep;
            let j0 = if wp.spectrum {
                0
            } else {
                (max_samples - n as i32) / 2 - sep / 2
            };
            let j1 = if wp.spectrum {
                0
            } else {
                (max_samples - n as i32) / 2 + sep / 2
            };
            let t = if wp.spectrum {
                (max_samples - sep) as f32 / n as f32
            } else {
                1.0
            };
            let mix1 = (wp.smoothing * 0.98).powf(0.5);
            let mix2 = 1.0 - mix1;
            let get = |d: &[f32], idx: i32| d.get(idx.max(0) as usize).copied().unwrap_or(0.0);
            let mut td = [vec![0.0f32; n], vec![0.0f32; n]];
            td[0][0] = get(d1, j0);
            td[1][0] = get(d2, j1);
            for j in 1..n {
                td[0][j] = get(d1, (j as f32 * t) as i32 + j0) * mix2 + td[0][j - 1] * mix1;
                td[1][j] = get(d2, (j as f32 * t) as i32 + j1) * mix2 + td[1][j - 1] * mix1;
            }
            for j in (0..n.saturating_sub(1)).rev() {
                td[0][j] = td[0][j] * mix2 + td[0][j + 1] * mix1;
                td[1][j] = td[1][j] * mix2 + td[1][j + 1] * mix1;
            }
            let (r, gg, b, a) = (
                w.pf_vm.get(w.pf.r),
                w.pf_vm.get(w.pf.g),
                w.pf_vm.get(w.pf.b),
                w.pf_vm.get(w.pf.a),
            );
            let j_mult = if n > 1 { 1.0 / (n - 1) as f32 } else { 0.0 };
            let mut pts = Vec::with_capacity(n);
            for j in 0..n {
                let v1 = td[0][j] * mult;
                let v2 = td[1][j] * mult;
                let vm = &mut w.pp_vm;
                let v = &w.pp;
                vm.set(v.sample, (j as f32 * j_mult) as f64);
                vm.set(v.value1, v1 as f64);
                vm.set(v.value2, v2 as f64);
                vm.set(v.x, 0.5 + v1 as f64);
                vm.set(v.y, 0.5 + v2 as f64);
                vm.set(v.r, r);
                vm.set(v.g, gg);
                vm.set(v.b, b);
                vm.set(v.a, a);
                if let Some(p) = &w.pp_prog {
                    vm.run(p, g);
                }
                pts.push(WavePoint {
                    x: (vm.get(v.x) * 2.0 - 1.0) as f32 * fi.aspectx as f32,
                    y: (vm.get(v.y) * -2.0 + 1.0) as f32 * fi.aspecty as f32,
                    color: [
                        vm.get(v.r) as f32,
                        vm.get(v.g) as f32,
                        vm.get(v.b) as f32,
                        vm.get(v.a) as f32,
                    ],
                });
            }
            Some(pts)
        })();
        self.waves[i] = w;
        result
    }
}

fn dummy_wave() -> WaveRt {
    let mut pf_vm = Vm::new();
    let pf = WaveFrameVars::new(&mut pf_vm);
    let pf_q = qvars(&mut pf_vm);
    let pf_t = tvars(&mut pf_vm);
    let mut pp_vm = Vm::new();
    let pp = WavePointVars::new(&mut pp_vm);
    let pp_q = qvars(&mut pp_vm);
    let pp_t = tvars(&mut pp_vm);
    WaveRt {
        pf_vm,
        pf,
        pf_q,
        pf_t,
        pf_prog: None,
        pp_vm,
        pp,
        pp_q,
        pp_t,
        pp_prog: None,
        t_after_init: [0.0; NUM_T],
    }
}
