//! Translate MilkDrop 2 preset pixel shaders (D3D9-era HLSL) into WGSL modules for wgpu.
//!
//! [`translate`] does the same source assembly as the original `LoadShaderFromMemory`:
//!
//! 1. the shared preamble (friendly names such as `time`, `bass`, `q1`, `GetBlur1`, `lum`);
//! 2. the warp- or comp-specific `#define`s (`uv`, `uv_orig`, `rad`, `ang`, `hue_shader`);
//! 3. the preset text, where `shader_body` becomes the pixel shader signature, `float3 ret = 0;`
//!    goes after the first `{`, and the output line goes before the last `}`.
//!
//! The result is parsed, type-checked and emitted as a complete WGSL module with a vertex
//! entry point (`vs_main`) and a fragment entry point (`fs_main`).
//!
//! # Bindings
//! - group 0, binding 0: `Uniforms` (see [`UNIFORM_VEC4S`] and [`UNIFORM_MATS`] for the layout);
//! - group 0, binding 1: `array<vec4<f32>, 32>` of texture sizes, one per [`Translated::texsizes`];
//! - group 0, bindings 2..=5: samplers `fw`, `fc`, `pw`, `pc` (bilinear/point × wrap/clamp);
//! - group 1, binding N: the textures in [`Translated::textures`].
//!
//! # Vertex layout
//! location 0: `vec3` position (clip space); 1: `vec4` color (comp: hue_shader rgb and blend
//! alpha); 2: `vec4` uv (warp: xy warped, zw original); 3: `vec2` rad/ang.

mod ast;
mod emit;
mod parse;
mod pp;

/// `float4` uniforms, in buffer order.
pub const UNIFORM_VEC4S: &[&str] = &[
    "rand_frame",
    "rand_preset",
    "_c0",
    "_c1",
    "_c2",
    "_c3",
    "_c4",
    "_c5",
    "_c6",
    "_c7",
    "_c8",
    "_c9",
    "_c10",
    "_c11",
    "_c12",
    "_c13",
    "_qa",
    "_qb",
    "_qc",
    "_qd",
    "_qe",
    "_qf",
    "_qg",
    "_qh",
    // engine-private, used by the built-in shaders for presets without pixel shaders
    "_mdA",
    "_mdB",
    "_mdC",
];

/// `float4x3` uniforms (WGSL `mat4x3<f32>`, 64 bytes each), after the vec4s.
pub const UNIFORM_MATS: &[&str] = &[
    "rot_s1",
    "rot_s2",
    "rot_s3",
    "rot_s4",
    "rot_d1",
    "rot_d2",
    "rot_d3",
    "rot_d4",
    "rot_f1",
    "rot_f2",
    "rot_f3",
    "rot_f4",
    "rot_vf1",
    "rot_vf2",
    "rot_vf3",
    "rot_vf4",
    "rot_uf1",
    "rot_uf2",
    "rot_uf3",
    "rot_uf4",
    "rot_rand1",
    "rot_rand2",
    "rot_rand3",
    "rot_rand4",
];

/// Size in bytes of the `Uniforms` buffer.
pub const UNIFORMS_SIZE: usize = UNIFORM_VEC4S.len() * 16 + UNIFORM_MATS.len() * 64;
/// Number of texture-size slots.
pub const MAX_TEXSIZES: usize = 32;

#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    #[error("lex error: {0}")]
    Lex(String),
    #[error("preprocessor error: {0}")]
    Pre(String),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("type error: {0}")]
    Type(String),
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShaderKind {
    Warp,
    Comp,
}

/// A texture the shader samples. `name` is the lower-cased root name: `main`, `blur1`,
/// `noise_lq`, `noisevol_hq`, `rand03_smalltiled`, or a file name without extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextureBinding {
    pub name: String,
    /// 2 or 3.
    pub dim: u8,
    pub binding: u32,
}

#[derive(Debug, Clone)]
pub struct Translated {
    pub wgsl: String,
    pub textures: Vec<TextureBinding>,
    /// Texture names whose `texsize_<name>` occupy each slot of binding 1.
    pub texsizes: Vec<String>,
    /// Highest blur level sampled (0..=3); the renderer must produce this many blur levels.
    pub max_blur: u8,
}

