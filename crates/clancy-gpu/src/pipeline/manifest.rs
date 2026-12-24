//! The warm manifest: for each title pipeline made in an earlier run of the
//! same build, the name of its blob on disk (`super::blobs::name`), so that a
//! start after the first passes over a pipeline made only for its blob
//! (`super::make`, `Pending::make`) without translating its shaders or
//! describing its host pipeline (`HostPipeline::new`) to learn that name.
//!
//! A blob's name is a hash of the host description, which follows from the
//! title pipeline's key only for one build of everything between them: the
//! executable (translator, root signatures, the host's description of the
//! state), the translation's settings ([`translation_settings`]), the
//! shader replacements, the driver, the static samplers' places
//! (`super::samplers`), the host's D3D12 runtime and the environment's
//! switches. The file holds a hash of all of them ([`Parts`]); a file of
//! another identity is not read, and the next save writes it anew. A name
//! with this run's own sampler places is never kept ([`note`]). A pipeline
//! passed over by the manifest still has its blob checked on disk
//! (`super::blobs::on_disk`), so a missing or deleted blob is made as before.
//!
//! The file, `warm-manifest-v1.bin` beside the blobs: [`MAGIC`], the
//! identity (32 bytes), then records of 32 bytes: the title pipeline's key
//! and its blob's name, 16 bytes each (both are 32 hex digits). A torn last
//! record is ignored; of two records of one key the later wins. It is written
//! whole, to a temporary name renamed over it, by whoever saves the list of
//! creations (`super::blobs::save_created`), when something changed.
//!
//! `CLANCY_WARM_MANIFEST` (read as `clancy_core::switch::word_in` reads a word):
//! unset, empty, `1`, `on`, `true` or `yes` on; `0`, `off`, `false` or `no`
//! off; `verify` makes each pipeline the manifest would pass over anyway and
//! warns of an entry whose name differs. Any other value warns and is on. Off
//! with the blobs off (`CLANCY_PIPELINE_BLOBS=0`) or kept in process.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

pub(super) const FILE: &str = "warm-manifest-v1.bin";
const MAGIC: &[u8; 8] = b"VICMAN01";
/// The first of the identity's parts: a change of the format or of what a
/// name follows from changes it.
const VERSION: &[u8] = b"warm-manifest-v1";
const IDENTITY: usize = 32;
const HEADER: usize = MAGIC.len() + IDENTITY;
const RECORD: usize = 32;
/// [`load`]'s word for a manifest of another identity.
const STALE: &str = "another build's, replaced at the next save";

