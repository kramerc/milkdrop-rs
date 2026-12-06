//! MilkDrop 2 `.milk` preset parser.
//!
//! Follows `CState::Import` from the original. A `.milk` file is a list of `name=value` (or
//! `name value`) lines, and lookups are exact and case-sensitive. Missing keys fall back to the
//! defaults from `CState::Default`, quirks included. For example, a missing `wave_r` yields the
//! *rotation* default (0) rather than 1, because the original passes the wrong default.

mod lines;
pub mod shadergen;

use lines::LineIndex;

pub const MAX_CUSTOM_WAVES: usize = 4;
pub const MAX_CUSTOM_SHAPES: usize = 4;

/// A custom waveform (`wavecode_N_*`, `wave_N_*`).
#[derive(Debug, Clone, PartialEq)]
pub struct Wave {
    pub enabled: bool,
    pub samples: i32,
    pub sep: i32,
    pub spectrum: bool,
    pub use_dots: bool,
    pub draw_thick: bool,
    pub additive: bool,
    pub scaling: f32,
    pub smoothing: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
    pub init_code: String,
    pub per_frame_code: String,
    pub per_point_code: String,
}

impl Default for Wave {
    fn default() -> Self {
        Self {
            enabled: false,
            samples: 512,
            sep: 0,
            spectrum: false,
            use_dots: false,
            draw_thick: false,
            additive: false,
            scaling: 1.0,
            smoothing: 0.5,
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
            init_code: String::new(),
            per_frame_code: String::new(),
            per_point_code: String::new(),
        }
    }
}

/// A custom shape (`shapecode_N_*`, `shape_N_*`).
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub enabled: bool,
    pub sides: i32,
    pub additive: bool,
    pub thick_outline: bool,
    pub textured: bool,
    pub instances: i32,
    pub x: f32,
    pub y: f32,
    pub rad: f32,
    pub ang: f32,
    pub tex_ang: f32,
    pub tex_zoom: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
    pub r2: f32,
    pub g2: f32,
    pub b2: f32,
    pub a2: f32,
    pub border_r: f32,
    pub border_g: f32,
    pub border_b: f32,
    pub border_a: f32,
    pub init_code: String,
    pub per_frame_code: String,
}

impl Default for Shape {
    fn default() -> Self {
        Self {
            enabled: false,
            sides: 4,
            additive: false,
            thick_outline: false,
            textured: false,
            instances: 1,
            x: 0.5,
            y: 0.5,
            rad: 0.1,
            ang: 0.0,
            tex_ang: 0.0,
            tex_zoom: 1.0,
            r: 1.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
            r2: 0.0,
            g2: 1.0,
            b2: 0.0,
            a2: 0.0,
            border_r: 1.0,
            border_g: 1.0,
            border_b: 1.0,
            border_a: 0.1,
            init_code: String::new(),
            per_frame_code: String::new(),
        }
    }
}

