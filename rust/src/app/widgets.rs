//! What the widgets read, and what clicks, the wheel and menus do with them.

use super::sheets::Open;
use super::widget_sheets::{AiSheet, AppVolume, MediaSheet, VolumeSheet};
use super::*;
use crate::audio::{self, Speaker, WHEEL_STEP};
use crate::flyout::Slider;
use crate::identity::effective_aumid;
use crate::media::{Command, Player};
use crate::sampler::Sampler;
use crate::system::{self, Battery, Cpu, Memory, Network, Traffic};
use crate::widgets::Widget;
use crate::window::{MEDIA_CHANGED, SPEAKER_CHANGED, VOLUME_CHANGED, WIDGET_READ};
use crate::{ai, mouse};
use std::sync::mpsc::{Receiver, Sender, channel};

/// How often an open flyout looks again: programs do not tell when their sound or place changes.
const MIXER_MS: u32 = 1000;
const TIMELINE_MS: u32 = 500;
const AI_MS: u32 = 5000;

pub enum Read {
    Cpu(i32),
    Memory(Memory),
    Network(Traffic),
    Battery(Option<Battery>),
    Mouse(Option<mouse::Reading>),
    Ai(Box<ai::Usage>),
}

pub(super) struct Widgets {
    /// Those on the dock that have to look again and again.
    samplers: Vec<(Widget, Sampler)>,
    tell: Sender<Read>,
    found: Receiver<Read>,
    /// Only while their widget is on the dock. A failed start is not tried again.
    speaker: Option<Result<Speaker>>,
    player: Option<Player>,
    /// The screen is locked, so nobody sees the numbers.
    pub locked: bool,
    paused: bool,
    /// A media button in the dock is held.
    pub pressed: Option<Command>,
    ticks: u32,
}

impl Default for Widgets {
    fn default() -> Self {
        let (tell, found) = channel();
        Self {
            samplers: Vec::new(),
            tell,
            found,
            speaker: None,
            player: None,
            locked: false,
            paused: false,
            pressed: None,
            ticks: 0,
        }
    }
}

impl Widgets {
    fn speaker(&mut self) -> Option<&mut Speaker> {
        self.speaker.as_mut()?.as_mut().ok()
    }
}

impl App {
    // ---- reading ------------------------------------------------------------------------------------

    /// Starts and ends the looking for what is on the dock now.
    pub(super) fn settle_widgets(&mut self) -> Result<()> {
        if !self.running {
            return Ok(());
        }
        let of = |e: &crate::dock::Element| match e.kind {
            Kind::Widget(widget) => Some(widget),
            _ => None,
        };
        let wanted: Vec<Widget> = self.dock.elements.iter().filter_map(of).collect();
        self.widgets.samplers.retain(|(w, _)| wanted.contains(w));
        for widget in &wanted {
            let samplers = &self.widgets.samplers;
            if samplers.iter().any(|(w, _)| w == widget) {
                continue;
            }
            if let Some(sampler) = self.sample(*widget) {
                sampler.pause(self.widgets.paused);
                self.widgets.samplers.push((*widget, sampler));
            }
        }
        let volume = wanted.contains(&Widget::Volume);
        if volume && self.widgets.speaker.is_none() {
            let changed = window::caller(self.host, VOLUME_CHANGED);
            let moved = window::caller(self.host, SPEAKER_CHANGED);
            let speaker = Speaker::new(changed, moved)
                .inspect_err(|e| log::warn(format!("the volume is out of reach: {e}")));
            self.widgets.speaker = Some(speaker);
            self.volume_changed()?;
        } else if !volume {
            self.widgets.speaker = None;
        }
        let media = wanted.contains(&Widget::Media);
        if media && self.widgets.player.is_none() {
            let player = Player::start(window::caller(self.host, MEDIA_CHANGED));
            self.widgets.player = Some(player);
        } else if !media {
            self.widgets.player = None;
            self.dock.readings.track = None;
        }
        Ok(())
    }

