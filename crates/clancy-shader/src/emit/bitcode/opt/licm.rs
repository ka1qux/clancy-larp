//! [`LICM`](super::LICM): an instruction in a loop whose operands all come
//! from outside it computes the same value on every pass, and is computed
//! once, before the loop, in the block that enters it (a block of its own
//! where the way in is one side of a branch).
//!
//! What moves is only what computing early cannot change or break:
//! arithmetic, comparisons, selects and element addresses from anywhere in
//! the loop, except a division by a value that may be 0, and the
//! arithmetic calls of [`SPECULATABLE`], and heap handles whose index is
//! bounded by a constant and the same in every lane of the group by how it is
//! made (as [`super::HOIST`] takes them). Everything else that has no effect
//! and does not depend on which lanes run it (a heap handle, a constant
//! buffer read, a constant table read, a division) moves only from the
//! loop's header: every lane that enters the loop runs the header on its
//! first pass, so that one runs it no more and no less often than before
//! for anything it computes with what holds at the entry. Reads of memory,
//! wave and quad operations, derivatives, and calls with an effect never
//! move.
//!
//! A constant buffer row at a constant index also moves from anywhere in the
//! loop ([`licm_cbuf`]) where reading it wherever the loop is entered is known
//! to read the title's constants ("read where the loop is entered": in the
//! loop's header, or in a block above the loop that every way into it passes):
//! - the user data's root constants: the host sets as many dwords as the
//!   program reads anywhere;
//! - a root view (a root descriptor) where a row at least as far is read where
//!   the loop is entered. The host binds memory at every root view (its buffer
//!   of zeros for one the title did not set), but a root descriptor has no
//!   bounds and only the title's buffer, up to its end, is copied there: how
//!   far the buffer goes is not known to the translation, so a further row
//!   than one the program reads there stays;
//! - a view of the heap another row of which is read where the loop is
//!   entered: the descriptor is then a constant buffer view, whose size bounds
//!   its reads. A heap slot read only where the loop may skip may hold another
//!   kind of descriptor there, and its row stays.
//! A row of such a view reads the same in every lane and on every pass; the
//! read only runs where it did not before.

use super::{Bin, Effect, Module, Op, Term, V, for_each_operand, signed, successors};
use crate::emit::bitcode::Const;
use crate::emit::shader::{ROOT_CBV_SPACE, USER_DATA_SPACE};

/// The root constant buffer views ([`Module::root_cbv`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RootCbv {
    /// The user data: root constants, as many dwords as the program reads.
    UserData,
    /// A root descriptor: an address, with no bounds.
    Descriptor,
}

/// A constant buffer view read where a loop is entered.
#[derive(Clone, Copy, Debug)]
struct ReadView {
    h: V,
    /// The furthest constant row read of it there, if one is.
    top: Option<u64>,
}

/// The calls that compute from their operands alone and cannot fail or read
/// out of bounds, by the start of their name past `dx.op.`.
const SPECULATABLE: &[&str] = &[
    "unary.",
    "binary.",
    "tertiary.",
    "quaternary.",
    "unaryBits.",
    "dot2.",
    "dot3.",
    "dot4.",
    "makeDouble.",
    "splitDouble.",
    "legacyF32ToF16",
    "legacyF16ToF32",
    "isSpecialFloat.",
    "threadId.",
    "groupId.",
    "threadIdInGroup.",
    "flattenedThreadIdInGroup.",
];

/// At most this many instructions move out of one loop in one pass over it
/// (what lives across the loop costs registers).
const MAX_PER_LOOP: usize = 64;

/// Whether constant buffer rows at constant indices move out of a loop from
/// blocks it may skip (see the module's text): `CLANCY_SHADER_LICM_CBUF`, on
/// unless `0`, `off`, `false` or `no` (any case, spaces around it left out;
/// read once). Only where [`super::LICM`] runs. A translation switch, keyed
/// only when set (`crate::LATER_SWITCHES`).
pub(super) fn licm_cbuf() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_LICM_CBUF.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| licm_cbuf_asked(std::env::var("CLANCY_SHADER_LICM_CBUF").ok().as_deref()))
}

