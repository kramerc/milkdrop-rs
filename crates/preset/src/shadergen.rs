//! Shader text generated for presets without their own warp/comp shaders
//! (`GenWarpPShaderText` / `GenCompPShaderText` in the original).
//!
//! MilkDrop 2 emulates pre-v2 presets by generating pixel shaders from their classic
//! parameters (decay, gamma, video echo, brighten/darken/solarize/invert, hue shader). The
//! template is the default shader file (`warp_ps.fx` / `comp_ps.fx`). Everything after its
//! last `{` is replaced.

use crate::Params;

fn head(template: &str) -> &str {
    match template.rfind('{') {
        Some(i) => &template[..=i],
        None => template,
    }
}

/// C `%.2f` (the float is promoted to double first).
fn f2(x: f32) -> String {
    format!("{:.2}", x as f64)
}

pub fn gen_warp(template: &str, decay: f32, wrap: bool) -> String {
    let mut s = head(template).to_owned();
    s.push('\n');
    s.push_str("    // sample previous frame\n");
    s.push_str(&format!(
        "    ret = tex2D( sampler{}_main, uv ).xyz;\n",
        if wrap { "" } else { "_fc" }
    ));
    s.push_str("    \n");
    s.push_str("    // darken (decay) over time\n");
    s.push_str(&format!(
        "    ret *= {}; //or try: ret -= 0.004;\n",
        f2(decay)
    ));
    s.push_str("}\n");
    s
}

pub fn gen_comp(template: &str, p: &Params) -> String {
    let mut s = head(template).to_owned();
    s.push('\n');
    if p.video_echo_alpha > 0.001 {
        let orient = p.video_echo_orientation;
        let ox = if orient % 2 != 0 { -1 } else { 1 };
        let oy = if orient >= 2 { -1 } else { 1 };
        s.push_str(&format!(
            "    float2 uv_echo = (uv - 0.5)*{:.3}*float2({ox},{oy}) + 0.5;\n",
            (1.0f32 / p.video_echo_zoom) as f64
        ));
        s.push_str("    ret = lerp( tex2D(sampler_main, uv).xyz, \n");
        s.push_str("                tex2D(sampler_main, uv_echo).xyz, \n");
        s.push_str(&format!("                {} \n", f2(p.video_echo_alpha)));
        s.push_str("              ); //video echo\n");
    } else {
        s.push_str("    ret = tex2D(sampler_main, uv).xyz;\n");
    }
    s.push_str(&format!("    ret *= {}; //gamma\n", f2(p.gamma_adj)));
    if p.shader >= 1.0 {
        s.push_str("    ret *= hue_shader; //old hue shader effect\n");
    } else if p.shader > 0.001 {
        s.push_str(&format!(
            "    ret *= {} + {}*hue_shader; //old hue shader effect\n",
            f2(1.0 - p.shader),
            f2(p.shader)
        ));
    }
    if p.brighten {
        s.push_str("    ret = sqrt(ret); //brighten\n");
    }
    if p.darken {
        s.push_str("    ret *= ret; //darken\n");
    }
    if p.solarize {
        s.push_str("    ret = ret*(1-ret)*4; //solarize\n");
    }
    if p.invert {
        s.push_str("    ret = 1 - ret; //invert\n");
    }
    s.push_str("}\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &str = "shader_body\n{\n    ret = 0;\n}\n";

    #[test]
    fn warp() {
        let s = gen_warp(T, 0.98, false);
        assert!(s.starts_with("shader_body\n{\n"));
        assert!(s.contains("sampler_fc_main"));
        assert!(s.contains("ret *= 0.98;"));
        assert!(s.trim_end().ends_with('}'));
    }

    #[test]
    fn comp_echo_and_effects() {
        let p = Params {
            video_echo_alpha: 0.5,
            video_echo_zoom: 2.0,
            video_echo_orientation: 3,
            invert: true,
            shader: 0.5,
            ..Params::default()
        };
        let s = gen_comp(T, &p);
        assert!(s.contains("*0.500*float2(-1,-1)"));
        assert!(s.contains("ret *= 0.50 + 0.50*hue_shader;"));
        assert!(s.contains("ret = 1 - ret;"));
    }
}
