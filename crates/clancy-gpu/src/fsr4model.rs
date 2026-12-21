//! Which of FSR 4's models AMD's upscaler library runs (`CLANCY_FSR4_MODEL`),
//! an experiment, off unless set.
//!
//! `amd_fidelityfx_upscaler_dx12.dll` 4.1 carries four FSR 4 models, each its
//! own provider of the upscaler effect: FP8 (RX 9000), INT8 (RX 7000), an
//! INT8 model made for RX 6000, and a smaller INT8 model ("Lite") made for
//! integrated GPUs. The runtime asks each, in that order, whether it runs on
//! the device (`ffxProvider::IsSupported`, the interface of the SDK's
//! `api/internal/ffx_provider.h`: a virtual destructor, `CanProvide`, then
//! `IsSupported`, third in the table) and takes the first that says yes;
//! its public API names versions, not models, and the four are one version
//! (4.1.2). So the model is chosen here by answering that question for the
//! four: yes for the model asked for, no for the others. The providers'
//! tables are found by their run-time type names in the library's data,
//! and only the one entry of each is replaced; nothing else of the library
//! is touched, and nothing is done unless all four are found in a 4.1
//! library.
//!
//! Only under AMD's runtime on an AMD card it runs FSR 4 on (RX 6000, 7000
//! and 9000), and only where FSR 4 is what the context is made with
//! (`CLANCY_FSR_VERSION`): an FSR 3 context never asks these providers.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicUsize, Ordering::Relaxed};

use crate::amdgen::AmdGen;

/// FSR 4's models in AMD's upscaler library, in the order its runtime asks them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Model {
    Fp8,
    Int8,
    Int8Rdna2,
    Lite,
}

impl Model {
    const ALL: [Model; 4] = [Model::Fp8, Model::Int8, Model::Int8Rdna2, Model::Lite];