/// Variables of these names change nothing a blob's name follows from:
/// runtime knobs, scripted input (a path that a test harness gives each
/// run), logging and this switch itself.
const RUNTIME_ONLY: [&str; 319] = [
    "CLANCY_COPY_ENHANCED_BARRIER",
    "CLANCY_PHOTOS",
    "CLANCY_PHONE_PHOTOS",
    "CLANCY_OPTION_SCRIPT",
    "CLANCY_RT_NO_HITS",
    "CLANCY_SLFG_CAMERA",
    "CLANCY_CARD_STALL_REMOVE",
    "CLANCY_HEAP_AHEAD",
    "CLANCY_HEAP_FIRST_AHEAD",
    "CLANCY_HEAP_KEEP",
    "CLANCY_PRELOAD",
    "CLANCY_KEEP_GRAPHICS_PIPELINES",
    "CLANCY_KEEP_DRAWN_PIPELINES",
    "CLANCY_KEEP_WORLD_LOAD",
    "CLANCY_QUAD_PREWARM",
    "CLANCY_QUAD_VARIANT_WAIT",
    "CLANCY_PIPELINE_WAIT_MS",
    "CLANCY_PIPELINE_HOLD_PRIORITY",
    "CLANCY_MESH_WARM",
    "CLANCY_PIPELINE_BLOBS_MEMORY_MB",
    "CLANCY_WORKER_STACK_MB",
    // How many threads prepare shaders and pipelines at most (`super::make`):
    // when they are made, not what they are.
    "CLANCY_SHADER_THREADS",
    // Who makes the pipelines, when and in what order (`super::make`), never
    // what one is: the workers' count (an older name of
    // `CLANCY_PRELOAD_THREADS`, whose `CLANCY_PRELOAD_` names are left out by
    // prefix; `=1` is how a compiler crash is found, and it threw the manifest
    // away for that run and again for the next), the workers after a `drawn`
    // hold, what the hold waits for, and whether a worker passes over a
    // pipeline whose new shaders another is compiling.
    "CLANCY_PIPELINE_WORKERS",
    "CLANCY_PIPELINE_BACKGROUND_THREADS",
    "CLANCY_PIPELINE_HOLD",
    "CLANCY_PIPELINE_SCAN",
    "CLANCY_LOG",
    "CLANCY_CARD_TIMES",
    "CLANCY_TRACY_FINE",
    "CLANCY_TRACY_WAIT",
    "CLANCY_INPUT_SCRIPT",
    "CLANCY_WARM_MANIFEST",
    // The title's recording-thread count (`apps/clancy` `subrender`): it does
    // not reach a pipeline's description, so a live A/B of it keeps the manifest.
    "CLANCY_SUBRENDER_WORKERS",
    // Whether strand hair goes to the sun's hair tile shadows (`apps/clancy`
    // `hooks::hair_tile_shadows`): a byte of the title's draw flags, not how a
    // pipeline is made.
    "CLANCY_HAIR_TILE_SHADOWS",
    // The order the recording threads take the title's render phases in, and
    // the priority of its two longest (`apps/clancy` `phase_order`): when a
    // phase is recorded, not how a pipeline is made.
    "CLANCY_SUBRENDER_ORDER",
    "CLANCY_SUBRENDER_BOOST",
    // Whether the job workers are woken at the main thread's joins
    // (`clancy_hle`'s `joinwake`): when work runs, not how a pipeline is made.
    "CLANCY_JOIN_WAKE",
    // How many mip levels' bytes are kept (`crate::mips`), and the folder the
    // translated shaders are written to for a look: neither reaches a
    // pipeline's description, and a run with either set threw the manifest away.
    "CLANCY_KEPT_MIPS_MB",
    "CLANCY_SHADER_SAVE",
    // The DLSS preset NGX is asked for (the launcher asks its default for an
    // older DLSS picked on the Graphics page): NGX's own work, not the title's
    // pipelines.
    "CLANCY_DLSS_PRESET",
    "CLANCY_DLSS_ULTRA_PERFORMANCE_L",
    // The crowd and traffic parts (`clancy_hle::population`): the title's
    // density getters, no pipeline.
    "CLANCY_CROWD_DENSITY",
    "CLANCY_TRAFFIC_DENSITY",
    // The title's watchdog, the frame pacing, which FSR library loads, where
    // card memory is placed (alias sharing), the low-latency mode, the frame
    // generation backend (Streamline or the layer's), the process's priority,
    // its Games task and the audio lock: none reaches a pipeline's description,
    // and the launcher's frame generation and pacing choices set some of them,
    // so a change there threw the warm manifest away and compiled everything
    // again.
    "CLANCY_TITLE_WATCHDOG",
    // A script's fault through a null object left to end the run
    // (`clancy_loader` `script_vm`): the title's CPU code, never a pipeline.
    "CLANCY_SCRIPT_FAULT",
    // The title's entity test past a model it does not know, left to end
    // the run (`clancy_loader` `entity_test`): CPU code, never a pipeline.
    "CLANCY_ENTITY_FAULT",
    "CLANCY_EVEN_PACING",
    // How the title's frames are paced (`crate::frame`): waits on its thread, no pipeline.
    "CLANCY_PACING",
    "CLANCY_FSR_VERSION",
    // FSR 4's model (`crate::fsr4model`): which provider AMD's upscaler library runs, no pipeline of the layer's.
    "CLANCY_FSR4_MODEL",
    "CLANCY_ALIAS_SHARE",
    "CLANCY_ALIAS_BYTES",
    "CLANCY_ANTILAG2",
    "CLANCY_FG_BACKEND",
    "CLANCY_PRIORITY",
    "CLANCY_MMCSS",
    // How high the title's own threads may run (`clancy_hle`'s `placement`):
    // thread priorities, not the title's pipelines.
    "CLANCY_TITLE_PRIORITY_CAP",
    // The 16-bit depth bias at the host's scale: no translation reads it (no `clancy_shader`
    // switch), and the rasterizer state it changes is not in a pipeline's description; a pipeline
    // it changes has a blob name of its own
    // (`GraphicsState::host_changes`), so switching keeps the list of pipelines kept between runs
    // and makes those pipelines anew when it is read, not a blob made under the other value.
    "CLANCY_D16_BIAS",
    // As the depth bias: a mesh pipeline it changes has a blob name of its own, made at its first
    // draw in the run after the switch.
    "CLANCY_MESH_CONSERVATIVE",
    "CLANCY_SECOND_LOD_BIAS",
    // The least anisotropy of the title's sampler descriptors: no pipeline holds them.
    "CLANCY_ANISOTROPY",
    // The texture distance an AMD card of 11 GB or more takes (`clancy_hle`'s settings): an
    // option of the title's, no pipeline.
    "CLANCY_AMD_TEXTURE_DISTANCE",
    "CLANCY_AUDIO_LOCK",
    // Whether our audio decoder threads flush denormal floats (`clancy_hle`'s
    // `audio`): no pipeline.
    "CLANCY_AUDIO_FTZ",
    // Whether the XMA decoders' inverse transform runs with AVX2 (`clancy_formats`'
    // `xma`): the same samples, no pipeline.
    "CLANCY_XMA_SIMD",
    // Whether the title's game saves are written on a thread of ours
    // (`clancy_hle`'s `xgamesave`): no pipeline.
    "CLANCY_ASYNC_SAVES",
    // Whether upload memory is made ahead on a thread of ours, one maker at a
    // time (`crate::ahead`): when memory is made, not what a pipeline is.
    "CLANCY_UPLOAD_AHEAD",
    "CLANCY_KEEP_DISPLAY_ON",
    "CLANCY_TITLE_GUARDS",
    // The input mapping and button prompts, and the mouse and driving knobs
    // with them: the play launchers set different values of the first four
    // (mnk/pad, keys/xbox/playstation) and of the last two between them, and
    // all of them are read in `clancy_hle`'s input module (`gameinput`) or in
    // the host's window - none reaches a pipeline's description or a
    // translation's settings. Leaving them in the identity threw the warm
    // manifest away every time a run switched between launchers (say
    // keyboard/mouse to a pad), and the whole description of the drawn
    // pipelines was then made again: a minute or more of worker time, on
    // every change of controller.
    "CLANCY_CONTROLS",
    "CLANCY_PROMPTS",
    "CLANCY_MOUSE_CAMERA",
    "CLANCY_KEYBOARD_DRIVING",
    "CLANCY_FLIGHT_MOUSE",
    "CLANCY_WHEEL_MENU_KEYS",
    "CLANCY_VEHICLE_AUTO_CENTER",
    // The water disturbers' order (`clancy_hle::water_order`): hooks on the
    // title's CPU code that order its disturber records and count reads. It
    // reaches no pipeline's description, and its off, on and probe runs
    // must start from the same warm manifest to be compared at all.
    "CLANCY_WATER_DISTURBER_ORDER",
    "CLANCY_RAIN_FIX",
    "CLANCY_WEATHER_TEST",
    // Whether prebuilt ray tracing structures are compacted (`crate::rt`): no pipeline changes.
    "CLANCY_RT_COMPACT_PREBUILT",
    "CLANCY_HITCH_MS",
    "CLANCY_HITCH_STACKS",
    // Whether sparse texture heaps are compacted (`crate::mips`): no pipeline changes.
    "CLANCY_TEXHEAP_COMPACT",
    "CLANCY_TEXHEAP_COMPACT_MS",
    // Whether streamed mip reads are detiled on the card (`crate::gpudetile`): a pass of the
    // layer's own, no pipeline of the title's changes.
    "CLANCY_GPU_DETILE",
    "CLANCY_STREAM_PRESSURE",
    // Whether a full streamed pool lets the pressure come down (`crate::cardmem`): what is asked
    // of the pool, not how a pipeline is made.
    "CLANCY_STREAM_FULL_POOL_CALM",
    // How long idle host copies and spare heaps are kept on a PC with little
    // memory (`crate::lowram`): what is kept, not how a pipeline is made.
    "CLANCY_LOW_RAM",
    // How much is kept for speed while Windows' commit headroom is low
    // (`crate::lowram`): what is kept, not how a pipeline is made.
    "CLANCY_COMMIT_PRESSURE",
    // A creation refused for want of memory tried once more after letting go
    // of what is kept (`crate::oomretry`): what is kept, not how a pipeline is made.
    "CLANCY_OOM_RETRY",
    // Uploads made again (`crate::uploadretry`): title memory's bytes, no program.
    "CLANCY_UPLOAD_RETRY",
    "CLANCY_UPLOAD_REFUSE",
    // How the medium performance panel is drawn (`crate::overlay::perf`): the
    // panel only.
    "CLANCY_PERF_OVERLAY_STYLE",
    // What the performance panels' large number is while frame generation runs
    // (`crate::overlay::perf`): the panel only.
    "CLANCY_PERF_OVERLAY_BIG",
    // The host's own fast paths and their A/B switches: how descriptor slots
    // are locked (`descriptor::host`'s stripes), the per-list memo of shadow
    // copies, the copy batching, view mirroring, list reuse, held-object
    // release and fence-wait detours, skipping the submit of a list given back
    // empty, and the cache of the bound heaps' tables at draws
    // (`crate::perf_flags`). Each changes how the host schedules and records
    // its work, never what a pipeline is described as or how a shader is
    // translated; turning one off for an A/B threw the warm manifest away.
    "CLANCY_DESCRIPTOR_STRIPES",
    "CLANCY_COPY_MEMO",
    "CLANCY_OPT_SKIP_UNTOUCHED_LISTS",
    "CLANCY_OPT_COPY_BATCH",
    "CLANCY_OPT_VIEW_MIRROR",
    "CLANCY_OPT_LIST_REUSE",
    "CLANCY_OPT_RELEASE_HELD",
    "CLANCY_OPT_FENCE_WAIT",
    "CLANCY_FAST_HEAP_TABLES",
    // When placed textures, heaps, host copies and ray tracing's structures
    // that are let go of are released (`crate::host::retire_as`).
    "CLANCY_RETIRE_HOLD_HEAPS",
    // The long-session report (`crate::sessionwatch`) and the residency
    // priorities set on allocations already made (`crate::residency`): a log
    // line and the driver's eviction order.
    "CLANCY_SESSION_WATCH",
    // The count of the title's constant heap (`apps/clancy` `constant_heap`):
    // a thread that reads the title's memory and writes log lines.
    "CLANCY_CONSTANT_HEAP_WATCH",
    // The title's 48-byte record pool (`apps/clancy` `record_pool`): its size
    // at boot and the scratch for a taker with none.
    "CLANCY_POOL48",
    "CLANCY_POOL48_SCRATCH",
    // The constant heap's tail (`apps/clancy` `constant_heap::tail`): patches
    // in the title's allocator and a larger last graphics arena, no pipeline.
    "CLANCY_CONSTANT_HEAP_TAIL",
    "CLANCY_RESIDENCY_PRIORITY",
    "CLANCY_RESIDENCY_ALIAS_POOL",
    "CLANCY_RESIDENCY_VIEW_HEAPS",
    // What the title is told of its memory (`clancy_hle`'s `xmem`) and which
    // of its movies are skipped (`bink`): read by the title's modules, not by
    // pipeline creation or translation.
    "CLANCY_TITLE_MEMORY",
    "CLANCY_SKIP_INTRO",
    "CLANCY_SKIP_BINK",
    // The settings menu's start options, which `clancy run` sets from the
    // menu's file: the performance panel and its look (`crate::overlay`), the
    // advisor, the picture's stretch (`crate::planes`), the window's display
    // mode (which Alt+Enter keeps for the next start; `CLANCY_BORDERLESS` is its
    // older synonym), and the DualSense and
    // haptics options (`clancy_hle`'s input module). The overlay and the
    // planes make their own pipelines on the device, apart from the title's
    // and their blobs. In the identity, changing any of them in the menu
    // threw the warm manifest away at the next start. The menu's HDR and
    // frame generation unlocker options stay in it
    // (`clancy_hle::settings`' test classifies every start option).
    "CLANCY_PERF_OVERLAY",
    "CLANCY_PANEL_SCALE",
    "CLANCY_PANEL_CORNER",
    "CLANCY_PANEL_OPACITY",
    "CLANCY_PANEL_COLOR",
    "CLANCY_PANEL_SMALL_DETAIL",
    "CLANCY_NO_ADVISOR",
    // The performance warnings (`crate::overlay::warnings`): cards over the
    // frame and lines in the log.
    "CLANCY_PERF_WARNINGS",
    "CLANCY_STRETCH",
    "CLANCY_DISPLAY_MODE",
    "CLANCY_BORDERLESS",
    "CLANCY_DS_TRIGGERS",
    "CLANCY_DS_TRIGGER_STRENGTH",
    "CLANCY_DS_LIGHTBAR",
    "CLANCY_DS_HAPTICS",
    "CLANCY_HAPTICS_GAIN_DB",
    // How the storage workers inflate zlib (`clancy_hle`'s dstorage): the
    // same bytes either way.
    "CLANCY_INFLATE",
    // Whether the driver's mapped shader cache files are dropped from our
    // working set (`crate::drivercache`): memory only.
    "CLANCY_DRIVER_CACHE_TRIM",
    // Where the title's command lists are translated (`crate::list`'s
    // deferred records): no pipeline changes.
    "CLANCY_DEFER_LISTS",
    "CLANCY_DEFER_WORKERS",
    // How many frames AMD cards hold ray-traced dispatches and FSR frame
    // generation after the start and a loading screen (`crate::rt`,
    // `crate::dlssfg`): which draws run, not how a pipeline is made.
    "CLANCY_RT_HOLD_FRAMES",
    "CLANCY_FSR_FG_HOLD_FRAMES",
    // Whether a ray-traced dispatch dropped for the hold or for unbuilt structures has its
    // texture outputs cleared in its place (`crate::rt`, `crate::draw`): commands recorded,
    // not how a pipeline is made.
    "CLANCY_RT_DROP_CLEAR",
    // Which pieces' copies the copy queue runs behind the host queues
    // (`crate::host`): when copies run, not how a pipeline is made.
    "CLANCY_PIECES_COPY_ORDER",
    // Where the ray-tracing counters lie (`crate::rt`): the buffer's memory,
    // not how a pipeline is made.
    "CLANCY_RT_COUNTS",
    // Tests for a card that stops in ray tracing: the flags ray tracing
    // structures are built with (`crate::rt`) and a clamp of the ray-traced
    // lighting programs' indirect dispatches by the layer's own pass
    // (`crate::indirect`): no pipeline of the title's changes.
    "CLANCY_RT_NO_UPDATE",
    "CLANCY_RT_FAST_BUILD",
    "CLANCY_GUARD_RT_DISPATCH",
    // Whether copies of title memory may go on the card in the grace after a
    // frame reset (`crate::cardmem`): where a copy lies, not how a pipeline
    // is made.
    "CLANCY_PLACE_AT_RESET",
    "CLANCY_MEM_RECOVER",
    "CLANCY_CARD_BUDGET_FOR",
    // Whether Windows' commit headroom counts the page files' growth
    // (`crate::pagefile`): which pipelines are kept, not how one is made.
    "CLANCY_COMMIT_GROWTH",
    // Whether a commit Windows refuses for its limit is asked again
    // (`clancy_hle` xmem): the title's memory, not how a pipeline is made.
    "CLANCY_COMMIT_RETRY",
    // Whether a buffer object leaves its class when a writable view of it
    // is made (`crate::bufobj`): which copy a view shows, not how a
    // pipeline is made.
    "CLANCY_BUFOBJ_WRITE_EARLY",
    // Whether AMD cards put a global UAV barrier before and after the
    // ray-traced gathers' dispatches (`crate::rt`): barriers on the list,
    // not how a pipeline is made.
    "CLANCY_RT_GATHER_BARRIER",
    // Whether a global barrier follows the distant windows' culling
    // dispatch (`crate::barriers`): a barrier on the list, not how a
    // pipeline is made.
    "CLANCY_WINDOW_CULL_BARRIER",
    // Whether a shadow draw waits for its pipeline being made instead of
    // being skipped (`pipeline::make`): when a draw runs, not how a
    // pipeline is made.
    "CLANCY_SHADOW_WAIT",
    // Whether a draw of a pixel pass of the title's culling waits for its
    // pipeline being made (`pipeline::make`): when a draw runs, not how a
    // pipeline is made.
    "CLANCY_CULL_FIRST",
    // Where the pass that draws a depth plane's twin into the plane makes
    // its views (`crate::host`): which heap is bound, not how a pipeline is
    // made.
    "CLANCY_PLANE_MAIN_HEAP",
    // Whether physical pages' sections are committed whole or as they are
    // mapped (`clancy_hle` xmem): host memory, not how a pipeline is made.
    "CLANCY_XMEM_LAZY_COMMIT",
    // Whether the alias pool's targets with memory of their own are given
    // zeros at a discard (`crate::barriers`): work on the list, not how a
    // pipeline is made.
    "CLANCY_POOL_ZEROS_COMMITTED",
    // Whether the streamed pool is raised past the title's budget on large
    // cards (`crate::pager`): streaming memory, not how a pipeline is made.
    "CLANCY_STREAM_POOL_12G",
    // The automatic streamed pool of 7 to 10 GiB cards, and the guard that
    // lets go of spare card heaps past the budget (`crate::pager`,
    // `crate::cardmem`): memory, not how a pipeline is made.
    "CLANCY_STREAM_AUTO_FIFTHS",
    "CLANCY_SPILL_GUARD",
    "CLANCY_TEXHEAP_KEEP_EMPTY",
    "CLANCY_TEXHEAP_EMPTY_MIN_MS",
    // Where some render targets' memory comes from (`crate::placedrt`): a
    // texture is made with the same description either way.
    "CLANCY_PLACED_RT",
    // When the last table of ray tracing's bottom levels, and a structure
    // record, are let go (`crate::rt`), and whether the driver's cache is mapped at the end of
    // the loading (`crate::drivercache`): neither changes how a pipeline is
    // made.
    "CLANCY_RT_QUARANTINE_MS",
    // Whether a table names raw views' bytes off 16 by their place in the heap view (AMD):
    // the words a bind writes, not a pipeline.
    "CLANCY_HEAP_BYTES_PLACE",
    "CLANCY_RT_TRIM_LIVE",
    // Whether a bottom level's update made a full build short of the title's scratch takes
    // the layer's own (`crate::rt`): which builds run, not how a pipeline is made.
    "CLANCY_RT_OWN_SCRATCH",
    "CLANCY_DRIVER_CACHE_WARM",
    // Whether committed read-only textures are paged in the background
    // (`crate::residency`): when memory is resident, not how a pipeline is
    // made.
    "CLANCY_ASYNC_RESIDENT",
    // Whether the pipelines' blobs are kept in a pack or a file each
    // (`pipeline::blobs`): where a made pipeline is kept, not how it is made.
    "CLANCY_PIPELINE_PACK",
    // Whether released pipelines are made again from their blobs while the
    // game is idle (`pipeline::make`): when a pipeline is made, not how.
    "CLANCY_PSO_IDLE_HYDRATE",
    // How many resets a command allocator is kept for under Wine
    // (`crate::allocators`): host memory use, not how a pipeline is made.
    "CLANCY_ALLOCATOR_RESETS",
    // Intel cards' workarounds (`crate::arc`): how lists are recorded, kept and cut, not how
    // a pipeline is made.
    "CLANCY_MESH_REST",
    "CLANCY_ALLOCATOR_PER_LIST",
    "CLANCY_LIST_CUT",
    "CLANCY_LIST_CUT_MESH",
    "CLANCY_COMMAND_MEMORY",
    "CLANCY_D3D12_BACKGROUND",
    "CLANCY_ARC_ATOMIC64",
    // Whether the title's reactive and transparency masks are given to FSR
    // (`crate::fsr`): an upscaler's input, not how a pipeline is made.
    "CLANCY_FSR_MASKS",
    // Whether an upscaler's history restarts after a pause (`crate::dlss`'s
    // `LastRun`): an upscaler's input, not how a pipeline is made.
    "CLANCY_UPSCALER_PAUSE_RESET",
    // Whether a change between DLSS, FSR and DittoSR is made while the
    // title runs (`crate::dlss::live_change`): which upscaler runs, not how
    // a pipeline is made.
    "CLANCY_UPSCALER_LIVE",
    "CLANCY_UPSCALER_SETTLE_MS",
    // Whether, on an AMD card, a change of the upscaler that takes the
    // title's frame reset waits for the next start
    // (`crate::dlss::reset_held_on_amd`): when the change comes, not how a
    // pipeline is made.
    "CLANCY_AMD_UPSCALER_AT_START",
    // Which picture frame generation shows at a reset (`crate::dlssfg`):
    // presentation, not how a pipeline is made.
    "CLANCY_FG_RESET_KEPT",
    // A test that removes the host device after some seconds
    // (`crate::host`): no pipeline changes.
    "CLANCY_TEST_REMOVE_DEVICE",
    // Whether a crash writes a small dump beside the crash log
    // (`clancy-loader` `crashdump`) and compares the title's code with its
    // file (`code_flip`): after the run, not how a pipeline is made.
    "CLANCY_CRASH_MINIDUMP",
    "CLANCY_CODE_FLIP",
    // Whether the alias pool's heaps let go of are evicted (`crate::poolheap`):
    // card memory, not how a pipeline is made.
    "CLANCY_ALIAS_EVICT",
    // Whether the log's lines are written by a thread of their own
    // (`clancy_core::logging`): logging only.
    "CLANCY_ASYNC_LOG",
    // Which decoder unpacks the DirectStorage BCPack textures
    // (`clancy_formats::bcpack_fast`): the same bytes, no pipeline changes.
    "CLANCY_FAST_BCPACK",
    // Whether owned host copies are placed in ranges freed by others
    // (`crate::ownedslab`): where a buffer goes, not how a pipeline is made.
    "CLANCY_SLAB_REUSE",
    // The size of the card's heaps of placed buffers on a small card, and
    // how soon an empty one goes (`crate::heaps`): memory, not pipelines.
    "CLANCY_SMALL_HEAPS",
    // Whether neighbouring texture barriers of a call are joined
    // (`crate::barriers`): barriers on the list, not how a pipeline is made.
    "CLANCY_BARRIER_BATCH",
    // Whether the title's watchdog is fed while the card stands still
    // (`crate::stall`): the watchdog, not how a pipeline is made.
    "CLANCY_STALL_FEEDS",
    // Whether a thread that ends gives back its unused staging slots
    // (`crate::descriptor::stage`): descriptor slots, not pipelines.
    "CLANCY_STAGED_EXIT_RETURN",
    // The DirectStorage workers' thread priority, count, staging and handles,
    // and what they do while requests are late (`clancy_hle` dstorage and its
    // `catchup`): scheduling, not pipelines. (A player asked to try more
    // workers had every pipeline made again.)
    "CLANCY_DSTORAGE_PRIORITY",
    "CLANCY_DSTORAGE_WORKERS",
    "CLANCY_DSTORAGE_STAGING_MB",
    "CLANCY_DSTORAGE_SIDE_BY_SIDE",
    "CLANCY_DSTORAGE_FILE_READS",
    "CLANCY_DSTORAGE_CATCH_UP",
    "CLANCY_DSTORAGE_LATE_BOOST",
    "CLANCY_DSTORAGE_IN_ORDER",
    "CLANCY_DSTORAGE_URGENT",
    "CLANCY_DSTORAGE_HELPERS",
    // The decoded-result store's size and its check (`clancy_hle` dstorage
    // `store`, the only reader of either): which bytes are kept on disk and
    // whether a hit is decoded again to compare, never a pipeline.
    "CLANCY_DSTORAGE_CACHE_GB",
    "CLANCY_DSTORAGE_CACHE_CHECK",
    // Whether a Series S streamed pool rises by the card's room (`crate::pager`):
    // how much streams, not how a pipeline is made.
    "CLANCY_SERIES_S_TEXTURE_ROOM",
    // Whether the phone photo readers read an item's block at its row pitch
    // (`apps/clancy` `copyback`): CPU reads, not pipelines.
    "CLANCY_PHOTO_LAYOUT",
    // Whether the phone photo's readback copy is bracketed from
    // RENDER_TARGET (`crate::list` `copy_into_block`): barriers in a list,
    // not pipelines.
    "CLANCY_PHOTO_COPY_FROM_RT",
    // Where the phone photo's readback block is written for a look
    // (`apps/clancy` `photodump`): a diagnostic file, not pipelines.
    "CLANCY_PHOTO_DUMP",
    // A small card's margin under its budget before the layer's target
    // (`crate::cardmem`): how much card memory is used, not how a pipeline
    // is made.
    "CLANCY_VRAM_MARGIN_MB",
    // The card's memory reserved for the process on a small card
    // (`crate::cardmem`): what the system keeps for it, not how a pipeline
    // is made.
    "CLANCY_VRAM_RESERVE",
    // A named card budget that falls as the system's does, for a run that
    // plays a small card on a larger one (`crate::cardmem`): how much card
    // memory is used, not how a pipeline is made.
    "CLANCY_CARD_BUDGET_FOLLOW",
    // How the alias pool's members are packed in its heaps (`crate::poolheap`) and the
    // size of the chunks streamed geometry's buffers get memory in (`crate::pieces`):
    // where resources lie in card memory, not how a pipeline is made.
    "CLANCY_ALIAS_PACK_BEST",
    "CLANCY_GEOMETRY_CHUNK_MB",
    // How many pipelines the driver compiles at once (`super::blobs`):
    // when one is made, not how it is described.
    "CLANCY_COMPILE_LANES",
    // Whether a device removal strikes the pipelines in the making when the
    // card stopped inside a list, and whether pipelines left out after
    // removals are tried again (`super::make`): which pipelines are made
    // after a removal, not how they are described.
    "CLANCY_STRIKE_STOPPED_LIST",
    "CLANCY_WARM_BAD_RETRY",
    // Whether the title's MSAA resolves are checked before they are
    // recorded (`crate::list` `resolve`): commands in a list, not pipelines.
    "CLANCY_RESOLVE_CHECK",
    // Whether MVFG is sized by the motion vectors' grid (`crate::dlssfg`,
    // `crate::mvfg`): its own passes, not the title's pipelines.
    "CLANCY_MVFG_MOTION_GRID",
    // Whether a new translation in the shader cache is flushed to disk before it is kept or
    // ends in a checksum (`crate::shader_cache`): how an entry is written, not its translation
    // nor how a pipeline is made.
    "CLANCY_SHADER_CACHE_FAST_WRITE",
    // Whether the translations' host code is let go from memory and translated again for a
    // pipeline made later (`super::release_code`): the same code, by its BLAKE3, or the
    // same bindings; memory, not how a pipeline is described.
    "CLANCY_RELEASE_SHADER_CODE",
    // Whether the DLSS INT8 package is loaded, its modes and whether it makes the generated
    // frames (`crate::dlssint8`): NGX's work inside its own DLLs, not the title's pipelines.
    "CLANCY_DLSS_INT8",
    "CLANCY_DLSS_INT8_FG",
    // Whether the settings menu and the pipelines' progress are 2.0's painted cards
    // (`crate::overlay::cards`): what the overlay draws, not the title's pipelines.
    "CLANCY_MENU_CARD",
    // Which stops of the title's own it goes on from (`apps/clancy` `title_stops`): the
    // title's CPU code, not a pipeline.
    "CLANCY_SKIP_TITLE_STOPS",
    // The batch contexts of the title's frame jobs and the wait for a free one (`apps/clancy`
    // `job_contexts`, `clancy_loader::wait_for_job_contexts`): the title's CPU jobs, not a pipeline.
    "CLANCY_JOB_CONTEXTS",
    "CLANCY_JOB_CONTEXT_WAIT",
    // Whether a push onto the title's full ring of render-phase jobs waits for room (`apps/clancy`
    // `phase_room`): which thread records a phase and when, not how.
    "CLANCY_PHASE_QUEUE_WAIT",
    // Whether a put into a queue of the title yields its core while it waits for its turn
    // (`apps/clancy` `queue_put`): the title's CPU code, not a pipeline.
    "CLANCY_QUEUE_PUT_YIELD",
    // Whether a submission waits for fewer lists in the air without the submission lock
    // (`crate::perf_flags`): how submissions wait, not a pipeline.
    "CLANCY_MOST_WAIT_UNLOCKED",
    // Whether a pipeline nobody asked for is let go during a present (`crate::warm_release`):
    // when one is released, not how it is made.
    "CLANCY_PRESENT_RELEASE_TURN",
    // The room of the title's scene queue (`apps/clancy` `scene_queue`): where an array of
    // the title's lies, not a pipeline.
    "CLANCY_SCENE_QUEUE_ROOM",
    // Whether a pack's entry with no type is passed over (`apps/clancy` `entry_type`):
    // the title's reading of its files, not a pipeline.
    "CLANCY_ENTRY_TYPE_GUARD",
    // The decoded zlib kept in memory (`clancy_hle` dstorage) and the helpers that make a
    // large burst's textures (`crate::mips::burst`): when bytes and textures are made, not
    // what a pipeline is.
    "CLANCY_INFLATE_CACHE_MB",
    "CLANCY_TEXTURE_HELPERS",
    // Processor time only: how a bind's tables are looked over (`crate::draw`), which threads
    // wait for a global block's table (`apps/clancy` `tablewriters`), how the table of ray
    // tracing's bottom levels is made again (`crate::rt`), which pages of a buffer object go up
    // (`crate::pagesums`), the counts of the four (`crate::cpucounts`), and the measuring aid that
    // changes them, and no other switch, while the title runs (`crate::ab`).
    "CLANCY_SLOT_VIEWS_SKIP",
    "CLANCY_GLOBAL_TABLE_LOCKS",
    "CLANCY_RT_LIVE_PAGES",
    "CLANCY_BUFOBJ_PAGES",
    // How many calls a submission's lists go to the queue in (`crate::host` `Host::submit`).
    "CLANCY_SUBMIT_MERGE",
    "CLANCY_CPU_COUNTS",
    "CLANCY_AB",
    // The variables below are the menu's options and the launcher's choices. What the title
    // describes otherwise under one of them has another key of its own (`super::make::key_of`);
    // the layer makes the same blob's name of the same key, since none is read by the
    // translation, the replacements, the root signature or the host's description
    // (`HostPipeline::make`). The same options set in settings.ini or in F10 were never in
    // the identity. `CLANCY_HDR` and `CLANCY_RT_OMM` stay in it: the first as decided before,
    // the second is the translation's and a pipeline flag.
    //
    // The title's own state on the CPU: its weather schedule (`clancy_hle::weather`; the
    // launcher sets it for a preparation alone, whose manifest the game then threw away) and
    // its first-person view (`clancy_hle::firstperson`).
    "CLANCY_WEATHER_FIX",
    "CLANCY_GI_AFTER_ULTRA",
    "CLANCY_FIRST_PERSON",
    // The layer's texts, what the title's store says is owned (`clancy_hle`'s `xstore`), and a
    // test of the launcher's that `clancy.exe` does not read.
    "CLANCY_LANGUAGE",
    "CLANCY_OWNED",
    "CLANCY_LAUNCHER_NVIDIA",
    // The mouse (`clancy_hle`'s `gameinput`), as the input mapping above.
    "CLANCY_MOUSE_SENS",
    "CLANCY_MOUSE_INVERT_Y",
    // The window's monitor, the display mode the title is told and the swap chain's size
    // (`crate::monitor`, `crate::dxgi`, `crate::output_mode`), the title's output size in its
    // settings block, the frame clock (`crate::frame`), the present's interval, and the HUD
    // planes' viewports (`crate::hud_layout`).
    "CLANCY_MONITOR",
    "CLANCY_DISPLAY_SIZE",
    "CLANCY_RESOLUTION",
    "CLANCY_FRAME_RATE",
    "CLANCY_VSYNC",
    "CLANCY_HUD_PLACEMENT",
    "CLANCY_HUD_SCALE",
    "CLANCY_UW_MENUS",
    // NVIDIA's latency markers and its frame warp (`crate::reflex`, `crate::latewarp`).
    "CLANCY_REFLEX",
    "CLANCY_REFLEX_WARP",
    // What a row of long Reflex sleeps before the game tick does (`crate::reflex`):
    // when the update thread waits, not how a pipeline is made.
    "CLANCY_REFLEX_SLEEP_GUARD",
    // Whether the first bind of a pipeline is made one thread at a time
    // (`super::first_bind`): when a bind runs, not how a pipeline is made.
    "CLANCY_PSO_FIRST_BIND_LOCK",
    // Which upscaler and frame generator run in place of the title's, at which scale, and the
    // layer's own passes after them (`crate::dlss`, `crate::dlssd`, `crate::dlssfg`,
    // `crate::xefg`, `crate::sharpen`, `crate::planes`), whose pipelines are not the title's.
    "CLANCY_UPSCALER",
    "CLANCY_UPSCALER_SCALE",
    "CLANCY_DLSS_RR",
    // AMD's denoiser before FSR (`crate::rayregen`): its prepass and its context are the layer's.
    "CLANCY_FSR_RAY_REGEN",
    // The neural rendering network before or after FSR (`crate::nrnet`): a library of its own on
    // the layer's copy of the colour or on FSR's output; no pipeline of the title's.
    "CLANCY_NEURAL_RENDERING",
    "CLANCY_NEURAL_RENDERING_AFTER",
    "CLANCY_DLSS_RR_SHARPEN",
    "CLANCY_DLSS_RR_WATER",
    // When the idle DLSS super resolution goes under ray reconstruction
    // (`crate::dlss`): a feature of NGX's, not a pipeline of the title's.
    "CLANCY_DLSS_SR_BACKOFF",
    "CLANCY_DLSS_STABILISE",
    "CLANCY_XESS_JITTER",
    "CLANCY_SHARPENING",
    "CLANCY_EXPOSURE",
    "CLANCY_FRAME_GENERATION",
    "CLANCY_FRAME_GENERATOR",
    "CLANCY_XESS_FG",
    // Which of its denoising passes the title dispatches: bytes of its CPU code
    // (`apps/clancy` `apply_denoiser_patches`).
    "CLANCY_TITLE_DENOISERS",
    // The white and the peak of the HDR10 picture (`crate::hdr`): constants of the layer's own
    // passes and the luminance the title is told.
    "CLANCY_HDR_PAPER_WHITE",
    "CLANCY_HDR_MAX_NITS",
    // Where upload memory lies on an NVIDIA card (`crate::nvapi`) and how many levels streamed
    // textures drop (`crate::cardmem`): memory.
    "CLANCY_CVV",
    "CLANCY_TEXTURE_DETAIL",
    // Whether the listed graphics pipelines stay resident from the menu on (`super::make`), as
    // `CLANCY_KEEP_GRAPHICS_PIPELINES`.
    "CLANCY_PIPELINES_ALL",
    // Code of the title's CPU in four hot places (`apps/clancy` `title_spin`) and three guards
    // of its pools and record sets (`vehicle_pool`, `record_set`, `pool_empty`): processor
    // code, not a pipeline.
    "CLANCY_TITLE_SPIN",
    "CLANCY_VEHICLE_POOL_GUARD",
    "CLANCY_RECORD_SET_GUARD",
    "CLANCY_POOL_EMPTY_GUARD",
    // For weak processors and thread placement: the title's recording-thread count
    // (`apps/clancy` `subrender`), its division by four (`title_spin`), the audio decoder's
    // store of decoded Opus (`clancy_hle` `apu`), a lock holder's priority
    // (`clancy_core::lockboost`) and CPU set preferences (`clancy_core::cpusets`): processor
    // work, not a pipeline.
    "CLANCY_WEAK_RECORDERS",
    "CLANCY_TITLE_DIV",
    "CLANCY_OPUS_CACHE",
    "CLANCY_LOCK_BOOST",
    "CLANCY_SLOW_FIRST",
    "CLANCY_SMT_SPLIT",
    // Four changes to the title's processor code for processors of few or slow cores
    // (`apps/clancy` `title_cpu`): processor code and the title's own pipeline objects, not a
    // pipeline of ours.
    "CLANCY_TITLE_CAS_ADD",
    "CLANCY_TITLE_FAST_SCAN",
    "CLANCY_TITLE_PSO_CACHE",
    "CLANCY_TITLE_JOB_RING",
    // Whether a mip handle's change is told apart from the changes of buffer memory
    // (`crate::descriptor::stage::mips_changed`): which staged views are made again, not the
    // title's pipelines.
    "CLANCY_MIP_CHANGES_APART",
    // On a small card, freed copy ranges placed again and geometry in 2 MB chunks (`crate::cardmem`):
    // memory.
    "CLANCY_SMALL_CARD_PACK",
    // Which pipelines are kept ready, by the list carried here (`super::created`): memory.
    "CLANCY_KNOWN_DRAWN",
    "CLANCY_KNOWN_VARIANTS",
    // Fewer drawn pipelines kept on a small card (`super::created`): memory.
    "CLANCY_SMALL_CARD_PIPELINES",
    // The budget by what the card really holds of ours (`crate::cardheld`): memory.
    "CLANCY_CARD_RESIDENT",
    // Textures made for placed views let go when the pager unmaps their memory (`crate::resource`):
    // memory.
    "CLANCY_PLACED_UNMAP_RELEASE",
    // The mods loader's order and tries (`apps/clancy/src/mods.rs`).
    "CLANCY_MODS_LEGACY_ORDER",
    // Intel's XeSS frame generation, its limit off Intel's cards, its frames' pace and where XeLL waits
    // (`crate::xefg`): Intel's own shaders and what is shown, not the title's pipelines.
    "CLANCY_XESS_FG_UNLOCK",
    "CLANCY_XESS_FG_PACING",
    "CLANCY_XESS_FG_XELL_TICK",
    "CLANCY_XESS_FG_STEADY",
    "CLANCY_XESS_FG_RING2",
    // The script host of `mods\vise` started before the title (`apps/clancy/src/script_host.rs`):
    // a mod, not a pipeline.
    "CLANCY_VISE",
    // The console instructions replaced where they first fault (`clancy_loader::console_patch`):
    // the title's processor code, not its pipelines.
    "CLANCY_CONSOLE_INSN_PATCH",
    // Whether the title's cache write-back loop runs after its range is heard (`apps/clancy`
    // `heap_events`): no byte of any buffer follows.
    "CLANCY_SKIP_TITLE_CLWB",
    // How a piece's system copy is read on its way up (`crate::pieces`): the same bytes.
    "CLANCY_PIECES_READ_IN_PLACE",
    // Which lock a close's title bytes are read under (`crate::shadow`): the same bytes on the card.
    "CLANCY_UPLOAD_COPY_OFFLOCK",
    // When a pipeline is asked of the workers, at its bind or at its draw (`super::make`): the same
    // pipeline, made from the same description.
    "CLANCY_PIPELINE_ASK_AHEAD",
];
/// Nor do those with these prefixes.
const RUNTIME_ONLY_PREFIXES: [&str; 2] = ["CLANCY_PRELOAD_", "CLANCY_LOG_"];
/// Nor do these folders and files, which say where clancy keeps or finds
/// things outside the title's pipelines: its data, the blobs' folder (which
/// is in the identity as the folder itself), captures, the input script,
/// controls, and the upscaler, frame generation and pad libraries. Moving
/// one, or only quoting it differently, changed the hash and kept no
/// manifest before (the paths themselves are still read by their own code,
/// with its own rules). Not
/// `CLANCY_SHADER_REPLACE`, whose replacements a description is made from, nor
/// `CLANCY_GAME_DIR`, the title itself. The measuring files too (`CLANCY_METRICS`, the card
/// times' CSVs): a run that records them (the launcher's box names the file by the hour, and
/// `clancy benchmark` sets them all) kept no manifest for the next plain run.
const PLACES: [&str; 16] = [
    "CLANCY_METRICS",
    "CLANCY_CARD_TIMES_CSV",
    "CLANCY_CARD_PHASES_CSV",
    "CLANCY_DATA_DIR",
    "CLANCY_CACHE_DIR",
    "CLANCY_CAPTURE",
    "CLANCY_INPUT_SCRIPT",
    "CLANCY_CONTROLS_INI",
    "CLANCY_DLSS_PATH",
    "CLANCY_FSR_PATH",
    "CLANCY_DITTOSR_PATH",
    "CLANCY_XESS_PATH",
    "CLANCY_STREAMLINE_DIR",
    "CLANCY_SDL_PATH",
    "CLANCY_MFG_UNLOCKER_DLL",
    "CLANCY_DLSS_INT8_DIR",
];

