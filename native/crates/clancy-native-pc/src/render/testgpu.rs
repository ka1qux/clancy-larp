//! The card for the renderer's tests: a device, a direct queue, and buffers read and written through it.
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_1;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory4};
use windows::core::Interface;

pub(crate) struct Gpu {
    pub(crate) device: ID3D12Device,
    pub(crate) queue: ID3D12CommandQueue,
}

pub(crate) fn committed(device: &ID3D12Device, heap: D3D12_HEAP_TYPE, bytes: u64, flags: D3D12_RESOURCE_FLAGS) -> ID3D12Resource {
    let mut r: Option<ID3D12Resource> = None;
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let state = match heap {
        D3D12_HEAP_TYPE_READBACK => D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_HEAP_TYPE_UPLOAD => D3D12_RESOURCE_STATE_GENERIC_READ,
        _ => D3D12_RESOURCE_STATE_COMMON,
    };
    // SAFETY: a plain creation.
    unsafe { device.CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut r) }
        .expect("a buffer");
    r.expect("a buffer")
}

impl Gpu {
    /// `None` without a card (the test passes by).
    pub(crate) fn get() -> Option<Gpu> {
        // SAFETY: plain creations.
        unsafe {
            if std::env::var("CLANCY_NATIVE_D3D_DEBUG").is_ok_and(|v| v == "1") {
                let mut debug: Option<ID3D12Debug1> = None;
                if D3D12GetDebugInterface(&mut debug).is_ok()
                    && let Some(d) = debug
                {
                    d.EnableDebugLayer();
                }
            }
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_1, &mut device).ok()?;
            let device = device?;
            super::cvv::tried(&device);
            let queue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).ok()?;
            Some(Gpu { device, queue })
        }
    }

    /// Windows' own, which works everywhere.
    pub(crate) fn software() -> Gpu {
        // SAFETY: plain creations.
        unsafe {
            let adapter: IDXGIAdapter1 = CreateDXGIFactory1::<IDXGIFactory4>().unwrap().EnumWarpAdapter().unwrap();
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_1, &mut device).unwrap();
            let device = device.unwrap();
            let queue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).unwrap();
            Gpu { device, queue }
        }
    }

    /// Records with `f`, runs it and waits for it.
    pub(crate) fn run(&self, f: impl FnOnce(&ID3D12GraphicsCommandList7)) {
        // SAFETY: a list of our own, run to its end before its allocator goes.
        unsafe {
            let a: ID3D12CommandAllocator = self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("allocator");
            let l: ID3D12GraphicsCommandList = self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None).expect("list");
            let l: ID3D12GraphicsCommandList7 = l.cast().expect("list 7");
            f(&l);
            l.Close().expect("the list closes");
            self.execute(&l);
        }
    }

    /// Runs a closed list and waits for it.
    pub(crate) fn execute(&self, l: &ID3D12GraphicsCommandList7) {
        // SAFETY: the caller's list; nothing goes before it has run.
        super::mapper::tests::before(&self.device, &self.queue);
        unsafe {
            self.queue.ExecuteCommandLists(&[Some(l.cast().expect("a list"))]);
            let fence: ID3D12Fence = self.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("fence");
            self.queue.Signal(&fence, 1).expect("signal");
            fence.SetEventOnCompletion(1, Default::default()).expect("wait");
            self.device.GetDeviceRemovedReason().expect("the device is there");
        }
    }

    /// What the debug layer has said since the last call (warnings and errors), and why the device went if it did. Empty without the layer.
    pub(crate) fn complaints(&self) -> Vec<String> {
        let mut all = Vec::new();
        // SAFETY: plain queries of the info queue; a message is read into memory of the size it asks for, aligned for it.
        unsafe {
            if let Ok(q) = self.device.cast::<ID3D12InfoQueue>() {
                for i in 0..q.GetNumStoredMessages() {
                    let mut len = 0usize;
                    let _ = q.GetMessage(i, None, &mut len);
                    let mut memory = vec![0u64; len.div_ceil(8)];
                    let m = memory.as_mut_ptr().cast::<D3D12_MESSAGE>();
                    if q.GetMessage(i, Some(m), &mut len).is_ok() && (*m).Severity.0 <= D3D12_MESSAGE_SEVERITY_WARNING.0 {
                        let said = std::slice::from_raw_parts((*m).pDescription, (*m).DescriptionByteLength.saturating_sub(1));
                        all.push(String::from_utf8_lossy(said).chars().take(900).collect());
                    }
                }
                q.ClearStoredMessages();
            }
            if let Err(e) = self.device.GetDeviceRemovedReason() {
                all.push(format!("the device is gone: {e}"));
            }
        }
        all
    }

    /// Copies rows of `pitch` bytes from a buffer into a texture at home, or from it.
    pub(crate) fn copy_rows(&self, texture: &ID3D12Resource, buffer: &ID3D12Resource, format: DXGI_FORMAT, size: [u32; 2], pitch: u32, into: bool) {
        self.run(|list| Gpu::records_rows(list, texture, buffer, format, size, pitch, into));
    }

    /// The same in an open list.
    pub(crate) fn records_rows(list: &ID3D12GraphicsCommandList7, texture: &ID3D12Resource, buffer: &ID3D12Resource, format: DXGI_FORMAT, size: [u32; 2], pitch: u32, into: bool) {
        let whole = |r: &ID3D12Resource, kind, what| D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed pointer nobody releases.
            pResource: unsafe { std::mem::transmute_copy(r) },
            Type: kind,
            Anonymous: what,
        };
        let rows = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Offset: 0,
            Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: size[0], Height: size[1], Depth: 1, RowPitch: pitch },
        };
        let t = whole(texture, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 });
        let b = whole(buffer, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: rows });
        let (to, from) = if into { (&t, &b) } else { (&b, &t) };
        // SAFETY: the caller's rows lie inside the buffer.
        unsafe { list.CopyTextureRegion(to, 0, 0, 0, from, None) };
    }

    /// What the card has at an address of the engine's: also where the processor does not see its memory.
    pub(crate) fn word_at(&self, space: &super::space::Space, address: u64) -> u32 {
        let (window, at) = space.place(address).expect("memory of the card's");
        u32::from_le_bytes(self.read_buffer(&window, at, 4).try_into().unwrap())
    }

    pub(crate) fn read_buffer(&self, from: &ID3D12Resource, at: u64, len: u64) -> Vec<u8> {
        let to = committed(&self.device, D3D12_HEAP_TYPE_READBACK, len, D3D12_RESOURCE_FLAG_NONE);
        // SAFETY: a copy inside both buffers; read when it has run.
        unsafe {
            self.run(|l| l.CopyBufferRegion(&to, 0, from, at, len));
            let mut p = std::ptr::null_mut();
            to.Map(0, None, Some(&mut p)).expect("mapped");
            std::slice::from_raw_parts(p.cast::<u8>(), len as usize).to_vec()
        }
    }

    pub(crate) fn write_buffer(&self, to: &ID3D12Resource, at: u64, bytes: &[u8]) {
        let from = committed(&self.device, D3D12_HEAP_TYPE_UPLOAD, bytes.len() as u64, D3D12_RESOURCE_FLAG_NONE);
        // SAFETY: as above.
        unsafe {
            let mut p = std::ptr::null_mut();
            from.Map(0, None, Some(&mut p)).expect("mapped");
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast::<u8>(), bytes.len());
            self.run(|l| l.CopyBufferRegion(to, at, &from, 0, bytes.len() as u64));
        }
    }
}

