//! Persistent places that show a structure for rays (`docs/PC_RENDER.md`, "Structures for rays").
//!
//! Most programs get a structure by its address ([`super::super::recorder`]). Those that trace the lamps' shadows look it up in the heap, at the
//! number a lamp's record has, and only if the slot's shift is [`MARK`]: whatever else is in the slot misses. So the slot gets a view of the
//! structure, and the mark with it.
//!
//! The engine makes these views once, at the start, long before it builds anything there, and builds in the same place from then on. What is
//! written into the heap counts at once, for lists that are under way too. Sent through memory nothing was built in, a ray can stop a card for
//! good: so the slot shows a structure with nothing in it until the card is through with the first build, and again from the moment the
//! structure is given back or something else is built there. Which it is, is asked at each write and at every frame's end ([`Views::scenes_now`]).

use super::*;
use crate::render::rays::Rays;

/// The shift of a slot that shows a structure (`emit::SHIFT_STRUCTURE`).
pub(super) const MARK: u32 = 0x80;
/// The dimension of such a view.
pub(super) const STRUCTURE: u32 = 11;

struct Scene {
    /// Where the engine's structure is.
    address: u64,
    /// The one the slot shows (0: none, it has a view of nothing and no mark).
    shown: u64,
}

pub(super) struct Scenes {
    on: bool,
    rays: OnceLock<Arc<Rays>>,
    /// By their slots. (Whoever holds [`Places::making`] may lock this, and under it what has been built is asked for; never the other way round.)
    all: Mutex<Map<u32, Scene>>,
    /// How many there are: most writes of a slot need no lock.
    many: AtomicU32,
}

impl Scenes {
    /// `CLANCY_NATIVE_LIGHT_SCENES=0`: such a place shows an empty texture, and the lamps' rays miss.
    pub(super) fn new() -> Scenes {
        Scenes::switched(crate::engine::stays_on("CLANCY_NATIVE_LIGHT_SCENES"))
    }

    pub(super) fn switched(on: bool) -> Scenes {
        Scenes { on, rays: OnceLock::new(), all: Mutex::default(), many: AtomicU32::new(0) }
    }

    fn all(&self) -> MutexGuard<'_, Map<u32, Scene>> {
        self.all.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A copy of this record gets a view of its own: no program is ever led to a borrowed slot of this kind.
    #[inline]
    pub(super) fn keeps_apart(&self, w: &Words) -> bool {
        self.on && records::structure_of(w).is_some()
    }

    #[inline]
    pub(super) fn has(&self, slot: u32) -> bool {
        self.many.load(Relaxed) != 0 && self.all().contains_key(&slot)
    }
}

impl Views {
    /// Who knows what has been built.
    pub(crate) fn scenes_of(&self, rays: Arc<Rays>) {
        let _ = self.scenes.rays.set(rays);
        self.scenes_now();
    }

    /// The slot shows the structure at `address` from now on. `false`: it is to get a view of nothing. (Whoever calls this has
    /// [`Places::making`] of it, and its [`Views::turn`] is over.)
    pub(super) fn scene(&self, slot: u32, address: u64) -> bool {
        if !self.scenes.on || slot >= TITLE {
            return false;
        }
        let mut all = self.scenes.all();
        let mut scene = Scene { address, shown: 0 };
        let shows = self.show_scene(slot, &mut scene);
        all.insert(slot, scene);
        self.scenes.many.store(all.len() as u32, Relaxed);
        shows
    }

    /// The slot shows something else from now on. The mark goes before the view does.
    pub(super) fn no_scene(&self, slot: u32) {
        if self.scenes.many.load(Relaxed) == 0 {
            return;
        }
        let mut all = self.scenes.all();
        if all.remove(&slot).is_some() {
            self.scenes.many.store(all.len() as u32, Relaxed);
            self.shifts.put(slot, 0);
        }
    }

    /// The structure a slot with this one of the engine's is to show. `None`: rays hit nothing in this run.
    fn scene_for(&self, address: u64) -> Option<u64> {
        let rays = self.scenes.rays.get().filter(|r| r.on())?;
        Some(if rays.may_be_walked(address) { address } else { rays.nothing })
    }

    fn show_scene(&self, slot: u32, scene: &mut Scene) -> bool {
        let Some(at) = self.scene_for(scene.address) else { return false };
        if scene.shown != at {
            let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_UNKNOWN,
                ViewDimension: D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    RaytracingAccelerationStructure: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_SRV { Location: at },
                },
            };
            for h in [&self.plain, &self.seen] {
                // SAFETY: a view of a structure that is there, in our own heap.
                unsafe { self.device.CreateShaderResourceView(None, Some(&desc), h.at(slot)) };
            }
            if scene.shown == 0 {
                // (The mark is in the list alone: the slot's word has room for a few dwords' shift, and programs that take it from there read bytes.)
                self.says(slot, 0, 0, 0, 0);
                self.shifts.put(slot, MARK);
            }
            scene.shown = at;
        }
        true
    }

    /// Something was built, given back, or is old enough: each slot shows what it may.
    pub(crate) fn scenes_now(&self) {
        if self.scenes.many.load(Relaxed) == 0 {
            return;
        }
        let others: Vec<u32> = self.scenes.all().iter().filter(|(_, s)| self.scene_for(s.address).is_some_and(|at| at != s.shown)).map(|(&slot, _)| slot).collect();
        for slot in others {
            let _making = self.places.making(slot);
            // (It may show something else by now: then it is not among them any more.)
            if let Some(scene) = self.scenes.all().get_mut(&slot) {
                self.show_scene(slot, scene);
            }
        }
    }

    /// For people: every slot with a structure of the engine's, where that is, and what the slot shows.
    pub(crate) fn scenes_text(&self) -> String {
        let mut all: Vec<(u32, u64, u64)> = self.scenes.all().iter().map(|(&slot, s)| (slot, s.address, s.shown)).collect();
        all.sort_unstable();
        let nothing = self.scenes.rays.get().map_or(0, |r| r.nothing);
        let of = |(slot, address, shown): &(u32, u64, u64)| {
            let what = match *shown {
                0 => "no structure",
                at if at == *address => "it",
                at if at == nothing => "the empty one",
                _ => "another",
            };
            format!("{slot}: {address:#x}, shows {what}")
        };
        let first: Vec<String> = all.iter().take(16).map(of).collect();
        format!("{} ({})", all.len(), first.join("; "))
    }

    /// What slot `slot` shows: the engine's structure, and the one a ray goes through.
    pub(crate) fn scene_in(&self, slot: u32) -> Option<(u64, u64)> {
        self.scenes.all().get(&slot).map(|s| (s.address, s.shown))
    }
}

#[cfg(test)]
#[path = "views_scenes_tests.rs"]
mod tests;
