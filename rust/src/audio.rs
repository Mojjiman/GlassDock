//! How loud things are: the output that programs play to by default, and each program by itself as in Windows' mixer.

use crate::log;
use crate::tasks;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::Endpoints::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::Storage::Packaging::Appx::GetPackageFamilyName;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::core::*;

/// PKEY_Device_FriendlyName.
const DEVICE_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 14,
};

/// One notch of the wheel.
pub const WHEEL_STEP: f32 = 0.02;

// ---- the default output -----------------------------------------------------------------------------------

/// Tells the dock when somebody changes the volume.
#[implement(IAudioEndpointVolumeCallback)]
struct Volume(Box<dyn Fn() + Send>);

impl IAudioEndpointVolumeCallback_Impl for Volume_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        (self.0)();
        Ok(())
    }
}

/// Tells the dock when another output becomes the default one.
#[implement(IMMNotificationClient)]
struct Devices(Box<dyn Fn() + Send>);

impl IMMNotificationClient_Impl for Devices_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        Ok(())
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender && role == eConsole {
            (self.0)();
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Level {
    /// 0 to 1.
    pub volume: f32,
    pub muted: bool,
}

struct Output {
    volume: IAudioEndpointVolume,
    heard: IAudioEndpointVolumeCallback,
    name: String,
}

pub struct Speaker {
    devices: IMMDeviceEnumerator,
    watcher: IMMNotificationClient,
    output: Option<Output>,
    notify: Box<dyn Fn() -> Box<dyn Fn() + Send>>,
}

impl Speaker {
    /// `changed` runs on another thread when the volume changes, `moved` when the default output does: the dock then
    /// calls `open` again.
    pub fn new(
        changed: impl Fn() + Clone + Send + 'static,
        moved: impl Fn() + Send + 'static,
    ) -> Result<Self> {
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let watcher: IMMNotificationClient = Devices(Box::new(moved)).into();
            devices.RegisterEndpointNotificationCallback(&watcher)?;
            let mut speaker = Self {
                devices,
                watcher,
                output: None,
                notify: Box::new(move || Box::new(changed.clone())),
            };
            speaker.open();
            Ok(speaker)
        }
    }

    /// Takes the output that is the default one now.
    pub fn open(&mut self) {
        self.close();
        let open = || unsafe {
            let device = self.devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            let heard: IAudioEndpointVolumeCallback = Volume((self.notify)()).into();
            volume.RegisterControlChangeNotify(&heard)?;
            Ok::<_, Error>(Output {
                volume,
                heard,
                name: name_of(&device).unwrap_or_else(|| "스피커".into()),
            })
        };
        self.output = open()
            .inspect_err(|e| log::info(format!("no sound output: {e}")))
            .ok();
    }

    fn close(&mut self) {
        if let Some(old) = self.output.take()
            && let Err(e) = unsafe { old.volume.UnregisterControlChangeNotify(&old.heard) }
        {
            log::debug(format!("the old output is already gone: {e}"));
        }
    }

    pub fn name(&self) -> &str {
        self.output.as_ref().map_or("스피커", |o| &o.name)
    }

    /// None without an output.
    pub fn level(&self) -> Option<Level> {
        let volume = &self.output.as_ref()?.volume;
        let read = unsafe {
            volume.GetMasterVolumeLevelScalar().and_then(|level| {
                let muted = volume.GetMute()?.as_bool();
                let volume = level;
                Ok(Level { volume, muted })
            })
        };
        read.inspect_err(|e| log::warn(format!("reading the volume failed: {e}")))
            .ok()
    }

    /// Being moved makes it heard again.
    pub fn set_level(&mut self, level: f32) {
        let level = level.clamp(0.0, 1.0);
        let muted = self.level().is_some_and(|l| l.muted);
        self.with(|volume| unsafe {
            volume.SetMasterVolumeLevelScalar(level, std::ptr::null())?;
            if muted && level > 0.0 {
                volume.SetMute(false, std::ptr::null())?;
            }
            Ok(())
        });
    }

    pub fn toggle_mute(&mut self) {
        let muted = self.level().is_some_and(|l| l.muted);
        self.with(|volume| unsafe { volume.SetMute(!muted, std::ptr::null()) });
    }

    fn with(&mut self, act: impl Fn(&IAudioEndpointVolume) -> Result<()>) {
        let Some(output) = &self.output else { return };
        if let Err(e) = act(&output.volume) {
            log::warn(format!("changing the volume failed: {e}; trying anew"));
            self.open();
            if let Some(Err(e)) = self.output.as_ref().map(|o| act(&o.volume)) {
                log::warn(format!("changing the volume failed again: {e}"));
            }
        }
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.close();
        let ended = unsafe {
            self.devices
                .UnregisterEndpointNotificationCallback(&self.watcher)
        };
        if let Err(e) = ended {
            log::debug(format!("the watch over outputs would not end: {e}"));
        }
    }
}

