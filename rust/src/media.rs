//! What is playing, from the system's media sessions: the same source as Windows' own media controls. A thread of its
//! own asks, as some players take their time to answer.

use crate::log;
use crate::shell::{self, Icon};
use crate::when;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, SystemTime};
use windows::Foundation::{EventRegistrationToken, TypedEventHandler};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::core::{Error, HRESULT, Result};

/// The art on the dock, in pixels.
const ART: i32 = 96;
/// Larger pictures are left out.
const ART_MOST: u64 = 32 * 1024 * 1024;
/// Spotify answers this while it changes tracks.
const NOT_READY: HRESULT = HRESULT(0x8007_0015_u32 as i32);
const RETRIES: usize = 3;
const RETRY_WAIT: Duration = Duration::from_millis(300);
const TICKS: f64 = 10_000_000.0;

pub struct Art {
    pub small: Icon,
    /// The picture's file, for a larger one.
    file: Vec<u8>,
}

impl Art {
    fn new(file: Vec<u8>) -> Result<Self> {
        let small = shell::decode(&file, ART)?;
        Ok(Self { small, file })
    }

    /// As a square of so many pixels.
    pub fn large(&self, size: i32) -> Result<Icon> {
        shell::decode(&self.file, size)
    }
}

/// Where the player is in its track, in ticks as it gave them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Line {
    start: i64,
    end: i64,
    position: i64,
    updated: i64,
    rate: f64,
    pub playing: bool,
    pub can_seek: bool,
}

impl Line {
    /// Seconds played and in all; none without a length. Players tell their place rarely, so it runs on from there.
    pub fn now(&self) -> Option<(f64, f64)> {
        self.at(when::in_windows(SystemTime::now()))
    }

    fn at(&self, now: i64) -> Option<(f64, f64)> {
        let length = self.end - self.start;
        if length <= 0 {
            return None;
        }
        let mut at = self.position - self.start;
        if self.playing && self.updated > 0 {
            at += ((now - self.updated).max(0) as f64 * self.rate) as i64;
        }
        let at = at.clamp(0, length);
        Some((at as f64 / TICKS, length as f64 / TICKS))
    }

    /// Goes on from this share of the track, and returns the place to ask the player for.
    pub fn jump(&mut self, share: f32) -> i64 {
        self.position = self.start + ((self.end - self.start) as f64 * share as f64) as i64;
        self.updated = when::in_windows(SystemTime::now());
        self.position
    }
}

#[derive(Clone)]
pub struct Track {
    /// The app that plays, as the system knows it.
    pub app: String,
    pub title: String,
    pub artist: String,
    pub art: Option<Arc<Art>>,
    pub can_previous: bool,
    pub can_next: bool,
    pub line: Line,
}

impl Track {
    /// For checks.
    pub fn sample() -> Self {
        let minutes = |m: i64| m * 60 * TICKS as i64;
        Self {
            app: "MSEdge".into(),
            title: "Blue Notes in the Rain at Midnight".into(),
            artist: "The Quiet Trio".into(),
            art: None,
            can_previous: false,
            can_next: true,
            line: Line {
                end: minutes(4),
                position: minutes(1),
                playing: true,
                can_seek: true,
                ..Default::default()
            },
        }
    }

    pub fn label(&self) -> String {
        if self.artist.is_empty() {
            self.title.clone()
        } else {
            format!("{} — {}", self.title, self.artist)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Toggle,
    Next,
    Previous,
    /// To a place in the track, as `Line::jump` gives it.
    Seek(i64),
}

enum Order {
    /// Another session is the current one.
    Session,
    Track,
    Playback,
    Do(Command),
    End,
}

/// Ends its thread when it is dropped.
pub struct Player {
    orders: Sender<Order>,
    pub found: Receiver<Option<Track>>,
}

impl Player {
    /// `notify` runs on that thread when `found` has something new: none when nothing plays.
    pub fn start(notify: impl Fn() + Send + 'static) -> Self {
        let (orders, heard) = channel();
        let (tell, found) = channel();
        let events = orders.clone();
        std::thread::spawn(move || {
            let tell = |track| {
                // Nobody takes it while the dock ends.
                if tell.send(track).is_ok() {
                    notify();
                }
            };
            if let Err(e) = follow(&heard, events, tell) {
                log::warn(format!("media sessions are unavailable: {e}"));
            }
        });
        Self { orders, found }
    }

    pub fn act(&self, command: Command) {
        self.tell(Order::Do(command));
    }

    /// Reads where the player is.
    pub fn look(&self) {
        self.tell(Order::Playback);
    }

    fn tell(&self, order: Order) {
        if self.orders.send(order).is_err() {
            log::debug("the media thread has ended");
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.tell(Order::End);
    }
}

/// A session whose changes are heard.
struct Watched {
    session: Session,
    properties: EventRegistrationToken,
    playback: EventRegistrationToken,
}

impl Watched {
    fn new(session: Session, events: &Sender<Order>) -> Result<Self> {
        let tell = events.clone();
        let properties = session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
            // Nobody listens once the player is dropped.
            let _ = tell.send(Order::Track);
            Ok(())
        }))?;
        let tell = events.clone();
        let playback = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tell.send(Order::Playback);
            Ok(())
        }))?;
        Ok(Self {
            session,
            properties,
            playback,
        })
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        let ended = self
            .session
            .RemoveMediaPropertiesChanged(self.properties)
            .and_then(|()| self.session.RemovePlaybackInfoChanged(self.playback));
        if let Err(e) = ended {
            log::debug(format!("a media session is already gone: {e}"));
        }
    }
}