/// `CLANCY_WARM_MANIFEST`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    On,
    Verify,
}

/// The words `CLANCY_WARM_MANIFEST` takes.
const WORDS: [&str; 9] = ["0", "off", "false", "no", "1", "on", "true", "yes", "verify"];

/// `CLANCY_WARM_MANIFEST`'s mode: on unless an off word or `verify`; a value
/// that is none of [`WORDS`] warns (`clancy_core::switch::word_in`) and is on.
fn parse_mode(value: Option<&OsStr>) -> Mode {
    match clancy_core::switch::word_in("CLANCY_WARM_MANIFEST", value, &WORDS) {
        Some("0" | "off" | "false" | "no") => Mode::Off,
        Some("verify") => Mode::Verify,
        _ => Mode::On,
    }
}

/// What `Pending::make` does with a pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Warm {
    /// Describes and makes it as without a manifest (`blobs::unless_on_disk`).
    Normal,
    /// Passes it over: its blob is on disk under the name the manifest has.
    Skip,
    /// Describes it as without a manifest and checks the name against it.
    Verify,
}

/// What `Pending::make` does with a pipeline made only for its blob
/// (`warming`), given whether the manifest has a name for it (`listed`) and
/// whether a blob of that name is on disk.
pub(crate) fn warm_decision(mode: Mode, warming: bool, listed: bool, on_disk: bool) -> Warm {
    if !warming || !listed || !on_disk {
        return Warm::Normal;
    }
    match mode {
        Mode::Off => Warm::Normal,
        Mode::On => Warm::Skip,
        Mode::Verify => Warm::Verify,
    }
}

