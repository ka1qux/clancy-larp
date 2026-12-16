//! Exact DXIL compiler passes ported from `s_revictory` / `PalmVIDev`:
//! - [`super::opt::DOM_LOADS`]: cross-block dominated SRV load reuse and `RayQuery` state-read CSE.
//! - [`super::opt::EXTRA`]: guarded-select narrowing, LICM, LCA heap-handle hoisting,
//!   uniform-wave `waveReadLaneFirst` / `nonUniformIndex` folding, and invariant wave waterfall collapse.

use std::collections::{HashMap, HashSet};

use super::opt::{Effect, Tree, effect, map_operands, resolve, signed};
use super::{
    Attr, Bin, Const, Func, FxHashMap, Inst, Module, Op, Term, Ty, TypeDef, V, for_each_operand,
    pred, successors,
};
use crate::emit::shader::{ROOT_CBV_SPACE, SLOT_SHIFTS, SLOT_STRIDES, SLOT_TABLES};

/// Host-populated read-only root SRV tables in `ROOT_CBV_SPACE`.
const HOST_TABLE_SPACE: u64 = ROOT_CBV_SPACE as u64;
const HOST_TABLE_SLOTS: [u64; 3] = [SLOT_TABLES as u64, SLOT_SHIFTS as u64, SLOT_STRIDES as u64];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PtrRoot {
    ConstGlobal(u32),
    PrivateGlobal(u32),
    SharedGlobal(u32),
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum PtrPath {
    Const(Ty, Vec<u64>),
    Dynamic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteKind {
    OutputOnly,
    ResourceMemory,
    Barrier,
    All,
}

fn write_kind(f: &Func) -> WriteKind {
    let name = f.name.strip_prefix("dx.op.").unwrap_or(&f.name);
    if name == "barrier" {
        WriteKind::Barrier
    } else if name.starts_with("storeOutput")
        || name.starts_with("storeVertexOutput")
        || name.starts_with("storePrimitiveOutput")
        || matches!(
            name,
            "emitIndices" | "setMeshOutputCounts" | "emitStream" | "cutStream"
        )
    {
        WriteKind::OutputOnly
    } else if name.starts_with("bufferStore")
        || name.starts_with("rawBufferStore")
        || name.starts_with("textureStore")
        || name.starts_with("atomicBinOp")
        || name.starts_with("atomicCompareExchange")
    {
        WriteKind::ResourceMemory
    } else {
        WriteKind::All
    }
}

struct NaturalLoop {
    header: usize,
    in_loop: Vec<bool>,
    size: usize,
}

/// Structural key for cross-block dominated reads (`DOM_LOADS`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum DomKey {
    BufferRead(usize, u32, Vec<V>),
    RayQueryRead(usize, u32, Vec<V>),
}

/// Structural key for LCA heap-handle hoisting (`hoist_heap_handles`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum HoistKey {
    Bin(u8, u8, V, V),
    Cast(u8, Ty, V),
    Cmp(u8, V, V),
    Select(V, V, V),
    Extract(V, u32),
    Call(u32, Vec<V>, Option<V>),
}

/// Canonical `dx.op.annotateHandle` `ResourceProperties` operand for a `createHandleFromHeap`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HandleAnnot {
    None,
    One(V),
    Conflict,
}

impl Module {
    fn hoist_key(&self, i: u32, handle_props: Option<V>) -> Option<HoistKey> {
        let inst = &self.insts[i as usize];
        Some(match &inst.op {
            Op::Bin(op, a, b) => {
                let (a, b) = if matches!(op, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
                    && *a > *b
                {
                    (*b, *a)
                } else {
                    (*a, *b)
                };
                HoistKey::Bin(*op as u8, 0, a, b)
            }
            Op::Cast(op, v) => HoistKey::Cast(*op as u8, inst.ty, *v),
            Op::Cmp(p, a, b) => HoistKey::Cmp(*p, *a, *b),
            Op::Select(c, t, f) => HoistKey::Select(*c, *t, *f),
            Op::Extract(a, n) => HoistKey::Extract(*a, *n),
            Op::Call(f, _) if self.funcs[*f as usize].name == "dx.op.getDimensions" => return None,
            Op::Call(f, args) => HoistKey::Call(*f, args.clone(), handle_props),
            _ => return None,
        })
    }

    /// Whether instruction `i` can modify or synchronize global buffer memory
    /// (potentially aliasing a read-only buffer SRV).
    pub(super) fn is_global_buffer_write(&self, effects: &[Effect], i: u32) -> bool {
        if self.class(effects, i) != Effect::Writes {
            return false;
        }
        match &self.insts[i as usize].op {
            Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => false,
            Op::Call(f, args) => {
                let name = self.funcs[*f as usize].name.as_str();
                let short = name.strip_prefix("dx.op.").unwrap_or(name);
                if short.starts_with("storeOutput")
                    || short.starts_with("storePatchConstant")
                    || short.starts_with("storeVertexOutput")
                    || short.starts_with("storePrimitiveOutput")
                    || short.starts_with("setMeshOutputCounts")
                    || short.starts_with("emitStream")
                    || short.starts_with("cutStream")
                    || short.starts_with("discard")
                    || short.starts_with("textureStore")
                    || short.starts_with("rayQuery_")
                    || short == "allocateRayQuery"
                {
                    return false;
                }
                if short == "barrier" {
                    // DXIL barrier mode bit 2 = UAV_FENCE_GLOBAL, bit 4 = UAV_FENCE_THREAD_GROUP;
                    // bit 1 = SYNC_THREAD_GROUP, bit 8 = TGSM_FENCE.
                    return args.get(1).and_then(|v| self.int_k(*v)).is_none_or(|(_, m)| m & 6 != 0);
                }
                true
            }
            _ => true,
        }
    }

    /// Global-buffer-only memory regions for read-only buffer SRVs (`kind 10/11/12`).
    pub(super) fn srv_memory_regions(&self, tree: &Tree, effects: &[Effect]) -> Vec<usize> {
        let n = self.blocks.len();
        let any_global = tree
            .order
            .iter()
            .any(|&b| self.blocks[b].body.iter().any(|&i| self.is_global_buffer_write(effects, i)));
        if !any_global {
            return vec![0; n];
        }
        let mut entry: Vec<_> = (0..n).collect();
        let mut exit = vec![None; n];
        for &b in &tree.order {
            if let Some((&p, rest)) = tree.preds[b].split_first()
                && let Some(region) = exit[p]
                && rest.iter().all(|&p| exit[p] == Some(region))
            {
                entry[b] = region;
            }
            exit[b] = Some(
                self.blocks[b]
                    .body
                    .iter()
                    .rev()
                    .find(|&&i| self.is_global_buffer_write(effects, i))
                    .map_or(entry[b], |&i| n + i as usize),
            );
        }
        entry
    }

    /// Whether instruction `i` mutates per-lane `RayQuery` handle state.
    pub(super) fn is_rayquery_mutator(&self, i: u32) -> bool {
        let Op::Call(f, _) = &self.insts[i as usize].op else {
            return false;
        };
        matches!(
            self.funcs[*f as usize].name.as_str(),
            "dx.op.rayQuery_TraceRayInline"
                | "dx.op.rayQuery_Proceed.i1"
                | "dx.op.rayQuery_Abort"
                | "dx.op.rayQuery_CommitNonOpaqueTriangleHit"
                | "dx.op.rayQuery_CommitProceduralPrimitiveHit"
        )
    }

    /// Whether instruction `i` is a side-effect-free `RayQuery` state read.
    pub(super) fn rayquery_state_read(&self, i: u32) -> Option<(u32, &[V])> {
        let Op::Call(f, args) = &self.insts[i as usize].op else {
            return None;
        };
        let name = self.funcs[*f as usize].name.as_str();
        (name.starts_with("dx.op.rayQuery_StateScalar.")
            || name.starts_with("dx.op.rayQuery_StateVector.")
            || name.starts_with("dx.op.rayQuery_StateMatrix."))
            .then_some((*f, args.as_slice()))
    }

    /// Per-block `RayQuery` state regions for dominator-tree CSE.
    pub(super) fn rayquery_regions(&self, tree: &Tree) -> Option<Vec<usize>> {
        let any_rq = tree
            .order
            .iter()
            .any(|&b| self.blocks[b].body.iter().any(|&i| self.rayquery_state_read(i).is_some()));
        if !any_rq {
            return None;
        }
        let n = self.blocks.len();
        let mut entry: Vec<_> = (0..n).collect();
        let mut exit = vec![None; n];
        for &b in &tree.order {
            if let Some((&p, rest)) = tree.preds[b].split_first()
                && let Some(region) = exit[p]
                && rest.iter().all(|&p| exit[p] == Some(region))
            {
                entry[b] = region;
            }
            exit[b] = Some(
                self.blocks[b]
                    .body
                    .iter()
                    .rev()
                    .find(|&&i| self.is_rayquery_mutator(i))
                    .map_or(entry[b], |&i| n + i as usize),
            );
        }
        Some(entry)
    }

    /// For a raw-buffer SRV `dx.op.rawBufferLoad.*` (`ResourceProperties` kind 11),
    /// returns `(func, args, source_handle)` from `annotateHandle`.
    fn raw_srv_load(&self, i: u32) -> Option<(u32, &[V], V)> {
        let Op::Call(f, args) = &self.insts[i as usize].op else {
            return None;
        };
        if !self.funcs[*f as usize].name.starts_with("dx.op.rawBufferLoad.") {
            return None;
        }
        let V::Inst(handle) = *args.get(1)? else {
            return None;
        };
        let Op::Call(annotate, a) = &self.insts[handle as usize].op else {
            return None;
        };
        if self.funcs[*annotate as usize].name != "dx.op.annotateHandle" {
            return None;
        }
        let V::Const(props) = *a.get(2)? else {
            return None;
        };
        let Const::Aggregate(words) = &self.consts[props as usize].1 else {
            return None;
        };
        let src = *a.get(1)?;
        (self.int_k(V::Const(*words.first()?)) == Some((32, 11)))
            .then_some((*f, args.as_slice(), src))
    }

    /// Host-populated read-only root SRV tables (`SLOT_TABLES`, `SLOT_SHIFTS`, `SLOT_STRIDES`).
    fn is_host_table_read(&self, i: u32) -> bool {
        let Some((_, _, V::Inst(create))) = self.raw_srv_load(i) else {
            return false;
        };
        let Op::Call(f, args) = &self.insts[create as usize].op else {
            return false;
        };
        if self.funcs[*f as usize].name != "dx.op.createHandleFromBinding" {
            return false;
        }
        let Some(V::Const(bind)) = args.get(1) else {
            return false;
        };
        let Const::Aggregate(fields) = &self.consts[*bind as usize].1 else {
            return false;
        };
        let [lower, upper, space, kind] = fields.as_slice() else {
            return false;
        };
        let Some((32, slot)) = self.int_k(V::Const(*lower)) else {
            return false;
        };
        self.int_k(V::Const(*upper)) == Some((32, slot))
            && self.int_k(V::Const(*space)) == Some((32, HOST_TABLE_SPACE))
            && self.int_k(V::Const(*kind)) == Some((8, 0))
            && HOST_TABLE_SLOTS.contains(&slot)
    }

    pub(super) fn raw_srv_key(&self, i: u32, region: usize) -> Option<DomKey> {
        let Op::Call(f, args) = &self.insts[i as usize].op else {
            return None;
        };
        let fname = self.funcs[*f as usize].name.as_str();
        let is_raw = fname.starts_with("dx.op.rawBufferLoad.");
        let is_typed = !is_raw && fname.starts_with("dx.op.bufferLoad.");
        if !is_raw && !is_typed {
            return None;
        }
        let V::Inst(handle) = *args.get(1)? else {
            return None;
        };
        let Op::Call(annotate, a) = &self.insts[handle as usize].op else {
            return None;
        };
        if self.funcs[*annotate as usize].name != "dx.op.annotateHandle" {
            return None;
        }
        let V::Const(props) = *a.get(2)? else {
            return None;
        };
        let Const::Aggregate(words) = &self.consts[props as usize].1 else {
            return None;
        };
        // Read-only SRVs with no UAV/coherent/ROV flags:
        // RawBuffer SRV (kind 11), StructuredBuffer SRV (kind 12), TypedBuffer SRV (kind 10).
        let kind = self.int_k(V::Const(*words.first()?));
        let ok = if is_raw {
            matches!(kind, Some((32, 11 | 12)))
        } else {
            kind == Some((32, 10))
        };
        ok.then(|| DomKey::BufferRead(region, *f, args.clone()))
    }

    pub(super) fn dominates(idom: &[usize], a: usize, b: usize) -> bool {
        if a >= idom.len() || b >= idom.len() || idom[a] == usize::MAX || idom[b] == usize::MAX {
            return false;
        }
        let mut cur = b;
        loop {
            if cur == a {
                return true;
            }
            let p = idom[cur];
            if p == cur || p == usize::MAX {
                return false;
            }
            cur = p;
        }
    }

    pub(super) fn is_unary_deriv(consts: &[(Ty, Const)], name: &str, args: &[V]) -> bool {
        let base = name.split('.').next().unwrap_or(name);
        base == "unary"
            && matches!(
                args.first(),
                Some(V::Const(c))
                    if matches!(consts.get(*c as usize), Some((_, Const::Int(op))) if (83..=86).contains(op))
            )
    }

    pub(super) fn is_speculatable_pure_call(
        consts: &[(Ty, Const)],
        name: &str,
        args: &[V],
    ) -> bool {
        if Self::is_unary_deriv(consts, name, args) {
            return false;
        }
        let base = name.split('.').next().unwrap_or(name);
        matches!(
            base,
            "unary"
                | "unaryBits"
                | "binary"
                | "tertiary"
                | "quaternary"
                | "isSpecialFloat"
                | "legacyF16ToF32"
                | "legacyF32ToF16"
                | "makeDouble"
                | "splitDouble"
                | "dot2"
                | "dot3"
                | "dot4"
        )
    }

    fn is_scalar_ty(&self, ty: Ty) -> bool {
        matches!(
            self.types[ty.0 as usize],
            TypeDef::Int(_) | TypeDef::Half | TypeDef::Float | TypeDef::Double | TypeDef::Ptr(..)
        )
    }

    fn trace_ptr(&self, mut v: V, escaped: &[bool]) -> (PtrRoot, PtrPath) {
        let mut hops: Vec<(Ty, Ty, Vec<V>)> = Vec::new();
        for _ in 0..=self.insts.len() {
            match v {
                V::Global(g) => {
                    let global = &self.globals[g as usize];
                    let root = if global.init.is_some() {
                        PtrRoot::ConstGlobal(g)
                    } else if escaped.get(g as usize).copied().unwrap_or(true) {
                        PtrRoot::Unknown
                    } else if global.space == 0 {
                        PtrRoot::PrivateGlobal(g)
                    } else if global.space == 3 {
                        PtrRoot::SharedGlobal(g)
                    } else {
                        PtrRoot::Unknown
                    };
                    let mut cur_ty = global.ty;
                    let g_space = global.space;
                    let mut path: Vec<u64> = Vec::new();
                    let mut parent_array_len: Option<u32> = None;
                    for (gep_ty, res_ty, idx) in hops.into_iter().rev() {
                        if gep_ty != cur_ty || idx.is_empty() {
                            return (root, PtrPath::Dynamic);
                        }
                        let mut consts = Vec::with_capacity(idx.len());
                        for ix in idx {
                            let Some((bits, k)) = self.int_k(ix) else {
                                return (root, PtrPath::Dynamic);
                            };
                            if bits == 0 {
                                return (root, PtrPath::Dynamic);
                            }
                            consts.push(signed(bits, k));
                        }
                        let s0 = consts[0];
                        if s0 != 0 {
                            let (Some(len), Some(last)) = (parent_array_len, path.last_mut())
                            else {
                                return (root, PtrPath::Dynamic);
                            };
                            let next = i128::from(*last) + i128::from(s0);
                            if next < 0 || next >= i128::from(len) {
                                return (root, PtrPath::Dynamic);
                            }
                            *last = next as u64;
                        }
                        for &s in &consts[1..] {
                            if s < 0 {
                                return (root, PtrPath::Dynamic);
                            }
                            match &self.types[cur_ty.0 as usize] {
                                TypeDef::Array(len, elem) if (s as u64) < u64::from(*len) => {
                                    path.push(s as u64);
                                    parent_array_len = Some(*len);
                                    cur_ty = *elem;
                                }
                                TypeDef::Struct(_, fields) if (s as u64) < fields.len() as u64 => {
                                    path.push(s as u64);
                                    parent_array_len = None;
                                    cur_ty = fields[s as usize];
                                }
                                _ => return (root, PtrPath::Dynamic),
                            }
                        }
                        if !matches!(
                            self.types[res_ty.0 as usize],
                            TypeDef::Ptr(pt, sp) if pt == cur_ty && sp == g_space
                        ) {
                            return (root, PtrPath::Dynamic);
                        }
                    }
                    if !self.is_scalar_ty(cur_ty) {
                        return (root, PtrPath::Dynamic);
                    }
                    return (root, PtrPath::Const(cur_ty, path));
                }
                V::Inst(id) => {
                    let inst = &self.insts[id as usize];
                    let Op::Gep(gep_ty, base, idx) = &inst.op else {
                        return (PtrRoot::Unknown, PtrPath::Dynamic);
                    };
                    hops.push((*gep_ty, inst.ty, idx.clone()));
                    v = *base;
                }
                _ => return (PtrRoot::Unknown, PtrPath::Dynamic),
            }
        }
        (PtrRoot::Unknown, PtrPath::Dynamic)
    }

    fn is_in_bounds_const_global_ptr(&self, p: V, val_ty: Ty) -> bool {
        matches!(
            self.trace_ptr(p, &[]),
            (PtrRoot::ConstGlobal(_), PtrPath::Const(leaf_ty, _)) if leaf_ty == val_ty
        )
    }

    fn can_hoist(&self, effects: &[Effect], i: u32, guaranteed: bool) -> bool {
        match &self.insts[i as usize].op {
            Op::Bin(Bin::UDiv | Bin::SDiv | Bin::URem, ..)
                if !matches!(self.types[self.insts[i as usize].ty.0 as usize], TypeDef::Int(_)) =>
            {
                true // fdiv/frem never trap
            }
            Op::Bin(Bin::UDiv | Bin::URem, _, rhs) => {
                self.int_k(*rhs).is_some_and(|(_, k)| k != 0)
            }
            Op::Bin(Bin::SDiv, _, rhs) => self
                .int_k(*rhs)
                .is_some_and(|(bits, k)| k != 0 && signed(bits, k) != -1),
            Op::Bin(..)
            | Op::Cast(..)
            | Op::Cmp(..)
            | Op::Select(..)
            | Op::Extract(..)
            | Op::Gep(..) => true,
            Op::Load(p) => {
                self.class(effects, i) == Effect::Pure
                    && (guaranteed
                        || self.is_in_bounds_const_global_ptr(*p, self.insts[i as usize].ty))
            }
            Op::Call(f, args) => {
                if effects[*f as usize] != Effect::Pure {
                    return false;
                }
                let name = self.funcs[*f as usize].name.as_str();
                let short = name.strip_prefix("dx.op.").unwrap_or(name);
                if short.starts_with("deriv")
                    || Self::is_unary_deriv(&self.consts, short, args)
                    || short.starts_with("wave")
                    || short.starts_with("quad")
                    || name == "dx.op.getDimensions"
                {
                    return false;
                }
                if name == "dx.op.createHandleFromHeap" {
                    let non_uniform = args
                        .get(3)
                        .is_some_and(|&v| self.int_k(v) == Some((1, 1)));
                    if non_uniform {
                        return false;
                    }
                    return guaranteed;
                }
                if guaranteed {
                    return true;
                }
                Self::is_speculatable_pure_call(&self.consts, short, args)
            }
            Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) | Op::Phi(_) => false,
        }
    }

