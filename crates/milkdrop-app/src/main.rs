//! `milkdrop`: a standalone MilkDrop 2 visualizer.
//!
//! Captures system audio (by default a loopback of the default output device where the platform
//! allows, otherwise the default input; any device can be chosen with `D` or `--device`),
//! renders presets from a directory with the `milkdrop` engine, and switches presets on a timer
//! or by keyboard.

mod audio;
mod media;
mod overlay;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use audio::{Capture, DeviceEntry, Ring, Source};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalPosition;
use winit::event::{ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};

use overlay::{Corner, Overlay};
use winit::window::{Fullscreen, Window, WindowId};

// Windows defaults for GetDoubleClickTime / SM_CXDOUBLECLK, which the original got through
// CS_DBLCLKS (pluginshell.cpp:443). Asking the OS would need unsafe Win32 calls.
const DOUBLE_CLICK_TIME: Duration = Duration::from_millis(500);
const DOUBLE_CLICK_DIST: f64 = 4.0; // physical pixels, each axis

const USAGE: &str = "\
usage: milkdrop [OPTIONS] [PRESET_DIR | PRESET.milk]

options:
  --textures DIR     extra directory searched for preset textures (repeatable)
  --input            capture the default input device instead of output loopback
  --device NAME|ID   capture this device (a name, or an id from --list-devices)
  --list-devices     list the audio devices that can be captured, then exit
  --sequential       play presets in order instead of shuffling
  --duration SECS    seconds between automatic preset changes (default 16)
  --blend SECS       blend time between presets (default 2.7)
  --hard-cuts        enable beat-triggered hard cuts
  -h, --help         show this help

keys:
  F1                 show/hide help (lists all keys)
  n / space          next preset (blend)        p / backspace   previous preset
  h                  hard cut to next preset    r               toggle shuffle
  l / scroll lock    lock / unlock current preset
  F2 / F3 / F4 / F5  song title / song time / preset name / fps
  z x c v b          media: previous, play, pause, stop, next (Windows)
  d                  choose the audio source (up/down, enter, esc)
  f / alt+enter      toggle fullscreen          esc / q         quit
  double-click       toggle fullscreen
";

struct Options {
    path: Option<PathBuf>,
    textures: Vec<PathBuf>,
    use_input: bool,
    device: Option<String>,
    list_devices: bool,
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
        device: None,
        list_devices: false,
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
            "--list-devices" => o.list_devices = true,
            "--device" => match args.next() {
                Some(d) => o.device = Some(d),
                None => {
                    eprintln!("--device needs a name or id\n\n{USAGE}");
                    std::process::exit(2);
                }
            },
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

/// Which overlays are shown (persisted between runs, like milk2.ini's `bShow*`).
#[derive(Clone, Copy, Debug, Default)]
struct UiFlags {
    help: bool,
    song_title: bool,
    /// 0 = off, 1 = position, 2 = position / length (F3 cycles, as in MilkDrop).
    song_time: u8,
    preset_name: bool,
    fps: bool,
}

fn config_file() -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    };
    base.map(|b| b.join("milkdrop-rs").join("ui.ini"))
}

/// Parse `ui.ini`: the overlay flags and the saved audio source.
fn parse_settings(text: &str) -> (UiFlags, Option<Source>) {
    let mut f = UiFlags::default();
    let mut audio = None;
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        if k == "sAudioSource" {
            audio = Source::from_ini(v);
            continue;
        }
        let v: u8 = v.trim().parse().unwrap_or(0);
        match k {
            "bShowSongTitle" => f.song_title = v != 0,
            "nShowSongTime" => f.song_time = v.min(2),
            "bShowPresetInfo" => f.preset_name = v != 0,
            "bShowFPS" => f.fps = v != 0,
            _ => {}
        }
    }
    (f, audio)
}

fn format_settings(ui: &UiFlags, audio: Option<&Source>) -> String {
    let mut text = format!(
        "bShowSongTitle={}
nShowSongTime={}
bShowPresetInfo={}
bShowFPS={}
",
        u8::from(ui.song_title),
        ui.song_time,
        u8::from(ui.preset_name),
        u8::from(ui.fps)
    );
    if let Some(a) = audio {
        text.push_str(&format!(
            "sAudioSource={}
",
            a.to_ini()
        ));
    }
    text
}

fn load_settings() -> (UiFlags, Option<Source>) {
    config_file()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| parse_settings(&t))
        .unwrap_or_default()
}