/// Pipelines passed over by the manifest, and entries `verify` found wrong.
pub(crate) static SKIPPED: AtomicU64 = AtomicU64::new(0);
pub(crate) static MISMATCHED: AtomicU64 = AtomicU64::new(0);

type Entries = HashMap<[u8; 16], [u8; 16]>;

struct Loaded {
    mode: Mode,
    path: PathBuf,
    identity: [u8; IDENTITY],
    /// The executable's hash ([`Parts::exe`]), for the stamp ([`STAMP`]).
    exe: [u8; 32],
    state: Mutex<State>,
}

struct State {
    entries: Entries,
    /// Changed since the file was read or written.
    dirty: bool,
    /// The stamp ([`STAMP`]) does not name this run's executable and identity
    /// (missing, older, or a write of it failed): written at the next save even
    /// with the manifest unchanged ([`flush_loaded`]). Without it a stamp lost
    /// once (a kill between the manifest and the stamp, a failed write) kept
    /// `clancy preload-status` at `new-build` for as long as the manifest held.
    stamp_due: bool,
}

impl Loaded {
    /// The manifest at `path` for a run of `identity` and the executable `exe`:
    /// its entries if it is this identity's (else none, written anew at the next
    /// change), and whether its stamp is due. With what was found, for the log.
    fn open(mode: Mode, path: PathBuf, identity: [u8; IDENTITY], exe: [u8; 32]) -> (Loaded, &'static str) {
        let (entries, found) = match std::fs::read(&path) {
            Ok(bytes) => match decode(&bytes, &identity) {
                Some(entries) => (entries, "this build's"),
                None => (Entries::new(), STALE),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => (Entries::new(), "none"),
            Err(e) => {
                tracing::warn!(error = %e, path = %path.display(), "pipeline warm manifest: not read, written anew");
                (Entries::new(), "unreadable")
            }
        };
        let stamped = std::fs::read_to_string(path.with_file_name(STAMP)).ok().and_then(|text| read_stamp(&text));
        let stamp_due = stamped != Some((exe, identity));
        (Loaded { mode, path, identity, exe, state: Mutex::new(State { entries, dirty: false, stamp_due }) }, found)
    }
}

static MANIFEST: OnceLock<Loaded> = OnceLock::new();
/// One save at a time, in the order their contents were taken.
static FLUSHING: Mutex<()> = Mutex::new(());

fn state(loaded: &Loaded) -> std::sync::MutexGuard<'_, State> {
    loaded.state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads the manifest of this build, if it is on (`make::listed`, before
/// the listed pipelines are queued; until then every pipeline is made as
/// without one). Hashes the executable, on the calling thread.
pub(crate) fn load() {
    if MANIFEST.get().is_some() {
        return;
    }
    let mode = parse_mode(std::env::var_os("CLANCY_WARM_MANIFEST").as_deref());
    if mode == Mode::Off {
        tracing::info!("pipeline warm manifest: off (CLANCY_WARM_MANIFEST)");
        return;
    }
    let Some(dir) = super::blobs::entries_dir() else {
        tracing::debug!("pipeline warm manifest: off, the pipelines' blobs are not kept on disk");
        return;
    };
    let began = std::time::Instant::now();
    let Some((identity, exe)) = identity_now(dir) else { return };
    let (loaded, found) = Loaded::open(mode, dir.join(FILE), identity, exe);
    let count = state(&loaded).entries.len();
    if MANIFEST.set(loaded).is_err() {
        return;
    }
    let ms = began.elapsed().as_millis() as u64;
    if count > 0 {
        tracing::info!(entries = count, ?mode, ms, "pipeline warm manifest: loaded, pipelines with a blob on disk are passed over undescribed");
    } else if found == STALE {
        // Every pipeline is then described again (a minute or more): say
        // so where a release build's log shows it.
        tracing::info!(
            ?mode,
            ms,
            "pipeline warm manifest: made under another build, driver or another setting a pipeline depends on; not used, written anew"
        );
    } else {
        tracing::debug!(file = found, ?mode, ms, "pipeline warm manifest: no entries");
    }
}

/// The mode of a loaded manifest; [`Mode::Off`] without one.
pub(crate) fn mode() -> Mode {
    MANIFEST.get().map_or(Mode::Off, |loaded| loaded.mode)
}

/// The blob's name the manifest has for the title pipeline with `key`.
pub(crate) fn expected(key: &str) -> Option<String> {
    let loaded = MANIFEST.get()?;
    let key = hex16(key)?;
    let name = *state(loaded).entries.get(&key)?;
    Some(to_hex(&name))
}

/// The title pipeline with `key` was made, loaded or passed over under the
/// blob's name `name` (`blobs::take_last_name`). A key or name that is not
/// 32 lower-case hex digits is not kept. A name that holds this run's own
/// static sampler places (`run_own`, `super::samplers::take_run_own`) is not
/// kept either, and drops the key's entry: a later run never reads that blob,
/// and would pass the pipeline over for an older one of another name. A
/// preload cannot make such a pipeline ahead, so `preload-status` is told
/// (`super::prepare::note_unmade`).
pub(crate) fn note(key: &str, name: Option<String>, run_own: bool) {
    let Some(loaded) = MANIFEST.get() else { return };
    if run_own {
        super::prepare::note_unmade(
            key,
            "its blob is this run's alone (a static sampler not in the list)",
            super::prepare::Lasts::Yes,
        );
    }
    let mut state = state(loaded);
    if described_into(&mut state.entries, key, name.as_deref(), run_own) {
        state.dirty = true;
    }
}

/// [`note`] in `entries`; whether that changed them.
fn described_into(entries: &mut Entries, key: &str, name: Option<&str>, run_own: bool) -> bool {
    if run_own {
        return hex16(key).is_some_and(|key| entries.remove(&key).is_some());
    }
    name.is_some_and(|name| note_into(entries, key, name))
}

/// Puts `key`'s `name` in `entries`; whether that changed them.
fn note_into(entries: &mut Entries, key: &str, name: &str) -> bool {
    let (Some(key), Some(name)) = (hex16(key), hex16(name)) else { return false };
    entries.insert(key, name) != Some(name)
}

/// Drops the entry of the title pipeline with `key`.
pub(crate) fn forget(key: &str) {
    let (Some(loaded), Some(key)) = (MANIFEST.get(), hex16(key)) else { return };
    let mut state = state(loaded);
    if state.entries.remove(&key).is_some() {
        state.dirty = true;
    }
}

/// `verify`: whether the name the pipeline with `key` was described under
/// (`actual`) is the one the manifest has; a mismatch is counted and said.
pub(crate) fn verified(key: &str, expected: &str, actual: Option<&str>) -> bool {
    if actual == Some(expected) {
        return true;
    }
    let n = MISMATCHED.fetch_add(1, Ordering::Relaxed);
    if n < 16 {
        tracing::warn!(
            pipeline = key,
            expected,
            actual = actual.unwrap_or("none"),
            "pipeline warm manifest: an entry names another blob than the pipeline's (CLANCY_WARM_MANIFEST=verify), it is replaced"
        );
    }
    false
}

/// Writes the manifest if it changed (`blobs::save_created`): the number of
/// entries written, `None` without a manifest or a change. A failed write
/// is tried again at the next save.
pub(crate) fn flush() -> Option<io::Result<usize>> {
    flush_loaded(MANIFEST.get()?)
}

/// [`flush`] of `loaded`: the manifest if it changed, then its stamp if the
/// manifest was written or the stamp is due ([`State::stamp_due`]). The number
/// of entries; `None` when neither is to be written. A write that fails is
/// tried again at the next save.
fn flush_loaded(loaded: &Loaded) -> Option<io::Result<usize>> {
    let _one = FLUSHING.lock().unwrap_or_else(|e| e.into_inner());
    let (entries, count) = {
        let mut state = state(loaded);
        if !state.dirty && !state.stamp_due {
            return None;
        }
        let entries = state.dirty.then(|| state.entries.iter().map(|(k, v)| (*k, *v)).collect::<Vec<_>>());
        state.dirty = false;
        state.stamp_due = false;
        (entries, state.entries.len())
    };
    if let Some(entries) = entries {
        if let Err(e) = write_whole(&loaded.path, &encode(&loaded.identity, entries)) {
            let mut state = state(loaded);
            state.dirty = true;
            state.stamp_due = true;
            return Some(Err(e));
        }
        tracing::debug!(
            entries = count,
            skipped = SKIPPED.load(Ordering::Relaxed),
            mismatched = MISMATCHED.load(Ordering::Relaxed),
            "pipeline warm manifest: written"
        );
    }
    // After the manifest: a stamp left from before it (a kill between the two) names another
    // identity, and `clancy preload-status` counts every pipeline until this one is written.
    if let Err(e) = write_whole(&loaded.path.with_file_name(STAMP), stamp_text(&loaded.exe, &loaded.identity).as_bytes()) {
        state(loaded).stamp_due = true;
        tracing::debug!(error = %e, "pipeline warm manifest: its stamp for preload-status not written (tried again at the next save)");
        return Some(Err(e));
    }
    Some(Ok(count))
}

/// Beside the manifest, written at the end of a whole preload run
/// (`super::prepare::save_unmade`): the listed pipelines that run left with no
/// blob on disk ([`Unmade`]), under the stamp's lines, so that `clancy
/// preload-status` does not count those no run makes as still to make. Read
/// only with the stamp's executable and identity ([`read_unmade`]).
pub(super) const UNMADE: &str = "warm-unmade-v1.txt";

/// The whole preload runs of one executable, card and driver that try a
/// pipeline which fails for a reason that can pass, before
/// `clancy preload-status` takes it as one no run makes.
pub(super) const TRIES: u32 = 3;

/// What [`UNMADE`] holds, by title pipeline's key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Unmade {
    /// Those no run of this executable makes, and why.
    pub(super) lasting: BTreeMap<String, String>,
    /// Those that failed for a reason that can pass: in how many whole
    /// preload runs so far, and why the last time.
    pub(super) tried: BTreeMap<String, (u32, String)>,
}

impl Unmade {
    /// Whether a preload is not to be run for the pipeline with `key`: no run
    /// makes it, or [`TRIES`] did not.
    pub(super) fn given_up(&self, key: &str) -> bool {
        self.lasting.contains_key(key) || self.tried.get(key).is_some_and(|(n, _)| *n >= TRIES)
    }
}

/// [`UNMADE`]'s text: the stamp's lines ([`stamp_text`]), then
/// `unmade\t<key>\t<why>` and `tried\t<key>\t<times>\t<why>` a line each.
fn unmade_text(exe: &[u8; 32], identity: &[u8; IDENTITY], unmade: &Unmade) -> String {
    let plain = |why: &str| why.replace(['\t', '\r', '\n'], " ");
    let mut text = stamp_text(exe, identity);
    for (key, why) in &unmade.lasting {
        text.push_str(&format!("unmade\t{key}\t{}\n", plain(why)));
    }
    for (key, (times, why)) in &unmade.tried {
        text.push_str(&format!("tried\t{key}\t{times}\t{}\n", plain(why)));
    }
    text
}

/// Writes [`UNMADE`] beside this run's manifest, whole: what `next` makes of
/// what it holds (nothing if it is another executable's or identity's).
/// `None` without a manifest.
pub(super) fn update_unmade(next: impl FnOnce(Unmade) -> Unmade) -> Option<io::Result<Unmade>> {
    let loaded = MANIFEST.get()?;
    let path = loaded.path.with_file_name(UNMADE);
    let before =
        std::fs::read_to_string(&path).ok().and_then(|text| read_unmade(&text, &loaded.exe, &loaded.identity));
    let unmade = next(before.unwrap_or_default());
    let text = unmade_text(&loaded.exe, &loaded.identity, &unmade);
    Some(write_whole(&path, text.as_bytes()).map(|()| unmade))
}

/// What an [`UNMADE`] text holds if it was written by `exe` under `identity`.
/// A line that does not read is passed over: its pipeline counts as still to make.
pub(super) fn read_unmade(text: &str, exe: &[u8; 32], identity: &[u8; IDENTITY]) -> Option<Unmade> {
    if read_stamp(text)? != (*exe, *identity) {
        return None;
    }
    let mut unmade = Unmade::default();
    for line in text.lines() {
        let mut fields = line.splitn(4, '\t');
        match (fields.next(), fields.next(), fields.next(), fields.next()) {
            (Some("unmade"), Some(key), Some(why), None) => {
                unmade.lasting.insert(key.to_owned(), why.to_owned());
            }
            (Some("tried"), Some(key), Some(times), Some(why)) => {
                if let Ok(times) = times.parse() {
                    unmade.tried.insert(key.to_owned(), (times, why.to_owned()));
                }
            }
            _ => {}
        }
    }
    Some(unmade)
}

/// The file's entries, if it is a manifest of `identity`.
fn decode(bytes: &[u8], identity: &[u8; IDENTITY]) -> Option<Entries> {
    if bytes.len() < HEADER || &bytes[..MAGIC.len()] != MAGIC || bytes[MAGIC.len()..HEADER] != identity[..] {
        return None;
    }
    let mut entries = Entries::new();
    // `chunks_exact` leaves a torn last record out.
    for record in bytes[HEADER..].chunks_exact(RECORD) {
        let (key, name) = record.split_at(16);
        if let (Ok(key), Ok(name)) = (key.try_into(), name.try_into()) {
            entries.insert(key, name);
        }
    }
    Some(entries)
}

/// The file of `entries` (in sorted order, so that one content is one file).
fn encode(identity: &[u8; IDENTITY], mut entries: Vec<([u8; 16], [u8; 16])>) -> Vec<u8> {
    entries.sort_unstable();
    let mut bytes = Vec::with_capacity(HEADER + entries.len() * RECORD);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(identity);
    for (key, name) in entries {
        bytes.extend_from_slice(&key);
        bytes.extend_from_slice(&name);
    }
    bytes
}

/// Writes `bytes` to a temporary name beside `path`, renamed over it when
/// whole: the file under `path` is always a whole one.
fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let leaf = path.file_name().map_or_else(|| FILE.into(), |n| n.to_string_lossy());
    let tmp = path.with_file_name(format!("{leaf}.{}.tmp", std::process::id()));
    let written = File::create(&tmp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_data()
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// 32 lower-case hex digits as 16 bytes; `None` for anything else.
fn hex16(text: &str) -> Option<[u8; 16]> {
    let digits = text.as_bytes();
    if digits.len() != 32 {
        return None;
    }
    let nibble = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut bytes = [0u8; 16];
    for (byte, pair) in bytes.iter_mut().zip(digits.chunks_exact(2)) {
        *byte = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(bytes)
}

fn to_hex(bytes: &[u8; 16]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(32), |mut text, b| {
        let _ = write!(text, "{b:02x}");
        text
    })
}

/// Beside the manifest: the executable and the identity it was last written
/// under ([`stamp_text`]), so that `clancy preload-status` (`super::prepare`),
/// which makes no device and cannot work the identity out, can tell whether
/// the manifest is this executable's. Written after the manifest, whole.
pub(super) const STAMP: &str = "warm-manifest-v1.stamp";

/// The stamp's text: `exe\t<hex>` and `identity\t<hex>`, a line each.
fn stamp_text(exe: &[u8; 32], identity: &[u8; IDENTITY]) -> String {
    format!("exe\t{}\nidentity\t{}\n", blake3::Hash::from_bytes(*exe).to_hex(), blake3::Hash::from_bytes(*identity).to_hex())
}

/// A stamp's executable and identity; `None` for a text that is not one.
pub(super) fn read_stamp(text: &str) -> Option<([u8; 32], [u8; IDENTITY])> {
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix('\t'))
            .and_then(|hex| blake3::Hash::from_hex(hex.trim()).ok())
            .map(|hash| *hash.as_bytes())
    };
    Some((field("exe")?, field("identity")?))
}