    fn operands_invariant(
        &self,
        i: u32,
        in_loop: &[bool],
        def_block: &[usize],
        idom: &[usize],
        dom_target: usize,
    ) -> bool {
        let mut ok = true;
        for_each_operand(&self.insts[i as usize].op, |v| {
            if let V::Inst(op) = v {
                let b = def_block[op as usize];
                if b == usize::MAX || in_loop[b] || !Self::dominates(idom, b, dom_target) {
                    ok = false;
                }
            }
        });
        ok
    }

    fn split_preheader(
        &mut self,
        entry_pred: usize,
        header: usize,
        tree: &mut Tree,
        loops: &mut [NaturalLoop],
        cur_idx: usize,
    ) -> usize {
        let ph = self.new_block();
        self.blocks[ph].term = Some(Term::Br(header));
        match self.blocks[entry_pred].term {
            Some(Term::CondBr(c, t, f)) => {
                let t = if t == header { ph } else { t };
                let f = if f == header { ph } else { f };
                self.blocks[entry_pred].term = Some(Term::CondBr(c, t, f));
            }
            _ => unreachable!("split_preheader called on non-CondBr predecessor"),
        }
        for n in 0..self.blocks[header].phis.len() {
            let p = self.blocks[header].phis[n];
            if let Op::Phi(incoming) = &mut self.insts[p as usize].op {
                for (_, from) in incoming {
                    if *from == entry_pred {
                        *from = ph;
                    }
                }
            }
        }
        tree.idom.push(entry_pred);
        tree.idom[header] = ph;
        tree.preds.push(vec![entry_pred]);
        for p in &mut tree.preds[header] {
            if *p == entry_pred {
                *p = ph;
            }
        }
        tree.children.push(vec![header]);
        for c in &mut tree.children[entry_pred] {
            if *c == header {
                *c = ph;
            }
        }
        if let Some(pos) = tree.order.iter().position(|&b| b == header) {
            tree.order.insert(pos, ph);
        }
        for (k, lp) in loops.iter_mut().enumerate() {
            let in_outer = k != cur_idx && lp.in_loop[entry_pred] && lp.in_loop[header];
            lp.in_loop.push(in_outer);
            if in_outer {
                lp.size += 1;
            }
        }
        ph
    }

    fn is_hoistable_const_raw_srv_load(&self, idx: u32) -> bool {
        let Some((_, args, _)) = self.raw_srv_load(idx) else {
            return false;
        };
        args.get(2).is_some_and(|&off| self.int_k(off).is_some())
    }

    /// Hoists pure loop-invariant instructions (and guaranteed-path constant-offset read-only
    /// SRV loads when `hoist_raw_srv` is set and the loop has no buffer writes/barriers, plus
    /// host table reads) into the loop's preheader, synthesizing one via `split_preheader`
    /// when the unique outside entry is a conditional branch.
    pub(super) fn hoist_loop_invariant(&mut self, effects: &[Effect], hoist_raw_srv: bool) -> bool {
        if self.blocks.is_empty() {
            return false;
        }
        let mut tree = self.dominator_tree();
        let mut latches_by_header: HashMap<usize, Vec<usize>> = HashMap::new();
        for &b in &tree.order {
            for &s in successors(self.blocks[b].term).iter() {
                if Self::dominates(&tree.idom, s, b) {
                    latches_by_header.entry(s).or_default().push(b);
                }
            }
        }
        if latches_by_header.is_empty() {
            return false;
        }
        let n_blocks = self.blocks.len();
        let mut loops: Vec<NaturalLoop> = Vec::with_capacity(latches_by_header.len());
        for (header, latches) in latches_by_header {
            if header == 0 {
                continue;
            }
            let mut in_loop = vec![false; n_blocks];
            in_loop[header] = true;
            let mut work = Vec::new();
            for latch in latches {
                if !in_loop[latch] {
                    in_loop[latch] = true;
                    work.push(latch);
                }
            }
            while let Some(b) = work.pop() {
                for &p in &tree.preds[b] {
                    if !in_loop[p] {
                        in_loop[p] = true;
                        work.push(p);
                    }
                }
            }
            let size = in_loop.iter().filter(|&&x| x).count();
            loops.push(NaturalLoop {
                header,
                in_loop,
                size,
            });
        }
        loops.sort_by_key(|l| (l.size, l.header));

        let mut def_block = vec![usize::MAX; self.insts.len()];
        for &b in &tree.order {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                def_block[i as usize] = b;
            }
        }

