//! The walks of the vehicles' GPU buffer pool's lists, made once first and
//! refused when they would not end, build 1.0.2.1 only
//! (`CLANCY_VEHICLE_POOL_GUARD`, on by default since 2.0, `0` off).
//!
//! The pool is the title's 16-bit range allocator (`crate::hooks`
//! `range_allocator`, issue #395): a table of 20-byte nodes (`+0x908F020`,
//! their count at `+0x908F01C`), an address list and a free list through
//! them, two list heads (`+0x908F030`, `+0x908F032`) and the first node
//! that may hold a free block (`+0x908F02E`). Its two allocations, first
//! fit (`+0x2626830`) and last fit (`+0x2626930`), walk the free list until
//! a block is big enough or the list ends; its free (`+0xAD5100`) searches
//! the table for an unused node and walks the address list back. None of the
//! walks can end but at the end of its list: a list that comes back on
//! itself keeps a job thread turning with the pool's lock held until the
//! game's 30 s watchdog ends it, and a link of -1 reads far past the table.
//!
//! What closes the cause is on by default and is not this: the range
//! allocator's slot ensure runs under the pool's lock, and its free-node
//! check refuses -1 (`range_allocator`). This is the backstop, for a list
//! broken by any other way. Before each of the three functions runs, the
//! same walk is made here over the table, at most once over each node,
//! under the lock the title's callers hold. If it ends as the title's
//! would, the title's function runs as it was. If it comes back to a node,
//! reads a node past the table, or the free would find no unused node (the
//! title stops at `+0xAD52AB`), the title's function does not run: an
//! allocation answers 0, the title's own "no room", which its callers
//! (`+0xBC0571`, `+0xBC057F`, `+0xBC06C8`, `+0xBC0713`) take as a vehicle
//! without that buffer; a free returns without freeing, and the block stays
//! taken (its callers ignore the answer). The log says so at the 1st, 2nd,
//! 4th... time, with the nodes of the loop. An allocation for a node that is
//! still linked, which only the race the lock closes would make, is counted
//! and told the same way.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// BLAKE3 of build 1.0.2.1's image, the only build the offsets below describe.
const RETAIL_BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const SWITCH: &str = "CLANCY_VEHICLE_POOL_GUARD";

/// Bytes of one node: `u16 addr_next, addr_prev, free_next, free_prev; u32
/// offset, size; u32`.
const NODE: usize = 20;
/// A link that names no node.
const NONE: u16 = 0xFFFF;
/// Nodes a log line names, at most.
const NAMED: usize = 12;

/// The pool's globals.
const COUNT: usize = 0x908_F01C;
const TABLE: usize = 0x908_F020;
const FIRST_FREE: usize = 0x908_F02E;
const HEAD: usize = 0x908_F030;
const SENTINEL: usize = 0x908_F032;

