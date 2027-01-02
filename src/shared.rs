//! What every part of Outfit Tools shares: the game's wardrobe catalog (which kind each clothing
//! piece is, read once and topped up as pieces stream in), the NPC clothing index, streaming NPC
//! clothing sets, unlocking story-gated styles, and the one pipeline that puts an outfit on the
//! player (so two parts never dress the player at the same time).

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use viper::appearance::{Item, Outfit, APPLY_TIMEOUT_MS};
use viper::{Error, Game, Model, Result, ScriptHandle};
use viper_rt::command::{self as raw, Args};
use viper_rt::engine::{self, rd};
use viper_rt::layout::game as cmd;
use viper_rt::link::game_addr;
#[cfg(not(test))]
use viper_rt::sys;

/// How long to wait for NPC clothing sets before dressing the player anyway.
const SET_LOAD_MS: u64 = 12_000;
/// How long an applied outfit handle is kept while the game finishes dressing the ped.
const FREE_MS: u64 = 2_000;
/// Maximum number of pre-streamed `Outfit` handles kept resident and reused in place across
/// Home / Outside / Workout / companion preset swaps (zero re-creation, zero re-streaming).
const MAX_PREPARED: usize = 8;
const MAX_CATALOG_MISSES: usize = 4096;
const MAX_ALLOWED_CACHE: usize = 4096;

// --- Persistence -----------------------------------------------------------------------------------

/// The store calls the parts use, so their load/save code can be tested without the game.
pub trait StateStore {
    fn get_str(&self, key: &str) -> Option<String>;
    fn get_bool(&self, key: &str) -> Option<bool>;
    fn get_i64(&self, key: &str) -> Option<i64>;
    fn set_str(&mut self, key: &str, value: &str);
    fn set_bool(&mut self, key: &str, value: bool);
    fn set_i64(&mut self, key: &str, value: i64);
    fn remove_key(&mut self, key: &str);
    /// Keys starting with `prefix` (prefix removed) and their values.
    fn entries_with_prefix(&self, prefix: &str) -> Vec<(String, String)>;
}

impl StateStore for viper::Store<'_> {
    fn get_str(&self, key: &str) -> Option<String> {
        self.get(key)
    }
    fn get_bool(&self, key: &str) -> Option<bool> {
        viper::Store::get_bool(self, key)
    }
    fn get_i64(&self, key: &str) -> Option<i64> {
        viper::Store::get_i64(self, key)
    }
    fn set_str(&mut self, key: &str, value: &str) {
        let _ = self.set(key, value);
    }
    fn set_bool(&mut self, key: &str, value: bool) {
        let _ = self.set(key, value);
    }
    fn set_i64(&mut self, key: &str, value: i64) {
        let _ = self.set(key, value);
    }
    fn remove_key(&mut self, key: &str) {
        let _ = self.remove(key);
    }
    fn entries_with_prefix(&self, prefix: &str) -> Vec<(String, String)> {
        self.with_prefix(prefix)
    }
}

/// `hash:variant,hash:variant` (hash in hex), the form every saved outfit uses.
pub fn encode_items(items: &[Item]) -> String {
    let mut enc = String::new();
    for (idx, it) in items.iter().enumerate() {
        if idx > 0 {
            enc.push(',');
        }
        enc.push_str(&format!("{:08x}:{}", it.hash, it.variant));
    }
    enc
}

/// Reads [`encode_items`] text, skipping bad entries; sorted by hash and variant.
pub fn decode_items(raw: &str) -> Vec<Item> {
    let mut items = Vec::new();
    for tok in raw.split(',') {
        let mut parts = tok.split(':');
        let Some(h_s) = parts.next() else { continue };
        let Some(v_s) = parts.next() else { continue };
        let Ok(hash) = u32::from_str_radix(h_s.trim(), 16) else { continue };
        let Ok(variant) = v_s.trim().parse::<u32>() else { continue };
        items.push(Item { hash, variant });
    }
    items.sort_unstable_by_key(|i| (i.hash, i.variant));
    items
}

/// The entries of a VIper `store.txt` (a header, then `key<TAB>value` lines with `\\`, `\t`,
/// `\n` and `\r` escaped). Used to carry over the settings of the mods Outfit Tools replaced.
pub fn parse_store_text(text: &str) -> Vec<(String, String)> {
    fn unescape(s: &str) -> Option<String> {
        let mut out = String::with_capacity(s.len());
        let mut it = s.chars();
        while let Some(c) = it.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            out.push(match it.next()? {
                '\\' => '\\',
                't' => '\t',
                'n' => '\n',
                'r' => '\r',
                _ => return None,
            });
        }
        Some(out)
    }
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('\t').and_then(|(k, v)| Some((unescape(k)?, unescape(v)?))) else {
            continue;
        };
        if k.is_empty() {
            continue;
        }
        match out.iter_mut().find(|(ek, _)| *ek == k) {
            Some(e) => e.1 = v,
            None => out.push((k, v)),
        }
    }
    out
}

// --- Safe reads of game memory ---------------------------------------------------------------------

/// Cached committed/readable memory ranges (32 slots) so multi-table catalog scans (groups,
/// records, properties, tag arrays, and scattered `ItemDef*` pages) hit `VirtualQuery` once per
/// region instead of thrashing on every pointer chase.
#[derive(Default)]
pub struct SafeMem {
    regions: [(usize, usize); 32],
    len: usize,
    next: usize,
}

impl SafeMem {
    fn find_region(&self, p: usize) -> Option<(usize, usize)> {
        for &(lo, hi) in &self.regions[..self.len] {
            if (lo..hi).contains(&p) {
                return Some((lo, hi));
            }
        }
        None
    }

    fn remember_region(&mut self, lo: usize, hi: usize) {
        if self.len < self.regions.len() {
            self.regions[self.len] = (lo, hi);
            self.len += 1;
        } else {
            self.regions[self.next] = (lo, hi);
            self.next = (self.next + 1) % self.regions.len();
        }
    }

    fn ok(&mut self, at: usize, len: usize) -> bool {
        #[cfg(test)]
        {
            let _ = (at, len);
            return false;
        }
        #[cfg(not(test))]
        {
            if !(0x1_0000..0x7FFF_FFFE_0000).contains(&at) {
                return false;
            }
            let Some(end) = at.checked_add(len) else {
                return false;
            };
            let mut p = at;
            while p < end {
                let hi = match self.find_region(p) {
                    Some((_, hi)) => hi,
                    None => match sys::query(p) {
                        Some(r) if r.readable() => {
                            let hi = r.base.saturating_add(r.size);
                            self.remember_region(r.base, hi);
                            hi
                        }
                        _ => return false,
                    },
                };
                if hi <= p {
                    return false;
                }
                p = hi;
            }
            true
        }
    }

    pub fn get<T: Copy>(&mut self, at: usize) -> Option<T> {
        // SAFETY: range verified committed and readable via VirtualQuery.
        self.ok(at, core::mem::size_of::<T>()).then(|| unsafe { rd(at) })
    }

    fn text(&mut self, at: usize) -> Option<String> {
        let mut s = String::new();
        for i in 0..96 {
            match self.get::<u8>(at + i)? {
                0 => return (!s.is_empty()).then_some(s),
                c @ 0x20..=0x7e => s.push(c as char),
                _ => return None,
            }
        }
        None
    }
}

fn code_is(rva: u32, want: &[u8; 16]) -> bool {
    SafeMem::default().get::<[u8; 16]>(game_addr(rva)) == Some(*want)
}

// --- The wardrobe catalog (same verified sites as the Appearance Menu's `catalog.rs`) -----------

const NAMES_GLOBAL: u32 = 0x099F_ED10;
const PIECES_GLOBAL: u32 = 0x0AB5_66C0;
const PIECES_SITE: u32 = 0x041A_8CA2;
const PIECES_SITE_BYTES: [u8; 7] = [0x48, 0x8b, 0x0d, 0x67, 0x60, 0x85, 0x05];
const PIECE_SIZE: usize = 0x58;
const PIECE_PARENT: usize = 0x04;
const PIECE_VARIANT_COUNT: usize = 0x0C;
const PIECE_VARIANTS: usize = 0x10;
const PIECE_KIND: usize = 0x18;
const VARIANT_SIZE: usize = 0xB8;
const PROPS_OFF: usize = 0x30;
const PROP_COUNT_OFF: usize = 0x38;
const PROP_DEFAULT: u32 = 0x1C65_C1AA;
/// Piece property key carrying garment style/category tags (e.g. sports / track wear).
const PROP_TAG_KEY: u32 = 0xA947_3AB4;
const PROP_TAG_SPORTS_A: u32 = 0x3513_91B1;
const PROP_TAG_SPORTS_B: u32 = 0x18C3_233D;
const PROP_TAG_TRACK: u32 = 0x3435_5B73;
const USUAL_VARIANT: u32 = 0x44E2_1C90;
const TEMPLATES: [u32; 2] = [0x8D68_149D, 0xDC0F_0754];

// The KINDS table flags body/skin/head kinds (`KIND_KEPT != 0`): never clothing.
const KINDS_GLOBAL: u32 = 0x0AB5_67F8;
const KINDS_SITE_COUNT: u32 = 0x011D_6061;
const KINDS_SITE_COUNT_BYTES: [u8; 7] = [0x0f, 0xb7, 0x15, 0x98, 0x07, 0x98, 0x09];
const KINDS_SITE_LIST: u32 = 0x011D_606D;
const KINDS_SITE_LIST_BYTES: [u8; 7] = [0x4c, 0x8b, 0x05, 0x84, 0x07, 0x98, 0x09];
const KIND_SIZE: usize = 40;
const KIND_KEPT: usize = 0x20;

/// Parsed header of GTA VI's `PIECES_GLOBAL` SwissTable (`0x0AB5_66C0`, verified at `0x03E4A0BD`).
#[derive(Clone, Copy)]
struct PiecesTableHeader {
    records: usize,
    n: usize,
    groups: usize,
}

fn read_pieces_header(m: &mut SafeMem) -> Option<PiecesTableHeader> {
    #[cfg(test)]
    {
        let _ = m;
        return None;
    }
    #[cfg(not(test))]
    {
        let site = m.get::<[u8; 7]>(game_addr(PIECES_SITE))?;
        if site != PIECES_SITE_BYTES {
            return None;
        }
        let t = m.get::<usize>(game_addr(PIECES_GLOBAL))?;
        if m.get::<u8>(t + 0x28) != Some(1) {
            return None;
        }
        let records = m.get::<usize>(t + 0x10)?;
        let raw_n = m.get::<u32>(t + 0x18)?;
        let groups = m.get::<usize>(t + 0x20)?;
        let n = (raw_n & 0x0FFF_FFFF) as usize;
        if !n.is_power_of_two() || n > 0x1_0000 || records == 0 || groups == 0 {
            return None;
        }
        Some(PiecesTableHeader { records, n, groups })
    }
}

/// O(1) SwissTable probe into `PIECES_GLOBAL` matching GTA VI's exact lookup at `0x03E4A0BD`:
/// `h2 = hash & 0x7F`, `group = (hash >> 7) & (n - 1)`, `0xD0` group stride, stop on `0x80` EMPTY.
fn probe_piece_record(m: &mut SafeMem, hdr: PiecesTableHeader, hash: u32) -> Option<usize> {
    let mask = hdr.n - 1;
    let h2 = (hash & 0x7F) as u8;
    let mut g = ((hash >> 7) as usize) & mask;
    for _ in 0..hdr.n.min(64) {
        let base = hdr.groups + g * 0xD0;
        let ctrl = m.get::<[u8; 16]>(base)?;
        for (i, &c) in ctrl.iter().enumerate() {
            if c != h2 {
                continue;
            }
            let Some([slot_hash, index]) = m.get::<[u32; 2]>(base + 0x10 + 12 * i) else {
                continue;
            };
            if slot_hash != hash {
                continue;
            }
            let rec = hdr.records + index as usize * PIECE_SIZE;
            if (index as usize) < hdr.n * 16 && m.get::<u32>(rec) == Some(hash) {
                return Some(rec);
            }
        }
        if ctrl.contains(&0x80) {
            return None;
        }
        g = (g + 1) & mask;
    }
    None
}

/// Resolves a piece's kind directly via O(1) parent probes (no full-table scan).
fn resolve_kind_direct(m: &mut SafeMem, hdr: PiecesTableHeader, rec: usize) -> u32 {
    let mut at = Some(rec);
    for _ in 0..8 {
        let Some(r) = at else { break };
        if let Some(k) = m.get::<u32>(r + PIECE_KIND) {
            if k != 0 {
                return k;
            }
        }
        at = m
            .get::<u32>(r + PIECE_PARENT)
            .filter(|h| *h != 0)
            .and_then(|h| probe_piece_record(m, hdr, h));
    }
    0
}

/// Checks whether a piece (or ancestor) carries GTA VI's sports/track property via O(1) probes.
fn resolve_is_sports_direct(m: &mut SafeMem, hdr: PiecesTableHeader, rec: usize) -> bool {
    let mut at = Some(rec);
    for _ in 0..8 {
        let Some(r) = at else { break };
        let props = m.get::<usize>(r + PROPS_OFF).unwrap_or(0);
        let np = m.get::<u16>(r + PROP_COUNT_OFF).unwrap_or(0) as usize;
        if np <= 64 && props != 0 {
            for i in 0..np {
                let q = props + i * 24;
                if m.get::<u32>(q) == Some(PROP_TAG_KEY) {
                    let cnt = (m.get::<u32>(q + 12).unwrap_or(0) as usize).min(32);
                    let vals = m.get::<usize>(q + 16).unwrap_or(0);
                    if vals != 0 {
                        for j in 0..cnt {
                            if let Some(v) = m.get::<u32>(vals + 4 * j) {
                                if matches!(v, PROP_TAG_SPORTS_A | PROP_TAG_SPORTS_B | PROP_TAG_TRACK) {
                                    return true;
                                }
                            }
                        }
                    }
                }
            }
        }
        at = m
            .get::<u32>(r + PIECE_PARENT)
            .filter(|h| *h != 0)
            .and_then(|h| probe_piece_record(m, hdr, h));
    }
    false
}

/// Every piece of the live catalog: hash -> record address.
fn read_pieces_table(m: &mut SafeMem) -> Option<BTreeMap<u32, usize>> {
    let hdr = read_pieces_header(m)?;
    let mut recs: BTreeMap<u32, usize> = BTreeMap::new();
    for g in 0..hdr.n {
        let base = hdr.groups + g * 0xD0;
        let Some(ctrl) = m.get::<[u8; 16]>(base) else { break };
        for (i, c) in ctrl.iter().enumerate() {
            if *c >= 0x80 {
                continue;
            }
            let Some([hash, index]) = m.get::<[u32; 2]>(base + 0x10 + 12 * i) else {
                continue;
            };
            let rec = hdr.records + index as usize * PIECE_SIZE;
            if (index as usize) < hdr.n * 16 && m.get::<u32>(rec) == Some(hash) {
                recs.insert(hash, rec);
            }
        }
    }
    Some(recs)
}

/// The piece's kind, inherited from its parents if it has none of its own (0: none found).
fn resolve_kind(m: &mut SafeMem, recs: &BTreeMap<u32, usize>, rec: usize) -> u32 {
    let mut at = Some(rec);
    for _ in 0..8 {
        let Some(r) = at else { break };
        if let Some(k) = m.get::<u32>(r + PIECE_KIND) {
            if k != 0 {
                return k;
            }
        }
        at = m
            .get::<u32>(r + PIECE_PARENT)
            .filter(|h| *h != 0)
            .and_then(|h| recs.get(&h).copied());
    }
    0
}

fn resolve_default_variant(m: &mut SafeMem, recs: &BTreeMap<u32, usize>, rec: usize) -> Option<u32> {
    let mut all: Vec<u32> = Vec::new();
    let mut default = None;
    let mut at = Some(rec);
    for _ in 0..8 {
        let Some(r) = at else { break };
        let n = m.get::<u32>(r + PIECE_VARIANT_COUNT).unwrap_or(0) as usize;
        let p = m.get::<usize>(r + PIECE_VARIANTS).unwrap_or(0);
        if n <= 256 && p != 0 {
            for i in 0..n {
                match m.get::<u32>(p + i * VARIANT_SIZE) {
                    Some(v) if v != 0 && !all.contains(&v) => all.push(v),
                    Some(_) => {}
                    None => break,
                }
            }
        }
        let props = m.get::<usize>(r + PROPS_OFF).unwrap_or(0);
        let np = m.get::<u16>(r + PROP_COUNT_OFF).unwrap_or(0) as usize;
        if default.is_none() && np <= 64 && props != 0 {
            for i in 0..np {
                let q = props + i * 24;
                if m.get::<u32>(q) == Some(PROP_DEFAULT) && m.get::<u32>(q + 12).unwrap_or(0) != 0 {
                    default = m.get::<usize>(q + 16).and_then(|v| m.get::<u32>(v));
                }
            }
        }
        at = m
            .get::<u32>(r + PIECE_PARENT)
            .filter(|h| *h != 0)
            .and_then(|h| recs.get(&h).copied());
    }
    if all.is_empty() {
        return None;
    }
    default
        .filter(|d| all.contains(d))
        .or_else(|| all.contains(&USUAL_VARIANT).then_some(USUAL_VARIANT))
        .or_else(|| all.first().copied())
}

fn name_hash(s: &str) -> u32 {
    let mut h = 0u32;
    for b in s.bytes() {
        let c = match b {
            b'A'..=b'Z' => b + 32,
            b'\\' => b'/',
            c => c,
        };
        h = h.wrapping_add(c as u32).wrapping_mul(0x401);
        h ^= h >> 6;
    }
    h = h.wrapping_mul(9);
    (h ^ (h >> 11)).wrapping_mul(0x8001)
}

/// Parsed header of GTA VI's `NAMES_GLOBAL` SwissTable (`0x099F_ED10`, verified at `0x04DA8300`).
#[derive(Clone, Copy)]
struct NamesTableHeader {
    n: usize,
    groups: usize,
}

