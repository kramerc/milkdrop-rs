//! `milkdrop`: a standalone MilkDrop 2 visualizer.
//!
//! Captures system audio (loopback of the default output device where the platform allows,
//! otherwise the default input), renders presets from a directory with the `milkdrop` engine,
//! and switches presets on a timer or by keyboard.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Window, WindowId};

const USAGE: &str = "\
usage: milkdrop [OPTIONS] [PRESET_DIR | PRESET.milk]

options:
  --textures DIR     extra directory searched for preset textures (repeatable)
  --input            capture the default input device instead of output loopback
  --sequential       play presets in order instead of shuffling
  --duration SECS    seconds between automatic preset changes (default 16)
  --blend SECS       blend time between presets (default 2.7)
  --hard-cuts        enable beat-triggered hard cuts
  -h, --help         show this help

keys:
  n / space          next preset (blend)        p / backspace   previous preset
  h                  hard cut to next preset    r               toggle shuffle
  l                  lock / unlock current preset
  f / alt+enter      toggle fullscreen          esc / q         quit
";

struct Options {
    path: Option<PathBuf>,
    textures: Vec<PathBuf>,
    use_input: bool,
    shuffle: bool,
    duration: Option<f32>,
    blend: Option<f32>,
    hard_cuts: bool,
}

fn parse_args() -> Options {
    let mut o = Options {
        path: None,
        textures: Vec::new(),
        use_input: false,
        shuffle: true,
        duration: None,
        blend: None,
        hard_cuts: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut num = |name: &str| -> f32 {
            args.next().and_then(|v| v.parse().ok()).unwrap_or_else(|| {
                eprintln!("{name} needs a number\n\n{USAGE}");
                std::process::exit(2)
            })
        };
        match a.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            "--input" => o.use_input = true,
            "--sequential" => o.shuffle = false,
            "--hard-cuts" => o.hard_cuts = true,
            "--duration" => o.duration = Some(num("--duration")),
            "--blend" => o.blend = Some(num("--blend")),
            "--textures" => match args.next() {
                Some(d) => o.textures.push(PathBuf::from(d)),
                None => {
                    eprintln!("--textures needs a directory\n\n{USAGE}");
                    std::process::exit(2);
                }
            },
            s if s.starts_with('-') => {
                eprintln!("unknown option {s}\n\n{USAGE}");
                std::process::exit(2);
            }
            _ => o.path = Some(PathBuf::from(a)),
        }
    }
    o
}

/// Preset directories tried when none is given on the command line.
fn default_preset_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(d) = exe.parent()
    {
        v.push(d.join("presets"));
    }
    v.push(PathBuf::from("presets"));
    if let Ok(appdata) = std::env::var("APPDATA") {
        let a = PathBuf::from(appdata);
        v.push(a.join("WACUP/Plugins/Milkdrop2/presets"));
        v.push(a.join("Winamp/Plugins/Milkdrop2/presets"));
    }
    if let Ok(home) = std::env::var("HOME") {
        let h = PathBuf::from(home);
        v.push(h.join(".local/share/milkdrop/presets"));
        v.push(h.join(".local/share/projectM/presets"));
        v.push(PathBuf::from("/usr/share/projectM/presets"));
    }
    v
}

fn scan_presets(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    for p in entries {
        if p.is_dir() {
            scan_presets(&p, out);
        } else if p
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("milk"))
        {
            out.push(p);
        }
    }
}

/// Stereo samples shared between the audio thread and the renderer.
type Ring = Arc<Mutex<VecDeque<[f32; 2]>>>;
const RING_LEN: usize = 4096;

fn push_frames<T: cpal::Sample>(ring: &Ring, data: &[T], channels: usize)
where
    f32: cpal::FromSample<T>,
{
    let Ok(mut r) = ring.lock() else { return };
    for frame in data.chunks(channels.max(1)) {
        let l: f32 = frame[0].to_sample();
        let rr: f32 = if channels > 1 {
            frame[1].to_sample()
        } else {
            l
        };
        r.push_back([l, rr]);
    }
    while r.len() > RING_LEN {
        r.pop_front();
    }
}