    /// The name in `CLANCY_FSR4_MODEL` and in the log.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Model::Fp8 => "fp8",
            Model::Int8 => "int8",
            Model::Int8Rdna2 => "int8-rdna2",
            Model::Lite => "lite",
        }
    }

    /// The run-time type name of the model's provider class in the library.
    fn type_name(self) -> &'static [u8] {
        match self {
            Model::Fp8 => b".?AVffxProvider_FSR4@@",
            Model::Int8 => b".?AVffxProvider_FSR4_Int8@@",
            Model::Int8Rdna2 => b".?AVffxProvider_FSR4_Int8_Navi2@@",
            Model::Lite => b".?AVffxProvider_FSR4Lite_Int8@@",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// What `CLANCY_FSR4_MODEL` asks for: `Ok(None)` for the runtime's own pick
/// (unset, blank or `auto`), `Err` for a word it does not know. FP8 is not
/// offered: it runs only where the runtime takes it by itself.
pub(crate) fn parse(value: Option<&str>) -> Result<Option<Model>, String> {
    let Some(value) = value.map(|v| v.trim().to_ascii_lowercase()).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    match value.as_str() {
        "auto" | "default" => Ok(None),
        "int8" => Ok(Some(Model::Int8)),
        "int8-rdna2" | "int8_rdna2" | "rdna2" => Ok(Some(Model::Int8Rdna2)),
        "lite" | "int8-lite" | "int8_lite" => Ok(Some(Model::Lite)),
        _ => Err(value),
    }
}

/// Whether a model can be asked for on this host: AMD's runtime (`amd`: on an
/// AMD card) on a card it runs FSR 4 on. RX 5000 cards and cards the table
/// of generations does not know (integrated GPUs among them) keep the
/// runtime's own pick.
pub(crate) fn applies(amd: bool, generation: Option<AmdGen>) -> bool {
    amd && matches!(generation, Some(AmdGen::Rdna2 | AmdGen::Rdna3 | AmdGen::Rdna4))
}

/// The answer given for `provider`'s support check with `chosen` asked for:
/// yes for the chosen model alone. `amd_says` is the library's own answer;
/// FP8 needs it (its matrix instructions exist only where the library says
/// so), the INT8 models run on any card [`applies`] lets through.
pub(crate) fn steer(provider: Model, chosen: Model, amd_says: bool) -> bool {
    provider == chosen && (provider != Model::Fp8 || amd_says)
}

/// Whether a library of this file version (`major.minor`) has the four
/// providers in the layout above: 4.1, the line whose interface was read.
pub(crate) fn version_known(major: u16, minor: u16) -> bool {
    major == 4 && minor == 1
}

/// Where a type descriptor with run-time type name `name` lies in `data`
/// (a section of the library at `data_rva`): its offset from the library's
/// base. A descriptor is its table pointer, a spare pointer, then the name,
/// ended by a zero, and 8-aligned. None if absent or found more than once.
pub(crate) fn type_descriptor(data: &[u8], data_rva: u32, name: &[u8]) -> Option<u32> {
    let mut found = None;
    let mut from = 0;
    while let Some(at) = find(&data[from..], name).map(|p| p + from) {
        from = at + 1;
        if at < 16 || data.get(at + name.len()) != Some(&0) {
            continue;
        }
        let rva = data_rva.checked_add(u32::try_from(at - 16).ok()?)?;
        if rva % 8 != 0 {
            continue;
        }
        if found.replace(rva).is_some() {
            return None;
        }
    }
    found
}

/// The complete object locator of the primary table of the class whose type
/// descriptor is at `descriptor` (offsets from the library's base), in `data`
/// at `data_rva`: signature 1 (64-bit), offset 0, the descriptor's offset at
/// 12 and its own at 20. None if absent or found more than once.
pub(crate) fn object_locator(data: &[u8], data_rva: u32, descriptor: u32) -> Option<u32> {
    let mut found = None;
    for at in (0..data.len().saturating_sub(23)).step_by(4) {
        if u32_at(data, at + 12) != Some(descriptor) || u32_at(data, at) != Some(1) || u32_at(data, at + 4) != Some(0) {
            continue;
        }
        let rva = data_rva.checked_add(u32::try_from(at).ok()?)?;
        if u32_at(data, at + 20) != Some(rva) {
            continue;
        }
        if found.replace(rva).is_some() {
            return None;
        }
    }
    found
}

/// The table whose slot before the first holds the address of the locator
/// at `locator` (a library loaded at `base`), in `data` at `data_rva`: the
/// table's offset from the base. None if absent or found more than once.
pub(crate) fn table(data: &[u8], data_rva: u32, base: u64, locator: u32) -> Option<u32> {
    let want = base.checked_add(u64::from(locator))?;
    let mut found = None;
    let start = (8 - data_rva as usize % 8) % 8;
    for at in (start..data.len().saturating_sub(7)).step_by(8) {
        if u64_at(data, at) != Some(want) {
            continue;
        }
        let rva = data_rva.checked_add(u32::try_from(at + 8).ok()?)?;
        if found.replace(rva).is_some() {
            return None;
        }
    }
    found
}

/// The model whose provider the runtime took, from the answers the support
/// checks gave while a context was made (in the order asked): the first yes.
pub(crate) fn taken(answers: [Option<bool>; 4]) -> Option<Model> {
    Model::ALL.into_iter().find(|m| answers[m.index()] == Some(true))
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    let (&first, rest) = needle.split_first()?;
    let mut at = 0;
    while at + needle.len() <= hay.len() {
        let next = hay[at..=hay.len() - needle.len()].iter().position(|&b| b == first)? + at;
        if &hay[next + 1..next + needle.len()] == rest {
            return Some(next);
        }
        at = next + 1;
    }
    None
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(data.get(at..at + 8)?.try_into().ok()?))
}

/// The model asked for, once the choice is installed (`Model` index + 1; 0: none).
static CHOSEN: AtomicU8 = AtomicU8::new(0);
/// Each provider's own support check, as the library had it.
static ORIGINAL: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
/// Each provider's table (its address), to know a context's provider by.
static TABLES: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
/// Each provider's last answers: bit 0 asked, bit 1 the library's yes, bit 2 ours.
static LAST: [AtomicU8; 4] = [const { AtomicU8::new(0) }; 4];
/// How many times each provider was asked, to tell the asks of one creation.
static ASKED: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];