thread_local! {
    /// What lists that are [`watched`] were asked for on this thread: `T` rows or a part of a texture copied, `B` bytes, `R` a whole resource, `|` a barrier,
    /// `.` the end; and a queue ([`watched_queue`]): how many lists it got in one call.
    static CALLS: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// The calls into lists that are [`watched`] since the last time, on this thread.
pub(super) fn calls() -> String {
    CALLS.take()
}

/// Has Direct3D's own list say what it is asked for: the table of its functions is a copy with ours in it, which call the list's own.
pub(super) fn watched(list: &ID3D12GraphicsCommandList7) {
    // SAFETY: a live list.
    unsafe { watch::over(list.as_raw()) };
}

/// The same for a queue.
pub(super) fn watched_queue(queue: &ID3D12CommandQueue) {
    // SAFETY: a live queue.
    unsafe { watch::over_queue(queue.as_raw()) };
}

mod watch {
    use std::ffi::c_void;
    use std::mem::{offset_of, transmute};
    use std::sync::Mutex;

    // (The table of a queue's functions.)
    use windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue_Vtbl as QueueTable;
    use windows::core::HRESULT;

    use super::*;

    /// More than any list's table has: what Windows itself calls through it is copied along.
    const LONG: usize = 192;
    type Table = [usize; LONG];
    /// The lists' own tables, and our copies: by where they are. (Direct3D has some for each kind of list, and gives it another when it is closed or begun
    /// again. The copies stay until the program ends.)
    static TABLES: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

    type First = ID3D12GraphicsCommandList_Vtbl;
    const TO_FIRST: usize = offset_of!(ID3D12GraphicsCommandList7_Vtbl, base__)
        + offset_of!(ID3D12GraphicsCommandList6_Vtbl, base__)
        + offset_of!(ID3D12GraphicsCommandList5_Vtbl, base__)
        + offset_of!(ID3D12GraphicsCommandList4_Vtbl, base__)
        + offset_of!(ID3D12GraphicsCommandList3_Vtbl, base__)
        + offset_of!(ID3D12GraphicsCommandList2_Vtbl, base__)
        + offset_of!(ID3D12GraphicsCommandList1_Vtbl, base__);
    // Which entry of the table.
    const CLOSE: usize = (TO_FIRST + offset_of!(First, Close)) / 8;
    const RESET: usize = (TO_FIRST + offset_of!(First, Reset)) / 8;
    const BYTES: usize = (TO_FIRST + offset_of!(First, CopyBufferRegion)) / 8;
    const TEXTURE: usize = (TO_FIRST + offset_of!(First, CopyTextureRegion)) / 8;
    const WHOLE: usize = (TO_FIRST + offset_of!(First, CopyResource)) / 8;
    const BARRIER: usize = offset_of!(ID3D12GraphicsCommandList7_Vtbl, Barrier) / 8;

    /// # Safety
    /// `list` is a live one, which begins with where its table is; the table lies among Direct3D's constants, with more behind it.
    pub(super) unsafe fn over(list: *mut c_void) {
        let ours = [
            (CLOSE, close as *const () as usize),
            (RESET, reset as *const () as usize),
            (BYTES, bytes as *const () as usize),
            (TEXTURE, texture as *const () as usize),
            (WHOLE, whole as *const () as usize),
            (BARRIER, barrier as *const () as usize),
        ];
        unsafe { takes(list, &ours) }
    }

    /// # Safety
    /// As for [`over`], a queue.
    pub(super) unsafe fn over_queue(queue: *mut c_void) {
        unsafe { takes(queue, &[(HANDED_IN, handed_in as *const () as usize)]) }
    }

    /// Gives an object a copy of its table with these entries instead.
    unsafe fn takes(object: *mut c_void, entries: &[(usize, usize)]) {
        let mut all = TABLES.lock().unwrap();
        unsafe {
            let at = object.cast::<usize>();
            let own = *at;
            if all.iter().any(|t| t.1 == own) {
                return;
            }
            let known = all.iter().find(|t| t.0 == own).map(|t| t.1);
            *at = known.unwrap_or_else(|| {
                let mut table = std::ptr::read_volatile(own as *const Table);
                entries.iter().for_each(|&(entry, ours)| table[entry] = ours);
                let ours = std::ptr::from_ref(Box::leak(Box::new(table))) as usize;
                all.push((own, ours));
                ours
            });
        }
    }

    /// Notes a call, and has the list do it with its own table in place, which it may change by that.
    unsafe fn does<T>(list: *mut c_void, entry: usize, said: &str, call: impl FnOnce(usize) -> T) -> T {
        unsafe { done_by(list, entry, said, over, call) }
    }

    unsafe fn done_by<T>(object: *mut c_void, entry: usize, said: &str, again: unsafe fn(*mut c_void), call: impl FnOnce(usize) -> T) -> T {
        CALLS.with_borrow_mut(|all| all.push_str(said));
        unsafe {
            let at = object.cast::<usize>();
            let own = TABLES.lock().unwrap().iter().find(|t| t.1 == *at).expect("a table of ours").0;
            *at = own;
            let done = call((*(own as *const Table))[entry]);
            again(object);
            done
        }
    }

    const HANDED_IN: usize = offset_of!(QueueTable, ExecuteCommandLists) / 8;
    unsafe extern "system" fn handed_in(queue: *mut c_void, many: u32, lists: *const *mut c_void) {
        type Own = unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void);
        // SAFETY: Direct3D's own function, with what it was called with.
        unsafe { done_by(queue, HANDED_IN, &many.to_string(), over_queue, |own| transmute::<usize, Own>(own)(queue, many, lists)) }
    }

    /// # Safety
    /// As for [`over`], a queue.
    pub(super) unsafe fn fails(queue: *mut c_void) {
        const SIGNAL: usize = offset_of!(QueueTable, Signal) / 8;
        thread_local! {
            static OWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        }
        unsafe extern "system" fn signal(queue: *mut c_void, _fence: *mut c_void, _value: u64) -> HRESULT {
            unsafe { *queue.cast::<usize>() = OWN.get() };
            windows::Win32::Foundation::E_FAIL
        }
        unsafe {
            let at = queue.cast::<usize>();
            OWN.set(*at);
            let mut table = std::ptr::read_volatile(*at as *const Table);
            table[SIGNAL] = signal as *const () as usize;
            *at = std::ptr::from_ref(Box::leak(Box::new(table))) as usize;
        }
    }

    type Place = D3D12_TEXTURE_COPY_LOCATION;
    // SAFETY (each of them): Direct3D's own function out of the same place of its table, with what it was called with.
    unsafe extern "system" fn close(list: *mut c_void) -> HRESULT {
        unsafe { does(list, CLOSE, ".", |own| transmute::<usize, unsafe extern "system" fn(*mut c_void) -> HRESULT>(own)(list)) }
    }
    unsafe extern "system" fn reset(list: *mut c_void, memory: *mut c_void, state: *mut c_void) -> HRESULT {
        unsafe { does(list, RESET, "", |own| transmute::<usize, unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> HRESULT>(own)(list, memory, state)) }
    }
    unsafe extern "system" fn bytes(list: *mut c_void, to: *mut c_void, to_at: u64, from: *mut c_void, from_at: u64, many: u64) {
        type Own = unsafe extern "system" fn(*mut c_void, *mut c_void, u64, *mut c_void, u64, u64);
        unsafe { does(list, BYTES, "B", |own| transmute::<usize, Own>(own)(list, to, to_at, from, from_at, many)) }
    }
    unsafe extern "system" fn texture(list: *mut c_void, to: *const Place, x: u32, y: u32, z: u32, from: *const Place, part: *const D3D12_BOX) {
        type Own = unsafe extern "system" fn(*mut c_void, *const Place, u32, u32, u32, *const Place, *const D3D12_BOX);
        unsafe { does(list, TEXTURE, "T", |own| transmute::<usize, Own>(own)(list, to, x, y, z, from, part)) }
    }
    unsafe extern "system" fn whole(list: *mut c_void, to: *mut c_void, from: *mut c_void) {
        unsafe { does(list, WHOLE, "R", |own| transmute::<usize, unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void)>(own)(list, to, from)) }
    }
    unsafe extern "system" fn barrier(list: *mut c_void, many: u32, groups: *const D3D12_BARRIER_GROUP) {
        unsafe { does(list, BARRIER, "|", |own| transmute::<usize, unsafe extern "system" fn(*mut c_void, u32, *const D3D12_BARRIER_GROUP)>(own)(list, many, groups)) }
    }
}

