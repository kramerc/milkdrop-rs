//! CPU-side geometry for shapes, waves, borders and motion vectors (`DrawCustomShapes`,
//! `DrawCustomWaves`, `DrawWave`, `DrawSprites`, `DrawMotionVectors`). Everything is emitted
//! in clip space as lists (strips and fans are expanded).

use crate::runtime::{FrameVals, ShapeInstance, WavePoint};

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SimpleVertex {
    pub pos: [f32; 2],
    pub color: [f32; 4],
    pub uv: [f32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Prim {
    Triangles,
    Lines,
    Points,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Blend {
    /// src*a + dst*(1-a)
    Alpha,
    /// src*a + dst
    Additive,
}

/// A batch of geometry with one render state. `textured` samples the previous frame.
pub struct Draw {
    pub prim: Prim,
    pub blend: Blend,
    pub textured: bool,
    pub verts: Vec<SimpleVertex>,
}

/// D3DCOLOR_RGBA_01-style quantisation (values wrap through `& 0xFF` like the original's
/// integer packing for shapes/waves).
fn pack_wrap(c: [f32; 4], alpha_mult: f32) -> [f32; 4] {
    let q = |v: f32| (((v * 255.0) as i32) & 0xFF) as f32 / 255.0;
    [q(c[0]), q(c[1]), q(c[2]), q(c[3] * alpha_mult)]
}

fn v(x: f32, y: f32, color: [f32; 4]) -> SimpleVertex {
    SimpleVertex {
        pos: [x, y],
        color,
        uv: [0.0, 0.0],
    }
}

fn strip_to_lines(pts: &[SimpleVertex], out: &mut Vec<SimpleVertex>) {
    for w in pts.windows(2) {
        out.push(w[0]);
        out.push(w[1]);
    }
}

fn fan_to_tris(pts: &[SimpleVertex], out: &mut Vec<SimpleVertex>) {
    for i in 1..pts.len().saturating_sub(1) {
        out.push(pts[0]);
        out.push(pts[i]);
        out.push(pts[i + 1]);
    }
}

/// "Fat" drawing: the original redraws 4 times with 1-pixel offsets.
fn fat_offsets(count: usize, tex_w: f32, tex_h: f32) -> Vec<(f32, f32)> {
    let (xi, yi) = (2.0 / tex_w, 2.0 / tex_h);
    let all = [(0.0, 0.0), (xi, 0.0), (xi, yi), (0.0, yi)];
    all[..count].to_vec()
}

/// `SmoothWave`: better-than-linear smoothing; roughly doubles the point count.
pub fn smooth_wave(vi: &[SimpleVertex]) -> Vec<SimpleVertex> {
    let n = vi.len();
    if n < 2 {
        return vi.to_vec();
    }
    let (c1, c2, c3, c4) = (-0.15f32, 1.15f32, 1.15f32, -0.15f32);
    let inv_sum = 1.0 / (c1 + c2 + c3 + c4);
    let mut out = Vec::with_capacity(n * 2);
    let mut i_below = 0;
    let mut i_above2 = 1;
    for i in 0..n - 1 {
        let i_above = i_above2;
        i_above2 = (i + 2).min(n - 1);
        out.push(vi[i]);
        let x = (c1 * vi[i_below].pos[0]
            + c2 * vi[i].pos[0]
            + c3 * vi[i_above].pos[0]
            + c4 * vi[i_above2].pos[0])
            * inv_sum;
        let y = (c1 * vi[i_below].pos[1]
            + c2 * vi[i].pos[1]
            + c3 * vi[i_above].pos[1]
            + c4 * vi[i_above2].pos[1])
            * inv_sum;
        out.push(SimpleVertex {
            pos: [x, y],
            color: vi[i].color,
            uv: [0.0, 0.0],
        });
        i_below = i;
    }
    out.push(vi[n - 1]);
    out
}

pub struct Ctx {
    pub tex_w: f32,
    pub tex_h: f32,
    pub aspect_x: f32,
    pub aspect_y: f32,
}

/// Custom shapes for one preset (step 2 of `DrawCustomShapes`).
pub fn shapes(ctx: &Ctx, shapes: &[ShapeInstance], alpha_mult: f32, out: &mut Vec<Draw>) {
    use std::f32::consts::PI;
    for s in shapes {
        let blend = if s.additive {
            Blend::Additive
        } else {
            Blend::Alpha
        };
        let cx = s.x * 2.0 - 1.0;
        let cy = s.y * -2.0 + 1.0;
        let inner = pack_wrap(s.inner, alpha_mult);
        let outer = pack_wrap(s.outer, alpha_mult);
        let mut pts = Vec::with_capacity(s.sides as usize + 2);
        pts.push(SimpleVertex {
            pos: [cx, cy],
            color: inner,
            uv: [0.5, 0.5],
        });
        for j in 1..=s.sides {
            let t = (j - 1) as f32 / s.sides as f32;
            let a = t * PI * 2.0 + s.ang + PI * 0.25;
            let ta = t * PI * 2.0 + s.tex_ang + PI * 0.25;
            pts.push(SimpleVertex {
                pos: [cx + s.rad * a.cos() * ctx.aspect_y, cy + s.rad * a.sin()],
                color: outer,
                uv: [
                    0.5 + 0.5 * ta.cos() / s.tex_zoom * ctx.aspect_y,
                    0.5 + 0.5 * ta.sin() / s.tex_zoom,
                ],
            });
        }
        pts.push(pts[1]);
        let mut tris = Vec::new();
        fan_to_tris(&pts, &mut tris);
        out.push(Draw {
            prim: Prim::Triangles,
            blend,
            textured: s.textured,
            verts: tris,
        });

        if s.border[3] > 0.0 {
            let bc = pack_wrap(s.border, alpha_mult);
            let ring: Vec<SimpleVertex> =
                pts[1..].iter().map(|p| v(p.pos[0], p.pos[1], bc)).collect();
            let mut lines = Vec::new();
            for (dx, dy) in fat_offsets(if s.thick { 4 } else { 1 }, ctx.tex_w, ctx.tex_h) {
                let moved: Vec<SimpleVertex> = ring
                    .iter()
                    .map(|p| v(p.pos[0] + dx, p.pos[1] + dy, bc))
                    .collect();
                strip_to_lines(&moved, &mut lines);
            }
            out.push(Draw {
                prim: Prim::Lines,
                blend,
                textured: false,
                verts: lines,
            });
        }
    }
}

/// One custom wave (steps 3-4 of `DrawCustomWaves`).
pub fn custom_wave(
    ctx: &Ctx,
    w: &preset::Wave,
    pts: &[WavePoint],
    alpha_mult: f32,
    out: &mut Vec<Draw>,
) {
    let verts: Vec<SimpleVertex> = pts
        .iter()
        .map(|p| v(p.x, p.y, pack_wrap(p.color, alpha_mult)))
        .collect();
    let verts = if w.use_dots {
        verts
    } else {
        smooth_wave(&verts)
    };
    let blend = if w.additive {
        Blend::Additive
    } else {
        Blend::Alpha
    };
    let its = if w.draw_thick && !w.use_dots { 4 } else { 1 };
    let mut list = Vec::new();
    for (dx, dy) in fat_offsets(its, ctx.tex_w, ctx.tex_h) {
        let moved: Vec<SimpleVertex> = verts
            .iter()
            .map(|p| v(p.pos[0] + dx, p.pos[1] + dy, p.color))
            .collect();
        if w.use_dots {
            list.extend(moved);
        } else {
            strip_to_lines(&moved, &mut list);
        }
    }
    // Thick dots: the original raises the point size; emulate with the 4-offset trick.
    if w.use_dots && (w.draw_thick || ctx.tex_w >= 1024.0) {
        let base = list.clone();
        for (dx, dy) in fat_offsets(4, ctx.tex_w, ctx.tex_h).into_iter().skip(1) {
            list.extend(
                base.iter()
                    .map(|p| v(p.pos[0] + dx, p.pos[1] + dy, p.color)),
            );
        }
    }
    let prim = if w.use_dots {
        Prim::Points
    } else {
        Prim::Lines
    };
    out.push(Draw {
        prim,
        blend,
        textured: false,
        verts: list,
    });
}

/// Inputs to the built-in waveform (`DrawWave`).
pub struct MainWave<'a> {
    pub vals: &'a FrameVals,
    pub params: &'a preset::Params,
    /// Smoothed, scaled waveform (`mysound.fWave`), 576 samples per channel.
    pub fl: &'a [f32; 576],
    pub fr: &'a [f32; 576],
    pub spectrum_left: &'a [f32],
    pub imm: [f32; 3],
    pub imm_rel: [f32; 3],
    pub time: f32,
    pub blending: bool,
}

fn tex_bucket(tex_w: f32) -> u32 {
    match tex_w as u32 {
        0..384 => 256,
        384..768 => 512,
        768..1536 => 1024,
        _ => 2048,
    }
}

pub fn main_wave(ctx: &Ctx, mw: &MainWave, out: &mut Vec<Draw>) {
    const NUM_WAVEFORM_SAMPLES: usize = 480;
    let vals = mw.vals;
    let p = mw.params;
    let (fl, fr) = (mw.fl, mw.fr);
    let mut cr = vals.wave_r.clamp(0.0, 1.0);
    let mut cg = vals.wave_g.clamp(0.0, 1.0);
    let mut cb = vals.wave_b.clamp(0.0, 1.0);
    if vals.wave_brighten != 0.0 {
        let mx = cr.max(cg).max(cb);
        if mx > 0.01 {
            cr /= mx;
            cg /= mx;
            cb /= mx;
        }
    }
    let pos_x = vals.wave_x * 2.0 - 1.0;
    let pos_y = vals.wave_y * 2.0 - 1.0;
    let wave = (vals.wave_mode as i32).rem_euclid(9);
    let mut param = vals.wave_mystery;
    if matches!(wave, 0 | 1 | 4) && !(-1.0..=1.0).contains(&param) {
        param = param * 0.5 + 0.5;
        param -= param.floor();
        param = param.abs() * 2.0 - 1.0;
    }
    let tb = tex_bucket(ctx.tex_w);
    let (ax, ay) = (ctx.aspect_x, ctx.aspect_y);
    let mod_alpha = |a: f32| -> f32 {
        let mut a = a;
        if p.mod_wave_alpha_by_volume {
            a *= ((mw.imm_rel[0] + mw.imm_rel[1] + mw.imm_rel[2]) * 0.333 - p.mod_wave_alpha_start)
                / (p.mod_wave_alpha_end - p.mod_wave_alpha_start);
        }
        a.clamp(0.0, 1.0)
    };
    let mut alpha = vals.wave_a;
    let mut pts: Vec<(f32, f32)> = Vec::new();
    let mut brk: Option<usize> = None;
    let mut n = NUM_WAVEFORM_SAMPLES;
    match wave {
        0 => {
            n /= 2;
            let off = (NUM_WAVEFORM_SAMPLES - n) / 2;
            alpha = mod_alpha(alpha);
            let inv = 1.0 / (n - 1) as f32;
            for i in 0..n {
                let mut rad = 0.5 + 0.4 * fr[i + off] + param;
                let ang = i as f32 * inv * 6.28 + mw.time * 0.2;
                if i < n / 10 {
                    let mix = i as f32 / (n as f32 * 0.1);
                    let mix = 0.5 - 0.5 * (mix * 3.1416).cos();
                    let rad2 = 0.5 + 0.4 * fr[i + n + off] + param;
                    rad = rad2 * (1.0 - mix) + rad * mix;
                }
                pts.push((rad * ang.cos() * ay + pos_x, rad * ang.sin() * ax + pos_y));
            }
            if !mw.blending {
                pts.push(pts[0]);
            }
        }
        1 => {
            alpha = mod_alpha(alpha * 1.25);
            n /= 2;
            for i in 0..n {
                let rad = 0.53 + 0.43 * fr[i] + param;
                let ang = fl[i + 32] * 1.57 + mw.time * 2.3;
                pts.push((rad * ang.cos() * ay + pos_x, rad * ang.sin() * ax + pos_y));
            }
        }
        2 | 3 => {
            if wave == 2 {
                alpha *= match tb {
                    256 => 0.07,
                    512 => 0.09,
                    1024 => 0.11,
                    _ => 0.13,
                };
            } else {
                alpha = match tb {
                    256 => 0.075,
                    512 => 0.150,
                    1024 => 0.220,
                    _ => 0.330,
                };
                alpha *= 1.3 * mw.imm[2].powi(2);
            }
            alpha = mod_alpha(alpha);
            for i in 0..n {
                pts.push((fr[i] * ay + pos_x, fl[i + 32] * ax + pos_y));
            }
        }
        4 => {
            n = n.min((ctx.tex_w / 3.0) as usize).max(2);
            let off = (NUM_WAVEFORM_SAMPLES - n) / 2;
            alpha = mod_alpha(alpha);
            let w1 = 0.45 + 0.5 * (param * 0.5 + 0.5);
            let w2 = 1.0 - w1;
            let inv = 1.0 / n as f32;
            for i in 0..n {
                let mut x = -1.0 + 2.0 * (i as f32 * inv) + pos_x;
                let mut y = fl[i + off] * 0.47 + pos_y;
                x += fr[(i + 25 + off).min(575)] * 0.44;
                if i > 1 {
                    let (x1, y1) = pts[i - 1];
                    let (x2, y2) = pts[i - 2];
                    x = x * w2 + w1 * (x1 * 2.0 - x2);
                    y = y * w2 + w1 * (y1 * 2.0 - y2);
                }
                pts.push((x, y));
            }
        }
        5 => {
            alpha *= match tb {
                256 => 0.07,
                512 => 0.09,
                1024 => 0.11,
                _ => 0.13,
            };
            alpha = mod_alpha(alpha);
            let (s, c) = (mw.time * 0.3).sin_cos();
            for i in 0..n {
                let x0 = fr[i] * fl[i + 32] + fl[i] * fr[i + 32];
                let y0 = fr[i] * fr[i] - fl[i + 32] * fl[i + 32];
                pts.push((
                    (x0 * c - y0 * s) * ay + pos_x,
                    (x0 * s + y0 * c) * ax + pos_y,
                ));
            }
        }
        _ => {
            n /= 2;
            n = n.min((ctx.tex_w / 3.0) as usize).max(2);
            let off = if wave == 8 {
                n = 256;
                0
            } else {
                (NUM_WAVEFORM_SAMPLES - n) / 2
            };
            alpha = mod_alpha(alpha);
            let ang = 1.57 * param;
            let (mut dx, mut dy) = (ang.cos(), ang.sin());
            let mut ex = [
                pos_x * (ang + 1.57).cos() - dx * 3.0,
                pos_x * (ang + 1.57).cos() + dx * 3.0,
            ];
            let mut ey = [
                pos_x * (ang + 1.57).sin() - dy * 3.0,
                pos_x * (ang + 1.57).sin() + dy * 3.0,
            ];
            for i in 0..2 {
                for j in 0..4 {
                    let t = match j {
                        0 if ex[i] > 1.1 => Some((1.1 - ex[1 - i]) / (ex[i] - ex[1 - i])),
                        1 if ex[i] < -1.1 => Some((-1.1 - ex[1 - i]) / (ex[i] - ex[1 - i])),
                        2 if ey[i] > 1.1 => Some((1.1 - ey[1 - i]) / (ey[i] - ey[1 - i])),
                        3 if ey[i] < -1.1 => Some((-1.1 - ey[1 - i]) / (ey[i] - ey[1 - i])),
                        _ => None,
                    };
                    if let Some(t) = t {
                        let (ddx, ddy) = (ex[i] - ex[1 - i], ey[i] - ey[1 - i]);
                        ex[i] = ex[1 - i] + ddx * t;
                        ey[i] = ey[1 - i] + ddy * t;
                    }
                }
            }
            dx = (ex[1] - ex[0]) / n as f32;
            dy = (ey[1] - ey[0]) / n as f32;
            let ang2 = dy.atan2(dx);
            let (pdx, pdy) = ((ang2 + 1.57).cos(), (ang2 + 1.57).sin());
            if wave == 6 {
                for i in 0..n {
                    let f = 0.25 * fl[i + off];
                    pts.push((
                        ex[0] + dx * i as f32 + pdx * f,
                        ey[0] + dy * i as f32 + pdy * f,
                    ));
                }
            } else if wave == 8 {
                for i in 0..n {
                    let s = mw.spectrum_left.get(i * 2).copied().unwrap_or(0.0)
                        + mw.spectrum_left.get(i * 2 + 1).copied().unwrap_or(0.0);
                    let f = 0.1 * s.max(1e-9).ln();
                    pts.push((
                        ex[0] + dx * i as f32 + pdx * f,
                        ey[0] + dy * i as f32 + pdy * f,
                    ));
                }
            } else {
                let sep = (pos_y * 0.5 + 0.5).powi(2);
                for i in 0..n {
                    let f = 0.25 * fl[i + off] + sep;
                    pts.push((
                        ex[0] + dx * i as f32 + pdx * f,
                        ey[0] + dy * i as f32 + pdy * f,
                    ));
                }
                for i in 0..n {
                    let f = 0.25 * fr[i + off] - sep;
                    pts.push((
                        ex[0] + dx * i as f32 + pdx * f,
                        ey[0] + dy * i as f32 + pdy * f,
                    ));
                }
                brk = Some(n);
            }
        }
    }
    if alpha < 0.004 || pts.len() < 2 {
        return;
    }
    let color = [cr, cg, cb, alpha];
    // y is reversed to stay consistent with pre-VMS MilkDrop
    let verts: Vec<SimpleVertex> = pts.iter().map(|&(x, y)| v(x, -y, color)).collect();
    let segments: Vec<Vec<SimpleVertex>> = match brk {
        None => vec![smooth_wave(&verts)],
        Some(b) => vec![smooth_wave(&verts[..b]), smooth_wave(&verts[b..])],
    };
    let dots = vals.wave_usedots != 0.0;
    let its = if (vals.wave_thick != 0.0 || dots) && ctx.tex_w >= 512.0 {
        4
    } else {
        1
    };
    let blend = if vals.wave_additive != 0.0 {
        Blend::Additive
    } else {
        Blend::Alpha
    };
    let mut list = Vec::new();
    for (dx, dy) in fat_offsets(its, ctx.tex_w, ctx.tex_h) {
        for seg in &segments {
            let moved: Vec<SimpleVertex> = seg
                .iter()
                .map(|p| v(p.pos[0] + dx, p.pos[1] + dy, color))
                .collect();
            if dots {
                list.extend(moved);
            } else {
                strip_to_lines(&moved, &mut list);
            }
        }
    }
    out.push(Draw {
        prim: if dots { Prim::Points } else { Prim::Lines },
        blend,
        textured: false,
        verts: list,
    });
}

/// Darken-center and the outer/inner borders (`DrawSprites`).
pub fn borders(ctx: &Ctx, vals: &FrameVals, out: &mut Vec<Draw>) {
    if vals.darken_center != 0.0 {
        let hs = 0.05;
        let c0 = [0.0, 0.0, 0.0, 3.0 / 32.0];
        let c1 = [0.0, 0.0, 0.0, 0.0];
        let fan = [
            v(0.0, 0.0, c0),
            v(-hs * ctx.aspect_y, 0.0, c1),
            v(0.0, -hs, c1),
            v(hs * ctx.aspect_y, 0.0, c1),
            v(0.0, hs, c1),
            v(-hs * ctx.aspect_y, 0.0, c1),
        ];
        let mut tris = Vec::new();
        fan_to_tris(&fan, &mut tris);
        out.push(Draw {
            prim: Prim::Triangles,
            blend: Blend::Alpha,
            textured: false,
            verts: tris,
        });
    }
    let (obs, ibs) = (vals.ob[0], vals.ib[0]);
    for it in 0..2 {
        let c = if it == 0 { &vals.ob } else { &vals.ib };
        if c[4] <= 0.001 {
            continue;
        }
        let color = [c[1], c[2], c[3], c[4]];
        let inner = if it == 0 { 1.0 - obs } else { 1.0 - obs - ibs };
        let outer = if it == 0 { 1.0 } else { 1.0 - obs };
        let mut q = [
            (inner, inner),
            (outer, outer),
            (outer, -outer),
            (inner, -inner),
        ];
        let mut tris = Vec::new();
        for _ in 0..4 {
            let fan: Vec<SimpleVertex> = q.iter().map(|&(x, y)| v(x, y, color)).collect();
            fan_to_tris(&fan, &mut tris);
            for p in q.iter_mut() {
                *p = (-p.1, p.0);
            }
        }
        out.push(Draw {
            prim: Prim::Triangles,
            blend: Blend::Alpha,
            textured: false,
            verts: tris,
        });
    }
}

/// Motion vectors (`DrawMotionVectors`), drawn into the previous frame before warping.
pub fn motion_vectors(ctx: &Ctx, vals: &FrameVals, mesh: &crate::mesh::Mesh, out: &mut Vec<Draw>) {
    let [mv_x, mv_y, mv_dx, mv_dy, mv_l, r, g, b, a] = vals.mv;
    if a < 0.001 {
        return;
    }
    let mut nx = mv_x as i32;
    let mut ny = mv_y as i32;
    let mut dx = mv_x - nx as f32;
    let mut dy = mv_y - ny as f32;
    if nx > 64 {
        nx = 64;
        dx = 0.0;
    }
    if ny > 48 {
        ny = 48;
        dy = 0.0;
    }
    if nx <= 0 || ny <= 0 {
        return;
    }
    let dx = dx.clamp(0.0, 1.0);
    let dy = dy.clamp(0.0, 1.0);
    let color = [r, g, b, a];
    let min_len = 1.0 / ctx.tex_w;
    let mut lines = Vec::new();
    for y in 0..ny {
        let fy = (y as f32 + 0.25) / (ny as f32 + dy + 0.25 - 1.0) - mv_dy;
        if !(fy > 0.0001 && fy < 0.9999) {
            continue;
        }
        for x in 0..nx {
            let fx = (x as f32 + 0.25) / (nx as f32 + dx + 0.25 - 1.0) + mv_dx;
            if !(fx > 0.0001 && fx < 0.9999) {
                continue;
            }
            let (fx2, fy2) = mesh.reverse_propagate(fx, fy).unwrap_or((fx, fy));
            let mut ddx = (fx2 - fx) * mv_l;
            let mut ddy = (fy2 - fy) * mv_l;
            let len = (ddx * ddx + ddy * ddy).sqrt();
            if len > min_len {
            } else if len > 1e-8 {
                let k = min_len / len;
                ddx *= k;
                ddy *= k;
            } else {
                ddx = min_len;
                ddy = min_len;
            }
            lines.push(v(fx * 2.0 - 1.0, fy * 2.0 - 1.0, color));
            lines.push(v((fx + ddx) * 2.0 - 1.0, (fy + ddy) * 2.0 - 1.0, color));
        }
    }
    if !lines.is_empty() {
        out.push(Draw {
            prim: Prim::Lines,
            blend: Blend::Alpha,
            textured: false,
            verts: lines,
        });
    }
}