/// The scalar parameters of a preset (the `CBlendableFloat`s and flags in `CState`).
#[derive(Debug, Clone, PartialEq)]
pub struct Params {
    // general
    pub decay: f32,
    pub gamma_adj: f32,
    pub video_echo_zoom: f32,
    pub video_echo_alpha: f32,
    pub video_echo_orientation: i32,
    pub red_blue_stereo: bool,
    pub brighten: bool,
    pub darken: bool,
    pub solarize: bool,
    pub invert: bool,
    pub shader: f32,
    pub blur1_min: f32,
    pub blur2_min: f32,
    pub blur3_min: f32,
    pub blur1_max: f32,
    pub blur2_max: f32,
    pub blur3_max: f32,
    pub blur1_edge_darken: f32,
    // wave
    pub wave_mode: i32,
    pub additive_waves: bool,
    pub wave_dots: bool,
    pub wave_thick: bool,
    pub mod_wave_alpha_by_volume: bool,
    pub maximize_wave_color: bool,
    pub wave_alpha: f32,
    pub wave_scale: f32,
    pub wave_smoothing: f32,
    pub wave_param: f32,
    pub mod_wave_alpha_start: f32,
    pub mod_wave_alpha_end: f32,
    pub wave_r: f32,
    pub wave_g: f32,
    pub wave_b: f32,
    pub wave_x: f32,
    pub wave_y: f32,
    pub mv_x: f32,
    pub mv_y: f32,
    pub mv_dx: f32,
    pub mv_dy: f32,
    pub mv_l: f32,
    pub mv_r: f32,
    pub mv_g: f32,
    pub mv_b: f32,
    pub mv_a: f32,
    // motion
    pub zoom: f32,
    pub rot: f32,
    pub rot_cx: f32,
    pub rot_cy: f32,
    pub x_push: f32,
    pub y_push: f32,
    pub warp_amount: f32,
    pub stretch_x: f32,
    pub stretch_y: f32,
    pub tex_wrap: bool,
    pub darken_center: bool,
    pub warp_anim_speed: f32,
    pub warp_scale: f32,
    pub zoom_exponent: f32,
    pub ob_size: f32,
    pub ob_r: f32,
    pub ob_g: f32,
    pub ob_b: f32,
    pub ob_a: f32,
    pub ib_size: f32,
    pub ib_r: f32,
    pub ib_g: f32,
    pub ib_b: f32,
    pub ib_a: f32,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            decay: 0.98,
            gamma_adj: 2.0,
            video_echo_zoom: 2.0,
            video_echo_alpha: 0.0,
            video_echo_orientation: 0,
            red_blue_stereo: false,
            brighten: false,
            darken: false,
            solarize: false,
            invert: false,
            shader: 0.0,
            blur1_min: 0.0,
            blur2_min: 0.0,
            blur3_min: 0.0,
            blur1_max: 1.0,
            blur2_max: 1.0,
            blur3_max: 1.0,
            blur1_edge_darken: 0.25,
            wave_mode: 0,
            additive_waves: false,
            wave_dots: false,
            wave_thick: false,
            mod_wave_alpha_by_volume: false,
            maximize_wave_color: true,
            wave_alpha: 0.8,
            wave_scale: 1.0,
            wave_smoothing: 0.75,
            wave_param: 0.0,
            mod_wave_alpha_start: 0.75,
            mod_wave_alpha_end: 0.95,
            wave_r: 1.0,
            wave_g: 1.0,
            wave_b: 1.0,
            wave_x: 0.5,
            wave_y: 0.5,
            mv_x: 12.0,
            mv_y: 9.0,
            mv_dx: 0.0,
            mv_dy: 0.0,
            mv_l: 0.9,
            mv_r: 1.0,
            mv_g: 1.0,
            mv_b: 1.0,
            mv_a: 1.0,
            zoom: 1.0,
            rot: 0.0,
            rot_cx: 0.5,
            rot_cy: 0.5,
            x_push: 0.0,
            y_push: 0.0,
            warp_amount: 1.0,
            stretch_x: 1.0,
            stretch_y: 1.0,
            tex_wrap: true,
            darken_center: false,
            warp_anim_speed: 1.0,
            warp_scale: 1.0,
            zoom_exponent: 1.0,
            ob_size: 0.01,
            ob_r: 0.0,
            ob_g: 0.0,
            ob_b: 0.0,
            ob_a: 0.0,
            ib_size: 0.01,
            ib_r: 0.25,
            ib_g: 0.25,
            ib_b: 0.25,
            ib_a: 0.0,
        }
    }
}

