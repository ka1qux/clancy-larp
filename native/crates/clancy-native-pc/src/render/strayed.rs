//! What Windows has moved out of the card's memory (`docs/PC_RENDER.md`, "What Windows moved out comes back").
//!
//! For a moment the programs of a PC want more of the card than it has: Windows puts some of it into ordinary memory, where the card reads it over the
//! bus, and leaves it there when there is room again. Its answer to a program that asks how much it has (DXGI's) counts that as if it still lay on the card.
//! The counters Task Manager reads know better: the PC's memory that this process has in use for the card grows by it.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, Once, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Pageable};
use windows_sys::Win32::System::Performance::*;

use super::card;

/// How often the counters are read.
const EVERY: Duration = Duration::from_secs(3);

/// Less than this is not spoken of: the two answers it is the difference of are not from the same moment.
pub(crate) const WORTH_A_WORD: u64 = 64 << 20;
/// Still outside the card after file textures moved: reclaim active render targets and ray heaps.
pub(super) const RECLAIM_OUTSIDE: u64 = 128 << 20;
/// Outside threshold that triggers a hot-resource residency reclaim even when VRAM is at/over budget
/// (e.g. 8 GB cards where WDDM demoted hot render targets during a mission/cutscene spike and never promotes them back).
pub(super) const RECLAIM_FORCED_OUTSIDE: u64 = 256 << 20;
/// Room required under the card's budget to reclaim demoted allocations on the normal path.
pub(super) const RECLAIM_ROOM: u64 = 128 << 20;
/// Minimum interval between routine reclaim passes.
const RECLAIM_COOLDOWN: Duration = Duration::from_secs(60);
/// Shorter cooldown when Windows just evicted another >= 32 MiB since the last reclaim pass.
const RECLAIM_SPIKE_COOLDOWN: Duration = Duration::from_secs(10);
const RECLAIM_SPIKE_BYTES: u64 = 32 << 20;
/// Pageables evicted and made resident together per batch.
const RECLAIM_CHUNK: usize = 16;

static BYTES: AtomicU64 = AtomicU64::new(0);
static RECLAIM_WANTED: AtomicBool = AtomicBool::new(false);
static LAST_RECLAIM: Mutex<Option<(Instant, u64, bool)>> = Mutex::new(None);

/// Bytes of ours that count as the card's and lie outside, when that was looked at last.
pub(crate) fn bytes() -> u64 {
    BYTES.load(Relaxed)
}

/// `CLANCY_CARD_RECLAIM=0`: never evict and re-make-resident active render targets/ray heaps.
pub(super) fn reclaim_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| !std::env::var("CLANCY_CARD_RECLAIM").is_ok_and(|v| matches!(v.trim(), "0" | "off")))
}

/// Schedules a one-shot residency reclaim at the next frame boundary.
pub(super) fn ask_reclaim() {
    if reclaim_on() {
        RECLAIM_WANTED.store(true, Relaxed);
    }
}

/// Pure policy check for whether a residency reclaim pass should run now.
fn should_reclaim(requested: bool, outside: u64, used: u64, room: u64, small_card: bool, last: Option<(Duration, u64, bool)>) -> bool {
    let has_headroom = used.saturating_add(RECLAIM_ROOM) <= room;
    let threshold = if small_card { WORTH_A_WORD } else { RECLAIM_OUTSIDE };
    let should = ((requested || outside >= threshold) && has_headroom) || outside >= RECLAIM_FORCED_OUTSIDE;
    if !should {
        return false;
    }
    if let Some((elapsed, prev_outside, prev_had_headroom)) = last {
        let spiked = outside >= prev_outside.saturating_add(RECLAIM_SPIKE_BYTES);
        let headroom_opened = !prev_had_headroom && has_headroom;
        let wait = if spiked || headroom_opened { RECLAIM_SPIKE_COOLDOWN } else { RECLAIM_COOLDOWN };
        if elapsed < wait {
            return false;
        }
    }
    true
}

