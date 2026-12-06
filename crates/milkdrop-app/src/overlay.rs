//! On-screen text (help screen, preset name, FPS, song title/time, notifications), drawn over
//! the visualizer the way MilkDrop's `MyRenderUI` does: corner-anchored lines with a drop
//! shadow. Glyphs are rasterized with `ab_glyph` into an R8 atlas and drawn as quads.

use std::borrow::Cow;
use std::collections::HashMap;

use ab_glyph::{Font, FontRef, GlyphId, ScaleFont};

const FONT_BYTES: &[u8] = include_bytes!("../../../assets/fonts/Arimo.ttf");
const ATLAS: u32 = 1024;
/// Padding around a panel's text, in points (`PLAYLIST_INNER_MARGIN`, defines.h:204).
const PANEL_PAD: f32 = 4.0;
/// `DrawDarkTranslucentBox` color outside desktop mode (0xD0000000, pluginshell.cpp).
const PANEL_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 208.0 / 255.0];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Corner {
    UpperLeft,
    UpperRight,
    LowerLeft,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Vertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [f32; 4],
}

#[derive(Clone, Copy)]
struct GlyphEntry {
    /// Atlas rect in pixels, or `None` for blank glyphs (space).
    rect: Option<[u32; 4]>,
    /// Offset of the bitmap's top-left from the pen position on the baseline.
    offset: [f32; 2],
}

/// A dark box behind a run of queued lines, `lines[start..end]`.
struct Panel {
    start: usize,
    end: usize,
}

/// One line of text queued for this frame.
struct Line {
    /// Text segments with their x offset (in pixels) from the line start.
    segments: Vec<(f32, String)>,
    size: f32,
    color: [f32; 4],
    corner: Corner,
}

pub struct Overlay {
    font: FontRef<'static>,
    atlas: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    pipeline: wgpu::RenderPipeline,
    vbuf: wgpu::Buffer,
    glyphs: HashMap<(GlyphId, u32), GlyphEntry>,
    shelf: (u32, u32, u32), // x, y, row height
    lines: Vec<Line>,
    panels: Vec<Panel>,
    verts: Vec<Vertex>,
    /// UI scale (window DPI factor).
    pub scale: f32,
}

const WGSL: &str = r#"
struct VIn { @location(0) pos: vec2<f32>, @location(1) uv: vec2<f32>, @location(2) color: vec4<f32> }
struct VOut { @builtin(position) p: vec4<f32>, @location(0) uv: vec2<f32>, @location(1) color: vec4<f32> }
@group(0) @binding(0) var t: texture_2d<f32>;
@group(0) @binding(1) var s: sampler;
@vertex fn vs(v: VIn) -> VOut {
    var o: VOut;
    o.p = vec4<f32>(v.pos, 0.0, 1.0);
    o.uv = v.uv;
    o.color = v.color;
    return o;
}
@fragment fn fs(i: VOut) -> @location(0) vec4<f32> {
    let a = textureSampleLevel(t, s, i.uv, 0.0).r;
    return vec4<f32>(i.color.rgb, i.color.a * a);
}
"#;

