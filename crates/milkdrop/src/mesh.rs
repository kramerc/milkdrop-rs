//! The warp mesh (`m_verts`/`m_vertinfo`), the per-vertex UV computation
//! (`ComputeGridAlphaValues`), preset blend patterns (`RandomizeBlendPattern`) and the
//! composite grid (`m_comp_verts`).
//!
//! D3D9's half-texel offsets are left out because wgpu samples at pixel centers.

use eel::Globals;

use crate::runtime::{Motion, Runtime};

/// Vertex layout shared with `shader-xlat`'s vertex shader.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MeshVertex {
    pub pos: [f32; 3],
    pub color: [f32; 4],
    pub uv: [f32; 4],
    pub rad_ang: [f32; 2],
}

pub struct Mesh {
    pub gx: usize,
    pub gy: usize,
    pub aspect_x: f32,
    pub aspect_y: f32,
    /// Clip-space x, y per grid point (row-major from the bottom row).
    pub xy: Vec<[f32; 2]>,
    pub rad: Vec<f32>,
    pub ang: Vec<f32>,
    /// Blend pattern: alpha = clamp(a * progress + c).
    pub blend_a: Vec<f32>,
    pub blend_c: Vec<f32>,
    /// Current warped UVs and blend alpha.
    pub uv: Vec<[f32; 2]>,
    pub alpha: Vec<f32>,
}

impl Mesh {
    pub fn new(gx: usize, gy: usize, aspect_x: f32, aspect_y: f32) -> Self {
        let n = (gx + 1) * (gy + 1);
        let mut m = Mesh {
            gx,
            gy,
            aspect_x,
            aspect_y,
            xy: Vec::with_capacity(n),
            rad: Vec::with_capacity(n),
            ang: Vec::with_capacity(n),
            blend_a: vec![1.0; n],
            blend_c: vec![0.0; n],
            uv: vec![[0.0; 2]; n],
            alpha: vec![1.0; n],
        };
        for y in 0..=gy {
            for x in 0..=gx {
                let px = x as f32 / gx as f32 * 2.0 - 1.0;
                let py = y as f32 / gy as f32 * 2.0 - 1.0;
                m.xy.push([px, py]);
                m.rad
                    .push(((px * aspect_x).powi(2) + (py * aspect_y).powi(2)).sqrt());
                let ang = if y == gy / 2 && x == gx / 2 {
                    0.0
                } else {
                    (py * aspect_y).atan2(px * aspect_x)
                };
                m.ang.push(ang);
                m.uv.push([0.0; 2]);
            }
        }
        m.uv.truncate(n);
        m
    }

