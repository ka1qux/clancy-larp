//! What the programs of traced light are told of the title's persistent places, which they name by the records of what a ray hit
//! (`shaders/pt/pt_hits.hlsli`): whether a place shows bytes or a picture, and where its bytes begin and end.
//!
//! Nothing here runs, and nothing is kept, unless light is traced ([`super::super::pt`]). Whoever writes a place counts its turn up, and a texture of the
//! files that comes or goes changes what the place waits for: so a look over those two numbers finds what is new, and only that is read again.
use std::sync::Arc;
use std::sync::atomic::Ordering::*;

use super::super::decode::{BUFFER, Form};
use super::super::records::{self, Says, Words};
use super::super::textures::Tex;
use super::{Keep, RawView, SHARDS, TITLE, Views};
use crate::title::get;
use windows::Win32::Graphics::Direct3D12::*;

/// As the programs read it: twelve bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Line {
    /// The kind in the highest byte, and [`THERE`].
    head: u32,
    /// Bytes: how far the first one is behind the card's view. Numbers: how many bytes one has.
    pub(crate) shift: u32,
    pub(crate) bytes: u32,
}

pub(crate) const BYTES: u32 = 1;
pub(crate) const PICTURE: u32 = 2;
pub(crate) const NUMBERS: u32 = 3;
/// Programs may read it whenever they like. (A texture of ours may be drawn into just then: it is a picture, but not there.)
const THERE: u32 = 1 << 16;
const R32_UINT: u32 = 42;