/// Friendly names, as defined by MilkDrop 2's shader include file.
const PREAMBLE: &str = "
#define M_PI 3.14159265359
#define M_PI_2 6.28318530718
#define M_INV_PI_2 0.159154943091895
#define time _c2.x
#define fps _c2.y
#define frame _c2.z
#define progress _c2.w
#define bass _c3.x
#define mid _c3.y
#define treb _c3.z
#define vol _c3.w
#define bass_att _c4.x
#define mid_att _c4.y
#define treb_att _c4.z
#define vol_att _c4.w
#define q1 _qa.x
#define q2 _qa.y
#define q3 _qa.z
#define q4 _qa.w
#define q5 _qb.x
#define q6 _qb.y
#define q7 _qb.z
#define q8 _qb.w
#define q9 _qc.x
#define q10 _qc.y
#define q11 _qc.z
#define q12 _qc.w
#define q13 _qd.x
#define q14 _qd.y
#define q15 _qd.z
#define q16 _qd.w
#define q17 _qe.x
#define q18 _qe.y
#define q19 _qe.z
#define q20 _qe.w
#define q21 _qf.x
#define q22 _qf.y
#define q23 _qf.z
#define q24 _qf.w
#define q25 _qg.x
#define q26 _qg.y
#define q27 _qg.z
#define q28 _qg.w
#define q29 _qh.x
#define q30 _qh.y
#define q31 _qh.z
#define q32 _qh.w
#define aspect _c0
#define texsize _c7
#define roam_cos _c8
#define roam_sin _c9
#define slow_roam_cos _c10
#define slow_roam_sin _c11
#define mip_x _c12.x
#define mip_y _c12.y
#define mip_xy _c12.xy
#define mip_avg _c12.z
#define blur1_min _c6.z
#define blur1_max _c6.w
#define blur2_min _c13.x
#define blur2_max _c13.y
#define blur3_min _c13.z
#define blur3_max _c13.w
#define GetMain(uv) (tex2D(sampler_main,uv).xyz)
#define GetPixel(uv) (tex2D(sampler_main,uv).xyz)
#define GetBlur1(uv) (tex2D(sampler_blur1,uv).xyz*_c5.x + _c5.y)
#define GetBlur2(uv) (tex2D(sampler_blur2,uv).xyz*_c5.z + _c5.w)
#define GetBlur3(uv) (tex2D(sampler_blur3,uv).xyz*_c6.x + _c6.y)
#define lum(x) (dot(x,float3(0.32,0.49,0.29)))
#define tex2d tex2D
#define tex3d tex3D
#define sampler_FC_main sampler_fc_main
#define sampler_PC_main sampler_pc_main
#define sampler_FW_main sampler_fw_main
#define sampler_PW_main sampler_pw_main
";

const WARP_DEFINES: &str =
    "#define rad _rad_ang.x\n#define ang _rad_ang.y\n#define uv _uv.xy\n#define uv_orig _uv.zw\n";
const COMP_DEFINES: &str = "#define rad _rad_ang.x\n#define ang _rad_ang.y\n#define uv _uv.xy\n#define uv_orig _uv.xy\n#define hue_shader _vDiffuse.xyz\n";
const WARP_PARAMS: &str = "float4 _vDiffuse : COLOR, float4 _uv : TEXCOORD0, float2 _rad_ang : TEXCOORD1, out float4 _return_value : COLOR0";
const COMP_PARAMS: &str = "float4 _vDiffuse : COLOR, float2 _uv : TEXCOORD0, float2 _rad_ang : TEXCOORD1, out float4 _return_value : COLOR0";

/// Default warp shader body, used when a preset's shader fails to translate.
pub const DEFAULT_WARP: &str =
    "shader_body\n{\n    ret = tex2D(sampler_main, uv).xyz;\n    ret -= 0.004;\n}\n";
/// Default composite shader body.
pub const DEFAULT_COMP: &str = "shader_body\n{\n    ret = tex2D(sampler_main, uv).xyz;\n}\n";

/// Warp shader for presets without a warp shader (MilkDrop's fixed-function warp):
/// `_mdA.x` = decay, `_mdA.y` = wrap (0/1).
pub const BUILTIN_WARP: &str = "shader_body
{
    float3 c = tex2D(sampler_fc_main, uv).xyz;
    float3 w = tex2D(sampler_fw_main, uv).xyz;
    ret = (_mdA.y > 0.5 ? w : c) * _mdA.x;
}
";

