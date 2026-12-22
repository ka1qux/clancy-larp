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
//! is touched, and nothing is done unless all four are found in a 4.1.2
//! library, the one whose tables were read.
//!
//! Only under AMD's runtime on an AMD card it runs FSR 4 on (RX 6000, 7000
//! and 9000), and only where FSR 4 is what the context is made with
//! (`CLANCY_FSR_VERSION`): an FSR 3 context never asks these providers.
//!
//! The choice is given up for the rest of the run ([`disarm`]), and the
//! runtime's own pick taken, where the model asked for makes no context
//! (`crate::fsr::create` makes it again) or where its own check says no and
//! that no is kept ([`keeps_amd_no`]).

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicUsize, Ordering::Relaxed};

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

/// Whether the library's own no to `model` on a card of `generation` is
/// kept: FP8 always (its matrix instructions exist only where the library
/// says so), INT8 on an RX 6000 card (AMD gives those their own model, and
/// INT8 there was never measured). The others run where [`applies`] lets
/// them through: INT8 Lite and the RX 6000 model were measured on an RX 7000
/// card, where the library says no to both.
pub(crate) fn keeps_amd_no(model: Model, generation: Option<AmdGen>) -> bool {
    match model {
        Model::Fp8 => true,
        Model::Int8 => generation == Some(AmdGen::Rdna2),
        Model::Int8Rdna2 | Model::Lite => false,
    }
}

/// The answer given for `provider`'s support check with `chosen` asked for:
/// yes for the chosen model alone. `amd_says` is the library's own answer.
/// `None`: the chosen model's own check said no and that no is kept
/// ([`keeps_amd_no`]): the choice is given up and the library's answer
/// given, so that the runtime takes its own pick.
pub(crate) fn steer(provider: Model, chosen: Model, amd_says: bool, keep_amd_no: bool) -> Option<bool> {
    if provider != chosen {
        return Some(false);
    }
    (amd_says || !keep_amd_no).then_some(true)
}

/// Whether a context that the runtime did not make (`made` false) with a
/// model asked for (`model_asked`) is made once more with the runtime's own
/// pick ([`disarm`] first), whatever version was asked: the model was the
/// key's choice, not the runtime's.
pub(crate) fn retry_with_own_pick(made: bool, model_asked: bool) -> bool {
    !made && model_asked
}