/// A `CLANCY_SHADER_LICM_CBUF` value: off for `0`, `off`, `false` or `no`, on for
/// anything else or none.
fn licm_cbuf_asked(value: Option<&str>) -> bool {
    !value.is_some_and(|v| ["0", "off", "false", "no"].iter().any(|w| v.trim().eq_ignore_ascii_case(w)))
}

#[cfg(test)]
thread_local! {
    /// A test's choice for [`licm_cbuf`], for its thread only.
    pub(super) static TEST_LICM_CBUF: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether block `a` dominates block `b` (`idom` of the tree; a block not
/// reached is dominated by none).
pub(super) fn dominates(idom: &[usize], a: usize, mut b: usize) -> bool {
    loop {
        if a == b {
            return true;
        }
        match idom.get(b) {
            Some(&d) if d != b && d != usize::MAX => b = d,
            _ => return false,
        }
    }
}

impl Module {
    /// Whether the call of `short` (its name past `dx.op.`) with `args` is a
    /// derivative: `unary` opcodes 83 to 86, which read the quad's other lanes.
    pub(super) fn is_derivative(&self, short: &str, args: &[V]) -> bool {
        short.starts_with("unary.")
            && args.first().and_then(|&op| self.int_k(op)).is_some_and(|(_, code)| (83..=86).contains(&code))
    }

    /// Whether the call of `short` with `args` computes from its operands
    /// alone and cannot fail ([`SPECULATABLE`], not a derivative).
    pub(super) fn is_speculatable_call(&self, short: &str, args: &[V]) -> bool {
        SPECULATABLE.iter().any(|p| short.starts_with(p)) && !self.is_derivative(short, args)
    }

    /// The handle and the row of a constant buffer row read at a constant index
    /// by `i` (`dx.op.cbufferLoadLegacy` with a constant row), if it is one.
    fn constant_row_view(&self, i: u32) -> Option<(V, u64)> {
        let Op::Call(_, args) = &self.insts[i as usize].op else { return None };
        let h = self.cbuffer_view(i)?;
        Some((h, self.int_k(*args.get(2)?)?.1))
    }

    /// The handle of a constant buffer row read by `i` (`dx.op.cbufferLoadLegacy`), if it is one.
    fn cbuffer_view(&self, i: u32) -> Option<V> {
        let Op::Call(f, args) = &self.insts[i as usize].op else { return None };
        if self.dx_name(*f).starts_with("cbufferLoadLegacy.") { args.get(1).copied() } else { None }
    }

    /// The root constant buffer view handle `h` is (made from a binding, or that
    /// annotated), if it is one: a binding of class CBV in the user data's space
    /// or the root views' ([`USER_DATA_SPACE`], [`ROOT_CBV_SPACE`]). Any other
    /// binding, or a handle from the heap, is none.
    fn root_cbv(&self, h: V) -> Option<RootCbv> {
        let V::Inst(i) = h else { return None };
        let Op::Call(f, args) = &self.insts[i as usize].op else { return None };
        match self.dx_name(*f) {
            "annotateHandle" => self.root_cbv(*args.get(1)?),
            "createHandleFromBinding" => {
                // (opcode, binding (first, last, space, class), index, non-uniform)
                let V::Const(bind) = *args.get(1)? else { return None };
                let Const::Aggregate(fields) = &self.consts[bind as usize].1 else { return None };
                let field = |n: usize| match self.consts[*fields.get(n)? as usize].1 {
                    Const::Int(x) => Some(x as u64 & 0xffff_ffff),
                    _ => None,
                };
                // class 2: a constant buffer view
                if field(3)? != 2 {
                    return None;
                }
                match u32::try_from(field(2)?).ok()? {
                    USER_DATA_SPACE => Some(RootCbv::UserData),
                    ROOT_CBV_SPACE => Some(RootCbv::Descriptor),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Whether the constant row `row` of view `h`, read in a block a loop may
    /// skip, may be read before the loop, given `views`, the views read where
    /// the loop is entered (the module's text).
    fn row_readable_at_entry(&self, h: V, row: u64, views: &[ReadView]) -> bool {
        let seen = views.iter().find(|v| v.h == h);
        match self.root_cbv(h) {
            // Root constants: the host sets as many dwords as the program reads anywhere.
            Some(RootCbv::UserData) => true,
            // A root descriptor has no bounds: only a row no further than one read
            // where the loop is entered is known to be in the title's buffer.
            Some(RootCbv::Descriptor) => seen.and_then(|v| v.top).is_some_and(|top| row <= top),
            // A view of the heap is bounded by its size: one read as a constant
            // buffer view where the loop is entered is one there.
            None => seen.is_some(),
        }
    }

    /// Whether instruction `i` may be computed before its loop (`in_header`:
    /// it is in the loop's header), its operands aside. `read_views`: with
    /// [`licm_cbuf`] on, the constant buffer views read wherever the loop is
    /// entered (the module's text), else `None`.
    fn may_hoist(
        &self,
        effects: &[Effect],
        i: u32,
        in_header: bool,
        memo: &mut [Option<bool>],
        read_views: Option<&[ReadView]>,
    ) -> bool {
        if self.class(effects, i) != Effect::Pure {
            return false;
        }
        match &self.insts[i as usize].op {
            Op::Bin(Bin::UDiv | Bin::URem, _, d) => in_header || self.int_k(*d).is_some_and(|(_, k)| k != 0),
            Op::Bin(Bin::SDiv, _, d) => {
                in_header || self.int_k(*d).is_some_and(|(bits, k)| k != 0 && signed(bits, k) != -1)
            }
            Op::Bin(..) | Op::Cast(..) | Op::Cmp(..) | Op::Select(..) | Op::Extract(..) | Op::Gep(..) => true,
            // A constant table: the index may be out of range where the read did not run.
            Op::Load(_) => in_header,
            Op::Call(f, args) => {
                let short = self.dx_name(*f);
                if short.starts_with("deriv") || short.starts_with("wave") || short.starts_with("quad") || self.is_derivative(short, args) {
                    return false;
                }
                if in_header || self.is_speculatable_call(short, args) {
                    return true;
                }
                // A constant row of a view read wherever the loop is entered.
                if let (Some(views), Some((h, row))) = (read_views, self.constant_row_view(i)) {
                    return self.row_readable_at_entry(h, row, views);
                }
                // A heap handle of an index bounded by a constant and the same in every lane of
                // the group by how it is made is the same valid handle wherever it is made, and
                // its annotation is only that handle's.
                match short {
                    "createHandleFromHeap" => args
                        .get(1)
                        .is_some_and(|&x| self.bounded_index(x) && self.group_uniform(x, memo, 16)),
                    "annotateHandle" => true,
                    _ => false,
                }
            }
            Op::Phi(_) | Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => false,
        }
    }

    /// [`super::LICM`]; whether anything moved.
    pub(super) fn licm(&mut self) -> bool {
        if self.blocks.is_empty() {
            return false;
        }
        let effects = self.effects();
        let cbuf = licm_cbuf();
        let mut changed = false;
        // One loop at a time, innermost first, each with the tree as it is
        // then (a new block before a loop changes it).
        let mut done = vec![false; self.blocks.len()];
        for _ in 0..256 {
            let tree = self.dominator_tree();
            let mut latches: Vec<Vec<usize>> = vec![Vec::new(); self.blocks.len()];
            for &b in &tree.order {
                for &s in successors(self.blocks[b].term).iter() {
                    if dominates(&tree.idom, s, b) {
                        latches[s].push(b);
                    }
                }
            }
            let mut loops: Vec<(usize, Vec<bool>)> = Vec::new();
            for (header, l) in latches.iter().enumerate() {
                if l.is_empty() || header == 0 || done.get(header).copied().unwrap_or(false) {
                    continue;
                }
                let mut in_loop = vec![false; self.blocks.len()];
                in_loop[header] = true;
                let mut work: Vec<usize> = l.iter().copied().filter(|&b| b != header).collect();
                for &b in &work {
                    in_loop[b] = true;
                }
                while let Some(b) = work.pop() {
                    for &p in &tree.preds[b] {
                        if !in_loop[p] {
                            in_loop[p] = true;
                            work.push(p);
                        }
                    }
                }
                loops.push((header, in_loop));
            }
            // Innermost first: the fewest blocks.
            let Some((header, in_loop)) =
                loops.into_iter().min_by_key(|(h, l)| (l.iter().filter(|&&x| x).count(), *h))
            else {
                break;
            };
            done[header] = true;
            changed |= self.hoist_out_of(&tree, &effects, header, &in_loop, cbuf);
            if done.len() < self.blocks.len() {
                done.resize(self.blocks.len(), false);
            }
        }
        changed
    }

    /// Moves what may move out of the loop of `header` (blocks `in_loop`);
    /// whether anything moved. `cbuf`: [`licm_cbuf`].
    fn hoist_out_of(
        &mut self,
        tree: &super::Tree,
        effects: &[Effect],
        header: usize,
        in_loop: &[bool],
        cbuf: bool,
    ) -> bool {
        // The one way in from outside.
        let outside: Vec<usize> = tree.preds[header].iter().copied().filter(|&p| !in_loop[p]).collect();
        let [entering] = outside[..] else {
            return false;
        };
        // The constant buffer views read wherever the loop is entered: in its
        // header, or in a block above it that every way into it passes.
        let read_views: Option<Vec<ReadView>> = cbuf.then(|| {
            let mut views: Vec<ReadView> = Vec::new();
            for &b in &tree.order {
                if b == header || (!in_loop[b] && dominates(&tree.idom, b, header)) {
                    for &i in &self.blocks[b].body {
                        let Some(h) = self.cbuffer_view(i) else { continue };
                        let row = self.constant_row_view(i).map(|(_, row)| row);
                        match views.iter_mut().find(|v| v.h == h) {
                            Some(v) => v.top = v.top.max(row),
                            None => views.push(ReadView { h, top: row }),
                        }
                    }
                }
            }
            views
        });
        let mut def_block = vec![usize::MAX; self.insts.len()];
        for &b in &tree.order {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                def_block[i as usize] = b;
            }
        }
        let mut moves = vec![false; self.insts.len()];
        let mut order = Vec::new();
        let mut memo = vec![None; self.insts.len()];
        for &b in &tree.order {
            if !in_loop[b] {
                continue;
            }
            for &i in &self.blocks[b].body {
                if order.len() >= MAX_PER_LOOP {
                    break;
                }
                if !self.may_hoist(effects, i, b == header, &mut memo, read_views.as_deref()) {
                    continue;
                }
                let mut invariant = true;
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Inst(o) = v {
                        let d = def_block[o as usize];
                        if d == usize::MAX || (in_loop[d] && !moves[o as usize]) {
                            invariant = false;
                        }
                    }
                });
                if invariant {
                    moves[i as usize] = true;
                    order.push(i);
                }
            }
        }
        if order.is_empty() {
            return false;
        }
        let target = match self.blocks[entering].term {
            Some(Term::Br(_)) => entering,
            Some(Term::CondBr(c, t, f)) if t != f => {
                // A block of its own on the way in.
                let ph = self.new_block();
                self.blocks[ph].term = Some(Term::Br(header));
                let (t, f) = (if t == header { ph } else { t }, if f == header { ph } else { f });
                self.blocks[entering].term = Some(Term::CondBr(c, t, f));
                for k in 0..self.blocks[header].phis.len() {
                    let p = self.blocks[header].phis[k];
                    if let Op::Phi(incoming) = &mut self.insts[p as usize].op {
                        for (_, from) in incoming {
                            if *from == entering {
                                *from = ph;
                            }
                        }
                    }
                }
                ph
            }
            _ => return false,
        };
        for b in 0..self.blocks.len() {
            if b < in_loop.len() && in_loop[b] {
                self.blocks[b].body.retain(|&i| !moves[i as usize]);
            }
        }
        self.blocks[target].body.extend(order);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;

    struct Loop {
        m: Module,
        pre: usize,
        head: usize,
        body: usize,
        /// The instructions made in the loop, by name.
        made: Vec<(&'static str, V)>,
    }

    /// `pre` (a branch into the loop or past it when `branch_in`), `head`
    /// (a counter), `body` (back to `head`), `exit`.
    fn a_loop(branch_in: bool) -> Loop {
        let mut m = Module::default();
        let i32t = m.int(32);
        let void = m.void();
        let h = m.named_struct("dx.types.Handle", vec![]);
        let i1 = m.int(1);
        let in_ty = m.func_ty(i32t, vec![i32t, i32t]);
        let st_ty = m.func_ty(void, vec![i32t, i32t]);
        let heap_ty = m.func_ty(h, vec![i32t, i32t, i1, i1]);
        let un_ty = m.func_ty(i32t, vec![i32t, i32t]);
        let main_ty = m.func_ty(void, vec![]);
        for t in [in_ty, st_ty, heap_ty, un_ty, main_ty] {
            m.ptr(t);
        }
        let input = m.function("dx.op.loadInput.i32", in_ty, Some(Attr::ReadNone), false);
        let store = m.function("dx.op.bufferStore.i32", st_ty, Some(Attr::NoUnwind), false);
        let heap = m.function("dx.op.createHandleFromHeap", heap_ty, Some(Attr::ReadNone), false);
        let unary = m.function("dx.op.unaryBits.i32", un_ty, Some(Attr::ReadNone), false);
        let wave = m.function("dx.op.waveReadLaneFirst.i32", un_ty, Some(Attr::NoUnwind), false);
        let cb = m.function("dx.op.cbufferLoadLegacy.i32", in_ty, Some(Attr::ReadOnly), false);
        let bin_ty = m.func_ty(i32t, vec![i32t, i32t, i32t]);
        m.ptr(bin_ty);
        let binary = m.function("dx.op.binary.i32", bin_ty, Some(Attr::ReadNone), false);
        m.function("main", main_ty, None, true);
        let pre = m.new_block();
        let (head, body, exit) = (m.new_block(), m.new_block(), m.new_block());
        let (zero, one, ten) = (m.i32(0), m.i32(1), m.i32(10));
        let no = m.bool(false);
        let a = m.call(pre, input, vec![zero, zero]);
        let d = m.call(pre, input, vec![one, one]);
        let row = m.call(pre, cb, vec![zero, zero]);
        if branch_in {
            let go = m.cmp(pre, pred::NE, a, zero);
            m.terminate(pre, Term::CondBr(go, head, exit));
        } else {
            m.terminate(pre, Term::Br(head));
        }
        let iv = m.phi(head, i32t);
        let head_div = m.bin(head, Bin::UDiv, a, d);
        let head_handle = m.call(head, heap, vec![zero, a, no, no]);
        let next = m.bin(head, Bin::Add, iv, one);
        let more = m.cmp(head, pred::IULT, next, ten);
        m.terminate(head, Term::CondBr(more, body, exit));
        m.set_phi(iv, vec![(zero, pre), (next, body)]);
        let sum = m.bin(body, Bin::Add, a, d);
        let bits = m.call(body, unary, vec![one, sum]);
        let body_div = m.bin(body, Bin::UDiv, a, d);
        let body_handle = m.call(body, heap, vec![zero, d, no, no]);
        let (op40, cap) = (m.i32(40), m.i32(1000));
        let bounded = m.call(body, binary, vec![op40, row, cap]);
        let uniform_handle = m.call(body, heap, vec![zero, bounded, no, no]);
        let first = m.call(body, wave, vec![one, a]);
        let uses_iv = m.bin(body, Bin::Add, iv, a);
        let all = [head_div, bits, body_div, first, uses_iv];
        let mut acc = zero;
        for v in all {
            acc = m.bin(body, Bin::Xor, acc, v);
        }
        m.call(body, store, vec![acc, zero]);
        m.terminate(body, Term::Br(head));
        let _ = (head_handle, body_handle);
        m.call(exit, store, vec![zero, zero]);
        m.terminate(exit, Term::Ret);
        let made = vec![
            ("head_div", head_div),
            ("head_handle", head_handle),
            ("sum", sum),
            ("bits", bits),
            ("body_div", body_div),
            ("body_handle", body_handle),
            ("uniform_handle", uniform_handle),
            ("first", first),
            ("uses_iv", uses_iv),
        ];
        Loop { m, pre, head, body, made }
    }

    fn block_of(m: &Module, v: V) -> Option<usize> {
        let V::Inst(i) = v else { return None };
        (0..m.blocks.len()).find(|&b| m.blocks[b].body.contains(&i))
    }

    #[test]
    fn what_cannot_change_moves_before_the_loop_and_the_rest_stays() {
        for branch_in in [false, true] {
            let mut l = a_loop(branch_in);
            assert!(l.m.licm());
            l.m.write();
            let before = if branch_in {
                // A block of its own on the way in, ending in the header.
                let ph = l.m.blocks.len() - 1;
                assert!(matches!(l.m.blocks[ph].term, Some(Term::Br(h)) if h == l.head));
                assert!(matches!(l.m.blocks[l.pre].term, Some(Term::CondBr(_, t, _)) if t == ph));
                ph
            } else {
                l.pre
            };
            let at = |name: &str| block_of(&l.m, l.made.iter().find(|(n, _)| *n == name).unwrap().1);
            // From the header: a division by a value that may be 0, a heap handle.
            assert_eq!(at("head_div"), Some(before));
            assert_eq!(at("head_handle"), Some(before));
            // From the body: arithmetic and an arithmetic call.
            assert_eq!(at("sum"), Some(before));
            assert_eq!(at("bits"), Some(before));
            // Not from the body: a division by a value that may be 0, a heap
            // handle, a wave operation, a value of the counter.
            assert_eq!(at("body_div"), Some(l.body));
            assert_eq!(at("body_handle"), Some(l.body));
            // From the body: a heap handle of a bounded group-uniform index.
            assert_eq!(at("uniform_handle"), Some(before));
            assert_eq!(at("first"), Some(l.body));
            assert_eq!(at("uses_iv"), Some(l.body));
        }
    }

    #[test]
    fn with_the_pass_off_nothing_moves() {
        let mut l = a_loop(true);
        l.m.optimise(ALL);
        let before = l.m.write();
        l.m.optimise_extra(ALL, 0);
        assert_eq!(l.m.write(), before);
        l.m.optimise_extra(ALL, LICM);
        assert_ne!(l.m.write(), before);
    }

    /// Where a row of the view is read besides the loop's guarded block.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum ReadAt {
        /// In the block that enters the loop.
        Before,
        /// In the loop's header.
        Header,
        /// In one side of a branch above the loop (a block that does not
        /// dominate the header).
        Arm,
        /// In another block of the loop than its header (its latch).
        OtherBlock,
    }

    /// What the view is.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Kind {
        /// A heap slot read from an input.
        Heap,
        /// The user data's root constants.
        UserData,
        /// A root descriptor.
        RootCbv,
        /// A binding of another class (an SRV) in the root views' space.
        OtherBinding,
    }

    /// The row of the view the guarded block reads at a constant index.
    const GUARDED_ROW: u32 = 3;

    struct Guarded {
        m: Module,
        /// The block that enters the loop.
        entry: usize,
        guarded: usize,
        /// A row at [`GUARDED_ROW`], read in `guarded`.
        row: V,
        /// A row at the loop's counter, read in `guarded`.
        moving: V,
    }

    /// `pre` (the view of `kind`; to `arm` or `join` where an input is not 0
    /// when a read is at [`ReadAt::Arm`], else to `head`), `arm` and `join`
    /// (then to `head`), `head` (a counter; to `guarded` where an input is not
    /// 0, else to `latch`), `guarded` (a row at [`GUARDED_ROW`] and one at the
    /// counter, stored), `latch` (back to `head`, or `exit`). `reads`: further
    /// rows of the view read, each stored where it is read.
    fn a_guarded_loop(kind: Kind, reads: &[(ReadAt, u32)]) -> Guarded {
        let mut m = Module::default();
        let i32t = m.int(32);
        let void = m.void();
        let h = m.named_struct("dx.types.Handle", vec![]);
        let i1 = m.int(1);
        let i8t = m.int(8);
        let bind_t = m.named_struct("dx.types.ResBind", vec![i32t, i32t, i32t, i8t]);
        let in_ty = m.func_ty(i32t, vec![i32t, i32t]);
        let st_ty = m.func_ty(void, vec![i32t, i32t]);
        let heap_ty = m.func_ty(h, vec![i32t, i32t, i1, i1]);
        let bind_ty = m.func_ty(h, vec![i32t, bind_t, i32t, i1]);
        let ann_ty = m.func_ty(h, vec![i32t, h, i32t]);
        let cb_ty = m.func_ty(i32t, vec![i32t, h, i32t]);
        let main_ty = m.func_ty(void, vec![]);
        for t in [in_ty, st_ty, heap_ty, bind_ty, ann_ty, cb_ty, main_ty] {
            m.ptr(t);
        }
        let input = m.function("dx.op.loadInput.i32", in_ty, Some(Attr::ReadNone), false);
        let store = m.function("dx.op.bufferStore.i32", st_ty, Some(Attr::NoUnwind), false);
        let heap = m.function("dx.op.createHandleFromHeap", heap_ty, Some(Attr::ReadNone), false);
        let bind = m.function("dx.op.createHandleFromBinding", bind_ty, Some(Attr::ReadNone), false);
        let ann = m.function("dx.op.annotateHandle", ann_ty, Some(Attr::ReadNone), false);
        let cb = m.function("dx.op.cbufferLoadLegacy.i32", cb_ty, Some(Attr::ReadOnly), false);
        m.function("main", main_ty, None, true);
        let pre = m.new_block();
        let with_arm = reads.iter().any(|r| r.0 == ReadAt::Arm);
        let (arm, join) = if with_arm { (m.new_block(), m.new_block()) } else { (pre, pre) };
        let (head, guarded, latch, exit) = (m.new_block(), m.new_block(), m.new_block(), m.new_block());
        let (zero, one, four) = (m.i32(0), m.i32(1), m.i32(4));
        let (k59, k216, k217, k218) = (m.i32(59), m.i32(216), m.i32(217), m.i32(218));
        let no = m.bool(false);
        let slot = m.call(pre, input, vec![zero, zero]);
        let take = m.call(pre, input, vec![one, zero]);
        let binding = |m: &mut Module, space: u32, class: u8| {
            let fields = [m.i32(0), m.i32(0), m.i32(space), m.i8(class)];
            m.aggregate(bind_t, &fields)
        };
        let made = match kind {
            Kind::Heap => m.call(pre, heap, vec![k218, slot, no, no]),
            Kind::UserData => {
                let b = binding(&mut m, super::USER_DATA_SPACE, 2);
                m.call(pre, bind, vec![k217, b, zero, no])
            }
            Kind::RootCbv => {
                let b = binding(&mut m, super::ROOT_CBV_SPACE, 2);
                m.call(pre, bind, vec![k217, b, zero, no])
            }
            Kind::OtherBinding => {
                let b = binding(&mut m, super::ROOT_CBV_SPACE, 0);
                m.call(pre, bind, vec![k217, b, zero, no])
            }
        };
        let view = m.call(pre, ann, vec![k216, made, zero]);
        let read_in = |m: &mut Module, block: usize, at: ReadAt| {
            for &(_, r) in reads.iter().filter(|r| r.0 == at) {
                let r = m.i32(r);
                let x = m.call(block, cb, vec![k59, view, r]);
                m.call(block, store, vec![zero, x]);
            }
        };
        read_in(&mut m, pre, ReadAt::Before);
        if with_arm {
            let side = m.cmp(pre, pred::NE, slot, zero);
            m.terminate(pre, Term::CondBr(side, arm, join));
            read_in(&mut m, arm, ReadAt::Arm);
            m.terminate(arm, Term::Br(join));
        }
        m.terminate(join, Term::Br(head));
        let idx = m.phi(head, i32t);
        read_in(&mut m, head, ReadAt::Header);
        let go = m.cmp(head, pred::NE, take, zero);
        m.terminate(head, Term::CondBr(go, guarded, latch));
        let k = m.i32(GUARDED_ROW);
        let row = m.call(guarded, cb, vec![k59, view, k]);
        let moving = m.call(guarded, cb, vec![k59, view, idx]);
        let sum = m.bin(guarded, Bin::Add, row, moving);
        m.call(guarded, store, vec![idx, sum]);
        m.terminate(guarded, Term::Br(latch));
        read_in(&mut m, latch, ReadAt::OtherBlock);
        let next = m.bin(latch, Bin::Add, idx, one);
        let more = m.cmp(latch, pred::IULT, next, four);
        m.terminate(latch, Term::CondBr(more, head, exit));
        m.set_phi(idx, vec![(zero, join), (next, latch)]);
        m.call(exit, store, vec![zero, zero]);
        m.terminate(exit, Term::Ret);
        Guarded { m, entry: join, guarded, row, moving }
    }

    /// [`a_guarded_loop`] after the pass with [`super::licm_cbuf`] at `cbuf`.
    fn after_licm(kind: Kind, reads: &[(ReadAt, u32)], cbuf: bool) -> Guarded {
        let mut g = a_guarded_loop(kind, reads);
        super::TEST_LICM_CBUF.set(Some(cbuf));
        g.m.licm();
        super::TEST_LICM_CBUF.set(None);
        g.m.write();
        g
    }

    /// The cases where the guarded row moves.
    const MOVES: &[(Kind, &[(ReadAt, u32)])] = &[
        // A heap view read where the loop is entered (any row).
        (Kind::Heap, &[(ReadAt::Before, 0)]),
        (Kind::Heap, &[(ReadAt::Header, 9)]),
        // Root constants.
        (Kind::UserData, &[]),
        // A root descriptor with a row at least as far read where the loop is entered.
        (Kind::RootCbv, &[(ReadAt::Before, GUARDED_ROW)]),
        (Kind::RootCbv, &[(ReadAt::Before, 1), (ReadAt::Header, 5)]),
    ];

    #[test]
    fn a_constant_row_of_a_view_read_where_the_loop_is_entered_moves_from_a_block_it_may_skip() {
        for &(kind, reads) in MOVES {
            let g = after_licm(kind, reads, true);
            assert_eq!(block_of(&g.m, g.row), Some(g.entry), "{kind:?} {reads:?}");
            // A row at the counter changes on every pass.
            assert_eq!(block_of(&g.m, g.moving), Some(g.guarded));
        }
    }

    #[test]
    fn a_constant_row_not_known_readable_where_the_loop_is_entered_stays() {
        let stays: &[(Kind, &[(ReadAt, u32)])] = &[
            // A heap slot read only in the block the loop may skip: the descriptor
            // there may be no constant buffer view where the block does not run.
            (Kind::Heap, &[]),
            // Read in one side of a branch above the loop only: not on every way in.
            (Kind::Heap, &[(ReadAt::Arm, 0)]),
            // Read in another block of the loop, which a pass may skip too.
            (Kind::Heap, &[(ReadAt::OtherBlock, 0)]),
            // A root descriptor: no row read where the loop is entered, or only a
            // nearer one (the title's buffer may end before the guarded row).
            (Kind::RootCbv, &[]),
            (Kind::RootCbv, &[(ReadAt::Before, GUARDED_ROW - 1)]),
            (Kind::RootCbv, &[(ReadAt::Arm, 7)]),
            (Kind::RootCbv, &[(ReadAt::OtherBlock, 7)]),
            // A binding of another class is no root constant buffer view.
            (Kind::OtherBinding, &[]),
        ];
        // Every case that moved, at once.
        let moved: Vec<String> = stays
            .iter()
            .filter(|&&(kind, reads)| {
                let g = after_licm(kind, reads, true);
                block_of(&g.m, g.row) != Some(g.guarded)
            })
            .map(|(kind, reads)| format!("{kind:?} {reads:?}"))
            .collect();
        assert!(moved.is_empty(), "moved: {moved:?}");
        // With the switch off, none of the rows that move otherwise does.
        for &(kind, reads) in MOVES {
            let g = after_licm(kind, reads, false);
            assert_eq!(block_of(&g.m, g.row), Some(g.guarded), "off: {kind:?} {reads:?}");
        }
    }

    #[test]
    fn the_cbuf_switch_is_on_unless_said_off() {
        assert!(super::licm_cbuf_asked(None));
        assert!(super::licm_cbuf_asked(Some("1")) && super::licm_cbuf_asked(Some("")));
        for off in ["0", " off ", "FALSE", "no"] {
            assert!(!super::licm_cbuf_asked(Some(off)), "{off}");
        }
    }
}