/// Takes a pending reclaim request, or triggers one automatically when significant VRAM has been
/// demoted to system RAM (`outside >= 64 MiB` on small cards or `128 MiB` otherwise with headroom,
/// or `outside >= RECLAIM_FORCED_OUTSIDE` on a full card so hot allocations are promoted back ahead
/// of cold textures), respecting cooldown.
pub(super) fn take_reclaim_if_needed(outside: u64, used: u64, room: u64) -> bool {
    if !reclaim_on() {
        return false;
    }
    let requested = RECLAIM_WANTED.swap(false, Relaxed);
    let mut last = LAST_RECLAIM.lock().unwrap_or_else(|e| e.into_inner());
    let prev = last.map(|(when, prev_outside, prev_headroom)| (when.elapsed(), prev_outside, prev_headroom));
    if !should_reclaim(requested, outside, used, room, card::small(), prev) {
        return false;
    }
    let has_headroom = used.saturating_add(RECLAIM_ROOM) <= room;
    *last = Some((Instant::now(), outside, has_headroom));
    true
}

fn evict_and_make_resident_batch(device: &ID3D12Device, items: &[(ID3D12Pageable, u64)], stop_on_full: bool) -> (usize, u64) {
    let (mut count, mut bytes) = (0usize, 0u64);
    for chunk in items.chunks(RECLAIM_CHUNK) {
        let list: Vec<Option<ID3D12Pageable>> = chunk.iter().map(|(p, _)| Some(p.clone())).collect();
        // SAFETY: caller holds all queues idle; every pageable in `list` is live for the call.
        // Evict + MakeResident preserves contents and GPU VAs.
        if let Err(why) = unsafe { device.Evict(&list) } {
            tracing::warn!("PC renderer: residency reclaim chunk Evict failed ({why}); retrying individually");
            for (p, size) in chunk {
                let single = [Some(p.clone())];
                if unsafe { device.Evict(&single) }.is_err() {
                    continue;
                }
                if unsafe { device.MakeResident(&single) }.is_ok() {
                    count += 1;
                    bytes += *size;
                } else if stop_on_full {
                    return (count, bytes);
                }
            }
            continue;
        }
        if let Err(why) = unsafe { device.MakeResident(&list) } {
            tracing::warn!("PC renderer: residency reclaim chunk MakeResident failed ({why}); retrying individually");
            let mut full = false;
            for (p, size) in chunk {
                let single = [Some(p.clone())];
                if unsafe { device.MakeResident(&single) }.is_ok() {
                    count += 1;
                    bytes += *size;
                } else if stop_on_full {
                    full = true;
                }
            }
            if full {
                return (count, bytes);
            }
            continue;
        }
        count += chunk.len();
        bytes += chunk.iter().map(|(_, b)| *b).sum::<u64>();
    }
    (count, bytes)
}

