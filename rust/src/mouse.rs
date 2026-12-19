//! Battery of a wireless Logitech (HID++ 2.0) or Razer mouse, asked over HID without the vendor's software. Windows
//! itself has no battery level for mice on their own USB receiver.

use crate::log;
use std::time::{Duration, Instant};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::HumanInterfaceDevice::*;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::*;
use windows::Win32::System::Threading::CreateEventW;
use windows::core::*;

pub const REFRESH: Duration = Duration::from_secs(2 * 60);
/// A reading this recent is used again: the dock looks whenever it comes back from behind a game, which is every
/// Alt+Tab. Just under the interval, so the regular look still asks.
const SHARE: Duration = Duration::from_secs(2 * 60 - 5);
/// The same while there is no reading yet, as when the mouse slept at first.
const RETRY: Duration = Duration::from_secs(5);

const LOGITECH: u16 = 0x046D;
const RAZER: u16 = 0x1532;

#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub name: String,
    pub percent: i32,
    pub charging: bool,
}

struct Device {
    path: HSTRING,
    vendor: u16,
    product: u16,
}

/// A device that may answer is plugged in; asking it would take too long for a menu.
pub fn available() -> bool {
    !devices().is_empty()
}

/// Remembers which device answered.
#[derive(Default)]
pub struct Battery {
    last: Option<(HSTRING, Reading)>,
    read: Option<Instant>,
}

impl Battery {
    /// Takes up to a few seconds when the mouse is asleep. A sleeping mouse keeps its last reading.
    pub fn read(&mut self) -> Option<Reading> {
        let fresh = if self.last.is_some() { SHARE } else { RETRY };
        if self.read.is_none_or(|at| at.elapsed() >= fresh) {
            let mut devices = devices();
            let last = self.last.as_ref().map(|(path, _)| path.clone());
            let before = |d: &Device| Some(&d.path) == last.as_ref();
            // The device that answered last goes first, so the others are normally left alone.
            devices.sort_by_key(|d| !before(d));
            let found = devices.iter().find_map(|d| {
                let reading = match d.vendor {
                    LOGITECH => Hidpp::read(&d.path, d.product),
                    _ => razer::read(&d.path, d.product),
                };
                let reading = reading.unwrap_or_else(|e| {
                    let (v, p) = (d.vendor, d.product);
                    log::debug(format!("mouse {v:04X}:{p:04X} gave no battery level: {e}"));
                    None
                });
                Some((d.path.clone(), reading?))
            });
            if found.is_some() || !devices.iter().any(before) {
                self.last = found;
            }
            self.read = Some(Instant::now());
        }
        self.last.as_ref().map(|(_, reading)| reading.clone())
    }
}

fn devices() -> Vec<Device> {
    paths().into_iter().filter_map(device).collect()
}