fn start_audio(ring: Ring, use_input: bool) -> Option<cpal::Stream> {
    let host = cpal::default_host();
    // On Windows (WASAPI) an output device can be opened as an input stream: loopback capture.
    let loopback = !use_input && cfg!(target_os = "windows");
    let (device, config) = if loopback {
        let d = host.default_output_device()?;
        let c = d.default_output_config().ok()?;
        (d, c)
    } else {
        let d = host.default_input_device()?;
        let c = d.default_input_config().ok()?;
        (d, c)
    };
    let channels = config.channels() as usize;
    let format = config.sample_format();
    let cfg = config.config();
    log::info!(
        "audio: {} {:?}, {} ch, {:?}",
        if loopback { "loopback of" } else { "input" },
        device
            .description()
            .map(|d| d.to_string())
            .unwrap_or_default(),
        channels,
        format
    );
    let err = |e: cpal::Error| log::warn!("audio stream: {e}");
    macro_rules! build {
        ($t:ty) => {{
            let ring = ring.clone();
            device.build_input_stream::<$t, _, _>(
                cfg,
                move |d: &[$t], _| push_frames(&ring, d, channels),
                err,
                None,
            )
        }};
    }
    let stream = match format {
        cpal::SampleFormat::F32 => build!(f32),
        cpal::SampleFormat::I16 => build!(i16),
        cpal::SampleFormat::U16 => build!(u16),
        cpal::SampleFormat::I32 => build!(i32),
        cpal::SampleFormat::F64 => build!(f64),
        other => {
            log::error!("unsupported sample format {other:?}");
            return None;
        }
    };
    match stream {
        Ok(s) => {
            if let Err(e) = s.play() {
                log::error!("could not start audio: {e}");
                return None;
            }
            Some(s)
        }
        Err(e) => {
            log::error!("could not open audio stream: {e}");
            None
        }
    }
}

struct Gfx {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    queue: wgpu::Queue,
    engine: milkdrop::Engine,
}

struct App {
    opts: Options,
    presets: Vec<PathBuf>,
    history: Vec<usize>,
    hist_pos: usize,
    shuffle: bool,
    locked: bool,
    alt: bool,
    gfx: Option<Gfx>,
    ring: Ring,
    _stream: Option<cpal::Stream>,
    last_frame: Instant,
    rng: u64,
    left: Vec<f32>,
    right: Vec<f32>,
}