#[cfg(test)]
thread_local! {
    /// A test's texture in this place counts as one of the files: nobody draws into it.
    pub(crate) static OF_FILES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

impl Line {
    fn new(kind: u32, there: bool, shift: u32, bytes: u64) -> Line {
        Line { head: kind << 24 | if there { THERE } else { 0 }, shift, bytes: bytes.min(u64::from(u32::MAX)) as u32 }
    }

    pub(crate) fn is(&self, kind: u32, least: u32) -> bool {
        self.head >> 24 == kind && self.bytes >= least
    }
}

/// Places looked at together. What changed is told by pages.
pub(crate) const PAGE: usize = 1024;

/// The lines of all places.
#[derive(Default)]
pub(crate) struct Lines {
    first: u64,
    all: Vec<Line>,
    seen: Vec<u64>,
    /// How often a page changed.
    pub(crate) pages: Vec<u32>,
}

impl Lines {
    pub(crate) fn all(&self) -> &[Line] {
        &self.all
    }
}

impl Views {
    /// Where the processor writes a slot's view.
    pub(in crate::render) fn place_of(&self, slot: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        self.seen.at(slot)
    }

    /// What changes when the place shows something else.
    fn state_of(&self, place: usize) -> u64 {
        // (Never 0, which stands for one nobody looked at.)
        (u64::from(self.turns[place].load(Acquire)) | u64::from(self.waits[place].load(Acquire)) << 32) + 1
    }

    /// The line of one place. `first`: where the title has the records of all of them.
    ///
    /// # Safety
    /// The title's records are at `first`.
    pub(in crate::render) unsafe fn place_line(&self, first: u64, place: u32) -> Line {
        if place == 0 || place >= TITLE {
            return Line::default();
        }
        let _making = self.places.making(place);
        // SAFETY: by contract.
        self.line_of(place, &unsafe { get::<Words>(first as usize + 32 * place as usize) })
    }

    /// (Whoever asks has the place for himself.)
    fn line_of(&self, place: u32, record: &Words) -> Line {
        // (What borrows another's slot has no view in its own.)
        if self.of(place) != place {
            return Line::default();
        }
        if let Some(keep) = self.keeps[place as usize % SHARDS].lock().unwrap_or_else(|e| e.into_inner()).get(&place) {
            let flat = match keep {
                Keep::File(t) => (t.words[1] == 4).then_some(true),
                Keep::Ours(_, Some(_)) => None,
                Keep::Ours(t, None) => {
                    let words = match records::read(&self.shapes, record) {
                        Some(Says::Shader { desc, .. }) => desc,
                        Some(Says::Placed { unordered: false, desc, .. }) => desc[..10].try_into().ok(),
                        _ => return Line::default(),
                    };
                    t.view(words.as_ref(), false).filter(|(w, _)| w[1] == 4).map(|_| false)
                }
            };
            #[cfg(test)]
            let flat = flat.map(|there| there || OF_FILES.get() == place);
            return flat.map_or_else(Line::default, |there| Line::new(PICTURE, there, 0, 0));
        }
        if self.va(place) == 0 {
            return Line::default();
        }
        let RawView::Buffer(v) = self.raw_view_of(record) else { return Line::default() };
        // (The card's view ends where its window does.)
        let room = self.space.room(v.address);
        match v.form {
            _ if v.unordered => Line::default(),
            Form::Raw => Line::new(BYTES, true, v.shift, v.bytes().min(room).saturating_sub(v.shift.into())),
            Form::Typed { format: R32_UINT, .. } => Line::new(NUMBERS, true, 4, v.own_bytes().min(room)),
            Form::Typed { .. } => Line::default(),
        }
    }

    /// Brings all lines up to date.
    ///
    /// # Safety
    /// As [`Self::place_line`].
    pub(in crate::render) unsafe fn look(&self, first: u64, lines: &mut Lines) {
        let most = TITLE as usize;
        if lines.first != first || lines.all.len() != most {
            *lines = Lines { first, all: vec![Line::default(); most], seen: vec![0; most], pages: vec![1; most.div_ceil(PAGE)] };
        }
        for (page, (seen, all)) in lines.seen.chunks_mut(PAGE).zip(lines.all.chunks_mut(PAGE)).enumerate() {
            let mut any = false;
            for (i, (seen, line)) in seen.iter_mut().zip(all).enumerate() {
                let place = page * PAGE + i;
                let now = self.state_of(place);
                if *seen == now {
                    continue;
                }
                // SAFETY: by contract.
                let new = unsafe { self.place_line(first, place as u32) };
                any |= new != *line;
                *line = new;
                // (Written meanwhile: once more the next time.)
                *seen = if self.state_of(place) == now { now } else { 0 };
            }
            if any {
                lines.pages[page] = lines.pages[page].wrapping_add(1);
            }
        }
    }

    /// Whether the place shows a texture, and which of ours.
    pub(in crate::render) fn picture_in(&self, place: u32) -> Option<Option<Arc<Tex>>> {
        self.keeps[place as usize % SHARDS].lock().unwrap_or_else(|e| e.into_inner()).get(&place).map(|k| match k {
            Keep::Ours(t, _) => Some(t.clone()),
            Keep::File(_) => None,
        })
    }

    /// Writes a view that shows nothing, of the kind a program expects.
    pub(in crate::render) fn shows_nothing(&self, slot: u32, kind: u32) {
        use windows::Win32::Graphics::Dxgi::Common::*;
        let (dimension, format) = match kind {
            PICTURE => (D3D12_SRV_DIMENSION_TEXTURE2D, DXGI_FORMAT_R16G16B16A16_FLOAT),
            BYTES => (D3D12_SRV_DIMENSION_BUFFER, DXGI_FORMAT_R32_TYPELESS),
            NUMBERS => (D3D12_SRV_DIMENSION_BUFFER, DXGI_FORMAT_R32_UINT),
            _ => (D3D12_SRV_DIMENSION_TEXTURE1D, DXGI_FORMAT_R16G16B16A16_FLOAT),
        };
        let what = match kind {
            BYTES | NUMBERS => D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV { NumElements: 1, Flags: if kind == BYTES { D3D12_BUFFER_SRV_FLAG_RAW } else { D3D12_BUFFER_SRV_FLAG_NONE }, ..Default::default() },
            },
            PICTURE => D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
            _ => D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture1D: D3D12_TEX1D_SRV { MipLevels: 1, ..Default::default() } },
        };
        let desc = D3D12_SHADER_RESOURCE_VIEW_DESC { Format: format, ViewDimension: dimension, Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, Anonymous: what };
        // SAFETY: a view of nothing, in our own heap.
        unsafe { self.device.CreateShaderResourceView(None, Some(&desc), self.place_of(slot)) };
    }
}

const _: () = assert!(size_of::<Line>() == 12 && BUFFER == 1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_says_what_the_programs_ask_for() {
        let bytes = Line::new(BYTES, true, 8, 120);
        assert_eq!(bytes, Line { head: 0x0101_0000, shift: 8, bytes: 120 });
        assert!(bytes.is(BYTES, 120) && !bytes.is(BYTES, 121) && !bytes.is(NUMBERS, 0));
        assert_eq!(Line::new(PICTURE, false, 0, 0).head, 0x0200_0000);
        assert!(!Line::default().is(BYTES, 0) && Line::new(NUMBERS, true, 4, 1 << 40).bytes == u32::MAX);
    }
}