fn read_names_header(m: &mut SafeMem) -> Option<NamesTableHeader> {
    #[cfg(test)]
    {
        let _ = m;
        return None;
    }
    #[cfg(not(test))]
    {
        let dict = m.get::<usize>(game_addr(NAMES_GLOBAL))?;
        let n = (m.get::<u32>(dict + 0x10)? & 0x0FFF_FFFF) as usize;
        let groups = m.get::<usize>(dict + 0x18)?;
        if !n.is_power_of_two() || n > 0x10_0000 || groups == 0 {
            return None;
        }
        Some(NamesTableHeader { n, groups })
    }
}

/// Pure O(1) SwissTable probe over `NAMES_GLOBAL` matching GTA VI's exact lookup at `0x04DA8300`:
/// `h2 = hash & 0x7F`, `group = (hash >> 7) & (n - 1)`, `0x110` group stride, stop on `0x80` EMPTY.
fn probe_name_with_reader<C>(
    ctx: &mut C,
    n: usize,
    hash: u32,
    mut read_ctrl: impl FnMut(&mut C, usize) -> Option<[u8; 16]>,
    mut read_slot: impl FnMut(&mut C, usize, usize) -> Option<(u32, usize)>,
    mut read_text: impl FnMut(&mut C, usize) -> Option<String>,
) -> Option<String> {
    if !n.is_power_of_two() {
        return None;
    }
    let mask = n - 1;
    let h2 = (hash & 0x7F) as u8;
    let mut g = ((hash >> 7) as usize) & mask;
    for _ in 0..n.min(64) {
        let ctrl = read_ctrl(ctx, g)?;
        for (i, &c) in ctrl.iter().enumerate() {
            if c != h2 {
                continue;
            }
            let Some((slot_hash, ptr)) = read_slot(ctx, g, i) else {
                continue;
            };
            if slot_hash != hash || ptr == 0 {
                continue;
            }
            if let Some(s) = read_text(ctx, ptr).filter(|s| name_hash(s) == hash) {
                return Some(s);
            }
        }
        if ctrl.contains(&0x80) {
            return None;
        }
        g = (g + 1) & mask;
    }
    None
}

fn probe_name(m: &mut SafeMem, hdr: NamesTableHeader, hash: u32) -> Option<String> {
    let groups = hdr.groups;
    probe_name_with_reader(
        m,
        hdr.n,
        hash,
        |m, g| m.get::<[u8; 16]>(groups + g * 0x110),
        |m, g, i| {
            let slot = groups + g * 0x110 + 0x10 + 16 * i;
            let h = m.get::<u32>(slot)?;
            let p = m.get::<usize>(slot + 8)?;
            Some((h, p))
        },
        |m, p| m.text(p),
    )
}

fn read_names_for(m: &mut SafeMem, wanted_hashes: &BTreeSet<u32>) -> BTreeMap<u32, String> {
    let mut out = BTreeMap::new();
    if wanted_hashes.is_empty() {
        return out;
    }
    let Some(hdr) = read_names_header(m) else {
        return out;
    };
    for &hash in wanted_hashes {
        if let Some(s) = probe_name(m, hdr, hash) {
            out.insert(hash, s);
        }
    }
    out
}

/// Resolves a batch of hashes in GTA VI's global name dictionary (`NAMES_GLOBAL`) in O(k) time
/// using a single `SafeMem` region cache and O(1) SwissTable probes (zero full-table scans).
pub fn resolve_names(hashes: &[u32]) -> BTreeMap<u32, String> {
    let mut out = BTreeMap::new();
    if hashes.is_empty() {
        return out;
    }
    let mut m = SafeMem::default();
    let Some(hdr) = read_names_header(&mut m) else {
        return out;
    };
    for &hash in hashes {
        if hash == 0 || out.contains_key(&hash) {
            continue;
        }
        if let Some(s) = probe_name(&mut m, hdr, hash) {
            out.insert(hash, s);
        }
    }
    out
}

/// Resolves a single hash in GTA VI's global name dictionary (`NAMES_GLOBAL`), if present, in O(1).
#[cfg_attr(not(test), allow(dead_code))]
pub fn resolve_name(hash: u32) -> Option<String> {
    let mut m = SafeMem::default();
    let hdr = read_names_header(&mut m)?;
    probe_name(&mut m, hdr, hash)
}

/// Name hashes of currently active (starting or playing, states 6..=9) animated scenes, along
/// with whether any cutscene camera or cutscene scene is currently active. Reads `anim_scenes()`
/// at most once per tick so `watch_tick` and `collect_workout_signals` never double-lock the
/// anim-scene pool.
pub fn poll_cutscene_and_scenes() -> (bool, Vec<u32>) {
    let cam = engine::cutscene_camera_active();
    let scenes = engine::anim_scenes();
    let cutscene = cam || scenes.iter().any(engine::is_cutscene);
    let lo = cmd::anim_scene::STATE_STARTING;
    let hi = cmd::anim_scene::STATE_PLAYING + 1;
    let active_hashes = scenes
        .into_iter()
        .filter(|s| (lo..=hi).contains(&s.state) && s.name_hash != 0)
        .map(|s| s.name_hash)
        .collect();
    (cutscene, active_hashes)
}

/// Location and 64-bit name hash of a live interior handle (`GET_INTERIOR_LOCATION_AND_NAME`).
pub fn interior_info(interior_id: u32) -> Option<(viper::Vec3, u64)> {
    if interior_id == 0 {
        return None;
    }
    let mut out = [0u64; 3];
    let p = out.as_mut_ptr();
    let mut a = Args::new();
    // SAFETY: inside `out`: a 16-byte vector and a u64.
    a.u32(interior_id).ptr(p).ptr(unsafe { p.add(2) });
    // SAFETY: (i32, *mut Vec3, *mut u64).
    unsafe { raw::call(&cmd::GET_INTERIOR_LOCATION_AND_NAME, &a, 0) };
    if out[2] == 0 {
        return None;
    }
    let f = |v: u64| f32::from_bits(v as u32);
    Some((viper::Vec3::new(f(out[0]), f(out[0] >> 32), f(out[1])), out[2]))
}

fn prettify_piece_name(raw: &str) -> String {
    let s = raw.strip_prefix("GARMENT_").unwrap_or(raw);
    let s = s.strip_prefix("S01_").unwrap_or(s);
    let mut out = String::new();
    for (idx, word) in s.split('_').filter(|w| !w.is_empty()).enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            for c in first.to_uppercase() {
                out.push(c);
            }
            for c in chars {
                for lc in c.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    if out.is_empty() {
        String::from(raw)
    } else {
        out
    }
}

/// A loaded piece the player can put on, for a browse list.
#[derive(Clone, Debug)]
pub struct CatalogPiece {
    pub hash: u32,
    pub default_variant: u32,
    pub label: String,
}

/// The loaded pieces whose kind `want` accepts, with names and default variants, sorted by name.
pub fn browse_pieces(want: impl Fn(u32) -> bool) -> Vec<CatalogPiece> {
    let mut m = SafeMem::default();
    let Some(recs) = read_pieces_table(&mut m) else {
        return Vec::new();
    };
    let mut matching: Vec<(u32, u32)> = Vec::new();
    let mut wanted_names = BTreeSet::new();
    for (&hash, &rec) in &recs {
        if TEMPLATES.contains(&hash) {
            continue;
        }
        if !want(resolve_kind(&mut m, &recs, rec)) {
            continue;
        }
        let Some(var) = resolve_default_variant(&mut m, &recs, rec) else {
            continue;
        };
        matching.push((hash, var));
        wanted_names.insert(hash);
    }
    let names = read_names_for(&mut m, &wanted_names);
    let mut items: Vec<CatalogPiece> = Vec::with_capacity(matching.len());
    for (hash, default_variant) in matching {
        let label = match names.get(&hash) {
            Some(raw) if raw.contains("PARACHUTE") || raw.starts_with("GARMENT_PHONE") => continue,
            Some(raw) => prettify_piece_name(raw),
            None => crate::TR.f("layers.unknown_piece", &[("hash", &format!("{:08X}", hash))]),
        };
        items.push(CatalogPiece {
            hash,
            default_variant,
            label,
        });
    }
    items.sort_by(|a, b| a.label.cmp(&b.label).then_with(|| a.hash.cmp(&b.hash)));
    items
}

fn load_kind_flags(m: &mut SafeMem) -> Option<BTreeMap<u32, bool>> {
    if m.get::<[u8; 7]>(game_addr(KINDS_SITE_COUNT)) != Some(KINDS_SITE_COUNT_BYTES)
        || m.get::<[u8; 7]>(game_addr(KINDS_SITE_LIST)) != Some(KINDS_SITE_LIST_BYTES)
    {
        return None;
    }
    let list: usize = m.get(game_addr(KINDS_GLOBAL))?;
    let n = m.get::<u16>(game_addr(KINDS_GLOBAL) + 8)? as usize;
    if n == 0 || n > 0x4000 {
        return None;
    }
    let mut kept = BTreeMap::new();
    for i in 0..n {
        let Some(k) = m.get::<u32>(list + i * KIND_SIZE) else { break };
        let Some(flag) = m.get::<u8>(list + i * KIND_SIZE + KIND_KEPT) else {
            break;
        };
        kept.insert(k, flag != 0);
    }
    (!kept.is_empty()).then_some(kept)
}

// --- The NPC clothing index (viper-npc-index) -------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NpcSource {
    pub model: Model,
    pub set: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NpcPiece {
    pub hash: u32,
    pub source: u16,
    pub kind: u32,
    pub body: bool,
}

/// Which NPC model and clothing set each NPC-only piece comes from, and its kind.
#[derive(Default)]
pub struct NpcCache {
    pub sources: Vec<NpcSource>,
    pub pieces: Vec<NpcPiece>,
}

impl NpcCache {
    pub fn parse(raw: &[u8]) -> Option<Self> {
        struct Bytes<'a>(&'a [u8]);
        impl Bytes<'_> {
            fn take(&mut self, n: usize) -> Option<u64> {
                let b = self.0.get(..n)?;
                self.0 = &self.0[n..];
                Some(b.iter().rev().fold(0u64, |v, &x| (v << 8) | u64::from(x)))
            }
            fn u32(&mut self) -> Option<u32> {
                Some(self.take(4)? as u32)
            }
            fn skip(&mut self, n: usize) -> Option<()> {
                self.0 = self.0.get(n..)?;
                Some(())
            }
        }
        let mut b = Bytes(raw.strip_prefix(b"NPC2")?);
        let sources_n = b.u32()? as usize;
        let kinds_n = b.u32()? as usize;
        let styles_n = b.u32()? as usize;
        let looks_n = b.u32()? as usize;
        let pieces_n = b.u32()? as usize;
        let width = b.u32()? as usize;

        let mut sources = Vec::with_capacity(sources_n);
        for _ in 0..sources_n {
            let model = Model::from_hash(b.take(8)?);
            let set = b.u32()?;
            sources.push(NpcSource { model, set });
        }
        let mut kinds = Vec::with_capacity(kinds_n);
        for _ in 0..kinds_n {
            kinds.push(b.u32()?);
        }
        b.skip(styles_n.checked_mul(4)?)?;
        b.skip(looks_n.checked_mul(4)?)?;

        let mut pieces = Vec::with_capacity(pieces_n);
        for _ in 0..pieces_n {
            let hash = b.u32()?;
            let from = b.take(2)? as u16;
            let kind_idx = b.take(2)? as usize;
            let body = b.take(1)? == 1;
            let nv = b.take(2)? as usize;
            b.skip(nv.checked_mul(width)?)?;
            let nl = b.take(1)? as usize;
            b.skip(nl.checked_mul(2)?)?;
            let kind = *kinds.get(kind_idx)?;
            if (from as usize) < sources.len() {
                pieces.push(NpcPiece {
                    hash,
                    source: from,
                    kind,
                    body,
                });
            }
        }
        pieces.sort_unstable_by_key(|p| p.hash);
        pieces.dedup_by_key(|p| p.hash);
        Some(Self { sources, pieces })
    }

    pub fn find(&self, hash: u32) -> Option<NpcPiece> {
        self.pieces.binary_search_by_key(&hash, |p| p.hash).ok().map(|i| self.pieces[i])
    }

    pub fn source_of(&self, hash: u32) -> Option<(usize, NpcSource)> {
        let p = self.find(hash)?;
        let idx = p.source as usize;
        self.sources.get(idx).copied().map(|s| (idx, s))
    }
}

/// The piece kinds Outfit Tools knows: resolved on demand in O(1) via direct SwissTable probes
/// into `PIECES_GLOBAL` (never stalling the main thread with a 20k-piece eager table scan!), with
/// lazy `NPC_CACHE` fallback strictly for unloaded NPC-only pieces. Append-only delta cursors
/// (`added_order`, `sports_order`) let `lock` and `layers` classify new pieces in O(1).
#[derive(Default)]
pub struct Catalog {
    /// Piece hash -> kind hash (0: the piece has no kind).
    kinds: BTreeMap<u32, u32>,
    /// Append-only insertion log of `(hash, kind)` for O(1) incremental sync by consumers.
    added_order: Vec<(u32, u32)>,
    /// Piece hashes tagged as sports / track wear in the live wardrobe catalog.
    sports_pieces: BTreeSet<u32>,
    /// Append-only insertion log of sports piece hashes for O(1) incremental sync.
    sports_order: Vec<u32>,
    /// Piece hashes absent from both `PIECES_GLOBAL` and `NPC_CACHE` (prevents repeated probes on
    /// permanently unindexed/custom hashes).
    misses: BTreeSet<u32>,
    npc: Option<NpcCache>,
    /// The KINDS table's body/skin flags (`None` until read; `Some(None)`: unreadable).
    kind_flags: Option<Option<BTreeMap<u32, bool>>>,
}

impl Catalog {
    fn insert_kind(&mut self, hash: u32, kind: u32) {
        if self.kinds.insert(hash, kind).is_none() {
            self.added_order.push((hash, kind));
        }
        self.misses.remove(&hash);
    }

    fn insert_sports(&mut self, hash: u32) {
        if self.sports_pieces.insert(hash) {
            self.sports_order.push(hash);
        }
    }

    pub fn npc(&mut self) -> &NpcCache {
        self.npc.get_or_insert_with(|| {
            let cache = NpcCache::parse(viper_npc_index::NPC_CACHE).unwrap_or_default();
            viper::log!(
                "outfit-tools: loaded the NPC clothing index ({} pieces across {} sets)",
                cache.pieces.len(),
                cache.sources.len()
            );
            cache
        })
    }

    /// Makes sure every hash is classified via O(1) SwissTable probe into `PIECES_GLOBAL` FIRST
    /// (capturing both kind and sports tags without ever parsing the 916 KB `NPC_CACHE` for
    /// live wardrobe pieces!), falling back to `NPC_CACHE` strictly for unloaded NPC-only pieces.
    pub fn know(&mut self, hashes: impl IntoIterator<Item = u32>, _now: u64) {
        let mut unseen: Vec<u32> = Vec::new();
        for h in hashes {
            if self.kinds.contains_key(&h) || self.misses.contains(&h) || unseen.contains(&h) {
                continue;
            }
            unseen.push(h);
        }
        if unseen.is_empty() {
            return;
        }
        let mut not_in_live: Vec<u32> = Vec::new();
        let mut m = SafeMem::default();
        let live_hdr = read_pieces_header(&mut m);
        if let Some(hdr) = live_hdr {
            for h in unseen {
                if let Some(rec) = probe_piece_record(&mut m, hdr, h) {
                    let kind = resolve_kind_direct(&mut m, hdr, rec);
                    self.insert_kind(h, kind);
                    if resolve_is_sports_direct(&mut m, hdr, rec) {
                        self.insert_sports(h);
                    }
                } else {
                    not_in_live.push(h);
                }
            }
        } else {
            not_in_live = unseen;
        }
        if !not_in_live.is_empty() {
            let found: Vec<(u32, Option<u32>)> = {
                let npc = self.npc();
                not_in_live.into_iter().map(|h| (h, npc.find(h).map(|p| p.kind))).collect()
            };
            for (h, kind) in found {
                if let Some(k) = kind {
                    self.insert_kind(h, k);
                } else if live_hdr.is_some() && self.misses.len() < MAX_CATALOG_MISSES {
                    self.misses.insert(h);
                }
            }
        }
    }

    /// Fast-path for live ped observations (`watch_tick` / `tick_other`): probes `PIECES_GLOBAL`
    /// in O(1) ONLY and NEVER parses the 916 KB `NPC_CACHE` synchronously on the game thread.
    /// Live protagonist wardrobe items (hats, glasses, masks, hair-tucks, clothes) are already in
    /// `PIECES_GLOBAL`; unindexed/internal hashes are memoized in `misses` so they never re-probe.
    pub fn know_live(&mut self, hashes: impl IntoIterator<Item = u32>, _now: u64) {
        let mut unseen: Vec<u32> = Vec::new();
        for h in hashes {
            if self.kinds.contains_key(&h) || self.misses.contains(&h) || unseen.contains(&h) {
                continue;
            }
            unseen.push(h);
        }
        if unseen.is_empty() {
            return;
        }
        let mut m = SafeMem::default();
        let Some(hdr) = read_pieces_header(&mut m) else {
            return;
        };
        for h in unseen {
            if let Some(rec) = probe_piece_record(&mut m, hdr, h) {
                let kind = resolve_kind_direct(&mut m, hdr, rec);
                self.insert_kind(h, kind);
                if resolve_is_sports_direct(&mut m, hdr, rec) {
                    self.insert_sports(h);
                }
            } else if self.misses.len() < MAX_CATALOG_MISSES {
                self.misses.insert(h);
            }
        }
    }

    pub fn know_items(&mut self, items: &[Item], now: u64) {
        self.know(items.iter().map(|i| i.hash), now);
    }

    pub fn know_live_items(&mut self, items: &[Item], now: u64) {
        self.know_live(items.iter().map(|i| i.hash), now);
    }

    /// The kind of a known piece (0: it has none); `None` if the piece is unknown.
    pub fn kind(&self, hash: u32) -> Option<u32> {
        self.kinds.get(&hash).copied()
    }

    /// Whether `hash` was already probed and confirmed absent from `PIECES_GLOBAL` (so callers can
    /// mark it as known non-clothing without re-probing or cloning presets on every tick).
    pub fn is_missed(&self, hash: u32) -> bool {
        self.misses.contains(&hash)
    }

    /// How many pieces are classified.
    pub fn len(&self) -> usize {
        self.added_order.len()
    }