/// The manifest file's identity and entries as 32 hex digits each (title
/// pipeline's key, blob's name), whatever identity it has; `None` for a
/// file that is no manifest. For `clancy preload-status`, which checks the
/// identity against the stamp ([`read_stamp`]).
pub(super) fn read_any(bytes: &[u8]) -> Option<([u8; IDENTITY], HashMap<String, String>)> {
    let identity: [u8; IDENTITY] = bytes.get(MAGIC.len()..HEADER)?.try_into().ok()?;
    let entries = decode(bytes, &identity)?;
    Some((identity, entries.iter().map(|(key, name)| (to_hex(key), to_hex(name))).collect()))
}

/// [`encode`] for a test elsewhere in `pipeline` (`super::prepare`'s), and the stamp's text.
#[cfg(test)]
pub(super) fn encode_for_test(identity: &[u8; IDENTITY], entries: &[(&str, &str)]) -> Vec<u8> {
    encode(identity, entries.iter().map(|(k, n)| (hex16(k).expect("hex key"), hex16(n).expect("hex name"))).collect())
}

#[cfg(test)]
pub(super) fn stamp_for_test(exe: &[u8; 32], identity: &[u8; IDENTITY]) -> String {
    stamp_text(exe, identity)
}

#[cfg(test)]
pub(super) fn unmade_for_test(exe: &[u8; 32], identity: &[u8; IDENTITY], unmade: &Unmade) -> String {
    unmade_text(exe, identity, unmade)
}