/// A parsed preset.
///
/// Code blocks keep their original line structure, joined with `'\n'`. Use [`eel_source`] to
/// get the text MilkDrop actually compiled.
#[derive(Debug, Clone, PartialEq)]
pub struct Preset {
    pub name: String,
    pub version: i32,
    /// Pixel shader model of the warp shader: 0 means a pre-MilkDrop 2 preset (generated
    /// shader).
    pub warp_ps_version: i32,
    pub comp_ps_version: i32,
    pub rating: f32,
    pub params: Params,
    pub waves: [Wave; MAX_CUSTOM_WAVES],
    pub shapes: [Shape; MAX_CUSTOM_SHAPES],
    pub per_frame_init_code: String,
    pub per_frame_code: String,
    pub per_pixel_code: String,
    /// Warp shader text. Empty if the preset has none (see [`shadergen`]).
    pub warp_shader: String,
    /// Composite shader text. Empty if the preset has none (see [`shadergen`]).
    pub comp_shader: String,
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            name: String::new(),
            version: 100,
            warp_ps_version: 0,
            comp_ps_version: 0,
            rating: 3.0,
            params: Params::default(),
            waves: Default::default(),
            shapes: Default::default(),
            per_frame_init_code: String::new(),
            per_frame_code: String::new(),
            per_pixel_code: String::new(),
            warp_shader: String::new(),
            comp_shader: String::new(),
        }
    }
}

/// Convert a stored code block into the text MilkDrop compiled
/// (`StripLinefeedCharsAndComments`). `//` and `\\` comments run to the end of the line, and
/// lines are joined with **no** separator.
pub fn eel_source(code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    for line in code.split('\n') {
        let cut = [line.find("//"), line.find("\\\\")]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(line.len());
        out.push_str(&line[..cut]);
    }
    out
}