    /// Newly classified `(hash, kind)` pairs since cursor `since` (strictly O(delta)).
    pub fn entries_since(&self, since: usize) -> &[(u32, u32)] {
        self.added_order.get(since..).unwrap_or(&[])
    }

    /// Newly classified sports / track piece hashes since cursor `since` (strictly O(delta)).
    pub fn sports_since(&self, since: usize) -> &[u32] {
        self.sports_order.get(since..).unwrap_or(&[])
    }

    /// Number of classified sports / track piece hashes.
    pub fn sports_len(&self) -> usize {
        self.sports_order.len()
    }

    /// Whether the game marks `kind` as body/skin (never clothing); `None` if unknown.
    pub fn kind_is_body(&mut self, kind: u32) -> Option<bool> {
        if self.kind_flags.is_none() {
            let mut m = SafeMem::default();
            self.kind_flags = Some(load_kind_flags(&mut m));
        }
        self.kind_flags.as_ref()?.as_ref()?.get(&kind).copied()
    }

    #[cfg(test)]
    pub fn with_kinds(kinds: &[(u32, u32)]) -> Self {
        Self::with_kinds_and_sports(kinds, &[])
    }

    #[cfg(test)]
    pub fn with_kinds_and_sports(kinds: &[(u32, u32)], sports: &[u32]) -> Self {
        let mut c = Self {
            npc: Some(NpcCache::default()),
            ..Self::default()
        };
        for &(h, k) in kinds {
            c.insert_kind(h, k);
        }
        for &h in sports {
            c.insert_sports(h);
        }
        c
    }
}

// --- NPC clothing sets (same verified sites as the Appearance Menu's `sets.rs`) --------------------

const SET_LIST_OF: (u32, [u8; 16]) = (
    0x00FB_4C70,
    [
        0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0x3d, 0xc2, 0x49, 0x8f, 0x06, 0x48, 0x85,
    ],
);
const SET_KEY_OF: (u32, [u8; 16]) = (
    0x0075_E940,
    [
        0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0xb8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0xff, 0x44,
    ],
);
const SET_REQUEST: (u32, [u8; 16]) = (
    0x007A_0F90,
    [
        0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38,
    ],
);

#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
struct SetKey([u32; 4]);

fn sets_supported() -> bool {
    [SET_LIST_OF, SET_KEY_OF, SET_REQUEST].iter().all(|(rva, want)| code_is(*rva, want))
}

fn sets_start_unchecked(s: NpcSource) -> Option<u16> {
    let id = engine::lookup_model(s.model.hash())?.id;
    let mut key = SetKey::default();
    // SAFETY: first bytes verified via `Core::is_sets_supported`; fills 12-byte key in stack buffer.
    let key_fn: extern "C" fn(*mut SetKey, u32, u32) -> usize = unsafe { core::mem::transmute(game_addr(SET_KEY_OF.0)) };
    key_fn(&mut key, id, s.set);
    if key.0[0] == 0 {
        return None;
    }
    #[repr(C, align(16))]
    struct Zero([u8; 16]);
    type ReqFn = extern "C" fn(*mut u16, *const u32, *const SetKey, *const u32, u8, u8, u8, *const Zero);
    // SAFETY: first bytes verified; requests model + clothing set.
    let req_fn: ReqFn = unsafe { core::mem::transmute(game_addr(SET_REQUEST.0)) };
    let (mut word, zero, extra) = (0u16, 0u32, Zero([0; 16]));
    req_fn(&mut word, &id, &key, &zero, cmd::model_request::FLAGS_SCRIPT, 1, 1, &extra);
    (word & cmd::model_request::INDEX_MASK != 0).then_some(word)
}

fn sets_ready(word: u16) -> bool {
    engine::model_request_loaded(word)
}

fn sets_stop(word: u16) {
    engine::release_model_request(word);
}

fn pieces_listed(hashes: &[u32]) -> bool {
    if hashes.is_empty() {
        return true;
    }
    let mut m = SafeMem::default();
    let Some(hdr) = read_pieces_header(&mut m) else {
        return false;
    };
    hashes.iter().all(|&h| probe_piece_record(&mut m, hdr, h).is_some())
}

// --- Story/mission-gated style unlock (same verified sites as the Appearance Menu's `fast.rs`) ----

const HAS_STYLE: (u32, [u8; 16]) = (
    0x03E4_7940,
    [
        0x56, 0x53, 0x48, 0x83, 0xec, 0x28, 0x44, 0x89, 0xc6, 0x89, 0xcb, 0xe8, 0x60, 0xe6, 0x21, 0xfc,
    ],
);
const NEEDS: (u32, [u8; 16]) = (
    0x03E4_9960,
    [
        0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x89, 0xd6, 0x89, 0xca, 0x44, 0x89, 0xc3, 0x44, 0x89,
    ],
);
const NEEDED_ID: usize = 8;
const ALLOW: (u32, [u8; 16]) = (
    0x0277_6A40,
    [
        0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0x05, 0x8e, 0x2a,
    ],
);
const ENTER: (u32, [u8; 16]) = (
    0x0000_4B40,
    [
        0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x8b, 0x69, 0x1c, 0x48,
    ],
);
const LEAVE: (u32, [u8; 16]) = (
    0x04D9_DAB0,
    [
        0x48, 0x8b, 0x01, 0xff, 0x49, 0x10, 0x75, 0x2a, 0x49, 0xb8, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff,
    ],
);

fn allow_supported() -> bool {
    [HAS_STYLE, NEEDS, ALLOW, ENTER, LEAVE]
        .iter()
        .all(|(rva, want)| code_is(*rva, want))
}

fn allow_items_batched(items: &[Item]) -> usize {
    if items.is_empty() {
        return 0;
    }
    // SAFETY: first bytes of all five functions were verified once via `Core::allow_supported`.
    // Check `has_style` lock-free first, then acquire `OUTFIT_LOCK` AT MOST ONCE for the whole
    // batch so we never contend with GTA VI's clothing worker thread 40+ times in a loop.
    unsafe {
        let has_style: extern "C" fn(u32, u32, u32) -> bool = core::mem::transmute(game_addr(HAS_STYLE.0));
        let styled: Vec<Item> = items
            .iter()
            .copied()
            .filter(|i| has_style(0, i.hash, i.variant))
            .collect();
        if styled.is_empty() {
            return 0;
        }
        let needs: extern "C" fn(u32, u32, u32) -> usize = core::mem::transmute(game_addr(NEEDS.0));
        let allow: extern "C" fn(u64) = core::mem::transmute(game_addr(ALLOW.0));
        let enter: extern "C" fn(usize) = core::mem::transmute(game_addr(ENTER.0));
        let leave: extern "C" fn(usize) = core::mem::transmute(game_addr(LEAVE.0));
        let lock = game_addr(cmd::OUTFIT_LOCK);
        enter(lock);
        for i in &styled {
            let tag = needs(i.hash, i.variant, 0);
            let id = if tag == 0 {
                0
            } else {
                (tag as *const u8).add(NEEDED_ID).cast::<u64>().read_unaligned()
            };
            if id != 0 {
                allow(id);
            }
        }
        leave(lock);
        styled.len()
    }
}

// --- Engine-level Ped_ApplyOutfitRequest (0x02778520) forced-swap guard ----------------------------
//
// Prevents GTA VI's forced-clothing threshold (e.g. stepping out of an apartment doorway in a
// bare/minimal Home preset, or forced gym/default outfit swaps) from flashing the default outfit
// for 1-24 frames before the watcher reacts. Uses pure lock-free atomics in the detour so NPCs,
// Appearance Menu, Native Wardrobe, Quick-Wheel hats/glasses/masks, Cutscenes, and allowed
// Shower/Towel/Swim/Sleep transitions pass through untouched.

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicUsize, Ordering};

/// Jason's and Lucia's player models (the same ones Appearance Menu and Modmee use).
pub const LEAD_MAN: Model = Model::from_hash(0xFBF1_DAE4_1545_B75D);
pub const LEAD_WOMAN: Model = Model::from_hash(0x6B13_B6B4_3F95_9856);

/// Appearance Menu's `bbc-mods`-safe fallback anchor accessory hashes (Jason / Lucia) so
/// unclothed outfits (0 clothing items across any Outfit Tools category: Home, Workout, Outside,
/// Sleepwear, Locked Outfit, Outfit Layers, or NPC Slot Unequip) never trigger RAGE9's 0-item
/// default-outfit reset even when the ped has no live or remembered jewelry/piercing.
pub const FALLBACK_ANCHORS_JASON: [u32; 3] = [0xBD78_0BCC, 0x3C0C_BB33, 0x82F4_0164];
pub const FALLBACK_ANCHORS_LUCIA: [u32; 2] = [0x71FA_0D78, 0x2416_B112];

/// True if `hash` is one of Appearance Menu's 5 `bbc-mods`-safe fallback anchor accessories.
#[inline]
pub const fn is_fallback_anchor(hash: u32) -> bool {
    matches!(
        hash,
        0xBD78_0BCC | 0x3C0C_BB33 | 0x82F4_0164 | 0x71FA_0D78 | 0x2416_B112
    )
}

/// Returns the matching Appearance Menu fallback anchor already worn in `cur_items` (if any),
/// preserving its exact hash & variant.
pub fn live_fallback_anchor_for_model(model: Model, cur_items: &[Item]) -> Option<Item> {
    let candidates: &[u32] = if model == LEAD_MAN {
        &FALLBACK_ANCHORS_JASON
    } else if model == LEAD_WOMAN {
        &FALLBACK_ANCHORS_LUCIA
    } else {
        return None;
    };
    cur_items.iter().copied().find(|i| candidates.contains(&i.hash))
}

/// Returns Appearance Menu's `bbc-mods`-safe fallback anchor for Jason or Lucia (preferring any
/// of the character's fallback anchors already worn in `cur_items`, else the primary anchor).
pub fn fallback_anchor_for_model(model: Model, cur_items: &[Item]) -> Option<Item> {
    if let Some(existing) = live_fallback_anchor_for_model(model, cur_items) {
        return Some(existing);
    }
    if model == LEAD_MAN {
        Some(Item {
            hash: FALLBACK_ANCHORS_JASON[0],
            variant: 0,
        })
    } else if model == LEAD_WOMAN {
        Some(Item {
            hash: FALLBACK_ANCHORS_LUCIA[0],
            variant: 0,
        })
    } else {
        None
    }
}

/// Guard mode flags stored per guarded ped (`GUARD_PLAYER_FLAGS` / `GUARD_COMPANION_FLAGS`).
pub const GUARD_FLAG_STRICT: u8 = 1 << 0;
pub const GUARD_FLAG_HOME_THRESHOLD: u8 = 1 << 1;
pub const GUARD_FLAG_WORKOUT_WATCH: u8 = 1 << 2;
pub const GUARD_FLAG_SLEEP_WATCH: u8 = 1 << 3;

/// Allowed special-event bits (`GUARD_ALLOW_MASK`).
pub const GUARD_ALLOW_SHOWER: u8 = 1 << 0;
pub const GUARD_ALLOW_TOWEL: u8 = 1 << 1;
pub const GUARD_ALLOW_SWIM: u8 = 1 << 2;
pub const GUARD_ALLOW_SLEEP: u8 = 1 << 3;

const GUARD_WORKOUT_OUTFIT_HASH: u32 = 0x5A9A_00A4;
const GUARD_SWIMWEAR_OUTFIT_HASH: u32 = 0x84E5_08BA;
const GUARD_SLEEPWEAR_01_HASH: u32 = 0x7332_AB2E;
const GUARD_SLEEPWEAR_02_HASH: u32 = 0x6575_0FB3;
const GUARD_ROBES_001_HASH: u32 = 0xE3C0_7CEB;
const GUARD_TOWEL_MR1_HASH: u32 = 0x4A19_048D;
const GUARD_TOWEL_FR1_HASH: u32 = 0xAFFE_B862;

/// Maximum live player item hashes tracked in the lock-free snapshot used by the detour to tell
/// single-piece quick-gear/wardrobe edits (`added <= 2 && removed <= 2`) apart from multi-slot
/// forced default-outfit threshold swaps.
const GUARD_MAX_CUR_HASHES: usize = 96;

#[cfg(not(test))]
const PED_APPLY_RVA: u32 = 0x0277_8520;
#[cfg(not(test))]
const PED_APPLY_PROLOGUE: [u8; 19] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x08, 0x01, 0x00, 0x00,
];
/// `OutfitContainer` live-item array offsets verified from `0x039997C2` (`PedOutfitComponent::ApplyOutfit`).
#[cfg(not(test))]
const CONT_LIVE_ITEM_COUNT: usize = 0x18C;
#[cfg(not(test))]
const CONT_LIVE_ITEMS_PTR: usize = 0x190;
#[cfg(not(test))]
const CONT_LIVE_ITEM_STRIDE: usize = 24;

#[cfg(not(test))]
static ORIG_PED_APPLY: AtomicUsize = AtomicUsize::new(0);
static IN_OUR_APPLY: AtomicBool = AtomicBool::new(false);
static GUARD_ACTIVE: AtomicBool = AtomicBool::new(false);
static GUARD_SUPPRESS_UI: AtomicBool = AtomicBool::new(false);
static GUARD_ALLOW_MASK: AtomicU8 = AtomicU8::new(0x0F);
static GUARD_PLAYER_ADDR: AtomicUsize = AtomicUsize::new(0);
static GUARD_PLAYER_FLAGS: AtomicU8 = AtomicU8::new(0);
static GUARD_COMPANION_ADDR: AtomicUsize = AtomicUsize::new(0);
static GUARD_COMPANION_FLAGS: AtomicU8 = AtomicU8::new(0);
static GUARD_PLAYER_CUR_LEN: AtomicUsize = AtomicUsize::new(0);
static GUARD_PLAYER_CUR_SEQ: AtomicUsize = AtomicUsize::new(0);
static GUARD_PLAYER_CUR_HASHES: [AtomicU32; GUARD_MAX_CUR_HASHES] = [const { AtomicU32::new(0) }; GUARD_MAX_CUR_HASHES];
static GUARD_COMPANION_CUR_LEN: AtomicUsize = AtomicUsize::new(0);
static GUARD_COMPANION_CUR_SEQ: AtomicUsize = AtomicUsize::new(0);
static GUARD_COMPANION_CUR_HASHES: [AtomicU32; GUARD_MAX_CUR_HASHES] = [const { AtomicU32::new(0) }; GUARD_MAX_CUR_HASHES];
static INTERCEPTED_PLAYER_WORKOUT: AtomicBool = AtomicBool::new(false);
static INTERCEPTED_COMPANION_WORKOUT: AtomicBool = AtomicBool::new(false);
static INTERCEPTED_PLAYER_SLEEP: AtomicBool = AtomicBool::new(false);
static INTERCEPTED_COMPANION_SLEEP: AtomicBool = AtomicBool::new(false);
static INTERCEPTED_PLAYER_HOME_DOORWAY: AtomicBool = AtomicBool::new(false);
static INTERCEPTED_COMPANION_HOME_DOORWAY: AtomicBool = AtomicBool::new(false);
static INTERCEPTED_PLAYER_TOWEL_DROP: AtomicBool = AtomicBool::new(false);
static INTERCEPTED_COMPANION_TOWEL_DROP: AtomicBool = AtomicBool::new(false);
static GUARD_BLOCKED_TOTAL: AtomicUsize = AtomicUsize::new(0);

#[inline]
const fn is_guard_sleep_hash(req_w0: u32) -> bool {
    matches!(
        req_w0,
        GUARD_SLEEPWEAR_01_HASH | GUARD_SLEEPWEAR_02_HASH | GUARD_ROBES_001_HASH
    )
}

#[inline]
fn is_guard_towel_in(hashes: &[u32]) -> bool {
    hashes
        .iter()
        .any(|&h| matches!(h, GUARD_TOWEL_MR1_HASH | GUARD_TOWEL_FR1_HASH))
}

/// Coarse slot category resolved lock-free inside `detour_ped_apply` so the frame-0 forced-swap
/// guard tells genuine multi-slot default-outfit swaps (Shirt + Pants + Shoes) apart from Jason's
/// or Lucia's interaction-wheel hat/glasses/mask equips (even when hair, beard, stubble, mustache,
/// or body-hair morphs swap 3+ hashes simultaneously).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardItemKind {
    CoreShirt,
    CorePants,
    CoreShoes,
    CoreUnderwear,
    QuickGear,
    Other,
}

/// Maps a GTA VI piece `kind` hash to its [`GuardItemKind`] (matches `lock::slot_for_kind` and
/// `lock::quick_gear_group_for_kind`). Pure `const fn` — zero locks, zero allocations.
pub const fn guard_classify_kind(kind: u32) -> GuardItemKind {
    match kind {
        // Core Shirts / Tops / Jackets / Dresses / Full-body outfits
        0xB717_4333 // tshirts
        | 0xC2F6_269A // tshirt
        | 0x3F50_F104 // tanktops
        | 0x1B3E_549C // shirts
        | 0x690F_FEE0 // sweatshirts
        | 0x70D4_BE6A // hoodies
        | 0x96B7_9275 // bodice
        | 0xB82D_0DBA // jackets
        | 0xAC64_1C9A // gilets
        | 0x485E_E834 // vests
        | 0xE06D_30CE // coats
        | 0xD26C_92CC // cape
        | 0x3459_6CE1 // basetops
        | 0xE067_789F // dress
        | 0xAC82_AD6B // fullbody
        | 0x9088_52AF // bodysuit
        | 0x596D_BAB8 // costume
        | 0x1FA3_2872 // swimsuit
        | 0x76F0_E272 // aprons
        | 0x5AE6_B7F8 // other clothes group 1
        | 0x8821_AB7C // other clothes group 2
        | 0x9043_C230 // other clothes group 3
        | 0xB0BE_5649 // fitted
        | 0xD3B8_0D0F // specialcase
        => GuardItemKind::CoreShirt,

        // Core Pants / Bottoms
        0x1D4C_528A // pants
        | 0x9173_11A8 // shorts
        | 0xA0E3_AB7F // skirts
        | 0x4E34_7DC1 // basebottoms
        => GuardItemKind::CorePants,

        // Core Shoes / Footwear
        0xD7C6_BADD // shoes
        | 0x777E_C6EF // boots
        => GuardItemKind::CoreShoes,

        // Underwear / Lingerie / Bras (used to detect GTA VI's morning sleepwear attire:
        // underwear or underwear + shirt with no pants and no shoes)
        0x768B_C00A // undies
        | 0xA997_270C // bras
        | 0xB26E_035D // lingerie
        => GuardItemKind::CoreUnderwear,

        // Interaction-wheel Quick Gear (hats, bandanas, shades, specs, masks, wraps)
        0x9925_C067 // hats
        | 0xB8F8_D0AE // bandanas
        | 0xF987_293B // hatpresets
        | 0xD49A_5421 // shades
        | 0xAA76_2282 // specs
        | 0xD8A1_F180 // glassesposition
        | 0x7505_EF42 // masks
        | 0xBF71_8B3A // wraps
        => GuardItemKind::QuickGear,

        _ => GuardItemKind::Other,
    }
}