/// Composite shader for presets without a comp shader (MilkDrop's fixed-function composite):
/// `_mdA.zw` = echo zoom, echo alpha; `_mdB` = hue-shader amount, gamma, echo flip x/y;
/// `_mdC` = brighten, darken, solarize, invert flags.
pub const BUILTIN_COMP: &str = "shader_body
{
    float3 shade = lerp(float3(1,1,1), hue_shader, _mdB.x);
    float2 uv_echo = (uv - 0.5) / _mdA.z * _mdB.zw + 0.5;
    float3 c = tex2D(sampler_main, uv).xyz;
    if (_mdA.w > 0.001)
        c = lerp(c, tex2D(sampler_main, uv_echo).xyz, _mdA.w);
    ret = saturate(c * shade * _mdB.y);
    if (_mdC.x > 0.5) ret = 1 - (1 - ret) * (1 - ret);
    if (_mdC.y > 0.5) ret = ret * ret;
    if (_mdC.z > 0.5) ret = 2 * ret * (1 - ret);
    if (_mdC.w > 0.5) ret = 1 - ret;
}
";

/// Assemble the full HLSL text for a preset shader, as `LoadShaderFromMemory` does.
pub fn assemble(kind: ShaderKind, preset_text: &str) -> Result<String, Error> {
    let mut body = pp::strip_comments(preset_text);
    let Some(p) = body.find("shader_body") else {
        return Err(Error::Other("no shader_body".into()));
    };
    let params = match kind {
        ShaderKind::Warp => WARP_PARAMS,
        ShaderKind::Comp => COMP_PARAMS,
    };
    body.replace_range(p..p + 11, &format!("void PS( {params} )\n"));
    let open = body[p..]
        .find('{')
        .map(|i| i + p + 1)
        .ok_or_else(|| Error::Other("no '{'".into()))?;
    body.insert_str(open, "\n    float3 ret = 0;\n");
    let close = body
        .rfind('}')
        .ok_or_else(|| Error::Other("no '}'".into()))?;
    if close < open {
        return Err(Error::Other("bad shader_body braces".into()));
    }
    body.replace_range(
        close..,
        "\n    _return_value = float4(ret.xyz, _vDiffuse.w);\n}\n",
    );
    let defines = match kind {
        ShaderKind::Warp => WARP_DEFINES,
        ShaderKind::Comp => COMP_DEFINES,
    };
    Ok(format!("{PREAMBLE}{defines}{body}"))
}

fn uniform_struct() -> String {
    let mut s = String::from("struct Uniforms {\n");
    for n in UNIFORM_VEC4S {
        s.push_str(&format!("    {n}: vec4<f32>,\n"));
    }
    for n in UNIFORM_MATS {
        s.push_str(&format!("    {n}: mat4x3<f32>,\n"));
    }
    s.push_str("}\n");
    s
}

/// Translate a preset's warp or comp shader text (the `warp_`/`comp_` block, or generated
/// text for old presets) to a WGSL module.
pub fn translate(kind: ShaderKind, preset_text: &str) -> Result<Translated, Error> {
    let hlsl = assemble(kind, preset_text)?;
    let toks = pp::preprocess(&hlsl)?;
    let items = parse::Parser::new(toks).parse_program()?;
    let mut em = emit::Emitter::new();
    em.program(&items)?;
    if em.texsizes.len() > MAX_TEXSIZES {
        return Err(Error::Other("too many texsize_ uniforms".into()));
    }

    let mut w = String::new();
    w.push_str(&uniform_struct());
    w.push_str("@group(0) @binding(0) var<uniform> u: Uniforms;\n");
    w.push_str(&format!(
        "@group(0) @binding(1) var<uniform> ts: array<vec4<f32>, {MAX_TEXSIZES}>;\n"
    ));
    for (i, s) in emit::SAMPLER_NAMES.iter().enumerate() {
        w.push_str(&format!(
            "@group(0) @binding({}) var {s}: sampler;\n",
            i + 2
        ));
    }
    for t in &em.textures {
        let ty = if t.dim == 3 {
            "texture_3d<f32>"
        } else {
            "texture_2d<f32>"
        };
        w.push_str(&format!(
            "@group(1) @binding({0}) var tex{0}: {ty};\n",
            t.binding
        ));
    }
    w.push_str(
        "
struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv: vec4<f32>,
    @location(3) rad_ang: vec2<f32>,
}
struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) rad_ang: vec2<f32>,
}
@vertex
fn vs_main(v: VsIn) -> VsOut {
    var o: VsOut;
    o.pos = vec4<f32>(v.pos.xy, 0.0, 1.0);
    o.color = v.color;
    o.uv = v.uv;
    o.rad_ang = v.rad_ang;
    return o;
}