    fn sample(&mut self, widget: Widget) -> Option<Sampler> {
        let tell = self.widgets.tell.clone();
        let call = window::caller(self.host, WIDGET_READ);
        let send = move |read: Read| {
            // Nobody listens while the dock ends.
            if tell.send(read).is_ok() {
                call();
            }
        };
        let text = |e: Error| e.to_string();
        Some(match widget {
            Widget::Cpu => {
                let mut cpu = Cpu::default();
                Sampler::start("cpu", system::CPU_EVERY, move |_| {
                    cpu.read().map_err(text)?.map(Read::Cpu).map(&send);
                    Ok(())
                })
            }
            Widget::Memory => Sampler::start("memory", system::MEMORY_EVERY, move |_| {
                send(Read::Memory(system::memory().map_err(text)?));
                Ok(())
            }),
            Widget::Network => {
                let mut network = Network::default();
                Sampler::start("network", system::NETWORK_EVERY, move |_| {
                    let traffic = network.read().map_err(text)?;
                    traffic.map(Read::Network).map(&send);
                    Ok(())
                })
            }
            Widget::Battery => Sampler::start("battery", system::BATTERY_EVERY, move |_| {
                send(Read::Battery(system::battery().map_err(text)?));
                Ok(())
            }),
            Widget::Mouse => {
                let mut battery = mouse::Battery::default();
                Sampler::start("mouse", mouse::REFRESH, move |_| {
                    send(Read::Mouse(battery.read()));
                    Ok(())
                })
            }
            Widget::Ai => {
                // Which tools there are is known at once; what they used comes later.
                self.dock.readings.ai = ai::Usage::found();
                let mut tracker = ai::Tracker::new();
                Sampler::start("ai usage", ai::EVERY, move |asked| {
                    send(Read::Ai(Box::new(tracker.read(asked))));
                    Ok(())
                })
            }
            Widget::Media | Widget::Volume => return None,
        })
    }

    /// Nobody looks while the dock cannot be seen.
    pub(super) fn settle_pause(&mut self) {
        let gone = self.dock.presence == crate::dock::Presence::Gone;
        let pause = self.widgets.locked || gone;
        if std::mem::replace(&mut self.widgets.paused, pause) != pause {
            for (_, sampler) in &self.widgets.samplers {
                sampler.pause(pause);
            }
        }
    }

    pub(super) fn widgets_read(&mut self) -> Result<()> {
        let mut changed = Vec::new();
        for read in self.widgets.found.try_iter() {
            let r = &mut self.dock.readings;
            let widget = match read {
                Read::Cpu(used) => {
                    r.cpu = Some(used);
                    Widget::Cpu
                }
                Read::Memory(memory) => {
                    r.memory = Some(memory);
                    Widget::Memory
                }
                Read::Network(traffic) => {
                    r.network = Some(traffic);
                    Widget::Network
                }
                Read::Battery(battery) => {
                    r.battery = battery;
                    Widget::Battery
                }
                Read::Mouse(reading) => {
                    r.mouse = reading;
                    Widget::Mouse
                }
                Read::Ai(usage) => {
                    r.ai = *usage;
                    Widget::Ai
                }
            };
            if !changed.contains(&widget) {
                changed.push(widget);
            }
        }
        for widget in changed {
            self.show_widget(widget)?;
        }
        Ok(())
    }

    /// Draws a widget and what is open from it with what is known now.
    pub(super) fn show_widget(&mut self, widget: Widget) -> Result<()> {
        // While a tile is dragged the row stays; it is made anew once that is let go.
        if !self.dock.show_widget(widget)? && self.drag.is_none() {
            self.dock.sync(&self.store.now, &self.items, false)?;
            self.keep_focus()?;
        }
        let Some(shown) = &mut self.shown else {
            return Ok(());
        };
        let r = &self.dock.readings;
        match (&mut shown.open, widget) {
            (Open::Ai(sheet), Widget::Ai) => {
                sheet.follow(r.ai.clone(), self.store.now.ai_view.clone());
                self.pointed = true;
            }
            (Open::Volume(sheet), Widget::Volume) => {
                let speaker = self.widgets.speaker();
                let name = speaker.map_or(String::new(), |s| s.name().into());
                sheet.follow(name, self.dock.readings.volume.clone());
            }
            (Open::Media(sheet), Widget::Media) => match &r.track {
                Some(track) => {
                    sheet.follow(track.clone());
                    return self.hear_player();
                }
                None => return self.close_flyout().map(drop),
            },
            _ => return Ok(()),
        }
        self.redraw()
    }

    pub(super) fn volume_changed(&mut self) -> Result<()> {
        self.dock.readings.volume = self.widgets.speaker().and_then(|s| s.level());
        self.show_widget(Widget::Volume)
    }