/// O(1) lock-free fast-path decision for `detour_ped_apply` BEFORE touching `OUTFIT_CONTAINER_FIND`
/// (`OUTFIT_CONTAINER_LOCK`), `SafeMem` (`VirtualQuery`), or `PIECES_GLOBAL`:
/// - Handles exact verified GTA VI preset outfit hashes (`Swimwear`, `Sleepwear`, `Robes`, `Workout`)
///   immediately in ~5 ns.
/// - Immediately passes through partial/layered applies (`mode != 0`).
/// - Immediately passes through all non-Workout requests when neither `GUARD_FLAG_STRICT` nor
///   `GUARD_FLAG_HOME_THRESHOLD` is set (e.g. wearing Outside outfit with `Auto-Workout` ON and
///   `Full Lock` OFF — zero `OUTFIT_CONTAINER_LOCK` contention on quick-gear or wardrobe swaps!).
/// - Returns `None` only when container-item inspection is genuinely needed.
pub fn guard_fast_decision(flags: u8, allow_mask: u8, req_w0: u32, mode: u8) -> Option<(bool, bool)> {
    if flags == 0 {
        return Some((false, false));
    }
    let strict_or_home = (flags & (GUARD_FLAG_STRICT | GUARD_FLAG_HOME_THRESHOLD)) != 0;

    if req_w0 == GUARD_SWIMWEAR_OUTFIT_HASH {
        if (allow_mask & GUARD_ALLOW_SWIM) != 0 {
            return Some((false, false));
        }
        return Some((strict_or_home, false));
    }
    if is_guard_sleep_hash(req_w0) {
        if (flags & GUARD_FLAG_SLEEP_WATCH) != 0 {
            return Some((true, false));
        }
        if (allow_mask & GUARD_ALLOW_SLEEP) != 0 {
            return Some((false, false));
        }
        return Some((strict_or_home, false));
    }
    if req_w0 == GUARD_WORKOUT_OUTFIT_HASH {
        if (flags & GUARD_FLAG_WORKOUT_WATCH) != 0 {
            return Some((true, true));
        }
        return Some(((flags & GUARD_FLAG_STRICT) != 0, false));
    }

    if mode != 0 || (!strict_or_home && (flags & GUARD_FLAG_SLEEP_WATCH) == 0) {
        return Some((false, false));
    }
    None
}

/// True if `inc` looks like GTA VI's default morning/sleep attire: wears underwear/bra/lingerie
/// (and optionally a shirt/top) with NO pants and NO shoes, and adds at least one new underwear or
/// shirt piece while stripping pants/shoes (or replacing a non-underwear outfit).
pub fn is_guard_morning_attire(cur_hashes: &[u32], inc: &[(u32, GuardItemKind)]) -> bool {
    let mut has_underwear = false;
    let mut has_pants = false;
    let mut has_shoes = false;
    let mut added_underwear_or_shirt = false;
    for &(h, kind) in inc {
        if h == 0 {
            continue;
        }
        let is_new = !cur_hashes.contains(&h);
        match kind {
            GuardItemKind::CoreUnderwear => {
                has_underwear = true;
                if is_new {
                    added_underwear_or_shirt = true;
                }
            }
            GuardItemKind::CoreShirt => {
                if is_new {
                    added_underwear_or_shirt = true;
                }
            }
            GuardItemKind::CorePants => has_pants = true,
            GuardItemKind::CoreShoes => has_shoes = true,
            GuardItemKind::QuickGear | GuardItemKind::Other => {}
        }
    }
    has_underwear && !has_pants && !has_shoes && added_underwear_or_shirt
}

/// Pure decision function for the `Ped_ApplyOutfitRequest` forced-swap interceptor (unit-tested).
/// Returns `(block, is_forced_workout)`:
/// - Never blocks when `flags == 0` or `suppress_ui` (cutscene, Appearance Menu, Wardrobe/Shop).
/// - Never blocks allowed Swimwear, Sleepwear/Robes, Shower (`<= 2` items), or Towel swaps; blocks
///   them when their individual allow toggle is OFF under strict/home guard.
/// - Never blocks partial/layered applies (`mode != 0`) or unreadable containers (`incoming == None`,
///   fail-open so non-custom interaction-wheel hat/glasses/mask requests are never swallowed!).
/// - Always allows interaction-wheel hat/glasses/mask equips and hair/beard/facial-hair/body-hair
///   swaps (regardless of how many non-clothing hashes swap simultaneously on Jason or Lucia!).
/// - Blocks forced Workout presets (`0x5A9A_00A4`) and sudden multi-slot forced core-clothing
///   replacements (`>= 2` distinct core clothing slots among Shirt/Pants/Shoes added in one call,
///   e.g. Apartment 202 doorway default outfit) at frame 0.
pub fn guard_should_block(
    flags: u8,
    suppress_ui: bool,
    allow_mask: u8,
    req_w0: u32,
    mode: u8,
    cur_hashes: &[u32],
    incoming: Option<&[(u32, GuardItemKind)]>,
) -> (bool, bool) {
    if flags == 0 || suppress_ui {
        return (false, false);
    }
    if let Some(decided) = guard_fast_decision(flags, allow_mask, req_w0, mode) {
        return decided;
    }
    let strict_or_home = (flags & (GUARD_FLAG_STRICT | GUARD_FLAG_HOME_THRESHOLD)) != 0;

    // 3. Inspect incoming container items when available; fail-open when unreadable/empty so
    //    non-custom interaction-wheel accessory requests are NEVER silently swallowed.
    let Some(inc) = incoming.filter(|s| !s.is_empty()) else {
        return (false, false);
    };

    // Morning / default-underwear attire (underwear or underwear + shirt, no pants, no shoes):
    // block at frame 0 BEFORE the `inc.len() <= 2` shower-strip check when:
    // - `GUARD_FLAG_SLEEP_WATCH` is active (morning wake-up / bedtime underwear swap), OR
    // - `strict_or_home` is active AND the ped is currently wearing a shower towel (leaving the
    //   house or sitting on the bed from a towel must NOT flash GTA VI's default underwear model!).
    if !cur_hashes.is_empty()
        && is_guard_morning_attire(cur_hashes, inc)
        && ((flags & GUARD_FLAG_SLEEP_WATCH) != 0 || (strict_or_home && is_guard_towel_in(cur_hashes)))
    {
        return (true, false);
    }

    // Allowed Shower strip (`<= 2` items).
    if inc.len() <= 2 && (allow_mask & GUARD_ALLOW_SHOWER) != 0 {
        return (false, false);
    }
    // Shower Towel: allow if `Allow Towel` is ON, block if OFF under strict/home guard.
    if inc
        .iter()
        .any(|&(h, _)| matches!(h, GUARD_TOWEL_MR1_HASH | GUARD_TOWEL_FR1_HASH))
    {
        if (allow_mask & GUARD_ALLOW_TOWEL) != 0 {
            return (false, false);
        }
        return (strict_or_home, false);
    }

    if cur_hashes.is_empty() || !strict_or_home {
        return (false, false);
    }

    // Count newly added core clothing slots (Shirt / Pants / Shoes). Interaction-wheel hats,
    // glasses, masks, and Jason's hair/beard/stubble/mustache/body-hair swaps add 0 core clothing
    // slots and ALWAYS pass through untouched!
    let mut added_core_slots = 0u8;
    for &(h, kind) in inc {
        if h == 0 || cur_hashes.contains(&h) {
            continue;
        }
        match kind {
            GuardItemKind::CoreShirt => added_core_slots |= 1 << 0,
            GuardItemKind::CorePants => added_core_slots |= 1 << 1,
            GuardItemKind::CoreShoes => added_core_slots |= 1 << 2,
            GuardItemKind::CoreUnderwear | GuardItemKind::QuickGear | GuardItemKind::Other => {}
        }
    }

    // Genuine forced default replacement (e.g. Apartment 202 doorway adding graphic tee + camo
    // shorts + sneakers simultaneously): >= 2 distinct core clothing slots added in one call.
    if added_core_slots.count_ones() >= 2 {
        return (true, false);
    }
    (false, false)
}

/// Updates the lock-free guard state for the `Ped_ApplyOutfitRequest` detour (called on `watch_tick`).
pub fn update_apply_guard_player(
    player_addr: usize,
    flags: u8,
    allow_mask: u8,
    suppress_ui: bool,
    cur_items: &[Item],
) {
    GUARD_PLAYER_ADDR.store(player_addr, Ordering::Relaxed);
    GUARD_PLAYER_FLAGS.store(flags, Ordering::Relaxed);
    GUARD_ALLOW_MASK.store(allow_mask, Ordering::Relaxed);
    GUARD_SUPPRESS_UI.store(suppress_ui, Ordering::Relaxed);
    update_apply_guard_player_items(cur_items);
}

/// Publishes the player's latest live item hashes to the seqlock snapshot (called both on
/// `watch_tick` and immediately after our own player outfit applies so there is zero stale window).
fn update_apply_guard_player_items(cur_items: &[Item]) {
    // Seqlock write of current player item hashes (even -> odd -> write -> even).
    let seq = GUARD_PLAYER_CUR_SEQ.load(Ordering::Relaxed);
    GUARD_PLAYER_CUR_SEQ.store(seq.wrapping_add(1), Ordering::Release);
    let n = cur_items.len().min(GUARD_MAX_CUR_HASHES);
    for (slot, item) in GUARD_PLAYER_CUR_HASHES.iter().zip(cur_items.iter()).take(n) {
        slot.store(item.hash, Ordering::Relaxed);
    }
    GUARD_PLAYER_CUR_LEN.store(n, Ordering::Relaxed);
    GUARD_PLAYER_CUR_SEQ.store(seq.wrapping_add(2), Ordering::Release);
}

pub fn update_apply_guard_companion(companion_addr: usize, flags: u8, cur_items: &[Item]) {
    GUARD_COMPANION_ADDR.store(companion_addr, Ordering::Relaxed);
    GUARD_COMPANION_FLAGS.store(flags, Ordering::Relaxed);
    update_apply_guard_companion_items(cur_items);
}

fn update_apply_guard_companion_items(cur_items: &[Item]) {
    let seq = GUARD_COMPANION_CUR_SEQ.load(Ordering::Relaxed);
    GUARD_COMPANION_CUR_SEQ.store(seq.wrapping_add(1), Ordering::Release);
    let n = cur_items.len().min(GUARD_MAX_CUR_HASHES);
    for (slot, item) in GUARD_COMPANION_CUR_HASHES.iter().zip(cur_items.iter()).take(n) {
        slot.store(item.hash, Ordering::Relaxed);
    }
    GUARD_COMPANION_CUR_LEN.store(n, Ordering::Relaxed);
    GUARD_COMPANION_CUR_SEQ.store(seq.wrapping_add(2), Ordering::Release);
}

pub fn take_intercepted_player_workout() -> bool {
    INTERCEPTED_PLAYER_WORKOUT.swap(false, Ordering::AcqRel)
}

pub fn take_intercepted_companion_workout() -> bool {
    INTERCEPTED_COMPANION_WORKOUT.swap(false, Ordering::AcqRel)
}

pub fn take_intercepted_player_sleep() -> bool {
    INTERCEPTED_PLAYER_SLEEP.swap(false, Ordering::AcqRel)
}

pub fn take_intercepted_companion_sleep() -> bool {
    INTERCEPTED_COMPANION_SLEEP.swap(false, Ordering::AcqRel)
}

pub fn take_intercepted_player_home_doorway() -> bool {
    INTERCEPTED_PLAYER_HOME_DOORWAY.swap(false, Ordering::AcqRel)
}

pub fn take_intercepted_companion_home_doorway() -> bool {
    INTERCEPTED_COMPANION_HOME_DOORWAY.swap(false, Ordering::AcqRel)
}

pub fn take_intercepted_player_towel_drop() -> bool {
    INTERCEPTED_PLAYER_TOWEL_DROP.swap(false, Ordering::AcqRel)
}

pub fn take_intercepted_companion_towel_drop() -> bool {
    INTERCEPTED_COMPANION_TOWEL_DROP.swap(false, Ordering::AcqRel)
}

/// Non-consuming peek so `tick_other` can bypass its 1.2 s scan throttle immediately whenever
/// `detour_ped_apply` intercepted a forced workout/sleep/doorway/towel swap on the companion.
pub fn peek_intercepted_companion_event() -> bool {
    INTERCEPTED_COMPANION_WORKOUT.load(Ordering::Acquire)
        || INTERCEPTED_COMPANION_SLEEP.load(Ordering::Acquire)
        || INTERCEPTED_COMPANION_HOME_DOORWAY.load(Ordering::Acquire)
        || INTERCEPTED_COMPANION_TOWEL_DROP.load(Ordering::Acquire)
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn guard_blocked_count() -> usize {
    GUARD_BLOCKED_TOTAL.load(Ordering::Relaxed)
}

pub fn deactivate_apply_guard() {
    GUARD_ACTIVE.store(false, Ordering::Release);
    GUARD_PLAYER_ADDR.store(0, Ordering::Release);
    GUARD_PLAYER_FLAGS.store(0, Ordering::Release);
    GUARD_COMPANION_ADDR.store(0, Ordering::Release);
    GUARD_COMPANION_FLAGS.store(0, Ordering::Release);
    INTERCEPTED_PLAYER_HOME_DOORWAY.store(false, Ordering::Release);
    INTERCEPTED_COMPANION_HOME_DOORWAY.store(false, Ordering::Release);
    INTERCEPTED_PLAYER_TOWEL_DROP.store(false, Ordering::Release);
    INTERCEPTED_COMPANION_TOWEL_DROP.store(false, Ordering::Release);
}

/// Classification of the entry bytes at `PED_APPLY_RVA` (`0x0277_8520`) so `outfit-lock` installs
/// cleanly whether pristine (`Fresh`) or already detoured by another mod such as Appearance Menu's
/// `char_swap` / `bbc-mods` (`ChainedE9` / `ChainedFf25`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardEntryKind {
    Fresh,
    ChainedE9(usize),
    ChainedFf25(usize),
    Mismatch,
}

pub fn classify_guard_entry(cur: &[u8], expected: &[u8], target: usize) -> GuardEntryKind {
    if cur.len() >= expected.len() && &cur[..expected.len()] == expected {
        return GuardEntryKind::Fresh;
    }
    if cur.len() >= 5 && cur[0] == 0xE9 {
        let rel = i32::from_le_bytes([cur[1], cur[2], cur[3], cur[4]]) as isize;
        let dest = target.wrapping_add(5).wrapping_add(rel as usize);
        if dest >= 0x1_0000 {
            return GuardEntryKind::ChainedE9(dest);
        }
    }
    if cur.len() >= 14 && cur[0] == 0xFF && cur[1] == 0x25 && cur[2..6] == [0, 0, 0, 0] {
        let dest = u64::from_le_bytes([
            cur[6], cur[7], cur[8], cur[9], cur[10], cur[11], cur[12], cur[13],
        ]) as usize;
        if dest >= 0x1_0000 {
            return GuardEntryKind::ChainedFf25(dest);
        }
    }
    GuardEntryKind::Mismatch
}

#[cfg(any(test, all(not(test), target_os = "windows", target_arch = "x86_64")))]
fn encode_guard_e9(from: usize, to: usize) -> Option<[u8; 5]> {
    let next = from.checked_add(5)?;
    let disp = i32::try_from(to as i128 - next as i128).ok()?;
    let mut b = [0xE9u8; 5];
    b[1..5].copy_from_slice(&disp.to_le_bytes());
    Some(b)
}

