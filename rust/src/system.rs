//! How busy the computer is: processor, memory, network and battery.

use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, FILETIME, NO_ERROR, WIN32_ERROR};
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::AF_UNSPEC;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::core::Result;

pub const CPU_EVERY: Duration = Duration::from_secs(1);
pub const MEMORY_EVERY: Duration = Duration::from_secs(2);
pub const NETWORK_EVERY: Duration = Duration::from_secs(1);
pub const BATTERY_EVERY: Duration = Duration::from_secs(30);

/// The share of time that is not idle, since the last look.
#[derive(Default)]
pub struct Cpu {
    /// Idle and all of it.
    before: Option<(u64, u64)>,
}

impl Cpu {
    /// Percent; none at the first look.
    pub fn read(&mut self) -> Result<Option<i32>> {
        let [mut idle, mut kernel, mut user] = [FILETIME::default(); 3];
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user))? };
        let count = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
        // The kernel's time includes the idle time.
        Ok(self.next(count(idle), count(kernel) + count(user)))
    }

    fn next(&mut self, idle: u64, all: u64) -> Option<i32> {
        let (idle_before, all_before) = self.before.replace((idle, all))?;
        let (idle, all) = (idle - idle_before, all - all_before);
        (all > 0).then(|| (100.0 * all.saturating_sub(idle) as f64 / all as f64).round() as i32)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Memory {
    pub percent: i32,
    pub used_gb: f64,
    pub all_gb: f64,
}

pub fn memory() -> Result<Memory> {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut m)? };
    Ok(Memory {
        percent: m.dwMemoryLoad as i32,
        used_gb: (m.ullTotalPhys - m.ullAvailPhys) as f64 / GB,
        all_gb: m.ullTotalPhys as f64 / GB,
    })
}

/// Bytes per second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Traffic {
    pub down: f64,
    pub up: f64,
}

/// Received and sent over the adapters that are up and have a gateway: those lead to the internet, unlike loopback and
/// the virtual ones between the computer and its guests.
#[derive(Default)]
pub struct Network {
    before: HashMap<u64, (u64, u64)>,
    read: Option<Instant>,
}

impl Network {
    /// None at the first look.
    pub fn read(&mut self) -> Result<Option<Traffic>> {
        let counts = counts()?;
        let since = self.read.replace(Instant::now()).map(|t| t.elapsed());
        let (down, up) = self.next(counts);
        Ok(since
            .map(|t| t.as_secs_f64())
            .filter(|seconds| *seconds > 0.0)
            .map(|seconds| Traffic {
                down: down as f64 / seconds,
                up: up as f64 / seconds,
            }))
    }

    /// What came and went since the last counts.
    fn next(&mut self, counts: HashMap<u64, (u64, u64)>) -> (u64, u64) {
        let mut sum = (0, 0);
        for (adapter, now) in &counts {
            if let Some(before) = self.before.get(adapter) {
                // An adapter counts from zero again when it reconnects; that is no traffic.
                sum.0 += now.0.saturating_sub(before.0);
                sum.1 += now.1.saturating_sub(before.1);
            }
        }
        self.before = counts;
        sum
    }
}

/// Bytes in and out by adapter.
fn counts() -> Result<HashMap<u64, (u64, u64)>> {
    /// What most computers need; more is asked for if it is not enough.
    const FIRST_GUESS: u32 = 16 * 1024;
    let flags = GAA_FLAG_INCLUDE_GATEWAYS
        | GAA_FLAG_SKIP_ANYCAST
        | GAA_FLAG_SKIP_MULTICAST
        | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size = FIRST_GUESS;
    let list = loop {
        let mut list = vec![0u64; size.div_ceil(8) as usize];
        let first = list.as_mut_ptr().cast();
        let family = AF_UNSPEC.0 as u32;
        let got = unsafe { GetAdaptersAddresses(family, flags, None, Some(first), &mut size) };
        match WIN32_ERROR(got) {
            NO_ERROR => break list,
            ERROR_BUFFER_OVERFLOW => {}
            // Such as no adapter at all.
            _ => return Ok(HashMap::new()),
        }
    };
    let mut counts = HashMap::new();
    let mut next: *const IP_ADAPTER_ADDRESSES_LH = list.as_ptr().cast();
    while let Some(adapter) = unsafe { next.as_ref() } {
        next = adapter.Next;
        let local = matches!(adapter.IfType, IF_TYPE_SOFTWARE_LOOPBACK | IF_TYPE_TUNNEL);
        if adapter.OperStatus != IfOperStatusUp || local || adapter.FirstGatewayAddress.is_null() {
            continue;
        }
        let mut row = MIB_IF_ROW2 {
            InterfaceLuid: adapter.Luid,
            ..Default::default()
        };
        unsafe { GetIfEntry2(&mut row).ok()? };
        counts.insert(unsafe { adapter.Luid.Value }, (row.InOctets, row.OutOctets));
    }
    Ok(counts)
}