type IsSupported = unsafe extern "C" fn(provider: *const c_void, device: *mut c_void) -> bool;

/// The support check put in the table of model `M`'s provider: the library's
/// own answer, then [`steer`]'s. No allocation, no lock, no log: the runtime
/// calls it inside its own calls, from any thread.
unsafe extern "C" fn is_supported<const M: usize>(provider: *const c_void, device: *mut c_void) -> bool {
    let original = ORIGINAL[M].load(Relaxed);
    let amd_says = if original == 0 {
        false
    } else {
        // SAFETY: the library's own check, taken from this slot before it was replaced.
        unsafe { std::mem::transmute::<usize, IsSupported>(original)(provider, device) }
    };
    let answer = match CHOSEN.load(Relaxed) {
        0 => amd_says,
        chosen => steer(Model::ALL[M], Model::ALL[usize::from(chosen - 1)], amd_says),
    };
    LAST[M].store(1 | u8::from(amd_says) << 1 | u8::from(answer) << 2, Relaxed);
    ASKED[M].fetch_add(1, Relaxed);
    answer
}

const HOOKS: [IsSupported; 4] = [is_supported::<0>, is_supported::<1>, is_supported::<2>, is_supported::<3>];

/// The library's file name; the loader loads it from its own folder.
const LIBRARY: &str = "amd_fidelityfx_upscaler_dx12.dll";

/// The model `CLANCY_FSR4_MODEL` asks for, as installed: `None` when not
/// asked, not applying here, or not installed (the log says why, once).
pub(crate) fn chosen() -> Option<Model> {
    match CHOSEN.load(Relaxed) {
        0 => None,
        m => Some(Model::ALL[usize::from(m - 1)]),
    }
}

/// Reads `CLANCY_FSR4_MODEL` and, where it asks for a model and applies,
/// puts the choice in AMD's upscaler library, once (after the runtime is
/// loaded and has listed its upscaler versions, which loads the library).
pub(crate) fn install() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let asked = match parse(std::env::var("CLANCY_FSR4_MODEL").ok().as_deref()) {
            Ok(Some(model)) => model,
            Ok(None) => return,
            Err(word) => {
                tracing::warn!(value = %word, "FSR 4 model: CLANCY_FSR4_MODEL is not auto, int8, int8-rdna2 or lite; the runtime's own pick is kept");
                return;
            }
        };
        let amd = clancy_shader::emit::host_is_amd_now();
        let generation = crate::amdgen::host();
        if !applies(amd, generation) {
            tracing::warn!(
                asked = asked.name(),
                card = generation.map_or("not an RX 6000, 7000 or 9000 card", AmdGen::name),
                amd,
                "FSR 4 model: not applied (only on AMD RX 6000, 7000 and 9000 cards, under AMD's runtime)"
            );
            return;
        }
        match patch(asked) {
            Ok(line) => {
                CHOSEN.store(asked.index() as u8 + 1, Relaxed);
                tracing::info!(asked = asked.name(), card = generation.map_or("?", AmdGen::name), "FSR 4 model: {line}");
            }
            Err(why) => tracing::warn!(asked = asked.name(), "FSR 4 model: not applied: {why}; the runtime's own pick is kept"),
        }
    });
}