#[cfg(any(test, all(not(test), target_os = "windows", target_arch = "x86_64")))]
fn encode_guard_ff25(to: usize) -> [u8; 14] {
    let mut b = [0u8; 14];
    b[0..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    b[6..14].copy_from_slice(&(to as u64).to_le_bytes());
    b
}

#[cfg(all(not(test), target_os = "windows", target_arch = "x86_64"))]
unsafe fn chain_existing_ped_apply(
    target: usize,
    kind: GuardEntryKind,
    replacement: usize,
) -> core::result::Result<&'static str, String> {
    use core::ffi::c_void;
    use core::sync::atomic::AtomicU64;
    use viper_rt::win32::{
        self, MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_READWRITE,
    };

    let api = win32::api().ok_or_else(|| String::from("host Win32 APIs unavailable"))?;
    match kind {
        GuardEntryKind::ChainedE9(prev_dest) => {
            // Allocate one executable relay page within ±2 GiB of `target`.
            const STEP: usize = 64 * 1024;
            const MAX_DIST: usize = 0x7000_0000;
            const PAGE_LEN: usize = 4096;
            let aligned = target & !(STEP - 1);
            let mut relay_page: *mut c_void = core::ptr::null_mut();
            for step in 1..(MAX_DIST / STEP) {
                let hi = aligned.saturating_add(step * STEP);
                let p = (api.virtual_alloc)(
                    hi as *const c_void,
                    PAGE_LEN,
                    MEM_RESERVE | MEM_COMMIT,
                    PAGE_READWRITE,
                );
                if !p.is_null() {
                    relay_page = p;
                    break;
                }
                if let Some(lo) = aligned.checked_sub(step * STEP) {
                    if lo >= 0x1_0000 {
                        let p = (api.virtual_alloc)(
                            lo as *const c_void,
                            PAGE_LEN,
                            MEM_RESERVE | MEM_COMMIT,
                            PAGE_READWRITE,
                        );
                        if !p.is_null() {
                            relay_page = p;
                            break;
                        }
                    }
                }
            }
            if relay_page.is_null() {
                return Err(String::from("no relay page within rel32 reach"));
            }
            let relay = relay_page as usize;
            let relay_stub = encode_guard_ff25(replacement);
            let new_e9 = encode_guard_e9(target, relay)
                .ok_or_else(|| String::from("relay out of rel32 reach"))?;
            core::ptr::copy_nonoverlapping(relay_stub.as_ptr(), relay as *mut u8, relay_stub.len());
            let mut unused = 0u32;
            if (api.virtual_protect)(relay_page as *const c_void, PAGE_LEN, PAGE_EXECUTE_READ, &mut unused) == 0 {
                return Err(String::from("VirtualProtect(RX relay) failed"));
            }
            (api.flush_instruction_cache)((api.get_current_process)(), relay_page as *const c_void, relay_stub.len());

            // Publish previous detour target BEFORE patching `target + 1`.
            ORIG_PED_APPLY.store(prev_dest, Ordering::Release);

            let mut old_t = 0u32;
            if (api.virtual_protect)(target as *const c_void, 5, PAGE_EXECUTE_READWRITE, &mut old_t) == 0 {
                return Err(String::from("VirtualProtect(RWX chain-e9) failed"));
            }
            core::ptr::copy_nonoverlapping(new_e9[1..5].as_ptr(), (target + 1) as *mut u8, 4);
            (api.virtual_protect)(target as *const c_void, 5, old_t, &mut unused);
            (api.flush_instruction_cache)((api.get_current_process)(), target as *const c_void, 5);
            Ok("chained-e9")
        }
        GuardEntryKind::ChainedFf25(prev_dest) => {
            ORIG_PED_APPLY.store(prev_dest, Ordering::Release);
            let mut old_t = 0u32;
            if (api.virtual_protect)((target + 6) as *const c_void, 8, PAGE_EXECUTE_READWRITE, &mut old_t) == 0 {
                return Err(String::from("VirtualProtect(RWX chain-ff25) failed"));
            }
            if (target + 6) & 7 == 0 {
                AtomicU64::from_ptr((target + 6) as *mut u64).store(replacement as u64, Ordering::Release);
            } else {
                let bytes = (replacement as u64).to_le_bytes();
                core::ptr::copy_nonoverlapping(bytes.as_ptr(), (target + 6) as *mut u8, 8);
            }
            let mut unused = 0u32;
            (api.virtual_protect)((target + 6) as *const c_void, 8, old_t, &mut unused);
            (api.flush_instruction_cache)((api.get_current_process)(), target as *const c_void, 14);
            Ok("chained-ff25")
        }
        _ => Err(String::from("unexpected entry kind")),
    }
}

#[cfg(not(test))]
pub fn install_apply_guard() {
    if ORIG_PED_APPLY.load(Ordering::Acquire) != 0 {
        GUARD_ACTIVE.store(true, Ordering::Release);
        return;
    }
    let base = viper_rt::link::game_base();
    if base == 0 {
        return;
    }
    // SAFETY: `base` is the mapped game PE image; read `e_lfanew` and `SizeOfImage`.
    let image_size = unsafe {
        let e_lfanew = *((base + 0x3C) as *const u32) as usize;
        if e_lfanew == 0 || e_lfanew > 0x1000 {
            return;
        }
        *((base + e_lfanew + 0x50) as *const u32) as usize
    };
    let end = (PED_APPLY_RVA as usize).saturating_add(PED_APPLY_PROLOGUE.len());
    if end > image_size {
        return;
    }
    let target = base + PED_APPLY_RVA as usize;
    // SAFETY: `target..target+19` is inside the mapped game image.
    let cur = unsafe { core::slice::from_raw_parts(target as *const u8, PED_APPLY_PROLOGUE.len()) };
    let kind = classify_guard_entry(cur, &PED_APPLY_PROLOGUE, target);
    match kind {
        GuardEntryKind::Fresh => {
            // SAFETY: 19-byte position-independent prologue verified byte-for-byte before patching.
            match unsafe {
                viper_rt::hooks::detour_prologue(
                    base,
                    image_size,
                    PED_APPLY_RVA,
                    &PED_APPLY_PROLOGUE,
                    detour_ped_apply as *const core::ffi::c_void,
                    Some(&ORIG_PED_APPLY),
                )
            } {
                Ok(Some(_)) => {
                    GUARD_ACTIVE.store(true, Ordering::Release);
                    viper::log!("outfit-lock: installed zero-flash forced-outfit guard at {PED_APPLY_RVA:#010x} (fresh)");
                }
                Ok(None) => {
                    viper::log!("outfit-lock: forced-outfit guard site already detoured; using watcher fallback");
                }
                Err(e) => {
                    viper::log!("outfit-lock: forced-outfit guard skipped ({e}); using watcher fallback");
                }
            }
        }
        GuardEntryKind::ChainedE9(_) | GuardEntryKind::ChainedFf25(_) => {
            #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
            match unsafe { chain_existing_ped_apply(target, kind, detour_ped_apply as *const () as usize) } {
                Ok(mode) => {
                    GUARD_ACTIVE.store(true, Ordering::Release);
                    viper::log!(
                        "outfit-lock: installed zero-flash forced-outfit guard at {PED_APPLY_RVA:#010x} ({mode}, coexisting with prior hook)"
                    );
                }
                Err(e) => {
                    viper::log!("outfit-lock: forced-outfit guard chain failed ({e}); using watcher fallback");
                }
            }
        }
        GuardEntryKind::Mismatch => {
            viper::log!("outfit-lock: forced-outfit guard prologue mismatch; using watcher fallback");
        }
    }
}

#[cfg(test)]
pub fn install_apply_guard() {}

#[cfg(not(test))]
fn snapshot_player_cur_hashes(buf: &mut [u32; GUARD_MAX_CUR_HASHES]) -> usize {
    for _ in 0..3 {
        let s1 = GUARD_PLAYER_CUR_SEQ.load(Ordering::Acquire);
        if (s1 & 1) != 0 {
            continue;
        }
        let n = GUARD_PLAYER_CUR_LEN.load(Ordering::Relaxed).min(GUARD_MAX_CUR_HASHES);
        for (dst, src) in buf.iter_mut().zip(GUARD_PLAYER_CUR_HASHES.iter()).take(n) {
            *dst = src.load(Ordering::Relaxed);
        }
        core::sync::atomic::fence(Ordering::Acquire);
        let s2 = GUARD_PLAYER_CUR_SEQ.load(Ordering::Acquire);
        if s1 == s2 {
            return n;
        }
    }
    0
}

#[cfg(not(test))]
fn snapshot_companion_cur_hashes(buf: &mut [u32; GUARD_MAX_CUR_HASHES]) -> usize {
    for _ in 0..4 {
        let s1 = GUARD_COMPANION_CUR_SEQ.load(Ordering::Acquire);
        if (s1 & 1) != 0 {
            continue;
        }
        let n = GUARD_COMPANION_CUR_LEN.load(Ordering::Relaxed).min(GUARD_MAX_CUR_HASHES);
        for (dst, src) in buf.iter_mut().zip(GUARD_COMPANION_CUR_HASHES.iter()).take(n) {
            *dst = src.load(Ordering::Relaxed);
        }
        core::sync::atomic::fence(Ordering::Acquire);
        let s2 = GUARD_COMPANION_CUR_SEQ.load(Ordering::Acquire);
        if s1 == s2 {
            return n;
        }
    }
    0
}

#[cfg(not(test))]
extern "C" fn detour_ped_apply(
    ped: usize,
    req_id: *const u32,
    mode: u8,
    p4: u32,
    p5: usize,
    p6: usize,
    p7: usize,
    p8: usize,
) -> bool {
    let orig_addr = ORIG_PED_APPLY.load(Ordering::Acquire);
    // SAFETY: published by `detour_prologue` before the entry was patched.
    let orig: extern "C" fn(usize, *const u32, u8, u32, usize, usize, usize, usize) -> bool =
        unsafe { core::mem::transmute(orig_addr) };

    if !GUARD_ACTIVE.load(Ordering::Relaxed)
        || IN_OUR_APPLY.load(Ordering::Acquire)
        || ped == 0
        || req_id.is_null()
    {
        return orig(ped, req_id, mode, p4, p5, p6, p7, p8);
    }

    let is_player = ped == GUARD_PLAYER_ADDR.load(Ordering::Relaxed);
    let is_companion = !is_player && ped == GUARD_COMPANION_ADDR.load(Ordering::Relaxed);
    if !is_player && !is_companion {
        return orig(ped, req_id, mode, p4, p5, p6, p7, p8);
    }

    let flags = if is_player {
        GUARD_PLAYER_FLAGS.load(Ordering::Relaxed)
    } else {
        GUARD_COMPANION_FLAGS.load(Ordering::Relaxed)
    };
    if flags == 0 || GUARD_SUPPRESS_UI.load(Ordering::Relaxed) || viper::host::any_menu_blocking() {
        return orig(ped, req_id, mode, p4, p5, p6, p7, p8);
    }

    // SAFETY: `req_id` is a valid non-null pointer to GTA VI's 12-byte outfit request ID.
    let w0 = unsafe { *req_id };
    let allow_mask = GUARD_ALLOW_MASK.load(Ordering::Relaxed);

    // Zero-overhead O(1) fast-path BEFORE `OUTFIT_CONTAINER_FIND` (`OUTFIT_CONTAINER_LOCK`) and
    // `SafeMem` (`VirtualQuery`): resolves exact preset hashes (Swim/Sleep/Robes/Workout),
    // layered/partial applies (`mode != 0`), and non-strict Outside states (`!strict_or_home`)
    // in ~5 ns with zero lock contention!
    if let Some((block, forced_workout)) = guard_fast_decision(flags, allow_mask, w0, mode) {
        if block {
            GUARD_BLOCKED_TOTAL.fetch_add(1, Ordering::Relaxed);
            if forced_workout {
                if is_player {
                    INTERCEPTED_PLAYER_WORKOUT.store(true, Ordering::Release);
                } else {
                    INTERCEPTED_COMPANION_WORKOUT.store(true, Ordering::Release);
                }
            } else if (flags & GUARD_FLAG_SLEEP_WATCH) != 0 && is_guard_sleep_hash(w0) {
                if is_player {
                    INTERCEPTED_PLAYER_SLEEP.store(true, Ordering::Release);
                } else {
                    INTERCEPTED_COMPANION_SLEEP.store(true, Ordering::Release);
                }
            }
            return true;
        }
        return orig(ped, req_id, mode, p4, p5, p6, p7, p8);
    }

    let mut cur_buf = [0u32; GUARD_MAX_CUR_HASHES];
    let cur_n = if is_player {
        snapshot_player_cur_hashes(&mut cur_buf)
    } else {
        snapshot_companion_cur_hashes(&mut cur_buf)
    };
    let cur_slice = &cur_buf[..cur_n];

    // Safely read incoming container items: prefer `+0x18C`/`+0x190` live-item array (24-byte
    // stride), falling back to `+0x8C`/`+0x90` (`ItemDef*` array, hash at `+0x50`) when empty.
    let mut inc_buf = [(0u32, GuardItemKind::Other); 128];
    let mut inc_len: Option<usize> = None;
    let mut added_sports_core = false;
    // SAFETY: `OUTFIT_CONTAINER_FIND` is a verified layout symbol taking `*const [u32; 3]`.
    let find_fn: extern "C" fn(*const u32) -> usize =
        unsafe { core::mem::transmute(game_addr(cmd::OUTFIT_CONTAINER_FIND.rva)) };
    let cont = find_fn(req_id);
    if cont != 0 {
        let mut m = SafeMem::default();
        if let (Some(cnt), Some(arr)) = (
            m.get::<u32>(cont + CONT_LIVE_ITEM_COUNT),
            m.get::<usize>(cont + CONT_LIVE_ITEMS_PTR),
        ) {
            let n = (cnt as usize).min(inc_buf.len());
            if n > 0 && arr != 0 {
                let mut ok_all = true;
                for (i, dst) in inc_buf.iter_mut().take(n).enumerate() {
                    if let Some(h) = m.get::<u32>(arr + i * CONT_LIVE_ITEM_STRIDE) {
                        dst.0 = h;
                    } else {
                        ok_all = false;
                        break;
                    }
                }
                if ok_all {
                    inc_len = Some(n);
                }
            }
        }
        if inc_len.is_none() {
            if let (Some(cnt), Some(arr)) = (
                m.get::<u32>(cont + cmd::ped_outfit::CONT_ITEM_COUNT),
                m.get::<usize>(cont + cmd::ped_outfit::CONT_ITEMS),
            ) {
                let n = (cnt as usize).min(inc_buf.len());
                if n > 0 && arr != 0 {
                    let mut ok_all = true;
                    for (i, dst) in inc_buf.iter_mut().take(n).enumerate() {
                        if let Some(item_ptr) = m.get::<usize>(arr + i * core::mem::size_of::<usize>()) {
                            if item_ptr != 0 {
                                if let Some(h) = m.get::<u32>(item_ptr + cmd::ped_outfit::ITEM_DEF_HASH) {
                                    dst.0 = h;
                                    continue;
                                }
                            }
                        }
                        ok_all = false;
                        break;
                    }
                    if ok_all {
                        inc_len = Some(n);
                    }
                }
            }
        }
        // Probe `PIECES_GLOBAL` when >= 2 new hashes appear (multi-slot forced default swap) OR
        // when `GUARD_FLAG_SLEEP_WATCH` is active / ped is wearing a shower towel and >= 1 new
        // hash appears (morning underwear or towel-drop -> underwear swap).
        if let Some(n) = inc_len {
            let added_count = inc_buf[..n]
                .iter()
                .filter(|&&(h, _)| h != 0 && !cur_slice.contains(&h))
                .count();
            let sleep_watch = (flags & GUARD_FLAG_SLEEP_WATCH) != 0;
            let workout_watch = (flags & GUARD_FLAG_WORKOUT_WATCH) != 0;
            let wearing_towel = is_guard_towel_in(cur_slice);
            let inspect_all = sleep_watch || wearing_towel;
            if added_count >= 2 || (inspect_all && added_count >= 1) {
                if let Some(hdr) = read_pieces_header(&mut m) {
                    for slot in &mut inc_buf[..n] {
                        let h = slot.0;
                        let is_new = h != 0 && !cur_slice.contains(&h);
                        if h == 0 || (!inspect_all && !is_new) {
                            continue;
                        }
                        if let Some(rec) = probe_piece_record(&mut m, hdr, h) {
                            let kind = resolve_kind_direct(&mut m, hdr, rec);
                            let gk = guard_classify_kind(kind);
                            slot.1 = gk;
                            if workout_watch
                                && is_new
                                && matches!(gk, GuardItemKind::CoreShirt | GuardItemKind::CorePants)
                                && resolve_is_sports_direct(&mut m, hdr, rec)
                            {
                                added_sports_core = true;
                            }
                        }
                    }
                }
            }
        }
    }

    let (block, forced_workout) = guard_should_block(
        flags,
        false,
        allow_mask,
        w0,
        mode,
        cur_slice,
        inc_len.map(|n| &inc_buf[..n]),
    );
    if block {
        GUARD_BLOCKED_TOTAL.fetch_add(1, Ordering::Relaxed);
        let wearing_towel = is_guard_towel_in(cur_slice);
        let morning_attire = inc_len.is_some_and(|n| is_guard_morning_attire(cur_slice, &inc_buf[..n]));
        if forced_workout || (added_sports_core && (flags & GUARD_FLAG_WORKOUT_WATCH) != 0) {
            if is_player {
                INTERCEPTED_PLAYER_WORKOUT.store(true, Ordering::Release);
            } else {
                INTERCEPTED_COMPANION_WORKOUT.store(true, Ordering::Release);
            }
        } else if wearing_towel {
            // Dropping a shower towel into default underwear or default clothes: signal towel drop
            // (never mis-trigger Sleepwear when walking out the front door in a towel; sitting on
            // bed in a towel is picked up by the bed/sleep scene or exact SLEEPWEAR hash!).
            if is_player {
                INTERCEPTED_PLAYER_TOWEL_DROP.store(true, Ordering::Release);
            } else {
                INTERCEPTED_COMPANION_TOWEL_DROP.store(true, Ordering::Release);
            }
        } else if (flags & GUARD_FLAG_SLEEP_WATCH) != 0 && morning_attire {
            if is_player {
                INTERCEPTED_PLAYER_SLEEP.store(true, Ordering::Release);
            } else {
                INTERCEPTED_COMPANION_SLEEP.store(true, Ordering::Release);
            }
        } else if (flags & GUARD_FLAG_HOME_THRESHOLD) != 0 {
            if is_player {
                INTERCEPTED_PLAYER_HOME_DOORWAY.store(true, Ordering::Release);
            } else {
                INTERCEPTED_COMPANION_HOME_DOORWAY.store(true, Ordering::Release);
            }
        }
        return true;
    }

    orig(ped, req_id, mode, p4, p5, p6, p7, p8)
}

// --- Lock-free PedClothComponent fingerprint cache ------------------------------------------------
//
// `Outfit::of(g, ped)` + `items()` + `release()` acquires GTA VI's `OUTFIT_LOCK` 4 times and
// allocates/frees a script outfit pool slot on every call. Polling it every 400 ms (and 1200 ms
// for the companion) contends directly with GTA VI's clothing worker thread during quick-wheel
// hat/glasses/mask and wardrobe outfit rebuilds.
//
// Instead, we read a lock-free 64-bit fingerprint directly from the ped's `PedClothComponent`
// (`v + 0x160` count, `v + 0x168` pages, `page + (i%3)*0x28 + 8` -> `[hash, variant]`):
// - If `count == 0` (ped is actively mid-rebuild on the worker thread), we skip `Outfit::of` on
//   this tick so we never stall the main thread on `OUTFIT_LOCK` mid-swap.
// - If `(ped_addr, model, fingerprint)` is unchanged, we reuse the cached authoritative `Outfit::of`
//   items with ZERO `OUTFIT_LOCK` acquisitions and ZERO script outfit pool churn.
// - Only when the fingerprint actually changes (or on first observation / unsupported layout) do
//   we call `Outfit::of(g, ped)` once to refresh the exact authoritative item list.