/// The three functions: their entries (whole instructions, no
/// RIP-relative operand) and, to tie the globals to them, the loads that
/// read them, each `(rva, bytes, global)` with a 32-bit displacement ending
/// the instruction.
const FIRST_FIT: usize = 0x262_6830;
const LAST_FIT: usize = 0x262_6930;
const FIT_ENTRY: [u8; 5] = [0x56, 0x48, 0x83, 0xEC, 0x20];
const FREE: usize = 0xAD_5100;
const FREE_ENTRY: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
const LOADS: [(usize, &[u8], usize); 10] = [
    // First fit: movzx eax, [head]; mov r8, [table]; movzx r11d, [sentinel].
    (0x262_6835, &[0x0F, 0xB7, 0x05, 0xF4, 0x87, 0xA6, 0x06], HEAD),
    (0x262_683C, &[0x4C, 0x8B, 0x05, 0xDD, 0x87, 0xA6, 0x06], TABLE),
    (0x262_6843, &[0x44, 0x0F, 0xB7, 0x1D, 0xE7, 0x87, 0xA6, 0x06], SENTINEL),
    // Last fit: movzx eax, [sentinel]; mov r8, [table]; movzx r11d, [head].
    (0x262_6935, &[0x0F, 0xB7, 0x05, 0xF6, 0x86, 0xA6, 0x06], SENTINEL),
    (0x262_693C, &[0x4C, 0x8B, 0x05, 0xDD, 0x86, 0xA6, 0x06], TABLE),
    (0x262_6943, &[0x44, 0x0F, 0xB7, 0x1D, 0xE5, 0x86, 0xA6, 0x06], HEAD),
    // Free: mov r15, [table]; the unused node's search, movzx ecx,
    // [first_free]; mov edx, [count]; and its stop, cmp ax, [head].
    (0xAD_5116, &[0x4C, 0x8B, 0x3D, 0x03, 0x9F, 0x5B, 0x08], TABLE),
    (0xAD_519B, &[0x0F, 0xB7, 0x0D, 0x8C, 0x9E, 0x5B, 0x08], FIRST_FREE),
    (0xAD_51A2, &[0x8B, 0x15, 0x74, 0x9E, 0x5B, 0x08], COUNT),
    (0xAD_51CF, &[0x66, 0x3B, 0x05, 0x5A, 0x9E, 0x5B, 0x08], HEAD),
];
/// The walk loops, read: first fit's (`cmp [r10+0Ch], edx; jae found;
/// movsx eax, word [r10+4]; cmp eax, r11d; jne`), last fit's (the same at
/// `+6`), and the free's walk back (`cmp r8w, cx; jae; ... [r15+r8*4+2]`).
const WALKS: [(usize, &[u8]); 3] = [
    (0x262_6873, &[0x41, 0x39, 0x52, 0x0C, 0x73, 0x0E, 0x41, 0x0F, 0xBF, 0x42, 0x04, 0x44, 0x39, 0xD8, 0x75, 0xE4]),
    (0x262_6973, &[0x41, 0x39, 0x52, 0x0C, 0x73, 0x0E, 0x41, 0x0F, 0xBF, 0x42, 0x06, 0x44, 0x39, 0xD8, 0x75, 0xE4]),
    (0xAD_522D, &[0x66, 0x41, 0x39, 0xC8, 0x73, 0x41, 0x45, 0x0F, 0xB7, 0xC0, 0x4F, 0x8D, 0x04, 0x80, 0x47, 0x0F, 0xB7, 0x44, 0x87, 0x02]),
];

/// One node of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Node {
    addr_next: u16,
    addr_prev: u16,
    free_next: u16,
    free_prev: u16,
    size: u32,
}

impl Node {
    fn read(b: &[u8]) -> Self {
        let u16_at = |at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
        let u32_at = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        Self { addr_next: u16_at(0), addr_prev: u16_at(2), free_next: u16_at(4), free_prev: u16_at(6), size: u32_at(12) }
    }

    /// In neither list: an unused node, or one the free has nothing to do with.
    fn unlinked(&self) -> bool {
        self.size == 0 && [self.addr_next, self.addr_prev, self.free_next, self.free_prev] == [NONE; 4]
    }
}

/// The pool as its globals give it, read under its lock.
#[derive(Debug, Clone, Copy)]
struct Pool<'a> {
    nodes: &'a [u8],
    first_free: u16,
    head: u16,
    sentinel: u16,
}

impl Pool<'_> {
    fn count(&self) -> usize {
        self.nodes.len() / NODE
    }

    fn node(&self, at: u16) -> Option<Node> {
        let at = usize::from(at);
        (at < self.count()).then(|| Node::read(&self.nodes[at * NODE..(at + 1) * NODE]))
    }

    /// A node that holds a free block (`+0xAD52D0`).
    fn is_free(&self, at: u16) -> bool {
        at >= self.first_free && at != self.head && at != self.sentinel
    }
}

/// Why the title's walk would not end.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Refused {
    /// It comes back to a node: the nodes from the start, the loop from `from`.
    Loops { path: Vec<u16>, from: usize },
    /// It would read node `index`, past the table (`after` the node it read
    /// last, or where it stopped).
    Off { index: u16, after: Option<u16> },
    /// The free finds no unused node and stops on `at`.
    NoSpare { at: u16 },
}