    pub fn randomize_blend_pattern(&mut self, rng: &mut impl FnMut() -> f32) {
        let (gx, gy) = (self.gx, self.gy);
        let mixtype = 1 + ((rng() * 3.0) as i32).min(2);
        match mixtype {
            1 => {
                let ang = rng() * 6.28;
                let (vx, vy) = (ang.cos(), ang.sin());
                let band = 0.1 + 0.2 * rng();
                let inv = 1.0 / band;
                for y in 0..=gy {
                    let fy = y as f32 / gy as f32 * self.aspect_y;
                    for x in 0..=gx {
                        let fx = x as f32 / gx as f32 * self.aspect_x;
                        let t = (fx - 0.5) * vx + (fy - 0.5) * vy + 0.5;
                        let t = (t - 0.5) / 2f32.sqrt() + 0.5;
                        let n = y * (gx + 1) + x;
                        self.blend_a[n] = inv * (1.0 + band);
                        self.blend_c[n] = -inv + inv * t;
                    }
                }
            }
            2 => {
                let band = 0.12 + 0.13 * rng();
                let inv = 1.0 / band;
                let w = gx + 1;
                let c = &mut self.blend_c;
                c[0] = rng();
                c[gx] = rng();
                c[gy * w] = rng();
                c[gy * w + gx] = rng();
                gen_plasma(
                    c,
                    w,
                    (self.aspect_x, self.aspect_y),
                    0,
                    gx,
                    0,
                    gy,
                    0.25,
                    rng,
                );
                let (mut lo, mut hi) = (c[0], c[0]);
                for &v in c.iter() {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
                let mult = 1.0 / (hi - lo).max(1e-6);
                for n in 0..c.len() {
                    let t = (c[n] - lo) * mult;
                    self.blend_a[n] = inv * (1.0 + band);
                    c[n] = -inv + inv * t;
                }
            }
            _ => {
                let band = 0.02 + 0.14 * rng() + 0.34 * rng();
                let inv = 1.0 / band;
                let inside_out = rng() < 0.5;
                for y in 0..=gy {
                    let dy = (y as f32 / gy as f32 - 0.5) * self.aspect_y;
                    for x in 0..=gx {
                        let dx = (x as f32 / gx as f32 - 0.5) * self.aspect_x;
                        let mut t = (dx * dx + dy * dy).sqrt() * 1.41421;
                        if inside_out {
                            t = 1.0 - t;
                        }
                        let n = y * (gx + 1) + x;
                        self.blend_a[n] = inv * (1.0 + band);
                        self.blend_c[n] = -inv + inv * t;
                    }
                }
            }
        }
    }

    /// `ComputeGridAlphaValues`: run per-vertex code and compute warped UVs. `old` is the
    /// preset being blended away from (with its base motion), if any.
    #[allow(clippy::too_many_arguments)]
    pub fn compute(
        &mut self,
        time: f32,
        new: (&mut Runtime, &Motion),
        old: Option<(&mut Runtime, &Motion)>,
        blend_progress: f32,
        g: &mut Globals,
    ) {
        let (new_rt, new_m) = new;
        let p = &new_rt.preset.params;
        let warp_time = time * p.warp_anim_speed;
        let warp_scale_inv = 1.0 / p.warp_scale;
        let f = [
            11.68 + 4.0 * (warp_time * 1.413 + 10.0).cos(),
            8.77 + 3.0 * (warp_time * 1.113 + 7.0).cos(),
            10.54 + 3.0 * (warp_time * 1.233 + 3.0).cos(),
            11.49 + 4.0 * (warp_time * 0.933 + 5.0).cos(),
        ];
        let blending = old.is_some();
        let mut reps: Vec<(&mut Runtime, &Motion)> = vec![(new_rt, new_m)];
        if let Some(o) = old {
            reps.push(o);
        }
        for (rep, (rt, base)) in reps.into_iter().enumerate() {
            let per_vertex = rt.has_per_vertex();
            for n in 0..self.xy.len() {
                let [x, y] = self.xy[n];
                let m = if per_vertex {
                    rt.run_per_vertex(
                        base,
                        x * 0.5 * self.aspect_x + 0.5,
                        y * -0.5 * self.aspect_y + 0.5,
                        self.rad[n],
                        self.ang[n],
                        g,
                    )
                } else {
                    *base
                };
                let zoom2 = m.zoom.powf(m.zoomexp.powf(self.rad[n] * 2.0 - 1.0));
                let zinv = 1.0 / zoom2;
                let mut u = x * self.aspect_x * 0.5 * zinv + 0.5;
                let mut v = -y * self.aspect_y * 0.5 * zinv + 0.5;
                u = (u - m.cx) / m.sx + m.cx;
                v = (v - m.cy) / m.sy + m.cy;
                let w = m.warp * 0.0035;
                u += w * (warp_time * 0.333 + warp_scale_inv * (x * f[0] - y * f[3])).sin();
                v += w * (warp_time * 0.375 - warp_scale_inv * (x * f[2] + y * f[1])).cos();
                u += w * (warp_time * 0.753 - warp_scale_inv * (x * f[1] - y * f[2])).cos();
                v += w * (warp_time * 0.825 + warp_scale_inv * (x * f[0] + y * f[3])).sin();
                let (u2, v2) = (u - m.cx, v - m.cy);
                let (s, c) = m.rot.sin_cos();
                u = u2 * c - v2 * s + m.cx;
                v = u2 * s + v2 * c + m.cy;
                u -= m.dx;
                v -= m.dy;
                u = (u - 0.5) / self.aspect_x + 0.5;
                v = (v - 0.5) / self.aspect_y + 0.5;
                if rep == 0 {
                    self.uv[n] = [u, v];
                    self.alpha[n] = 1.0;
                } else {
                    let mix2 = (self.blend_a[n] * blend_progress + self.blend_c[n]).clamp(0.0, 1.0);
                    let [ou, ov] = self.uv[n];
                    self.uv[n] = [ou * mix2 + u * (1.0 - mix2), ov * mix2 + v * (1.0 - mix2)];
                    self.alpha[n] = mix2;
                }
            }
        }
        if !blending {
            self.alpha.fill(1.0);
        }
    }

    /// Triangle list for the warp pass, with the `ang` seam fix of `WarpedBlit_Shaders`
    /// (the two halves get -pi / +pi on the left half of the middle row).
    pub fn warp_vertices(&self, out: &mut Vec<MeshVertex>) {
        out.clear();
        let (gx, gy) = (self.gx, self.gy);
        let w = gx + 1;
        let vert = |n: usize, ang_fix: Option<f32>| {
            let [x, y] = self.xy[n];
            let mut ang = self.ang[n];
            if let Some(a) = ang_fix
                && n / w == gy / 2
                && n % w < gx / 2
            {
                ang = a;
            }
            MeshVertex {
                pos: [x, y, 0.0],
                color: [1.0, 1.0, 1.0, self.alpha[n]],
                uv: [self.uv[n][0], self.uv[n][1], x * 0.5 + 0.5, -y * 0.5 + 0.5],
                rad_ang: [self.rad[n], ang],
            }
        };
        for half in 0..2 {
            let fix = if half == 0 {
                -std::f32::consts::PI
            } else {
                std::f32::consts::PI
            };
            let (y0, y1) = if half == 0 { (0, gy / 2) } else { (gy / 2, gy) };
            for y in y0..y1 {
                for x in 0..gx {
                    let a = y * w + x;
                    let b = a + 1;
                    let c = a + w;
                    let d = c + 1;
                    for n in [a, b, d, a, d, c] {
                        out.push(vert(n, Some(fix)));
                    }
                }
            }
        }
    }

    /// Bilinear sample of the warped UVs (`ReversePropagatePoint`), for motion vectors.
    pub fn reverse_propagate(&self, fx: f32, fy: f32) -> Option<(f32, f32)> {
        let (gx, gy) = (self.gx as f32, self.gy as f32);
        let y0 = (fy * gy) as i32;
        let x0 = (fx * gx) as i32;
        let dy = fy * gy - y0 as f32;
        let dx = fx * gx - x0 as f32;
        if x0 < 0 || y0 < 0 || x0 + 1 > self.gx as i32 || y0 + 1 > self.gy as i32 {
            return None;
        }
        let w = self.gx + 1;
        let idx = |x: i32, y: i32| y as usize * w + x as usize;
        let s = |i: usize| self.uv[i];
        let (a, b, c, d) = (
            s(idx(x0, y0)),
            s(idx(x0 + 1, y0)),
            s(idx(x0, y0 + 1)),
            s(idx(x0 + 1, y0 + 1)),
        );
        let lerp2 = |k: usize| {
            a[k] * (1.0 - dx) * (1.0 - dy)
                + b[k] * dx * (1.0 - dy)
                + c[k] * (1.0 - dx) * dy
                + d[k] * dx * dy
        };
        Some((lerp2(0), 1.0 - lerp2(1)))
    }

    /// Bilinear blend alpha at composite-grid position (x, y in 0..1, y up).
    pub fn alpha_at(&self, x: f32, y: f32) -> f32 {
        let x = (x * (self.gx as f32 + 1.0)).clamp(0.0, self.gx as f32 - 1.0);
        let y = (y * (self.gy as f32 + 1.0)).clamp(0.0, self.gy as f32 - 1.0);
        let (nx, ny) = (x as usize, y as usize);
        let (dx, dy) = (x - nx as f32, y - ny as f32);
        let w = self.gx + 1;
        let a = |xx: usize, yy: usize| self.alpha[yy * w + xx];
        a(nx, ny) * (1.0 - dx) * (1.0 - dy)
            + a(nx + 1, ny) * dx * (1.0 - dy)
            + a(nx, ny + 1) * (1.0 - dx) * dy
            + a(nx + 1, ny + 1) * dx * dy
    }
}

#[allow(clippy::too_many_arguments)]
fn gen_plasma(
    c: &mut [f32],
    w: usize,
    aspect: (f32, f32),
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
    dt: f32,
    rng: &mut impl FnMut() -> f32,
) {
    let midx = (x0 + x1) / 2;
    let midy = (y0 + y1) / 2;
    let t00 = c[y0 * w + x0];
    let t01 = c[y0 * w + x1];
    let t10 = c[y1 * w + x0];
    let t11 = c[y1 * w + x1];
    if y1 - y0 >= 2 {
        if x0 == 0 {
            c[midy * w + x0] = 0.5 * (t00 + t10) + (rng() * 2.0 - 1.0) * dt * aspect.1;
        }
        c[midy * w + x1] = 0.5 * (t01 + t11) + (rng() * 2.0 - 1.0) * dt * aspect.1;
    }
    if x1 - x0 >= 2 {
        if y0 == 0 {
            c[y0 * w + midx] = 0.5 * (t00 + t01) + (rng() * 2.0 - 1.0) * dt * aspect.0;
        }
        c[y1 * w + midx] = 0.5 * (t10 + t11) + (rng() * 2.0 - 1.0) * dt * aspect.0;
    }
    if y1 - y0 >= 2 && x1 - x0 >= 2 {
        let t00 = c[midy * w + x0];
        let t01 = c[midy * w + x1];
        let t10 = c[y0 * w + midx];
        let t11 = c[y1 * w + midx];
        c[midy * w + midx] = 0.25 * (t10 + t11 + t00 + t01) + (rng() * 2.0 - 1.0) * dt;
        gen_plasma(c, w, aspect, x0, midx, y0, midy, dt * 0.5, rng);
        gen_plasma(c, w, aspect, midx, x1, y0, midy, dt * 0.5, rng);
        gen_plasma(c, w, aspect, x0, midx, midy, y1, dt * 0.5, rng);
        gen_plasma(c, w, aspect, midx, x1, midy, y1, dt * 0.5, rng);
    }
}

pub const FCGSX: usize = 32;
pub const FCGSY: usize = 24;

fn squish_to_center(x: f32, e: f32) -> f32 {
    if x > 0.5 {
        (x * 2.0 - 1.0).powf(e) * 0.5 + 0.5
    } else {
        (1.0 - (1.0 - x * 2.0).powf(e)) * 0.5
    }
}

/// The composite grid: positions, UVs, rad/ang (with the original's seam fix-ups) and the
/// triangle index order that keeps `ang` interpolation sane.
pub struct CompGrid {
    pub verts: Vec<MeshVertex>,
    pub indices: Vec<u32>,
}

impl CompGrid {
    pub fn new(aspect_x: f32, aspect_y: f32) -> Self {
        use std::f32::consts::PI;
        let mut verts = Vec::with_capacity(FCGSX * FCGSY);
        let (hx, hy) = (FCGSX / 2, FCGSY / 2);
        for j in 0..FCGSY {
            let j2 = j - j / hy;
            let v = squish_to_center(j2 as f32 / (FCGSY - 2) as f32, 3.0);
            let sy = -(v * 2.0 - 1.0);
            for i in 0..FCGSX {
                let i2 = i - i / hx;
                let u = squish_to_center(i2 as f32 / (FCGSX - 2) as f32, 3.0);
                let sx = u * 2.0 - 1.0;
                let px = (u * 2.0 - 1.0) * aspect_x;
                let py = (v * 2.0 - 1.0) * aspect_y;
                let rad =
                    (px * px + py * py).sqrt() / (aspect_x * aspect_x + aspect_y * aspect_y).sqrt();
                let mut ang = py.atan2(px);
                if ang < 0.0 {
                    ang += 6.283_185_3;
                }
                if i == hx - 1 {
                    ang = PI
                        * if j < hy - 1 {
                            1.5
                        } else if j == hy - 1 {
                            1.25
                        } else if j == hy {
                            0.75
                        } else {
                            0.5
                        };
                } else if i == hx {
                    ang = PI
                        * if j < hy - 1 {
                            1.5
                        } else if j == hy - 1 {
                            1.75
                        } else if j == hy {
                            0.25
                        } else {
                            0.5
                        };
                } else if j == hy - 1 {
                    ang = PI
                        * if i < hx - 1 {
                            1.0
                        } else if i == hx - 1 {
                            1.25
                        } else if i == hx {
                            1.75
                        } else {
                            2.0
                        };
                } else if j == hy {
                    ang = PI
                        * if i < hx - 1 {
                            1.0
                        } else if i == hx - 1 {
                            0.75
                        } else if i == hx {
                            0.25
                        } else {
                            0.0
                        };
                }
                verts.push(MeshVertex {
                    pos: [sx, sy, 0.0],
                    color: [1.0; 4],
                    uv: [u, v, u, v],
                    rad_ang: [rad, ang],
                });
            }
        }
        let mut indices = Vec::new();
        let w = FCGSX as u32;
        for y in 0..FCGSY - 1 {
            if y == hy - 1 {
                continue;
            }
            for x in 0..FCGSX - 1 {
                if x == hx - 1 {
                    continue;
                }
                let left = x < hx;
                let top = y < hy;
                let center4 = (x == hx || x == hx - 1) && (y == hy || y == hy - 1);
                let (x, y) = (x as u32, y as u32);
                if (left as u32 + top as u32 + center4 as u32) % 2 == 1 {
                    indices.extend([y * w + x, y * w + x + 1, (y + 1) * w + x + 1]);
                    indices.extend([(y + 1) * w + x + 1, (y + 1) * w + x, y * w + x]);
                } else {
                    indices.extend([(y + 1) * w + x, y * w + x, y * w + x + 1]);
                    indices.extend([y * w + x + 1, (y + 1) * w + x + 1, (y + 1) * w + x]);
                }
            }
        }
        CompGrid { verts, indices }
    }
}