/// Whether a library of this file version (`major.minor.patch`) has the four
/// providers in the layout above: 4.1.2, the one whose tables were read
/// (4.1.2.4555, the file the launcher fetches).
pub(crate) fn version_known(major: u16, minor: u16, patch: u16) -> bool {
    (major, minor, patch) == (4, 1, 2)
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

/// The model asked for, once the choice is installed (`Model` index + 1; 0:
/// none, or given up: [`disarm`]).
static CHOSEN: AtomicU8 = AtomicU8::new(0);
/// Whether the library's no to the chosen model is kept ([`keeps_amd_no`]).
static KEEP_AMD_NO: AtomicBool = AtomicBool::new(false);
/// `CLANCY_FSR4_MODEL` names a model (applied or not).
static REQUESTED: AtomicBool = AtomicBool::new(false);
/// The model the settings' row (`fsr4_model`) asks for, as [`from_row`] reads it: 0 auto.
static ROW: AtomicU8 = AtomicU8::new(0);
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
        chosen => match steer(Model::ALL[M], Model::ALL[usize::from(chosen - 1)], amd_says, KEEP_AMD_NO.load(Relaxed)) {
            Some(answer) => answer,
            None => {
                // The chosen model's own no, kept: the choice given up (said after the creation).
                let _ = CHOSEN.compare_exchange(chosen, 0, Relaxed, Relaxed);
                amd_says
            }
        },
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

/// The choice made: `model` asked for, the library's no to it kept or not.
fn arm(model: Model, keep_amd_no: bool) {
    KEEP_AMD_NO.store(keep_amd_no, Relaxed);
    CHOSEN.store(model.index() as u8 + 1, Relaxed);
}

/// The choice given up for the rest of the run: every support check gives
/// the library's own answer from now on, and the runtime takes its own pick.
pub(crate) fn disarm() {
    CHOSEN.store(0, Relaxed);
}

/// The settings' row (`fsr4_model`, F10 and `settings.ini`) asks for `value`: 0 or `None` the
/// runtime's own pick, 1 INT8, 2 INT8 for RX 6000, 3 Lite. Read once, when FSR is made ready
/// ([`install`]); `CLANCY_FSR4_MODEL`, when set, wins over it.
pub(crate) fn ask(value: Option<u32>) {
    ROW.store(value.map_or(0, |v| v.min(3) as u8), Relaxed);
}

/// The model the row's number asks for ([`ask`]).
pub(crate) fn from_row(value: u8) -> Option<Model> {
    match value {
        1 => Some(Model::Int8),
        2 => Some(Model::Int8Rdna2),
        3 => Some(Model::Lite),
        _ => None,
    }
}

/// What is asked for: the variable's text when it has one (it wins, `auto` too), else the row's
/// number; with where it came from, for the log.
pub(crate) fn wanted(variable: Option<&str>, row: u8) -> (Result<Option<Model>, String>, &'static str) {
    match variable.filter(|v| !v.trim().is_empty()) {
        Some(v) => (parse(Some(v)), "CLANCY_FSR4_MODEL"),
        None => (Ok(from_row(row)), "the settings' fsr4_model"),
    }
}

/// Whether a model was asked for and none runs now: not applied here, or given up.
pub(crate) fn not_used() -> bool {
    requested() && chosen().is_none()
}

/// Whether `CLANCY_FSR4_MODEL` or the settings' row names a model (applied here or not): only
/// then is a context's card memory asked of the runtime.
pub(crate) fn requested() -> bool {
    REQUESTED.load(Relaxed)
}

/// Why the choice was not put in the library.
enum NotApplied {
    /// A library of another version: the key is ignored (said, not warned).
    Version(String),
    /// Anything else.
    Other(String),
}

impl From<String> for NotApplied {
    fn from(why: String) -> Self {
        NotApplied::Other(why)
    }
}

impl From<&str> for NotApplied {
    fn from(why: &str) -> Self {
        NotApplied::Other(why.to_owned())
    }
}

/// Reads `CLANCY_FSR4_MODEL` and, where it asks for a model and applies,
/// puts the choice in AMD's upscaler library, once (after the runtime is
/// loaded and has listed its upscaler versions, which loads the library).
pub(crate) fn install() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let (wanted, by) = wanted(std::env::var("CLANCY_FSR4_MODEL").ok().as_deref(), ROW.load(Relaxed));
        let asked = match wanted {
            Ok(Some(model)) => {
                REQUESTED.store(true, Relaxed);
                tracing::info!(asked = model.name(), by, "FSR 4 model: asked for");
                model
            }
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
                let keep_amd_no = keeps_amd_no(asked, generation);
                arm(asked, keep_amd_no);
                tracing::info!(
                    asked = asked.name(),
                    card = generation.map_or("?", AmdGen::name),
                    keep_amd_no,
                    "FSR 4 model: {line}"
                );
            }
            Err(NotApplied::Version(why)) => {
                tracing::info!(asked = asked.name(), "FSR 4 model: CLANCY_FSR4_MODEL is ignored: {why}; the runtime's own pick is kept");
            }
            Err(NotApplied::Other(why)) => {
                tracing::warn!(asked = asked.name(), "FSR 4 model: not applied: {why}; the runtime's own pick is kept");
            }
        }
    });
}