impl Refused {
    fn text(&self) -> String {
        let names = |nodes: &[u16]| {
            let shown: Vec<String> = nodes.iter().take(NAMED).map(u16::to_string).collect();
            let more = if nodes.len() > NAMED { format!(" and {} more", nodes.len() - NAMED) } else { String::new() };
            format!("{}{more}", shown.join(" > "))
        };
        match self {
            Refused::Loops { path, from } => {
                format!("its list comes back on itself: {} back to {}", names(&path[*from..]), path[*from])
            }
            Refused::Off { index, after: Some(after) } => format!("node {after} links to node {index}, past the table"),
            Refused::Off { index, after: None } => format!("it starts at node {index}, past the table"),
            Refused::NoSpare { at } => format!("the search for an unused node finds none and stops on node {at}"),
        }
    }
}

/// The walk from `start`, going on to the node `next` names until it
/// answers `None`, at most once over each node: the node it stops on.
fn walk(pool: &Pool, start: u16, next: impl Fn(&Node) -> Option<u16>) -> Result<(u16, Node), Refused> {
    let (mut at, mut prev) = (start, None);
    for _ in 0..=pool.count() {
        let Some(node) = pool.node(at) else {
            return Err(Refused::Off { index: at, after: prev });
        };
        match next(&node) {
            None => return Ok((at, node)),
            Some(n) => (prev, at) = (Some(at), n),
        }
    }
    // More steps than nodes: it came back to one. Again, keeping the path.
    let mut seen = vec![usize::MAX; pool.count()];
    let (mut path, mut at) = (Vec::new(), start);
    loop {
        let i = usize::from(at);
        if seen[i] != usize::MAX {
            return Err(Refused::Loops { from: seen[i], path });
        }
        seen[i] = path.len();
        path.push(at);
        match pool.node(at).and_then(|n| next(&n)) {
            Some(n) if usize::from(n) < pool.count() => at = n,
            // Not reached: the first walk did not end.
            _ => return Err(Refused::Loops { from: 0, path }),
        }
    }
}

/// The links the title follows at `at`, where its walk stopped: each a node
/// of the table, or the first that is not. The title loads them
/// sign-extended and indexes with their low 32 bits, so -1 lands about 80 GB
/// past the table.
fn links_in(pool: &Pool, at: u16, links: &[u16]) -> Result<(), Refused> {
    match links.iter().find(|&&l| pool.node(l).is_none()) {
        Some(&index) => Err(Refused::Off { index, after: Some(at) }),
        None => Ok(()),
    }
}

/// An allocation's walk, first fit (forward from the head on `free_next`)
/// or last fit (back from the sentinel on `free_prev`): the block it takes,
/// `None` when nothing is big enough. On the block found the title links
/// the owner in beside it and, on an exact fit, takes the block out of both
/// lists.
fn fit(pool: &Pool, size: u32, last: bool) -> Result<Option<u16>, Refused> {
    let (start, end) = if last { (pool.sentinel, pool.head) } else { (pool.head, pool.sentinel) };
    let Some(first) = pool.node(start) else {
        return Err(Refused::Off { index: start, after: None });
    };
    let link = |n: &Node| if last { n.free_prev } else { n.free_next };
    // The first test is of 16 bits; the loop's compares the sign-extended
    // link with the zero-extended end.
    if link(&first) == end {
        return Ok(None);
    }
    let ends = |l: u16| l as i16 as i32 as u32 == u32::from(end);
    let (at, n) = walk(pool, link(&first), |n| (n.size < size && !ends(link(n))).then_some(link(n)))?;
    if n.size < size {
        return Ok(None);
    }
    let beside = if last { n.addr_next } else { n.addr_prev };
    if n.size == size {
        links_in(pool, at, &[n.addr_prev, n.addr_next, n.free_prev, n.free_next])?;
    } else {
        links_in(pool, at, &[beside])?;
    }
    Ok(Some(at))
}

/// The unused node the free takes for the block it frees when neither
/// neighbour is free: the first of size 0 from the first free-block node
/// on, else where the search ends.
fn spare(pool: &Pool) -> u16 {
    let first = usize::from(pool.first_free);
    (first..pool.count()).find(|&i| pool.node(i as u16).is_some_and(|n| n.size == 0)).unwrap_or(pool.count().max(first)) as u16
}