/// What a blob's name follows from, beyond the title pipeline's key.
#[derive(Clone)]
struct Parts {
    /// The blobs' folder (adapter, driver and PIX mode, or vkd3d-proton's host).
    dir: Vec<u8>,
    /// The executable's hash: the translator, the host's description of a
    /// pipeline and every other compiled part.
    exe: [u8; 32],
    /// The translation's settings ([`translation_settings`]); its sources
    /// are in [`Parts::exe`].
    translation: [u8; 32],
    diagnostics: bool,
    /// The shader replacements (`crate::shader_replace::identity`).
    replacements: [u8; 32],
    /// The NVIDIA driver's version and whether the GPU is a Blackwell
    /// (they choose a replacement's variant).
    driver: Option<u32>,
    blackwell: bool,
    /// What the static samplers' places in a name are this run
    /// (`super::samplers::identity`): the list's, as many of them as were
    /// placed, or unordered.
    samplers: Vec<u8>,
    /// The loaded D3D12 runtime's modules: path, size and time.
    modules: [Vec<u8>; 2],
    /// The `CLANCY_` and `VKD3D_` variables that may change a description.
    env: Vec<(Vec<u8>, Vec<u8>)>,
}

impl Parts {
    fn identity(&self) -> [u8; IDENTITY] {
        let mut hash = blake3::Hasher::new();
        let mut part = |bytes: &[u8]| {
            hash.update(&(bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        };
        part(VERSION);
        part(&self.dir);
        part(&self.exe);
        part(&self.translation);
        part(&[u8::from(self.diagnostics)]);
        part(&self.replacements);
        let mut driver = vec![u8::from(self.driver.is_some())];
        driver.extend_from_slice(&self.driver.unwrap_or(0).to_le_bytes());
        driver.push(u8::from(self.blackwell));
        part(&driver);
        part(&self.samplers);
        for module in &self.modules {
            part(module);
        }
        part(&(self.env.len() as u64).to_le_bytes());
        for (key, value) in &self.env {
            part(key);
            part(value);
        }
        *hash.finalize().as_bytes()
    }
}

/// This run's identity and the executable's hash, `None` (no manifest) if the
/// executable cannot be read.
fn identity_now(dir: &Path) -> Option<([u8; IDENTITY], [u8; 32])> {
    let exe = match exe_hash() {
        Ok(exe) => exe,
        Err(e) => {
            tracing::warn!(error = %e, "pipeline warm manifest: off, the executable cannot be read");
            return None;
        }
    };
    let host = crate::host::host();
    let parts = Parts {
        dir: dir.as_os_str().as_encoded_bytes().to_vec(),
        exe,
        translation: translation_settings(),
        diagnostics: cfg!(feature = "diagnostics"),
        replacements: crate::shader_replace::identity(),
        driver: host.and_then(|h| h.nvidia_driver_version()),
        blackwell: host.is_some_and(|h| h.is_nvidia_blackwell()),
        // After the host is made: its device primes the samplers.
        samplers: super::samplers::identity(),
        modules: [module("d3d12.dll"), module("D3D12Core.dll")],
        env: blob_env(std::env::vars_os()),
    };
    Some((parts.identity(), exe))
}

/// The settings a translation runs with, as the shader cache's identity
/// takes them in: `build` in `crate::shader_cache` hashes the translator's
/// sources (`clancy_shader::sources`), its own source,
/// the loop limit (`clancy_shader::emit::loop_limit`), the view heap's null
/// slot (`view_heap_limit`) and the end of the title's slots there
/// (`view_title_limit`), whether the host runs waves of 32
/// (`host_uses_wave32`), the host's float lowering mode
/// (`host_float_bits`), whether the host is NVIDIA's (`host_nvidia`), every switch a translation reads
/// (`clancy_shader::SWITCHES`) and the clean-up passes (`shader_opt`). This
/// hashes the same settings, by the same accessors, the switches by name
/// whatever their prefix, so none is left to [`blob_env`]; the sources, that
/// file are in the executable's hash
/// ([`Parts::exe`]). Not `build`'s hash itself: that file is left as it is.
/// An input added to `build` is to be added here.
fn translation_settings() -> [u8; 32] {
    translation_settings_for(clancy_shader::emit::host_float_bits())
}

/// [`translation_settings`], with the host's float bits given so a test can
/// prove they change the identity.
fn translation_settings_for(float_bits: u32) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(&clancy_shader::emit::loop_limit().to_le_bytes());
    // The view heap's limits follow from the host's regions, known once
    // they are probed (as the shader cache's identity probes them).
    crate::descriptor::host::probe_view_limit();
    hash.update(&clancy_shader::emit::view_heap_limit().to_le_bytes());
    hash.update(&clancy_shader::emit::view_title_limit().to_le_bytes());
    hash.update(&[u8::from(clancy_shader::emit::host_uses_wave32())]);
    // `CLANCY_HOST_FLOAT`: the shader cache hashes it, so a warm entry made
    // under another mode must not be reused.
    hash.update(&float_bits.to_le_bytes());
    hash.update(&[u8::from(clancy_shader::emit::host_nvidia())]);
    // Pixel programs keeping their waterfall loops (AMD RDNA 1 under Windows), only where on so
    // other hosts' identities stay as they were.
    if clancy_shader::emit::ps_keep_waterfall() {
        hash.update(b"ps_keep_waterfall");
    }
    // HDR NaN/clamp on pixel exports and float image stores (NVIDIA by default), only where on so
    // other hosts' identities stay as they were.
    if clancy_shader::emit::clamp_hdr_enabled() {
        hash.update(b"clamp_hdr");
    }
    // 16-bit operations an AMD card passed the check for (`crate::f16check`): the outcome, which
    // the switch's value below does not say; only where on, as above.
    if clancy_shader::emit::native_f16() == clancy_shader::emit::NativeF16::Checked {
        hash.update(b"native_f16_checked");
    }
    // Functions returning from one block (under Wine), as the shader cache hashes it.
    hash.update(&[u8::from(clancy_shader::emit::single_return())]);
    hash.update(&clancy_shader::emit::shader_opt().to_le_bytes());
    hash.update(&(clancy_shader::SWITCHES.len() as u64).to_le_bytes());
    for name in clancy_shader::SWITCHES {
        hash.update(&(name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        match std::env::var_os(name) {
            Some(value) => {
                let value = value.as_encoded_bytes();
                hash.update(&[1]);
                hash.update(&(value.len() as u64).to_le_bytes());
                hash.update(value);
            }
            None => {
                hash.update(&[0]);
            }
        }
    }
    // The later switches only when set, as the shader cache keys on them.
    for name in clancy_shader::LATER_SWITCHES {
        if let Some(value) = std::env::var_os(name) {
            let value = value.as_encoded_bytes();
            hash.update(&(name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
            hash.update(&(value.len() as u64).to_le_bytes());
            hash.update(value);
        }
    }
    if clancy_shader::emit::rt_omm() {
        hash.update(b"CLANCY_RT_OMM=1\0");
    }
    *hash.finalize().as_bytes()
}

pub(super) fn exe_hash() -> io::Result<[u8; 32]> {
    let file = File::open(std::env::current_exe()?)?;
    let mut hash = blake3::Hasher::new();
    hash.update_reader(file)?;
    Ok(*hash.finalize().as_bytes())
}

/// The loaded module `name`: its path, size and modification time, or that
/// it is not loaded.
fn module(name: &str) -> Vec<u8> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
    const ROOM: usize = 32_768;
    let mut out = name.as_bytes().to_vec();
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a terminated name; no reference is taken.
    let handle = unsafe { GetModuleHandleW(wide.as_ptr()) };
    if handle.is_null() {
        out.extend_from_slice(b": not loaded");
        return out;
    }
    let mut path = vec![0u16; ROOM];
    // SAFETY: a module's handle and a buffer of the length given.
    let length = unsafe { GetModuleFileNameW(handle, path.as_mut_ptr(), ROOM as u32) } as usize;
    // The whole buffer: a path cut short.
    let Some(path) = path.get(..length).filter(|p| !p.is_empty() && p.len() < ROOM) else {
        out.extend_from_slice(b": no path");
        return out;
    };
    let path = PathBuf::from(OsString::from_wide(path));
    out.extend_from_slice(b": ");
    out.extend_from_slice(path.as_os_str().as_encoded_bytes());
    match std::fs::metadata(&path) {
        Ok(meta) => {
            out.extend_from_slice(&meta.len().to_le_bytes());
            let time = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
            out.extend_from_slice(&time.map_or(0, |t| t.as_nanos()).to_le_bytes());
        }
        Err(e) => out.extend_from_slice(format!(" unreadable {:?}", e.kind()).as_bytes()),
    }
    out
}

/// Whether the variable `key` may change what a pipeline is described as.
pub(super) fn affects_blobs(key: &OsStr) -> bool {
    let key = key.to_string_lossy().to_ascii_uppercase();
    (key.starts_with("CLANCY_") || key.starts_with("VKD3D_"))
        && !RUNTIME_ONLY.contains(&key.as_str())
        && !PLACES.contains(&key.as_str())
        && !RUNTIME_ONLY_PREFIXES.iter().any(|prefix| key.starts_with(prefix))
}

/// Those of `vars` that [`affects_blobs`], sorted by name and value.
fn blob_env(vars: impl Iterator<Item = (OsString, OsString)>) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut env: Vec<_> = vars
        .filter(|(key, _)| affects_blobs(key))
        .map(|(key, value)| (key.as_encoded_bytes().to_vec(), value.as_encoded_bytes().to_vec()))
        .collect();
    env.sort();
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own under the workspace's `target`, removed when dropped.
    struct StampDir(PathBuf);

    impl StampDir {
        fn new() -> Self {
            static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let seq = MADE.fetch_add(1, Ordering::Relaxed);
            let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target")
                .join(format!("manifest-stamp-test-{}-{nonce}-{seq}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for StampDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const EXE: [u8; 32] = [0xE1; 32];
    const ID: [u8; IDENTITY] = [0x1D; IDENTITY];

    fn stamp_in(dir: &Path) -> Option<([u8; 32], [u8; IDENTITY])> {
        read_stamp(&std::fs::read_to_string(dir.join(STAMP)).ok()?)
    }

    /// The manifest this identity wrote, then killed before its stamp: the stamp
    /// still names the run before. The next run changes nothing in the manifest
    /// and still writes the stamp, once.
    #[test]
    fn a_stale_stamp_is_written_again_with_the_manifest_unchanged() {
        let dir = StampDir::new();
        let key = "0123456789abcdef0123456789abcdef";
        let name = "fedcba9876543210fedcba9876543210";
        std::fs::write(dir.0.join(FILE), encode_for_test(&ID, &[(key, name)])).unwrap();
        std::fs::write(dir.0.join(STAMP), stamp_text(&[0xE0; 32], &[0x2D; IDENTITY])).unwrap();
        let (loaded, found) = Loaded::open(Mode::On, dir.0.join(FILE), ID, EXE);
        assert_eq!(found, "this build's");
        let (dirty, due) = { let s = state(&loaded); (s.dirty, s.stamp_due) };
        assert!(!dirty && due);
        let manifest = std::fs::read(dir.0.join(FILE)).unwrap();
        assert_eq!(flush_loaded(&loaded).unwrap().unwrap(), 1);
        assert_eq!(stamp_in(&dir.0), Some((EXE, ID)));
        // The manifest itself was not written again.
        assert_eq!(std::fs::read(dir.0.join(FILE)).unwrap(), manifest);
        // Once: nothing left to write.
        assert!(flush_loaded(&loaded).is_none());
        // And a run after it finds the stamp in order.
        assert!(!state(&Loaded::open(Mode::On, dir.0.join(FILE), ID, EXE).0).stamp_due);
    }

    /// A stamp deleted, or never written (a cache from before it): written at the next save.
    #[test]
    fn a_missing_stamp_is_written_at_the_next_save() {
        let dir = StampDir::new();
        std::fs::write(dir.0.join(FILE), encode_for_test(&ID, &[])).unwrap();
        let (loaded, _) = Loaded::open(Mode::On, dir.0.join(FILE), ID, EXE);
        assert!(state(&loaded).stamp_due);
        assert!(flush_loaded(&loaded).unwrap().is_ok());
        assert_eq!(stamp_in(&dir.0), Some((EXE, ID)));
    }

    /// A stamp whose write fails (here a folder stands in its place) is tried again at the
    /// next save, the manifest unchanged meanwhile.
    #[test]
    fn a_stamp_that_was_not_written_is_tried_again() {
        let dir = StampDir::new();
        std::fs::write(dir.0.join(FILE), encode_for_test(&ID, &[])).unwrap();
        std::fs::create_dir(dir.0.join(STAMP)).unwrap();
        let (loaded, _) = Loaded::open(Mode::On, dir.0.join(FILE), ID, EXE);
        assert!(flush_loaded(&loaded).unwrap().is_err());
        assert!(state(&loaded).stamp_due);
        std::fs::remove_dir(dir.0.join(STAMP)).unwrap();
        assert!(flush_loaded(&loaded).unwrap().is_ok());
        assert_eq!(stamp_in(&dir.0), Some((EXE, ID)));
        // No temporary file is left behind.
        let names: Vec<String> =
            std::fs::read_dir(&dir.0).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");
    }

    /// A changed manifest is written, then its stamp.
    #[test]
    fn a_changed_manifest_is_written_with_its_stamp() {
        let dir = StampDir::new();
        let (loaded, found) = Loaded::open(Mode::On, dir.0.join(FILE), ID, EXE);
        assert_eq!(found, "none");
        note_into(&mut state(&loaded).entries, "0123456789abcdef0123456789abcdef", "fedcba9876543210fedcba9876543210");
        state(&loaded).dirty = true;
        assert_eq!(flush_loaded(&loaded).unwrap().unwrap(), 1);
        let (identity, entries) = read_any(&std::fs::read(dir.0.join(FILE)).unwrap()).unwrap();
        assert_eq!((identity, entries.len()), (ID, 1));
        assert_eq!(stamp_in(&dir.0), Some((EXE, ID)));
    }

    #[test]
    fn the_unmade_list_is_read_only_under_its_stamp() {
        let unmade = Unmade {
            lasting: BTreeMap::from([
                ("bbbb".to_owned(), "left out: the lamp lens\tprepass on AMD".to_owned()),
                ("aaaa".to_owned(), "does not translate: compute 1234".to_owned()),
            ]),
            tried: BTreeMap::from([("cccc".to_owned(), (2, "no memory".to_owned()))]),
        };
        let text = unmade_text(&EXE, &ID, &unmade);
        assert!(text.ends_with(
            "unmade\taaaa\tdoes not translate: compute 1234\nunmade\tbbbb\tleft out: the lamp lens prepass on AMD\n\
             tried\tcccc\t2\tno memory\n"
        ));
        let read = read_unmade(&text, &EXE, &ID).unwrap();
        assert_eq!(read.tried, unmade.tried);
        assert_eq!(read.lasting.keys().collect::<Vec<_>>(), ["aaaa", "bbbb"]);
        assert!(read.given_up("aaaa") && !read.given_up("cccc") && !read.given_up("dddd"));
        // A line cut short, or not one: its pipeline is still to make.
        let cut = format!("{}tried\tdddd\t9\ntried\teeee\tmany\tx\nunmade\tffff\n", stamp_text(&EXE, &ID));
        assert_eq!(read_unmade(&cut, &EXE, &ID), Some(Unmade::default()));
        assert!(read_unmade(&text, &[0xE2; 32], &ID).is_none());
        assert!(read_unmade(&text, &EXE, &[0x2D; IDENTITY]).is_none());
        assert!(read_unmade("unmade\taaaa\tx\n", &EXE, &ID).is_none());
    }

    fn parts() -> Parts {
        Parts {
            dir: b"C:/cache/pipelines/blobs-windows-v1-x".to_vec(),
            exe: [1; 32],
            translation: [2; 32],
            diagnostics: false,
            replacements: [3; 32],
            driver: Some(61664),
            blackwell: false,
            samplers: b"title places".to_vec(),
            modules: [b"d3d12.dll: C:/w/d3d12.dll".to_vec(), b"D3D12Core.dll: not loaded".to_vec()],
            env: vec![(b"CLANCY_X".to_vec(), b"1".to_vec())],
        }
    }

    #[test]
    fn a_host_float_mode_changes_the_translation_identity() {
        // `shader_cache::build` hashes the same bits; a warm entry made under
        // one mode must not be reused under another.
        assert_ne!(translation_settings_for(0), translation_settings_for(1));
        assert_ne!(translation_settings_for(1), translation_settings_for(0b111));
        assert_eq!(translation_settings_for(0b101), translation_settings_for(0b101));
    }

    #[test]
    fn every_part_changes_the_identity() {
        type Flip = fn(&mut Parts);
        let flips: [(&str, Flip); 15] = [
            ("dir", |p| p.dir.push(b'2')),
            ("exe", |p| p.exe[31] ^= 1),
            ("translation settings", |p| p.translation[0] ^= 1),
            ("diagnostics", |p| p.diagnostics = true),
            ("replacements", |p| p.replacements[5] ^= 1),
            ("driver version", |p| p.driver = Some(61665)),
            ("driver unknown", |p| p.driver = None),
            ("blackwell", |p| p.blackwell = true),
            // The static samplers' places: part of the list, or no order kept.
            ("samplers in part", |p| {
                p.samplers.extend(25u32.to_le_bytes())
            }),
            ("samplers unordered", |p| p.samplers = b"unordered".to_vec()),
            ("d3d12", |p| p.modules[0].push(b'!')),
            ("d3d12core", |p| p.modules[1] = b"D3D12Core.dll: C:/w/D3D12Core.dll".to_vec()),
            ("env value", |p| p.env[0].1 = b"2".to_vec()),
            ("env added", |p| p.env.push((b"VKD3D_CONFIG".to_vec(), b"fault".to_vec()))),
            // Length prefixes: moving a byte between parts is a change.
            ("env split", |p| p.env[0] = (b"CLANCY_X1".to_vec(), Vec::new())),
        ];
        let base = parts().identity();
        assert_eq!(base, parts().identity(), "deterministic");
        let mut seen = std::collections::HashSet::from([base]);
        for (name, flip) in flips {
            let mut p = parts();
            flip(&mut p);
            assert!(seen.insert(p.identity()), "{name} did not change the identity");
        }
    }

    #[test]
    fn the_environment_leaves_out_runtime_knobs() {
        let vars = [
            "CLANCY_PRELOAD", "CLANCY_PRELOAD_FLUSH_S", "CLANCY_KEEP_GRAPHICS_PIPELINES", "CLANCY_KEEP_DRAWN_PIPELINES",
            "CLANCY_KEEP_WORLD_LOAD", "CLANCY_QUAD_PREWARM", "CLANCY_QUAD_VARIANT_WAIT", "CLANCY_PIPELINE_BLOBS_MEMORY_MB",
            "CLANCY_PIPELINE_WAIT_MS", "CLANCY_PIPELINE_HOLD_PRIORITY", "CLANCY_WORKER_STACK_MB", "CLANCY_LOG",
            "CLANCY_LOG_FILE", "CLANCY_CARD_TIMES", "CLANCY_INPUT_SCRIPT", "CLANCY_WARM_MANIFEST",
            "CLANCY_SUBRENDER_WORKERS", "CLANCY_LOW_RAM", "clancy_log", "PATH", "CLANCYX",
            "CLANCY_SHADER_REPLACE", "VKD3D_CONFIG", "CLANCY_PRELOADX", "Clancy_Pipeline_Blobs",
        ];
        let env = blob_env(vars.iter().rev().map(|k| (OsString::from(k), OsString::from("v"))));
        let names: Vec<&[u8]> = env.iter().map(|(k, _)| k.as_slice()).collect();
        assert_eq!(names, [&b"CLANCY_PRELOADX"[..], b"CLANCY_SHADER_REPLACE", b"Clancy_Pipeline_Blobs", b"VKD3D_CONFIG"]);
    }

    #[test]
    fn changing_runtime_knobs_reuses_the_warm_manifest() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        for (key, value) in [
            ("CLANCY_TRACY_FINE", "1"),
            ("CLANCY_TRACY_WAIT", "10"),
            ("CLANCY_SUBRENDER_WORKERS", "6"),
            ("CLANCY_SHADER_THREADS", "4"),
            ("CLANCY_PIPELINE_WORKERS", "1"),
            ("CLANCY_PIPELINE_BACKGROUND_THREADS", "4"),
            ("CLANCY_PIPELINE_HOLD", "drawn"),
            ("CLANCY_PIPELINE_SCAN", "0"),
        ] {
            let mut recording = base.clone();
            recording.env.extend(blob_env([(OsString::from(key), OsString::from(value))].into_iter()));
            let entries = decode(&bytes, &recording.identity())
                .unwrap_or_else(|| panic!("{key} invalidated the manifest"));
            assert_eq!(entries.get(&name(1)), Some(&name(2)));
        }
    }

    /// The host's fast-path and diagnostic switches, the residency, title
    /// memory and movie switches, and the settings menu's start options other
    /// than HDR and the frame generation unlocker: none reaches a pipeline's
    /// description, so either value of each, in any case of its name, keeps the
    /// warm manifest. A longer name sharing one's start still changes the
    /// identity, as do HDR and a description input.
    #[test]
    fn host_switches_and_menu_start_options_keep_the_warm_manifest() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        let kept = [
            "CLANCY_DESCRIPTOR_STRIPES", "CLANCY_COPY_MEMO", "CLANCY_OPT_SKIP_UNTOUCHED_LISTS",
            "CLANCY_OPT_COPY_BATCH", "CLANCY_OPT_VIEW_MIRROR", "CLANCY_OPT_LIST_REUSE",
            "CLANCY_OPT_RELEASE_HELD", "CLANCY_OPT_FENCE_WAIT", "CLANCY_FAST_HEAP_TABLES", "CLANCY_RETIRE_HOLD_HEAPS",
            "CLANCY_SESSION_WATCH", "CLANCY_CONSTANT_HEAP_WATCH", "CLANCY_CONSTANT_HEAP_TAIL", "CLANCY_POOL48", "CLANCY_POOL48_SCRATCH", "CLANCY_RESIDENCY_PRIORITY", "CLANCY_RESIDENCY_ALIAS_POOL",
            "CLANCY_TITLE_MEMORY", "CLANCY_SKIP_INTRO", "CLANCY_SKIP_BINK", "CLANCY_PERF_OVERLAY",
            "CLANCY_PANEL_SCALE", "CLANCY_PANEL_CORNER", "CLANCY_PANEL_OPACITY", "CLANCY_PANEL_COLOR",
            "CLANCY_PANEL_SMALL_DETAIL", "CLANCY_NO_ADVISOR", "CLANCY_PERF_WARNINGS", "CLANCY_STRETCH", "CLANCY_DISPLAY_MODE",
            "CLANCY_BORDERLESS", "CLANCY_DS_TRIGGERS", "CLANCY_DS_TRIGGER_STRENGTH", "CLANCY_DS_LIGHTBAR",
            "CLANCY_DS_HAPTICS", "CLANCY_HAPTICS_GAIN_DB",
        ];
        for key in kept {
            let lower = key.to_ascii_lowercase();
            for (key, value) in [(key, "0"), (key, "1"), (lower.as_str(), "borderless")] {
                let mut recording = base.clone();
                recording.env.extend(blob_env([(OsString::from(key), OsString::from(value))].into_iter()));
                let entries = decode(&bytes, &recording.identity())
                    .unwrap_or_else(|| panic!("{key}={value} invalidated the manifest"));
                assert_eq!(entries.get(&name(1)), Some(&name(2)));
            }
        }
        for changes in [
            "CLANCY_OPT_COPY_BATCH_2", "CLANCY_SESSION_WATCH_2", "CLANCY_SKIP_INTRO_2",
            "CLANCY_PANEL_COLORS", "CLANCY_HDR", "CLANCY_MFG_UNLOCKER", "CLANCY_SHADER_REPLACE",
        ] {
            let mut changed = base.clone();
            changed.env.extend(blob_env([(OsString::from(changes), OsString::from("1"))].into_iter()));
            assert!(decode(&bytes, &changed.identity()).is_none(), "{changes} kept the manifest");
        }
    }

    /// The launchers' input mapping and button prompts (and the mouse and
    /// driving knobs they also set) are read only by `clancy_hle`'s input
    /// module and the host's window, so switching launcher - keyboard/mouse
    /// to a pad, keys to xbox prompts - keeps the warm manifest, where it
    /// used to throw it away and describe every drawn pipeline again.
    #[test]
    fn input_mapping_and_prompts_keep_the_warm_manifest() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        for (key, value) in [
            ("CLANCY_CONTROLS", "mnk"),
            ("CLANCY_CONTROLS", "pad"),
            ("CLANCY_PROMPTS", "keys"),
            ("CLANCY_PROMPTS", "xbox"),
            ("CLANCY_PROMPTS", "playstation"),
            ("CLANCY_MOUSE_CAMERA", "direct"),
            ("CLANCY_KEYBOARD_DRIVING", "1"),
            ("CLANCY_WHEEL_MENU_KEYS", "0"),
            ("CLANCY_VEHICLE_AUTO_CENTER", "0"),
        ] {
            let mut recording = base.clone();
            recording.env.extend(blob_env([(OsString::from(key), OsString::from(value))].into_iter()));
            let entries = decode(&bytes, &recording.identity())
                .unwrap_or_else(|| panic!("{key}={value} invalidated the manifest"));
            assert_eq!(entries.get(&name(1)), Some(&name(2)));
        }
        // A description input still changes the identity.
        let mut changed = base.clone();
        changed.env.extend(blob_env(
            [("CLANCY_SHADER_REPLACE", "1")].into_iter().map(|(k, v)| (OsString::from(k), OsString::from(v))),
        ));
        assert!(decode(&bytes, &changed.identity()).is_none());
    }

    /// The water disturbers' order switch hooks title CPU code only, so its
    /// off, on and probe runs share one warm manifest and can be compared. A
    /// description input still changes the identity.
    #[test]
    fn water_order_switch_keeps_the_warm_manifest() {
        let with = |extra: Option<(&str, &str)>| {
            let mut p = parts();
            let vars = [("CLANCY_SHADER_REPLACE", "1")].into_iter().chain(extra);
            p.env = blob_env(vars.map(|(k, v)| (OsString::from(k), OsString::from(v))));
            p.identity()
        };
        let base = with(None);
        for value in ["1", "0", "probe"] {
            assert_eq!(with(Some(("CLANCY_WATER_DISTURBER_ORDER", value))), base, "CLANCY_WATER_DISTURBER_ORDER={value}");
        }
        assert_ne!(with(Some(("CLANCY_ROOT_FLAGS", "0"))), base);
    }

    /// The launcher's preparation and the game's start after it share one warm manifest. Both
    /// environments as `apps/clancy-launcher` `play.rs` makes them: `environment_for`'s for a
    /// player who set most of its rows, and `preload_environment`'s own on top. The weather fix,
    /// off in the preparation and not said in the start, gave them two identities, and the game
    /// described again every pipeline the preparation had gone through.
    #[test]
    fn a_preparation_and_the_game_after_it_have_one_identity() {
        let game = [
            ("CLANCY_GAME_DIR", "D:\\game"),
            ("CLANCY_DATA_DIR", "D:\\clancy\\data"),
            ("CLANCY_CACHE_DIR", "D:\\clancy\\cache"),
            ("CLANCY_SHADER_REPLACE", "D:\\clancy\\bin\\shader-replace"),
            ("CLANCY_SKIP_INTRO", "1"),
            ("CLANCY_DISPLAY_SIZE", "host"),
            ("CLANCY_RESOLUTION", "2560x1440"),
            ("CLANCY_MONITOR", "\\\\.\\DISPLAY2"),
            ("CLANCY_FSR_PATH", "D:\\clancy\\bin\\fsr"),
            ("CLANCY_FRAME_RATE", "75"),
            ("CLANCY_RT_OMM", "0"),
            ("CLANCY_PIPELINES_ALL", "1"),
            ("CLANCY_SHADER_THREADS", "6"),
            ("CLANCY_OWNED", "9NBLGGH00001"),
        ];
        let preparation = [("CLANCY_PRELOAD", "1"), ("CLANCY_WEATHER_FIX", "0"), ("CLANCY_PRELOAD_WINDOW", "minimized")];
        let identity = |vars: &[(&str, &str)]| {
            let mut p = parts();
            p.env = blob_env(vars.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))));
            p.identity()
        };
        let start = identity(&game);
        assert_eq!(identity(&[&game[..], &preparation].concat()), start);
        // The fix told off in the start too (its saves not copied yet), or its row on.
        for weather in ["0", "1"] {
            assert_eq!(identity(&[&game[..], &[("CLANCY_WEATHER_FIX", weather)]].concat()), start);
        }
        // What does change a description still parts them.
        assert_ne!(identity(&[&game[..], &preparation, &[("CLANCY_RT_WALK_REPLACE", "1")]].concat()), start);
        let micromaps: Vec<_> = game.iter().copied().filter(|(k, _)| *k != "CLANCY_RT_OMM").collect();
        assert_ne!(identity(&micromaps), start);
    }

    /// A test harness gives each run its own script file; the path is no input
    /// of a blob's name, so a run with another path still reads the manifest.
    /// Only that name is left out: a longer one still changes the identity.
    #[test]
    fn changing_the_input_script_reuses_the_warm_manifest() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        for key in ["CLANCY_INPUT_SCRIPT", "Clancy_Input_Script"] {
            for path in ["C:/runs/a/input.route", "C:/runs/b/input.route", ""] {
                let mut scripted = base.clone();
                scripted.env.extend(blob_env([(OsString::from(key), OsString::from(path))].into_iter()));
                let entries = decode(&bytes, &scripted.identity())
                    .unwrap_or_else(|| panic!("{key}={path:?} invalidated the manifest"));
                assert_eq!(entries.get(&name(1)), Some(&name(2)));
            }
        }
        let mut longer = base.clone();
        longer
            .env
            .extend(blob_env([(OsString::from("CLANCY_INPUT_SCRIPT_2"), OsString::from("x"))].into_iter()));
        assert!(decode(&bytes, &longer.identity()).is_none(), "a longer name changes the identity");
    }