fn name_of(device: &IMMDevice) -> Option<String> {
    let read = || unsafe {
        let store = device.OpenPropertyStore(STGM_READ)?;
        let value = store.GetValue(&DEVICE_NAME)?;
        let text = PropVariantToStringAlloc(&value)?;
        let name = text.to_string();
        CoTaskMemFree(Some(text.0.cast()));
        Ok::<_, Error>(name?)
    };
    let name = read().inspect_err(|e| log::debug(format!("an output without a name: {e}")));
    name.ok().filter(|name| !name.trim().is_empty())
}

// ---- programs ---------------------------------------------------------------------------------------------

/// Every audio session of one program, on any active output: one can play to another output than the default, as with
/// the mixer's own setting or a router that gives each program a virtual device. Browsers play all their tabs and web
/// apps from one process, so for a web app this is the whole browser.
pub struct Program {
    /// None for the notification sounds, which belong to no program.
    pub exe: Option<String>,
    pub name: String,
    /// Something was heard from it just now.
    playing: bool,
    /// It has an open stream, even if that is silent.
    active: bool,
    volumes: Vec<ISimpleAudioVolume>,
    /// Found by the window's program, which hosts the app that was looked for.
    pub hosted: bool,
}

/// One of the sounds' places: a program's exe in small letters, or "" for the system's sounds.
fn key(exe: Option<&str>) -> String {
    exe.map(str::to_lowercase).unwrap_or_default()
}

impl Program {
    fn new(exe: Option<String>) -> Self {
        Self {
            exe,
            name: String::new(),
            playing: false,
            active: false,
            volumes: Vec::new(),
            hosted: false,
        }
    }

    /// Without any sound, for checks.
    pub fn named(exe: Option<String>, name: &str) -> Self {
        Self {
            name: name.into(),
            ..Self::new(exe)
        }
    }

    pub fn key(&self) -> String {
        key(self.exe.as_deref())
    }

    fn add(&mut self, session: &IAudioSessionControl2) -> Result<()> {
        self.volumes.push(session.cast()?);
        unsafe {
            self.active |= session.GetState()? == AudioSessionStateActive;
            let meter = session.cast::<IAudioMeterInformation>();
            match meter.and_then(|meter| meter.GetPeakValue()) {
                Ok(peak) => self.playing |= peak > 0.0,
                // Only the order uses it.
                Err(e) => log::debug(format!("no meter for {:?}: {e}", self.exe)),
            }
            if self.name.is_empty() {
                let text = session.GetDisplayName()?;
                let name = text.to_string();
                CoTaskMemFree(Some(text.0.cast()));
                // Others are names of resources, such as "@%SystemRoot%\...".
                self.name = name
                    .map(|name| name.trim().to_string())
                    .ok()
                    .filter(|name| !name.starts_with('@'))
                    .unwrap_or_default();
            }
        }
        Ok(())
    }

    /// The first session's level, as the mixer moves them together. None once the session is gone.
    pub fn level(&self) -> Option<Level> {
        let first = self.volumes.first()?;
        let read = unsafe {
            first.GetMasterVolume().and_then(|volume| {
                let muted = first.GetMute()?.as_bool();
                Ok(Level { volume, muted })
            })
        };
        read.inspect_err(|e| log::debug(format!("a program's volume is gone: {e}")))
            .ok()
    }

    /// Being moved makes it heard again.
    pub fn set_level(&self, level: f32) {
        let level = level.clamp(0.0, 1.0);
        let muted = self.level().is_some_and(|l| l.muted);
        self.each(|v| unsafe { v.SetMasterVolume(level, std::ptr::null()) });
        if muted && level > 0.0 {
            self.each(|v| unsafe { v.SetMute(false, std::ptr::null()) });
        }
    }

    pub fn toggle_mute(&self) {
        let muted = self.level().is_some_and(|l| l.muted);
        self.each(|v| unsafe { v.SetMute(!muted, std::ptr::null()) });
    }

    fn each(&self, act: impl Fn(&ISimpleAudioVolume) -> Result<()>) {
        for volume in &self.volumes {
            if let Err(e) = act(volume) {
                log::debug(format!("changing a program's volume failed: {e}"));
            }
        }
    }
}

/// Every program with a live session and the system's sounds, in the mixer's order: what can be heard comes first.
pub fn programs() -> Vec<Program> {
    let mut all: Vec<Program> = Vec::new();
    each_session(|session, process, system| {
        let exe = match (system, process) {
            (true, _) => None,
            (false, 0) => return Ok(()),
            (false, id) if id == std::process::id() => return Ok(()),
            (false, id) => match tasks::exe_of_process(id) {
                Some(exe) => Some(exe),
                None => return Ok(()),
            },
        };
        let wanted = key(exe.as_deref());
        let at = all.iter().position(|p| p.key() == wanted);
        let at = at.unwrap_or_else(|| {
            all.push(Program::new(exe));
            all.len() - 1
        });
        all[at].add(session)
    });
    for program in &mut all {
        program.name = match &program.exe {
            None => "시스템 소리".into(),
            Some(exe) if program.name.is_empty() => name_of_exe(exe),
            Some(_) => std::mem::take(&mut program.name),
        };
    }
    sort(&mut all);
    all
}