/// Finds the four providers' tables in the loaded library and replaces each
/// one's support check ([`HOOKS`]). Nothing is replaced unless all four are
/// found and their first four slots point into the library's code.
fn patch(asked: Model) -> Result<String, NotApplied> {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    let wide: Vec<u16> = LIBRARY.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a terminated name; no reference is taken on the module.
    let module = unsafe { GetModuleHandleW(wide.as_ptr()) } as usize;
    if module == 0 {
        return Err(format!("{LIBRARY} is not loaded").into());
    }
    let path = module_path(module);
    let (major, minor, patch_no, build) = file_version(&path).ok_or_else(|| format!("{path}: no file version"))?;
    if !version_known(major, minor, patch_no) {
        return Err(NotApplied::Version(format!(
            "{path} is {major}.{minor}.{patch_no}.{build}; the choice is made only in a 4.1.2 library"
        )));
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
                return Err(format!("{path}: the {} provider's slot {slot} is not code", model.name()).into());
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
            return Err(format!("the {} provider's support check could not be replaced: {why}", model.name()).into());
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
    if unsafe { VirtualProtect(slot.cast(), size_of::<usize>(), old, &mut back) } == 0 {
        // The slot is replaced all the same; only its page stays writable.
        tracing::warn!(
            slot = format_args!("{:#x}", slot as usize),
            protection = format_args!("{old:#x}"),
            "FSR 4 model: the page of a replaced support check could not be put back to its protection; it stays writable"
        );
    }
    Ok(())
}

/// What the providers were asked so far, to compare after a creation ([`report`]).
pub(crate) fn asked_so_far() -> [u32; 4] {
    std::array::from_fn(|i| ASKED[i].load(Relaxed))
}

/// The answers given since `before` ([`asked_so_far`]), in the order of [`Model::ALL`].
fn answers_since(before: [u32; 4]) -> [Option<bool>; 4] {
    std::array::from_fn(|i| {
        let last = LAST[i].load(Relaxed);
        (ASKED[i].load(Relaxed) != before[i] && last & 1 != 0).then_some(last & 4 != 0)
    })
}

/// The four support checks since `before`: the library's last answer and ours.
pub(crate) fn checks(before: [u32; 4]) -> String {
    let answers = answers_since(before);
    Model::ALL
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
        .join(", ")
}

/// The model a context made since `before` runs: its provider's, else the first yes given while
/// it was made; `None` for no FSR 4 model of the library (FSR 3, another provider).
pub(crate) fn runs(before: [u32; 4], context: *mut c_void) -> Option<Model> {
    provider_of(context).or_else(|| taken(answers_since(before)))
}

/// The model AMD's library itself would have taken while a context was made since `before`: the
/// first of the providers asked whose own check said yes.
pub(crate) fn amd_pick(before: [u32; 4]) -> Option<Model> {
    Model::ALL.into_iter().find(|m| {
        let last = LAST[m.index()].load(Relaxed);
        ASKED[m.index()].load(Relaxed) != before[m.index()] && last & 1 != 0 && last & 2 != 0
    })
}

/// The model to name beside FSR's version: the one that runs (`runs`), where it is not AMD's own
/// pick (`amd_pick`); none where it is, or where no FSR 4 model runs.
pub(crate) fn shown(runs: Option<Model>, amd_pick: Option<Model>) -> Option<Model> {
    runs.filter(|&r| Some(r) != amd_pick && r != Model::Fp8)
}

/// The model the last context of AMD's runtime runs where it is not AMD's own pick ([`shown`]):
/// `Model` index + 1, 0 none.
static SHOWN: AtomicU8 = AtomicU8::new(0);

/// Kept at each context AMD's runtime makes ([`shown`]).
pub(crate) fn set_shown(model: Option<Model>) {
    SHOWN.store(model.map_or(0, |m| m.index() as u8 + 1), Relaxed);
}

/// The model named beside FSR's version now ([`set_shown`]).
pub(crate) fn shown_now() -> Option<Model> {
    match SHOWN.load(Relaxed) {
        0 => None,
        m => Some(Model::ALL[usize::from(m - 1)]),
    }
}

/// The message of a model's short name beside FSR's version (the panel, F10's status).
pub(crate) fn label_key(model: Model) -> Option<&'static str> {
    match model {
        Model::Fp8 => None,
        Model::Int8 => Some("status.fsr4_runs_int8"),
        Model::Int8Rdna2 => Some("status.fsr4_runs_int8_rdna2"),
        Model::Lite => Some("status.fsr4_runs_lite"),
    }
}