impl Preset {
    /// Parse a preset from file contents. `name` is the display name (usually the file stem).
    pub fn parse(name: &str, bytes: &[u8]) -> Preset {
        let mut f = LineIndex::new(bytes);
        let mut p = Preset {
            name: name.to_owned(),
            ..Preset::default()
        };

        p.version = f.int("MILKDROP_PRESET_VERSION", 100);
        (p.warp_ps_version, p.comp_ps_version) = if p.version < 200 {
            (0, 0)
        } else if p.version == 200 {
            let v = f.int("PSVERSION", 2);
            (v, v)
        } else {
            (f.int("PSVERSION_WARP", 2), f.int("PSVERSION_COMP", 2))
        };

        let d = Params::default();
        let q = &mut p.params;

        // general
        p.rating = f.float("fRating", p.rating);
        q.decay = f.float("fDecay", d.decay);
        q.gamma_adj = f.float("fGammaAdj", d.gamma_adj);
        q.video_echo_zoom = f.float("fVideoEchoZoom", d.video_echo_zoom);
        q.video_echo_alpha = f.float("fVideoEchoAlpha", d.video_echo_alpha);
        q.video_echo_orientation = f.int("nVideoEchoOrientation", d.video_echo_orientation);
        q.red_blue_stereo = f.flag("bRedBlueStereo", d.red_blue_stereo);
        q.brighten = f.flag("bBrighten", d.brighten);
        q.darken = f.flag("bDarken", d.darken);
        q.solarize = f.flag("bSolarize", d.solarize);
        q.invert = f.flag("bInvert", d.invert);
        q.shader = f.float("fShader", d.shader);
        q.blur1_min = f.float("b1n", d.blur1_min);
        q.blur2_min = f.float("b2n", d.blur2_min);
        q.blur3_min = f.float("b3n", d.blur3_min);
        q.blur1_max = f.float("b1x", d.blur1_max);
        q.blur2_max = f.float("b2x", d.blur2_max);
        q.blur3_max = f.float("b3x", d.blur3_max);
        q.blur1_edge_darken = f.float("b1ed", d.blur1_edge_darken);

        // wave
        q.wave_mode = f.int("nWaveMode", d.wave_mode);
        q.additive_waves = f.flag("bAdditiveWaves", d.additive_waves);
        q.wave_dots = f.flag("bWaveDots", d.wave_dots);
        q.wave_thick = f.flag("bWaveThick", d.wave_thick);
        q.mod_wave_alpha_by_volume = f.flag("bModWaveAlphaByVolume", d.mod_wave_alpha_by_volume);
        q.maximize_wave_color = f.flag("bMaximizeWaveColor", d.maximize_wave_color);
        q.wave_alpha = f.float("fWaveAlpha", d.wave_alpha);
        q.wave_scale = f.float("fWaveScale", d.wave_scale);
        q.wave_smoothing = f.float("fWaveSmoothing", d.wave_smoothing);
        q.wave_param = f.float("fWaveParam", d.wave_param);
        q.mod_wave_alpha_start = f.float("fModWaveAlphaStart", d.mod_wave_alpha_start);
        q.mod_wave_alpha_end = f.float("fModWaveAlphaEnd", d.mod_wave_alpha_end);
        // [sic] the original uses m_fRot (the rotation default, 0) as the default here.
        q.wave_r = f.float("wave_r", d.rot);
        q.wave_g = f.float("wave_g", d.rot);
        q.wave_b = f.float("wave_b", d.rot);
        q.wave_x = f.float("wave_x", d.rot);
        q.wave_y = f.float("wave_y", d.rot);
        q.mv_x = f.float("nMotionVectorsX", d.mv_x);
        q.mv_y = f.float("nMotionVectorsY", d.mv_y);
        q.mv_dx = f.float("mv_dx", d.mv_dx);
        q.mv_dy = f.float("mv_dy", d.mv_dy);
        q.mv_l = f.float("mv_l", d.mv_l);
        q.mv_r = f.float("mv_r", d.mv_r);
        q.mv_g = f.float("mv_g", d.mv_g);
        q.mv_b = f.float("mv_b", d.mv_b);
        let mv_on = if f.int("bMotionVectorsOn", 0) == 0 {
            0.0
        } else {
            1.0
        };
        q.mv_a = f.float("mv_a", mv_on);

        for (i, w) in p.waves.iter_mut().enumerate() {
            let k = |s: &str| format!("wavecode_{i}_{s}");
            w.enabled = f.int(&k("enabled"), 0) != 0;
            w.samples = f.int(&k("samples"), w.samples);
            w.sep = f.int(&k("sep"), w.sep);
            w.spectrum = f.int(&k("bSpectrum"), 0) != 0;
            w.use_dots = f.int(&k("bUseDots"), 0) != 0;
            w.draw_thick = f.int(&k("bDrawThick"), 0) != 0;
            w.additive = f.int(&k("bAdditive"), 0) != 0;
            w.scaling = f.float(&k("scaling"), w.scaling);
            w.smoothing = f.float(&k("smoothing"), w.smoothing);
            w.r = f.float(&k("r"), w.r);
            w.g = f.float(&k("g"), w.g);
            w.b = f.float(&k("b"), w.b);
            w.a = f.float(&k("a"), w.a);
            w.init_code = f.code(&format!("wave_{i}_init"));
            w.per_frame_code = f.code(&format!("wave_{i}_per_frame"));
            w.per_point_code = f.code(&format!("wave_{i}_per_point"));
        }
        for (i, s) in p.shapes.iter_mut().enumerate() {
            let k = |n: &str| format!("shapecode_{i}_{n}");
            s.enabled = f.int(&k("enabled"), 0) != 0;
            s.sides = f.int(&k("sides"), s.sides);
            s.additive = f.int(&k("additive"), 0) != 0;
            s.thick_outline = f.int(&k("thickOutline"), 0) != 0;
            s.textured = f.int(&k("textured"), 0) != 0;
            s.instances = f.int(&k("num_inst"), s.instances);
            s.x = f.float(&k("x"), s.x);
            s.y = f.float(&k("y"), s.y);
            s.rad = f.float(&k("rad"), s.rad);
            s.ang = f.float(&k("ang"), s.ang);
            s.tex_ang = f.float(&k("tex_ang"), s.tex_ang);
            s.tex_zoom = f.float(&k("tex_zoom"), s.tex_zoom);
            s.r = f.float(&k("r"), s.r);
            s.g = f.float(&k("g"), s.g);
            s.b = f.float(&k("b"), s.b);
            s.a = f.float(&k("a"), s.a);
            s.r2 = f.float(&k("r2"), s.r2);
            s.g2 = f.float(&k("g2"), s.g2);
            s.b2 = f.float(&k("b2"), s.b2);
            s.a2 = f.float(&k("a2"), s.a2);
            s.border_r = f.float(&k("border_r"), s.border_r);
            s.border_g = f.float(&k("border_g"), s.border_g);
            s.border_b = f.float(&k("border_b"), s.border_b);
            s.border_a = f.float(&k("border_a"), s.border_a);
            s.init_code = f.code(&format!("shape_{i}_init"));
            s.per_frame_code = f.code(&format!("shape_{i}_per_frame"));
        }

        // motion
        let q = &mut p.params;
        q.zoom = f.float("zoom", d.zoom);
        q.rot = f.float("rot", d.rot);
        q.rot_cx = f.float("cx", d.rot_cx);
        q.rot_cy = f.float("cy", d.rot_cy);
        q.x_push = f.float("dx", d.x_push);
        q.y_push = f.float("dy", d.y_push);
        q.warp_amount = f.float("warp", d.warp_amount);
        q.stretch_x = f.float("sx", d.stretch_x);
        q.stretch_y = f.float("sy", d.stretch_y);
        q.tex_wrap = f.flag("bTexWrap", d.tex_wrap);
        q.darken_center = f.flag("bDarkenCenter", d.darken_center);
        q.warp_anim_speed = f.float("fWarpAnimSpeed", d.warp_anim_speed);
        q.warp_scale = f.float("fWarpScale", d.warp_scale);
        q.zoom_exponent = f.float("fZoomExponent", d.zoom_exponent);
        q.ob_size = f.float("ob_size", d.ob_size);
        q.ob_r = f.float("ob_r", d.ob_r);
        q.ob_g = f.float("ob_g", d.ob_g);
        q.ob_b = f.float("ob_b", d.ob_b);
        q.ob_a = f.float("ob_a", d.ob_a);
        q.ib_size = f.float("ib_size", d.ib_size);
        q.ib_r = f.float("ib_r", d.ib_r);
        q.ib_g = f.float("ib_g", d.ib_g);
        q.ib_b = f.float("ib_b", d.ib_b);
        q.ib_a = f.float("ib_a", d.ib_a);
        p.per_frame_init_code = f.code("per_frame_init_");
        p.per_frame_code = f.code("per_frame_");
        p.per_pixel_code = f.code("per_pixel_");

        p.warp_shader = f.code("warp_");
        p.comp_shader = f.code("comp_");
        p
    }

    /// Parse a preset file from disk; the name is the file stem.
    pub fn load(path: &std::path::Path) -> std::io::Result<Preset> {
        let bytes = std::fs::read(path)?;
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(Preset::parse(&name, &bytes))
    }

    /// The warp shader to compile: the preset's own, or one generated from its classic
    /// parameters for pre-MilkDrop 2 presets.
    pub fn warp_shader_or_generated(&self, template: &str) -> String {
        if self.warp_shader.is_empty() {
            shadergen::gen_warp(template, self.params.decay, self.params.tex_wrap)
        } else {
            self.warp_shader.clone()
        }
    }

    /// The composite shader to compile (see [`Preset::warp_shader_or_generated`]).
    pub fn comp_shader_or_generated(&self, template: &str) -> String {
        if self.comp_shader.is_empty() {
            shadergen::gen_comp(template, &self.params)
        } else {
            self.comp_shader.clone()
        }
    }
}