/// The free's walk for `owner`: none if the node is not linked or an
/// address neighbour is a free block (it merges instead; with both free,
/// the second merge takes the next block's `addr_next` and `free_next`);
/// else an unused node for the block, then a walk back on `addr_prev` past
/// owner nodes to the free block or head the new block is linked in after.
fn free_walk(pool: &Pool, owner: u16) -> Result<(), Refused> {
    let Some(node) = pool.node(owner) else {
        return Err(Refused::Off { index: owner, after: None });
    };
    if node.unlinked() {
        return Ok(());
    }
    for neighbour in [node.addr_prev, node.addr_next] {
        if pool.node(neighbour).is_none() {
            return Err(Refused::Off { index: neighbour, after: Some(owner) });
        }
    }
    match (pool.is_free(node.addr_prev), pool.is_free(node.addr_next)) {
        (true, true) => {
            let next = pool.node(node.addr_next).expect("looked at above");
            return links_in(pool, node.addr_next, &[next.addr_next, next.free_next]);
        }
        (true, false) | (false, true) => return Ok(()),
        (false, false) => {}
    }
    let at = spare(pool);
    if pool.node(at).is_none() || at == pool.head || at == pool.sentinel {
        return Err(Refused::NoSpare { at });
    }
    let (mut end, mut after) = (node.addr_prev, owner);
    if node.addr_prev < pool.first_free {
        let first_free = pool.first_free;
        let (at, n) = walk(pool, node.addr_prev, |n| (n.addr_prev < first_free).then_some(n.addr_prev))?;
        (end, after) = (n.addr_prev, at);
    }
    // It ends on a free block or the head, whose `free_next` it follows.
    match pool.node(end) {
        Some(n) if end != pool.sentinel && pool.node(n.free_next).is_some() => Ok(()),
        _ => Err(Refused::Off { index: end, after: Some(after) }),
    }
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static FIRST_FIT_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static LAST_FIT_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static FREE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
static STILL_LINKED: AtomicU64 = AtomicU64::new(0);

/// Runs `f` over the pool as the title's globals give it now; `None` before
/// the title made it.
///
/// # Safety
/// Called by a caller of one of the three functions, which holds the pool's
/// lock (`+0x76B8E70`), so nothing writes the lists meanwhile.
unsafe fn with_pool<T>(f: impl FnOnce(&Pool) -> T) -> Option<T> {
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the title's globals in its mapped image, and the table they name.
    unsafe {
        let count = ((base + COUNT) as *const u32).read() as usize;
        let table = ((base + TABLE) as *const usize).read();
        if table == 0 || count == 0 || count > usize::from(u16::MAX) {
            return None;
        }
        Some(f(&Pool {
            nodes: std::slice::from_raw_parts(table as *const u8, count * NODE),
            first_free: ((base + FIRST_FREE) as *const u16).read(),
            head: ((base + HEAD) as *const u16).read(),
            sentinel: ((base + SENTINEL) as *const u16).read(),
        }))
    }
}

fn refused(what: &str, why: &Refused) {
    let n = REFUSED.fetch_add(1, Ordering::Relaxed) + 1;
    if n.is_power_of_two() {
        tracing::warn!(
            "vehicle pool: {what}: {}; not run, the game gets its own \"no room\" (or the block stays taken); {n} refused so far ({SWITCH})",
            why.text()
        );
    }
}

/// An allocation, first or last fit: the owner's node looked at, then the
/// walk; the title's function runs if it would end.
fn alloc(original: &AtomicUsize, last: bool, owner: u64, size: u64) -> u64 {
    let (owner16, size32) = (owner as u16, size as u32);
    // SAFETY: the title's callers hold the pool's lock.
    let found = unsafe {
        with_pool(|pool| {
            if pool.node(owner16).is_some_and(|n| !n.unlinked()) {
                let n = STILL_LINKED.fetch_add(1, Ordering::Relaxed) + 1;
                if n.is_power_of_two() {
                    tracing::warn!(
                        "vehicle pool: an allocation for node {owner16}, which is still linked: linking it again breaks the lists; {n} so far ({SWITCH})"
                    );
                }
            }
            fit(pool, size32, last)
        })
    };
    if let Some(Err(why)) = found {
        let which = if last { "last fit, title+0x2626930" } else { "first fit, title+0x2626830" };
        refused(&format!("an allocation ({which}) of {size32} for node {owner16}"), &why);
        return 0;
    }
    // SAFETY: the function as it was, stored before the hook could be reached.
    let original: extern "system" fn(u64, u64) -> u64 = unsafe { std::mem::transmute(original.load(Ordering::Acquire)) };
    original(owner, size)
}

extern "system" fn first_fit(owner: u64, size: u64) -> u64 {
    alloc(&FIRST_FIT_ORIGINAL, false, owner, size)
}

extern "system" fn last_fit(owner: u64, size: u64) -> u64 {
    alloc(&LAST_FIT_ORIGINAL, true, owner, size)
}

extern "system" fn free(owner: u64) -> u64 {
    // SAFETY: the title's callers hold the pool's lock.
    if let Some(Err(why)) = unsafe { with_pool(|pool| free_walk(pool, owner as u16)) } {
        refused(&format!("the free of node {} (title+0xad5100)", owner as u16), &why);
        return 0;
    }
    // SAFETY: as in `alloc`.
    let original: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(FREE_ORIGINAL.load(Ordering::Acquire)) };
    original(owner)
}