    /// No runtime knob, by name or prefix, leaves out of the identity a
    /// variable a blob's name follows from: the translator's switches, the
    /// shader replacements, or the blobs' own switch.
    #[test]
    fn runtime_knobs_never_name_a_description_input() {
        let inputs = clancy_shader::SWITCHES
            .iter()
            .chain(clancy_shader::LATER_SWITCHES)
            .copied()
            .chain(["CLANCY_SHADER_REPLACE", "CLANCY_PIPELINE_BLOBS", "CLANCY_RT_WALK_REPLACE", "CLANCY_RT_HIT_GUARD"]);
        for input in inputs {
            assert!(affects_blobs(OsStr::new(input)), "{input} is left out of the identity");
            assert!(!RUNTIME_ONLY.contains(&input), "{input} is listed as runtime-only");
        }
        for knob in RUNTIME_ONLY {
            assert!(!affects_blobs(OsStr::new(knob)), "{knob}");
        }
        for place in PLACES {
            assert!(!affects_blobs(OsStr::new(place)), "{place}");
        }
        // Whole names only: a longer name that starts with one still counts.
        assert!(affects_blobs(OsStr::new("CLANCY_INPUT_SCRIPT_2")));
        assert!(affects_blobs(OsStr::new("CLANCY_CAPTURE_WORLD")));
    }