fn save_settings(ui: &UiFlags, audio: Option<&Source>) {
    let Some(path) = config_file() else { return };
    let ok = path
        .parent()
        .is_some_and(|d| std::fs::create_dir_all(d).is_ok())
        && std::fs::write(&path, format_settings(ui, audio)).is_ok();
    if !ok {
        log::debug!("could not save {}", path.display());
    }
}

/// Help screen lines: (key column, description). Indented keys start with two spaces;
/// an empty key and description is a blank line, a key alone is a heading.
const HELP: &[(&str, &str)] = &[
    ("ESC", "exit help/fullscreen, quit"),
    ("ALT+ENTER / F", "toggle fullscreen"),
    ("DOUBLE-CLICK", "toggle fullscreen"),
    ("D", "choose audio source"),
    ("", ""),
    ("PRESET BROWSING:", ""),
    ("  SPACE / N", "soft cut to next preset"),
    ("  H", "hard cut to next preset"),
    ("  BACKSPACE / P", "go back to previous preset"),
    ("  SCROLL LOCK / L", "[un]lock current preset"),
    ("  R", "toggle random/sequential preset order"),
    ("", ""),
    ("INFO DISPLAY KEYS:", ""),
    ("  F1  help", "F4  preset name"),
    ("  F2  song", "F5  frames per sec"),
    ("  F3  time", ""),
    ("", ""),
    ("PLAYBACK:", ""),
    ("  Z,X,C,V,B", "prev, play, pause, stop, next"),
];

const HELP_SIZE: f32 = 14.0;
const DECORATIVE_SIZE: f32 = 22.0;
const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];
const NOTICE_SECS: f32 = 2.5;

struct Gfx {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    queue: wgpu::Queue,
    engine: milkdrop::Engine,
    overlay: Overlay,
}

/// The audio source menu (`D`): every capturable device, with a cursor.
struct DeviceMenu {
    entries: Vec<DeviceEntry>,
    cursor: usize,
}

struct App {
    opts: Options,
    presets: Vec<PathBuf>,
    history: Vec<usize>,
    hist_pos: usize,
    shuffle: bool,
    locked: bool,
    alt: bool,
    ui: UiFlags,
    notices: Vec<(String, Instant)>,
    media: media::Media,
    gfx: Option<Gfx>,
    ring: Ring,
    capture: Option<Capture>,
    /// The source saved in `ui.ini` (not changed by `--device`, `--input` or a fallback).
    saved_audio: Option<Source>,
    device_menu: Option<DeviceMenu>,
    /// Last cursor position in the window, for double-click detection.
    mouse_pos: PhysicalPosition<f64>,
    /// Time and position of the last left press that may start a double-click.
    last_click: Option<(Instant, PhysicalPosition<f64>)>,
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
                gfx.engine.load_preset(p, path.parent(), blend);
                self.update_title();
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

    fn toggle_lock(&mut self) {
        self.locked = !self.locked;
        self.notify(if self.locked {
            "preset locked"
        } else {
            "preset unlocked"
        });
        self.update_title();
    }