    pub(super) fn speaker_changed(&mut self) -> Result<()> {
        if let Some(speaker) = self.widgets.speaker() {
            speaker.open();
        }
        self.volume_changed()
    }

    pub(super) fn media_changed(&mut self) -> Result<()> {
        let player = self.widgets.player.as_ref();
        let Some(track) = player.and_then(|p| p.found.try_iter().last()) else {
            return Ok(());
        };
        self.dock.readings.track = track;
        self.show_widget(Widget::Media)
    }

    // ---- using them ---------------------------------------------------------------------------------

    pub(super) fn click_widget(&mut self, tile: usize, widget: Widget) -> Result<()> {
        let what = match widget {
            Widget::Cpu | Widget::Memory | Widget::Network => "taskmgr.exe",
            Widget::Battery => "ms-settings:batterysaver",
            Widget::Mouse => "ms-settings:mousetouchpad",
            Widget::Media | Widget::Volume | Widget::Ai => return self.toggle_sheet(tile, widget),
        };
        self.act(Action::Open(what))
    }

    fn toggle_sheet(&mut self, tile: usize, widget: Widget) -> Result<()> {
        let key = self.dock.elements[tile].key.clone();
        let was_open = self.is_open(&key);
        self.close_flyout()?;
        if was_open {
            return Ok(());
        }
        let (images, scale) = (self.images.clone(), self.dock.screen.scale);
        let r = &self.dock.readings;
        let (open, ms) = match widget {
            Widget::Volume => {
                let mut sheet = VolumeSheet::new(key, images, scale);
                let level = r.volume.clone();
                let speaker = self.widgets.speaker();
                sheet.follow(speaker.map_or(String::new(), |s| s.name().into()), level);
                sheet.mix(audio::programs());
                (Open::Volume(sheet), MIXER_MS)
            }
            Widget::Ai => {
                let view = self.store.now.ai_view.clone();
                let sheet = AiSheet::new(key, r.ai.clone(), view, images);
                (Open::Ai(sheet), AI_MS)
            }
            _ => {
                // Nothing plays, so there is nothing to show.
                let Some(track) = r.track.clone() else {
                    return Ok(());
                };
                let sheet = MediaSheet::new(key, track, images, scale);
                (Open::Media(Box::new(sheet)), TIMELINE_MS)
            }
        };
        let anchor = self.dock.tile(tile);
        self.open_at(anchor, |_, _| (open, None))?;
        self.widgets.ticks = 0;
        set_timer(self.host, SHEET, ms);
        self.pointed = true;
        if widget == Widget::Media {
            return self.hear_player();
        }
        Ok(())
    }

    /// Time passes in an open widget flyout.
    pub(super) fn tick_sheet(&mut self) -> Result<()> {
        self.widgets.ticks += 1;
        let Some(shown) = &mut self.shown else {
            stop_timer(self.host, SHEET);
            return Ok(());
        };
        match &mut shown.open {
            Open::Volume(sheet) => sheet.mix(audio::programs()),
            Open::Media(_) if self.widgets.ticks.is_multiple_of(MIXER_MS / TIMELINE_MS) => {
                // Not every player tells about a jump.
                if let Some(player) = &self.widgets.player {
                    player.look();
                }
                return self.hear_player();
            }
            _ => {}
        }
        self.redraw()
    }

    /// Finds the sound of the app that plays: it may only exist once something is heard, and goes when the app
    /// restarts.
    fn hear_player(&mut self) -> Result<()> {
        let Some(Open::Media(sheet)) = self.shown.as_mut().map(|s| &mut s.open) else {
            return Ok(());
        };
        if !sheet.listen() {
            let id = &sheet.track.app;
            let mut windows = self.items.iter().flat_map(|i| &i.windows);
            let window = windows.find(|w| {
                effective_aumid(w.aumid.as_deref(), w.exe.as_deref())
                    .is_some_and(|own| own.eq_ignore_ascii_case(id))
            });
            let hint = window.and_then(|w| w.exe.as_deref());
            sheet.volume = audio::find(id, hint).and_then(|program| {
                let known = shell::app_name(id);
                let exe = program.exe.clone().unwrap_or_default();
                let icon = match &known {
                    Some(_) => Source::app(id),
                    None => Source::Item(exe.clone()),
                };
                let name = known.unwrap_or_else(|| audio::name_of_exe(&exe));
                AppVolume::new(program, name, icon)
            });
        }
        self.redraw()
    }