impl App {
    fn rand(&mut self) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.rng
    }

    fn load_index(&mut self, idx: usize, blend: f32) -> bool {
        let Some(gfx) = self.gfx.as_mut() else {
            return false;
        };
        let path = &self.presets[idx];
        match milkdrop::Preset::load(path) {
            Ok(p) => {
                log::info!("preset: {}", path.display());
                gfx.window.set_title(&format!("MilkDrop - {}", p.name));
                gfx.engine.load_preset(p, path.parent(), blend);
                true
            }
            Err(e) => {
                log::warn!("could not load {}: {e}", path.display());
                false
            }
        }
    }

    fn next(&mut self, blend: f32) {
        if self.presets.is_empty() {
            return;
        }
        for _ in 0..8 {
            let idx = if self.hist_pos + 1 < self.history.len() {
                self.hist_pos += 1;
                self.history[self.hist_pos]
            } else {
                let cur = self.history.get(self.hist_pos).copied();
                let idx = if self.shuffle && self.presets.len() > 1 {
                    let mut i = (self.rand() % self.presets.len() as u64) as usize;
                    if Some(i) == cur {
                        i = (i + 1) % self.presets.len();
                    }
                    i
                } else {
                    cur.map_or(0, |c| (c + 1) % self.presets.len())
                };
                self.history.push(idx);
                self.hist_pos = self.history.len() - 1;
                idx
            };
            if self.load_index(idx, blend) {
                return;
            }
        }
    }

    fn prev(&mut self, blend: f32) {
        if self.hist_pos > 0 {
            self.hist_pos -= 1;
            let idx = self.history[self.hist_pos];
            self.load_index(idx, blend);
        }
    }

    fn blend_time(&self) -> f32 {
        self.gfx
            .as_ref()
            .map_or(2.7, |g| g.engine.settings().blend_time)
    }

    fn init_gfx(&mut self, event_loop: &ActiveEventLoop) {
        let attrs = Window::default_attributes()
            .with_title("MilkDrop")
            .with_inner_size(winit::dpi::LogicalSize::new(1024, 768));
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let surface = instance
            .create_surface(window.clone())
            .expect("create surface");
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            ..Default::default()
        }))
        .expect("no suitable GPU adapter");
        log::info!("gpu: {:?}", adapter.get_info());
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))
            .expect("request device");
        let size = window.inner_size();
        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .expect("surface not supported by adapter");
        // MilkDrop's colors are authored for a non-sRGB framebuffer.
        let caps = surface.get_capabilities(&adapter);
        if let Some(f) = caps.formats.iter().find(|f| f.remove_srgb_suffix() == **f) {
            config.format = *f;
        }
        config.present_mode = wgpu::PresentMode::AutoVsync;
        surface.configure(&device, &config);

        let mut settings = milkdrop::Settings {
            hard_cuts: self.opts.hard_cuts,
            ..Default::default()
        };
        if let Some(d) = self.opts.duration {
            settings.preset_duration = d;
            settings.preset_duration_rand = 0.0;
        }
        if let Some(b) = self.opts.blend {
            settings.blend_time = b;
        }
        settings
            .texture_dirs
            .extend(self.opts.textures.iter().cloned());
        let mut tex_guess = Vec::new();
        for d in default_preset_dirs() {
            if let Some(parent) = d.parent() {
                tex_guess.push(parent.join("textures"));
            }
        }
        if let Some(p) = &self.opts.path {
            let dir = if p.is_dir() {
                p.clone()
            } else {
                p.parent().map(Path::to_path_buf).unwrap_or_default()
            };
            if let Some(parent) = dir.parent() {
                tex_guess.insert(0, parent.join("textures"));
            }
            tex_guess.insert(0, dir.join("textures"));
        }
        settings
            .texture_dirs
            .extend(tex_guess.into_iter().filter(|d| d.is_dir()));

        let engine = milkdrop::Engine::new(
            device.clone(),
            queue.clone(),
            config.format,
            config.width,
            config.height,
            settings,
        );
        self.gfx = Some(Gfx {
            window,
            surface,
            config,
            device,
            queue,
            engine,
        });
        self.last_frame = Instant::now();
        self.next(0.0);
    }

    fn render(&mut self) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32();
        self.last_frame = now;
        // newest 576 samples
        self.left.clear();
        self.right.clear();
        if let Ok(r) = self.ring.lock() {
            let skip = r.len().saturating_sub(576);
            for s in r.iter().skip(skip) {
                self.left.push(s[0]);
                self.right.push(s[1]);
            }
        }
        while self.left.len() < 576 {
            self.left.insert(0, 0.0);
            self.right.insert(0, 0.0);
        }
        let Some(gfx) = self.gfx.as_mut() else { return };
        let frame = match gfx.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(f)
            | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                gfx.surface.configure(&gfx.device, &gfx.config);
                return;
            }
            other => {
                log::debug!("skipping frame: {other:?}");
                return;
            }
        };
        let view = frame.texture.create_view(&Default::default());
        let req = gfx.engine.render(&self.left, &self.right, dt, &view);
        gfx.window.pre_present_notify();
        gfx.queue.present(frame);
        if let Some(milkdrop::Request::NextPreset { blend }) = req
            && !self.locked
        {
            self.next(blend);
        }
    }

    fn toggle_fullscreen(&self) {
        if let Some(g) = &self.gfx {
            let fs = if g.window.fullscreen().is_some() {
                None
            } else {
                Some(Fullscreen::Borderless(None))
            };
            g.window.set_fullscreen(fs);
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_none() {
            self.init_gfx(event_loop);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(g) = self.gfx.as_mut()
                    && size.width > 0
                    && size.height > 0
                {
                    g.config.width = size.width;
                    g.config.height = size.height;
                    g.surface.configure(&g.device, &g.config);
                    g.engine.resize(size.width, size.height);
                }
            }
            WindowEvent::RedrawRequested => {
                self.render();
                if let Some(g) = &self.gfx {
                    g.window.request_redraw();
                }
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        logical_key,
                        state: ElementState::Pressed,
                        repeat: false,
                        ..
                    },
                ..
            } => {
                let blend = self.blend_time();
                match logical_key {
                    Key::Named(NamedKey::Escape) => event_loop.exit(),
                    Key::Named(NamedKey::Space) => self.next(blend),
                    Key::Named(NamedKey::Backspace) => self.prev(blend),
                    Key::Named(NamedKey::Enter) if self.alt => self.toggle_fullscreen(),
                    Key::Named(NamedKey::F11) => self.toggle_fullscreen(),
                    Key::Character(c) => match c.to_lowercase().as_str() {
                        "n" => self.next(blend),
                        "p" => self.prev(blend),
                        "h" => self.next(0.0),
                        "r" => {
                            self.shuffle = !self.shuffle;
                            log::info!("shuffle: {}", self.shuffle);
                        }
                        "l" => {
                            self.locked = !self.locked;
                            log::info!("preset lock: {}", self.locked);
                        }
                        "f" => self.toggle_fullscreen(),
                        "q" => event_loop.exit(),
                        _ => {}
                    },
                    _ => {}
                }
            }
            WindowEvent::ModifiersChanged(m) => self.alt = m.state().alt_key(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(g) = &self.gfx {
            g.window.request_redraw();
        }
    }
}