    /// "MilkDrop - <preset>", with " [locked]" while the preset is locked.
    fn update_title(&self) {
        let Some(g) = &self.gfx else { return };
        let name = g.engine.preset_name().unwrap_or_default();
        let lock = if self.locked { " [locked]" } else { "" };
        g.window.set_title(&format!("MilkDrop - {name}{lock}"));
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

        let mut overlay = Overlay::new(&device, config.format);
        overlay.scale = window.scale_factor() as f32;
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
            overlay,
        });
        self.last_frame = Instant::now();
        self.next(0.0);
    }

    fn render(&mut self) {
        self.check_audio_lost();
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
        Self::draw_overlays(
            gfx,
            &self.ui,
            &mut self.notices,
            &self.media,
            self.device_menu.as_ref(),
            self.capture.as_ref().map(|c| &c.source),
        );
        gfx.overlay.render(
            &gfx.device,
            &gfx.queue,
            &view,
            gfx.config.width,
            gfx.config.height,
        );
        gfx.window.pre_present_notify();
        gfx.queue.present(frame);
        if let Some(milkdrop::Request::NextPreset { blend }) = req
            && !self.locked
        {
            self.next(blend);
        }
    }

    /// Queue this frame's text, as MilkDrop's `MyRenderUI` lays it out.
    fn draw_overlays(
        gfx: &mut Gfx,
        ui: &UiFlags,
        notices: &mut Vec<(String, Instant)>,
        media: &media::Media,
        menu: Option<&DeviceMenu>,
        active: Option<&Source>,
    ) {
        let o = &mut gfx.overlay;
        // upper right: preset name, fps, then notifications
        if ui.preset_name
            && let Some(name) = gfx.engine.preset_name()
        {
            o.text(Corner::UpperRight, DECORATIVE_SIZE, WHITE, name);
        }
        if ui.fps {
            o.text(
                Corner::UpperRight,
                DECORATIVE_SIZE,
                WHITE,
                &format!("fps: {:4.2}", gfx.engine.fps()),
            );
        }
        notices.retain(|(_, t)| t.elapsed().as_secs_f32() < NOTICE_SECS);
        for (msg, t) in notices.iter() {
            let left = NOTICE_SECS - t.elapsed().as_secs_f32();
            let a = left.clamp(0.0, 0.5) * 2.0;
            o.text(Corner::UpperRight, DECORATIVE_SIZE, [1.0, 1.0, 1.0, a], msg);
        }
        // lower left: song time above song title
        if ui.song_time > 0 || ui.song_title {
            let np = media.now_playing();
            if ui.song_time > 0
                && let Some(np) = &np
                && let Some(pos) = np.position
            {
                let mut t = media::format_time(pos);
                if ui.song_time == 2
                    && let Some(len) = np.length
                {
                    t = format!("{t} / {}", media::format_len(len));
                }
                o.text(Corner::LowerLeft, DECORATIVE_SIZE, WHITE, &t);
            }
            if ui.song_title
                && let Some(np) = &np
                && !np.title.is_empty()
            {
                o.text(Corner::LowerLeft, DECORATIVE_SIZE, WHITE, &np.title);
            }
        }
        // upper left: audio source menu or help
        if let Some(m) = menu {
            o.text(
                Corner::UpperLeft,
                HELP_SIZE,
                WHITE,
                "AUDIO SOURCE  (Up/Down, Enter, Esc)",
            );
            if m.entries.is_empty() {
                o.gap(Corner::UpperLeft, HELP_SIZE);
                o.text(
                    Corner::UpperLeft,
                    HELP_SIZE,
                    WHITE,
                    "no audio devices found",
                );
            }
            let mut group = None;
            for (i, e) in m.entries.iter().enumerate() {
                let output = e.source.is_output();
                if group != Some(output) {
                    group = Some(output);
                    o.gap(Corner::UpperLeft, HELP_SIZE);
                    let heading = if output {
                        "OUTPUTS (loopback)"
                    } else {
                        "INPUTS"
                    };
                    o.text(Corner::UpperLeft, HELP_SIZE, WHITE, heading);
                }
                let cursor = if i == m.cursor { ">" } else { "" };
                let on = if active == Some(&e.source) { "*" } else { "" };
                o.columns(
                    Corner::UpperLeft,
                    HELP_SIZE,
                    WHITE,
                    &[(0.5, cursor), (1.5, on), (2.5, &e.label)],
                );
            }
        } else if ui.help {
            for (k, d) in HELP {
                if k.is_empty() && d.is_empty() {
                    o.gap(Corner::UpperLeft, HELP_SIZE);
                } else if d.is_empty() {
                    o.text(Corner::UpperLeft, HELP_SIZE, WHITE, k);
                } else {
                    o.columns(Corner::UpperLeft, HELP_SIZE, WHITE, &[(0.0, k), (9.5, d)]);
                }
            }
        }
    }

    fn notify(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        self.notices.retain(|(m, _)| *m != msg);
        self.notices.push((msg, Instant::now()));
    }

    fn toggle_device_menu(&mut self) {
        if self.device_menu.take().is_some() {
            return;
        }
        let entries = audio::list_devices();
        let active = self.capture.as_ref().map(|c| &c.source);
        let cursor = entries
            .iter()
            .position(|e| Some(&e.source) == active)
            .unwrap_or(0);
        self.ui.help = false;
        self.device_menu = Some(DeviceMenu { entries, cursor });
    }

    /// Keys for the open audio menu. Returns false for keys it leaves to the normal handler.
    fn menu_key(&mut self, key: &Key) -> bool {
        let Some(menu) = self.device_menu.as_mut() else {
            return false;
        };
        let n = menu.entries.len().max(1);
        match key {
            Key::Named(NamedKey::ArrowUp) => menu.cursor = (menu.cursor + n - 1) % n,
            Key::Named(NamedKey::ArrowDown) => menu.cursor = (menu.cursor + 1) % n,
            Key::Named(NamedKey::Enter) if !self.alt => {
                let entry = menu.entries.get(menu.cursor).cloned();
                self.device_menu = None;
                if let Some(e) = entry {
                    self.switch_audio(&e);
                }
            }
            Key::Named(NamedKey::Escape) => self.device_menu = None,
            Key::Character(c) if c.eq_ignore_ascii_case("d") => self.device_menu = None,
            _ => return false,
        }
        true
    }

    /// Capture from `entry` and remember it; keeps the current capture if it can't be opened.
    fn switch_audio(&mut self, entry: &DeviceEntry) {
        match Capture::open(&self.ring, &entry.source) {
            Ok(c) => {
                self.capture = Some(c);
                self.saved_audio = Some(entry.source.clone());
                save_settings(&self.ui, self.saved_audio.as_ref());
                self.notify(format!("audio: {}", entry.label));
            }
            Err(e) => {
                log::warn!("audio: {}: {e}", entry.label);
                self.notify(format!("could not open {}: {e}", entry.label));
            }
        }
    }

    /// If the capture device went away, fall back to the default of the same direction.
    fn check_audio_lost(&mut self) {
        let Some(fallback) = self
            .capture
            .as_ref()
            .filter(|c| c.lost())
            .map(|c| c.source.fallback())
        else {
            return;
        };
        self.capture = None;
        match Capture::open(&self.ring, &fallback) {
            Ok(c) => {
                self.notify(format!("audio device lost; using {}", c.label));
                self.capture = Some(c);
            }
            Err(e) => {
                log::warn!("audio: {e}");
                self.notify("audio device lost");
            }
        }
    }

    fn media_key(&mut self, c: media::Command) {
        if !self.media.send(c) {
            self.notify("media control is not available on this platform");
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
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(g) = self.gfx.as_mut() {
                    g.overlay.scale = scale_factor as f32;
                }
            }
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
                let fullscreen = self
                    .gfx
                    .as_ref()
                    .is_some_and(|g| g.window.fullscreen().is_some());
                let ui_before = self.ui;
                match &logical_key {
                    _ if self.menu_key(&logical_key) => {}
                    Key::Named(NamedKey::Escape) => {
                        if self.ui.help {
                            self.ui.help = false;
                        } else if fullscreen {
                            self.toggle_fullscreen();
                        } else {
                            event_loop.exit();
                        }
                    }
                    Key::Named(NamedKey::Space) => self.next(blend),
                    Key::Named(NamedKey::Backspace) => self.prev(blend),
                    Key::Named(NamedKey::Enter) if self.alt => self.toggle_fullscreen(),
                    Key::Named(NamedKey::F11) => self.toggle_fullscreen(),
                    Key::Named(NamedKey::F1) => {
                        self.ui.help = !self.ui.help;
                        if self.ui.help {
                            self.device_menu = None;
                        }
                    }
                    Key::Named(NamedKey::F2) => self.ui.song_title = !self.ui.song_title,
                    Key::Named(NamedKey::F3) => self.ui.song_time = (self.ui.song_time + 1) % 3,
                    Key::Named(NamedKey::F4) => self.ui.preset_name = !self.ui.preset_name,
                    Key::Named(NamedKey::F5) => self.ui.fps = !self.ui.fps,
                    Key::Named(NamedKey::ScrollLock) => self.toggle_lock(),
                    Key::Character(c) => match c.to_lowercase().as_str() {
                        "n" => self.next(blend),
                        "p" => self.prev(blend),
                        "h" => self.next(0.0),
                        "r" => {
                            self.shuffle = !self.shuffle;
                            self.notify(if self.shuffle {
                                "random order"
                            } else {
                                "sequential order"
                            });
                        }
                        "l" => self.toggle_lock(),
                        "f" => self.toggle_fullscreen(),
                        "q" => event_loop.exit(),
                        "z" => self.media_key(media::Command::Previous),
                        "x" => self.media_key(media::Command::Play),
                        "c" => self.media_key(media::Command::Pause),
                        "v" => self.media_key(media::Command::Stop),
                        "b" => self.media_key(media::Command::Next),
                        "d" => self.toggle_device_menu(),
                        _ => {}
                    },
                    _ => {}
                }
                let (a, b) = (ui_before, self.ui);
                if (a.song_title, a.song_time, a.preset_name, a.fps)
                    != (b.song_title, b.song_time, b.preset_name, b.fps)
                {
                    save_settings(&self.ui, self.saved_audio.as_ref());
                }
            }
            WindowEvent::ModifiersChanged(m) => self.alt = m.state().alt_key(),
            WindowEvent::CursorMoved { position, .. } => self.mouse_pos = position,
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                // WM_LBUTTONDBLCLK: double-click toggles fullscreen (pluginshell.cpp:2768)
                let now = Instant::now();
                let p = self.mouse_pos;
                let double = self.last_click.is_some_and(|(t, q)| {
                    now - t <= DOUBLE_CLICK_TIME
                        && (p.x - q.x).abs() <= DOUBLE_CLICK_DIST
                        && (p.y - q.y).abs() <= DOUBLE_CLICK_DIST
                });
                if double {
                    // A third click starts a new pair rather than toggling back.
                    self.last_click = None;
                    self.toggle_fullscreen();
                } else {
                    self.last_click = Some((now, p));
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(g) = &self.gfx {
            g.window.request_redraw();
        }
    }
}

