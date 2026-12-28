//! Now playing, from Windows' media controls (SMTC). Runs on its own thread and only wakes on media events.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionMediaProperties as Props,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::core::Result;

use crate::state::{Event, MediaInfo, Notifier};

pub enum Cmd {
    Refresh,
    Sessions,
    Toggle,
    Next,
    Prev,
    Seek(f64),
}

pub struct Media {
    tx: Sender<Cmd>,
}

impl Media {
    pub fn start(out: Notifier) -> Media {
        let (tx, rx) = mpsc::channel();
        let tx2 = tx.clone();
        std::thread::spawn(move || {
            if let Err(e) = run(rx, tx2, out) {
                crate::util::log(&format!("media: {e}"));
            }
        });
        Media { tx }
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

struct Sub {
    session: Session,
    tokens: [i64; 3],
}

fn handler<S: windows::core::RuntimeType + 'static, A: windows::core::RuntimeType + 'static>(
    tx: &Sender<Cmd>,
    make: fn() -> Cmd,
) -> TypedEventHandler<S, A> {
    let tx = tx.clone();
    TypedEventHandler::new(move |_, _| {
        let _ = tx.send(make());
        Ok(())
    })
}

fn run(rx: Receiver<Cmd>, tx: Sender<Cmd>, out: Notifier) -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mgr = Manager::RequestAsync()?.join()?;
    mgr.CurrentSessionChanged(&handler(&tx, || Cmd::Sessions))?;
    mgr.SessionsChanged(&handler(&tx, || Cmd::Sessions))?;

    let mut subs: Vec<Sub> = Vec::new();
    let mut chosen: Option<Session> = None;
    let mut art_key = String::new();
    let mut art: Option<Arc<Vec<u8>>> = None;
    let mut art_id = 0u64;
    let _ = tx.send(Cmd::Sessions);

    while let Ok(first) = rx.recv() {
        // Players fire bursts of events: handle commands, then refresh once.
        let mut cmds = vec![first];
        while let Ok(c) = rx.try_recv() {
            cmds.push(c);
        }
        let mut refresh = false;
        for cmd in cmds {
            match cmd {
                Cmd::Sessions => {
                    for s in subs.drain(..) {
                        let _ = s.session.RemoveMediaPropertiesChanged(s.tokens[0]);
                        let _ = s.session.RemovePlaybackInfoChanged(s.tokens[1]);
                        let _ = s.session.RemoveTimelinePropertiesChanged(s.tokens[2]);
                    }
                    if let Ok(list) = mgr.GetSessions() {
                        for session in list {
                            let a = session.MediaPropertiesChanged(&handler(&tx, || Cmd::Refresh)).unwrap_or_default();
                            let b = session.PlaybackInfoChanged(&handler(&tx, || Cmd::Refresh)).unwrap_or_default();
                            let c = session.TimelinePropertiesChanged(&handler(&tx, || Cmd::Refresh)).unwrap_or_default();
                            subs.push(Sub { session, tokens: [a, b, c] });
                        }
                    }
                    refresh = true;
                }
                Cmd::Refresh => refresh = true,
                Cmd::Toggle | Cmd::Next | Cmd::Prev | Cmd::Seek(_) => {
                    if let Some(s) = &chosen {
                        let op = match cmd {
                            Cmd::Toggle => s.TryTogglePlayPauseAsync(),
                            Cmd::Next => s.TrySkipNextAsync(),
                            Cmd::Prev => s.TrySkipPreviousAsync(),
                            Cmd::Seek(sec) => {
                                let start = s.GetTimelineProperties().and_then(|t| t.StartTime()).map(|t| t.Duration).unwrap_or(0);
                                s.TryChangePlaybackPositionAsync(start + (sec.max(0.0) * 1e7) as i64)
                            }
                            _ => unreachable!(),
                        };
                        if let Ok(op) = op {
                            let _ = op.join();
                        }
                    }
                    refresh = true;
                }
            }
        }
        if !refresh {
            continue;
        }

        // Prefer a session that is playing; otherwise the one Windows calls current.
        let playing = subs.iter().map(|s| &s.session).find(|s| is_playing(s)).cloned();
        chosen = playing.or_else(|| mgr.GetCurrentSession().ok());
        let Some(session) = chosen.clone() else {
            art_key.clear();
            art = None;
            out.send(Event::Media(None));
            continue;
        };
        match read(&session) {
            Ok((mut info, props)) => {
                let key = format!("{}\u{1}{}\u{1}{}", info.title, info.artist, info.app);
                if key != art_key || art.is_none() {
                    // Some players publish the picture a moment after the title: retry on the next event.
                    match thumbnail(&props) {
                        Ok(bytes) => {
                            art = Some(Arc::new(bytes));
                            art_key = key;
                            art_id += 1;
                        }
                        Err(_) => {
                            if key != art_key {
                                art = None;
                                art_id += 1;
                            }
                        }
                    }
                }
                info.art = art.clone();
                info.art_id = art_id;
                if info.title.is_empty() && info.artist.is_empty() {
                    out.send(Event::Media(None));
                } else {
                    out.send(Event::Media(Some(info)));
                }
            }
            Err(_) => out.send(Event::Media(None)),
        }
    }
    Ok(())
}

fn is_playing(s: &Session) -> bool {
    s.GetPlaybackInfo().and_then(|p| p.PlaybackStatus()).is_ok_and(|st| st == Status::Playing)
}

fn read(session: &Session) -> Result<(MediaInfo, Props)> {
    let props = session.TryGetMediaPropertiesAsync()?.join()?;
    let playing = is_playing(session);
    let app = session.SourceAppUserModelId().map(|h| h.to_string_lossy()).unwrap_or_default();
    let (mut position, mut duration) = (0.0, 0.0);
    if let Ok(tl) = session.GetTimelineProperties() {
        let start = tl.StartTime().map(|t| t.Duration).unwrap_or(0) as f64 / 1e7;
        duration = tl.EndTime().map(|t| t.Duration).unwrap_or(0) as f64 / 1e7 - start;
        position = tl.Position().map(|t| t.Duration).unwrap_or(0) as f64 / 1e7 - start;
        if playing {
            // Position was sampled at LastUpdatedTime; move it forward to now.
            if let Ok(updated) = tl.LastUpdatedTime().map(|t| t.UniversalTime) {
                let now = unsafe { GetSystemTimeAsFileTime() };
                let now = ((now.dwHighDateTime as i64) << 32) | now.dwLowDateTime as i64;
                let gap = (now - updated) as f64 / 1e7;
                if updated > 0 && gap > 0.0 && gap < 6.0 * 3600.0 {
                    position += gap;
                }
            }
        }
    }
    let info = MediaInfo {
        title: props.Title().map(|h| h.to_string_lossy()).unwrap_or_default(),
        artist: props.Artist().map(|h| h.to_string_lossy()).unwrap_or_default(),
        app,
        playing,
        position: position.max(0.0),
        duration: duration.max(0.0),
        at: Instant::now(),
        art: None,
        art_id: 0,
    };
    Ok((info, props))
}

fn thumbnail(props: &Props) -> Result<Vec<u8>> {
    let stream = props.Thumbnail()?.OpenReadAsync()?.join()?;
    let size = stream.Size()? as u32;
    if size == 0 || size > 16_000_000 {
        return Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL));
    }
    let reader = DataReader::CreateDataReader(&stream)?;
    reader.LoadAsync(size)?.join()?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf)?;
    Ok(buf)
}