fn main() {
    env_logger::Builder::from_env(
        env_logger::Env::default()
            .default_filter_or("info,wgpu_core=warn,wgpu_hal=error,naga=warn"),
    )
    .init();
    let opts = parse_args();

    let mut presets = Vec::new();
    match &opts.path {
        Some(p) if p.is_file() => presets.push(p.clone()),
        Some(p) => scan_presets(p, &mut presets),
        None => {
            for d in default_preset_dirs() {
                scan_presets(&d, &mut presets);
                if !presets.is_empty() {
                    log::info!("presets from {}", d.display());
                    break;
                }
            }
        }
    }
    if presets.is_empty() {
        eprintln!("no .milk presets found; pass a preset directory.\n\n{USAGE}");
        std::process::exit(1);
    }
    log::info!("{} presets", presets.len());

    let ring: Ring = Arc::new(Mutex::new(VecDeque::with_capacity(RING_LEN + 1024)));
    let stream = start_audio(ring.clone(), opts.use_input);
    if stream.is_none() {
        log::warn!("no audio capture; visuals will run without sound");
    }

    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1)
        | 1;
    let shuffle = opts.shuffle;
    let mut app = App {
        opts,
        presets,
        history: Vec::new(),
        hist_pos: 0,
        shuffle,
        locked: false,
        alt: false,
        gfx: None,
        ring,
        _stream: stream,
        last_frame: Instant::now(),
        rng: seed,
        left: Vec::with_capacity(576),
        right: Vec::with_capacity(576),
    };
    let event_loop = EventLoop::new().expect("event loop");
    event_loop.set_control_flow(ControlFlow::Poll);
    event_loop.run_app(&mut app).expect("event loop failed");
}