",
    );
    w.push_str(&em.globals_out);
    w.push_str("\nfn _init_globals() {\n");
    w.push_str(&em.init_out);
    w.push_str("}\n\n");
    w.push_str(&em.funcs_out);
    let uv_arg = match kind {
        ShaderKind::Warp => "in.uv",
        ShaderKind::Comp => "in.uv.xy",
    };
    w.push_str(&format!(
        "@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {{
    _init_globals();
    var out_color: vec4<f32>;
    f_PS(in.color, {uv_arg}, in.rad_ang, &out_color);
    return out_color;
}}
"
    ));
    Ok(Translated {
        wgsl: w,
        textures: em.textures,
        texsizes: em.texsizes,
        max_blur: em.max_blur,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_shaders_translate() {
        for (k, s) in [
            (ShaderKind::Warp, DEFAULT_WARP),
            (ShaderKind::Comp, DEFAULT_COMP),
            (ShaderKind::Warp, BUILTIN_WARP),
            (ShaderKind::Comp, BUILTIN_COMP),
        ] {
            let t = translate(k, s).unwrap_or_else(|e| panic!("{e}"));
            assert!(t.wgsl.contains("fn fs_main"));
            assert_eq!(t.textures[0].name, "main");
        }
    }

    /// Translates a warp shader and validates the WGSL with naga.
    fn translate_valid(src: &str) -> Translated {
        let t = translate(ShaderKind::Warp, src).unwrap_or_else(|e| panic!("{e}"));
        let module = naga::front::wgsl::parse_str(&t.wgsl)
            .unwrap_or_else(|e| panic!("{}\n{}", e.emit_to_string(&t.wgsl), t.wgsl));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .unwrap_or_else(|e| panic!("{e:?}\n{}", t.wgsl));
        t
    }

    #[test]
    fn matrix_scalar_arithmetic() {
        // ORB - Planetary Alignment: `rot = rot - rad*0.01;` on a float2x2.
        translate_valid(
            "shader_body\n{\n\
            float2x2 rot = { cos(q9), sin(q9), -sin(q9), cos(q9) };\n\
            rot = rot - rad*0.01;\n\
            rot = 1 - rot;\n\
            rot = rot + 2;\n\
            float3x2 m = 0.5 / float3x2(1,2,3,4,5,6);\n\
            ret = float3(mul(uv - 0.5, rot), m[2].y);\n}",
        );
    }

    #[test]
    fn modf_out_param() {
        // The mandelbox presets' `PutDist`; also a vector and a swizzle target.
        let t = translate_valid(
            "float2 PutDist(float x) {float fg, fb; fg = modf((1-x)*255.0,fb);\n\
            return (float2(fg,fb/255.0));}\n\
            shader_body\n{\n\
            float3 w; float3 f = modf(ret * 3.7, w);\n\
            float4 v = 0; float2 g = modf(uv * 9, v.zx);\n\
            float3 tmp; ret = lerp(ret, tmp = f * 2, 0.5) + tmp;\n\
            ret = f + w * 0.1 + float3(PutDist(rad), g.x + v.z);\n}",
        );
        assert!(t.wgsl.contains(".whole") && t.wgsl.contains(".fract"));
    }

    #[test]
    fn d3d9_abs_intrinsics() {
        // "It's a start": pow() of `tex*4 - blur*3`, which goes negative; "foggy notion":
        // sqrt() of a negative. SM2/SM3 take |x| there instead of producing NaN.
        let t = translate_valid(
            "shader_body
{
            ret = pow(ret*4 - 3, float3(0.5, 0.5, 0.7));
            ret.x = sqrt(uv.y - .2) + rsqrt(-uv.x) + log(-rad) + log2(-ret.y) + log10(-ret.z);
}",
        );
        for f in [
            "pow(abs(",
            "sqrt(abs(",
            "inverseSqrt(abs(",
            "log(abs(",
            "log2(abs(",
        ] {
            assert!(
                t.wgsl.contains(f),
                "{f} missing in
{}",
                t.wgsl
            );
        }
    }
}