/// Whether the guard is asked for: unset, `1` or `on` (on by default since
/// 2.0); `0`, `off`, `false`, `no` or another word leave the title's code
/// as it is.
fn wanted(value: Option<&str>) -> bool {
    value.map(str::trim).is_none_or(|v| v == "1" || v.eq_ignore_ascii_case("on"))
}

/// What in the image at `base` is not the code read, if anything.
///
/// # Safety
/// The image of build 1.0.2.1 is mapped at `base`.
unsafe fn differs(base: usize) -> Option<usize> {
    let mut sites: Vec<(usize, &[u8])> = vec![(FIRST_FIT, &FIT_ENTRY[..]), (LAST_FIT, &FIT_ENTRY[..]), (FREE, &FREE_ENTRY[..])];
    sites.extend(LOADS.iter().map(|&(rva, bytes, _)| (rva, bytes)));
    sites.extend(WALKS);
    // SAFETY: inside the mapped image, by contract.
    sites.into_iter().find(|&(rva, bytes)| unsafe { std::slice::from_raw_parts((base + rva) as *const u8, bytes.len()) } != bytes).map(|(rva, _)| rva)
}

/// Wraps the pool's two allocations and its free in the image at `base`,
/// unless `CLANCY_VEHICLE_POOL_GUARD` is off, if it is build 1.0.2.1. Call before the
/// title runs.
pub fn install(blake3_hex: &str, base: usize) {
    if !wanted(std::env::var(SWITCH).ok().as_deref()) {
        return;
    }
    if blake3_hex != RETAIL_BUILD {
        tracing::info!("vehicle pool: none for this build ({SWITCH})");
        return;
    }
    // SAFETY: the retail image (its hash), mapped at `base`.
    if let Some(rva) = unsafe { differs(base) } {
        tracing::warn!("vehicle pool: title+{rva:#x} is not the code read; nothing placed ({SWITCH})");
        return;
    }
    BASE.store(base, Ordering::Relaxed);
    let mut placed = 0;
    for (rva, entry, hook, original) in [
        (FREE, &FREE_ENTRY[..], free as *const () as usize, &FREE_ORIGINAL),
        (FIRST_FIT, &FIT_ENTRY[..], first_fit as *const () as usize, &FIRST_FIT_ORIGINAL),
        (LAST_FIT, &FIT_ENTRY[..], last_fit as *const () as usize, &LAST_FIT_ORIGINAL),
    ] {
        // SAFETY: entries compared above, whole instructions with no
        // RIP-relative operand and no branch into them; each hook has its
        // function's signature; no title code runs yet.
        match unsafe { clancy_loader::detour(base + rva, entry, &[], hook, original) } {
            Ok(()) => placed += 1,
            Err(e) => tracing::warn!("vehicle pool: title+{rva:#x} not wrapped: {e}"),
        }
    }
    tracing::info!(
        "vehicle pool: the walks of the vehicles' buffer pool are made first, at most once over each node, and one that would not end is not run ({placed} of 3 functions; {SWITCH})"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nodes as `(addr_next, addr_prev, free_next, free_prev, offset, size)`.
    fn table(nodes: &[(u16, u16, u16, u16, u32, u32)]) -> Vec<u8> {
        let mut t = Vec::new();
        for &(an, ap, fnx, fp, off, size) in nodes {
            for v in [an, ap, fnx, fp] {
                t.extend(v.to_le_bytes());
            }
            t.extend(off.to_le_bytes());
            t.extend(size.to_le_bytes());
            t.extend(0u32.to_le_bytes());
        }
        t
    }

    const U: (u16, u16, u16, u16, u32, u32) = (NONE, NONE, NONE, NONE, 0, 0);

    /// 16 nodes: owners 0 to 7 (0 and 1 in use), free-block nodes 8 to 13
    /// (8, 9, 10 free blocks), the head 14 and the sentinel 15. Addresses:
    /// head, 8 [0, 100), 0 [100, 300), 9 [300, 350), 1 [350, 500), 10 [500,
    /// 1500), sentinel. The free list: head, 8, 9, 10, sentinel.
    fn sound() -> Vec<u8> {
        table(&[
            (9, 8, NONE, NONE, 100, 200),
            (10, 9, NONE, NONE, 350, 150),
            U,
            U,
            U,
            U,
            U,
            U,
            (0, 14, 9, 14, 0, 100),
            (1, 0, 10, 8, 300, 50),
            (15, 1, 15, 9, 500, 1000),
            U,
            U,
            U,
            (8, NONE, 8, NONE, 0, 0),
            (NONE, 10, NONE, 10, 1500, 0),
        ])
    }

    fn pool(nodes: &[u8]) -> Pool<'_> {
        Pool { nodes, first_free: 8, head: 14, sentinel: 15 }
    }

    fn set(t: &mut [u8], node: usize, field: usize, value: u16) {
        t[node * NODE + field..node * NODE + field + 2].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn a_sound_pool_s_walks_end_where_the_title_s_do() {
        let t = sound();
        let p = pool(&t);
        assert_eq!(fit(&p, 40, false), Ok(Some(8)));
        assert_eq!(fit(&p, 100, false), Ok(Some(8)));
        assert_eq!(fit(&p, 150, false), Ok(Some(10)));
        assert_eq!(fit(&p, 2000, false), Ok(None));
        assert_eq!(fit(&p, 40, true), Ok(Some(10)));
        assert_eq!(fit(&p, 2000, true), Ok(None));
        // Owner 0 between two free blocks, owner 1 after one; owner 2 unused.
        assert_eq!(free_walk(&p, 0), Ok(()));
        assert_eq!(free_walk(&p, 1), Ok(()));
        assert_eq!(free_walk(&p, 2), Ok(()));
    }

    #[test]
    fn a_list_that_comes_back_is_refused_with_its_loop() {
        let mut t = sound();
        // 9's next free is 8 again: 8 > 9 > 8.
        set(&mut t, 9, 4, 8);
        let p = pool(&t);
        let refused = fit(&p, 2000, false).unwrap_err();
        assert_eq!(refused, Refused::Loops { path: vec![8, 9], from: 0 });
        assert_eq!(refused.text(), "its list comes back on itself: 8 > 9 back to 8");
        // A block big enough before the loop is found as the title finds it.
        assert_eq!(fit(&p, 60, false), Ok(Some(8)));
    }

    #[test]
    fn a_link_past_the_table_is_refused() {
        let mut t = sound();
        set(&mut t, 9, 4, NONE);
        assert_eq!(fit(&pool(&t), 2000, false), Err(Refused::Off { index: NONE, after: Some(9) }));
        // The block found links to -1 on the side the owner goes.
        let mut t = sound();
        set(&mut t, 10, 2, NONE);
        assert_eq!(fit(&pool(&t), 150, false), Err(Refused::Off { index: NONE, after: Some(10) }));
        // A neighbour of a freed node past the table.
        let mut t = sound();
        set(&mut t, 1, 0, 40);
        assert_eq!(free_walk(&pool(&t), 1), Err(Refused::Off { index: 40, after: Some(1) }));
    }

    #[test]
    fn a_free_with_no_unused_node_is_refused() {
        // Owner 0 between two owners, 2 before it (after the head) and 3 after
        // it, so that the free takes an unused node for its block.
        let mut t = sound();
        // 0's neighbours become owners 2 and 3 (linked, so the free must take a spare).
        set(&mut t, 0, 0, 3);
        set(&mut t, 0, 2, 2);
        for node in [2, 3] {
            set(&mut t, node, 0, 0);
            set(&mut t, node, 2, 14);
        }
        set(&mut t, 2, 2, 14);
        let p = pool(&t);
        // Spares 11, 12, 13 have size 0: the first is taken, and the walk back
        // from 2 reaches the head.
        assert_eq!(spare(&p), 11);
        assert_eq!(free_walk(&p, 0), Ok(()));
        // No spare left: the search runs to the head.
        for node in [11, 12, 13] {
            t[node * NODE + 12..node * NODE + 16].copy_from_slice(&1u32.to_le_bytes());
        }
        assert_eq!(free_walk(&pool(&t), 0), Err(Refused::NoSpare { at: 14 }));
    }

    #[test]
    fn the_switch_is_on_unless_said_off() {
        assert!(wanted(None), "on by default");
        assert!(!wanted(Some("0")));
        assert!(!wanted(Some("off")));
        assert!(wanted(Some("1")));
        assert!(wanted(Some(" on ")));
    }

    #[test]
    fn the_loads_name_the_globals() {
        for (rva, bytes, global) in LOADS {
            let d = i32::from_le_bytes(bytes[bytes.len() - 4..].try_into().unwrap());
            assert_eq!((rva + bytes.len()).wrapping_add_signed(d as isize), global, "{rva:#x}");
        }
    }

    /// The pool's globals in the copy of the executable, over `t`.
    ///
    /// # Safety
    /// `base` is a copy of the image, and `t` outlives its use.
    unsafe fn globals(base: usize, t: &mut [u8]) {
        // SAFETY: the copy's globals.
        unsafe {
            *((base + COUNT) as *mut u32) = (t.len() / NODE) as u32;
            *((base + TABLE) as *mut usize) = t.as_mut_ptr() as usize;
            *((base + FIRST_FREE) as *mut u16) = 8;
            *((base + HEAD) as *mut u16) = 14;
            *((base + SENTINEL) as *mut u16) = 15;
        }
    }

    #[test]
    #[ignore = "needs the game's executable (CLANCY_TEST_GAME_EXE)"]
    fn the_bytes_are_the_builds_and_the_title_s_walks_end_where_these_do() {
        let base = crate::title_exe::mapped();
        // SAFETY: the copy.
        assert_eq!(unsafe { differs(base) }, None);
        // SAFETY: functions of the copy that call only the copy's leaves.
        let (first, last): (extern "system" fn(u64, u64) -> u64, extern "system" fn(u64, u64) -> u64) =
            unsafe { (std::mem::transmute(base + FIRST_FIT), std::mem::transmute(base + LAST_FIT)) };
        for (is_last, f) in [(false, first), (true, last)] {
            for size in [1u32, 40, 50, 100, 150, 1000, 2000] {
                let mut t = sound();
                let want = fit(&pool(&t), size, is_last).expect("ends");
                // SAFETY: the copy, over `t`.
                unsafe { globals(base, &mut t) };
                let got = f(2, u64::from(size)) & 0xFF;
                assert_eq!(got != 0, want.is_some(), "size {size} last {is_last}");
                if let Some(block) = want {
                    let offset = |t: &[u8], node: usize| u32::from_le_bytes(t[node * NODE + 8..node * NODE + 12].try_into().unwrap());
                    let before = Node::read(&sound()[usize::from(block) * NODE..]);
                    let at = if is_last { offset(&sound(), usize::from(block)) + before.size - size } else { offset(&sound(), usize::from(block)) };
                    let owner = Node::read(&t[2 * NODE..]);
                    assert_eq!((offset(&t, 2), owner.size), (at, size), "size {size} last {is_last}");
                }
            }
        }
        // The title's free of owner 0 and 1 of the sound pool runs to its end.
        // SAFETY: as above.
        let free: extern "system" fn(u64) -> u64 = unsafe { std::mem::transmute(base + FREE) };
        for owner in [0u16, 1] {
            let mut t = sound();
            assert_eq!(free_walk(&pool(&t), owner), Ok(()));
            // SAFETY: as above.
            unsafe { globals(base, &mut t) };
            free(u64::from(owner));
            assert!(Node::read(&t[usize::from(owner) * NODE..]).unlinked(), "owner {owner}");
        }
    }
}