/// Has the queue's next signal fail, as where the device goes between a list and its signal: that one alone, and the queue never hears of it.
pub(super) fn next_signal_fails(queue: &ID3D12CommandQueue) {
    // SAFETY: a live queue.
    unsafe { watch::fails(queue.as_raw()) };
}

/// Every call is heard once and in its order, also behind the list's end and in its next run, and the list does it all the same.
#[test]
fn a_watched_list_says_what_it_is_asked_for() {
    let gpu = Gpu::software();
    let [from, to] = [0, 1].map(|_| committed(&gpu.device, D3D12_HEAP_TYPE_DEFAULT, 256, D3D12_RESOURCE_FLAG_NONE));
    gpu.write_buffer(&from, 0, &[7; 256]);
    // SAFETY: a list of our own, run to its end before it is begun again; buffers that live as long.
    unsafe {
        let memory: ID3D12CommandAllocator = gpu.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("allocator");
        let list: ID3D12GraphicsCommandList7 = gpu.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &memory, None).expect("list");
        watched(&list);
        watched(&list);
        watched_queue(&gpu.queue);
        list.Close().expect("closed");
        calls();
        for half in [0, 128] {
            memory.Reset().expect("its memory again");
            list.Reset(&memory, None).expect("the list again");
            let b = [D3D12_GLOBAL_BARRIER { SyncBefore: D3D12_BARRIER_SYNC_COPY, SyncAfter: D3D12_BARRIER_SYNC_COPY, AccessBefore: D3D12_BARRIER_ACCESS_COPY_DEST, AccessAfter: D3D12_BARRIER_ACCESS_COPY_DEST }];
            let group = D3D12_BARRIER_GROUP { Type: D3D12_BARRIER_TYPE_GLOBAL, NumBarriers: 1, Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: b.as_ptr() } };
            list.CopyBufferRegion(&to, half, &from, half, 64);
            list.Barrier(&[group]);
            list.CopyBufferRegion(&to, half + 64, &from, half + 64, 64);
            list.Close().expect("closed");
            gpu.execute(&list);
        }
    }
    assert_eq!((calls().as_str(), calls().as_str()), ("B|B.1B|B.1", ""));
    assert_eq!(gpu.read_buffer(&to, 0, 256), [7; 256]);
}