/// The device, if it is one that can be asked.
fn device(path: HSTRING) -> Option<Device> {
    // No access rights: enough for attributes and feature reports, and Windows refuses more on a mouse.
    let h = open(&path, 0, FILE_FLAGS_AND_ATTRIBUTES(0)).ok()?;
    let mut about = HIDD_ATTRIBUTES {
        Size: size_of::<HIDD_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    if !unsafe { HidD_GetAttributes(*h, &mut about) }.as_bool() {
        return None;
    }
    let (vendor, product) = (about.VendorID, about.ProductID);
    let speaks: fn(&HIDP_CAPS) -> bool = match vendor {
        LOGITECH => Hidpp::speaks,
        RAZER if razer::transaction(product).is_some() => razer::speaks,
        _ => return None,
    };
    speaks(&caps(*h)?).then_some(Device {
        path,
        vendor,
        product,
    })
}

fn paths() -> Vec<HSTRING> {
    unsafe {
        let hid = HidD_GetHidGuid();
        let mut length = 0;
        let present = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
        let null = PCWSTR::null();
        let asked = CM_Get_Device_Interface_List_SizeW(&mut length, &hid, null, present);
        if asked != CR_SUCCESS || length <= 1 {
            return Vec::new();
        }
        let mut list = vec![0u16; length as usize];
        if CM_Get_Device_Interface_ListW(&hid, null, &mut list, present) != CR_SUCCESS {
            return Vec::new();
        }
        let names = list.split(|c| *c == 0).filter(|name| !name.is_empty());
        names.filter_map(|n| HSTRING::from_wide(n).ok()).collect()
    }
}

fn open(path: &HSTRING, access: u32, flags: FILE_FLAGS_AND_ATTRIBUTES) -> Result<Owned<HANDLE>> {
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
    unsafe {
        let h = CreateFileW(path, access, share, None, OPEN_EXISTING, flags, None)?;
        Ok(Owned::new(h))
    }
}

fn caps(h: HANDLE) -> Option<HIDP_CAPS> {
    unsafe {
        let mut data = PHIDP_PREPARSED_DATA::default();
        if !HidD_GetPreparsedData(h, &mut data).as_bool() {
            return None;
        }
        let mut caps = HIDP_CAPS::default();
        let got = HidP_GetCaps(data, &mut caps) == HIDP_STATUS_SUCCESS;
        if !HidD_FreePreparsedData(data).as_bool() {
            log::debug("a device's description was not freed");
        }
        got.then_some(caps)
    }
}

// ---- Logitech ---------------------------------------------------------------------------------------------

const REPORT: usize = 20;
type Report = [u8; REPORT];

const LONG_REPORT: u8 = 0x11;
const ERROR_FEATURE: u8 = 0xFF;
const PING_MARK: u8 = 0x5A;
/// Marks our questions, so answers to G HUB on the same device are not taken for ours.
const CALLER: u8 = 0x0A;
const WIRED: u8 = 0xFF;
const RECEIVER_SLOTS: u8 = 6;
const DEVICE_NAME: u16 = 0x0005;
const BATTERY_LEVEL: u16 = 0x1000;
const BATTERY_VOLTAGE: u16 = 0x1001;
const UNIFIED_BATTERY: u16 = 0x1004;
const KIND_MOUSE: u8 = 3;
const KIND_TRACKBALL: u8 = 5;
/// For each question; a receiver has up to six slots, and an empty one stays silent.
const ANSWER: Duration = Duration::from_millis(500);

/// Li-ion discharge curve (Solaar) for the mice that only report millivolts.
const CURVE: [(i32, i32); 13] = [
    (4186, 100),
    (4067, 90),
    (3989, 80),
    (3922, 70),
    (3859, 60),
    (3811, 50),
    (3778, 40),
    (3751, 30),
    (3717, 20),
    (3671, 10),
    (3646, 5),
    (3579, 2),
    (3500, 0),
];

/// HID++ 2.0: a 20-byte report of 0x11, the device, the feature's place, the function with the caller, and the
/// parameters. Features are found by id, so no list of models is needed. Layouts as in Solaar (hidpp20.py).
struct Hidpp {
    device: Owned<HANDLE>,
    done: Owned<HANDLE>,
    index: u8,
}

impl Hidpp {
    fn speaks(c: &HIDP_CAPS) -> bool {
        c.UsagePage >= 0xFF00
            && c.InputReportByteLength as usize == REPORT
            && c.OutputReportByteLength as usize == REPORT
    }

    fn read(path: &HSTRING, product: u16) -> Result<Option<Reading>> {
        let access = GENERIC_READ.0 | GENERIC_WRITE.0;
        let mut mouse = Self {
            device: open(path, access, FILE_FLAG_OVERLAPPED)?,
            done: unsafe { Owned::new(CreateEventW(None, true, false, None)?) },
            index: WIRED,
        };
        // Receivers (products C5xx) number the devices paired with them; a cable or Bluetooth is the mouse itself.
        let slots = if product >> 8 == 0xC5 {
            1..=RECEIVER_SLOTS
        } else {
            WIRED..=WIRED
        };
        for slot in slots {
            mouse.index = slot;
            if mouse.ask(0, 1, &[0, 0, PING_MARK])?.is_none() {
                continue;
            }
            if let Some(reading) = mouse.mouse()? {
                return Ok(Some(reading));
            }
        }
        Ok(None)
    }

    fn mouse(&self) -> Result<Option<Reading>> {
        let name = self.feature(DEVICE_NAME)?;
        if name == 0 {
            return Ok(None);
        }
        // A receiver may also carry a keyboard.
        let kind = self.ask(name, 2, &[])?.map(|kind| kind[4]);
        if !matches!(kind, Some(KIND_MOUSE | KIND_TRACKBALL)) {
            return Ok(None);
        }
        let Some((percent, charging)) = self.battery()? else {
            return Ok(None);
        };
        Ok(Some(Reading {
            name: self.name(name)?,
            percent: percent.clamp(0, 100),
            charging,
        }))
    }

    fn battery(&self) -> Result<Option<(i32, bool)>> {
        let unified = self.feature(UNIFIED_BATTERY)?;
        if unified != 0 {
            let answer = self.ask(unified, 1, &[])?;
            return Ok(answer.map(|r| {
                // Some models give only a rough level, as one bit.
                let percent = match (r[4], r[5]) {
                    (0, 8) => 90,
                    (0, 4) => 50,
                    (0, 2) => 20,
                    (0, 1) => 5,
                    (percent, _) => percent as i32,
                };
                (percent, (1..=4).contains(&r[6]))
            }));
        }
        let voltage = self.feature(BATTERY_VOLTAGE)?;
        if voltage != 0 {
            let answer = self.ask(voltage, 0, &[])?;
            return Ok(answer.map(|r| {
                let millivolts = (r[4] as i32) << 8 | r[5] as i32;
                (from_voltage(millivolts), r[6] & 0x80 != 0)
            }));
        }
        let level = self.feature(BATTERY_LEVEL)?;
        if level != 0 {
            let answer = self.ask(level, 0, &[])?.filter(|r| r[4] != 0);
            return Ok(answer.map(|r| (r[4] as i32, (1..=4).contains(&r[6]))));
        }
        Ok(None)
    }

    fn name(&self, feature: u8) -> Result<String> {
        let length = self.ask(feature, 0, &[])?.map_or(0, |r| r[4] as usize);
        let mut name = Vec::new();
        while name.len() < length {
            let Some(part) = self.ask(feature, 1, &[name.len() as u8])? else {
                break;
            };
            let end = REPORT.min(4 + length - name.len());
            name.extend_from_slice(&part[4..end]);
        }
        let name = String::from_utf8_lossy(&name);
        Ok(name.trim_end_matches('\0').into())
    }

    /// Where the device keeps a feature; 0 when it has none.
    fn feature(&self, id: u16) -> Result<u8> {
        let answer = self.ask(0, 0, &id.to_be_bytes())?;
        Ok(answer.map_or(0, |r| r[4]))
    }

    /// The answer, its parameters from byte 4 on; none when the device refuses or stays silent.
    fn ask(&self, feature: u8, function: u8, parameters: &[u8]) -> Result<Option<Report>> {
        let mut question = [0u8; REPORT];
        question[..4].copy_from_slice(&[LONG_REPORT, self.index, feature, function << 4 | CALLER]);
        question[4..4 + parameters.len()].copy_from_slice(parameters);
        let until = Instant::now() + ANSWER;
        let write =
            |o: *mut OVERLAPPED| unsafe { WriteFile(*self.device, Some(&question), None, Some(o)) };
        if !self.finish(until, write)? {
            return Ok(None);
        }
        let mut answer = [0u8; REPORT];
        loop {
            let place: *mut Report = &mut answer;
            let read = |o: *mut OVERLAPPED| unsafe {
                ReadFile(*self.device, Some(&mut *place), None, Some(o))
            };
            // Asleep, or nothing paired in this slot.
            if !self.finish(until, read)? {
                return Ok(None);
            }
            if answer[1] != self.index {
                continue;
            }
            if answer[2..4] == question[2..4] {
                return Ok(Some(answer));
            }
            if answer[2] == ERROR_FEATURE && answer[3..5] == question[2..4] {
                return Ok(None);
            }
        }
    }

    /// Waits for what `start` begins; false when the time is over.
    fn finish(
        &self,
        until: Instant,
        start: impl FnOnce(*mut OVERLAPPED) -> Result<()>,
    ) -> Result<bool> {
        let mut state = OVERLAPPED {
            hEvent: *self.done,
            ..Default::default()
        };
        match start(&mut state) {
            Err(e) if e.code() != ERROR_IO_PENDING.to_hresult() => return Err(e),
            _ => {}
        }
        let left = until.saturating_duration_since(Instant::now());
        let mut moved = 0;
        unsafe {
            let left = left.as_millis() as u32;
            let done = GetOverlappedResultEx(*self.device, &state, &mut moved, left, false);
            let Err(e) = done else { return Ok(true) };
            let late = [
                HRESULT::from_win32(WAIT_TIMEOUT.0),
                ERROR_IO_INCOMPLETE.to_hresult(),
            ];
            if !late.contains(&e.code()) {
                return Err(e);
            }
            // The device writes into our memory until it has really stopped.
            if let Err(e) = CancelIoEx(*self.device, Some(&state)) {
                log::debug(format!("a question to a mouse had ended already: {e}"));
            }
            let _ = GetOverlappedResult(*self.device, &state, &mut moved, true);
        }
        Ok(false)
    }
}

fn from_voltage(millivolts: i32) -> i32 {
    if millivolts >= CURVE[0].0 {
        return 100;
    }
    for pair in CURVE.windows(2) {
        let [(high, full), (low, empty)] = [pair[0], pair[1]];
        if millivolts >= low {
            return empty + (full - empty) * (millivolts - low) / (high - low);
        }
    }
    0
}

/// A 90-byte feature report. The transaction id depends on the model's generation, hence the list of products.
/// Commands, ids and waits from OpenRazer (razermouse_driver.c, razerchromacommon.c).
mod razer {
    use super::*;

    const REPORT: usize = 90;
    const POWER: u8 = 0x07;
    const GET_LEVEL: u8 = 0x80;
    const GET_CHARGING: u8 = 0x84;
    const NEW: u8 = 0x00;
    const BUSY: u8 = 0x01;
    const DONE: u8 = 0x02;
    /// OpenRazer waits 60 ms for most receivers and 400 ms for the slowest; we look again instead.
    const WAIT: Duration = Duration::from_millis(60);
    const TRIES: usize = 8;

    const OLDEST: &[u16] = &[
        0x001F, 0x0024, 0x0025, 0x0032, 0x003E, 0x003F, 0x0044, 0x0045, 0x007A, 0x007B, 0x0083,
    ];
    const OLDER: &[u16] = &[0x0059, 0x005A, 0x0072, 0x0073, 0x007C, 0x007D];
    /// 0x00C0 and 0x00C1 are the Viper V3 Pro, on its cable and its receiver.
    const NEWER: &[u16] = &[
        0x0062, 0x006F, 0x0070, 0x0077, 0x0080, 0x0086, 0x0088, 0x008F, 0x0090, 0x0094, 0x0095,
        0x009A, 0x009C, 0x009E, 0x009F, 0x00A5, 0x00A6, 0x00A7, 0x00A8, 0x00AA, 0x00AB, 0x00AF,
        0x00B0, 0x00B3, 0x00B4, 0x00B6, 0x00B7, 0x00B8, 0x00B9, 0x00BE, 0x00BF, 0x00C0, 0x00C1,
        0x00C2, 0x00C3, 0x00C4, 0x00C5, 0x00C7, 0x00C8, 0x00CC, 0x00CD, 0x00D0, 0x00D1, 0x00D3,
        0x00D4, 0x00D6, 0x00D7, 0x00DA, 0x00DB, 0x00DE, 0x00DF, 0x00E0, 0x00E5, 0x00E6,
    ];

    pub fn transaction(product: u16) -> Option<u8> {
        let groups = [(0xFF, OLDEST), (0x3F, OLDER), (0x1F, NEWER)];
        let group = groups.iter().find(|(_, all)| all.contains(&product));
        group.map(|(id, _)| *id)
    }

    pub fn speaks(c: &HIDP_CAPS) -> bool {
        c.FeatureReportByteLength as usize == REPORT + 1
    }

    pub fn read(path: &HSTRING, product: u16) -> Result<Option<Reading>> {
        let Some(id) = transaction(product) else {
            return Ok(None);
        };
        let h = open(path, 0, FILE_FLAGS_AND_ATTRIBUTES(0))?;
        // 0 is what a receiver gives while its mouse is off; a mouse that is really empty does not answer.
        let Some(level) = ask(*h, id, GET_LEVEL)?.filter(|level| *level > 0) else {
            return Ok(None);
        };
        let mut name = [0u16; 128];
        let size = size_of_val(&name) as u32;
        let named = unsafe { HidD_GetProductString(*h, name.as_mut_ptr().cast(), size) };
        let name = String::from_utf16_lossy(name.split(|c| *c == 0).next().unwrap_or(&[]));
        let name = Some(name.trim()).filter(|n| named.as_bool() && !n.is_empty());
        Ok(Some(Reading {
            name: name.unwrap_or("Razer").into(),
            percent: (level as f32 * 100.0 / 255.0).round() as i32,
            charging: ask(*h, id, GET_CHARGING)? == Some(1),
        }))
    }

    fn ask(h: HANDLE, id: u8, command: u8) -> Result<Option<u8>> {
        let report = question(id, command);
        let length = report.len() as u32;
        if !unsafe { HidD_SetFeature(h, report.as_ptr().cast(), length) }.as_bool() {
            return Err(Error::from_win32());
        }
        for _ in 0..TRIES {
            std::thread::sleep(WAIT);
            let mut answer = [0u8; REPORT + 1];
            if !unsafe { HidD_GetFeature(h, answer.as_mut_ptr().cast(), length) }.as_bool() {
                return Err(Error::from_win32());
            }
            // Synapse may have asked something else in between.
            if matches!(answer[1], NEW | BUSY) || answer[7..9] != [POWER, command] {
                continue;
            }
            return Ok((answer[1] == DONE).then_some(answer[10]));
        }
        Ok(None)
    }

    /// The report id (0) comes first, so every place is one more than in OpenRazer's struct.
    pub fn question(id: u8, command: u8) -> [u8; REPORT + 1] {
        let mut r = [0u8; REPORT + 1];
        (r[2], r[6], r[7], r[8]) = (id, 2, POWER, command);
        r[89] = r[3..89].iter().fold(0, |sum, b| sum ^ b);
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_voltage_curve_is_followed_between_its_points() {
        let all = [5000, 4186, 4067, 3958, 3500, 3000].map(from_voltage);
        assert_eq!(all, [100, 100, 90, 75, 0, 0]);
    }

    #[test]
    fn razer_questions_carry_their_checksum() {
        let q = razer::question(0x1F, 0x80);
        assert_eq!((q[0], q[2], q[6], q[7], q[8]), (0, 0x1F, 2, 7, 0x80));
        assert_eq!(q[89], 2 ^ 7 ^ 0x80);
        assert_eq!(razer::transaction(0x00C1), Some(0x1F));
        assert_eq!(razer::transaction(0x1234), None);
    }
}