fn print_devices(devices: &[DeviceEntry]) {
    for d in devices {
        println!("{:<40} {}", d.label, d.source.to_ini());
    }
}

fn main() {
    env_logger::Builder::from_env(
        env_logger::Env::default()
            .default_filter_or("info,wgpu_core=warn,wgpu_hal=error,naga=warn"),
    )
    .init();
    let opts = parse_args();
    // Only enumerate devices when needed: some hosts are slow to list them.
    let devices = if opts.list_devices || opts.device.is_some() {
        audio::list_devices()
    } else {
        Vec::new()
    };
    if opts.list_devices {
        print_devices(&devices);
        return;
    }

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

    let (ui, saved_audio) = load_settings();
    let mut notices = Vec::new();
    // --device, then --input, then the saved choice, then the platform default.
    let source = match &opts.device {
        Some(q) => match audio::find_device(&devices, q) {
            Some(d) => d.source.clone(),
            None => {
                eprintln!("no audio device matches {q:?}; available:\n");
                print_devices(&devices);
                std::process::exit(1);
            }
        },
        None if opts.use_input => Source::DefaultInput,
        None => saved_audio.clone().unwrap_or_else(Source::platform_default),
    };
    let ring = audio::new_ring();
    let capture = match Capture::open(&ring, &source) {
        Ok(c) => Some(c),
        Err(e) => {
            log::warn!("audio: {}: {e}", source.to_ini());
            let fallback = Source::platform_default();
            if source == fallback {
                None
            } else {
                // Keep the saved choice: the device may just be unplugged for now.
                let c = Capture::open(&ring, &fallback)
                    .inspect_err(|e| log::warn!("audio: {e}"))
                    .ok();
                if let Some(c) = &c {
                    notices.push((
                        format!("audio device unavailable; using {}", c.label),
                        Instant::now(),
                    ));
                }
                c
            }
        }
    };
    if capture.is_none() {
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
        ui,
        notices,
        media: media::Media::start(),
        gfx: None,
        ring,
        capture,
        saved_audio,
        device_menu: None,
        mouse_pos: PhysicalPosition::new(0.0, 0.0),
        last_click: None,
        last_frame: Instant::now(),
        rng: seed,
        left: Vec::with_capacity(576),
        right: Vec::with_capacity(576),
    };
    let event_loop = EventLoop::new().expect("event loop");
    event_loop.set_control_flow(ControlFlow::Poll);
    event_loop.run_app(&mut app).expect("event loop failed");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip() {
        let ui = UiFlags {
            song_title: true,
            song_time: 2,
            fps: true,
            ..Default::default()
        };
        let audio = Source::Input("wasapi:{mic}".into());
        let (u, a) = parse_settings(&format_settings(&ui, Some(&audio)));
        assert_eq!(
            (u.song_title, u.song_time, u.preset_name, u.fps),
            (true, 2, false, true)
        );
        assert_eq!(a, Some(audio));
        // files written before the audio key still load
        let (u, a) = parse_settings("bShowPresetInfo=1\nnShowSongTime=7\n");
        assert!(u.preset_name);
        assert_eq!(u.song_time, 2);
        assert_eq!(a, None);
    }
}