    /// A run with its data, captures and input script somewhere else (as a
    /// test harness or a second install does) keeps the manifest.
    #[test]
    fn moving_clancys_own_folders_reuses_the_warm_manifest() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        let mut moved = base.clone();
        moved.env.extend(blob_env(
            [
                ("CLANCY_DATA_DIR", "D:\\runs\\a\\data"),
                ("CLANCY_CAPTURE", "\"D:\\runs\\a\\cap\""),
                ("CLANCY_INPUT_SCRIPT", "0:A;3:A"),
                ("CLANCY_DLSS_PATH", "D:\\dlss"),
                ("CLANCY_METRICS", "D:\\runs\\a\\metrics-20261221-1200.csv"),
                ("CLANCY_CARD_PHASES_CSV", "D:\\runs\\a\\phases.csv"),
            ]
            .into_iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v))),
        ));
        let entries = decode(&bytes, &moved.identity()).expect("a folder invalidated the manifest");
        assert_eq!(entries.get(&name(1)), Some(&name(2)));
        // A shader replacement folder still does.
        let mut replaced = base.clone();
        replaced.env.extend(blob_env([(OsString::from("CLANCY_SHADER_REPLACE"), OsString::from("D:\\r"))].into_iter()));
        assert!(decode(&bytes, &replaced.identity()).is_none());
    }

    fn name(n: u8) -> [u8; 16] {
        [n; 16]
    }

    #[test]
    fn the_file_round_trips_and_reads_safely() {
        let identity = [7u8; IDENTITY];
        let entries = vec![(name(1), name(2)), (name(3), name(4)), (name(5), name(6))];
        let bytes = encode(&identity, entries.clone());
        assert_eq!(bytes.len(), HEADER + 3 * RECORD);
        let expected: Entries = entries.iter().copied().collect();
        assert_eq!(decode(&bytes, &identity), Some(expected.clone()));
        // Sorted: one content is one file.
        assert_eq!(bytes, encode(&identity, entries.iter().rev().copied().collect()));

        // A torn last record is left out.
        let mut torn = bytes.clone();
        torn.extend_from_slice(&[9; RECORD - 1]);
        assert_eq!(decode(&torn, &identity), Some(expected.clone()));

        // Another build's, another format's, or no manifest at all.
        assert_eq!(decode(&bytes, &[8u8; IDENTITY]), None);
        let mut magic = bytes.clone();
        magic[0] ^= 1;
        assert_eq!(decode(&magic, &identity), None);
        assert_eq!(decode(&bytes[..HEADER - 1], &identity), None);
        assert_eq!(decode(&bytes[..HEADER], &identity), Some(Entries::new()));

        // Of two records of one key, the later wins.
        let mut twice = bytes.clone();
        twice.extend_from_slice(&name(3));
        twice.extend_from_slice(&name(9));
        assert_eq!(decode(&twice, &identity).unwrap().get(&name(3)), Some(&name(9)));

        // Written whole and read back.
        let nonce = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_nanos();
        let dir = std::env::temp_dir().join(format!("clancy-manifest-test-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        write_whole(&path, &bytes).unwrap();
        write_whole(&path, &twice).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), twice);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temporary file left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_32_hex_digit_keys_and_names_are_kept() {
        let key = "0123456789abcdef0123456789abcdef";
        let name = "fedcba9876543210fedcba9876543210";
        assert_eq!(hex16(key).map(|b| to_hex(&b)).as_deref(), Some(key));
        let mut entries = Entries::new();
        assert!(note_into(&mut entries, key, name));
        assert!(!note_into(&mut entries, key, name), "the same entry is no change");
        for bad in [
            "",
            "abc",
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdef0",
            "0123456789ABCDEF0123456789abcdef",
            "0123456789abcdef0123456789abcdeg",
            "0123456789abcdef0123456789abcdé",
        ] {
            assert_eq!(hex16(bad), None, "{bad:?}");
            assert!(!note_into(&mut entries, bad, name));
            assert!(!note_into(&mut entries, key, bad));
        }
        assert_eq!(entries.len(), 1);
        assert_eq!(entries.get(&hex16(key).unwrap()).map(to_hex).as_deref(), Some(name));
    }

    /// A name with this run's own static sampler places (`super::samplers`)
    /// is never kept: the next run would find this run's blob on disk under
    /// it and pass over a pipeline whose name by then is another.
    #[test]
    fn a_name_of_this_runs_own_is_never_kept_and_drops_the_entry() {
        let key = "0123456789abcdef0123456789abcdef";
        let name = "fedcba9876543210fedcba9876543210";
        let later = "00112233445566778899aabbccddeeff";
        let mut entries = Entries::new();
        assert!(!described_into(&mut entries, key, Some(name), true), "nothing to drop");
        assert!(entries.is_empty());
        assert!(described_into(&mut entries, key, Some(name), false));
        assert!(!described_into(&mut entries, key, None, false), "no name leaves the entry");
        assert_eq!(entries.get(&hex16(key).unwrap()).map(to_hex).as_deref(), Some(name));
        // Described again under this run's own name: the older entry goes.
        assert!(described_into(&mut entries, key, Some(later), true));
        assert!(entries.is_empty());
        assert!(!described_into(&mut entries, key, None, true));
        assert!(!described_into(&mut entries, "not a key", Some(name), true));
    }

    #[test]
    fn the_decision_passes_over_only_a_listed_blob_only_pipeline_on_disk() {
        for mode in [Mode::Off, Mode::On, Mode::Verify] {
            for warming in [false, true] {
                for listed in [false, true] {
                    for on_disk in [false, true] {
                        let expected = match (mode, warming && listed && on_disk) {
                            (Mode::On, true) => Warm::Skip,
                            (Mode::Verify, true) => Warm::Verify,
                            _ => Warm::Normal,
                        };
                        assert_eq!(
                            warm_decision(mode, warming, listed, on_disk),
                            expected,
                            "{mode:?} warming={warming} listed={listed} on_disk={on_disk}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_switch_reads_off_verify_and_on() {
        let mode = |value: Option<&str>| parse_mode(value.map(OsStr::new));
        for off in ["0", "off", "OFF", " false ", "no", "No", "0\r"] {
            assert_eq!(mode(Some(off)), Mode::Off, "{off:?}");
        }
        assert_eq!(mode(Some("verify")), Mode::Verify);
        assert_eq!(mode(Some(" Verify")), Mode::Verify);
        for on in [None, Some("1"), Some(""), Some(" "), Some("on"), Some("TRUE"), Some("yes")] {
            assert_eq!(mode(on), Mode::On, "{on:?}");
        }
        // Not one of the words: warned of, and on.
        for bogus in ["2", "disabled", "verify-all", "\"0\""] {
            assert_eq!(mode(Some(bogus)), Mode::On, "{bogus:?}");
        }
    }
}
