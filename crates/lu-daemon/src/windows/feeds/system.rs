//! Load of CPU, GPU, memory and network.

use super::{super::util::from_wide, Courier, Stop};
use anyhow::Result;
use serde_json::json;
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::FILETIME,
        Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1},
        NetworkManagement::IpHelper::{FreeMibTable, GetIfTable2, MIB_IF_ROW2},
        System::{
            Performance::*,
            Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
            Threading::GetSystemTimes,
        },
    },
    core::w,
};

const INTERVAL: Duration = Duration::from_secs(1);
const MB: u64 = 1024 * 1024;
const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
const OPERATIONAL: i32 = 1;

pub fn run(stop: &Stop) -> Result<()> {
    let courier = Courier::new("system", |f| f.system_information);
    let (cpu_name, gpu_name) = (cpu_name(), gpu_name());
    let mut cpu = CpuTimes::now();
    let mut net = network();
    let mut time = Instant::now();
    let gpu = GpuCounter::new();
    while !stop.wait(INTERVAL) {
        let new_cpu = CpuTimes::now();
        let new_net = network();
        let seconds = time.elapsed().as_secs_f64().max(0.001);
        time = Instant::now();
        let rate = |new: u64, old: u64| (new.saturating_sub(old) as f64 / seconds).round();
        let mut memory = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        unsafe { GlobalMemoryStatusEx(&mut memory) }?;
        let info = json!({
            "NameCpu": cpu_name,
            "NameGpu": gpu_name,
            "NameNetCard": new_net.name,
            "CurrentCpu": new_cpu.load_since(&cpu),
            "CurrentGpu3D": gpu.as_ref().map_or(0.0, GpuCounter::load),
            "CurrentRamAvail": memory.ullAvailPhys / MB,
            "CurrentNetDown": rate(new_net.received, net.received),
            "CurrentNetUp": rate(new_net.sent, net.sent),
            "TotalRam": memory.ullTotalPhys / MB,
        });
        (cpu, net) = (new_cpu, new_net);
        // Pages expect text and parse it themselves.
        courier.send(json!(info.to_string()));
    }
    Ok(())
}

#[derive(Default)]
struct CpuTimes {
    idle: u64,
    total: u64,
}

impl CpuTimes {
    fn now() -> Self {
        let (mut idle, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        let known = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) };
        if known.is_err() {
            return Self::default();
        }
        let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        // Kernel time includes the idle time.
        Self {
            idle: ticks(idle),
            total: ticks(kernel) + ticks(user),
        }
    }

    fn load_since(&self, old: &Self) -> f64 {
        let total = self.total.saturating_sub(old.total);
        let idle = self.idle.saturating_sub(old.idle);
        if total == 0 {
            0.0
        } else {
            round(100.0 * (1.0 - idle as f64 / total as f64))
        }
    }
}

fn round(value: f64) -> f64 {
    (value.clamp(0.0, 100.0) * 10.0).round() / 10.0
}

#[derive(Default)]
struct Network {
    name: String,
    received: u64,
    sent: u64,
}

/// The busiest network card.
fn network() -> Network {
    let mut result = Network::default();
    let mut table = std::ptr::null_mut();
    unsafe {
        if GetIfTable2(&mut table).is_err() || table.is_null() {
            return result;
        }
        let first = (&raw const (*table).Table).cast::<MIB_IF_ROW2>();
        for row in std::slice::from_raw_parts(first, (*table).NumEntries as usize) {
            // Bit 0: real hardware. Bit 1: a filter that counts the same traffic again.
            let flags = row.InterfaceAndOperStatusFlags._bitfield;
            let relevant = flags & 1 != 0
                && flags & 2 == 0
                && row.Type != IF_TYPE_SOFTWARE_LOOPBACK
                && row.OperStatus.0 == OPERATIONAL;
            if relevant && (result.name.is_empty() || row.InOctets > result.received) {
                result = Network {
                    name: from_wide(&row.Description),
                    received: row.InOctets,
                    sent: row.OutOctets,
                };
            }
        }
        FreeMibTable(table.cast());
    }
    result
}

fn cpu_name() -> String {
    let mut buffer = [0u16; 256];
    let mut size = size_of_val(&buffer) as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if result.is_ok() {
        from_wide(&buffer).trim().to_owned()
    } else {
        String::new()
    }
}

fn gpu_name() -> String {
    unsafe {
        CreateDXGIFactory1::<IDXGIFactory1>()
            .and_then(|f| f.EnumAdapters1(0))
            .and_then(|a| a.GetDesc1())
            .map(|d| from_wide(&d.Description))
            .unwrap_or_default()
    }
}

/// Sum of all 3D engines, like the task manager shows it.
struct GpuCounter {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

impl GpuCounter {
    fn new() -> Option<Self> {
        let mut query = PDH_HQUERY::default();
        unsafe {
            if PdhOpenQueryW(None, 0, &mut query) != 0 {
                return None;
            }
            // Closes the query if something goes wrong.
            let mut result = Self {
                query,
                counter: PDH_HCOUNTER::default(),
            };
            let path = w!(r"\GPU Engine(*engtype_3D)\Utilization Percentage");
            if PdhAddEnglishCounterW(query, path, 0, &mut result.counter) != 0 {
                return None;
            }
            // The first value is only a starting point.
            PdhCollectQueryData(query);
            Some(result)
        }
    }

    fn load(&self) -> f64 {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return 0.0;
            }
            let (mut size, mut count) = (0, 0);
            PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, None);
            if size == 0 {
                return 0.0;
            }
            // The items are followed by the text they point to.
            let item = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            let mut buffer: Vec<PDH_FMT_COUNTERVALUE_ITEM_W> =
                Vec::with_capacity((size as usize).div_ceil(item));
            let first = buffer.as_mut_ptr();
            if PdhGetFormattedCounterArrayW(
                self.counter,
                PDH_FMT_DOUBLE,
                &mut size,
                &mut count,
                Some(first),
            ) != 0
            {
                return 0.0;
            }
            let items = std::slice::from_raw_parts(first, count as usize);
            round(items.iter().map(|i| i.FmtValue.Anonymous.doubleValue).sum())
        }
    }
}

impl Drop for GpuCounter {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.query) };
    }
}