impl Overlay {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let font = FontRef::try_from_slice(FONT_BYTES).expect("bundled font");
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("text atlas"),
            size: wgpu::Extent3d {
                width: ATLAS,
                height: ATLAS,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let atlas_view = atlas.create_view(&Default::default());
        // Texel (0,0) is left out of glyph packing (the shelf starts at 1,1); make it opaque so
        // panels can draw solid quads through the text pipeline.
        Self::write_white_texel(queue, &atlas);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("text"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("text"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&atlas_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("text"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("text"),
            source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(WGSL)),
        });
        let attrs = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("text"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attrs,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let vbuf = Self::make_vbuf(device, 1 << 16);
        Overlay {
            font,
            atlas,
            bind_group,
            pipeline,
            vbuf,
            glyphs: HashMap::new(),
            shelf: (1, 1, 0),
            lines: Vec::new(),
            panels: Vec::new(),
            verts: Vec::new(),
            scale: 1.0,
        }
    }

    fn write_white_texel(queue: &wgpu::Queue, atlas: &wgpu::Texture) {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: atlas,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(1),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
    }

    fn make_vbuf(device: &wgpu::Device, bytes: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("text vertices"),
            size: bytes,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Queue a line of text in a corner. `size` is in points at 1x scale.
    pub fn text(&mut self, corner: Corner, size: f32, color: [f32; 4], text: &str) {
        self.columns(corner, size, color, &[(0.0, text)]);
    }

    /// Queue a line made of columns; each column's x is in ems from the line start.
    pub fn columns(&mut self, corner: Corner, size: f32, color: [f32; 4], cols: &[(f32, &str)]) {
        let px = size * self.scale;
        self.lines.push(Line {
            segments: cols
                .iter()
                .map(|(x, s)| (x * px, (*s).to_owned()))
                .collect(),
            size: px,
            color,
            corner,
        });
    }

    /// Vertical gap, as a fraction of a line of the given size.
    pub fn gap(&mut self, corner: Corner, size: f32) {
        self.columns(corner, size, [0.0; 4], &[]);
    }

    /// Start a dark translucent box (`DrawDarkTranslucentBox`) behind the lines queued until
    /// `end_panel`. Panels are laid out in the upper corners only.
    pub fn begin_panel(&mut self) {
        let n = self.lines.len();
        self.panels.push(Panel { start: n, end: n });
    }

    pub fn end_panel(&mut self) {
        if let Some(p) = self.panels.last_mut() {
            p.end = self.lines.len();
        }
    }

    /// Height of one line of `px` pixels.
    fn line_height(&self, px: f32) -> f32 {
        let f = self.font.as_scaled(px);
        (f.ascent() - f.descent() + f.line_gap()).ceil()
    }

    fn margin(&self) -> f32 {
        (6.0 * self.scale).round()
    }

    /// How many lines of `size` points fit inside a panel placed below the upper-left lines
    /// queued so far and above the lower-left ones, on a screen `screen_h` pixels tall
    /// (`lines_available` in `MyRenderUI`).
    pub fn lines_fit(&self, size: f32, screen_h: u32) -> usize {
        let used: f32 = self
            .lines
            .iter()
            .filter(|l| l.corner != Corner::UpperRight)
            .map(|l| self.line_height(l.size))
            .sum();
        let pads = 2.0 * (PANEL_PAD * self.scale).round();
        let free = screen_h as f32 - 2.0 * self.margin() - used - pads;
        (free / self.line_height(size * self.scale)).max(0.0) as usize
    }

    fn line_width(&self, size: f32, s: &str) -> f32 {
        let f = self.font.as_scaled(size);
        let mut w = 0.0;
        let mut prev: Option<GlyphId> = None;
        for c in s.chars() {
            let id = f.glyph_id(c);
            if let Some(p) = prev {
                w += f.kern(p, id);
            }
            w += f.h_advance(id);
            prev = Some(id);
        }
        w
    }

    fn glyph(&mut self, queue: &wgpu::Queue, id: GlyphId, size: f32) -> Option<GlyphEntry> {
        let key = (id, (size * 4.0) as u32);
        if let Some(e) = self.glyphs.get(&key) {
            return Some(*e);
        }
        let glyph = id.with_scale_and_position(size, ab_glyph::point(0.0, 0.0));
        let entry = match self.font.outline_glyph(glyph) {
            None => GlyphEntry {
                rect: None,
                offset: [0.0, 0.0],
            },
            Some(og) => {
                let b = og.px_bounds();
                let (w, h) = (b.width().ceil() as u32, b.height().ceil() as u32);
                if w == 0 || h == 0 {
                    GlyphEntry {
                        rect: None,
                        offset: [0.0, 0.0],
                    }
                } else {
                    // shelf packing; on overflow, start over (cached glyphs are re-rasterized)
                    let (mut x, mut y, mut row) = self.shelf;
                    if x + w + 1 > ATLAS {
                        x = 1;
                        y += row + 1;
                        row = 0;
                    }
                    if y + h + 1 > ATLAS {
                        self.glyphs.clear();
                        self.shelf = (1, 1, 0);
                        return None;
                    }
                    let mut data = vec![0u8; (w * h) as usize];
                    og.draw(|gx, gy, c| {
                        if gx < w && gy < h {
                            data[(gy * w + gx) as usize] = (c.clamp(0.0, 1.0) * 255.0) as u8;
                        }
                    });
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &self.atlas,
                            mip_level: 0,
                            origin: wgpu::Origin3d { x, y, z: 0 },
                            aspect: wgpu::TextureAspect::All,
                        },
                        &data,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(w),
                            rows_per_image: Some(h),
                        },
                        wgpu::Extent3d {
                            width: w,
                            height: h,
                            depth_or_array_layers: 1,
                        },
                    );
                    self.shelf = (x + w + 1, y, row.max(h));
                    GlyphEntry {
                        rect: Some([x, y, w, h]),
                        offset: [b.min.x, b.min.y],
                    }
                }
            }
        };
        self.glyphs.insert(key, entry);
        Some(entry)
    }

    /// A solid rectangle (pixel coordinates), drawn with the opaque texel at (0,0).
    fn emit_quad(&mut self, [x0, y0, x1, y1]: [f32; 4], color: [f32; 4], (sw, sh): (f32, f32)) {
        let to_ndc = |px: f32, py: f32| [px / sw * 2.0 - 1.0, 1.0 - py / sh * 2.0];
        let uv = [0.5 / ATLAS as f32; 2];
        let v = |p: [f32; 2]| Vertex { pos: p, uv, color };
        let (a, b, c, d) = (
            v(to_ndc(x0, y0)),
            v(to_ndc(x1, y0)),
            v(to_ndc(x1, y1)),
            v(to_ndc(x0, y1)),
        );
        self.verts.extend_from_slice(&[a, b, c, a, c, d]);
    }

    fn emit_text(
        &mut self,
        queue: &wgpu::Queue,
        (x0, baseline): (f32, f32),
        size: f32,
        color: [f32; 4],
        s: &str,
        screen: (f32, f32),
    ) {
        let (sw, sh) = screen;
        let mut x = x0;
        let mut prev: Option<GlyphId> = None;
        for c in s.chars() {
            let (id, adv, kern) = {
                let f = self.font.as_scaled(size);
                let id = f.glyph_id(c);
                (id, f.h_advance(id), prev.map_or(0.0, |p| f.kern(p, id)))
            };
            x += kern;
            let Some(g) = self.glyph(queue, id, size) else {
                return;
            };
            if let Some([ax, ay, w, h]) = g.rect {
                let px0 = (x + g.offset[0]).round();
                let py0 = (baseline + g.offset[1]).round();
                let (px1, py1) = (px0 + w as f32, py0 + h as f32);
                let to_ndc = |px: f32, py: f32| [px / sw * 2.0 - 1.0, 1.0 - py / sh * 2.0];
                let inv = 1.0 / ATLAS as f32;
                let (u0, v0, u1, v1) = (
                    ax as f32 * inv,
                    ay as f32 * inv,
                    (ax + w) as f32 * inv,
                    (ay + h) as f32 * inv,
                );
                let v = |p: [f32; 2], uv: [f32; 2]| Vertex { pos: p, uv, color };
                let (a, b, cc, d) = (
                    v(to_ndc(px0, py0), [u0, v0]),
                    v(to_ndc(px1, py0), [u1, v0]),
                    v(to_ndc(px1, py1), [u1, v1]),
                    v(to_ndc(px0, py1), [u0, v1]),
                );
                self.verts.extend_from_slice(&[a, b, cc, a, cc, d]);
            }
            x += adv;
            prev = Some(id);
        }
    }

    /// Lay out the queued lines and draw them onto `target` (`width`x`height` pixels).
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) {
        let lines = std::mem::take(&mut self.lines);
        let panels = std::mem::take(&mut self.panels);
        if lines.is_empty() {
            return;
        }
        let screen = (width as f32, height as f32);
        let margin = self.margin();
        let pad = (PANEL_PAD * self.scale).round();
        let (mut y_ul, mut y_ur, mut y_ll) = (margin, margin, screen.1 - margin);
        self.verts.clear();
        // Pass 1: place every line (x, top, width, height). Lower-left lines stack upward,
        // so they are placed last-first.
        let mut place = vec![(0.0f32, 0.0f32, 0.0f32, 0.0f32); lines.len()];
        let ll = (0..lines.len())
            .filter(|&i| lines[i].corner == Corner::LowerLeft)
            .rev();
        let others = (0..lines.len()).filter(|&i| lines[i].corner != Corner::LowerLeft);
        for i in others.chain(ll) {
            let l = &lines[i];
            let line_h = self.line_height(l.size);
            let w = l
                .segments
                .iter()
                .map(|(dx, s)| dx + self.line_width(l.size, s))
                .fold(0.0, f32::max);
            let starts = panels.iter().any(|p| p.start == i && p.end > i);
            let ends = panels.iter().any(|p| p.end == i + 1 && p.start <= i);
            let (x, top) = match l.corner {
                Corner::UpperLeft | Corner::UpperRight => {
                    let y = if l.corner == Corner::UpperLeft {
                        &mut y_ul
                    } else {
                        &mut y_ur
                    };
                    if starts {
                        *y += pad;
                    }
                    let t = *y;
                    *y += line_h;
                    if ends {
                        *y += pad;
                    }
                    let full: String = l.segments.iter().map(|(_, s)| s.as_str()).collect();
                    let x = if l.corner == Corner::UpperLeft {
                        margin + if in_panel(&panels, i) { pad } else { 0.0 }
                    } else {
                        screen.0 - margin - self.line_width(l.size, &full)
                    };
                    (x, t)
                }
                Corner::LowerLeft => {
                    y_ll -= line_h;
                    (margin, y_ll)
                }
            };
            place[i] = (x, top, w, line_h);
        }
        // Pass 2: panel boxes, behind the text.
        for p in &panels {
            if p.start >= p.end {
                continue;
            }
            let rows = &place[p.start..p.end];
            let x0 = rows.iter().map(|r| r.0).fold(f32::MAX, f32::min) - pad;
            let x1 = rows.iter().map(|r| r.0 + r.2).fold(0.0, f32::max) + pad;
            let y0 = rows[0].1 - pad;
            let y1 = rows.iter().map(|r| r.1 + r.3).fold(0.0, f32::max) + pad;
            self.emit_quad([x0, y0, x1, y1], PANEL_COLOR, screen);
        }
        // Pass 3: text with its drop shadow.
        for (l, &(x, top, _, _)) in lines.iter().zip(&place) {
            if l.color[3] <= 0.0 {
                continue;
            }
            let ascent = self.font.as_scaled(l.size).ascent();
            let shadow = (l.size / 14.0).max(1.0).round();
            let baseline = (top + ascent).round();
            for (dx, s) in &l.segments {
                let sc = [0.0, 0.0, 0.0, l.color[3]];
                self.emit_text(
                    queue,
                    (x + dx + shadow, baseline + shadow),
                    l.size,
                    sc,
                    s,
                    screen,
                );
                self.emit_text(queue, (x + dx, baseline), l.size, l.color, s, screen);
            }
        }
        if self.verts.is_empty() {
            return;
        }
        let bytes = (self.verts.len() * std::mem::size_of::<Vertex>()) as u64;
        if bytes > self.vbuf.size() {
            self.vbuf = Self::make_vbuf(device, bytes.next_power_of_two());
        }
        queue.write_buffer(&self.vbuf, 0, bytemuck::cast_slice(&self.verts));
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("text"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rp.set_pipeline(&self.pipeline);
            rp.set_bind_group(0, &self.bind_group, &[]);
            rp.set_vertex_buffer(0, self.vbuf.slice(..bytes));
            rp.draw(0..self.verts.len() as u32, 0..1);
        }
        queue.submit([enc.finish()]);
    }
}

fn in_panel(panels: &[Panel], i: usize) -> bool {
    panels.iter().any(|p| (p.start..p.end).contains(&i))
}