    pub(super) fn command(&self, command: Command) {
        if let Some(player) = &self.widgets.player {
            player.act(command);
        }
    }

    pub(super) fn toggle_mute(&mut self) {
        if let Some(speaker) = self.widgets.speaker() {
            speaker.toggle_mute();
        }
    }

    pub(super) fn mute_program(&mut self, key: &str) -> Result<()> {
        if let Some(Open::Volume(sheet)) = self.shown.as_mut().map(|s| &mut s.open) {
            sheet.change(key, audio::Program::toggle_mute);
        }
        self.redraw()
    }

    pub(super) fn refresh_ai(&self) {
        let ai = self.widgets.samplers.iter().find(|(w, _)| *w == Widget::Ai);
        if let Some((_, sampler)) = ai {
            sampler.ask();
        }
    }

    pub(super) fn sign_in(&mut self) -> Result<()> {
        self.close_flyout()?;
        let (file, arguments, folder) = ai::sign_in();
        let job = Job::Program {
            file,
            arguments: arguments.into(),
            folder,
        };
        self.launcher.run(job, false);
        Ok(())
    }

    /// A slider of an open flyout is moved, or let go when `done`.
    pub(super) fn slide(&mut self, slider: Slider, value: f32, done: bool) -> Result<()> {
        let held = (!done).then(|| (slider.clone(), value));
        let Some(open) = self.shown.as_mut().map(|s| &mut s.open) else {
            return Ok(());
        };
        match open {
            Open::Volume(sheet) => {
                sheet.hold(held);
                if let Slider::AppVolume(key) = &slider {
                    sheet.change(key, |program| program.set_level(value));
                }
            }
            Open::Media(sheet) => {
                sheet.hold(held);
                match (&slider, &sheet.volume) {
                    (Slider::Player, Some(volume)) => volume.program.set_level(value),
                    (Slider::Position, _) if done => {
                        let place = sheet.track.line.jump(value);
                        if let Some(player) = &self.widgets.player {
                            player.act(Command::Seek(place));
                        }
                    }
                    _ => {}
                }
                sheet.listen();
            }
            _ => {}
        }
        if slider == Slider::Volume {
            self.set_volume(|_| value)?;
        }
        self.redraw()
    }

    /// The wheel turns over a slider of an open flyout.
    pub(super) fn wheel(&mut self, slider: Slider, turns: f32) -> Result<()> {
        match slider {
            Slider::Volume => self.set_volume(|now| now + turns * WHEEL_STEP),
            Slider::Player => {
                if let Some(Open::Media(sheet)) = self.shown.as_mut().map(|s| &mut s.open) {
                    if let Some(volume) = &sheet.volume
                        && let Some(level) = volume.program.level()
                    {
                        let to = level.volume + turns * WHEEL_STEP;
                        volume.program.set_level(to);
                    }
                    sheet.listen();
                }
                self.redraw()
            }
            _ => Ok(()),
        }
    }

    fn set_volume(&mut self, to: impl Fn(f32) -> f32) -> Result<()> {
        let now = self.dock.readings.volume.as_ref().map(|l| l.volume);
        if let (Some(speaker), Some(now)) = (self.widgets.speaker(), now) {
            speaker.set_level(to(now));
        }
        // Quick turns add up only if each starts from the last.
        self.volume_changed()
    }

    /// The wheel turns over the dock.
    pub(super) fn wheel_on_dock(&mut self, w: usize, at: POINT) -> Result<()> {
        let notches = (w >> 16) as u16 as i16 as f32 / WHEEL_DELTA as f32;
        if let Hit::Tile(tile) = self.dock.hit(at)
            && self.dock.elements[tile].kind == Kind::Widget(Widget::Volume)
        {
            return self.set_volume(|now| now + notches * WHEEL_STEP);
        }
        Ok(())
    }

    // ---- menus --------------------------------------------------------------------------------------

