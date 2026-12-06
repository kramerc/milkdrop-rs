//! Audio capture: listing devices, choosing a source, and the cpal stream that feeds the ring.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

/// Stereo samples shared between the audio thread and the renderer.
pub type Ring = Arc<Mutex<VecDeque<[f32; 2]>>>;
pub const RING_LEN: usize = 4096;

pub fn new_ring() -> Ring {
    Arc::new(Mutex::new(VecDeque::with_capacity(RING_LEN + 1024)))
}

/// On Windows (WASAPI) an output device can be opened as an input stream: loopback capture.
pub const LOOPBACK: bool = cfg!(target_os = "windows");

/// What to capture. Device ids are cpal `DeviceId`s in their `Display` form, which cpal keeps
/// stable across runs, so they can be saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// Loopback of whatever the system default output is.
    DefaultOutput,
    DefaultInput,
    /// Loopback of a specific output device.
    Output(String),
    Input(String),
}

impl Source {
    pub fn platform_default() -> Self {
        if LOOPBACK {
            Source::DefaultOutput
        } else {
            Source::DefaultInput
        }
    }

    pub fn is_output(&self) -> bool {
        matches!(self, Source::DefaultOutput | Source::Output(_))
    }

    /// The default device of the same direction, used when a specific device goes away.
    pub fn fallback(&self) -> Self {
        if self.is_output() {
            Source::DefaultOutput
        } else {
            Source::DefaultInput
        }
    }

    /// `output:default`, `input:default`, `output:<id>` or `input:<id>`.
    pub fn to_ini(&self) -> String {
        match self {
            Source::DefaultOutput => "output:default".into(),
            Source::DefaultInput => "input:default".into(),
            Source::Output(id) => format!("output:{id}"),
            Source::Input(id) => format!("input:{id}"),
        }
    }

    pub fn from_ini(s: &str) -> Option<Self> {
        // A device id is always "host:device", so it can never be the bare word "default".
        let (kind, rest) = s.trim().split_once(':')?;
        let output = match kind {
            "output" => true,
            "input" => false,
            _ => return None,
        };
        Some(match (output, rest) {
            (_, "") => return None,
            (true, "default") => Source::DefaultOutput,
            (false, "default") => Source::DefaultInput,
            (true, id) => Source::Output(id.into()),
            (false, id) => Source::Input(id.into()),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceEntry {
    pub label: String,
    pub source: Source,
}

fn device_name(d: &cpal::Device) -> String {
    d.description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "unknown device".into())
}

/// Every source that can be captured: outputs first (loopback platforms only), then inputs,
/// each group led by its system default.
pub fn list_devices() -> Vec<DeviceEntry> {
    let host = cpal::default_host();
    let mut v = Vec::new();
    let default_label = |what: &str, d: Option<cpal::Device>| match d {
        Some(d) => format!("Default {what} ({})", device_name(&d)),
        None => format!("Default {what}"),
    };
    if LOOPBACK {
        v.push(DeviceEntry {
            label: default_label("output", host.default_output_device()),
            source: Source::DefaultOutput,
        });
        if let Ok(devs) = host.output_devices() {
            for d in devs {
                if let Ok(id) = d.id() {
                    v.push(DeviceEntry {
                        label: device_name(&d),
                        source: Source::Output(id.to_string()),
                    });
                }
            }
        }
    }
    v.push(DeviceEntry {
        label: default_label("input", host.default_input_device()),
        source: Source::DefaultInput,
    });
    if let Ok(devs) = host.input_devices() {
        for d in devs {
            if let Ok(id) = d.id() {
                v.push(DeviceEntry {
                    label: device_name(&d),
                    source: Source::Input(id.to_string()),
                });
            }
        }
    }
    number_duplicates(&mut v);
    v
}

/// Endpoints often share a name (several HDMI outputs on one monitor); number them so the
/// menu can tell them apart: "DELL S2721QS", "DELL S2721QS #2", ...
fn number_duplicates(entries: &mut [DeviceEntry]) {
    let labels: Vec<String> = entries.iter().map(|e| e.label.clone()).collect();
    for (i, e) in entries.iter_mut().enumerate() {
        let n = labels[..i].iter().filter(|l| **l == labels[i]).count();
        if n > 0 {
            e.label = format!("{} #{}", labels[i], n + 1);
        }
    }
}

/// Find a device for `--device`: an exact source (`output:default`) or device id first, then a
/// case-insensitive name match, preferring a specific device over a "Default …" entry.
pub fn find_device<'a>(entries: &'a [DeviceEntry], query: &str) -> Option<&'a DeviceEntry> {
    let q = query.trim();
    let is_default =
        |e: &DeviceEntry| matches!(e.source, Source::DefaultOutput | Source::DefaultInput);
    let exact = entries.iter().find(|e| {
        e.source.to_ini() == q
            || matches!(&e.source, Source::Output(id) | Source::Input(id) if id == q)
    });
    let ql = q.to_lowercase();
    let named = |e: &&DeviceEntry| !ql.is_empty() && e.label.to_lowercase().contains(&ql);
    exact
        .or_else(|| entries.iter().filter(|e| !is_default(e)).find(named))
        .or_else(|| entries.iter().filter(|e| is_default(e)).find(named))
}

fn resolve(
    host: &cpal::Host,
    source: &Source,
) -> Result<(cpal::Device, cpal::SupportedStreamConfig), String> {
    let output = source.is_output();
    if output && !LOOPBACK {
        return Err("output loopback is not supported on this platform".into());
    }
    let device = match source {
        Source::DefaultOutput => host
            .default_output_device()
            .ok_or("no default output device")?,
        Source::DefaultInput => host
            .default_input_device()
            .ok_or("no default input device")?,
        Source::Output(id) | Source::Input(id) => {
            let id: cpal::DeviceId = id.parse().map_err(|e: cpal::Error| e.to_string())?;
            host.device_by_id(&id).ok_or("device not found")?
        }
    };
    let config = if output {
        device.default_output_config()
    } else {
        device.default_input_config()
    }
    .map_err(|e| e.to_string())?;
    Ok((device, config))
}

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

/// A running capture stream. Dropping it stops the stream.
pub struct Capture {
    _stream: cpal::Stream,
    pub source: Source,
    pub label: String,
    lost: Arc<AtomicBool>,
}

impl Capture {
    pub fn open(ring: &Ring, source: &Source) -> Result<Capture, String> {
        let host = cpal::default_host();
        let (device, config) = resolve(&host, source)?;
        let name = device_name(&device);
        let label = match source {
            Source::DefaultOutput => format!("Default output ({name})"),
            Source::DefaultInput => format!("Default input ({name})"),
            _ => name,
        };
        let channels = config.channels() as usize;
        let format = config.sample_format();
        let cfg = config.config();
        log::info!(
            "audio: {} {label:?}, {channels} ch, {format:?}",
            if source.is_output() {
                "loopback of"
            } else {
                "input"
            },
        );
        let lost = Arc::new(AtomicBool::new(false));
        let err = {
            let lost = lost.clone();
            move |e: cpal::Error| {
                log::warn!("audio stream: {e}");
                if matches!(e.kind(), cpal::ErrorKind::DeviceNotAvailable) {
                    lost.store(true, Ordering::Relaxed);
                }
            }
        };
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
            other => return Err(format!("unsupported sample format {other:?}")),
        }
        .map_err(|e| format!("could not open audio stream: {e}"))?;
        // Drop the previous source's samples so they aren't drawn again.
        if let Ok(mut r) = ring.lock() {
            r.clear();
        }
        stream
            .play()
            .map_err(|e| format!("could not start audio: {e}"))?;
        Ok(Capture {
            _stream: stream,
            source: source.clone(),
            label,
            lost,
        })
    }