/// Finds the four providers' tables in the loaded library and replaces each
/// one's support check ([`HOOKS`]). Nothing is replaced unless all four are
/// found and their first four slots point into the library's code.
fn patch(asked: Model) -> Result<String, String> {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    let wide: Vec<u16> = LIBRARY.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a terminated name; no reference is taken on the module.
    let module = unsafe { GetModuleHandleW(wide.as_ptr()) } as usize;
    if module == 0 {
        return Err(format!("{LIBRARY} is not loaded"));
    }
    let path = module_path(module);
    let (major, minor, patch_no, build) = file_version(&path).ok_or_else(|| format!("{path}: no file version"))?;
    if !version_known(major, minor) {
        return Err(format!("{path} is {major}.{minor}.{patch_no}.{build}, not a 4.1 library"));
    }
    let image = Image::of(module).ok_or("its headers could not be read")?;
    let mut tables = [0usize; 4];
    for model in Model::ALL {
        let rva = image.table_of(model.type_name()).ok_or_else(|| format!("{path}: the {} provider was not found", model.name()))?;
        let address = module + rva as usize;
        for slot in 0..4 {
            // SAFETY: a table in a readable section of the library, checked by `table_of`.
            let target = unsafe { (address as *const usize).add(slot).read() };
            if !target.checked_sub(module).is_some_and(|rva| image.in_code(rva)) {
                return Err(format!("{path}: the {} provider's slot {slot} is not code", model.name()));
            }
        }
        tables[model.index()] = address;
    }
    for model in Model::ALL {
        let slot = (tables[model.index()] as *mut usize).wrapping_add(2);
        // SAFETY: checked above: the third slot of the provider's table, in the library's data.
        let original = unsafe { slot.read() };
        ORIGINAL[model.index()].store(original, Relaxed);
        TABLES[model.index()].store(tables[model.index()], Relaxed);
        if let Err(why) = write_slot(slot, HOOKS[model.index()] as usize) {
            // Those already replaced answer as the library did until a model is chosen.
            return Err(format!("the {} provider's support check could not be replaced: {why}", model.name()));
        }
    }
    Ok(format!(
        "{} asked; the support checks of the four FSR 4 providers of {path} ({major}.{minor}.{patch_no}.{build}) now say yes for it alone",
        asked.name()
    ))
}

/// Replaces one table slot: the page made writable for the store and put back.
fn write_slot(slot: *mut usize, value: usize) -> Result<(), String> {
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    let mut old = 0u32;
    // SAFETY: one slot of a table in the library's mapped image.
    if unsafe { VirtualProtect(slot.cast(), size_of::<usize>(), PAGE_READWRITE, &mut old) } == 0 {
        return Err("VirtualProtect refused".to_owned());
    }
    // SAFETY: the slot, now writable; aligned (tables are 8-aligned), so the store is whole.
    unsafe { (*slot.cast::<AtomicUsize>()).store(value, Relaxed) };
    let mut back = 0u32;
    // SAFETY: the same slot, its protection put back.
    unsafe { VirtualProtect(slot.cast(), size_of::<usize>(), old, &mut back) };
    Ok(())
}

/// What the providers were asked so far, to compare after a creation ([`report`]).
pub(crate) fn asked_so_far() -> [u32; 4] {
    std::array::from_fn(|i| ASKED[i].load(Relaxed))
}

/// The line for the log after a context is made: the model asked for, the
/// one whose provider the context has (its first pointer, as the runtime's
/// internal header has it, read with care), and the support checks' answers
/// during the creation. `None` when no model was asked.
pub(crate) fn report(before: [u32; 4], context: *mut c_void) -> Option<String> {
    let asked = chosen()?;
    let answers: [Option<bool>; 4] = std::array::from_fn(|i| {
        let last = LAST[i].load(Relaxed);
        (ASKED[i].load(Relaxed) != before[i] && last & 1 != 0).then_some(last & 4 != 0)
    });
    let checks = Model::ALL
        .iter()
        .map(|m| {
            let last = LAST[m.index()].load(Relaxed);
            let amd = if last & 1 == 0 { "-" } else if last & 2 != 0 { "yes" } else { "no" };
            let ours = match answers[m.index()] {
                None => "not asked",
                Some(true) => "yes",
                Some(false) => "no",
            };
            format!("{} (AMD {amd}, given {ours})", m.name())
        })
        .collect::<Vec<_>>()
        .join(", ");
    let by_context = provider_of(context);
    let runs = match (by_context, taken(answers)) {
        (Some(m), _) => format!("{} (the context's provider)", m.name()),
        (None, Some(m)) => format!("{} (the first yes while it was made; the context's provider was not read)", m.name()),
        (None, None) => "not an FSR 4 model of the library (another version or provider)".to_owned(),
    };
    Some(format!("asked {}, runs {runs}; support checks: {checks}", asked.name()))
}