fn follow(
    orders: &Receiver<Order>,
    events: Sender<Order>,
    tell: impl Fn(Option<Track>),
) -> Result<()> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let manager = Manager::RequestAsync()?.get()?;
    let changed = events.clone();
    let token = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        let _ = changed.send(Order::Session);
        Ok(())
    }))?;
    let mut watched: Option<Watched> = None;
    let mut track: Option<Track> = None;
    let mut next = Some(Order::Session);
    'all: while let Some(order) = next.take() {
        // Many changes come at once; the strongest of them covers the others.
        let (mut session, mut properties) = (false, false);
        let mut commands = Vec::new();
        for order in std::iter::once(order).chain(orders.try_iter()) {
            match order {
                Order::Session => session = true,
                Order::Track => properties = true,
                Order::Playback => {}
                Order::Do(what) => commands.push(what),
                Order::End => break 'all,
            }
        }
        if session {
            watched = None;
            // An error means that there is none.
            if let Ok(session) = manager.GetCurrentSession() {
                // A player that quits just now refuses; the next one is heard of again.
                watched = Watched::new(session, &events)
                    .inspect_err(|e| log::warn(format!("listening to a player failed: {e}")))
                    .ok();
            }
        }
        if let Some(w) = &watched {
            for command in commands {
                run(&w.session, command);
            }
            if session || properties || track.is_none() {
                match read(&w.session) {
                    Ok(read) => track = Some(read),
                    Err(e) => log::warn(format!("reading what plays failed: {e}")),
                }
            }
            if let Some(track) = &mut track
                && let Err(e) = read_playback(&w.session, track)
            {
                log::debug(format!("reading how it plays failed: {e}"));
            }
        } else {
            track = None;
        }
        tell(track.clone());
        next = orders.recv().ok();
    }
    manager.RemoveCurrentSessionChanged(token)
}

fn run(session: &Session, command: Command) {
    let run = || {
        match command {
            Command::Toggle => session.TryTogglePlayPauseAsync()?,
            Command::Next => session.TrySkipNextAsync()?,
            Command::Previous => session.TrySkipPreviousAsync()?,
            Command::Seek(to) => session.TryChangePlaybackPositionAsync(to)?,
        }
        .get()
    };
    match run() {
        Ok(true) => {}
        Ok(false) => log::debug(format!("the player refused {command:?}")),
        Err(e) => log::warn(format!("{command:?} failed: {e}")),
    }
}

fn read(session: &Session) -> Result<Track> {
    let mut tries = 0;
    let about = loop {
        match session.TryGetMediaPropertiesAsync().and_then(|p| p.get()) {
            Err(e) if e.code() == NOT_READY && tries < RETRIES => {
                tries += 1;
                std::thread::sleep(RETRY_WAIT);
            }
            about => break about?,
        }
    };
    let text = |text: Result<windows::core::HSTRING>| text.unwrap_or_default().to_string_lossy();
    let (title, artist) = (text(about.Title()), text(about.Artist()));
    let picture = || {
        // An error means that there is none.
        let Ok(picture) = about.Thumbnail() else {
            return Ok(None);
        };
        let stream = picture.OpenReadAsync()?.get()?;
        let size = stream.Size()?;
        if size == 0 || size > ART_MOST {
            return Ok(None);
        }
        let reader = DataReader::CreateDataReader(&stream)?;
        let loaded = reader.LoadAsync(size as u32)?.get()?;
        let mut file = vec![0u8; loaded as usize];
        reader.ReadBytes(&mut file)?;
        Art::new(file).map(|art| Some(Arc::new(art)))
    };
    let art: Result<_> = picture();
    Ok(Track {
        app: session.SourceAppUserModelId()?.to_string_lossy(),
        title: if title.is_empty() {
            "알 수 없는 제목".into()
        } else {
            title
        },
        artist: if artist.is_empty() {
            text(about.AlbumArtist())
        } else {
            artist
        },
        art: art
            .inspect_err(|e: &Error| log::debug(format!("no art: {e}")))
            .unwrap_or_default(),
        can_previous: true,
        can_next: true,
        line: Line::default(),
    })
}

fn read_playback(session: &Session, track: &mut Track) -> Result<()> {
    let playback = session.GetPlaybackInfo()?;
    let controls = playback.Controls()?;
    track.can_previous = controls.IsPreviousEnabled()?;
    track.can_next = controls.IsNextEnabled()?;
    let line = session.GetTimelineProperties()?;
    track.line = Line {
        start: line.StartTime()?.Duration,
        end: line.EndTime()?.Duration,
        position: line.Position()?.Duration,
        updated: line.LastUpdatedTime()?.UniversalTime,
        rate: playback
            .PlaybackRate()
            .and_then(|r| r.Value())
            .unwrap_or(1.0),
        playing: playback.PlaybackStatus()? == Status::Playing,
        can_seek: controls.IsPlaybackPositionEnabled()?,
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_place_runs_on_while_it_plays() {
        let s = |seconds: i64| seconds * TICKS as i64;
        let line = Line {
            start: s(5),
            end: s(105),
            position: s(15),
            updated: s(1000),
            rate: 2.0,
            playing: true,
            can_seek: true,
        };
        assert_eq!(line.at(s(1010)), Some((30.0, 100.0)));
        assert_eq!(line.at(s(9000)), Some((100.0, 100.0)));
        let paused = Line {
            playing: false,
            ..line
        };
        assert_eq!(paused.at(s(1010)), Some((10.0, 100.0)));
        let mut jumped = paused;
        assert_eq!(jumped.jump(0.5), s(55));
        assert_eq!(jumped.now(), Some((50.0, 100.0)));
        assert_eq!(Line::default().at(0), None);
    }
}