/// "999 B/s", "12.3 KB/s", "4.5 MB/s".
pub fn rate(bytes: f64) -> String {
    const K: f64 = 1024.0;
    if bytes < K {
        format!("{bytes:.0} B/s")
    } else if bytes < K * K {
        format!("{} KB/s", tenths(bytes / K))
    } else {
        format!("{} MB/s", tenths(bytes / (K * K)))
    }
}

/// One digit after the point, unless it is 0.
pub fn tenths(value: f64) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").map_or(text.clone(), Into::into)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Battery {
    pub percent: i32,
    pub charging: bool,
    pub plugged: bool,
    pub saver: bool,
    pub seconds_left: Option<u32>,
}

const CHARGING: u8 = 8;
const NO_BATTERY: u8 = 128;
const UNKNOWN: u8 = 255;

fn power() -> Result<SYSTEM_POWER_STATUS> {
    let mut status = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut status)? };
    Ok(status)
}

pub fn has_battery() -> bool {
    power().is_ok_and(|s| !matches!(s.BatteryFlag, NO_BATTERY | UNKNOWN))
}

/// None while its charge is unknown.
pub fn battery() -> Result<Option<Battery>> {
    let s = power()?;
    Ok((s.BatteryLifePercent <= 100).then(|| Battery {
        percent: s.BatteryLifePercent as i32,
        charging: s.BatteryFlag & CHARGING != 0,
        plugged: s.ACLineStatus == 1,
        saver: s.SystemStatusFlag == 1,
        seconds_left: (s.BatteryLifeTime != u32::MAX).then_some(s.BatteryLifeTime),
    }))
}

impl Battery {
    pub fn state(&self) -> String {
        match self.seconds_left {
            _ if self.charging => "충전 중".into(),
            _ if self.plugged => "전원 연결됨".into(),
            Some(left) if left > 0 => {
                format!("{}시간 {}분 남음", left / 3600, left / 60 % 60)
            }
            _ if self.saver => "절약 모드".into(),
            _ => "배터리 사용 중".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processor_is_measured_between_two_looks() {
        let mut cpu = Cpu::default();
        assert_eq!(cpu.next(100, 200), None);
        assert_eq!(cpu.next(175, 300), Some(25));
        assert_eq!(cpu.next(175, 300), None);
    }

    #[test]
    fn an_adapter_that_starts_anew_is_no_traffic() {
        let mut network = Network::default();
        network.next(HashMap::from([(1, (100, 10)), (2, (5000, 5000))]));
        let sum = network.next(HashMap::from([(1, (150, 30)), (2, (0, 0)), (3, (9, 9))]));
        assert_eq!(sum, (50, 20));
    }

    #[test]
    fn rates_are_short() {
        let all = [0.4, 1023.0, 1024.0, 12_700.0, 5.0 * 1024.0 * 1024.0];
        let texts = ["0 B/s", "1023 B/s", "1 KB/s", "12.4 KB/s", "5 MB/s"];
        assert_eq!(all.map(rate), texts);
    }

    #[test]
    fn windows_answers() {
        assert!(memory().unwrap().all_gb > 0.5);
        assert_eq!(Cpu::default().read().unwrap(), None);
        Network::default().read().unwrap();
        assert_eq!(battery().unwrap().is_some() && has_battery(), has_battery());
    }
}