/// Evicts and immediately makes resident `hot` (and optionally `low_files`) while the GPU is idle,
/// prompting WDDM to promote allocations that were demoted to system RAM back into local VRAM.
/// `cold` and `low_files` are explicitly set to `D3D12_RESIDENCY_PRIORITY_LOW` so WDDM always
/// sacrifices streamed file textures before hot render targets, RT structures, and buffer heaps.
/// Returns `(hot_reclaimed_count, file_reclaimed_count, total_reclaimed_bytes)`.
pub(super) fn reclaim_pageables(
    device: &ID3D12Device,
    hot: &[(ID3D12Pageable, u64)],
    low_files: &[(ID3D12Pageable, u64)],
    cold: &[ID3D12Pageable],
    reclaim_files: bool,
) -> (usize, usize, u64) {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESIDENCY_PRIORITY_HIGH, D3D12_RESIDENCY_PRIORITY_LOW, ID3D12Device1,
    };
    use windows::core::Interface;
    if let Ok(dev1) = device.cast::<ID3D12Device1>() {
        if !cold.is_empty() {
            let list: Vec<Option<ID3D12Pageable>> = cold.iter().map(|p| Some(p.clone())).collect();
            let prios = vec![D3D12_RESIDENCY_PRIORITY_LOW; list.len()];
            // SAFETY: live pageables; both slices live for the call.
            let _ = unsafe { dev1.SetResidencyPriority(list.len() as u32, list.as_ptr(), prios.as_ptr()) };
        }
        if !low_files.is_empty() {
            let list: Vec<Option<ID3D12Pageable>> = low_files.iter().map(|(p, _)| Some(p.clone())).collect();
            let prios = vec![D3D12_RESIDENCY_PRIORITY_LOW; list.len()];
            // SAFETY: live pageables; both slices live for the call.
            let _ = unsafe { dev1.SetResidencyPriority(list.len() as u32, list.as_ptr(), prios.as_ptr()) };
        }
        if !hot.is_empty() {
            let list: Vec<Option<ID3D12Pageable>> = hot.iter().map(|(p, _)| Some(p.clone())).collect();
            let prios = vec![D3D12_RESIDENCY_PRIORITY_HIGH; list.len()];
            // SAFETY: live pageables; both slices live for the call.
            let _ = unsafe { dev1.SetResidencyPriority(list.len() as u32, list.as_ptr(), prios.as_ptr()) };
        }
    }
    let (hot_count, hot_bytes) = evict_and_make_resident_batch(device, hot, false);
    let (file_count, file_bytes) = if reclaim_files && !low_files.is_empty() {
        evict_and_make_resident_batch(device, low_files, true)
    } else {
        (0, 0)
    };
    (hot_count, file_count, hot_bytes + file_bytes)
}

/// Looks at it from now on, on a thread of its own: Windows takes its time with its counters. (Wine has none of them.)
pub(super) fn begin(card: LUID) {
    static BEGUN: Once = Once::new();
    BEGUN.call_once(|| {
        if !crate::panels::on_wine() {
            let _ = std::thread::Builder::new().name("pc-strayed".into()).spawn(move || watch(card));
        }
    });
}

fn watch(luid: LUID) {
    let (mut counter, mut usual) = (None, None);
    loop {
        std::thread::sleep(EVERY);
        // (By now there is a card.)
        if card::shares_memory() {
            tracing::info!("PC renderer: the card shares the PC's memory: nothing counts as moved out of it");
            return;
        }
        // (There is no counter until the card has given this process something.)
        if counter.is_none() {
            counter = Counter::of(luid);
        }
        let Some((shared, [_, _, beside])) = counter.as_ref().and_then(Counter::read).zip(card::memory()) else { continue };
        BYTES.store(outside(shared, beside, &mut usual), Relaxed);
    }
}

/// The counter has `shared`, DXGI `beside`. A little more is always there, for what is none of ours to place: the least there ever was.
fn outside(shared: u64, beside: u64, usual: &mut Option<u64>) -> u64 {
    let more = shared.saturating_sub(beside);
    let least = usual.map_or(more, |u| u.min(more));
    *usual = Some(least);
    more - least
}

/// `\GPU Process Memory(..)\Shared Usage` of this process. Its query is closed with it.
struct Counter {
    query: PDH_HQUERY,
    counter: PDH_HCOUNTER,
}

impl Counter {
    fn of(card: LUID) -> Option<Counter> {
        let path = format!(
            "\\GPU Process Memory(pid_{}_luid_0x{:08X}_0x{:08X}_phys_0)\\Shared Usage\0",
            std::process::id(),
            card.HighPart,
            card.LowPart
        );
        let path: Vec<u16> = path.encode_utf16().collect();
        let mut it = Counter { query: std::ptr::null_mut(), counter: std::ptr::null_mut() };
        // SAFETY: room for both handles, and a text with an end.
        unsafe {
            if PdhOpenQueryW(std::ptr::null(), 0, &mut it.query) != 0 {
                return None;
            }
            (PdhAddEnglishCounterW(it.query, path.as_ptr(), 0, &mut it.counter) == 0).then_some(())?;
        }
        it.read().map(|_| it)
    }