/// The model of the provider a context was made by: the runtime's context
/// starts with its provider's address, the provider with its table. Read
/// only where the memory is committed and readable; also one level down,
/// for a context the loader wraps.
fn provider_of(context: *mut c_void) -> Option<Model> {
    let tables: [usize; 4] = std::array::from_fn(|i| TABLES[i].load(Relaxed));
    let model_of = |object: usize| -> Option<Model> {
        let table = read_usize(object)?;
        Model::ALL.into_iter().find(|m| tables[m.index()] == table && table != 0)
    };
    let first = read_usize(context as usize)?;
    model_of(first).or_else(|| model_of(read_usize(first)?))
}

/// A pointer-sized read at `address` if its page is committed and readable.
fn read_usize(address: usize) -> Option<usize> {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, VirtualQuery};
    if address == 0 || address % 8 != 0 {
        return None;
    }
    let mut info = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: a query of the process's own memory into stack storage.
    if unsafe { VirtualQuery(address as *const c_void, &mut info, size_of_val(&info)) } == 0 {
        return None;
    }
    let end = (info.BaseAddress as usize).saturating_add(info.RegionSize);
    if info.State != MEM_COMMIT || !readable(info.Protect) || address + 8 > end {
        return None;
    }
    // SAFETY: committed, readable and within the region, checked above.
    Some(unsafe { (address as *const usize).read() })
}

fn readable(protect: u32) -> bool {
    use windows_sys::Win32::System::Memory::{
        PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_READONLY, PAGE_READWRITE,
        PAGE_WRITECOPY,
    };
    protect & PAGE_GUARD == 0
        && matches!(
            protect & 0xFF,
            PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY
        )
}

/// The loaded library's sections, from its headers in memory.
struct Image {
    base: usize,
    /// (offset from the base, size, executable).
    sections: Vec<(u32, u32, bool)>,
}

impl Image {
    fn of(base: usize) -> Option<Image> {
        // SAFETY: a module's headers are mapped readable for as long as it is loaded; each
        // read below stays within the first page or the section table the header sizes.
        unsafe {
            let header = base as *const u8;
            if header.cast::<u16>().read_unaligned() != 0x5A4D {
                return None;
            }
            let nt = header.add(header.add(0x3C).cast::<u32>().read_unaligned() as usize);
            if nt.cast::<u32>().read_unaligned() != 0x4550 {
                return None;
            }
            let count = nt.add(6).cast::<u16>().read_unaligned() as usize;
            let optional_size = nt.add(20).cast::<u16>().read_unaligned() as usize;
            let table = nt.add(24 + optional_size);
            let sections = (0..count)
                .map(|i| {
                    let s = table.add(i * 40);
                    let size = s.add(8).cast::<u32>().read_unaligned();
                    let rva = s.add(12).cast::<u32>().read_unaligned();
                    let flags = s.add(36).cast::<u32>().read_unaligned();
                    (rva, size, flags & 0x2000_0000 != 0)
                })
                .collect();
            Some(Image { base, sections })
        }
    }

    fn in_code(&self, rva: usize) -> bool {
        self.sections.iter().any(|&(start, size, exec)| exec && rva >= start as usize && rva < start as usize + size as usize)
    }

    /// The bytes of each non-executable section whose pages are all readable.
    fn data(&self) -> impl Iterator<Item = (u32, &[u8])> + '_ {
        self.sections.iter().filter(|s| !s.2 && s.1 > 0).filter_map(|&(rva, size, _)| {
            let start = self.base + rva as usize;
            let mut at = start;
            while at < start + size as usize {
                let next = region_end(at)?;
                at = next;
            }
            // SAFETY: every page of the section is committed and readable, checked above;
            // the library stays loaded while the layer runs.
            Some((rva, unsafe { std::slice::from_raw_parts(start as *const u8, size as usize) }))
        })
    }

    /// The table of the class with run-time type name `name`: its offset from the base.
    fn table_of(&self, name: &[u8]) -> Option<u32> {
        let sections: Vec<(u32, &[u8])> = self.data().collect();
        let descriptor = unique(sections.iter().map(|&(rva, bytes)| type_descriptor(bytes, rva, name)))?;
        let locator = unique(sections.iter().map(|&(rva, bytes)| object_locator(bytes, rva, descriptor)))?;
        unique(sections.iter().map(|&(rva, bytes)| table(bytes, rva, self.base as u64, locator)))
    }
}