        let mut any_changed = false;
        for idx in 0..loops.len() {
            let header = loops[idx].header;
            let outside_preds: Vec<usize> = tree.preds[header]
                .iter()
                .copied()
                .filter(|&p| !loops[idx].in_loop[p])
                .collect();
            if outside_preds.len() != 1 {
                continue;
            }
            let entry_pred = outside_preds[0];
            let mut preheader = match self.blocks[entry_pred].term {
                Some(Term::Br(t)) if t == header => Some(entry_pred),
                Some(Term::CondBr(_, t, f)) if (t == header) != (f == header) => None,
                _ => continue,
            };

            let mut guaranteed_blocks = vec![false; self.blocks.len()];
            let mut cur = header;
            loop {
                if guaranteed_blocks[cur] {
                    break;
                }
                guaranteed_blocks[cur] = true;
                let has_barrier_exit = self.blocks[cur].body.iter().any(|&inst_id| {
                    matches!(self.insts[inst_id as usize].op, Op::Call(f, _)
                        if effects[f as usize] == Effect::Writes
                            && write_kind(&self.funcs[f as usize]) == WriteKind::All)
                });
                if has_barrier_exit {
                    break;
                }
                match self.blocks[cur].term {
                    Some(Term::Br(next))
                        if loops[idx].in_loop[next]
                            && next != header
                            && tree.preds[next].len() == 1
                            && tree.preds[next][0] == cur =>
                    {
                        cur = next;
                    }
                    _ => break,
                }
            }
            let loop_blocks: Vec<usize> = tree
                .order
                .iter()
                .copied()
                .filter(|&b| loops[idx].in_loop[b])
                .collect();
            let loop_no_buf_write = hoist_raw_srv
                && loop_blocks.iter().all(|&b| {
                    self.blocks[b].body.iter().all(|&id| {
                        self.class(effects, id) != Effect::Writes
                            || matches!(
                                &self.insts[id as usize].op,
                                Op::Call(f, _)
                                    if self.funcs[*f as usize]
                                        .name
                                        .starts_with("dx.op.textureStore.")
                            )
                    })
                });

            loop {
                let mut round_changed = false;
                for &b in &loop_blocks {
                    let mut guaranteed = guaranteed_blocks[b];
                    let body = std::mem::take(&mut self.blocks[b].body);
                    let mut kept = Vec::with_capacity(body.len());
                    for i in body {
                        if let Op::Call(f, _) = self.insts[i as usize].op
                            && effects[f as usize] == Effect::Writes
                            && write_kind(&self.funcs[f as usize]) == WriteKind::All
                        {
                            guaranteed = false;
                        }
                        let dom_target = preheader.unwrap_or(entry_pred);
                        let hoistable = self.can_hoist(effects, i, guaranteed)
                            || (guaranteed
                                && ((loop_no_buf_write
                                    && self.is_hoistable_const_raw_srv_load(i))
                                    || self.is_host_table_read(i)));
                        if hoistable
                            && self.operands_invariant(
                                i,
                                &loops[idx].in_loop,
                                &def_block,
                                &tree.idom,
                                dom_target,
                            )
                        {
                            let ph = match preheader {
                                Some(ph) => ph,
                                None => {
                                    let ph = self.split_preheader(
                                        entry_pred,
                                        header,
                                        &mut tree,
                                        &mut loops,
                                        idx,
                                    );
                                    preheader = Some(ph);
                                    ph
                                }
                            };
                            self.blocks[ph].body.push(i);
                            def_block[i as usize] = ph;
                            round_changed = true;
                            any_changed = true;
                        } else {
                            kept.push(i);
                        }
                    }
                    self.blocks[b].body = kept;
                }
                if !round_changed {
                    break;
                }
            }
        }
        any_changed
    }

    pub(super) fn narrow_guarded_selects(&mut self) -> bool {
        let reached = self.reached();
        let mut uses = vec![0u32; self.insts.len()];
        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &id in blk.phis.iter().chain(&blk.body) {
                for_each_operand(&self.insts[id as usize].op, |v| {
                    if let V::Inst(u) = v {
                        uses[u as usize] += 1;
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(u), _, _)) = blk.term {
                uses[u as usize] += 1;
            }
        }
        let is_safe_passthrough = |id: u32, insts: &[Inst], funcs: &[Func]| -> bool {
            let eff = match &insts[id as usize].op {
                Op::Call(f, _) => effect(&funcs[*f as usize]),
                _ => Effect::Pure,
            };
            if eff != Effect::Pure {
                return false;
            }
            matches!(
                insts[id as usize].op,
                Op::Bin(b, ..) if !matches!(b, Bin::SDiv | Bin::UDiv | Bin::URem)
            ) || matches!(
                insts[id as usize].op,
                Op::Cast(..) | Op::Cmp(..) | Op::Extract(..) | Op::Select(..)
            )
        };
        let mut dead_q = Vec::new();
        let drop_dead_uses = |dead_q: &mut Vec<u32>,
                              uses: &mut [u32],
                              insts: &[Inst],
                              funcs: &[Func]| {
            while let Some(d) = dead_q.pop() {
                let is_pure = match &insts[d as usize].op {
                    Op::Call(f, _) => effect(&funcs[*f as usize]) == Effect::Pure,
                    Op::Store(..) | Op::AtomicRmw(..) | Op::CmpXchg(..) => false,
                    _ => true,
                };
                if !is_pure {
                    continue;
                }
                for_each_operand(&insts[d as usize].op, |v| {
                    if let V::Inst(op) = v
                        && uses[op as usize] > 0
                    {
                        uses[op as usize] -= 1;
                        if uses[op as usize] == 0 {
                            dead_q.push(op);
                        }
                    }
                });
            }
        };

        for (b, blk) in self.blocks.iter().enumerate() {
            if !reached[b] {
                continue;
            }
            for &id in blk.phis.iter().chain(&blk.body) {
                if uses[id as usize] == 0 {
                    dead_q.push(id);
                }
            }
        }
        drop_dead_uses(&mut dead_q, &mut uses, &self.insts, &self.funcs);

        let mut changed = false;
        let block_count = self.blocks.len();
        for b in (0..block_count).rev() {
            if !reached[b] {
                continue;
            }
            for idx in (0..self.blocks[b].body.len()).rev() {
                let s_id = self.blocks[b].body[idx];
                if uses[s_id as usize] == 0 {
                    continue;
                }
                let Op::Select(cond, t, f) = self.insts[s_id as usize].op else {
                    continue;
                };
                let mut stack = vec![(t, true), (f, false)];
                let mut seen = HashSet::new();
                while let Some((val, want)) = stack.pop() {
                    let V::Inst(u) = val else {
                        continue;
                    };
                    if uses[u as usize] != 1
                        || !seen.insert(u)
                        || !is_safe_passthrough(u, &self.insts, &self.funcs)
                    {
                        continue;
                    }
                    let mut op = self.insts[u as usize].op.clone();
                    let mut local_changed = false;
                    let mut next = Vec::new();
                    map_operands(&mut op, |v| {
                        if let V::Inst(s2) = v
                            && let Op::Select(c2, t2, f2) = self.insts[s2 as usize].op
                            && c2 == cond
                        {
                            let chosen = if want { t2 } else { f2 };
                            if chosen != v {
                                if uses[s2 as usize] > 0 {
                                    uses[s2 as usize] -= 1;
                                    if uses[s2 as usize] == 0 {
                                        dead_q.push(s2);
                                    }
                                }
                                if let V::Inst(cn) = chosen {
                                    uses[cn as usize] += 1;
                                }
                                drop_dead_uses(&mut dead_q, &mut uses, &self.insts, &self.funcs);
                                local_changed = true;
                                next.push(chosen);
                                return chosen;
                            }
                        }
                        next.push(v);
                        v
                    });
                    if local_changed {
                        self.insts[u as usize].op = op;
                        changed = true;
                    }
                    for nv in next {
                        stack.push((nv, want));
                    }
                }
            }
        }
        changed
    }

    /// Propagates path-implied boolean conditions (`UnderTrue(Conj)` / `UnderFalse`)
    /// backwards through pure expressions, selects, phis, and boolean `and`s, then
    /// unwraps implied selects and simplifies implied condition checks.
    pub(super) fn simplify_guarded_uses(&mut self, effects: &[Effect]) -> bool {
        const MAX_CONJ: usize = 8;

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        struct Conj {
            items: [u32; MAX_CONJ],
            len: u8,
        }

        impl Conj {
            const EMPTY: Self = Self {
                items: [0; MAX_CONJ],
                len: 0,
            };

            fn contains(&self, id: u32) -> bool {
                self.items[..self.len as usize].binary_search(&id).is_ok()
            }

            fn insert(&mut self, id: u32) {
                let slice = &self.items[..self.len as usize];
                if let Err(pos) = slice.binary_search(&id)
                    && (self.len as usize) < MAX_CONJ
                {
                    let len = self.len as usize;
                    self.items.copy_within(pos..len, pos + 1);
                    self.items[pos] = id;
                    self.len += 1;
                }
            }

            fn from_value(insts: &[Inst], v: V) -> Self {
                let mut out = Self::EMPTY;
                let mut stack = [(v, 8u8); 16];
                let mut sp = 1usize;
                while sp > 0 {
                    sp -= 1;
                    let (cur, depth) = stack[sp];
                    let V::Inst(id) = cur else { continue };
                    if depth > 0
                        && let Op::Bin(Bin::And, a, b) = insts[id as usize].op
                        && sp + 2 <= stack.len()
                    {
                        stack[sp] = (b, depth - 1);
                        stack[sp + 1] = (a, depth - 1);
                        sp += 2;
                    } else {
                        out.insert(id);
                    }
                }
                out
            }

            fn intersect(self, other: Self) -> Self {
                let mut out = Self::EMPTY;
                let (mut i, mut j) = (0usize, 0usize);
                let (a, b) = (
                    &self.items[..self.len as usize],
                    &other.items[..other.len as usize],
                );
                while i < a.len() && j < b.len() {
                    match a[i].cmp(&b[j]) {
                        std::cmp::Ordering::Less => i += 1,
                        std::cmp::Ordering::Greater => j += 1,
                        std::cmp::Ordering::Equal => {
                            out.items[out.len as usize] = a[i];
                            out.len += 1;
                            i += 1;
                            j += 1;
                        }
                    }
                }
                out
            }

            fn union(mut self, other: Self) -> Self {
                for &id in &other.items[..other.len as usize] {
                    self.insert(id);
                }
                self
            }

            fn filter_dom(self, def_block: &[usize], idom: &[usize], b: usize) -> Self {
                let mut out = Self::EMPTY;
                for &id in &self.items[..self.len as usize] {
                    let gb = def_block[id as usize];
                    if gb != usize::MAX && gb != b && Module::dominates(idom, gb, b) {
                        out.items[out.len as usize] = id;
                        out.len += 1;
                    }
                }
                out
            }
        }

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum Demand {
            Unused,
            UnderTrue(Conj),
            UnderFalse(u32),
            Any,
        }

        impl Demand {
            fn join(self, other: Self) -> Self {
                match (self, other) {
                    (Self::Unused, x) | (x, Self::Unused) => x,
                    (Self::UnderTrue(a), Self::UnderTrue(b)) => {
                        let inter = a.intersect(b);
                        if inter.len > 0 {
                            Self::UnderTrue(inter)
                        } else {
                            Self::Any
                        }
                    }
                    (Self::UnderFalse(a), Self::UnderFalse(b)) if a == b => Self::UnderFalse(a),
                    _ => Self::Any,
                }
            }
        }

        fn implied_true(insts: &[Inst], v: V, s: &Conj, depth: u8) -> bool {
            let V::Inst(id) = v else { return false };
            if s.contains(id) {
                return true;
            }
            if depth == 0 {
                return false;
            }
            match insts[id as usize].op {
                Op::Bin(Bin::And, a, b) => {
                    implied_true(insts, a, s, depth - 1) && implied_true(insts, b, s, depth - 1)
                }
                Op::Bin(Bin::Or, a, b) => {
                    implied_true(insts, a, s, depth - 1) || implied_true(insts, b, s, depth - 1)
                }
                _ => false,
            }
        }

        fn implied_false_from_true(
            insts: &[Inst],
            types: &[TypeDef],
            consts: &[(Ty, Const)],
            v: V,
            s: &Conj,
            depth: u8,
        ) -> bool {
            let V::Inst(id) = v else { return false };
            if depth == 0 {
                return false;
            }
            match insts[id as usize].op {
                Op::Bin(Bin::Xor, a, b)
                    if matches!(types[insts[id as usize].ty.0 as usize], TypeDef::Int(1)) =>
                {
                    let is_true = |x: V| match x {
                        V::Const(c) => matches!(
                            consts.get(c as usize),
                            Some((t, Const::Int(k)))
                                if matches!(types[t.0 as usize], TypeDef::Int(1)) && (*k & 1) != 0
                        ),
                        _ => false,
                    };
                    (is_true(b) && implied_true(insts, a, s, depth - 1))
                        || (is_true(a) && implied_true(insts, b, s, depth - 1))
                }
                Op::Bin(Bin::And, a, b) => {
                    implied_false_from_true(insts, types, consts, a, s, depth - 1)
                        || implied_false_from_true(insts, types, consts, b, s, depth - 1)
                }
                _ => false,
            }
        }

        fn implied_false_from_false(insts: &[Inst], v: V, g_false: u32, depth: u8) -> bool {
            let V::Inst(id) = v else { return false };
            if id == g_false {
                return true;
            }
            if depth == 0 {
                return false;
            }
            if let Op::Bin(Bin::And, a, b) = insts[id as usize].op {
                return implied_false_from_false(insts, a, g_false, depth - 1)
                    || implied_false_from_false(insts, b, g_false, depth - 1);
            }
            false
        }

        fn implied_cond(
            insts: &[Inst],
            types: &[TypeDef],
            consts: &[(Ty, Const)],
            c: V,
            d: Demand,
        ) -> Option<bool> {
            match d {
                Demand::UnderTrue(ref s) if implied_true(insts, c, s, 8) => Some(true),
                Demand::UnderTrue(ref s)
                    if implied_false_from_true(insts, types, consts, c, s, 8) =>
                {
                    Some(false)
                }
                Demand::UnderFalse(gf) if implied_false_from_false(insts, c, gf, 8) => Some(false),
                _ => None,
            }
        }

        fn unwrap_select(
            insts: &[Inst],
            types: &[TypeDef],
            consts: &[(Ty, Const)],
            mut v: V,
            d: Demand,
        ) -> V {
            while let V::Inst(s) = v
                && let Op::Select(c, t, f) = insts[s as usize].op
                && let Some(want) = implied_cond(insts, types, consts, c, d)
            {
                v = if want { t } else { f };
            }
            v
        }

        fn can_propagate(
            insts: &[Inst],
            types: &[TypeDef],
            consts: &[(Ty, Const)],
            funcs: &[Func],
            effects: &[Effect],
            i: u32,
        ) -> bool {
            let inst = &insts[i as usize];
            match &inst.op {
                Op::Bin(Bin::UDiv | Bin::SDiv | Bin::URem, _, _)
                    if matches!(types[inst.ty.0 as usize], TypeDef::Int(_)) =>
                {
                    false
                }
                Op::Bin(..) | Op::Cmp(..) | Op::Cast(..) | Op::Extract(..) | Op::Select(..) => true,
                Op::Call(f, args) => {
                    if effects[*f as usize] != Effect::Pure {
                        return false;
                    }
                    let name = funcs[*f as usize].name.as_str();
                    let name = name.strip_prefix("dx.op.").unwrap_or(name);
                    Module::is_speculatable_pure_call(consts, name, args)
                }
                _ => false,
            }
        }

        if self.blocks.is_empty() || self.insts.is_empty() {
            return false;
        }
        let tree = self.dominator_tree();
        let mut def_block = vec![usize::MAX; self.insts.len()];
        for &b in &tree.order {
            for &i in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                def_block[i as usize] = b;
            }
        }

        let mut demand = vec![Demand::Unused; self.insts.len()];
        let mut in_work = vec![false; self.insts.len()];
        let mut work: Vec<u32> = Vec::new();
        let push = |demand: &mut [Demand],
                    in_work: &mut [bool],
                    work: &mut Vec<u32>,
                    v: V,
                    d: Demand| {
            if let V::Inst(idx) = v {
                let u = idx as usize;
                if def_block[u] != usize::MAX {
                    let merged = demand[u].join(d);
                    if merged != demand[u] {
                        demand[u] = merged;
                        if !in_work[u] {
                            in_work[u] = true;
                            work.push(idx);
                        }
                    }
                }
            }
        };

        for &b in &tree.order {
            for &i in &self.blocks[b].body {
                if self.has_effect(effects, i) {
                    push(&mut demand, &mut in_work, &mut work, V::Inst(i), Demand::Any);
                }
            }
            if let Some(Term::CondBr(c, ..)) = self.blocks[b].term {
                push(&mut demand, &mut in_work, &mut work, c, Demand::Any);
            }
        }

        while let Some(i) = work.pop() {
            in_work[i as usize] = false;
            let d = demand[i as usize];
            match &self.insts[i as usize].op {
                Op::Select(c, t, f) => {
                    if let Some(want) =
                        implied_cond(&self.insts, &self.types, &self.consts, *c, d)
                    {
                        push(&mut demand, &mut in_work, &mut work, *c, Demand::Any);
                        let active = if want { *t } else { *f };
                        push(&mut demand, &mut in_work, &mut work, active, d);
                    } else {
                        match d {
                            Demand::UnderTrue(s) => {
                                push(&mut demand, &mut in_work, &mut work, *c, d);
                                let c_conj = Conj::from_value(&self.insts, *c);
                                let td = Demand::UnderTrue(s.union(c_conj));
                                push(&mut demand, &mut in_work, &mut work, *t, td);
                                push(&mut demand, &mut in_work, &mut work, *f, d);
                            }
                            Demand::UnderFalse(_) => {
                                push(&mut demand, &mut in_work, &mut work, *c, d);
                                push(&mut demand, &mut in_work, &mut work, *t, d);
                                push(&mut demand, &mut in_work, &mut work, *f, d);
                            }
                            Demand::Any => {
                                push(&mut demand, &mut in_work, &mut work, *c, Demand::Any);
                                let c_conj = Conj::from_value(&self.insts, *c);
                                let td = if c_conj.len > 0 {
                                    Demand::UnderTrue(c_conj)
                                } else {
                                    Demand::Any
                                };
                                let fd = match *c {
                                    V::Inst(cid) => Demand::UnderFalse(cid),
                                    _ => Demand::Any,
                                };
                                push(&mut demand, &mut in_work, &mut work, *t, td);
                                push(&mut demand, &mut in_work, &mut work, *f, fd);
                            }
                            Demand::Unused => {}
                        }
                    }
                }
                Op::Bin(Bin::And, a, b)
                    if matches!(self.types[self.insts[i as usize].ty.0 as usize], TypeDef::Int(1)) =>
                {
                    let (first, second) = if *a <= *b { (*a, *b) } else { (*b, *a) };
                    push(&mut demand, &mut in_work, &mut work, first, d);
                    let f_conj = Conj::from_value(&self.insts, first);
                    let second_d = match d {
                        Demand::UnderTrue(s) => Demand::UnderTrue(s.union(f_conj)),
                        Demand::Any if f_conj.len > 0 => Demand::UnderTrue(f_conj),
                        _ => d,
                    };
                    push(&mut demand, &mut in_work, &mut work, second, second_d);
                }
                Op::Phi(inc) => {
                    let pb = def_block[i as usize];
                    let prop = match d {
                        Demand::UnderTrue(s) => {
                            let dom = s.filter_dom(&def_block, &tree.idom, pb);
                            if dom.len > 0 {
                                Demand::UnderTrue(dom)
                            } else {
                                Demand::Any
                            }
                        }
                        Demand::UnderFalse(gf) => {
                            let gb = def_block[gf as usize];
                            if gb != usize::MAX && gb != pb && Self::dominates(&tree.idom, gb, pb) {
                                Demand::UnderFalse(gf)
                            } else {
                                Demand::Any
                            }
                        }
                        _ => Demand::Any,
                    };
                    for &(v, _) in inc {
                        push(&mut demand, &mut in_work, &mut work, v, prop);
                    }
                }
                op => {
                    let prop = if can_propagate(
                        &self.insts,
                        &self.types,
                        &self.consts,
                        &self.funcs,
                        effects,
                        i,
                    ) {
                        d
                    } else {
                        Demand::Any
                    };
                    for_each_operand(op, |v| {
                        push(&mut demand, &mut in_work, &mut work, v, prop);
                    });
                }
            }
        }

        if !demand
            .iter()
            .any(|d| matches!(d, Demand::UnderTrue(_) | Demand::UnderFalse(_)))
        {
            return false;
        }
        let (true_k, false_k) = (self.bool(true), self.bool(false));
        let subst_val = |insts: &[Inst],
                         types: &[TypeDef],
                         consts: &[(Ty, Const)],
                         v: V,
                         d: Demand|
         -> V {
            let nv = unwrap_select(insts, types, consts, v, d);
            match implied_cond(insts, types, consts, nv, d) {
                Some(true) => true_k,
                Some(false) => false_k,
                None => nv,
            }
        };
        let mut changed = false;

        for &b in &tree.order {
            for n in 0..self.blocks[b].phis.len() {
                let p = self.blocks[b].phis[n];
                let pd = match demand[p as usize] {
                    Demand::UnderTrue(s) => {
                        let dom = s.filter_dom(&def_block, &tree.idom, b);
                        if dom.len > 0 {
                            Demand::UnderTrue(dom)
                        } else {
                            continue;
                        }
                    }
                    Demand::UnderFalse(gf) => {
                        let gb = def_block[gf as usize];
                        if gb != usize::MAX && gb != b && Self::dominates(&tree.idom, gb, b) {
                            Demand::UnderFalse(gf)
                        } else {
                            continue;
                        }
                    }
                    _ => continue,
                };
                let Op::Phi(ref inc) = self.insts[p as usize].op else {
                    continue;
                };
                let mut updated: Option<Vec<(V, usize)>> = None;
                for (idx, &(v, _)) in inc.iter().enumerate() {
                    let nv = subst_val(&self.insts, &self.types, &self.consts, v, pd);
                    if nv != v {
                        let buf = updated.get_or_insert_with(|| inc.clone());
                        buf[idx].0 = nv;
                    }
                }
                if let Some(buf) = updated {
                    self.insts[p as usize].op = Op::Phi(buf);
                    changed = true;
                }
            }
        }

        for &b in tree.order.iter().rev() {
            for n in (0..self.blocks[b].body.len()).rev() {
                let i = self.blocks[b].body[n];
                let d = demand[i as usize];
                if d == Demand::Unused {
                    continue;
                }
                match self.insts[i as usize].op {
                    Op::Select(c, t, f) => {
                        if implied_cond(&self.insts, &self.types, &self.consts, c, d).is_some() {
                            continue;
                        }
                        match d {
                            Demand::UnderTrue(s) => {
                                let c_conj = Conj::from_value(&self.insts, c);
                                let td = Demand::UnderTrue(s.union(c_conj));
                                let nc = subst_val(&self.insts, &self.types, &self.consts, c, d);
                                let nt = subst_val(&self.insts, &self.types, &self.consts, t, td);
                                let nf = subst_val(&self.insts, &self.types, &self.consts, f, d);
                                if (nc, nt, nf) != (c, t, f) {
                                    self.insts[i as usize].op = Op::Select(nc, nt, nf);
                                    changed = true;
                                }
                            }
                            Demand::UnderFalse(_) => {
                                let nc = subst_val(&self.insts, &self.types, &self.consts, c, d);
                                let nt = subst_val(&self.insts, &self.types, &self.consts, t, d);
                                let nf = subst_val(&self.insts, &self.types, &self.consts, f, d);
                                if (nc, nt, nf) != (c, t, f) {
                                    self.insts[i as usize].op = Op::Select(nc, nt, nf);
                                    changed = true;
                                }
                            }
                            Demand::Any => {
                                let c_conj = Conj::from_value(&self.insts, c);
                                let nt = if c_conj.len > 0 {
                                    subst_val(
                                        &self.insts,
                                        &self.types,
                                        &self.consts,
                                        t,
                                        Demand::UnderTrue(c_conj),
                                    )
                                } else {
                                    t
                                };
                                let nf = match c {
                                    V::Inst(cid) => subst_val(
                                        &self.insts,
                                        &self.types,
                                        &self.consts,
                                        f,
                                        Demand::UnderFalse(cid),
                                    ),
                                    _ => f,
                                };
                                if (nt, nf) != (t, f) {
                                    self.insts[i as usize].op = Op::Select(c, nt, nf);
                                    changed = true;
                                }
                            }
                            Demand::Unused => {}
                        }
                    }
                    Op::Bin(Bin::And, a, b)
                        if matches!(
                            self.types[self.insts[i as usize].ty.0 as usize],
                            TypeDef::Int(1)
                        ) =>
                    {
                        let (a_is_first, first, second) = if a <= b {
                            (true, a, b)
                        } else {
                            (false, b, a)
                        };
                        let f_conj = Conj::from_value(&self.insts, first);
                        let second_d = match d {
                            Demand::UnderTrue(s) => Demand::UnderTrue(s.union(f_conj)),
                            Demand::Any if f_conj.len > 0 => Demand::UnderTrue(f_conj),
                            _ => d,
                        };
                        let nfirst = match d {
                            Demand::UnderTrue(_) | Demand::UnderFalse(_) => {
                                subst_val(&self.insts, &self.types, &self.consts, first, d)
                            }
                            _ => first,
                        };
                        let nsecond = match second_d {
                            Demand::UnderTrue(_) | Demand::UnderFalse(_) => {
                                subst_val(&self.insts, &self.types, &self.consts, second, second_d)
                            }
                            _ => second,
                        };
                        let (na, nb) = if a_is_first {
                            (nfirst, nsecond)
                        } else {
                            (nsecond, nfirst)
                        };
                        if (na, nb) != (a, b) {
                            self.insts[i as usize].op = Op::Bin(Bin::And, na, nb);
                            changed = true;
                        }
                    }
                    _ => {
                        if !matches!(d, Demand::UnderTrue(_) | Demand::UnderFalse(_))
                            || !can_propagate(
                                &self.insts,
                                &self.types,
                                &self.consts,
                                &self.funcs,
                                effects,
                                i,
                            )
                        {
                            continue;
                        }
                        let mut op = self.insts[i as usize].op.clone();
                        let mut inst_changed = false;
                        map_operands(&mut op, |v| {
                            let nv = subst_val(&self.insts, &self.types, &self.consts, v, d);
                            if nv != v {
                                inst_changed = true;
                            }
                            nv
                        });
                        if inst_changed {
                            self.insts[i as usize].op = op;
                            changed = true;
                        }
                    }
                }
            }
        }
        changed
    }

    /// Identifies every `dx.op.createHandleFromHeap` in `order` and maps each to its
    /// canonical `dx.op.annotateHandle` `ResourceProperties` operand.
    ///
    /// Any non-`annotateHandle` user or more than one distinct `ResourceProperties` yields
    /// [`HandleAnnot::Conflict`].
    pub(super) fn heap_handle_annots(&self, order: &[usize]) -> (Vec<bool>, Vec<HandleAnnot>) {
        let mut is_heap_handle = vec![false; self.insts.len()];
        for &b in order {
            for &id in &self.blocks[b].body {
                if let Op::Call(f, _) = &self.insts[id as usize].op
                    && self.funcs[*f as usize].name.starts_with("dx.op.createHandleFromHeap")
                {
                    is_heap_handle[id as usize] = true;
                }
            }
        }
        let mut annot = vec![HandleAnnot::None; self.insts.len()];
        for &b in order {
            for &id in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                if let Op::Call(af, aargs) = &self.insts[id as usize].op
                    && self.funcs[*af as usize].name == "dx.op.annotateHandle"
                    && let Some(&V::Inst(h)) = aargs.get(1)
                    && is_heap_handle[h as usize]
                    && let Some(&props) = aargs.get(2)
                    && aargs.first() != Some(&V::Inst(h))
                    && props != V::Inst(h)
                    && aargs.iter().skip(3).all(|&v| v != V::Inst(h))
                {
                    annot[h as usize] = match annot[h as usize] {
                        HandleAnnot::None => HandleAnnot::One(props),
                        HandleAnnot::One(prev) if prev == props => HandleAnnot::One(prev),
                        HandleAnnot::One(_) | HandleAnnot::Conflict => HandleAnnot::Conflict,
                    };
                    continue;
                }
                for_each_operand(&self.insts[id as usize].op, |v| {
                    if let V::Inst(h) = v
                        && is_heap_handle[h as usize]
                    {
                        annot[h as usize] = HandleAnnot::Conflict;
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(h), _, _)) = self.blocks[b].term
                && is_heap_handle[h as usize]
            {
                annot[h as usize] = HandleAnnot::Conflict;
            }
        }
        (is_heap_handle, annot)
    }

    /// Hoists duplicate pure uniform `createHandleFromHeap` / `annotateHandle` chains
    /// across sibling branches to their lowest common dominator when operands dominate it.
    pub(super) fn hoist_heap_handles(&mut self, effects: &[Effect]) -> bool {
        let index_kinds = self.heap_index_kinds();
        let is_pure_handle_op = |id: u32| -> bool {
            if self.class(effects, id) != Effect::Pure {
                return false;
            }
            // Do not merge/hoist an index value shared with a non-uniform heap handle.
            if index_kinds[id as usize] & 2 != 0 {
                return false;
            }
            match &self.insts[id as usize].op {
                Op::Bin(op, ..) => !matches!(op, Bin::SDiv | Bin::UDiv | Bin::URem),
                Op::Cmp(..) | Op::Select(..) | Op::Cast(..) => true,
                Op::Call(f, args) => {
                    let f = &self.funcs[*f as usize];
                    f.attr == Some(Attr::ReadNone)
                        && (f.name != "dx.op.createHandleFromHeap"
                            || args.get(3).is_some_and(|&nu| self.int_k(nu) == Some((1, 0))))
                }
                _ => false,
            }
        };

        let mut needed = vec![false; self.insts.len()];
        let mut work = Vec::new();
        for blk in &self.blocks {
            for &id in &blk.body {
                if let Op::Call(f, args) = &self.insts[id as usize].op
                    && self.funcs[*f as usize].name == "dx.op.createHandleFromHeap"
                    && args.get(3).is_some_and(|&nu| self.int_k(nu) == Some((1, 0)))
                    && !needed[id as usize]
                {
                    needed[id as usize] = true;
                    work.push(id);
                }
            }
        }
        if work.is_empty() {
            return false;
        }
        while let Some(id) = work.pop() {
            for_each_operand(&self.insts[id as usize].op, |v| {
                if let V::Inst(u) = v
                    && !needed[u as usize]
                    && is_pure_handle_op(u)
                {
                    needed[u as usize] = true;
                    work.push(u);
                }
            });
        }
        for blk in &self.blocks {
            for &id in &blk.body {
                if let Op::Call(f, args) = &self.insts[id as usize].op
                    && self.funcs[*f as usize].name == "dx.op.annotateHandle"
                    && let Some(&V::Inst(h)) = args.get(1)
                    && needed[h as usize]
                {
                    needed[id as usize] = true;
                }
            }
        }

        let mut any_changed = false;
        for _ in 0..8 {
            let tree = self.dominator_tree();
            if tree.order.len() < 3 {
                break;
            }
            let n = self.blocks.len();
            let mut depth = vec![0usize; n];
            for &b in tree.order.iter().skip(1) {
                depth[b] = depth[tree.idom[b]] + 1;
            }
            let lca_of = |mut a: usize, mut b: usize| -> usize {
                while depth[a] > depth[b] {
                    a = tree.idom[a];
                }
                while depth[b] > depth[a] {
                    b = tree.idom[b];
                }
                while a != b {
                    a = tree.idom[a];
                    b = tree.idom[b];
                }
                a
            };

            let mut def_block = vec![usize::MAX; self.insts.len()];
            for &b in &tree.order {
                for &id in self.blocks[b].phis.iter().chain(&self.blocks[b].body) {
                    def_block[id as usize] = b;
                }
            }

            let (is_heap_handle, annot) = self.heap_handle_annots(&tree.order);

            let mut index_by_key: FxHashMap<HoistKey, usize> = FxHashMap::default();
            let mut groups: Vec<Vec<(usize, u32)>> = Vec::new();
            for &b in &tree.order {
                if b == 0 {
                    continue;
                }
                for &id in &self.blocks[b].body {
                    if !needed[id as usize] {
                        continue;
                    }
                    // Exclude heap handles with non-`annotateHandle` or conflicting-property
                    // consumers, and include `ResourceProperties` in the key so incompatible
                    // resource kinds (e.g. Texture2D vs TextureCube) are never merged.
                    let handle_props = if is_heap_handle[id as usize] {
                        match annot[id as usize] {
                            HandleAnnot::One(props) => Some(props),
                            HandleAnnot::None | HandleAnnot::Conflict => continue,
                        }
                    } else {
                        None
                    };
                    let Some(key) = self.hoist_key(id, handle_props) else {
                        continue;
                    };
                    if let Some(&gi) = index_by_key.get(&key) {
                        groups[gi].push((b, id));
                    } else {
                        index_by_key.insert(key, groups.len());
                        groups.push(vec![(b, id)]);
                    }
                }
            }

            let mut move_out = vec![false; self.insts.len()];
            let mut repl: Vec<Option<V>> = vec![None; self.insts.len()];
            let mut hoist_to: Vec<Vec<u32>> = vec![Vec::new(); n];
            let mut round_changed = false;

            for occs in groups {
                if occs.len() < 2 {
                    continue;
                }
                let first_b = occs[0].0;
                if occs.iter().all(|&(b, _)| b == first_b) {
                    continue;
                }
                let lca = occs.iter().skip(1).fold(first_b, |acc, &(b, _)| lca_of(acc, b));
                if occs.iter().any(|&(b, _)| b == lca) {
                    continue;
                }
                let rep = occs[0].1;
                let mut ready = true;
                for_each_operand(&self.insts[rep as usize].op, |v| {
                    if let V::Inst(op) = v {
                        let db = def_block[op as usize];
                        if db == usize::MAX || !Self::dominates(&tree.idom, db, lca) {
                            ready = false;
                        }
                    }
                });
                if !ready {
                    continue;
                }
                move_out[rep as usize] = true;
                hoist_to[lca].push(rep);
                for &(_, other) in &occs[1..] {
                    repl[other as usize] = Some(V::Inst(rep));
                }
                round_changed = true;
            }

            if !round_changed {
                break;
            }
            any_changed = true;
            for &b in &tree.order {
                self.blocks[b]
                    .body
                    .retain(|&id| !move_out[id as usize] && repl[id as usize].is_none());
                if !hoist_to[b].is_empty() {
                    self.blocks[b].body.extend(hoist_to[b].iter().copied());
                }
            }
            for blk in &mut self.blocks {
                for &id in blk.phis.iter().chain(&blk.body) {
                    map_operands(&mut self.insts[id as usize].op, |v| resolve(&repl, v));
                }
                if let Some(Term::CondBr(c, t, f)) = blk.term {
                    blk.term = Some(Term::CondBr(resolve(&repl, c), t, f));
                }
            }
        }
        any_changed
    }

    fn wave_rlf_arg(&self, v: V) -> Option<V> {
        let V::Inst(id) = v else { return None };
        let Op::Call(f, args) = &self.insts[id as usize].op else {
            return None;
        };
        if self.funcs[*f as usize].name.starts_with("dx.op.waveReadLaneFirst.")
            && args.first().is_some_and(|&op| self.int_k(op) == Some((32, 118)))
        {
            args.get(1).copied()
        } else {
            None
        }
    }

    fn wave_uniform_set(&self) -> Vec<bool> {
        let mut uni = vec![false; self.insts.len()];
        let tree = (!self.blocks.is_empty()).then(|| self.dominator_tree());
        let mut def_block = vec![usize::MAX; self.insts.len()];
        for (b, blk) in self.blocks.iter().enumerate() {
            for &p in &blk.phis {
                def_block[p as usize] = b;
            }
        }
        let op_uniform = |id: u32, uni: &[bool]| -> bool {
            let is_u = |v: V| match v {
                V::Const(_) | V::Global(_) | V::Func(_) => true,
                V::Inst(i) => uni[i as usize],
            };
            match &self.insts[id as usize].op {
                Op::Bin(_, a, b) | Op::Cmp(_, a, b) => is_u(*a) && is_u(*b),
                Op::Cast(_, v) | Op::Extract(v, _) => is_u(*v),
                Op::Select(c, t, f) => {
                    (is_u(*t) && is_u(*f))
                        && (is_u(*c)
                            || self.wave_rlf_arg(*t) == Some(*f)
                            || self.wave_rlf_arg(*f) == Some(*t))
                }
                Op::Phi(incoming) => {
                    let Some(ref tree) = tree else {
                        return false;
                    };
                    let b = def_block[id as usize];
                    if b == usize::MAX || b == 0 || tree.idom[b] == usize::MAX {
                        return false;
                    }
                    if !incoming.iter().all(|&(v, _)| is_u(v)) {
                        return false;
                    }
                    let n_blocks = self.blocks.len();
                    let mut visited = vec![false; n_blocks];
                    let mut can_escape = vec![false; n_blocks];
                    let mut region = Vec::new();
                    let mut stack = Vec::new();
                    for &(_, pred) in incoming {
                        if pred >= n_blocks || tree.idom[pred] == usize::MAX {
                            return false;
                        }
                        let stop = if Self::dominates(&tree.idom, b, pred) {
                            b
                        } else {
                            tree.idom[b]
                        };
                        for &u in &region {
                            visited[u] = false;
                            can_escape[u] = false;
                        }
                        region.clear();
                        stack.clear();
                        stack.push(pred);
                        visited[pred] = true;
                        region.push(pred);
                        while let Some(x) = stack.pop() {
                            if x == stop {
                                continue;
                            }
                            if x == 0 {
                                return false;
                            }
                            for &p in &tree.preds[x] {
                                if !visited[p] {
                                    visited[p] = true;
                                    region.push(p);
                                    stack.push(p);
                                }
                            }
                        }
                        let mut changed_esc = true;
                        while changed_esc {
                            changed_esc = false;
                            for &u in &region {
                                if u == pred || u == stop || can_escape[u] {
                                    continue;
                                }
                                let escapes = successors(self.blocks[u].term).iter().any(|&s| {
                                    !visited[s]
                                        || (stop == b && s == stop)
                                        || (s != pred && s != stop && can_escape[s])
                                });
                                if escapes {
                                    can_escape[u] = true;
                                    changed_esc = true;
                                }
                            }
                        }
                        for &x in &region {
                            let Some(Term::CondBr(c, t, f)) = self.blocks[x].term else {
                                continue;
                            };
                            if is_u(c) {
                                continue;
                            }
                            if x == pred || x == stop {
                                return false;
                            }
                            if !visited[t]
                                || !visited[f]
                                || (stop == b && (t == stop || f == stop))
                                || can_escape[t]
                                || can_escape[f]
                            {
                                return false;
                            }
                        }
                    }
                    true
                }
                Op::Call(f, args) => {
                    let name = self.funcs[*f as usize].name.as_str();
                    let short = name.strip_prefix("dx.op.").unwrap_or(name);
                    if short.starts_with("groupId.")
                        || short.starts_with("waveReadLaneFirst.")
                        || short.starts_with("waveActiveAllEqual.")
                        || short.starts_with("waveActiveOp.")
                        || short.starts_with("waveActiveBit.")
                        || short == "waveAnyTrue"
                        || short == "waveAllTrue"
                        || short == "waveActiveBallot"
                        || short == "createHandleFromBinding"
                    {
                        true
                    } else if short.starts_with("cbufferLoadLegacy.") {
                        args.get(1).is_some_and(|&h| is_u(h))
                            && args.get(2).is_some_and(|&row| is_u(row))
                    } else if short == "createHandleFromHeap" {
                        args.get(3).is_some_and(|&nu| self.int_k(nu) == Some((1, 0)))
                            || args.get(1).is_some_and(|&idx| is_u(idx))
                    } else if short == "annotateHandle" {
                        args.get(1).is_some_and(|&h| is_u(h))
                    } else if short.starts_with("waveReadLaneAt.") {
                        args.get(2).is_some_and(|&lane| is_u(lane))
                    } else if short.starts_with("rawBufferLoad.") {
                        self.raw_srv_load(id).is_some()
                            && args.get(1).is_some_and(|&h| is_u(h))
                            && args.get(2).is_some_and(|&idx| is_u(idx))
                            && args.get(3).is_none_or(|&off| {
                                matches!(
                                    off,
                                    V::Const(c) if matches!(self.consts[c as usize].1, Const::Undef)
                                ) || is_u(off)
                            })
                    } else if short.starts_with("unary.")
                        || short.starts_with("unaryBits.")
                        || short.starts_with("binary.")
                        || short.starts_with("tertiary.")
                        || short.starts_with("isSpecialFloat.")
                        || short.starts_with("dot")
                    {
                        args.iter().skip(1).all(|&a| is_u(a))
                    } else {
                        false
                    }
                }
                _ => false,
            }
        };
        for blk in &self.blocks {
            for &id in blk.phis.iter().chain(&blk.body) {
                if matches!(
                    self.insts[id as usize].op,
                    Op::Bin(..)
                        | Op::Cmp(..)
                        | Op::Cast(..)
                        | Op::Extract(..)
                        | Op::Select(..)
                        | Op::Phi(..)
                        | Op::Call(..)
                ) {
                    uni[id as usize] = true;
                }
            }
        }
        loop {
            let mut changed = false;
            for id in 0..self.insts.len() as u32 {
                if uni[id as usize] && !op_uniform(id, &uni) {
                    uni[id as usize] = false;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        uni
    }

    /// Eliminates `dx.op.waveReadLaneFirst.*(v)` when `v` is provably wave-uniform,
    /// and clears `nonUniformIndex` on `dx.op.createHandleFromHeap` when its index
    /// is provably wave-uniform.
    pub(super) fn fold_uniform_wave_reads(&mut self) -> bool {
        let uni = self.wave_uniform_set();
        let mut repl: Vec<Option<V>> = vec![None; self.insts.len()];
        let mut clear_nu: Vec<usize> = Vec::new();
        let mut any_repl = false;
        let is_u = |v: V| match v {
            V::Const(_) | V::Global(_) | V::Func(_) => true,
            V::Inst(u) => uni[u as usize],
        };
        // Preserve `nonUniformIndex` on `size_view_handle` handles feeding `getDimensions`
        // (avoids merging them with load handles, which crashes AMD `amdxc64`).
        let mut get_dim_handles: HashSet<usize> = HashSet::new();
        for blk in &self.blocks {
            for &id in &blk.body {
                if let Op::Call(f, args) = &self.insts[id as usize].op
                    && self.funcs[*f as usize].name == "dx.op.getDimensions"
                    && let Some(&V::Inst(mut h)) = args.get(1)
                {
                    if let Op::Call(af, aargs) = &self.insts[h as usize].op
                        && self.funcs[*af as usize].name == "dx.op.annotateHandle"
                        && let Some(&V::Inst(inner)) = aargs.get(1)
                    {
                        h = inner;
                    }
                    get_dim_handles.insert(h as usize);
                }
            }
        }
        for blk in &self.blocks {
            for &id in &blk.body {
                let id = id as usize;
                if let Op::Call(f, args) = &self.insts[id].op {
                    let name = self.funcs[*f as usize].name.as_str();
                    if name.starts_with("dx.op.waveReadLaneFirst.")
                        && args.first().is_some_and(|&op| self.int_k(op) == Some((32, 118)))
                        && let Some(&arg) = args.get(1)
                        && is_u(arg)
                    {
                        repl[id] = Some(arg);
                        any_repl = true;
                    } else if name == "dx.op.createHandleFromHeap"
                        && !get_dim_handles.contains(&id)
                        && let Some(&idx) = args.get(1)
                        && let Some(&nu) = args.get(3)
                        && self.int_k(nu) == Some((1, 1))
                        && is_u(idx)
                    {
                        clear_nu.push(id);
                    }
                }
            }
        }
        if !any_repl && clear_nu.is_empty() {
            return false;
        }
        if !clear_nu.is_empty() {
            let f_false = self.bool(false);
            for id in clear_nu {
                if let Op::Call(_, ref mut args) = self.insts[id].op {
                    args[3] = f_false;
                }
            }
        }
        if any_repl {
            for inst in &mut self.insts {
                map_operands(&mut inst.op, |v| resolve(&repl, v));
            }
            for blk in &mut self.blocks {
                if let Some(Term::CondBr(c, t, f)) = blk.term {
                    blk.term = Some(Term::CondBr(resolve(&repl, c), t, f));
                }
            }
        }
        true
    }

    fn strip_rlf_eq(&self, in_hdr: &[bool], rlf_v: V, inv_v: V, depth: u8) -> bool {
        if depth > 16 {
            return false;
        }
        if let Some(arg) = self.wave_rlf_arg(rlf_v) {
            return self.strip_rlf_eq(in_hdr, arg, inv_v, depth + 1);
        }
        if let (Some(ka), Some(kb)) = (self.int_k(rlf_v), self.int_k(inv_v)) {
            return ka == kb;
        }
        if let V::Inst(ri) = rlf_v
            && !in_hdr[ri as usize]
        {
            return rlf_v == inv_v;
        }
        let (V::Inst(ri), V::Inst(ii)) = (rlf_v, inv_v) else {
            return rlf_v == inv_v;
        };
        if in_hdr[ii as usize] {
            return false;
        }
        match (&self.insts[ri as usize].op, &self.insts[ii as usize].op) {
            (Op::Cast(ca, xa), Op::Cast(cb, xb)) => {
                ca == cb && self.strip_rlf_eq(in_hdr, *xa, *xb, depth + 1)
            }
            (Op::Extract(xa, ia), Op::Extract(xb, ib)) => {
                ia == ib && self.strip_rlf_eq(in_hdr, *xa, *xb, depth + 1)
            }
            (Op::Bin(oa, la, ra), Op::Bin(ob, lb, rb)) if oa == ob => {
                let direct = self.strip_rlf_eq(in_hdr, *la, *lb, depth + 1)
                    && self.strip_rlf_eq(in_hdr, *ra, *rb, depth + 1);
                if direct {
                    return true;
                }
                matches!(oa, Bin::Add | Bin::Mul | Bin::And | Bin::Or | Bin::Xor)
                    && self.strip_rlf_eq(in_hdr, *la, *rb, depth + 1)
                    && self.strip_rlf_eq(in_hdr, *ra, *lb, depth + 1)
            }
            (Op::Cmp(pa, la, ra), Op::Cmp(pb, lb, rb)) if pa == pb => {
                let direct = self.strip_rlf_eq(in_hdr, *la, *lb, depth + 1)
                    && self.strip_rlf_eq(in_hdr, *ra, *rb, depth + 1);
                if direct {
                    return true;
                }
                matches!(
                    *pa,
                    pred::EQ | pred::NE | pred::OEQ | pred::ONE | pred::UEQ | pred::UNE
                ) && self.strip_rlf_eq(in_hdr, *la, *rb, depth + 1)
                    && self.strip_rlf_eq(in_hdr, *ra, *lb, depth + 1)
            }
            (Op::Select(ca, ta, fa), Op::Select(cb, tb, fb)) => {
                self.strip_rlf_eq(in_hdr, *ca, *cb, depth + 1)
                    && self.strip_rlf_eq(in_hdr, *ta, *tb, depth + 1)
                    && self.strip_rlf_eq(in_hdr, *fa, *fb, depth + 1)
            }
            _ => false,
        }
    }

    fn flatten_bool_and(&self, v: V, out: &mut Vec<V>, depth: u8) {
        if depth < 16
            && let V::Inst(id) = v
            && let Op::Bin(Bin::And, a, b) = self.insts[id as usize].op
        {
            self.flatten_bool_and(a, out, depth + 1);
            self.flatten_bool_and(b, out, depth + 1);
            return;
        }
        out.push(v);
    }

    fn collect_negated_conjuncts(&self, v: V, out: &mut Vec<V>, depth: u8) -> bool {
        if depth > 16 {
            return false;
        }
        let V::Inst(id) = v else { return false };
        match self.insts[id as usize].op {
            Op::Bin(Bin::Xor, a, b) => {
                if self.int_k(b) == Some((1, 1)) {
                    self.flatten_bool_and(a, out, 0);
                    true
                } else if self.int_k(a) == Some((1, 1)) {
                    self.flatten_bool_and(b, out, 0);
                    true
                } else {
                    false
                }
            }
            Op::Select(cond, t, f) if self.int_k(f) == Some((1, 1)) => {
                self.flatten_bool_and(cond, out, 0);
                self.collect_negated_conjuncts(t, out, depth + 1)
            }
            Op::Select(cond, t, f) if self.int_k(t) == Some((1, 1)) => {
                let V::Inst(cid) = cond else { return false };
                let Op::Bin(Bin::Xor, a, b) = self.insts[cid as usize].op else {
                    return false;
                };
                if self.int_k(b) == Some((1, 1)) {
                    self.flatten_bool_and(a, out, 0);
                } else if self.int_k(a) == Some((1, 1)) {
                    self.flatten_bool_and(b, out, 0);
                } else {
                    return false;
                }
                self.collect_negated_conjuncts(f, out, depth + 1)
            }
            Op::Bin(Bin::Or, a, b) => {
                self.collect_negated_conjuncts(a, out, depth + 1)
                    && self.collect_negated_conjuncts(b, out, depth + 1)
            }
            _ => false,
        }
    }

    /// Collapses single-block `dx.op.waveReadLaneFirst` waterfall self-loops
    /// whose match payload is loop-invariant.
    pub(super) fn collapse_invariant_wave_waterfalls(&mut self, effects: &[Effect]) -> bool {
        let n_blocks = self.blocks.len();
        if n_blocks < 3 {
            return false;
        }
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n_blocks];
        for (b, blk) in self.blocks.iter().enumerate() {
            for &s in successors(blk.term).iter() {
                preds[s].push(b);
            }
        }
        let mut uses = vec![0u32; self.insts.len()];
        for blk in &self.blocks {
            for &id in blk.phis.iter().chain(&blk.body) {
                for_each_operand(&self.insts[id as usize].op, |v| {
                    if let V::Inst(u) = v {
                        uses[u as usize] += 1;
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(c), _, _)) = blk.term {
                uses[c as usize] += 1;
            }
        }

        let mut repl: Vec<Option<V>> = vec![None; self.insts.len()];
        let mut any = false;

        for hdr in 1..n_blocks {
            if preds[hdr].len() != 2 {
                continue;
            }
            let pre = if preds[hdr][0] == hdr && preds[hdr][1] != hdr {
                preds[hdr][1]
            } else if preds[hdr][1] == hdr && preds[hdr][0] != hdr {
                preds[hdr][0]
            } else {
                continue;
            };
            if !matches!(self.blocks[pre].term, Some(Term::Br(t)) if t == hdr) {
                continue;
            }
            let Some(Term::CondBr(cond_v, t_blk, f_blk)) = self.blocks[hdr].term else {
                continue;
            };
            let (cont_on_true, exit_b) = if t_blk == hdr && f_blk != hdr {
                (true, f_blk)
            } else if f_blk == hdr && t_blk != hdr {
                (false, t_blk)
            } else {
                continue;
            };
            if self.blocks[hdr].phis.is_empty() {
                continue;
            }

            let effects_ok = self.blocks[hdr].body.iter().all(|&id| match self.class(effects, id) {
                Effect::Pure | Effect::Reads => true,
                Effect::Lanes => self.wave_rlf_arg(V::Inst(id)).is_some(),
                Effect::Writes => false,
            });
            if !effects_ok {
                continue;
            }

            let mut in_hdr = vec![false; self.insts.len()];
            for &id in self.blocks[hdr].phis.iter().chain(&self.blocks[hdr].body) {
                in_hdr[id as usize] = true;
            }

            let two_arm = |phi_id: u32| -> Option<(V, V)> {
                let Op::Phi(inc) = &self.insts[phi_id as usize].op else {
                    return None;
                };
                if inc.len() != 2 {
                    return None;
                }
                if inc[0].1 == pre && inc[1].1 == hdr {
                    Some((inc[0].0, inc[1].0))
                } else if inc[1].1 == pre && inc[0].1 == hdr {
                    Some((inc[1].0, inc[0].0))
                } else {
                    None
                }
            };

            let mut counter: Option<(u32, u32, u32)> = None;
            let mut acc_phis: Vec<(u32, u32)> = Vec::new();
            let mut match_cond: Option<V> = None;
            let mut phis_ok = true;
            for &phi_id in &self.blocks[hdr].phis {
                let Some((pre_v, back_v)) = two_arm(phi_id) else {
                    phis_ok = false;
                    break;
                };
                if let Some((w, 0)) = self.int_k(pre_v)
                    && let V::Inst(next_id) = back_v
                    && in_hdr[next_id as usize]
                    && let Op::Bin(Bin::Add, a, b) = self.insts[next_id as usize].op
                    && ((a == V::Inst(phi_id) && self.int_k(b) == Some((w, 1)))
                        || (b == V::Inst(phi_id) && self.int_k(a) == Some((w, 1))))
                {
                    if counter.is_some() {
                        phis_ok = false;
                        break;
                    }
                    counter = Some((phi_id, w, next_id));
                    continue;
                }
                let V::Inst(upd_id) = back_v else {
                    phis_ok = false;
                    break;
                };
                let Op::Select(sel_c, _, sel_f) = self.insts[upd_id as usize].op else {
                    phis_ok = false;
                    break;
                };
                if !in_hdr[upd_id as usize] || sel_f != V::Inst(phi_id) {
                    phis_ok = false;
                    break;
                }
                match match_cond {
                    None => match_cond = Some(sel_c),
                    Some(prev_c) if prev_c == sel_c => {}
                    Some(_) => {
                        phis_ok = false;
                        break;
                    }
                }
                acc_phis.push((phi_id, upd_id));
            }
            if !phis_ok {
                continue;
            }
            let Some((i_phi, cnt_w, i_next)) = counter else {
                continue;
            };
            if acc_phis.is_empty() != match_cond.is_none() {
                continue;
            }

            let V::Inst(cond_id) = cond_v else {
                continue;
            };
            let is_bound = |v: V| -> bool {
                let V::Inst(id) = v else { return false };
                let Op::Cmp(p, x, y) = self.insts[id as usize].op else {
                    return false;
                };
                let next_v = V::Inst(i_next);
                if cont_on_true {
                    match (p, x == next_v, y == next_v) {
                        (pred::IULT, true, false) => {
                            self.int_k(y).is_some_and(|(w, k)| w == cnt_w && k >= 64)
                        }
                        (pred::IULE, true, false) => {
                            self.int_k(y).is_some_and(|(w, k)| w == cnt_w && k >= 63)
                        }
                        (pred::IUGT, false, true) => {
                            self.int_k(x).is_some_and(|(w, k)| w == cnt_w && k >= 64)
                        }
                        (pred::IUGE, false, true) => {
                            self.int_k(x).is_some_and(|(w, k)| w == cnt_w && k >= 63)
                        }
                        _ => false,
                    }
                } else {
                    match (p, x == next_v, y == next_v) {
                        (pred::IUGE, true, false) => {
                            self.int_k(y).is_some_and(|(w, k)| w == cnt_w && k >= 64)
                        }
                        (pred::IUGT, true, false) => {
                            self.int_k(y).is_some_and(|(w, k)| w == cnt_w && k >= 63)
                        }
                        (pred::IULE, false, true) => {
                            self.int_k(x).is_some_and(|(w, k)| w == cnt_w && k >= 64)
                        }
                        (pred::IULT, false, true) => {
                            self.int_k(x).is_some_and(|(w, k)| w == cnt_w && k >= 63)
                        }
                        _ => false,
                    }
                }
            };
            let mut conjs = Vec::new();
            let mut branch_ok = false;
            match self.insts[cond_id as usize].op {
                Op::Bin(Bin::And, ca, cb) if cont_on_true => {
                    let no_match = if is_bound(cb) {
                        Some(ca)
                    } else if is_bound(ca) {
                        Some(cb)
                    } else {
                        None
                    };
                    if let (Some(no_match), Some(mc)) = (no_match, match_cond) {
                        self.flatten_bool_and(mc, &mut conjs, 0);
                        let mut neg_conjs = Vec::new();
                        if self.collect_negated_conjuncts(no_match, &mut neg_conjs, 0)
                            && conjs.len() == neg_conjs.len()
                            && conjs.iter().all(|c| neg_conjs.contains(c))
                            && neg_conjs.iter().all(|c| conjs.contains(c))
                        {
                            branch_ok = true;
                        }
                    }
                }
                Op::Bin(Bin::Or, ca, cb) if !cont_on_true => {
                    let pos_match = if is_bound(cb) {
                        Some(ca)
                    } else if is_bound(ca) {
                        Some(cb)
                    } else {
                        None
                    };
                    if let Some(pm) = pos_match {
                        self.flatten_bool_and(pm, &mut conjs, 0);
                        if let Some(mc) = match_cond {
                            let mut mc_conjs = Vec::new();
                            self.flatten_bool_and(mc, &mut mc_conjs, 0);
                            branch_ok = conjs.len() == mc_conjs.len()
                                && conjs.iter().all(|c| mc_conjs.contains(c))
                                && mc_conjs.iter().all(|c| conjs.contains(c));
                        } else {
                            branch_ok = !conjs.is_empty();
                        }
                    }
                }
                _ => {}
            }
            if !branch_ok {
                continue;
            }

            let conjuncts_ok = conjs.iter().all(|&c| {
                let V::Inst(cid) = c else { return false };
                let Op::Cmp(pred::EQ, lhs, rhs) = self.insts[cid as usize].op else {
                    return false;
                };
                let inv_lhs = !matches!(lhs, V::Inst(i) if in_hdr[i as usize]);
                let inv_rhs = !matches!(rhs, V::Inst(i) if in_hdr[i as usize]);
                (inv_rhs && self.strip_rlf_eq(&in_hdr, lhs, rhs, 0))
                    || (inv_lhs && self.strip_rlf_eq(&in_hdr, rhs, lhs, 0))
            });
            if !conjuncts_ok {
                continue;
            }

            if uses[i_phi as usize] != 1
                || acc_phis.iter().any(|&(acc, _)| uses[acc as usize] != 1)
            {
                continue;
            }

            let mut is_upd = vec![false; self.insts.len()];
            let mut roots = Vec::new();
            for &(_, upd_id) in &acc_phis {
                is_upd[upd_id as usize] = true;
                let Op::Select(_, val_m, _) = self.insts[upd_id as usize].op else {
                    unreachable!();
                };
                roots.push(val_m);
            }
            let mut ext_uses = vec![0u32; self.insts.len()];
            for &id in self.blocks[hdr].phis.iter().chain(&self.blocks[hdr].body) {
                ext_uses[id as usize] = uses[id as usize];
            }
            for &id in self.blocks[hdr].phis.iter().chain(&self.blocks[hdr].body) {
                for_each_operand(&self.insts[id as usize].op, |v| {
                    if let V::Inst(u) = v
                        && in_hdr[u as usize]
                    {
                        ext_uses[u as usize] -= 1;
                    }
                });
            }
            if let Term::CondBr(V::Inst(c), _, _) = self.blocks[hdr].term.unwrap()
                && in_hdr[c as usize]
            {
                ext_uses[c as usize] -= 1;
            }
            if ext_uses[i_phi as usize] != 0
                || ext_uses[i_next as usize] != 0
                || acc_phis.iter().any(|&(acc, _)| ext_uses[acc as usize] != 0)
            {
                continue;
            }
            for &id in &self.blocks[hdr].body {
                if !is_upd[id as usize] && ext_uses[id as usize] > 0 {
                    roots.push(V::Inst(id));
                }
            }

            let mut hoist_mark = vec![false; self.insts.len()];
            let mut stack = roots;
            let mut payload_ok = true;
            while let Some(v) = stack.pop() {
                let V::Inst(id) = v else { continue };
                if !in_hdr[id as usize] || hoist_mark[id as usize] {
                    continue;
                }
                if matches!(self.insts[id as usize].op, Op::Phi(..))
                    || is_upd[id as usize]
                    || matches!(self.class(effects, id), Effect::Lanes | Effect::Writes)
                {
                    payload_ok = false;
                    break;
                }
                hoist_mark[id as usize] = true;
                for_each_operand(&self.insts[id as usize].op, |op| stack.push(op));
            }
            if !payload_ok {
                continue;
            }

            let hoisted: Vec<u32> = self.blocks[hdr]
                .body
                .iter()
                .copied()
                .filter(|&id| hoist_mark[id as usize])
                .collect();
            self.blocks[pre].body.extend(hoisted);
            for &(_, upd_id) in &acc_phis {
                let Op::Select(_, val_m, _) = self.insts[upd_id as usize].op else {
                    unreachable!();
                };
                repl[upd_id as usize] = Some(val_m);
            }

            self.blocks[pre].term = Some(Term::Br(exit_b));
            for &phi_id in &self.blocks[exit_b].phis {
                if let Op::Phi(inc) = &mut self.insts[phi_id as usize].op {
                    for (_, b) in inc.iter_mut() {
                        if *b == hdr {
                            *b = pre;
                        }
                    }
                }
            }
            self.blocks[hdr].phis.clear();
            self.blocks[hdr].body.clear();
            self.blocks[hdr].term = Some(Term::Ret);
            preds[hdr].clear();
            preds[exit_b].retain(|&p| p != hdr);
            preds[exit_b].push(pre);
            any = true;
        }

        if !any {
            return false;
        }
        for inst in &mut self.insts {
            map_operands(&mut inst.op, |v| resolve(&repl, v));
        }
        for blk in &mut self.blocks {
            if let Some(Term::CondBr(c, t, f)) = blk.term {
                blk.term = Some(Term::CondBr(resolve(&repl, c), t, f));
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::opt::ALL;
    use super::super::pred;
    use super::*;

    struct HeapTestKit {
        m: Module,
        f_heap: V,
        f_ann: V,
        f_load: V,
        f_store: V,
        b_then: usize,
        b_else: usize,
        b_join: usize,
        uav_ann: V,
        props_tex2d: V,
        props_texcube: V,
        k0: V,
        k1: V,
        k68: V,
        k69: V,
        k216: V,
        k218: V,
        no: V,
        all_mask: V,
        undef_i32: V,
        f32t: Ty,
    }

    fn heap_test_kit() -> HeapTestKit {
        let mut m = Module::default();
        let void = m.void();
        let i1t = m.int(1);
        let i8t = m.int(8);
        let i32t = m.int(32);
        let f32t = m.float();
        let ptr_i8 = m.ptr(i8t);
        let handle_ty = m.named_struct("dx.types.Handle", vec![ptr_i8]);
        let props_ty = m.named_struct("dx.types.ResourceProperties", vec![i32t, i32t]);
        let res_ret = m.named_struct("dx.types.ResRet.f32", vec![f32t, f32t, f32t, f32t, i32t]);

        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);

        let f_heap_ty = m.func_ty(handle_ty, vec![i32t, i32t, i1t, i1t]);
        m.ptr(f_heap_ty);
        let f_heap = m.function("dx.op.createHandleFromHeap", f_heap_ty, Some(Attr::ReadNone), false);

        let f_ann_ty = m.func_ty(handle_ty, vec![i32t, handle_ty, props_ty]);
        m.ptr(f_ann_ty);
        let f_ann = m.function("dx.op.annotateHandle", f_ann_ty, Some(Attr::ReadNone), false);

        let f_tid_ty = m.func_ty(i32t, vec![i32t, i32t]);
        m.ptr(f_tid_ty);
        let f_tid = m.function("dx.op.threadId.i32", f_tid_ty, Some(Attr::ReadNone), false);

        let f_load_ty = m.func_ty(res_ret, vec![i32t, handle_ty, i32t, i32t]);
        m.ptr(f_load_ty);
        let f_load = m.function("dx.op.bufferLoad.f32", f_load_ty, Some(Attr::ReadOnly), false);

        let f_store_ty = m.func_ty(void, vec![i32t, handle_ty, i32t, i32t, f32t, f32t, f32t, f32t, i8t]);
        m.ptr(f_store_ty);
        let f_store = m.function("dx.op.bufferStore.f32", f_store_ty, Some(Attr::NoUnwind), false);

        let b_entry = m.new_block();
        let b_then = m.new_block();
        let b_else = m.new_block();
        let b_join = m.new_block();

        let (k0, k1, k7, k68, k69, k93, k216, k218) = (
            m.i32(0),
            m.i32(1),
            m.i32(7),
            m.i32(68),
            m.i32(69),
            m.i32(93),
            m.i32(216),
            m.i32(218),
        );
        let (no, all_mask) = (m.bool(false), m.i8(15));
        let undef_i32 = m.undef(i32t);

        let p2_0 = m.i32(2);
        let p5_0 = m.i32(5);
        let p_fmt = m.i32(1033);
        let p_uav = m.i32(11 | 0x1000);
        let props_tex2d = m.aggregate(props_ty, &[p2_0, p_fmt]);
        let props_texcube = m.aggregate(props_ty, &[p5_0, p_fmt]);
        let props_uav = m.aggregate(props_ty, &[p_uav, k0]);

        let tid = m.call(b_entry, f_tid, vec![k93, k0]);
        let cond = m.cmp(b_entry, pred::EQ, tid, k0);
        let uav_h = m.call(b_entry, f_heap, vec![k218, k7, no, no]);
        let uav_ann = m.call(b_entry, f_ann, vec![k216, uav_h, props_uav]);
        m.terminate(b_entry, Term::CondBr(cond, b_then, b_else));

        HeapTestKit {
            m,
            f_heap,
            f_ann,
            f_load,
            f_store,
            b_then,
            b_else,
            b_join,
            uav_ann,
            props_tex2d,
            props_texcube,
            k0,
            k1,
            k68,
            k69,
            k216,
            k218,
            no,
            all_mask,
            undef_i32,
            f32t,
        }
    }

    #[test]
    fn hoist_heap_handles_never_merges_conflicting_resource_properties() {
        let mut k = heap_test_kit();
        let idx_conflict = k.m.i32(12);
        let idx_same = k.m.i32(24);

        let load_from = |m: &mut Module, blk: usize, idx: V, props: V| -> V {
            let h = m.call(blk, k.f_heap, vec![k.k218, idx, k.no, k.no]);
            let a = m.call(blk, k.f_ann, vec![k.k216, h, props]);
            let ld = m.call(blk, k.f_load, vec![k.k68, a, k.k0, k.undef_i32]);
            m.extract(blk, ld, 0)
        };

        // Incompatible resource properties on `idx_conflict` (Texture2D vs TextureCube),
        // plus compatible properties on `idx_same` (both Texture2D).
        let v_then_c = load_from(&mut k.m, k.b_then, idx_conflict, k.props_tex2d);
        let v_then_s = load_from(&mut k.m, k.b_then, idx_same, k.props_tex2d);
        let sum_then = k.m.bin(k.b_then, Bin::Add, v_then_c, v_then_s);
        k.m.terminate(k.b_then, Term::Br(k.b_join));

        let v_else_c = load_from(&mut k.m, k.b_else, idx_conflict, k.props_texcube);
        let v_else_s = load_from(&mut k.m, k.b_else, idx_same, k.props_tex2d);
        let sum_else = k.m.bin(k.b_else, Bin::Add, v_else_c, v_else_s);
        k.m.terminate(k.b_else, Term::Br(k.b_join));

        let res = k.m.phi(k.b_join, k.f32t);
        k.m.set_phi(res, vec![(sum_then, k.b_then), (sum_else, k.b_else)]);
        k.m.call(
            k.b_join,
            k.f_store,
            vec![k.k69, k.uav_ann, k.k0, k.k1, res, res, res, res, k.all_mask],
        );
        k.m.terminate(k.b_join, Term::Ret);

        k.m.optimise(ALL);

        let mut heap_handles: Vec<u32> = Vec::new();
        let mut annots_by_handle: HashMap<u32, HashSet<V>> = HashMap::new();
        let mut non_annot_users = 0usize;

        for blk in &k.m.blocks {
            for &id in &blk.body {
                if let Op::Call(f, _) = &k.m.insts[id as usize].op
                    && k.m.funcs[*f as usize].name == "dx.op.createHandleFromHeap"
                {
                    heap_handles.push(id);
                }
            }
        }
        let handle_set: HashSet<u32> = heap_handles.iter().copied().collect();
        for blk in &k.m.blocks {
            for &id in blk.phis.iter().chain(&blk.body) {
                if let Op::Call(f, args) = &k.m.insts[id as usize].op
                    && k.m.funcs[*f as usize].name == "dx.op.annotateHandle"
                    && let Some(&V::Inst(h)) = args.get(1)
                    && handle_set.contains(&h)
                    && let Some(&props) = args.get(2)
                {
                    annots_by_handle.entry(h).or_default().insert(props);
                    continue;
                }
                for_each_operand(&k.m.insts[id as usize].op, |v| {
                    if let V::Inst(h) = v
                        && handle_set.contains(&h)
                    {
                        non_annot_users += 1;
                    }
                });
            }
        }

        assert_eq!(non_annot_users, 0);
        for &h in &heap_handles {
            let props = annots_by_handle.get(&h).map_or(0, HashSet::len);
            assert!(props <= 1, "handle {h} has {props} distinct ResourceProperties");
        }
        // Expect 4 handles total: `uav_h`, merged `idx_same` (Texture2D), and unmerged
        // `idx_conflict` handles (Texture2D in `then`, TextureCube in `else`).
        assert_eq!(heap_handles.len(), 4, "incompatible resource properties must not merge");
        assert!(!k.m.write().is_empty());
    }

    #[test]
    fn hoist_heap_handles_excludes_handles_with_non_annotate_users() {
        let mut k = heap_test_kit();
        let k12 = k.m.i32(12);

        // `h_then` is consumed directly by `bufferLoad` (non-`annotateHandle` user) as well as
        // `annotateHandle`, so it must be excluded from hoisting/merging with `h_else`.
        let h_then = k.m.call(k.b_then, k.f_heap, vec![k.k218, k12, k.no, k.no]);
        let _ = k.m.call(k.b_then, k.f_ann, vec![k.k216, h_then, k.props_tex2d]);
        let ld_then = k.m.call(k.b_then, k.f_load, vec![k.k68, h_then, k.k0, k.undef_i32]);
        let v_then = k.m.extract(k.b_then, ld_then, 0);
        k.m.terminate(k.b_then, Term::Br(k.b_join));

        let h_else = k.m.call(k.b_else, k.f_heap, vec![k.k218, k12, k.no, k.no]);
        let a_else = k.m.call(k.b_else, k.f_ann, vec![k.k216, h_else, k.props_tex2d]);
        let ld_else = k.m.call(k.b_else, k.f_load, vec![k.k68, a_else, k.k0, k.undef_i32]);
        let v_else = k.m.extract(k.b_else, ld_else, 0);
        k.m.terminate(k.b_else, Term::Br(k.b_join));

        let res = k.m.phi(k.b_join, k.f32t);
        k.m.set_phi(res, vec![(v_then, k.b_then), (v_else, k.b_else)]);
        k.m.call(
            k.b_join,
            k.f_store,
            vec![k.k69, k.uav_ann, k.k0, k.k1, res, res, res, res, k.all_mask],
        );
        k.m.terminate(k.b_join, Term::Ret);

        k.m.optimise(ALL);

        let heap_count = k
            .m
            .blocks
            .iter()
            .flat_map(|b| b.body.iter())
            .filter(|&&id| {
                matches!(&k.m.insts[id as usize].op, Op::Call(f, _) if k.m.funcs[*f as usize].name == "dx.op.createHandleFromHeap")
            })
            .count();
        assert_eq!(heap_count, 3, "handle with non-annotateHandle user must not be merged");
    }

    #[test]
    fn merge_never_merges_dominated_conflicting_resource_properties() {
        let mut k = heap_test_kit();
        let k12 = k.m.i32(12);
        let b_sub = k.m.new_block();

        let h_then = k.m.call(k.b_then, k.f_heap, vec![k.k218, k12, k.no, k.no]);
        let a_then = k.m.call(k.b_then, k.f_ann, vec![k.k216, h_then, k.props_tex2d]);
        let ld_then = k.m.call(k.b_then, k.f_load, vec![k.k68, a_then, k.k0, k.undef_i32]);
        let v_then = k.m.extract(k.b_then, ld_then, 0);
        k.m.terminate(k.b_then, Term::Br(b_sub));

        // `b_sub` is dominated by `b_then` (and by block 0 after `hoist_heap_handles`),
        // so `opt.rs::merge` (`REUSE`) sees the dominating Texture2D handle when visiting
        // `h_cube1` and `h_cube2`. Neither cube handle may merge into Texture2D, while
        // `h_cube2` may merge into `h_cube1`.
        let h_cube1 = k.m.call(b_sub, k.f_heap, vec![k.k218, k12, k.no, k.no]);
        let a_cube1 = k.m.call(b_sub, k.f_ann, vec![k.k216, h_cube1, k.props_texcube]);
        let ld_cube1 = k.m.call(b_sub, k.f_load, vec![k.k68, a_cube1, k.k0, k.undef_i32]);
        let v_cube1 = k.m.extract(b_sub, ld_cube1, 0);

        let h_cube2 = k.m.call(b_sub, k.f_heap, vec![k.k218, k12, k.no, k.no]);
        let a_cube2 = k.m.call(b_sub, k.f_ann, vec![k.k216, h_cube2, k.props_texcube]);
        let ld_cube2 = k.m.call(b_sub, k.f_load, vec![k.k68, a_cube2, k.k1, k.undef_i32]);
        let v_cube2 = k.m.extract(b_sub, ld_cube2, 0);

        let v_sub = k.m.bin(b_sub, Bin::Add, v_then, v_cube1);
        let v_sub = k.m.bin(b_sub, Bin::Add, v_sub, v_cube2);
        k.m.terminate(b_sub, Term::Br(k.b_join));

        let h_else = k.m.call(k.b_else, k.f_heap, vec![k.k218, k12, k.no, k.no]);
        let a_else = k.m.call(k.b_else, k.f_ann, vec![k.k216, h_else, k.props_tex2d]);
        let ld_else = k.m.call(k.b_else, k.f_load, vec![k.k68, a_else, k.k0, k.undef_i32]);
        let v_else = k.m.extract(k.b_else, ld_else, 0);
        k.m.terminate(k.b_else, Term::Br(k.b_join));

        let res = k.m.phi(k.b_join, k.f32t);
        k.m.set_phi(res, vec![(v_sub, b_sub), (v_else, k.b_else)]);
        k.m.call(
            k.b_join,
            k.f_store,
            vec![k.k69, k.uav_ann, k.k0, k.k1, res, res, res, res, k.all_mask],
        );
        k.m.terminate(k.b_join, Term::Ret);

        k.m.optimise(ALL);

        let tree = k.m.dominator_tree();
        let (is_heap, annots) = k.m.heap_handle_annots(&tree.order);
        let heap_count = is_heap.iter().filter(|&&h| h).count();
        assert_eq!(heap_count, 3, "expected 1 UAV + 1 Texture2D + 1 TextureCube handle");
        for (id, &is_h) in is_heap.iter().enumerate() {
            if is_h {
                assert!(
                    matches!(annots[id], HandleAnnot::One(_)),
                    "handle {id} must retain a single unique annotateHandle"
                );
            }
        }
    }
}