    fn read(&self) -> Option<u64> {
        let mut value = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: the query's own counter, and room for the value, asked for as a large integer.
        unsafe {
            let good = PdhCollectQueryData(self.query) == 0
                && PdhGetFormattedCounterValue(self.counter, PDH_FMT_LARGE, std::ptr::null_mut(), &mut value) == 0
                && value.CStatus <= 1;
            good.then(|| value.Anonymous.largeValue.max(0) as u64)
        }
    }
}

impl Drop for Counter {
    fn drop(&mut self) {
        if !self.query.is_null() {
            // SAFETY: opened above, and nobody has it any more.
            unsafe { PdhCloseQuery(self.query) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testgpu::Gpu;
    use super::*;

    #[test]
    fn what_is_always_there_does_not_count() {
        let mut usual = None;
        let seen = [(1748, 1720), (1717, 1689), (2607, 1745), (1773, 1745)].map(|(shared, beside)| outside(shared, beside, &mut usual));
        assert_eq!(seen, [0, 0, 834, 0]);
    }

    #[test]
    fn windows_knows_what_this_process_has() {
        let Some(gpu) = Gpu::get() else { return };
        // SAFETY: a plain question.
        let luid = unsafe { gpu.device.GetAdapterLuid() };
        let counter = Counter::of(luid).expect("the counter of this process");
        println!("{} MiB of the PC's memory for the card", counter.read().expect("its value") >> 20);
    }

    #[test]
    fn evict_and_make_resident_keeps_contents_and_address() {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::core::Interface;
        let Some(gpu) = Gpu::get() else { return };
        let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 65536,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut res: Option<ID3D12Resource> = None;
        unsafe { gpu.device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut res) }.unwrap();
        let res = res.unwrap();
        let va_before = unsafe { res.GetGPUVirtualAddress() };
        let pageable: ID3D12Pageable = res.cast().unwrap();
        let (n, f, b) = reclaim_pageables(&gpu.device, &[(pageable, 65536)], &[], &[], true);
        assert_eq!((n, f, b), (1, 0, 65536));
        assert_eq!(unsafe { res.GetGPUVirtualAddress() }, va_before);
        assert_eq!(gpu.complaints(), Vec::<String>::new());
    }

    #[test]
    fn small_card_reclaim_threshold_and_headroom_transition_retry() {
        let mib = |n: u64| n << 20;
        let room = mib(7030);
        let used_headroom = mib(6500);
        let used_full = mib(6980);
        // Small card triggers at 64 MiB when headroom is available; large card waits for 128 MiB.
        assert!(should_reclaim(false, mib(64), used_headroom, room, true, None));
        assert!(!should_reclaim(false, mib(63), used_headroom, room, true, None));
        assert!(!should_reclaim(false, mib(64), used_headroom, room, false, None));
        assert!(should_reclaim(false, mib(128), used_headroom, room, false, None));
        // Forced reclaim on a full card only kicks in at 256 MiB.
        assert!(!should_reclaim(false, mib(192), used_full, room, true, None));
        assert!(should_reclaim(false, mib(256), used_full, room, true, None));
        // Transitioning from !prev_had_headroom -> has_headroom retries after 10s instead of 60s.
        assert!(!should_reclaim(false, mib(192), used_headroom, room, true, Some((Duration::from_secs(9), mib(256), false))));
        assert!(should_reclaim(false, mib(192), used_headroom, room, true, Some((Duration::from_secs(10), mib(256), false))));
        // Normal cooldown stays 60s when headroom did not newly open and outside did not spike.
        assert!(!should_reclaim(false, mib(192), used_headroom, room, true, Some((Duration::from_secs(30), mib(192), true))));
        assert!(should_reclaim(false, mib(192), used_headroom, room, true, Some((Duration::from_secs(60), mib(192), true))));
    }
}