    /// The device went away (unplugged or disabled); the stream delivers nothing more.
    pub fn lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_ini_round_trip() {
        for s in [
            Source::DefaultOutput,
            Source::DefaultInput,
            Source::Output("wasapi:{0.0.0.00000000}.{abc}".into()),
            Source::Input("alsa:hw:0,0".into()),
        ] {
            assert_eq!(Source::from_ini(&s.to_ini()), Some(s));
        }
        for bad in ["", "output", "output:", "speaker:default", "default"] {
            assert_eq!(Source::from_ini(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn frames_mono_stereo_and_trim() {
        let ring = new_ring();
        push_frames::<f32>(&ring, &[0.5, -0.5], 1);
        assert_eq!(
            ring.lock().unwrap().iter().copied().collect::<Vec<_>>(),
            [[0.5, 0.5], [-0.5, -0.5]]
        );
        ring.lock().unwrap().clear();
        // channels beyond the first two are ignored
        push_frames::<f32>(&ring, &[0.1, 0.2, 0.9, 0.3, 0.4, 0.9], 3);
        assert_eq!(
            ring.lock().unwrap().iter().copied().collect::<Vec<_>>(),
            [[0.1, 0.2], [0.3, 0.4]]
        );
        push_frames::<f32>(&ring, &vec![0.0; RING_LEN * 4], 2);
        assert_eq!(ring.lock().unwrap().len(), RING_LEN);
    }

    #[test]
    fn duplicate_labels_are_numbered() {
        let mut v: Vec<DeviceEntry> = ["A", "B", "A", "A"]
            .iter()
            .enumerate()
            .map(|(i, l)| DeviceEntry {
                label: (*l).into(),
                source: Source::Input(format!("x:{i}")),
            })
            .collect();
        number_duplicates(&mut v);
        let labels: Vec<&str> = v.iter().map(|e| e.label.as_str()).collect();
        assert_eq!(labels, ["A", "B", "A #2", "A #3"]);
    }

    #[test]
    fn find_device_by_id_and_name() {
        let e = |label: &str, source: Source| DeviceEntry {
            label: label.into(),
            source,
        };
        let entries = [
            e("Default output (Speakers)", Source::DefaultOutput),
            e("Speakers", Source::Output("wasapi:spk".into())),
            e("USB DAC", Source::Output("wasapi:usb".into())),
            e("Default input (Mic)", Source::DefaultInput),
            e("Mic", Source::Input("wasapi:mic".into())),
        ];
        let find = |q| find_device(&entries, q).map(|d| d.label.as_str());
        assert_eq!(find("wasapi:usb"), Some("USB DAC"));
        assert_eq!(find("input:wasapi:mic"), Some("Mic"));
        assert_eq!(find("output:default"), Some("Default output (Speakers)"));
        assert_eq!(find("speak"), Some("Speakers"));
        assert_eq!(find("usb dac"), Some("USB DAC"));
        assert_eq!(find("default in"), Some("Default input (Mic)"));
        assert_eq!(find("nonsense"), None);
        assert_eq!(find(""), None);
    }
}