fn sort(all: &mut [Program]) {
    let rank = |p: &Program| match (&p.exe, p.playing, p.active) {
        (None, ..) => 3,
        (_, true, _) => 0,
        (_, _, true) => 1,
        _ => 2,
    };
    all.sort_by_cached_key(|p| (rank(p), p.name.to_lowercase()));
}

pub fn name_of_exe(exe: &str) -> String {
    let name = tasks::description(exe).or_else(|| tasks::product(exe));
    name.unwrap_or_else(|| {
        let stem = std::path::Path::new(exe).file_stem();
        stem.map_or("알 수 없는 앱".into(), |s| {
            s.to_string_lossy().into_owned()
        })
    })
}

/// The sound of the program behind a media session. Its id is a packaged app's ("family!app"), an exe's name
/// ("Spotify.exe"), or an app id that names its exe ("MSEdge"). `hint` is the exe of a running window with that id, for
/// ids that name none of these: web apps.
pub fn find(id: &str, hint: Option<&str>) -> Option<Program> {
    let family = id.split_once('!').map(|(family, _)| family);
    let mut found: Option<Program> = None;
    each_session(|session, process, _| {
        let exe = (process != 0).then(|| tasks::exe_of_process(process));
        let exe = exe.flatten();
        let Some(by_id) = belongs(id, hint, exe.as_deref(), || {
            family.is_some() && family_of(process).as_deref() == family
        }) else {
            return Ok(());
        };
        let program = found.get_or_insert_with(|| Program::new(exe));
        program.hosted |= !by_id;
        program.add(session)
    });
    found
}

/// None when it is another program; otherwise whether the id itself names it.
fn belongs(
    id: &str,
    hint: Option<&str>,
    exe: Option<&str>,
    same_family: impl Fn() -> bool,
) -> Option<bool> {
    let file = |path: &str| path.rsplit('\\').next().unwrap_or(path).to_lowercase();
    // The path of a protected program cannot be read, but its package can.
    if same_family() {
        return Some(true);
    }
    let exe = file(exe?);
    let id = id.to_lowercase();
    if !id.contains('!') && (exe == id || exe == format!("{id}.exe")) {
        return Some(true);
    }
    (hint.map(file)? == exe).then_some(false)
}

fn family_of(process: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let h = Owned::new(h);
        let mut length = 0;
        // Anything else means that it is not packaged.
        if GetPackageFamilyName(*h, &mut length, PWSTR::null()) != ERROR_INSUFFICIENT_BUFFER {
            return None;
        }
        let mut name = vec![0u16; length as usize];
        let got = GetPackageFamilyName(*h, &mut length, PWSTR(name.as_mut_ptr()));
        name.truncate((length as usize).saturating_sub(1));
        got.is_ok().then(|| String::from_utf16_lossy(&name))
    }
}

/// Visits each live session of every active output, with its process (0 if it has none) and whether it is the system's
/// own sounds.
fn each_session(mut visit: impl FnMut(&IAudioSessionControl2, u32, bool) -> Result<()>) {
    let mut look = || unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let outputs = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for output in 0..outputs.GetCount()? {
            let manager: IAudioSessionManager2 =
                outputs.Item(output)?.Activate(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            for i in 0..sessions.GetCount()? {
                let session: IAudioSessionControl2 = sessions.GetSession(i)?.cast()?;
                if session.GetState()? == AudioSessionStateExpired {
                    continue;
                }
                let process = session.GetProcessId().unwrap_or(0);
                let system = session.IsSystemSoundsSession() == S_OK;
                if let Err(e) = visit(&session, process, system) {
                    log::debug(format!("a sound session is gone: {e}"));
                }
            }
        }
        Ok::<_, Error>(())
    };
    if let Err(e) = look() {
        log::debug(format!("the sound sessions are unavailable: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_can_be_heard_comes_first_and_the_system_last() {
        let program = |exe: Option<&str>, name: &str, playing, active| Program {
            name: name.into(),
            playing,
            active,
            ..Program::new(exe.map(Into::into))
        };
        let mut all = vec![
            program(None, "시스템 소리", true, true),
            program(Some("c"), "c", false, false),
            program(Some("b"), "B", false, true),
            program(Some("a"), "a", false, true),
            program(Some("z"), "z", true, true),
        ];
        sort(&mut all);
        let names: Vec<_> = all.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["z", "a", "B", "c", "시스템 소리"]);
    }

    #[test]
    fn a_media_id_finds_its_program() {
        let no = || false;
        let of = |id, hint, exe| belongs(id, hint, Some(exe), no);
        assert_eq!(of("Spotify.exe", None, r"C:\a\spotify.exe"), Some(true));
        assert_eq!(of("MSEdge", None, r"C:\a\msedge.exe"), Some(true));
        assert_eq!(of("Other", None, r"C:\a\msedge.exe"), None);
        let web = of(
            "Some._crx_abc",
            Some(r"C:\e\msedge.exe"),
            r"C:\a\msedge.exe",
        );
        assert_eq!(web, Some(false));
        assert_eq!(belongs("F_1!App", None, None, || true), Some(true));
        let packaged = belongs("F_1!App", None, Some(r"C:\a\b.exe"), || true);
        assert_eq!(packaged, Some(true));
    }
}
