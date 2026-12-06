//! "Now playing" info and transport control for the song overlays and Z/X/C/V/B keys.
//!
//! MilkDrop asked Winamp for the song title and position. Standalone, we use the OS media
//! session instead: on Windows, the System Media Transport Controls (SMTC) session of
//! whatever app is playing (WACUP, Spotify, a browser, ...). Elsewhere this is a stub for now.

use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
pub enum Command {
    Previous,
    Play,
    Pause,
    Stop,
    Next,
}

#[derive(Clone, Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
struct Snapshot {
    title: String,
    position: Option<f64>,
    length: Option<f64>,
    playing: bool,
    taken: Instant,
}

#[derive(Clone, Debug, Default)]
pub struct NowPlaying {
    pub title: String,
    /// Seconds into the track, if the player reports it.
    pub position: Option<f64>,
    pub length: Option<f64>,
}

pub struct Media {
    state: Arc<Mutex<Option<Snapshot>>>,
    tx: Option<mpsc::Sender<Command>>,
}

impl Media {
    pub fn start() -> Self {
        let state = Arc::new(Mutex::new(None));
        let tx = platform::spawn(state.clone());
        Media { state, tx }
    }

    pub fn now_playing(&self) -> Option<NowPlaying> {
        let s = self.state.lock().ok()?.clone()?;
        let elapsed = if s.playing {
            s.taken.elapsed().as_secs_f64()
        } else {
            0.0
        };
        let position = s.position.map(|p| {
            let p = p + elapsed;
            s.length.filter(|l| *l > 0.0).map_or(p, |l| p.min(l))
        });
        Some(NowPlaying {
            title: s.title,
            position,
            length: s.length,
        })
    }

    pub fn send(&self, c: Command) -> bool {
        self.tx.as_ref().is_some_and(|tx| tx.send(c).is_ok())
    }
}

/// `m:ss.cc` / `h:mm:ss.cc`, like MilkDrop's song-position display.
pub fn format_time(secs: f64) -> String {
    let cs = (secs.max(0.0) * 100.0) as u64;
    let (h, m, s, c) = (cs / 360_000, cs / 6000 % 60, cs / 100 % 60, cs % 100);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{c:02}")
    } else {
        format!("{m}:{s:02}.{c:02}")
    }
}

/// Track length as `m:ss` / `h:mm:ss`.
pub fn format_len(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

const POLL: Duration = Duration::from_millis(500);

#[cfg(windows)]
mod platform {
    use super::*;
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    };

    /// Windows FILETIME ticks (100 ns since 1601) for "now".
    fn now_ticks() -> i64 {
        let unix = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        (unix.as_secs() as i64 + 11_644_473_600) * 10_000_000 + unix.subsec_nanos() as i64 / 100
    }

    fn snapshot(session: &Session) -> windows::core::Result<Snapshot> {
        let props = session.TryGetMediaPropertiesAsync()?.join()?;
        let title = props.Title()?.to_string_lossy();
        let artist = props.Artist()?.to_string_lossy();
        let title = match (artist.is_empty(), title.is_empty()) {
            (false, false) => format!("{artist} - {title}"),
            (true, _) => title,
            (false, true) => artist,
        };
        let playing = session.GetPlaybackInfo()?.PlaybackStatus()? == Status::Playing;
        let (mut position, mut length) = (None, None);
        if let Ok(tl) = session.GetTimelineProperties() {
            let end = tl.EndTime().map(|t| t.duration).unwrap_or(0);
            let pos = tl.Position().map(|t| t.duration).unwrap_or(0);
            let updated = tl.LastUpdatedTime().map(|t| t.universal_time).unwrap_or(0);
            if end > 0 {
                length = Some(end as f64 / 1e7);
                // players update the timeline sporadically; extrapolate from its timestamp
                let since = if playing && updated > 0 {
                    (now_ticks() - updated).max(0)
                } else {
                    0
                };
                position = Some((pos + since) as f64 / 1e7);
            }
        }
        Ok(Snapshot {
            title,
            position,
            length,
            playing,
            taken: Instant::now(),
        })
    }

    fn command(session: &Session, c: Command) -> windows::core::Result<()> {
        let op = match c {
            Command::Previous => session.TrySkipPreviousAsync()?,
            Command::Play => session.TryPlayAsync()?,
            Command::Pause => session.TryPauseAsync()?,
            Command::Stop => session.TryStopAsync()?,
            Command::Next => session.TrySkipNextAsync()?,
        };
        op.join()?;
        Ok(())
    }

    pub fn spawn(state: Arc<Mutex<Option<Snapshot>>>) -> Option<mpsc::Sender<Command>> {
        let (tx, rx) = mpsc::channel::<Command>();
        std::thread::Builder::new()
            .name("media-session".into())
            .spawn(move || {
                let manager = match Manager::RequestAsync().and_then(|op| op.join()) {
                    Ok(m) => m,
                    Err(e) => {
                        log::warn!("media session unavailable: {e}");
                        return;
                    }
                };
                loop {
                    let session = manager.GetCurrentSession().ok();
                    let snap = session.as_ref().and_then(|s| snapshot(s).ok());
                    if let Ok(mut st) = state.lock() {
                        *st = snap;
                    }
                    match rx.recv_timeout(POLL) {
                        Ok(c) => {
                            if let Some(s) = manager.GetCurrentSession().ok()
                                && let Err(e) = command(&s, c)
                            {
                                log::warn!("media command {c:?} failed: {e}");
                            }
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
            })
            .ok()?;
        Some(tx)
    }
}

#[cfg(not(windows))]
mod platform {
    use super::*;

    pub fn spawn(_state: Arc<Mutex<Option<Snapshot>>>) -> Option<mpsc::Sender<Command>> {
        let _ = POLL;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_formats() {
        assert_eq!(format_time(1670.62), "27:50.62");
        assert_eq!(format_time(3725.5), "1:02:05.50");
        assert_eq!(format_len(245.9), "4:05");
    }
}