#[cfg(not(test))]
const ENT_HANDLE_OFF: usize = 0x9C;
#[cfg(not(test))]
const RVA_COMP_MUL: u32 = 0x0ABB_EECC;
#[cfg(not(test))]
const RVA_COMP_TABLE: u32 = 0x0ABB_EED8;
#[cfg(not(test))]
const RVA_COMP_POOL: u32 = 0x0ABB_EEE8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PedClothProbe {
    Ready(u64),
    Rebuilding,
    Unavailable,
}

#[inline]
pub fn fold_cloth_fingerprint(count: usize, pairs: impl IntoIterator<Item = (u32, u32)>) -> u64 {
    let mut xor_acc = 0x9E37_79B9_7F4A_7C15u64 ^ (count as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let mut sum_acc = (count as u64).wrapping_mul(0x94D0_49BB_1331_11EB);
    for (h, v) in pairs {
        let mut x = ((h as u64) << 32) | (v as u64);
        x ^= x >> 30;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 27;
        xor_acc ^= x;
        sum_acc = sum_acc.wrapping_add(x.rotate_left(17));
    }
    xor_acc ^ sum_acc.rotate_left(29)
}

#[cfg(not(test))]
pub fn probe_ped_cloth_fingerprint(ped_addr: usize) -> PedClothProbe {
    if ped_addr < 0x1_0000 {
        return PedClothProbe::Unavailable;
    }
    let mut m = SafeMem::default();
    let Some(handle) = m.get::<u32>(ped_addr + ENT_HANDLE_OFF) else {
        return PedClothProbe::Unavailable;
    };
    if (handle & 0x3E_0000) != 0x6_0000 {
        return PedClothProbe::Unavailable;
    }
    let (Some(mul), Some(table), Some(pool)) = (
        m.get::<u32>(game_addr(RVA_COMP_MUL)),
        m.get::<usize>(game_addr(RVA_COMP_TABLE)),
        m.get::<usize>(game_addr(RVA_COMP_POOL)),
    ) else {
        return PedClothProbe::Unavailable;
    };
    let idx = ((handle & 0x1_FFFF).wrapping_mul(mul)).wrapping_add(7) as usize;
    let Some(e) = m.get::<u16>(table.wrapping_add(idx.wrapping_mul(2))).filter(|&e| e != 0xFFFF) else {
        return PedClothProbe::Unavailable;
    };
    let (Some(stride), Some(first)) = (m.get::<u64>(pool + 0x78), m.get::<u64>(pool + 0x70)) else {
        return PedClothProbe::Unavailable;
    };
    let v = (e as u64).wrapping_mul(stride).wrapping_add(first) as usize;
    if v < 0x1_0000 {
        return PedClothProbe::Unavailable;
    }
    let Some(raw_count) = m.get::<u32>(v + 0x160) else {
        return PedClothProbe::Unavailable;
    };
    if raw_count == 0 {
        return PedClothProbe::Rebuilding;
    }
    let count = raw_count as usize;
    if count > 400 {
        return PedClothProbe::Unavailable;
    }
    let mut xor_acc = 0x9E37_79B9_7F4A_7C15u64 ^ (count as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let mut sum_acc = (count as u64).wrapping_mul(0x94D0_49BB_1331_11EB);
    for i in 0..count {
        let Some(page) = m.get::<usize>(v + 0x168 + (i / 3) * 8) else {
            return PedClothProbe::Unavailable;
        };
        let Some(item_ptr) = m.get::<usize>(page + (i % 3) * 0x28 + 8) else {
            return PedClothProbe::Unavailable;
        };
        let Some([h, var]) = m.get::<[u32; 2]>(item_ptr) else {
            return PedClothProbe::Unavailable;
        };
        let mut x = ((h as u64) << 32) | (var as u64);
        x ^= x >> 30;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x ^= x >> 27;
        xor_acc ^= x;
        sum_acc = sum_acc.wrapping_add(x.rotate_left(17));
    }
    PedClothProbe::Ready(xor_acc ^ sum_acc.rotate_left(29))
}

#[cfg(test)]
pub fn probe_ped_cloth_fingerprint(_ped_addr: usize) -> PedClothProbe {
    PedClothProbe::Unavailable
}

#[derive(Default)]
pub struct PedItemsCache {
    ped_addr: usize,
    model: Option<Model>,
    fingerprint: u64,
    valid: bool,
    items: Vec<Item>,
}

impl PedItemsCache {
    pub fn get_if_unchanged(&self, ped_addr: usize, model: Model, fingerprint: u64) -> Option<&[Item]> {
        (self.valid
            && self.ped_addr == ped_addr
            && self.model == Some(model)
            && self.fingerprint == fingerprint
            && !self.items.is_empty())
        .then_some(self.items.as_slice())
    }

    pub fn update(&mut self, ped_addr: usize, model: Model, fingerprint: u64, items: Vec<Item>) {
        self.ped_addr = ped_addr;
        self.model = Some(model);
        self.fingerprint = fingerprint;
        self.items = items;
        self.valid = !self.items.is_empty();
    }

    pub fn invalidate(&mut self) {
        self.valid = false;
        self.items.clear();
    }
}

/// Reads `ped`'s sorted worn items, skipping `Outfit::of` (`OUTFIT_LOCK` x4) whenever the lock-free
/// `PedClothComponent` fingerprint matches the cached observation (and skipping the tick cleanly if
/// the ped's cloth component is mid-rebuild with `count == 0`).
pub fn read_ped_items_cached(
    g: &Game<'_>,
    core: &Rc<RefCell<Core>>,
    ped: &viper::Ped<'_>,
    model: Model,
    is_player: bool,
) -> Option<Vec<Item>> {
    let addr = ped.entity().address();
    match probe_ped_cloth_fingerprint(addr) {
        PedClothProbe::Rebuilding => return None,
        PedClothProbe::Ready(fp) => {
            {
                let c = core.borrow();
                let cache = if is_player { &c.player_items_cache } else { &c.companion_items_cache };
                if let Some(items) = cache.get_if_unchanged(addr, model, fp) {
                    return Some(items.to_vec());
                }
            }
            let Ok(cur) = Outfit::of(g, ped) else { return None };
            let mut items = cur.items(g);
            cur.release(g);
            if items.is_empty() {
                return None;
            }
            items.sort_unstable_by_key(|i| (i.hash, i.variant));
            let mut c = core.borrow_mut();
            let cache = if is_player { &mut c.player_items_cache } else { &mut c.companion_items_cache };
            cache.update(addr, model, fp, items.clone());
            Some(items)
        }
        PedClothProbe::Unavailable => {
            {
                let mut c = core.borrow_mut();
                let cache = if is_player { &mut c.player_items_cache } else { &mut c.companion_items_cache };
                cache.invalidate();
            }
            let Ok(cur) = Outfit::of(g, ped) else { return None };
            let mut items = cur.items(g);
            cur.release(g);
            if items.is_empty() {
                return None;
            }
            items.sort_unstable_by_key(|i| (i.hash, i.variant));
            Some(items)
        }
    }
}

fn outfit_request_id(o: Outfit) -> [u64; 2] {
    let mut a = Args::new();
    a.u32(o.handle());
    // SAFETY: (u32 outfit) -> 12-byte request id in two slots.
    let r = unsafe { raw::call(&cmd::OUTFIT_REQUEST_ID, &a, 2) };
    [r.0[0], r.0[1] & 0xFFFF_FFFF]
}

fn outfit_request_is_loaded(id: [u64; 2]) -> bool {
    let mut a = Args::new();
    a.u64(id[0]).u64(id[1]);
    // SAFETY: (12-byte request id in two slots) -> bool.
    unsafe { raw::call(&cmd::OUTFIT_REQUEST_IS_LOADED, &a, 1) }.bool()
}

fn apply_outfit_request_id(id: [u64; 2], ped: ScriptHandle) -> bool {
    IN_OUR_APPLY.store(true, Ordering::Release);
    let mut a = Args::new();
    a.handle(ped).u64(id[0]).u64(id[1]).bool(false);
    // SAFETY: (Handle ped, 12-byte request id in two slots, bool) -> bool.
    let ok = unsafe { raw::call(&cmd::PED_APPLY_OUTFIT_REQUEST, &a, 1) }.bool();
    IN_OUR_APPLY.store(false, Ordering::Release);
    ok
}

// --- Core state and dressing the player --------------------------------------------------------------

/// Who asked to keep NPC clothing sets loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Keeper {
    Lock,
    Layers,
    /// Outfit Lock's outfit for the other protagonist.
    Other,
}

/// Called once an apply finished: the items the game accepted, or why it failed.
pub type Done = Box<dyn FnOnce(&Game<'_>, Result<Vec<Item>>)>;

/// A pre-streamed outfit kept warm in GTA VI's streaming cache so Home / Outside / Workout
/// swaps apply synchronously on the threshold tick with zero cold streaming hitch.
struct PreparedOutfit {
    items: Vec<Item>,
    accepted: Vec<Item>,
    outfit: Outfit,
    req_id: [u64; 2],
    used: u64,
}

#[derive(Default)]
pub struct Core {
    pub holds: crate::wardrobe_hold::Holds,
    pub catalog: Catalog,
    /// The scheduler's clock at the last tick or menu event (no clock calls in tests).
    pub now: u64,
    held_sets: BTreeMap<usize, u16>,
    keep: BTreeMap<Keeper, Vec<Item>>,
    applying: bool,
    apply_gen: u64,
    /// The last apply that finished (any part); lets a watcher take the result as its new baseline.
    pub done_gen: u64,
    /// `(hash, variant)` pairs already passed through `allow_item` (or already observed live on a
    /// ped) this session so repeated swaps skip redundant `OUTFIT_LOCK` acquisitions.
    allowed_items: BTreeSet<(u32, u32)>,
    /// Cached byte-signature checks for `allow_supported()` and `sets_supported()` (checked once).
    allow_ok: Option<bool>,
    sets_ok: Option<bool>,
    /// Pre-streamed `Outfit` handles kept warm for instant threshold/preset swaps (LRU cap 8).
    prepared: Vec<PreparedOutfit>,
    prep_seq: u64,
    /// Lock-free `PedClothComponent` fingerprint caches (avoid 4x `OUTFIT_LOCK` per steady tick).
    player_items_cache: PedItemsCache,
    companion_items_cache: PedItemsCache,
}

impl Core {
    pub fn applying(&self) -> bool {
        self.applying
    }

    pub fn has_prepared(&self, items: &[Item]) -> bool {
        self.prepared.iter().any(|p| p.items == items)
    }

    pub fn prepared_len(&self) -> usize {
        self.prepared.len()
    }

    fn touch_prepared(&mut self, items: &[Item]) -> bool {
        if let Some(p) = self.prepared.iter_mut().find(|p| p.items == items) {
            self.prep_seq = self.prep_seq.wrapping_add(1);
            p.used = self.prep_seq;
            return true;
        }
        false
    }

    fn borrow_prepared(&mut self, items: &[Item]) -> Option<([u64; 2], Vec<Item>)> {
        let idx = self.prepared.iter().position(|p| p.items == items)?;
        self.prep_seq = self.prep_seq.wrapping_add(1);
        let used = self.prep_seq;
        let entry = &mut self.prepared[idx];
        entry.used = used;
        Some((entry.req_id, entry.accepted.clone()))
    }

    fn insert_prepared(&mut self, entry: PreparedOutfit, max_len: usize) -> Option<Outfit> {
        if let Some(existing) = self.prepared.iter_mut().find(|p| p.items == entry.items) {
            self.prep_seq = self.prep_seq.wrapping_add(1);
            existing.used = self.prep_seq;
            // Caller's duplicate handle should be released so we never leak an Outfit slot.
            return Some(entry.outfit);
        }
        let evicted = self.evict_lru_prepared(max_len);
        self.prep_seq = self.prep_seq.wrapping_add(1);
        let mut entry = entry;
        entry.used = self.prep_seq;
        self.prepared.push(entry);
        evicted
    }

    #[cfg(test)]
    fn take_prepared(&mut self, items: &[Item]) -> Option<PreparedOutfit> {
        let idx = self.prepared.iter().position(|p| p.items == items)?;
        Some(self.prepared.remove(idx))
    }

    fn evict_lru_prepared(&mut self, max_len: usize) -> Option<Outfit> {
        if self.prepared.len() < max_len {
            return None;
        }
        let idx = self
            .prepared
            .iter()
            .enumerate()
            .min_by_key(|(_, p)| p.used)
            .map(|(i, _)| i)?;
        Some(self.prepared.remove(idx).outfit)
    }

    pub fn release_all_prepared(&mut self, g: &Game<'_>) {
        for p in core::mem::take(&mut self.prepared) {
            p.outfit.release(g);
        }
    }

    fn is_allow_supported(&mut self) -> bool {
        *self.allow_ok.get_or_insert_with(allow_supported)
    }

    fn is_sets_supported(&mut self) -> bool {
        *self.sets_ok.get_or_insert_with(sets_supported)
    }

    /// Returns `true` the first time `(item.hash, item.variant)` is seen this session.
    pub fn mark_allowed(&mut self, item: Item) -> bool {
        let key = (item.hash, item.variant);
        if self.allowed_items.contains(&key) {
            return false;
        }
        if self.allowed_items.len() < MAX_ALLOWED_CACHE {
            self.allowed_items.insert(key);
        }
        true
    }

    /// Marks items already worn live on a ped as allowed (they are already permitted by the game,
    /// so subsequent restores/swaps never contend on `OUTFIT_LOCK` for them).
    pub fn mark_worn_allowed(&mut self, items: &[Item]) {
        for &item in items {
            let _ = self.mark_allowed(item);
        }
    }

    /// Makes sure `items` are classified (see [`Catalog::know`]).
    pub fn know_items(&mut self, items: &[Item]) {
        let now = self.now;
        self.catalog.know_items(items, now);
    }

    /// Live-ped fast path: probes `PIECES_GLOBAL` only without ever parsing `NPC_CACHE`.
    pub fn know_live_items(&mut self, items: &[Item]) {
        let now = self.now;
        self.catalog.know_live_items(items, now);
    }

    /// The outfit a part wants kept dressable: NPC sets its pieces need stay loaded.
    pub fn set_keep(&mut self, who: Keeper, items: &[Item]) {
        if self.keep.get(&who).map(|v| v.as_slice()) != Some(items) {
            self.keep.insert(who, items.to_vec());
        }
    }

    /// Requests the NPC sets `items` need; skips any item already present in `PIECES_GLOBAL` so
    /// protagonist/wardrobe clothing NEVER triggers a 916 KB `NPC_CACHE` parse or spurious
    /// `SET_REQUEST` disk streaming stalls.
    fn hold_sets_for(&mut self, items: &[Item]) -> (Vec<u16>, Vec<u32>) {
        let mut m = SafeMem::default();
        let missing_hashes: Vec<u32> = if let Some(hdr) = read_pieces_header(&mut m) {
            items
                .iter()
                .map(|i| i.hash)
                .filter(|&h| probe_piece_record(&mut m, hdr, h).is_none())
                .collect()
        } else {
            items.iter().map(|i| i.hash).collect()
        };
        if missing_hashes.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let mut sources: BTreeMap<usize, NpcSource> = BTreeMap::new();
        let mut npc_hashes = Vec::new();
        let cache = self.catalog.npc();
        for hash in missing_hashes {
            if let Some((idx, src)) = cache.source_of(hash) {
                sources.insert(idx, src);
                npc_hashes.push(hash);
            }
        }
        let mut wait = Vec::new();
        if !sources.is_empty() && self.is_sets_supported() {
            for (idx, src) in sources {
                let word = match self.held_sets.entry(idx) {
                    alloc::collections::btree_map::Entry::Occupied(e) => *e.get(),
                    alloc::collections::btree_map::Entry::Vacant(e) => match sets_start_unchecked(src) {
                        Some(word) => *e.insert(word),
                        None => {
                            viper::log!("outfit-tools: failed to request NPC set {idx} ({:08X})", src.set);
                            continue;
                        }
                    },
                };
                if !sets_ready(word) {
                    wait.push(word);
                }
            }
        }
        npc_hashes.sort_unstable();
        npc_hashes.dedup();
        (wait, npc_hashes)
    }

    /// Releases the NPC sets no kept outfit needs. Zero-cost when no NPC sets are held.
    pub fn release_unused_sets(&mut self) {
        if self.held_sets.is_empty() {
            return;
        }
        let mut keep: BTreeSet<usize> = BTreeSet::new();
        let cache = self.catalog.npc();
        for items in self.keep.values() {
            for item in items {
                if let Some((idx, _)) = cache.source_of(item.hash) {
                    keep.insert(idx);
                }
            }
        }
        self.held_sets.retain(|idx, word| {
            let kept = keep.contains(idx);
            if !kept {
                sets_stop(*word);
            }
            kept
        });
    }

    pub fn release_all_sets(&mut self) {
        for (_, word) in core::mem::take(&mut self.held_sets) {
            sets_stop(word);
        }
    }

    /// Ends apply `gen`; false if a newer one replaced it.
    fn finish(&mut self, gen: u64) -> bool {
        if self.apply_gen != gen {
            return false;
        }
        self.applying = false;
        self.done_gen = gen;
        self.player_items_cache.invalidate();
        self.companion_items_cache.invalidate();
        true
    }
}

fn finish(g: &Game<'_>, core: &Rc<RefCell<Core>>, gen: u64, done: Done, res: Result<Vec<Item>>) {
    let current = core.borrow_mut().finish(gen);
    if current {
        done(g, res);
    }
}

/// Pre-streams `items` into `Core::prepared` while idle so the upcoming Home / Outside / Workout
/// threshold swap applies immediately with zero cold streaming hitch. Returns `true` if a new
/// background streaming request was started.
pub fn prewarm(g: &Game<'_>, core: &Rc<RefCell<Core>>, items: Vec<Item>) -> bool {
    if items.is_empty() {
        return false;
    }
    let (allow_unseen, evicted) = {
        let mut c = core.borrow_mut();
        if c.applying || c.touch_prepared(&items) {
            return false;
        }
        let (wait, npc_hashes) = c.hold_sets_for(&items);
        if !wait.is_empty() || !pieces_listed(&npc_hashes) {
            // NPC sets started streaming in background; retry on a subsequent idle tick once listed.
            return false;
        }
        let unseen = if c.is_allow_supported() {
            items.iter().copied().filter(|&item| c.mark_allowed(item)).collect()
        } else {
            Vec::new()
        };
        let evicted = c.evict_lru_prepared(MAX_PREPARED);
        (unseen, evicted)
    };
    if let Some(old) = evicted {
        old.release(g);
    }
    if !allow_unseen.is_empty() {
        let _ = allow_items_batched(&allow_unseen);
    }
    let Ok(outfit) = Outfit::new(g) else {
        return false;
    };
    let mut accepted: Vec<Item> = Vec::with_capacity(items.len());
    for &item in &items {
        if outfit.add(g, item).is_ok() {
            accepted.push(item);
        }
    }
    // SAFETY: inside VIper's hook, with an outfit handle we own.
    if accepted.is_empty() || !unsafe { engine::outfit_request(outfit.handle()) } {
        outfit.release(g);
        return false;
    }
    let req_id = outfit_request_id(outfit);
    let mut c = core.borrow_mut();
    c.prep_seq = c.prep_seq.wrapping_add(1);
    let used = c.prep_seq;
    c.prepared.push(PreparedOutfit {
        items,
        accepted,
        outfit,
        req_id,
        used,
    });
    true
}

/// Puts `items` on the player: streams the NPC sets they need, unlocks story-gated styles, then
/// applies them as one outfit. Does nothing (and never calls `done`) while another apply runs.
pub fn apply(g: &Game<'_>, core: &Rc<RefCell<Core>>, items: Vec<Item>, reason: &'static str, done: Done) -> Result<()> {
    apply_to(g, core, None, items, reason, done)
}

/// Like [`apply`], but dresses `ped` (a script handle) instead of the player when it is `Some`
/// (Outfit Lock's "Also Apply to the Other Protagonist").
pub fn apply_to(g: &Game<'_>, core: &Rc<RefCell<Core>>, ped: Option<ScriptHandle>, mut items: Vec<Item>, reason: &'static str, done: Done) -> Result<()> {
    let actor = match ped {
        Some(h) => g.ped_from_handle(h).ok_or(Error::EntityGone)?,
        None => *g.player()?,
    };
    let model = actor.model()?.hash();
    let held = core.borrow().holds.blocks(model, &items);
    core.borrow_mut().holds.saved(g, model, &mut items);
    let before = Outfit::of(g, &actor).map(|o| {
        let live = o.items(g);
        o.release(g);
        live
    })?;
    if held && items.len() == before.len() && items.iter().all(|i| before.contains(i)) {
        return Ok(());
    }
    let done: Done = alloc::boxed::Box::new(move |g, res| {
        if let Ok(applied) = &res {
            for i in applied.iter().filter(|i| !before.contains(i)) {
                viper::log!("outfit-tools: applied {:08X}:{:08X} model={model:016X} reason={reason}", i.hash, i.variant);
            }
        }
        done(g, res)
    });
    if items.is_empty() {
        return Err(Error::InvalidArgument("the outfit is empty"));
    }
    let (gen, prepped, wait, npc_hashes) = {
        let mut c = core.borrow_mut();
        if c.applying {
            return Ok(());
        }
        c.applying = true;
        c.apply_gen = c.apply_gen.wrapping_add(1);
        let gen = c.apply_gen;
        if let Some((req_id, accepted)) = c.borrow_prepared(&items) {
            (gen, Some((req_id, accepted)), Vec::new(), Vec::new())
        } else {
            let (wait, npc_hashes) = c.hold_sets_for(&items);
            (gen, None, wait, npc_hashes)
        }
    };

    if let Some((req_id, accepted)) = prepped {
        return apply_prepared(g, core, gen, ped, req_id, accepted, done);
    }

    if wait.is_empty() && pieces_listed(&npc_hashes) {
        return stream(g, core, gen, ped, items, done);
    }

    viper::log!(
        "outfit-tools: streaming {} NPC set(s) for {} piece(s) first",
        wait.len(),
        npc_hashes.len()
    );
    let core_wait = Rc::clone(core);
    let all_ready = move |_: &Game<'_>| wait.iter().all(|w| sets_ready(*w)) && pieces_listed(&npc_hashes);
    g.when(SET_LOAD_MS, all_ready, move |g, loaded| {
        if core_wait.borrow().apply_gen != gen {
            return Ok(());
        }
        if !loaded {
            viper::log!("outfit-tools: not all NPC sets loaded in time; dressing anyway");
        }
        let _ = stream(g, &core_wait, gen, ped, items, done);
        Ok(())
    });
    Ok(())
}

// A peer fix can arrive while sets or a prepared request are streaming.
fn still_allowed(g: &Game<'_>, core: &Rc<RefCell<Core>>, handle: ScriptHandle, accepted: &[Item]) -> bool {
    g.ped_from_handle(handle).and_then(|p| p.model().ok())
        .is_some_and(|m| !core.borrow().holds.blocks(m.hash(), accepted))
}

/// Fast-path for an already pre-streamed [`PreparedOutfit`]: reuses the cached `Outfit` handle in
/// place (never releasing or re-streaming it across repeated Home <-> Outside <-> Workout swaps!).
/// When `OUTFIT_REQUEST_IS_LOADED` is already `true`, dresses the ped immediately on the exact same
/// tick in ~0.2–0.7 ms with zero streaming wait.
fn apply_prepared(
    g: &Game<'_>,
    core: &Rc<RefCell<Core>>,
    gen: u64,
    ped: Option<ScriptHandle>,
    req_id: [u64; 2],
    accepted: Vec<Item>,
    done: Done,
) -> Result<()> {
    let target = match ped {
        Some(h) => Ok(h),
        None => g.player().and_then(|me| me.entity().handle()),
    };
    let ped_handle = match target {
        Ok(h) => h,
        Err(e) => {
            finish(g, core, gen, done, Err(e));
            return Err(e);
        }
    };
    if outfit_request_is_loaded(req_id) {
        let applied = still_allowed(g, core, ped_handle, &accepted) && apply_outfit_request_id(req_id, ped_handle);
        if applied {
            if ped.is_none() {
                update_apply_guard_player_items(&accepted);
            } else {
                update_apply_guard_companion_items(&accepted);
            }
        }
        let res = if applied { Ok(accepted) } else { Err(Error::EntityGone) };
        finish(g, core, gen, done, res);
        return Ok(());
    }
    let core_done = Rc::clone(core);
    g.when(
        APPLY_TIMEOUT_MS,
        move |_| outfit_request_is_loaded(req_id),
        move |g, loaded| {
            if core_done.borrow().apply_gen != gen {
                return Ok(());
            }
            if !loaded {
                finish(g, &core_done, gen, done, Err(Error::Refused("the outfit didn't stream in in time")));
                return Ok(());
            }
            let applied = still_allowed(g, &core_done, ped_handle, &accepted) && apply_outfit_request_id(req_id, ped_handle);
            if applied {
                if ped.is_none() {
                    update_apply_guard_player_items(&accepted);
                } else {
                    update_apply_guard_companion_items(&accepted);
                }
            }
            let res = if applied { Ok(accepted) } else { Err(Error::EntityGone) };
            finish(g, &core_done, gen, done, res);
            Ok(())
        },
    );
    Ok(())
}

fn stream(g: &Game<'_>, core: &Rc<RefCell<Core>>, gen: u64, ped: Option<ScriptHandle>, items: Vec<Item>, done: Done) -> Result<()> {
    let target = match ped {
        Some(h) => Ok(h),
        None => g.player().and_then(|me| me.entity().handle()),
    };
    let ped_handle = match target {
        Ok(h) => h,
        Err(e) => {
            finish(g, core, gen, done, Err(e));
            return Err(e);
        }
    };
    {
        let mut c = core.borrow_mut();
        if c.is_allow_supported() {
            let unseen: Vec<Item> = items.iter().copied().filter(|&item| c.mark_allowed(item)).collect();
            drop(c);
            let _ = allow_items_batched(&unseen);
        }
    }
    let outfit = match Outfit::new(g) {
        Ok(o) => o,
        Err(e) => {
            finish(g, core, gen, done, Err(e));
            return Err(e);
        }
    };
    let mut accepted: Vec<Item> = Vec::with_capacity(items.len());
    for &item in &items {
        if outfit.add(g, item).is_ok() {
            accepted.push(item);
        } else {
            viper::log!("outfit-tools: refused piece {:08X} variant {:08X}", item.hash, item.variant);
        }
    }
    // SAFETY: inside VIper's hook, with an outfit handle we own.
    if accepted.is_empty() || !unsafe { engine::outfit_request(outfit.handle()) } {
        outfit.release(g);
        let err = Error::Refused("the game won't stream the outfit");
        finish(g, core, gen, done, Err(err));
        return Err(err);
    }
    // Cache the 12-byte streaming request ID once so polling `OUTFIT_REQUEST_IS_LOADED` each frame
    // never re-acquires `OUTFIT_LOCK` via `OUTFIT_REQUEST_ID`.
    let req_id = outfit_request_id(outfit);

    let core_done = Rc::clone(core);
    g.when(
        APPLY_TIMEOUT_MS,
        move |_| outfit_request_is_loaded(req_id),
        move |g, loaded| {
            if core_done.borrow().apply_gen != gen {
                outfit.release(g);
                return Ok(());
            }
            if !loaded {
                outfit.release(g);
                finish(g, &core_done, gen, done, Err(Error::Refused("the outfit didn't stream in in time")));
                return Ok(());
            }
            let applied = still_allowed(g, &core_done, ped_handle, &accepted) && apply_outfit_request_id(req_id, ped_handle);
            // Promote the freshly streamed `Outfit` into `Core::prepared` so swapping back to it
            // later reuses the live handle instantaneously with zero re-creation or re-streaming!
            if applied {
                if ped.is_none() {
                    update_apply_guard_player_items(&accepted);
                } else {
                    update_apply_guard_companion_items(&accepted);
                }
                let evicted = core_done.borrow_mut().insert_prepared(
                    PreparedOutfit {
                        items,
                        accepted: accepted.clone(),
                        outfit,
                        req_id,
                        used: 0,
                    },
                    MAX_PREPARED,
                );
                if let Some(old) = evicted {
                    g.after(FREE_MS, move |g| {
                        old.release(g);
                        Ok(())
                    });
                }
            } else {
                let core_free = Rc::clone(&core_done);
                g.after(FREE_MS, move |g| {
                    outfit.release(g);
                    if let Ok(mut c) = core_free.try_borrow_mut() {
                        c.release_unused_sets();
                    }
                    Ok(())
                });
            }
            let res = if applied { Ok(accepted) } else { Err(Error::EntityGone) };
            finish(g, &core_done, gen, done, res);
            Ok(())
        },
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn npc_index_parses() {
        let cache = NpcCache::parse(viper_npc_index::NPC_CACHE).expect("the NPC index should parse");
        assert!(!cache.sources.is_empty());
        assert!(!cache.pieces.is_empty());
    }

    #[test]
    fn store_text_parses_like_the_runtime() {
        let text =
            "# VIper store 1\nlayers.rules_bits\t255\nlayers.pinned_items\ta:1,b:2\nbad line\nk\\tx\tv\\\\w\nlayers.rules_bits\t127\n";
        let e = parse_store_text(text);
        assert_eq!(
            e,
            alloc::vec![
                (String::from("layers.rules_bits"), String::from("127")),
                (String::from("layers.pinned_items"), String::from("a:1,b:2")),
                (String::from("k\tx"), String::from("v\\w")),
            ]
        );
    }

    #[test]
    fn items_round_trip() {
        let items = alloc::vec![
            Item {
                hash: 0xDEAD_BEEF,
                variant: 42
            },
            Item { hash: 0x1234, variant: 7 }
        ];
        let mut want = items.clone();
        want.sort_unstable_by_key(|i| (i.hash, i.variant));
        assert_eq!(decode_items(&encode_items(&items)), want);
    }

    #[test]
    fn catalog_uses_the_npc_index_for_unknown_pieces() {
        // (Catalog::npc() would log, which needs the game; give it the index directly.)
        let npc = NpcCache::parse(viper_npc_index::NPC_CACHE);
        let mut c = Catalog {
            npc,
            ..Catalog::default()
        };
        let piece = c.npc().pieces[0];
        assert_eq!(c.kind(piece.hash), None);
        c.know([piece.hash], 0);
        assert_eq!(c.kind(piece.hash), Some(piece.kind));
        assert_eq!(c.entries_since(0), &[(piece.hash, piece.kind)]);
        assert!(c.entries_since(1).is_empty());
    }

    #[test]
    fn core_mark_allowed_deduplicates_items_across_swaps() {
        let mut core = Core::default();
        let shirt = Item {
            hash: 0x2001,
            variant: 1,
        };
        let shirt_alt = Item {
            hash: 0x2001,
            variant: 2,
        };
        assert!(core.mark_allowed(shirt), "first apply allows item");
        assert!(!core.mark_allowed(shirt), "subsequent threshold swap skips redundant allow_item");
        assert!(core.mark_allowed(shirt_alt), "different variant still gets allowed once");
        assert!(!core.mark_allowed(shirt_alt));

        // Pre-marking live worn items prevents redundant OUTFIT_LOCK work on first apply.
        let pants = Item {
            hash: 0x3001,
            variant: 7,
        };
        core.mark_worn_allowed(&[pants]);
        assert!(!core.mark_allowed(pants), "live worn item is already allowed");
    }

    #[test]
    fn catalog_delta_cursors_and_release_unused_sets_empty_fastpath() {
        let mut core = Core::default();
        // Empty held_sets must NOT parse the 916 KB NPC_CACHE on release_unused_sets().
        assert!(core.catalog.npc.is_none());
        core.release_unused_sets();
        assert!(
            core.catalog.npc.is_none(),
            "release_unused_sets must be a zero-cost no-op when held_sets is empty"
        );

        // Append-only delta cursors return strictly newly added items in O(delta).
        let mut cat = Catalog::with_kinds_and_sports(&[(0x1001, 0x1D4C_528A)], &[0x1001]);
        assert_eq!(cat.len(), 1);
        assert_eq!(cat.entries_since(0), &[(0x1001, 0x1D4C_528A)]);
        assert_eq!(cat.sports_since(0), &[0x1001]);
        assert!(cat.entries_since(1).is_empty());
        assert!(cat.sports_since(1).is_empty());

        cat.insert_kind(0x2002, 0xB717_4333);
        cat.insert_kind(0x1001, 0x1D4C_528A); // duplicate must not append again
        cat.insert_sports(0x2002);
        cat.insert_sports(0x1001); // duplicate must not append again
        assert_eq!(cat.len(), 2);
        assert_eq!(cat.entries_since(1), &[(0x2002, 0xB717_4333)]);
        assert_eq!(cat.sports_since(1), &[0x2002]);
    }

    #[test]
    fn safemem_caches_multiple_regions_without_thrashing() {
        let mut m = SafeMem::default();
        m.remember_region(0x1000_0000, 0x1001_0000);
        m.remember_region(0x2000_0000, 0x2001_0000);
        m.remember_region(0x3000_0000, 0x3001_0000);
        m.remember_region(0x4000_0000, 0x4001_0000);
        assert_eq!(m.find_region(0x1000_0100), Some((0x1000_0000, 0x1001_0000)));
        assert_eq!(m.find_region(0x2000_0200), Some((0x2000_0000, 0x2001_0000)));
        assert_eq!(m.find_region(0x3000_0300), Some((0x3000_0000, 0x3001_0000)));
        assert_eq!(m.find_region(0x4000_0400), Some((0x4000_0000, 0x4001_0000)));
        assert_eq!(m.find_region(0x5000_0000), None);
    }

    #[test]
    fn swisstable_name_probe_handles_direct_hit_tombstone_overflow_and_empty_stop() {
        // 4 groups (mask = 3). Insert "GymBenchPress" into its overflow group after a full
        // tombstoned home group (0xFE), and verify an absent hash stops on 0x80 (EMPTY).
        let name = "GymBenchPress";
        let h = name_hash(name);
        let h2 = (h & 0x7F) as u8;
        let home_g = ((h >> 7) as usize) & 3;
        let next_g = (home_g + 1) & 3;

        let mut ctrls = [[0x80u8; 16]; 4];
        let mut slots = [[(0u32, 0usize); 16]; 4];
        // Home group is full of tombstones (0xFE) + one colliding h2 with wrong hash -> must probe next_g.
        ctrls[home_g] = [0xFE; 16];
        ctrls[home_g][3] = h2;
        slots[home_g][3] = (h ^ 0x100, 1);
        // Overflow group holds the real entry at slot 7, plus 0x80 EMPTY elsewhere.
        ctrls[next_g][7] = h2;
        slots[next_g][7] = (h, 42);

        let mut probes = 0usize;
        let found = probe_name_with_reader(
            &mut probes,
            4,
            h,
            |probes, g| {
                *probes += 1;
                Some(ctrls[g])
            },
            |_, g, i| Some(slots[g][i]),
            |_, p| (p == 42).then(|| String::from(name)),
        );
        assert_eq!(found.as_deref(), Some(name));
        assert_eq!(probes, 2, "must probe home group + overflow group only, never full table");

        // Absent hash landing in an empty group stops after 1 probe!
        let missing_h = ((next_g as u32) << 7) | 0x15;
        let mut miss_probes = 0usize;
        let miss = probe_name_with_reader(
            &mut miss_probes,
            4,
            missing_h,
            |miss_probes, g| {
                *miss_probes += 1;
                Some(ctrls[g])
            },
            |_, g, i| Some(slots[g][i]),
            |_, _| None,
        );
        assert_eq!(miss, None);
        assert_eq!(miss_probes, 1, "must stop immediately on 0x80 EMPTY byte");
    }

    #[test]
    fn prepared_outfit_lru_matches_touches_takes_and_evicts() {
        // SAFETY: test-only synthetic Outfit handles (never passed to game natives).
        let dummy = |h: u32| -> Outfit { unsafe { core::mem::transmute(h) } };
        let mut core = Core::default();
        let make = |id: u32| vec![Item { hash: id, variant: 0 }];

        for id in 1..=(MAX_PREPARED as u32) {
            core.prep_seq += 1;
            let used = core.prep_seq;
            core.prepared.push(PreparedOutfit {
                items: make(id),
                accepted: make(id),
                outfit: dummy(id),
                req_id: [id as u64, 0],
                used,
            });
        }
        assert!(core.has_prepared(&make(1)));
        assert!(!core.has_prepared(&make(99)));

        // Touch item 1 so item 2 becomes the least-recently-used entry.
        assert!(core.touch_prepared(&make(1)));
        assert!(!core.touch_prepared(&make(99)));
        let evicted = core.evict_lru_prepared(MAX_PREPARED).expect("cache full -> must evict LRU");
        assert_eq!(evicted.handle(), 2, "item 2 was least recently used after touching item 1");
        assert!(!core.has_prepared(&make(2)));
        assert!(core.has_prepared(&make(1)));

        // Borrowing item 3 reuses it IN PLACE without removing it from Core::prepared!
        let (req3, acc3) = core.borrow_prepared(&make(3)).expect("item 3 should be prepared");
        assert_eq!(req3, [3, 0]);
        assert_eq!(acc3, make(3));
        assert!(core.has_prepared(&make(3)), "reusable prepared outfit must stay resident after borrow");

        // Taking item 3 removes and returns its prepared request.
        let taken = core.take_prepared(&make(3)).expect("item 3 should be prepared");
        assert_eq!(taken.req_id, [3, 0]);
        assert!(!core.has_prepared(&make(3)));
        assert!(core.evict_lru_prepared(MAX_PREPARED).is_none(), "below cap -> no eviction");
    }

    #[test]
    fn apply_guard_blocks_forced_default_threshold_and_allows_quick_gear_ui_and_specials() {
        let base_cur = [0x1001, 0x1002, 0x1003, 0x1004, 0x6001]; // bare + necklace Home preset
        let allow_all = GUARD_ALLOW_SHOWER | GUARD_ALLOW_TOWEL | GUARD_ALLOW_SWIM | GUARD_ALLOW_SLEEP;

        // 1. Apartment 202 doorway forced default outfit (+3 core clothing slots: shirt, pants, shoes)
        //    while inside Home cylinder (`GUARD_FLAG_HOME_THRESHOLD`, even with Full Lock OFF!):
        //    MUST BLOCK AT FRAME 0!
        let forced_default = [
            (0x1001, GuardItemKind::Other),
            (0x1002, GuardItemKind::Other),
            (0x1003, GuardItemKind::Other),
            (0x1004, GuardItemKind::Other),
            (0x6001, GuardItemKind::Other),
            (0x2001, GuardItemKind::CoreShirt),
            (0x3001, GuardItemKind::CorePants),
            (0x4001, GuardItemKind::Other),
            (0x5001, GuardItemKind::CoreShoes),
        ];
        assert_eq!(
            guard_should_block(GUARD_FLAG_HOME_THRESHOLD, false, allow_all, 0xAABBCCDD, 0, &base_cur, Some(&forced_default)),
            (true, false),
            "forced apartment default outfit must be blocked at frame 0"
        );

        // 2. Quick-wheel hat / glasses / mask equips on Jason & Lucia — INCLUDING multi-hash hair,
        //    beard, stubble, mustache, and body-hair swaps, partial/layered `mode != 0`, AND
        //    unreadable non-custom wheel `req_id`s (`incoming = None`): MUST ALWAYS PASS THROUGH!
        let jason_cur = [
            0x1001, // body
            0x1002, // hair
            0x1003, // beard
            0x1004, // stubble
            0x1005, // mustache
            0x1006, // body hair
            0x2001, // shorts
        ];
        // Jason equips a mask -> swaps hair-tuck + beard-hide + stubble-hide + adds mask (+4 added, -3 removed!)
        let jason_wheel_mask = [
            (0x1001, GuardItemKind::Other),
            (0x9002, GuardItemKind::Other), // tucked hair
            (0x9003, GuardItemKind::Other), // trimmed beard
            (0x9004, GuardItemKind::Other), // trimmed stubble
            (0x1006, GuardItemKind::Other),
            (0x2001, GuardItemKind::CorePants),
            (0x7001, GuardItemKind::QuickGear), // mask
        ];
        // Jason equips a hat -> swaps hair-tuck + hair-cap + adds hat (+3 added, -2 removed)
        let jason_wheel_hat = [
            (0x1001, GuardItemKind::Other),
            (0x9002, GuardItemKind::Other),
            (0x9009, GuardItemKind::Other),
            (0x1003, GuardItemKind::Other),
            (0x1004, GuardItemKind::Other),
            (0x1005, GuardItemKind::Other),
            (0x1006, GuardItemKind::Other),
            (0x2001, GuardItemKind::CorePants),
            (0x7002, GuardItemKind::QuickGear), // hat
        ];
        // Jason equips glasses -> adds shades + glassesposition (+2 added)
        let jason_wheel_glasses = [
            (0x1001, GuardItemKind::Other),
            (0x1002, GuardItemKind::Other),
            (0x1003, GuardItemKind::Other),
            (0x1004, GuardItemKind::Other),
            (0x1005, GuardItemKind::Other),
            (0x1006, GuardItemKind::Other),
            (0x2001, GuardItemKind::CorePants),
            (0x7003, GuardItemKind::QuickGear), // shades
            (0x7004, GuardItemKind::QuickGear), // glassesposition
        ];
        for inc in [&jason_wheel_mask[..], &jason_wheel_hat[..], &jason_wheel_glasses[..]] {
            assert_eq!(
                guard_should_block(
                    GUARD_FLAG_STRICT | GUARD_FLAG_HOME_THRESHOLD,
                    false,
                    allow_all,
                    0x12345678,
                    0,
                    &jason_cur,
                    Some(inc)
                ),
                (false, false),
                "Jason wheel hat/glasses/mask with beard/hair morph swaps must pass through untouched"
            );
        }
        // Unreadable/non-custom wheel request (`incoming = None`) MUST fail-open (never swallow wheel equips)!
        assert_eq!(
            guard_should_block(
                GUARD_FLAG_STRICT | GUARD_FLAG_HOME_THRESHOLD,
                false,
                allow_all,
                0xCAFEBABE,
                0,
                &jason_cur,
                None
            ),
            (false, false),
            "unreadable non-custom request must fail-open so wheel accessories are never blocked"
        );
        // Layered/partial apply (`mode != 0`) MUST pass through!
        assert_eq!(
            guard_should_block(
                GUARD_FLAG_STRICT | GUARD_FLAG_HOME_THRESHOLD,
                false,
                allow_all,
                0xAABBCCDD,
                1,
                &base_cur,
                Some(&forced_default)
            ),
            (false, false),
            "layered/partial apply mode != 0 must pass through"
        );

        // 3. Appearance Menu / Wardrobe / Cutscene (`suppress_ui = true`): ALWAYS PASS THROUGH!
        assert_eq!(
            guard_should_block(GUARD_FLAG_STRICT, true, allow_all, 0xAABBCCDD, 0, &base_cur, Some(&forced_default)),
            (false, false)
        );

        // 4. Allowed Shower (<= 2 items), Towel, Swimwear, Sleepwear: ALWAYS PASS THROUGH when allowed,
        //    and BLOCKED when the individual toggle is OFF!
        let shower_strip = [(0x1001, GuardItemKind::Other)];
        let towel_outfit = [
            (0x1001, GuardItemKind::Other),
            (0x1002, GuardItemKind::Other),
            (0x1003, GuardItemKind::Other),
            (GUARD_TOWEL_MR1_HASH, GuardItemKind::Other),
        ];
        assert_eq!(
            guard_should_block(GUARD_FLAG_STRICT, false, GUARD_ALLOW_SHOWER, 0x11, 0, &base_cur, Some(&shower_strip)),
            (false, false)
        );
        assert_eq!(
            guard_should_block(GUARD_FLAG_STRICT, false, GUARD_ALLOW_TOWEL, 0x11, 0, &base_cur, Some(&towel_outfit)),
            (false, false)
        );
        assert_eq!(
            guard_should_block(GUARD_FLAG_STRICT, false, 0, 0x11, 0, &base_cur, Some(&towel_outfit)),
            (true, false),
            "towel blocked when Allow Towel is OFF"
        );
        assert_eq!(
            guard_should_block(GUARD_FLAG_STRICT, false, GUARD_ALLOW_SWIM, GUARD_SWIMWEAR_OUTFIT_HASH, 0, &base_cur, None),
            (false, false)
        );
        assert_eq!(
            guard_should_block(GUARD_FLAG_STRICT, false, 0, GUARD_SWIMWEAR_OUTFIT_HASH, 0, &base_cur, None),
            (true, false),
            "swimwear blocked when Allow Swim is OFF"
        );
        assert_eq!(
            guard_should_block(GUARD_FLAG_STRICT, false, GUARD_ALLOW_SLEEP, GUARD_SLEEPWEAR_01_HASH, 0, &base_cur, None),
            (false, false)
        );
        assert_eq!(
            guard_should_block(GUARD_FLAG_STRICT, false, 0, GUARD_SLEEPWEAR_01_HASH, 0, &base_cur, None),
            (true, false)
        );

        // 5. Forced GTA VI Workout outfit while Auto-Workout is watching -> blocks default gym outfit
        //    AND signals `is_forced_workout = true` so pre-warmed Workout preset applies cleanly!
        assert_eq!(
            guard_should_block(GUARD_FLAG_WORKOUT_WATCH, false, allow_all, GUARD_WORKOUT_OUTFIT_HASH, 0, &base_cur, None),
            (true, true)
        );

        // 6. Verify `guard_classify_kind` maps core clothing vs quick-gear vs hair/beard accurately.
        assert_eq!(guard_classify_kind(0xB717_4333), GuardItemKind::CoreShirt);
        assert_eq!(guard_classify_kind(0x1D4C_528A), GuardItemKind::CorePants);
        assert_eq!(guard_classify_kind(0xD7C6_BADD), GuardItemKind::CoreShoes);
        assert_eq!(guard_classify_kind(0x9925_C067), GuardItemKind::QuickGear); // hats
        assert_eq!(guard_classify_kind(0xD49A_5421), GuardItemKind::QuickGear); // shades
        assert_eq!(guard_classify_kind(0x7505_EF42), GuardItemKind::QuickGear); // masks
        assert_eq!(guard_classify_kind(0x44D2_709F), GuardItemKind::Other); // beard
        assert_eq!(guard_classify_kind(0x864B_03AE), GuardItemKind::Other); // hair
    }

    #[test]
    fn catalog_know_live_never_parses_npc_cache_on_missing_piece() {
        let mut cat = Catalog::default();
        cat.know_live([0xDEAD_BEEF, 0xCAFE_BABE], 1000);
        assert!(cat.npc.is_none(), "know_live must never synchronously parse the 916 KB NPC_CACHE");
    }

    #[test]
    fn guard_entry_classifier_supports_fresh_chained_e9_and_chained_ff25() {
        let expected = [0x41u8, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81];
        let target = 0x1_4277_8520usize;
        assert_eq!(classify_guard_entry(&expected, &expected, target), GuardEntryKind::Fresh);

        // Chained E9 (e.g. Appearance Menu's `char_swap` installed first)
        let prior_thunk = target + 0x123456;
        let e9 = encode_guard_e9(target, prior_thunk).unwrap();
        let mut buf = [0x90u8; 19];
        buf[..5].copy_from_slice(&e9);
        assert_eq!(classify_guard_entry(&buf, &expected, target), GuardEntryKind::ChainedE9(prior_thunk));

        // Chained FF 25 [rip+0]
        let prior_abs = 0x7FF6_1234_5678usize;
        let ff25 = encode_guard_ff25(prior_abs);
        assert_eq!(classify_guard_entry(&ff25, &expected, target), GuardEntryKind::ChainedFf25(prior_abs));

        // Unknown bytes
        assert_eq!(classify_guard_entry(&[0xCC; 14], &expected, target), GuardEntryKind::Mismatch);
    }

    #[test]
    fn guard_fast_decision_skips_container_lock_for_outside_and_presets() {
        let allow_all = GUARD_ALLOW_SHOWER | GUARD_ALLOW_TOWEL | GUARD_ALLOW_SWIM | GUARD_ALLOW_SLEEP;
        // Outside with Auto-Workout only (`!strict_or_home`): non-Workout requests short-circuit O(1)!
        assert_eq!(
            guard_fast_decision(GUARD_FLAG_WORKOUT_WATCH, allow_all, 0x1234_5678, 0),
            Some((false, false))
        );
        // Workout preset short-circuits O(1) to (true, true) without touching OUTFIT_CONTAINER_FIND!
        assert_eq!(
            guard_fast_decision(GUARD_FLAG_WORKOUT_WATCH, allow_all, GUARD_WORKOUT_OUTFIT_HASH, 0),
            Some((true, true))
        );
        // Swimwear / Sleepwear short-circuit O(1)
        assert_eq!(
            guard_fast_decision(GUARD_FLAG_STRICT, GUARD_ALLOW_SWIM, GUARD_SWIMWEAR_OUTFIT_HASH, 0),
            Some((false, false))
        );
        assert_eq!(
            guard_fast_decision(GUARD_FLAG_STRICT, 0, GUARD_SWIMWEAR_OUTFIT_HASH, 0),
            Some((true, false))
        );
        // Layered/partial apply (`mode != 0`) short-circuits O(1)
        assert_eq!(
            guard_fast_decision(GUARD_FLAG_STRICT | GUARD_FLAG_HOME_THRESHOLD, allow_all, 0x9999, 1),
            Some((false, false))
        );
        // Forced sleepwear blocked at frame 0 when Auto-Switch Sleepwear is watching (even if Allow Sleep is ON).
        assert_eq!(
            guard_fast_decision(GUARD_FLAG_SLEEP_WATCH, allow_all, GUARD_SLEEPWEAR_01_HASH, 0),
            Some((true, false))
        );
        assert_eq!(
            guard_fast_decision(GUARD_FLAG_SLEEP_WATCH, allow_all, GUARD_ROBES_001_HASH, 0),
            Some((true, false))
        );
        assert_eq!(
            guard_fast_decision(GUARD_FLAG_SLEEP_WATCH, allow_all, 0x1234_5678, 0),
            None,
            "GUARD_FLAG_SLEEP_WATCH with mode=0 falls through to check morning underwear swaps"
        );
        let morning_undies = [(0x5555, GuardItemKind::CoreUnderwear), (0x6666, GuardItemKind::CoreShirt)];
        assert_eq!(
            guard_should_block(GUARD_FLAG_SLEEP_WATCH, false, allow_all, 0x1234_5678, 0, &[0x1111], Some(&morning_undies)),
            (true, false),
            "GUARD_FLAG_SLEEP_WATCH must block morning underwear+shirt swap at frame 0"
        );
        let normal_clothes = [
            (0x5555, GuardItemKind::CoreUnderwear),
            (0x6666, GuardItemKind::CoreShirt),
            (0x7777, GuardItemKind::CorePants),
        ];
        assert_eq!(
            guard_should_block(GUARD_FLAG_SLEEP_WATCH, false, allow_all, 0x1234_5678, 0, &[0x1111], Some(&normal_clothes)),
            (false, false),
            "GUARD_FLAG_SLEEP_WATCH alone must not block normal clothed outfits with pants"
        );
        // Towel -> default underwear swap (leaving house or sitting on bed from shower towel)
        // MUST be blocked at frame 0 under GUARD_FLAG_HOME_THRESHOLD or GUARD_FLAG_STRICT even
        // when GUARD_FLAG_SLEEP_WATCH is OFF and even for 1-2 item underwear swaps!
        let cur_in_towel = [0x1111, GUARD_TOWEL_MR1_HASH];
        let towel_to_undies_only = [(0x5555, GuardItemKind::CoreUnderwear)];
        assert_eq!(
            guard_should_block(
                GUARD_FLAG_HOME_THRESHOLD,
                false,
                allow_all,
                0x1234_5678,
                0,
                &cur_in_towel,
                Some(&towel_to_undies_only)
            ),
            (true, false),
            "dropping shower towel directly into default underwear must be blocked at frame 0 under HOME_THRESHOLD"
        );
        assert_eq!(
            guard_should_block(
                GUARD_FLAG_STRICT,
                false,
                allow_all,
                0x1234_5678,
                0,
                &cur_in_towel,
                Some(&morning_undies)
            ),
            (true, false),
            "dropping shower towel directly into underwear+shirt must be blocked at frame 0 under STRICT"
        );
        // Quick-gear / Wardrobe from towel STILL passes through!
        assert_eq!(
            guard_should_block(
                GUARD_FLAG_HOME_THRESHOLD,
                true,
                allow_all,
                0x1234_5678,
                0,
                &cur_in_towel,
                Some(&towel_to_undies_only)
            ),
            (false, false)
        );
        // Strict/Home full-outfit (`mode == 0`) defers to container inspection
        assert_eq!(
            guard_fast_decision(GUARD_FLAG_HOME_THRESHOLD, allow_all, 0x9999, 0),
            None
        );
    }

    #[test]
    fn ped_items_cache_hits_on_matching_fingerprint_and_misses_on_change() {
        let mut cache = PedItemsCache::default();
        let m = Model::from_hash(0x1111);
        let fp1 = fold_cloth_fingerprint(2, [(0x1001, 1), (0x2002, 2)]);
        let fp1_reordered = fold_cloth_fingerprint(2, [(0x2002, 2), (0x1001, 1)]);
        assert_eq!(fp1, fp1_reordered, "fingerprint must be order-independent");
        let fp2 = fold_cloth_fingerprint(3, [(0x1001, 1), (0x2002, 2), (0x3003, 0)]);
        assert_ne!(fp1, fp2);

        let items = alloc::vec![Item { hash: 0x1001, variant: 1 }, Item { hash: 0x2002, variant: 2 }];
        cache.update(0x10000, m, fp1, items.clone());
        assert_eq!(cache.get_if_unchanged(0x10000, m, fp1), Some(items.as_slice()));
        assert_eq!(cache.get_if_unchanged(0x10000, m, fp2), None);
        assert_eq!(cache.get_if_unchanged(0x20000, m, fp1), None);
        cache.invalidate();
        assert_eq!(cache.get_if_unchanged(0x10000, m, fp1), None);
    }
}