/// The line for the log after a context is made with `asked` asked for
/// (installed when the creation began): the one whose provider the context
/// has (its first pointer, as the runtime's internal header has it, read
/// with care), and the support checks' answers during the creation.
pub(crate) fn report(asked: Model, before: [u32; 4], context: *mut c_void) -> String {
    let runs = match (provider_of(context), taken(answers_since(before))) {
        (Some(m), _) => format!("{} (the context's provider)", m.name()),
        (None, Some(m)) => format!("{} (the first yes while it was made; the context's provider was not read)", m.name()),
        (None, None) => "not an FSR 4 model of the library (another version or provider)".to_owned(),
    };
    format!("asked {}, runs {runs}; support checks: {}", asked.name(), checks(before))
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
    fn the_variable_wins_over_the_row() {
        // The row alone.
        assert_eq!(wanted(None, 0).0, Ok(None));
        assert_eq!(wanted(None, 1).0, Ok(Some(Model::Int8)));
        assert_eq!(wanted(None, 2).0, Ok(Some(Model::Int8Rdna2)));
        assert_eq!(wanted(None, 3).0, Ok(Some(Model::Lite)));
        assert_eq!(wanted(Some("  "), 3).0, Ok(Some(Model::Lite)), "a blank variable is no variable");
        // The variable, whatever the row says; `auto` too.
        assert_eq!(wanted(Some("int8"), 3), (Ok(Some(Model::Int8)), "CLANCY_FSR4_MODEL"));
        assert_eq!(wanted(Some("auto"), 3).0, Ok(None));
        assert_eq!(wanted(Some("lite"), 0).0, Ok(Some(Model::Lite)));
        assert_eq!(wanted(Some("fp8"), 3).0, Err("fp8".to_owned()));
        // The row's numbers are the variable's words, in order.
        for (n, word) in [(1, "int8"), (2, "int8-rdna2"), (3, "lite")] {
            assert_eq!(from_row(n), parse(Some(word)).unwrap(), "{word}");
        }
        assert_eq!(from_row(0), None);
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
                    let want = Some(provider == chosen);
                    assert_eq!(steer(provider, chosen, amd_says, false), want, "{provider:?} {chosen:?} {amd_says}");
                }
            }
        }
        // Where the library's no is kept, the chosen model's no gives the choice up; a yes is a yes.
        assert_eq!(steer(Model::Fp8, Model::Fp8, false, true), None);
        assert_eq!(steer(Model::Fp8, Model::Fp8, true, true), Some(true));
        assert_eq!(steer(Model::Int8, Model::Int8, false, true), None);
        assert_eq!(steer(Model::Int8, Model::Int8, true, true), Some(true));
        // The others still say no.
        assert_eq!(steer(Model::Int8Rdna2, Model::Int8, true, true), Some(false));
    }

    #[test]
    fn amd_s_no_is_kept_for_fp8_and_for_int8_on_rx_6000() {
        for generation in [Some(AmdGen::Rdna2), Some(AmdGen::Rdna3), Some(AmdGen::Rdna4), None] {
            assert!(keeps_amd_no(Model::Fp8, generation));
            assert!(!keeps_amd_no(Model::Lite, generation));
            assert!(!keeps_amd_no(Model::Int8Rdna2, generation));
        }
        assert!(keeps_amd_no(Model::Int8, Some(AmdGen::Rdna2)));
        assert!(!keeps_amd_no(Model::Int8, Some(AmdGen::Rdna3)));
        assert!(!keeps_amd_no(Model::Int8, Some(AmdGen::Rdna4)));
    }

    #[test]
    fn a_context_not_made_with_a_model_asked_is_made_again() {
        assert!(retry_with_own_pick(false, true));
        assert!(!retry_with_own_pick(true, true));
        assert!(!retry_with_own_pick(false, false));
        assert!(!retry_with_own_pick(true, false));
    }

    /// The library's own answers, per model (bit = `Model` index): a card's profile.
    static AMD_YES: AtomicU8 = AtomicU8::new(0);
    /// The support checks' state is the process's: one test at a time touches it.
    static STATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    unsafe extern "C" fn amd_check<const M: usize>(_: *const c_void, _: *mut c_void) -> bool {
        AMD_YES.load(Relaxed) & (1 << M) != 0
    }

    /// The library's checks in place of its own (`amd_yes` per model), as `patch` leaves them.
    fn library_says(amd_yes: &[Model]) {
        AMD_YES.store(amd_yes.iter().map(|m| 1u8 << m.index()).sum(), Relaxed);
        let checks: [IsSupported; 4] = [amd_check::<0>, amd_check::<1>, amd_check::<2>, amd_check::<3>];
        for (i, check) in checks.into_iter().enumerate() {
            ORIGINAL[i].store(check as usize, Relaxed);
        }
    }

    /// A context made as the runtime makes one: each provider asked in turn,
    /// the first yes taken. None: no provider, the context refused.
    fn make_context() -> Option<Model> {
        Model::ALL.into_iter().find(|m| {
            // SAFETY: the hook, with the made-up library checks above (they read neither pointer).
            unsafe { HOOKS[m.index()](std::ptr::null(), std::ptr::null_mut()) }
        })
    }

    #[test]
    fn after_a_refusal_the_second_creation_takes_amd_s_pick() {
        let _state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        // An RX 7000 card: the library says yes to INT8 alone.
        library_says(&[Model::Int8]);
        arm(Model::Lite, keeps_amd_no(Model::Lite, Some(AmdGen::Rdna3)));
        assert_eq!(make_context(), Some(Model::Lite));
        // The runtime did not make that context (the model's own pipelines, say): given up, made again.
        assert!(retry_with_own_pick(false, chosen().is_some()));
        disarm();
        assert_eq!(chosen(), None);
        assert_eq!(make_context(), Some(Model::Int8));
        // And so for every context after.
        assert_eq!(make_context(), Some(Model::Int8));
        assert!(!retry_with_own_pick(false, chosen().is_some()));
    }

    #[test]
    fn int8_asked_on_an_rx_6000_card_that_says_no_runs_amd_s_pick() {
        let _state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        // An RX 6000 card: the library says yes to its own INT8 model alone.
        library_says(&[Model::Int8Rdna2]);
        arm(Model::Int8, keeps_amd_no(Model::Int8, Some(AmdGen::Rdna2)));
        assert_eq!(make_context(), Some(Model::Int8Rdna2));
        assert_eq!(chosen(), None, "the choice is given up at the model's own no");
        // Where the library says yes to INT8, it is taken.
        library_says(&[Model::Int8, Model::Int8Rdna2]);
        arm(Model::Int8, true);
        assert_eq!(make_context(), Some(Model::Int8));
        assert_eq!(chosen(), Some(Model::Int8));
        disarm();
    }

    #[test]
    fn the_model_is_named_where_it_is_not_amd_s_own_pick() {
        // Lite on an RX 7000 card (AMD's own: INT8), INT8 on an RX 9000 card (AMD's own: FP8).
        assert_eq!(shown(Some(Model::Lite), Some(Model::Int8)), Some(Model::Lite));
        assert_eq!(shown(Some(Model::Int8), Some(Model::Fp8)), Some(Model::Int8));
        assert_eq!(shown(Some(Model::Int8Rdna2), Some(Model::Int8)), Some(Model::Int8Rdna2));
        // AMD's own pick, asked for or not, or no FSR 4 model (FSR 3): nothing named.
        assert_eq!(shown(Some(Model::Int8), Some(Model::Int8)), None);
        assert_eq!(shown(Some(Model::Fp8), Some(Model::Fp8)), None);
        assert_eq!(shown(None, Some(Model::Int8)), None);
        // AMD's own not known: the model that runs is named.
        assert_eq!(shown(Some(Model::Lite), None), Some(Model::Lite));
        for m in [Model::Int8, Model::Int8Rdna2, Model::Lite] {
            let key = label_key(m).expect("a name");
            assert!(clancy_core::i18n::lookup(key).is_some(), "{key}");
        }
    }

    #[test]
    fn the_runtime_takes_the_first_yes() {
        assert_eq!(taken([Some(false), Some(false), Some(false), Some(true)]), Some(Model::Lite));
        assert_eq!(taken([None, Some(true), None, Some(true)]), Some(Model::Int8));
        assert_eq!(taken([Some(false), None, None, None]), None);
        assert_eq!(taken([None; 4]), None);
    }

    #[test]
    fn only_4_1_2() {
        assert!(version_known(4, 1, 2));
        assert!(!version_known(4, 1, 1));
        assert!(!version_known(4, 1, 3));
        assert!(!version_known(4, 0, 2));
        assert!(!version_known(4, 2, 0));
        assert!(!version_known(3, 1, 2));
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