/// The one found across sections; None if none or more than one.
fn unique(found: impl Iterator<Item = Option<u32>>) -> Option<u32> {
    let mut found = found.flatten();
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// The end of the committed, readable region `address` is in; None if it is not readable.
fn region_end(address: usize) -> Option<usize> {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, VirtualQuery};
    let mut info = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: a query of the process's own memory into stack storage.
    if unsafe { VirtualQuery(address as *const c_void, &mut info, size_of_val(&info)) } == 0 {
        return None;
    }
    (info.State == MEM_COMMIT && readable(info.Protect)).then(|| (info.BaseAddress as usize).saturating_add(info.RegionSize))
}

fn module_path(module: usize) -> String {
    use windows_sys::Win32::System::LibraryLoader::GetModuleFileNameW;
    let mut buffer = vec![0u16; 1024];
    // SAFETY: a loaded module and a buffer of the length given.
    let n = unsafe { GetModuleFileNameW(module as _, buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    String::from_utf16_lossy(&buffer[..n.min(buffer.len())])
}

/// The file version of the file at `path` (major, minor, patch, build).
fn file_version(path: &str) -> Option<(u16, u16, u16, u16)> {
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW};
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a terminated path.
    let size = unsafe { GetFileVersionInfoSizeW(wide.as_ptr(), std::ptr::null_mut()) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: a buffer of the size asked for.
    if unsafe { GetFileVersionInfoW(wide.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return None;
    }
    let mut info: *mut c_void = std::ptr::null_mut();
    let mut len = 0u32;
    let root = [u16::from(b'\\'), 0];
    // SAFETY: the version data read above; the answer points into it.
    if unsafe { VerQueryValueW(data.as_ptr().cast(), root.as_ptr(), &mut info, &mut len) } == 0
        || info.is_null()
        || (len as usize) < size_of::<VS_FIXEDFILEINFO>()
    {
        return None;
    }
    // SAFETY: a VS_FIXEDFILEINFO inside `data`, checked by its length.
    let fixed = unsafe { info.cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    Some((
        (fixed.dwFileVersionMS >> 16) as u16,
        fixed.dwFileVersionMS as u16,
        (fixed.dwFileVersionLS >> 16) as u16,
        fixed.dwFileVersionLS as u16,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_names_the_three_int8_models_and_auto() {
        assert_eq!(parse(None), Ok(None));
        assert_eq!(parse(Some("  ")), Ok(None));
        assert_eq!(parse(Some("auto")), Ok(None));
        assert_eq!(parse(Some(" Lite ")), Ok(Some(Model::Lite)));
        assert_eq!(parse(Some("int8-lite")), Ok(Some(Model::Lite)));
        assert_eq!(parse(Some("INT8")), Ok(Some(Model::Int8)));
        assert_eq!(parse(Some("int8-rdna2")), Ok(Some(Model::Int8Rdna2)));
        assert_eq!(parse(Some("rdna2")), Ok(Some(Model::Int8Rdna2)));
        assert_eq!(parse(Some("fp8")), Err("fp8".to_owned()));
        assert_eq!(parse(Some("4")), Err("4".to_owned()));
    }

    #[test]
    fn only_amd_cards_the_runtime_runs_fsr_4_on() {
        assert!(applies(true, Some(AmdGen::Rdna2)));
        assert!(applies(true, Some(AmdGen::Rdna3)));
        assert!(applies(true, Some(AmdGen::Rdna4)));
        assert!(!applies(true, Some(AmdGen::Rdna1)));
        assert!(!applies(true, None));
        assert!(!applies(false, Some(AmdGen::Rdna3)));
        assert!(!applies(false, None));
    }

    #[test]
    fn the_chosen_model_alone_says_yes() {
        for chosen in [Model::Int8, Model::Int8Rdna2, Model::Lite] {
            for provider in Model::ALL {
                for amd_says in [false, true] {
                    assert_eq!(steer(provider, chosen, amd_says), provider == chosen, "{provider:?} {chosen:?} {amd_says}");
                }
            }
        }
        // FP8 only where the library says it runs.
        assert!(!steer(Model::Fp8, Model::Fp8, false));
        assert!(steer(Model::Fp8, Model::Fp8, true));
    }

    #[test]
    fn the_runtime_takes_the_first_yes() {
        assert_eq!(taken([Some(false), Some(false), Some(false), Some(true)]), Some(Model::Lite));
        assert_eq!(taken([None, Some(true), None, Some(true)]), Some(Model::Int8));
        assert_eq!(taken([Some(false), None, None, None]), None);
        assert_eq!(taken([None; 4]), None);
    }

    #[test]
    fn only_the_4_1_line() {
        assert!(version_known(4, 1));
        assert!(!version_known(4, 0));
        assert!(!version_known(4, 2));
        assert!(!version_known(3, 1));
    }

    /// A made-up library: a type descriptor in one section, its locator and
    /// table in another, as a 64-bit compiler lays them out.
    fn library(name: &[u8], base: u64) -> (Vec<u8>, u32, Vec<u8>, u32) {
        let data_rva = 0x4000;
        let mut data = vec![0u8; 0x100];
        let descriptor_at = 0x40;
        data[descriptor_at + 16..descriptor_at + 16 + name.len()].copy_from_slice(name);
        let descriptor = data_rva + descriptor_at as u32;
        let rdata_rva = 0x2000;
        let mut rdata = vec![0u8; 0x100];
        let locator_at = 0x20;
        let locator = rdata_rva + locator_at as u32;
        for (off, v) in [(0, 1u32), (4, 0), (8, 0), (12, descriptor), (16, 0x2100), (20, locator)] {
            rdata[locator_at + off..locator_at + off + 4].copy_from_slice(&v.to_le_bytes());
        }
        let table_at = 0x80;
        rdata[table_at - 8..table_at].copy_from_slice(&(base + u64::from(locator)).to_le_bytes());
        (data, data_rva, rdata, rdata_rva)
    }

    #[test]
    fn a_class_table_is_found_by_its_type_name() {
        let base = 0x1_8000_0000;
        let name = Model::Lite.type_name();
        let (data, data_rva, rdata, rdata_rva) = library(name, base);
        let descriptor = type_descriptor(&data, data_rva, name).expect("descriptor");
        assert_eq!(descriptor, 0x4040);
        let locator = object_locator(&rdata, rdata_rva, descriptor).expect("locator");
        assert_eq!(locator, 0x2020);
        assert_eq!(table(&rdata, rdata_rva, base, locator), Some(0x2080));
        // Another class's name is not this one's, even where it starts the same.
        assert_eq!(type_descriptor(&data, data_rva, Model::Fp8.type_name()), None);
        assert_eq!(type_descriptor(&data, data_rva, b".?AVffxProvider_FSR4Lite"), None);
    }

    #[test]
    fn a_name_or_table_found_twice_is_not_taken() {
        let base = 0x1_8000_0000;
        let name = Model::Int8.type_name();
        let (mut data, data_rva, mut rdata, rdata_rva) = library(name, base);
        data[0xA0 + 16..0xA0 + 16 + name.len()].copy_from_slice(name);
        assert_eq!(type_descriptor(&data, data_rva, name), None);
        let locator = 0x2020;
        rdata[0xC0..0xC8].copy_from_slice(&(base + u64::from(locator)).to_le_bytes());
        assert_eq!(table(&rdata, rdata_rva, base, locator), None);
    }

    #[test]
    fn a_locator_must_point_at_itself() {
        let base = 0x1_8000_0000;
        let name = Model::Int8Rdna2.type_name();
        let (_, _, mut rdata, rdata_rva) = library(name, base);
        rdata[0x20 + 20..0x20 + 24].copy_from_slice(&0x2024u32.to_le_bytes());
        assert_eq!(object_locator(&rdata, rdata_rva, 0x4040), None);
    }
}