    pub(super) fn widget_menu(&self, widget: Widget, id: &str) -> Vec<Entry<Action>> {
        let r = &self.dock.readings;
        let mut menu = match (widget, &r.track) {
            (Widget::Volume, _) => {
                let muted = r.volume.as_ref().is_some_and(|l| l.muted);
                let mute = if muted {
                    "음소거 해제"
                } else {
                    "음소거"
                };
                vec![
                    Entry::new(mute, Action::ToggleMute),
                    Entry::new("소리 설정 열기", Action::Open("ms-settings:sound")),
                    Entry::new("볼륨 믹서 열기", Action::Open("ms-settings:apps-volume")),
                ]
            }
            (Widget::Media, Some(track)) => {
                let play = if track.line.playing {
                    "일시 정지"
                } else {
                    "재생"
                };
                vec![
                    Entry::new(play, Action::Media(Command::Toggle)),
                    Entry::new("다음 곡", Action::Media(Command::Next)),
                    Entry::new("이전 곡", Action::Media(Command::Previous)),
                ]
            }
            (Widget::Ai, _) => {
                let mut menu = vec![Entry::new("지금 새로 고침", Action::RefreshAi)];
                let tools = ai::shown(&self.store.now.ai_view, &r.ai);
                menu.extend(tools.iter().map(|tool| {
                    let label = format!("{} 사용량 페이지 열기", tool.name());
                    Entry::new(label, Action::Open(tool.page()))
                }));
                menu
            }
            _ => Vec::new(),
        };
        if !menu.is_empty() {
            menu.push(Entry::Line);
        }
        if self.store.now.locked {
            menu.push(settings_entry());
            return menu;
        }
        menu.extend(self.move_entries(id));
        menu.push(Entry::new("위젯 제거", Action::RemoveTile(id.into())));
        menu.push(Entry::Line);
        menu.push(self.add_widget_menu());
        menu.push(settings_entry());
        menu
    }

    pub(super) fn add_widget_menu(&self) -> Entry<Action> {
        let s = &self.store.now;
        let offered = Widget::ALL.into_iter().filter(|w| w.available());
        let entries = offered.map(|w| {
            let there = s.tiles.iter().any(|t| t.kind == w.kind() && t.enabled);
            Entry::new(w.name(), Action::AddWidget(w.kind())).enabled(!there && !s.locked)
        });
        Entry::sub("위젯 추가", entries.collect())
    }

    // ---- checks -------------------------------------------------------------------------------------

    /// Made-up numbers, so that pictures for checks show something.
    pub fn sample_widgets(&mut self) -> Result<()> {
        const GB: f64 = 1024.0;
        self.sample_update();
        self.refresh()?;
        let r = &mut self.dock.readings;
        r.cpu = Some(37);
        r.memory = Some(Memory {
            percent: 52,
            used_gb: 16.6,
            all_gb: 31.9,
        });
        r.network = Some(Traffic {
            down: 12.4 * GB * GB,
            up: 310.0 * GB,
        });
        r.battery = Some(Battery {
            percent: 80,
            charging: true,
            plugged: true,
            saver: false,
            seconds_left: None,
        });
        r.mouse = Some(mouse::Reading {
            name: "Viper V3 Pro".into(),
            percent: 64,
            charging: false,
        });
        r.ai = ai::Usage::sample();
        r.volume = Some(audio::Level {
            volume: 0.42,
            muted: false,
        });
        r.track = Some(crate::media::Track::sample());
        for widget in Widget::ALL {
            self.show_widget(widget)?;
        }
        while self.dock.readings.images.waiting() {
            unsafe { WaitMessage()? };
            pump();
            while window::next_event().is_some() {}
            self.dock.readings.images.take();
        }
        self.show_widget(Widget::Ai)
    }

    pub(super) fn sample_sheet(&mut self, name: &str) -> Option<Open> {
        let (images, scale) = (self.images.clone(), self.dock.screen.scale);
        Some(match name {
            "volume" => Open::Volume(VolumeSheet::sample(images, scale)),
            "media" => Open::Media(Box::new(MediaSheet::sample(images, scale))),
            "ai" => {
                let view = self.store.now.ai_view.clone();
                let mut sheet = AiSheet::new(String::new(), ai::Usage::sample(), view, images);
                sheet.settle();
                Open::Ai(sheet)
            }
            "update" => return self.sample_update(),
            _ => return None,
        })
    }

    pub(super) fn widget_images(&mut self) -> Result<()> {
        if self.dock.readings.images.take() {
            return self.show_widget(Widget::Ai);
        }
        Ok(())
    }
}
