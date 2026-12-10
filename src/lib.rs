//! Outfit Lock v0.4.5: prevents forced clothing changes (e.g. leaving the house, starting
//! workouts, or activity outfit swaps) — either for your **full outfit** OR for **individual
//! clothing slots** (Hats, Hair, Shirts/Tops, Pants/Bottoms, Underwear, Shoes, Accessories) so
//! unlocked slots like hats, glasses, body armor, or contextual story changes still work freely.
//!
//! Includes a persisted **Clothing Only (Keep Hair/Skin/Tattoos)** toggle so Full Outfit Lock
//! and the per-character (Jason / Lucia) Contextual Presets (Home / Workout / Outside) never overwrite your haircut, facial hair,
//! skin, body shape, makeup, or tattoos.
//!
//! Press **F7** (rebindable in VIper's Key Bindings tab or `mods/viper_outfit_lock.toml`) to
//! open the Outfit Lock menu.

#![cfg_attr(not(test), no_std)]
#![cfg_attr(test, allow(dead_code))]

extern crate alloc;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::RefCell;

use viper::appearance::{Item, Outfit, APPLY_TIMEOUT_MS};
use viper::menu::{Event, Menu, MenuHandler, Page, Row};
use viper::{Error, Game, Key, Mod, Model, Result, ScriptHandle, TaskId, Vec3};
use viper_rt::command::{self as raw, Args};
use viper_rt::engine::{self, rd};
use viper_rt::layout::game as cmd;
use viper_rt::link::game_addr;
use viper_rt::sys;

#[cfg(not(test))]
viper::register!(register);

const MOD_VERSION: &str = "0.4.5";

const MAIN: u32 = 0;
const PRESETS: u32 = 1;

const ROW_FULL_LOCK: usize = 0;
const ROW_CLOTHING_ONLY: usize = 1;
const ROW_SLOT_BASE: usize = 2; // rows 2..=8 are individual slots
const ROW_PRESETS_SUBMENU: usize = 9;
const ROW_ALLOW_SPECIAL: usize = 10;
const ROW_ALLOW_CUTSCENE: usize = 11;
const ROW_CLEAR_HEAT: usize = 12;
const ROW_RESNAPSHOT: usize = 13;
const ROW_RESTORE_NOW: usize = 14;
const ROW_NOTIFY: usize = 15;
const ROW_CLEAR: usize = 16;

// Presets submenu rows
const PROW_SAVE_HOME: usize = 0;
const PROW_EQUIP_HOME: usize = 1;
const PROW_SAVE_WORKOUT: usize = 2;
const PROW_EQUIP_WORKOUT: usize = 3;
const PROW_SAVE_OUTSIDE: usize = 4;
const PROW_EQUIP_OUTSIDE: usize = 5;
const PROW_SET_HOME_POS: usize = 6;
const PROW_AUTO_HOME_OUTSIDE: usize = 7;
const PROW_CLAIM_LEGACY: usize = 8;

const HOME_ENTER_DIST_SQ: f32 = 18.0 * 18.0;
const HOME_EXIT_DIST_SQ: f32 = 24.0 * 24.0;

const CHECK_INTERVAL_MS: u64 = 400;
const COOLDOWN_TICKS: u8 = 4; // ~1.6s grace window after each restore
const HEAT_CLEAR_COOLDOWN_MS: u64 = 3_000;
const HEAT_CLEARED_TOAST: &str = "Outfit changed — police heat cleared!";
const KEY_CLEAR_HEAT_ON_SWAP: &str = "outfit_lock.clear_heat_on_swap";
const SET_LOAD_MS: u64 = 12_000;
const FREE_MS: u64 = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeatClearDecision {
    /// Toggle is off, outfit did not change, or player has no wanted level.
    NoOp,
    /// Clear wanted level and show the toast (outside cooldown window).
    ClearAndNotify,
    /// Clear wanted level silently (inside toast cooldown window to avoid toast spam).
    ClearSilent,
}

trait StateStore {
    fn get_str(&self, key: &str) -> Option<alloc::string::String>;
    fn get_bool(&self, key: &str) -> Option<bool>;
    fn get_i64(&self, key: &str) -> Option<i64>;
    fn set_str(&mut self, key: &str, value: &str);
    fn set_bool(&mut self, key: &str, value: bool);
    fn set_i64(&mut self, key: &str, value: i64);
    fn remove_key(&mut self, key: &str);
    /// Keys starting with `prefix` (prefix removed) and their values.
    fn entries_with_prefix(&self, prefix: &str) -> Vec<(alloc::string::String, alloc::string::String)>;
}

impl StateStore for viper::Store<'_> {
    fn get_str(&self, key: &str) -> Option<alloc::string::String> {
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
    fn entries_with_prefix(&self, prefix: &str) -> Vec<(alloc::string::String, alloc::string::String)> {
        self.with_prefix(prefix)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum Slot {
    Hats = 0,
    Hair = 1,
    Shirt = 2,
    Pants = 3,
    Underwear = 4,
    Shoes = 5,
    Accessories = 6,
}

impl Slot {
    const ALL: [Slot; 7] = [
        Slot::Hats,
        Slot::Hair,
        Slot::Shirt,
        Slot::Pants,
        Slot::Underwear,
        Slot::Shoes,
        Slot::Accessories,
    ];

    const fn label(self) -> &'static str {
        match self {
            Slot::Hats => "Lock: Hats / Headwear",
            Slot::Hair => "Lock: Hair",
            Slot::Shirt => "Lock: Shirts / Tops & Jackets",
            Slot::Pants => "Lock: Pants / Bottoms",
            Slot::Underwear => "Lock: Underwear & Socks",
            Slot::Shoes => "Lock: Shoes / Footwear",
            Slot::Accessories => "Lock: Accessories (Glasses, Masks, Gloves, Jewelry)",
        }
    }

    const fn short(self) -> &'static str {
        match self {
            Slot::Hats => "Hats",
            Slot::Hair => "Hair",
            Slot::Shirt => "Shirts",
            Slot::Pants => "Pants",
            Slot::Underwear => "Underwear",
            Slot::Shoes => "Shoes",
            Slot::Accessories => "Accessories",
        }
    }

    /// True for actual wearable clothing/footwear/headwear/accessories; false for hair/identity.
    const fn is_clothing(self) -> bool {
        !matches!(self, Slot::Hair)
    }
}

/// All body, pubic, and genital hair kinds in GTA VI's wardrobe catalog.
/// Always classified as Non-Clothing (Body/Appearance) — never treated as wearable clothing
/// in `Clothing Only` mode, never overwritten by `Lock: Hair`, and always preserved from the
/// live ped during restores whenever missing from a clothing snapshot or preset.
const fn is_body_hair_kind(kind: u32) -> bool {
    matches!(
        kind,
        0x8C8F_5410 // genitalhair
        | 0xCEAA_17C8 // genitalhaircolor
        | 0xA228_CC57 // bodyhair
        | 0x1A6F_9D53 // bodyhaircolor
        | 0x7751_84B7 // chesthair
        | 0xC551_E613 // chesthaircolor
        | 0x13CF_4B00 // armpithair
        | 0x6F31_50CE // armpithaircolor
        | 0x904B_B7CE // leghair
        | 0x926F_8865 // leghaircolor
    )
}

/// Every piercing kind in GTA VI's wardrobe catalog, earrings included (`piercinginvearlobes`,
/// the generic `piercings`, upper-ear, lip, nose, brow and body piercings). The Appearance Menu
/// treats all of them as part of the body (never taken off by a change of clothes), so Outfit Lock
/// does too: they are not Accessories, and every restore keeps the ones the ped wears live.
const fn is_piercing_kind(kind: u32) -> bool {
    matches!(
        kind,
        0x1B2A_E76C // piercings
        | 0x8009_30D2 // bodypiercings
        | 0xCC22_98F7 // piercinginvearlobes (earrings)
        | 0x3F69_BB8E // piercinginvupearlt
        | 0x93D0_787E // piercinginvupearrt
        | 0x0F32_7CC6 // piercinginvlip
        | 0xDF1E_409B // piercinginvnose
        | 0x5C24_26FA // piercinginvbrowrt
        | 0xC003_799B // piercinginvbrowlt
    )
}

/// Kinds whose live state on the ped always wins over a snapshot or preset (body/genital hair
/// and piercings/earrings): whatever the player picked last (e.g. in the Appearance Menu) stays.
const fn is_live_kept_kind(kind: u32) -> bool {
    is_body_hair_kind(kind) || is_piercing_kind(kind)
}

/// Kinds that identify which character a saved outfit was made on (head, upper and lower body).
const fn is_identity_kind(kind: u32) -> bool {
    matches!(kind, 0x378A_D10C | 0x3817_131D | 0x4492_5BFD)
}

/// Maps a GTA VI wardrobe piece `kind` hash to one of the 7 user-selectable slots.
/// Body/skin/head/face/tattoos/makeup/body-shape, all body/pubic/genital hair kinds, and body
/// armor (`armortorso`/`armorarm`/`armorleg`/`armorloadout`) are intentionally left unclassified
/// (`None`) so they are never treated as clothing in `Clothing Only` mode and never stripped or
/// blocked by individual slot locks.
fn slot_for_kind(kind: u32) -> Option<Slot> {
    if is_live_kept_kind(kind) {
        return None;
    }
    match kind {
        // Hats / Headwear
        0x9925_C067 // hats
        | 0x119F_1244 // helmets
        | 0xB8F8_D0AE // bandanas
        | 0x50FA_3613 // wigs
        | 0xBCC9_A791 // headphones
        | 0xF987_293B // hatpresets
        => Some(Slot::Hats),

        // Hair (head, facial hair, brows & lashes — excluded when Clothing Only is ON)
        0x864B_03AE // hair
        | 0x83BC_550A // haircolor
        | 0x8F0F_EB71 // haircapscolor
        | 0x5438_003C // hairaccs
        | 0xBF71_443E // hairpresets
        | 0x37FF_DDAF // legacyhair
        | 0x44D2_709F // beard
        | 0x435C_1AA9 // beardcolor
        | 0x129C_4311 // stubble
        | 0x01FE_84EE // stubblecolor
        | 0x1A19_EE85 // mustache
        | 0x9B1A_6338 // mustachecolor
        | 0x5A0F_0F72 // chin
        | 0xBD42_380E // chincolor
        | 0xF693_CF81 // chops
        | 0x670E_0AE9 // chopscolor
        | 0x7C50_AD43 // brows
        | 0xBC5D_1108 // browscolor
        | 0x0242_A48F // makeupbrows
        | 0xDFB2_BD42 // makeupbrowscolor
        | 0x83A6_64E7 // lashes
        | 0xBB5A_1E47 // lashescolor
        | 0x637B_C818 // makeuplashes
        | 0xB451_C220 // makeuplashescolor
        => Some(Slot::Hair),

        // Shirts / Tops & Jackets / Outerwear / Full-body outfits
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
        | 0x005C_3AC7 // hoodiepresets
        | 0x7689_01BC // hempresets
        | 0xEC4B_0EE5 // garmentlayerpresets
        | 0xEE2D_EA2B // collarsizepresets
        => Some(Slot::Shirt),

        // Pants / Bottoms
        0x1D4C_528A // pants
        | 0x9173_11A8 // shorts
        | 0xA0E3_AB7F // skirts
        | 0x4E34_7DC1 // basebottoms
        => Some(Slot::Pants),

        // Underwear & Socks
        0x768B_C00A // undies
        | 0xA997_270C // bras
        | 0xB26E_035D // lingerie
        | 0x7B42_0F92 // socks
        => Some(Slot::Underwear),

        // Shoes / Footwear
        0xD7C6_BADD // shoes
        | 0x777E_C6EF // boots
        | 0xA445_64F4 // heelpresets
        => Some(Slot::Shoes),

        // Accessories (eyewear, masks, gloves, jewelry, bags, belts, gear, extras)
        0xD49A_5421 // shades
        | 0xAA76_2282 // specs
        | 0x7A4C_DFC3 // goggles
        | 0x7505_EF42 // masks
        | 0xBF71_8B3A // wraps
        | 0xEABE_0032 // gloves
        | 0x7FE8_4E9E // watches
        | 0xE42F_A6F7 // bracelets
        | 0x192E_2C0B // braceletleft
        | 0x284F_1925 // necklaces
        | 0x7939_AA29 // rings
        | 0x30A1_9102 // bodychains
        | 0xC612_EE21 // anklets
        | 0x2BBA_24D3 // beltbuckles
        | 0xCB93_90D3 // beltattachments
        | 0xA0D2_7180 // backpacks
        | 0x9EE0_C21A // loot_bag
        | 0x5138_5A91 // loot_parachute
        | 0x36F7_8B53 // bagstraps
        | 0xE193_801E // holstersleg
        | 0x9BD3_32FB // holstersshoulder
        | 0xBC87_A0F7 // slings
        | 0xE6D5_B700 // gunstraps
        | 0xA478_703E // lights
        | 0x2558_4DB6 // camera
        | 0x93D8_D754 // towel
        | 0x5FC2_9285 // neckwear
        | 0x877A_2CF7 // suspenders
        | 0x3F7F_3587 // badges
        | 0x5374_A87E // patches
        | 0xF833_735A // pins
        | 0xF964_BFB7 // tags
        | 0xB448_9362 // tapes
        | 0xA618_C5C9 // medical
        | 0xD8A1_F180 // glassesposition
        => Some(Slot::Accessories),

        _ => None,
    }
}

/// True iff `hash` is indexed as an actual wearable clothing/headwear/footwear/accessory item
/// (i.e. NOT Hair/Beard/Brows and NOT unclassified Skin/Face/Body/Tattoos/Makeup/Armor).
fn is_clothing_item(piece_slots: &BTreeMap<u32, Slot>, hash: u32) -> bool {
    piece_slots.get(&hash).is_some_and(|s| s.is_clothing())
}

/// Computes the clothing-only diff between `cur_items` and `locked_items`.
/// Returns `None` if all clothing items match (ignoring changes to Hair, Skin, Body, Makeup,
/// Tattoos, or Armor).
fn diff_clothing_only(
    cur_items: &[Item],
    locked_items: &[Item],
    piece_slots: &BTreeMap<u32, Slot>,
) -> Option<(Vec<Item>, Vec<Item>)> {
    let mut cur_clothing: Vec<Item> = cur_items
        .iter()
        .copied()
        .filter(|i| is_clothing_item(piece_slots, i.hash))
        .collect();
    let mut want_clothing: Vec<Item> = locked_items
        .iter()
        .copied()
        .filter(|i| is_clothing_item(piece_slots, i.hash))
        .collect();
    cur_clothing.sort_unstable_by_key(|i| (i.hash, i.variant));
    want_clothing.sort_unstable_by_key(|i| (i.hash, i.variant));
    if cur_clothing == want_clothing {
        None
    } else {
        Some((cur_clothing, want_clothing))
    }
}

/// Merges `target_items` onto `cur_items` in Clothing Only mode: keeps every non-clothing item
/// from `cur_items` (Hair, Skin, Face, Body, Makeup, Tattoos, Armor) and replaces only clothing
/// items with those from `target_items`.
/// Returns `(merged_sorted_items, to_remove_from_cur, to_add_to_cur)`.
fn merge_clothing_only(
    cur_items: &[Item],
    target_items: &[Item],
    piece_slots: &BTreeMap<u32, Slot>,
) -> (Vec<Item>, Vec<Item>, Vec<Item>) {
    let mut to_remove = Vec::new();
    let mut merged = Vec::new();
    for &item in cur_items {
        if is_clothing_item(piece_slots, item.hash) {
            to_remove.push(item);
        } else {
            merged.push(item);
        }
    }
    let mut to_add = Vec::new();
    for &item in target_items {
        if is_clothing_item(piece_slots, item.hash) {
            to_add.push(item);
            merged.push(item);
        }
    }
    merged.sort_unstable_by_key(|i| (i.hash, i.variant));
    merged.dedup();
    (merged, to_remove, to_add)
}

/// What the player last wore for each live-kept kind (body/genital hair, piercings), seen while
/// Outfit Lock watched the ped. An empty list means the player took that kind off on purpose.
type KeptMemory = BTreeMap<u32, Vec<Item>>;

/// The items of `items` whose kind is live-kept, sorted.
fn kept_part(items: &[Item], kept_kinds: &BTreeMap<u32, u32>) -> Vec<Item> {
    let mut out: Vec<Item> = items.iter().copied().filter(|i| kept_kinds.contains_key(&i.hash)).collect();
    out.sort_unstable_by_key(|i| (i.hash, i.variant));
    out
}

/// Builds the outfit to put on from `target` (a snapshot, preset or merge), but with every
/// live-kept kind (body/genital hair, piercings/earrings) taken from the ped as it is now:
/// - the ped wears that kind: keep exactly what it wears (an Appearance Menu choice wins over the
///   snapshot's old style);
/// - the ped lost it in a forced change: put back what it wore before (`memory`);
/// - otherwise: what `target` has.
fn keep_live_kinds(
    cur_items: &[Item],
    target_items: &[Item],
    kept_kinds: &BTreeMap<u32, u32>,
    memory: &KeptMemory,
) -> Vec<Item> {
    let mut live: BTreeMap<u32, Vec<Item>> = BTreeMap::new();
    for &item in cur_items {
        if let Some(&kind) = kept_kinds.get(&item.hash) {
            live.entry(kind).or_default().push(item);
        }
    }
    let mut wanted: BTreeMap<u32, Vec<Item>> = BTreeMap::new();
    let mut merged: Vec<Item> = Vec::with_capacity(target_items.len() + live.len());
    for &item in target_items {
        match kept_kinds.get(&item.hash) {
            Some(&kind) => wanted.entry(kind).or_default().push(item),
            None => merged.push(item),
        }
    }
    let kinds: BTreeSet<u32> = live.keys().chain(wanted.keys()).chain(memory.keys()).copied().collect();
    for kind in kinds {
        let chosen = live.get(&kind).or_else(|| memory.get(&kind)).or_else(|| wanted.get(&kind));
        if let Some(items) = chosen {
            merged.extend(items.iter().copied());
        }
    }
    merged.sort_unstable_by_key(|i| (i.hash, i.variant));
    merged.dedup();
    merged
}

/// Tracks live-kept kinds across watcher ticks so a forced outfit change that strips them (with
/// the clothes changing in the same tick) can be undone, while the player taking one off on
/// purpose (clothes unchanged) is respected.
#[derive(Default)]
struct KeptTracker {
    model: Option<Model>,
    memory: KeptMemory,
    last_clothes: Option<Vec<Item>>,
    last_kinds: BTreeSet<u32>,
}

impl KeptTracker {
    fn observe(&mut self, model: Model, cur_items: &[Item], kept_kinds: &BTreeMap<u32, u32>) {
        if self.model != Some(model) {
            *self = KeptTracker { model: Some(model), ..KeptTracker::default() };
        }
        let mut live: BTreeMap<u32, Vec<Item>> = BTreeMap::new();
        let mut clothes: Vec<Item> = Vec::new();
        for &item in cur_items {
            match kept_kinds.get(&item.hash) {
                Some(&kind) => live.entry(kind).or_default().push(item),
                None => clothes.push(item),
            }
        }
        clothes.sort_unstable_by_key(|i| (i.hash, i.variant));
        let forced = self.last_clothes.as_ref().is_some_and(|last| *last != clothes);
        for &kind in &self.last_kinds {
            if !live.contains_key(&kind) && !forced {
                // Gone while the clothes stayed: the player took it off.
                self.memory.insert(kind, Vec::new());
            }
        }
        self.last_kinds = live.keys().copied().collect();
        for (kind, items) in live {
            self.memory.insert(kind, items);
        }
        self.last_clothes = Some(clothes);
    }

    fn memory_for(&self, model: Model) -> KeptMemory {
        if self.model == Some(model) {
            self.memory.clone()
        } else {
            KeptMemory::new()
        }
    }
}

/// Computes the merged target outfit for per-slot lock mode: keeps all items outside locked slots
/// from `cur_items` and restores all items inside locked slots from `locked_items`.
/// Returns `None` if all locked slots already match.
fn merge_locked_slots(
    cur_items: &[Item],
    locked_items: &[Item],
    piece_slots: &BTreeMap<u32, Slot>,
    slot_locks: &[bool; 7],
    clothing_only: bool,
) -> Option<(Vec<Item>, &'static str)> {
    let locked_slot_of = |hash: u32| -> Option<Slot> {
        let s = *piece_slots.get(&hash)?;
        if clothing_only && !s.is_clothing() {
            return None;
        }
        slot_locks[s as usize].then_some(s)
    };
    let mut cur_locked: Vec<Item> =
        cur_items.iter().copied().filter(|i| locked_slot_of(i.hash).is_some()).collect();
    let mut want_locked: Vec<Item> =
        locked_items.iter().copied().filter(|i| locked_slot_of(i.hash).is_some()).collect();
    cur_locked.sort_unstable_by_key(|i| (i.hash, i.variant));
    want_locked.sort_unstable_by_key(|i| (i.hash, i.variant));
    if cur_locked == want_locked {
        return None;
    }
    let first_slot = cur_locked
        .iter()
        .chain(want_locked.iter())
        .find_map(|i| locked_slot_of(i.hash))
        .map(Slot::short)
        .unwrap_or("locked slots");
    let mut merged: Vec<Item> =
        cur_items.iter().copied().filter(|i| locked_slot_of(i.hash).is_none()).collect();
    for item in want_locked {
        if !merged.iter().any(|existing| existing.hash == item.hash) {
            merged.push(item);
        }
    }
    merged.sort_unstable_by_key(|i| (i.hash, i.variant));
    merged.dedup();
    Some((merged, first_slot))
}

// Built-in NPC clothing set index shared with Appearance Menu so NPC-only pieces (e.g. grass
// skirts and other NPC garments) are classified immediately and streamed back on demand even
// after the game unloads their NPC set or reloads a save.
static NPC_CACHE_BYTES: &[u8] = viper_npc_index::NPC_CACHE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NpcSource {
    model: Model,
    set: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NpcPiece {
    hash: u32,
    source: u16,
    kind: u32,
    body: bool,
}

#[derive(Default)]
struct NpcCache {
    sources: Vec<NpcSource>,
    pieces: Vec<NpcPiece>,
}

impl NpcCache {
    fn parse(raw: &[u8]) -> Option<Self> {
        struct Bytes<'a>(&'a [u8]);
        impl<'a> Bytes<'a> {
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
                pieces.push(NpcPiece { hash, source: from, kind, body });
            }
        }
        pieces.sort_unstable_by_key(|p| p.hash);
        pieces.dedup_by_key(|p| p.hash);
        Some(Self { sources, pieces })
    }

    fn find(&self, hash: u32) -> Option<NpcPiece> {
        self.pieces.binary_search_by_key(&hash, |p| p.hash).ok().map(|i| self.pieces[i])
    }

    fn source_of(&self, hash: u32) -> Option<(usize, NpcSource)> {
        let p = self.find(hash)?;
        let idx = p.source as usize;
        self.sources.get(idx).copied().map(|s| (idx, s))
    }
}

// Read-only piece -> slot table read safely from the game's wardrobe catalog (same verified
// instruction site as Appearance Menu).
const PIECES_GLOBAL: u32 = 0x0AB5_66C0;
const PIECES_SITE: u32 = 0x041A_8CA2;
const PIECES_SITE_BYTES: [u8; 7] = [0x48, 0x8b, 0x0d, 0x67, 0x60, 0x85, 0x05];
const PIECE_SIZE: usize = 0x58;
const PIECE_PARENT: usize = 0x04;
const PIECE_KIND: usize = 0x18;

// NPC clothing set streaming (same verified sites as Appearance Menu `sets.rs`).
const SET_LIST_OF: (u32, [u8; 16]) =
    (0x00FB_4C70, [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0x3d, 0xc2, 0x49, 0x8f, 0x06, 0x48, 0x85]);
const SET_KEY_OF: (u32, [u8; 16]) =
    (0x0075_E940, [0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0xb8, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0xff, 0x44]);
const SET_REQUEST: (u32, [u8; 16]) =
    (0x007A_0F90, [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38]);

// Story/mission-gated style unlock (same verified sites as Appearance Menu `fast.rs`).
const HAS_STYLE: (u32, [u8; 16]) =
    (0x03E4_7940, [0x56, 0x53, 0x48, 0x83, 0xec, 0x28, 0x44, 0x89, 0xc6, 0x89, 0xcb, 0xe8, 0x60, 0xe6, 0x21, 0xfc]);
const NEEDS: (u32, [u8; 16]) =
    (0x03E4_9960, [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x89, 0xd6, 0x89, 0xca, 0x44, 0x89, 0xc3, 0x44, 0x89]);
const NEEDED_ID: usize = 8;
const ALLOW: (u32, [u8; 16]) =
    (0x0277_6A40, [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0x05, 0x8e, 0x2a]);
const ENTER: (u32, [u8; 16]) =
    (0x0000_4B40, [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x8b, 0x69, 0x1c, 0x48]);
const LEAVE: (u32, [u8; 16]) =
    (0x04D9_DAB0, [0x48, 0x8b, 0x01, 0xff, 0x49, 0x10, 0x75, 0x2a, 0x49, 0xb8, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff]);

#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
struct SetKey([u32; 4]);

#[derive(Default)]
struct SafeMem {
    lo: usize,
    hi: usize,
}

impl SafeMem {
    fn ok(&mut self, at: usize, len: usize) -> bool {
        if !(0x1_0000..0x7FFF_FFFE_0000).contains(&at) {
            return false;
        }
        let end = at + len;
        let mut p = at;
        while p < end {
            if !(self.lo..self.hi).contains(&p) {
                match sys::query(p) {
                    Some(r) if r.readable() => (self.lo, self.hi) = (r.base, r.base + r.size),
                    _ => return false,
                }
            }
            if self.hi <= p {
                return false;
            }
            p = self.hi;
        }
        true
    }

    fn get<T: Copy>(&mut self, at: usize) -> Option<T> {
        // SAFETY: range verified committed and readable via VirtualQuery.
        self.ok(at, core::mem::size_of::<T>()).then(|| unsafe { rd(at) })
    }
}

fn code_is(rva: u32, want: &[u8; 16]) -> bool {
    SafeMem::default().get::<[u8; 16]>(game_addr(rva)) == Some(*want)
}

fn sets_supported() -> bool {
    [SET_LIST_OF, SET_KEY_OF, SET_REQUEST].iter().all(|(rva, want)| code_is(*rva, want))
}

fn sets_start(s: NpcSource) -> Option<u16> {
    if !sets_supported() {
        return None;
    }
    let id = engine::lookup_model(s.model.hash())?.id;
    let mut key = SetKey::default();
    // SAFETY: first bytes verified; fills 12-byte key in stack buffer.
    let key_fn: extern "C" fn(*mut SetKey, u32, u32) -> usize =
        unsafe { core::mem::transmute(game_addr(SET_KEY_OF.0)) };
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

fn allow_supported() -> bool {
    [HAS_STYLE, NEEDS, ALLOW, ENTER, LEAVE].iter().all(|(rva, want)| code_is(*rva, want))
}

fn allow_item(i: Item) {
    // SAFETY: first bytes of all five functions were verified; runs in VIper hook under OUTFIT_LOCK.
    unsafe {
        let has_style: extern "C" fn(u32, u32, u32) -> bool = core::mem::transmute(game_addr(HAS_STYLE.0));
        if !has_style(0, i.hash, i.variant) {
            return;
        }
        let needs: extern "C" fn(u32, u32, u32) -> usize = core::mem::transmute(game_addr(NEEDS.0));
        let allow: extern "C" fn(u64) = core::mem::transmute(game_addr(ALLOW.0));
        let enter: extern "C" fn(usize) = core::mem::transmute(game_addr(ENTER.0));
        let leave: extern "C" fn(usize) = core::mem::transmute(game_addr(LEAVE.0));
        let lock = game_addr(cmd::OUTFIT_LOCK);
        enter(lock);
        let tag = needs(i.hash, i.variant, 0);
        let id = if tag == 0 { 0 } else { (tag as *const u8).add(NEEDED_ID).cast::<u64>().read_unaligned() };
        if id != 0 {
            allow(id);
        }
        leave(lock);
    }
}

fn outfit_request_id(o: Outfit) -> [u64; 2] {
    let mut a = Args::new();
    a.u32(o.handle());
    // SAFETY: (u32 outfit) -> 12-byte request id in two slots.
    let r = unsafe { raw::call(&cmd::OUTFIT_REQUEST_ID, &a, 2) };
    [r.0[0], r.0[1] & 0xFFFF_FFFF]
}

fn outfit_is_loaded(o: Outfit) -> bool {
    let id = outfit_request_id(o);
    let mut a = Args::new();
    a.u64(id[0]).u64(id[1]);
    // SAFETY: (12-byte request id in two slots) -> bool.
    unsafe { raw::call(&cmd::OUTFIT_REQUEST_IS_LOADED, &a, 1) }.bool()
}

fn apply_outfit_request(o: Outfit, ped: ScriptHandle) -> bool {
    let id = outfit_request_id(o);
    let mut a = Args::new();
    a.handle(ped).u64(id[0]).u64(id[1]).bool(false);
    // SAFETY: (Handle ped, 12-byte request id in two slots, bool) -> bool.
    unsafe { raw::call(&cmd::PED_APPLY_OUTFIT_REQUEST, &a, 1) }.bool()
}

fn read_pieces_table(m: &mut SafeMem) -> Option<BTreeMap<u32, usize>> {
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
    if !n.is_power_of_two() || n > 0x1_0000 {
        return None;
    }

    let mut recs: BTreeMap<u32, usize> = BTreeMap::new();
    for g in 0..n {
        let base = groups + g * 0xD0;
        let Some(ctrl) = m.get::<[u8; 16]>(base) else { break };
        for (i, c) in ctrl.iter().enumerate() {
            if *c >= 0x80 {
                continue;
            }
            let Some([hash, index]) = m.get::<[u32; 2]>(base + 0x10 + 12 * i) else { continue };
            let rec = records + index as usize * PIECE_SIZE;
            if (index as usize) < n * 16 && m.get::<u32>(rec) == Some(hash) {
                recs.insert(hash, rec);
            }
        }
    }
    Some(recs)
}

fn pieces_listed(hashes: &[u32]) -> bool {
    if hashes.is_empty() {
        return true;
    }
    let mut m = SafeMem::default();
    read_pieces_table(&mut m).is_some_and(|t| hashes.iter().all(|h| t.contains_key(h)))
}

/// What Outfit Lock knows about the pieces of the game's wardrobe catalog.
#[derive(Default)]
struct PieceIndex {
    slots: BTreeMap<u32, Slot>,
    non_clothing: BTreeSet<u32>,
    /// Piece -> kind, for live-kept kinds (body/genital hair, piercings/earrings).
    kept_kinds: BTreeMap<u32, u32>,
    special: Vec<u32>,
    /// Head / upper body / lower body pieces: tell Jason's outfits from Lucia's.
    identity: BTreeSet<u32>,
}

impl PieceIndex {
    fn classify(&mut self, hash: u32, kind: u32) {
        // Track shower/swim/scuba event pieces (towel, swimsuit, goggles).
        if matches!(kind, 0x93D8_D754 | 0x1FA3_2872 | 0x7A4C_DFC3) {
            self.special.push(hash);
        }
        if is_live_kept_kind(kind) {
            self.kept_kinds.insert(hash, kind);
        }
        if is_identity_kind(kind) {
            self.identity.insert(hash);
        }
        if let Some(s) = slot_for_kind(kind) {
            self.slots.insert(hash, s);
        } else {
            self.non_clothing.insert(hash);
        }
    }
}

fn load_piece_slots() -> PieceIndex {
    let mut m = SafeMem::default();
    let mut idx = PieceIndex::default();
    let Some(recs) = read_pieces_table(&mut m) else {
        return idx;
    };
    for (&hash, &rec) in &recs {
        let mut at = Some(rec);
        let mut classified = false;
        for _ in 0..8 {
            let Some(r) = at else { break };
            if let Some(k) = m.get::<u32>(r + PIECE_KIND) {
                if k != 0 {
                    idx.classify(hash, k);
                    classified = true;
                    break;
                }
            }
            at = m.get::<u32>(r + PIECE_PARENT).filter(|h| *h != 0).and_then(|h| recs.get(&h).copied());
        }
        if !classified {
            idx.non_clothing.insert(hash);
        }
    }
    idx.special.sort_unstable();
    idx.special.dedup();
    viper::log!(
        "outfit-lock: indexed {} clothing pieces into 7 slots ({} non-clothing, {} kept body-hair/piercing, {} special event pieces)",
        idx.slots.len(),
        idx.non_clothing.len(),
        idx.kept_kinds.len(),
        idx.special.len()
    );
    idx
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PresetKind {
    Home = 0,
    Workout = 1,
    Outside = 2,
}

impl PresetKind {
    const ALL: [PresetKind; 3] = [PresetKind::Home, PresetKind::Workout, PresetKind::Outside];
    const fn key(self) -> &'static str {
        match self {
            PresetKind::Home => "home",
            PresetKind::Workout => "workout",
            PresetKind::Outside => "outside",
        }
    }
    const fn name(self) -> &'static str {
        match self {
            PresetKind::Home => "Home",
            PresetKind::Workout => "Workout",
            PresetKind::Outside => "Outside",
        }
    }
}

/// Jason's and Lucia's player models (the same ones the Appearance Menu uses).
const LEAD_MAN: Model = Model::from_hash(0xFBF1_DAE4_1545_B75D);
const LEAD_WOMAN: Model = Model::from_hash(0x6B13_B6B4_3F95_9856);
const PRESET_PREFIX: &str = "outfit_lock.preset.";

/// Whose presets are shown and equipped: each protagonist has their own, and any other player
/// model (an NPC look) gets its own set too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Character {
    Jason,
    Lucia,
    Other(u64),
}

impl Character {
    fn of(model: Model) -> Self {
        if model == LEAD_MAN {
            Character::Jason
        } else if model == LEAD_WOMAN {
            Character::Lucia
        } else {
            Character::Other(model.hash())
        }
    }

    fn key(self) -> alloc::string::String {
        match self {
            Character::Jason => alloc::string::String::from("jason"),
            Character::Lucia => alloc::string::String::from("lucia"),
            Character::Other(h) => format!("m{h:016x}"),
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        match key {
            "jason" => Some(Character::Jason),
            "lucia" => Some(Character::Lucia),
            _ => u64::from_str_radix(key.strip_prefix('m')?, 16).ok().map(Character::Other),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Character::Jason => "Jason",
            Character::Lucia => "Lucia",
            Character::Other(_) => "this character",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Character::Jason => "Jason",
            Character::Lucia => "Lucia",
            Character::Other(_) => "Other model",
        }
    }
}

type PresetSet = [Vec<Item>; 3];

/// Where a pre-0.4.5 shared preset belongs, judged by its head/body pieces against the ped's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LegacyOwner {
    /// Same head or body as the current ped: this character's.
    Current,
    /// Head/body pieces, none of them the current ped's: the other protagonist's.
    Other,
    /// No head/body pieces to judge by.
    Unknown,
}

fn legacy_owner(preset: &[Item], live: &[Item], identity: &BTreeSet<u32>) -> LegacyOwner {
    let mut any = false;
    for item in preset.iter().filter(|i| identity.contains(&i.hash)) {
        any = true;
        if live.iter().any(|l| l.hash == item.hash) {
            return LegacyOwner::Current;
        }
    }
    if any {
        LegacyOwner::Other
    } else {
        LegacyOwner::Unknown
    }
}

fn encode_items(items: &[Item]) -> alloc::string::String {
    let mut enc = alloc::string::String::new();
    for (idx, it) in items.iter().enumerate() {
        if idx > 0 {
            enc.push(',');
        }
        enc.push_str(&format!("{:08x}:{}", it.hash, it.variant));
    }
    enc
}

fn decode_items(raw: &str) -> Vec<Item> {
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

struct LockState {
    full_lock: bool,
    clothing_only: bool,
    slot_locks: [bool; 7],
    notify_on_restore: bool,
    allow_special_events: bool,
    allow_cutscenes: bool,
    clear_heat_on_swap: bool,
    last_heat_clear_ms: Option<u64>,
    auto_home_outside: bool,
    home_pos: Option<Vec3>,
    in_home_zone: Option<bool>,
    /// Per-character presets, by `Character::key`.
    presets: BTreeMap<alloc::string::String, PresetSet>,
    /// Pre-0.4.5 presets shared by both protagonists, not yet given to one of them.
    legacy_presets: PresetSet,
    /// The character whose presets the menu and auto-switch use (from the player model).
    character: Option<Character>,
    locked_items: Vec<Item>,
    locked_model: Option<Model>,
    piece_slots: Option<BTreeMap<u32, Slot>>,
    known_non_clothing: BTreeSet<u32>,
    kept_kinds: BTreeMap<u32, u32>,
    kept: KeptTracker,
    identity_pieces: BTreeSet<u32>,
    special_pieces: Vec<u32>,
    npc_cache: Option<NpcCache>,
    held_sets: BTreeMap<usize, u16>,
    applying: bool,
    apply_gen: u64,
    cooldown: u8,
    watcher: Option<TaskId>,
}

impl Default for LockState {
    fn default() -> Self {
        Self {
            full_lock: false,
            clothing_only: false,
            slot_locks: [false; 7],
            notify_on_restore: true,
            allow_special_events: true,
            allow_cutscenes: true,
            clear_heat_on_swap: false,
            last_heat_clear_ms: None,
            auto_home_outside: false,
            home_pos: None,
            in_home_zone: None,
            presets: BTreeMap::new(),
            legacy_presets: [Vec::new(), Vec::new(), Vec::new()],
            character: None,
            locked_items: Vec::new(),
            locked_model: None,
            piece_slots: None,
            known_non_clothing: BTreeSet::new(),
            kept_kinds: BTreeMap::new(),
            kept: KeptTracker::default(),
            identity_pieces: BTreeSet::new(),
            special_pieces: Vec::new(),
            npc_cache: None,
            held_sets: BTreeMap::new(),
            applying: false,
            apply_gen: 0,
            cooldown: 0,
            watcher: None,
        }
    }
}

impl LockState {
    fn has_snapshot(&self) -> bool {
        !self.locked_items.is_empty()
    }

    fn any_active(&self) -> bool {
        self.full_lock || self.slot_locks.iter().any(|&b| b) || self.auto_home_outside
    }

    fn slot_mask(&self) -> u8 {
        let mut m = 0u8;
        for (i, &on) in self.slot_locks.iter().enumerate() {
            if on {
                m |= 1u8 << i;
            }
        }
        m
    }

    fn set_slot_mask(&mut self, m: u8) {
        for (i, slot) in self.slot_locks.iter_mut().enumerate() {
            *slot = (m & (1u8 << i)) != 0;
        }
    }

    fn heat_clear_decision(&self, outfit_changed: bool, wanted_level: u32, now_ms: u64) -> HeatClearDecision {
        if !self.clear_heat_on_swap || !outfit_changed || wanted_level == 0 {
            return HeatClearDecision::NoOp;
        }
        match self.last_heat_clear_ms {
            Some(last) if now_ms.saturating_sub(last) < HEAT_CLEAR_COOLDOWN_MS => {
                HeatClearDecision::ClearSilent
            }
            _ => HeatClearDecision::ClearAndNotify,
        }
    }

    fn record_heat_cleared(&mut self, now_ms: u64) {
        self.last_heat_clear_ms = Some(now_ms);
    }

    fn save_to(&self, s: &mut impl StateStore) {
        s.set_bool("outfit_lock.full", self.full_lock);
        s.set_bool("outfit_lock.clothing_only", self.clothing_only);
        s.set_i64("outfit_lock.slots", self.slot_mask() as i64);
        s.set_bool("outfit_lock.notify", self.notify_on_restore);
        s.set_bool("outfit_lock.allow_special", self.allow_special_events);
        s.set_bool("outfit_lock.allow_cutscene", self.allow_cutscenes);
        s.set_bool(KEY_CLEAR_HEAT_ON_SWAP, self.clear_heat_on_swap);
        s.set_bool("outfit_lock.auto_home_outside", self.auto_home_outside);
        match self.home_pos {
            Some(p) => {
                s.set_str("outfit_lock.home_pos", &format!("{:.2},{:.2},{:.2}", p.x, p.y, p.z));
            }
            None => {
                s.remove_key("outfit_lock.home_pos");
            }
        }
        for kind in PresetKind::ALL {
            let k = format!("{PRESET_PREFIX}{}", kind.key());
            let items = &self.legacy_presets[kind as usize];
            if items.is_empty() {
                s.remove_key(&k);
            } else {
                s.set_str(&k, &encode_items(items));
            }
            for (who, set) in &self.presets {
                let k = format!("{PRESET_PREFIX}{who}.{}", kind.key());
                let items = &set[kind as usize];
                if items.is_empty() {
                    s.remove_key(&k);
                } else {
                    s.set_str(&k, &encode_items(items));
                }
            }
        }
        match self.locked_model {
            Some(m) => {
                s.set_str("outfit_lock.model", &format!("{:016x}", m.hash()));
            }
            None => {
                s.remove_key("outfit_lock.model");
            }
        }
        if self.locked_items.is_empty() {
            s.remove_key("outfit_lock.items");
        } else {
            s.set_str("outfit_lock.items", &encode_items(&self.locked_items));
        }
    }

    fn save(&self, g: &Game<'_>) {
        let mut s = g.store();
        self.save_to(&mut s);
    }

    fn load_from(&mut self, s: &impl StateStore) -> u8 {
        self.clothing_only = s.get_bool("outfit_lock.clothing_only").unwrap_or(false);
        self.notify_on_restore = s.get_bool("outfit_lock.notify").unwrap_or(true);
        self.allow_special_events = s.get_bool("outfit_lock.allow_special").unwrap_or(true);
        self.allow_cutscenes = s.get_bool("outfit_lock.allow_cutscene").unwrap_or(true);
        self.clear_heat_on_swap = s.get_bool(KEY_CLEAR_HEAT_ON_SWAP).unwrap_or(false);
        self.auto_home_outside = s.get_bool("outfit_lock.auto_home_outside").unwrap_or(false);
        if let Some(pos_str) = s.get_str("outfit_lock.home_pos") {
            let mut it = pos_str.split(',');
            if let (Some(xs), Some(ys), Some(zs)) = (it.next(), it.next(), it.next()) {
                if let (Ok(x), Ok(y), Ok(z)) = (xs.trim().parse::<f32>(), ys.trim().parse::<f32>(), zs.trim().parse::<f32>()) {
                    self.home_pos = Some(Vec3::new(x, y, z));
                }
            }
        }
        for (rest, raw) in s.entries_with_prefix(PRESET_PREFIX) {
            // "home" (pre-0.4.5, shared) or "<character>.home".
            let (who, kind) = match rest.rsplit_once('.') {
                Some((who, kind)) => (Some(who), kind),
                None => (None, rest.as_str()),
            };
            let Some(kind) = PresetKind::ALL.into_iter().find(|k| k.key() == kind) else { continue };
            let items = decode_items(&raw);
            match who {
                None => self.legacy_presets[kind as usize] = items,
                Some(who) if Character::from_key(who).is_some() => {
                    self.presets.entry(alloc::string::String::from(who)).or_default()[kind as usize] = items;
                }
                Some(_) => {}
            }
        }
        let full = s.get_bool("outfit_lock.full").unwrap_or(false);
        let mask = s.get_i64("outfit_lock.slots").unwrap_or(0) as u8;
        if let (Some(model_hex), Some(items_str)) = (s.get_str("outfit_lock.model"), s.get_str("outfit_lock.items")) {
            if let Ok(model_hash) = u64::from_str_radix(model_hex.trim(), 16) {
                let items = decode_items(&items_str);
                if !items.is_empty() {
                    self.locked_items = items;
                    self.locked_model = Some(Model::from_hash(model_hash));
                    self.full_lock = full;
                    self.set_slot_mask(mask);
                }
            }
        }
        mask
    }

    fn load_saved(&mut self, g: &Game<'_>) -> bool {
        let s = g.store();
        let mask = self.load_from(&s);
        let locked = self.locked_items.clone();
        self.refresh_piece_slots_for(&locked);
        viper::log!(
            "outfit-lock: restored saved state ({} locked items, full={}, clothing_only={}, clear_heat={}, mask=0x{:02x}, auto_home={})",
            self.locked_items.len(),
            self.full_lock,
            self.clothing_only,
            self.clear_heat_on_swap,
            mask,
            self.auto_home_outside
        );
        self.any_active()
    }

    fn ensure_npc_cache(&mut self) {
        if self.npc_cache.is_none() {
            let cache = NpcCache::parse(NPC_CACHE_BYTES).unwrap_or_default();
            viper::log!(
                "outfit-lock: loaded built-in NPC clothing index ({} pieces across {} sets)",
                cache.pieces.len(),
                cache.sources.len()
            );
            self.npc_cache = Some(cache);
        }
    }

    fn ensure_piece_slots(&mut self) {
        self.ensure_npc_cache();
        if self.piece_slots.is_none() {
            let idx = load_piece_slots();
            self.piece_slots = Some(idx.slots);
            self.known_non_clothing = idx.non_clothing;
            self.kept_kinds = idx.kept_kinds;
            self.identity_pieces = idx.identity;
            self.special_pieces = idx.special;
        }
    }

    /// Ensures every hash in `items` is classified in `piece_slots` (or `known_non_clothing` /
    /// `kept_kinds`), first consulting the built-in NPC clothing cache and then re-scanning
    /// the live `PIECES` table if any dynamically streamed piece (e.g. from Appearance Menu) is
    /// still unseen.
    fn refresh_piece_slots_for(&mut self, items: &[Item]) {
        self.ensure_piece_slots();
        let mut need_live_rescan = false;
        let slots = self.piece_slots.as_mut().expect("ensure_piece_slots initialized");
        for item in items {
            if slots.contains_key(&item.hash) || self.known_non_clothing.contains(&item.hash) {
                continue;
            }
            if let Some(npc_piece) = self.npc_cache.as_ref().and_then(|c| c.find(item.hash)) {
                if matches!(npc_piece.kind, 0x93D8_D754 | 0x1FA3_2872 | 0x7A4C_DFC3)
                    && self.special_pieces.binary_search(&item.hash).is_err()
                {
                    self.special_pieces.push(item.hash);
                    self.special_pieces.sort_unstable();
                }
                if is_live_kept_kind(npc_piece.kind) {
                    self.kept_kinds.insert(item.hash, npc_piece.kind);
                }
                if is_identity_kind(npc_piece.kind) {
                    self.identity_pieces.insert(item.hash);
                }
                if let Some(slot) = slot_for_kind(npc_piece.kind) {
                    slots.insert(item.hash, slot);
                } else {
                    self.known_non_clothing.insert(item.hash);
                }
            } else {
                need_live_rescan = true;
            }
        }
        if need_live_rescan {
            let fresh = load_piece_slots();
            let slots = self.piece_slots.as_mut().expect("ensure_piece_slots initialized");
            for (h, s) in fresh.slots {
                slots.insert(h, s);
            }
            for (h, k) in fresh.kept_kinds {
                self.kept_kinds.insert(h, k);
            }
            self.identity_pieces.extend(fresh.identity);
            for h in fresh.non_clothing {
                if !slots.contains_key(&h) {
                    self.known_non_clothing.insert(h);
                }
            }
            if !fresh.special.is_empty() {
                self.special_pieces.extend(fresh.special);
                self.special_pieces.sort_unstable();
                self.special_pieces.dedup();
            }
        }
    }

    /// Requests any NPC clothing sets needed by `items` and returns `(pending_words, npc_hashes)`.
    fn hold_npc_sets_for(&mut self, items: &[Item]) -> (Vec<u16>, Vec<u32>) {
        self.ensure_npc_cache();
        let mut sources: BTreeMap<usize, NpcSource> = BTreeMap::new();
        let mut npc_hashes = Vec::new();
        if let Some(cache) = self.npc_cache.as_ref() {
            for item in items {
                if let Some((idx, src)) = cache.source_of(item.hash) {
                    sources.insert(idx, src);
                    npc_hashes.push(item.hash);
                }
            }
        }
        let mut wait = Vec::new();
        for (idx, src) in sources {
            if !self.held_sets.contains_key(&idx) {
                if let Some(word) = sets_start(src) {
                    self.held_sets.insert(idx, word);
                } else {
                    viper::log!("outfit-lock: failed to request NPC set {idx} ({:08X})", src.set);
                    continue;
                }
            }
            if let Some(&word) = self.held_sets.get(&idx) {
                if !sets_ready(word) {
                    wait.push(word);
                }
            }
        }
        npc_hashes.sort_unstable();
        npc_hashes.dedup();
        (wait, npc_hashes)
    }

    fn release_unused_sets(&mut self) {
        let mut keep: BTreeSet<usize> = BTreeSet::new();
        if let Some(cache) = self.npc_cache.as_ref() {
            for item in &self.locked_items {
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

    fn release_all_sets(&mut self) {
        for (_, word) in core::mem::take(&mut self.held_sets) {
            sets_stop(word);
        }
    }

    fn is_special_event_outfit(&self, items: &[Item]) -> bool {
        // Showering typically strips to <=2 items (or puts on a towel); swimming/scuba equips
        // swimsuit or diving goggles.
        if items.len() <= 2 {
            return true;
        }
        items.iter().any(|i| self.special_pieces.binary_search(&i.hash).is_ok())
    }

    fn clothing_only_active(&self) -> bool {
        self.clothing_only && self.piece_slots.as_ref().is_some_and(|m| !m.is_empty())
    }

    fn is_item_in_locked_slot(&self, hash: u32) -> Option<Slot> {
        let slots = self.piece_slots.as_ref()?;
        let s = *slots.get(&hash)?;
        if self.clothing_only && !s.is_clothing() {
            return None;
        }
        self.slot_locks[s as usize].then_some(s)
    }

    fn locked_clothing_count(&self) -> usize {
        match self.piece_slots.as_ref() {
            Some(slots) if !slots.is_empty() => {
                self.locked_items.iter().filter(|i| is_clothing_item(slots, i.hash)).count()
            }
            _ => self.locked_items.len(),
        }
    }

    fn preset(&self, who: Character, kind: PresetKind) -> Vec<Item> {
        self.presets.get(&who.key()).map(|set| set[kind as usize].clone()).unwrap_or_default()
    }

    fn set_preset(&mut self, who: Character, kind: PresetKind, items: Vec<Item>) {
        self.presets.entry(who.key()).or_default()[kind as usize] = items;
    }

    fn legacy_count(&self) -> usize {
        self.legacy_presets.iter().filter(|p| !p.is_empty()).count()
    }

    /// Gives the pre-0.4.5 shared presets that were made on `who` (same head/body pieces as the
    /// ped wears now, `live`) to `who`. A slot `who` already saved since keeps the newer outfit.
    /// Presets made on the other protagonist, or that can't be told apart, stay for later (or for
    /// "Claim Old Shared Presets"). Returns how many were moved.
    fn migrate_legacy(&mut self, who: Character, live: &[Item]) -> usize {
        if self.legacy_count() == 0 || matches!(who, Character::Other(_)) || live.is_empty() {
            return 0;
        }
        let mut all: Vec<Item> = live.to_vec();
        for p in &self.legacy_presets {
            all.extend(p.iter().copied());
        }
        self.refresh_piece_slots_for(&all);
        let mut moved = 0;
        for kind in PresetKind::ALL {
            let legacy = &self.legacy_presets[kind as usize];
            if legacy.is_empty() || legacy_owner(legacy, live, &self.identity_pieces) != LegacyOwner::Current {
                continue;
            }
            let items = core::mem::take(&mut self.legacy_presets[kind as usize]);
            if self.preset(who, kind).is_empty() {
                self.set_preset(who, kind, items);
                moved += 1;
            }
        }
        #[cfg(not(test))]
        if moved > 0 {
            viper::log!("outfit-lock: moved {moved} shared preset(s) to {}", who.name());
        }
        moved
    }

    /// Gives every remaining shared preset to `who` where `who` has none saved for that slot.
    /// Returns `(claimed, left)`.
    fn claim_legacy(&mut self, who: Character) -> (usize, usize) {
        let (mut claimed, mut left) = (0, 0);
        for kind in PresetKind::ALL {
            if self.legacy_presets[kind as usize].is_empty() {
                continue;
            }
            if self.preset(who, kind).is_empty() {
                let items = core::mem::take(&mut self.legacy_presets[kind as usize]);
                self.set_preset(who, kind, items);
                claimed += 1;
            } else {
                left += 1;
            }
        }
        (claimed, left)
    }

    fn set_locked_items(&mut self, g: &Game<'_>, model: Model, items: Vec<Item>) {
        self.locked_items = items;
        self.locked_model = Some(model);
        self.cooldown = 0;
        let locked = self.locked_items.clone();
        self.refresh_piece_slots_for(&locked);
        self.release_unused_sets();
        self.save(g);
    }
}

fn sorted_items(g: &Game<'_>, outfit: Outfit) -> Vec<Item> {
    let mut items = outfit.items(g);
    items.sort_unstable_by_key(|i| (i.hash, i.variant));
    items
}

fn snapshot_current(g: &Game<'_>, st: &mut LockState) -> Result<usize> {
    let me = g.player()?;
    let model = me.model()?;
    let fresh = Outfit::of(g, &me)?;
    let items = sorted_items(g, fresh);
    fresh.release(g);
    if items.is_empty() {
        return Err(Error::Refused("current outfit has no items"));
    }
    let count = items.len();
    st.set_locked_items(g, model, items);
    viper::log!("outfit-lock: snapshotted & saved {count} clothing items for model {model}");
    Ok(count)
}

fn finish_apply(
    g: &Game<'_>,
    state: &Rc<RefCell<LockState>>,
    gen: u64,
    notify: bool,
    clear_heat: bool,
    reason: &'static str,
    res: Result<()>,
) {
    let mut st = state.borrow_mut();
    if st.apply_gen != gen {
        return;
    }
    st.applying = false;
    st.cooldown = COOLDOWN_TICKS;
    match res {
        Ok(()) => {
            viper::log!("outfit-lock: restored ({reason})");
            let mut heat_toasted = false;
            if clear_heat {
                if let Ok(me) = g.player() {
                    let wanted = me.wanted_level().unwrap_or(0);
                    let now_ms = g.now_ms();
                    let decision = st.heat_clear_decision(true, wanted, now_ms);
                    if decision != HeatClearDecision::NoOp {
                        match me.set_wanted_level(0) {
                            Ok(()) => {
                                viper::log!(
                                    "outfit-lock: cleared wanted level ({wanted} -> 0) on outfit change ({reason})"
                                );
                                if decision == HeatClearDecision::ClearAndNotify {
                                    st.record_heat_cleared(now_ms);
                                    let _ = g.notify(HEAT_CLEARED_TOAST);
                                    heat_toasted = true;
                                }
                            }
                            Err(e) => {
                                viper::log!(
                                    "outfit-lock: failed to clear wanted level on outfit change ({reason}): {e:?}"
                                );
                            }
                        }
                    }
                }
            }
            if !heat_toasted && notify {
                let _ = g.notify(&format!("Outfit Lock: restored {reason}"));
            }
        }
        Err(e) => {
            viper::log!("outfit-lock: restore failed ({reason}): {e:?}");
        }
    }
}

fn stream_and_apply_items(
    g: &Game<'_>,
    state: Rc<RefCell<LockState>>,
    gen: u64,
    items: Vec<Item>,
    notify: bool,
    clear_heat: bool,
    reason: &'static str,
) -> Result<()> {
    let me = g.player()?;
    let ped_handle = me.entity().handle()?;
    if allow_supported() {
        for &item in &items {
            allow_item(item);
        }
    }
    let outfit = Outfit::new(g)?;
    let mut accepted = 0usize;
    for &item in &items {
        if outfit.add(g, item).is_ok() {
            accepted += 1;
        } else {
            viper::log!("outfit-lock: refused piece {:08X} variant {:08X}", item.hash, item.variant);
        }
    }
    // SAFETY: inside VIper's hook, with an outfit handle we own.
    if accepted == 0 || !unsafe { engine::outfit_request(outfit.handle()) } {
        outfit.release(g);
        let err = Error::Refused("the game won't stream the outfit");
        finish_apply(g, &state, gen, notify, clear_heat, reason, Err(err));
        return Err(err);
    }

    let state_done = Rc::clone(&state);
    g.when(
        APPLY_TIMEOUT_MS,
        move |_| outfit_is_loaded(outfit),
        move |g, loaded| {
            let stale = state_done.borrow().apply_gen != gen;
            if stale {
                outfit.release(g);
                return Ok(());
            }
            if !loaded {
                outfit.release(g);
                finish_apply(
                    g,
                    &state_done,
                    gen,
                    notify,
                    clear_heat,
                    reason,
                    Err(Error::Refused("the outfit didn't stream in in time")),
                );
                return Ok(());
            }
            let applied = g.ped_from_handle(ped_handle).is_some() && apply_outfit_request(outfit, ped_handle);
            // Keep the outfit handle alive briefly while the game finishes dressing the ped.
            let state_free = Rc::clone(&state_done);
            g.after(FREE_MS, move |g| {
                outfit.release(g);
                if let Ok(mut st) = state_free.try_borrow_mut() {
                    st.release_unused_sets();
                }
                Ok(())
            });
            let res = if applied { Ok(()) } else { Err(Error::EntityGone) };
            finish_apply(g, &state_done, gen, notify, clear_heat, reason, res);
            Ok(())
        },
    );
    Ok(())
}

/// Applies `items` to the player ped, first streaming any NPC clothing sets from `npc_cache.bin`
/// and unlocking any story-gated styles via `allow_item` (matching Appearance Menu presets).
fn apply_items(
    g: &Game<'_>,
    state: Rc<RefCell<LockState>>,
    items: Vec<Item>,
    announce: bool,
    clear_heat: bool,
    reason: &'static str,
) -> Result<()> {
    if items.is_empty() {
        return Err(Error::InvalidArgument("the outfit is empty"));
    }
    let (gen, notify, wait, npc_hashes) = {
        let mut st = state.borrow_mut();
        if st.applying {
            return Ok(());
        }
        st.applying = true;
        st.apply_gen = st.apply_gen.wrapping_add(1);
        let gen = st.apply_gen;
        let notify = announce || st.notify_on_restore;
        let (wait, npc_hashes) = st.hold_npc_sets_for(&items);
        (gen, notify, wait, npc_hashes)
    };

    if wait.is_empty() && pieces_listed(&npc_hashes) {
        return stream_and_apply_items(g, state, gen, items, notify, clear_heat, reason);
    }

    viper::log!(
        "outfit-lock: streaming {} NPC set(s) for {} piece(s) before restoring ({reason})",
        wait.len(),
        npc_hashes.len()
    );
    let state_wait = Rc::clone(&state);
    let all_ready = move |_: &Game<'_>| wait.iter().all(|w| sets_ready(*w)) && pieces_listed(&npc_hashes);
    g.when(SET_LOAD_MS, all_ready, move |g, loaded| {
        if state_wait.borrow().apply_gen != gen {
            return Ok(());
        }
        if !loaded {
            viper::log!("outfit-lock: not all NPC sets loaded in time for ({reason}); attempting restore anyway");
        }
        let _ = stream_and_apply_items(g, state_wait, gen, items, notify, clear_heat, reason);
        Ok(())
    });
    Ok(())
}

/// The player's model and what it wears now, sorted.
fn read_live(g: &Game<'_>) -> Option<(Model, Vec<Item>)> {
    let me = g.player().ok()?;
    let model = me.model().ok()?;
    let cur = Outfit::of(g, &me).ok()?;
    let items = sorted_items(g, cur);
    cur.release(g);
    Some((model, items))
}

/// Works out which character is played (for per-character presets), resets the Home/Outside
/// zone on a character switch, and moves pre-0.4.5 shared presets to their owner.
fn sync_character(g: &Game<'_>, state: &Rc<RefCell<LockState>>, live: Option<(Model, &[Item])>) -> Option<Character> {
    let owned;
    let (model, items): (Model, &[Item]) = match live {
        Some(l) => l,
        None => {
            owned = read_live(g)?;
            (owned.0, &owned.1[..])
        }
    };
    let who = Character::of(model);
    let mut st = state.borrow_mut();
    if st.character != Some(who) {
        if st.character.is_some() {
            // Switched character: the new one's Home/Outside preset applies afresh.
            st.in_home_zone = None;
        }
        st.character = Some(who);
    }
    if st.migrate_legacy(who, items) > 0 {
        st.save(g);
    }
    Some(who)
}

fn equip_preset_items(
    g: &Game<'_>,
    state: &Rc<RefCell<LockState>>,
    model: Model,
    preset_items: Vec<Item>,
    announce: bool,
    reason: &'static str,
) -> Result<()> {
    let use_clothing_only = {
        let mut st = state.borrow_mut();
        st.refresh_piece_slots_for(&preset_items);
        st.clothing_only_active()
    };
    let cur_items = g
        .player()
        .ok()
        .and_then(|me| Outfit::of(g, &me).ok())
        .map(|cur| {
            let items = sorted_items(g, cur);
            cur.release(g);
            items
        })
        .unwrap_or_default();
    if !cur_items.is_empty() {
        let merged = {
            let mut st = state.borrow_mut();
            st.refresh_piece_slots_for(&cur_items);
            let memory = st.kept.memory_for(model);
            let base = if use_clothing_only {
                let slots = st.piece_slots.as_ref().expect("clothing_only_active checked");
                merge_clothing_only(&cur_items, &preset_items, slots).0
            } else {
                preset_items
            };
            keep_live_kinds(&cur_items, &base, &st.kept_kinds, &memory)
        };
        state.borrow_mut().set_locked_items(g, model, merged.clone());
        return apply_items(g, Rc::clone(state), merged, announce, true, reason);
    }
    state.borrow_mut().set_locked_items(g, model, preset_items.clone());
    apply_items(g, Rc::clone(state), preset_items, announce, true, reason)
}

fn watch_tick(g: &Game<'_>, state: &Rc<RefCell<LockState>>) {
    let (full_lock, has_slot_locks, locked_model, allow_special, allow_cutscenes, auto_home, home_pos) = {
        let st = state.borrow();
        if !st.any_active() || st.applying {
            return;
        }
        (
            st.full_lock,
            st.slot_locks.iter().any(|&b| b),
            st.locked_model,
            st.allow_special_events,
            st.allow_cutscenes,
            st.auto_home_outside,
            st.home_pos,
        )
    };

    if allow_cutscenes && g.cutscene_active() {
        return;
    }

    let Ok(me) = g.player() else { return };
    if !me.is_alive() {
        return;
    }
    let Ok(model) = me.model() else { return };
    let Ok(cur) = Outfit::of(g, &me) else { return };
    let cur_items = sorted_items(g, cur);
    cur.release(g);
    if cur_items.is_empty() {
        return;
    }

    // Watch body/genital hair and piercings every tick (also during the post-restore cooldown),
    // so a forced change that strips them can be undone and a deliberate removal is respected.
    {
        let mut st = state.borrow_mut();
        st.refresh_piece_slots_for(&cur_items);
        let LockState { kept, kept_kinds, .. } = &mut *st;
        kept.observe(model, &cur_items, kept_kinds);
        if st.cooldown > 0 {
            st.cooldown -= 1;
            return;
        }
    }
    let Some(who) = sync_character(g, state, Some((model, &cur_items))) else { return };

    // Auto-switch Home <-> Outside preset based on saved Home zone (with 18m/24m hysteresis).
    if auto_home {
        if let (Some(hp), Ok(pos)) = (home_pos, me.position()) {
            let dx = pos.x - hp.x;
            let dy = pos.y - hp.y;
            let dz = pos.z - hp.z;
            let dsq = dx * dx + dy * dy + dz * dz;
            let switch_to: Option<(bool, PresetKind)> = {
                let st = state.borrow();
                match st.in_home_zone {
                    Some(true) if dsq > HOME_EXIT_DIST_SQ => Some((false, PresetKind::Outside)),
                    Some(false) if dsq < HOME_ENTER_DIST_SQ => Some((true, PresetKind::Home)),
                    None if dsq < HOME_ENTER_DIST_SQ => Some((true, PresetKind::Home)),
                    None if dsq > HOME_EXIT_DIST_SQ => Some((false, PresetKind::Outside)),
                    _ => None,
                }
            };
            if let Some((now_home, kind)) = switch_to {
                let items = {
                    let mut st = state.borrow_mut();
                    st.in_home_zone = Some(now_home);
                    st.preset(who, kind)
                };
                if !items.is_empty() {
                    let _ = equip_preset_items(g, state, model, items, false, kind.name());
                    return;
                }
            }
        }
    }

    if (!full_lock && !has_slot_locks) || Some(model) != locked_model {
        return;
    }
    if !state.borrow().has_snapshot() {
        return;
    }

    {
        let mut st = state.borrow_mut();
        let locked = st.locked_items.clone();
        st.refresh_piece_slots_for(&locked);
    }

    // Pause auto-restore during shower/towel/swimsuit/scuba events when enabled.
    if allow_special && state.borrow().is_special_event_outfit(&cur_items) {
        return;
    }

    // Every mode builds its target, then takes body/genital hair and piercings from the live ped
    // (or puts back what a forced change stripped). A restore runs when the locked part drifted
    // or a live-kept piece went missing in a forced change.
    let action: Option<(Vec<Item>, &'static str)> = {
        let st = state.borrow();
        let memory = st.kept.memory_for(model);
        let (base, drifted): (Vec<Item>, Option<&'static str>) = if full_lock {
            if st.clothing_only_active() {
                let slots = st.piece_slots.as_ref().expect("clothing_only_active checked");
                let drift = diff_clothing_only(&cur_items, &st.locked_items, slots).is_some();
                let (merged, _, _) = merge_clothing_only(&cur_items, &st.locked_items, slots);
                (merged, drift.then_some("clothing"))
            } else {
                (st.locked_items.clone(), Some("full outfit"))
            }
        } else {
            match st.piece_slots.as_ref().and_then(|slots| {
                merge_locked_slots(&cur_items, &st.locked_items, slots, &st.slot_locks, st.clothing_only)
            }) {
                Some((merged, slot)) => (merged, Some(slot)),
                None => (cur_items.clone(), None),
            }
        };
        let target = keep_live_kinds(&cur_items, &base, &st.kept_kinds, &memory);
        if target == cur_items {
            None
        } else if let Some(reason) = drifted {
            Some((target, reason))
        } else if kept_part(&target, &st.kept_kinds) != kept_part(&cur_items, &st.kept_kinds) {
            Some((target, "hair & piercings"))
        } else {
            None
        }
    };
    if let Some((target, reason)) = action {
        viper::log!("outfit-lock: detected {reason} change; restoring");
        let _ = apply_items(g, Rc::clone(state), target, false, false, reason);
    }
}

struct OutfitLockMenu {
    state: Rc<RefCell<LockState>>,
}

impl OutfitLockMenu {
    fn build_rows(&self) -> Vec<Row> {
        let st = self.state.borrow();
        let full_label = if st.clothing_only {
            "Lock Full Outfit (Clothing Only)"
        } else {
            "Lock Full Outfit (All Slots)"
        };
        let full_desc = if st.has_snapshot() {
            if st.clothing_only {
                format!(
                    "Locks clothing only ({} clothing items; keeps Hair, Skin, Body & Tattoos). Turn OFF for per-slot locks.",
                    st.locked_clothing_count()
                )
            } else {
                format!(
                    "Locks every clothing item ({} items). Turn OFF to use individual slot locks below.",
                    st.locked_items.len()
                )
            }
        } else if st.clothing_only {
            alloc::string::String::from(
                "Snapshots your current outfit and locks clothing only (skips Hair, Skin, Body & Tattoos).",
            )
        } else {
            alloc::string::String::from(
                "Snapshots your current outfit and locks all slots. Or toggle individual slots below.",
            )
        };
        let mut rows = Vec::with_capacity(17);
        rows.push(Row::toggle(full_label, st.full_lock).description(full_desc));
        rows.push(
            Row::toggle("Clothing Only (Keep Hair/Skin/Tattoos)", st.clothing_only).description(
                "Excludes Hair, Beard/Brows, Head/Face/Skin, Body Shape, Makeup & Tattoos from Full Outfit Lock, Presets, and Hair slot lock.",
            ),
        );
        for slot in Slot::ALL {
            let slot_desc = if slot == Slot::Hair && st.clothing_only {
                "Paused while 'Clothing Only' is ON (Hair/Skin/Tattoos are excluded from Full Outfit & Presets)."
            } else {
                "Only restores this slot if changed; unlocked slots (armor, hats, glasses, etc.) change freely."
            };
            rows.push(Row::toggle(slot.label(), st.slot_locks[slot as usize]).description(slot_desc));
        }
        rows.push(
            Row::submenu("Contextual Presets (Home / Workout / Outside)").description(
                "Per-character (Jason & Lucia each have their own): save & equip Home, Workout, and Outside outfits + auto-switch Home <-> Outside.",
            ),
        );
        rows.push(
            Row::toggle("Allow Shower / Towel / Swim / Scuba", st.allow_special_events)
                .description("Pauses lock during showers, towels, swimsuits, and diving gear instead of overriding them."),
        );
        rows.push(
            Row::toggle("Allow Cutscene Outfits", st.allow_cutscenes)
                .description("Pauses lock while a cutscene is playing."),
        );
        rows.push(
            Row::toggle("Clear Heat on Outfit Change", st.clear_heat_on_swap).description(
                "Clears your wanted level whenever you switch outfits via presets, Home <-> Outside auto-switch, or Restore Locked Outfit Now.",
            ),
        );
        rows.push(
            Row::action("Re-Snapshot Current Outfit")
                .description("Update the locked snapshot to what you are wearing right now."),
        );
        rows.push(
            Row::action("Restore Locked Outfit Now")
                .description("Immediately re-apply your snapshotted outfit."),
        );
        rows.push(
            Row::toggle("Notify on Auto-Restore", st.notify_on_restore)
                .description("Show a brief notification whenever a forced clothing swap is blocked."),
        );
        rows.push(
            Row::action("Clear All Locks")
                .description("Turn off all outfit/slot locks and release the saved snapshot."),
        );
        rows
    }

    fn build_presets_rows(&self) -> Vec<Row> {
        let st = self.state.borrow();
        let who = st.character.unwrap_or(Character::Jason);
        let fmt_cnt = |k: PresetKind| {
            let n = st.preset(who, k).len();
            if n == 0 {
                alloc::string::String::from("Not saved")
            } else {
                format!("{n} items")
            }
        };
        let home_desc = match st.home_pos {
            Some(p) => format!("Home zone set at ({:.0}, {:.0}, {:.0}) — enter <18m / exit >24m.", p.x, p.y, p.z),
            None => alloc::string::String::from("Stand inside your safehouse and select this to mark your Home zone."),
        };
        let equip_desc = if st.clothing_only {
            format!("Equips & locks {}'s preset, clothing only (keeps current Hair, Skin, Tattoos, body hair & piercings).", who.name())
        } else {
            format!("Equips & locks all saved items in {}'s preset (keeps current body hair & piercings).", who.name())
        };
        let save_desc = format!("Saved for {} only; the other protagonist has their own presets.", who.name());
        let mut rows = alloc::vec![
            Row::action("Save Current Outfit as: Home").detail(fmt_cnt(PresetKind::Home)).description(save_desc.clone()),
            Row::action("Equip & Lock: Home Outfit").detail(fmt_cnt(PresetKind::Home)).description(equip_desc.clone()),
            Row::action("Save Current Outfit as: Workout").detail(fmt_cnt(PresetKind::Workout)).description(save_desc.clone()),
            Row::action("Equip & Lock: Workout Outfit").detail(fmt_cnt(PresetKind::Workout)).description(equip_desc.clone()),
            Row::action("Save Current Outfit as: Outside").detail(fmt_cnt(PresetKind::Outside)).description(save_desc),
            Row::action("Equip & Lock: Outside Outfit").detail(fmt_cnt(PresetKind::Outside)).description(equip_desc),
            Row::action("Set Home Zone Here").description(home_desc),
            Row::toggle("Auto-Switch Home <-> Outside", st.auto_home_outside)
                .description("Automatically equips the current character's Home preset near your Home zone and Outside preset when leaving."),
        ];
        let legacy = st.legacy_count();
        if legacy > 0 {
            rows.push(
                Row::action(format!("Claim Old Shared Presets for {}", who.title()))
                    .detail(format!("{legacy} left"))
                    .description(
                        "Presets saved before v0.4.5 were shared by Jason & Lucia. Each one moves to its owner automatically when Outfit Lock recognises the head/body it was saved on; this gives the rest to the current character (empty slots only).",
                    ),
            );
        }
        rows
    }

    fn build_page(&self) -> Page {
        Page::new(MAIN, format!("Outfit Lock v{MOD_VERSION}"), self.build_rows())
    }

    fn refresh(&self, menu: &mut Menu) {
        let id = menu.page_mut().map(|p| p.id);
        match id {
            Some(MAIN) => {
                if let Some(p) = menu.page_mut() {
                    p.set_rows(self.build_rows());
                }
            }
            Some(PRESETS) => {
                if let Some(p) = menu.page_mut() {
                    p.set_rows(self.build_presets_rows());
                }
            }
            _ => {}
        }
    }

    fn sync_watcher(&self, g: &Game<'_>) {
        let mut st = self.state.borrow_mut();
        if st.any_active() {
            if st.watcher.is_none() {
                let shared = Rc::clone(&self.state);
                st.watcher = Some(g.every(CHECK_INTERVAL_MS, move |g| {
                    watch_tick(g, &shared);
                    Ok(viper::Flow::Continue)
                }));
            }
        } else if let Some(id) = st.watcher.take() {
            g.cancel(id);
        }
    }
}

impl MenuHandler for OutfitLockMenu {
    fn open(&mut self, g: &Game<'_>) -> Result<Page> {
        let _ = sync_character(g, &self.state, None);
        Ok(self.build_page())
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        match event {
            Event::Toggled { page: MAIN, row: ROW_FULL_LOCK, on } => {
                if on {
                    let count = {
                        let mut st = self.state.borrow_mut();
                        let c = if !st.has_snapshot() {
                            snapshot_current(g, &mut st)?
                        } else {
                            let locked = st.locked_items.clone();
                            st.refresh_piece_slots_for(&locked);
                            st.locked_items.len()
                        };
                        st.full_lock = true;
                        st.save(g);
                        c
                    };
                    self.sync_watcher(g);
                    let _ = g.notify(&format!("Full outfit locked & saved ({count} items)"));
                } else {
                    {
                        let mut st = self.state.borrow_mut();
                        st.full_lock = false;
                        st.save(g);
                    }
                    self.sync_watcher(g);
                    let _ = g.notify("Full outfit lock: off");
                }
                self.refresh(menu);
            }
            Event::Toggled { page: MAIN, row: ROW_CLOTHING_ONLY, on } => {
                {
                    let mut st = self.state.borrow_mut();
                    st.clothing_only = on;
                    if on {
                        let locked = st.locked_items.clone();
                        st.refresh_piece_slots_for(&locked);
                    }
                    st.save(g);
                }
                let _ = g.notify(if on {
                    "Clothing Only: ON (keeps Hair/Skin/Tattoos)"
                } else {
                    "Clothing Only: OFF (locks all slots)"
                });
                self.refresh(menu);
            }
            Event::Toggled { page: MAIN, row, on }
                if (ROW_SLOT_BASE..ROW_SLOT_BASE + 7).contains(&row) =>
            {
                let idx = row - ROW_SLOT_BASE;
                let slot = Slot::ALL[idx];
                let clothing_only = {
                    let mut st = self.state.borrow_mut();
                    if on && !st.has_snapshot() {
                        let _ = snapshot_current(g, &mut st)?;
                    } else if on {
                        let locked = st.locked_items.clone();
                        st.refresh_piece_slots_for(&locked);
                    }
                    st.slot_locks[idx] = on;
                    st.save(g);
                    st.clothing_only
                };
                self.sync_watcher(g);
                let msg = if slot == Slot::Hair && on && clothing_only {
                    alloc::string::String::from("Hair: locked (paused while Clothing Only is ON)")
                } else {
                    format!("{}: {}", slot.short(), if on { "locked" } else { "unlocked" })
                };
                let _ = g.notify(&msg);
                self.refresh(menu);
            }
            Event::Selected { page: MAIN, row: ROW_PRESETS_SUBMENU } => {
                let who = sync_character(g, &self.state, None).unwrap_or(Character::Jason);
                menu.push(Page::new(PRESETS, format!("Presets: {}", who.title()), self.build_presets_rows()));
            }
            Event::Toggled { page: MAIN, row: ROW_ALLOW_SPECIAL, on } => {
                {
                    let mut st = self.state.borrow_mut();
                    st.allow_special_events = on;
                    st.save(g);
                }
                let _ = g.notify(if on {
                    "Allow Shower/Swim/Scuba: ON"
                } else {
                    "Allow Shower/Swim/Scuba: OFF (strict lock)"
                });
            }
            Event::Toggled { page: MAIN, row: ROW_ALLOW_CUTSCENE, on } => {
                {
                    let mut st = self.state.borrow_mut();
                    st.allow_cutscenes = on;
                    st.save(g);
                }
                let _ = g.notify(if on {
                    "Allow Cutscene Outfits: ON"
                } else {
                    "Allow Cutscene Outfits: OFF"
                });
            }
            Event::Toggled { page: MAIN, row: ROW_CLEAR_HEAT, on } => {
                {
                    let mut st = self.state.borrow_mut();
                    st.clear_heat_on_swap = on;
                    st.save(g);
                }
                let _ = g.notify(if on {
                    "Clear Heat on Outfit Change: ON"
                } else {
                    "Clear Heat on Outfit Change: OFF"
                });
                self.refresh(menu);
            }
            Event::Selected { page: PRESETS, row }
                if matches!(row, PROW_SAVE_HOME | PROW_SAVE_WORKOUT | PROW_SAVE_OUTSIDE) =>
            {
                let kind = match row {
                    PROW_SAVE_HOME => PresetKind::Home,
                    PROW_SAVE_WORKOUT => PresetKind::Workout,
                    _ => PresetKind::Outside,
                };
                let me = g.player()?;
                let model = me.model()?;
                let cur = Outfit::of(g, &me)?;
                let items = sorted_items(g, cur);
                cur.release(g);
                if items.is_empty() {
                    let _ = g.notify("Could not read current outfit");
                } else {
                    let n = items.len();
                    let who = sync_character(g, &self.state, Some((model, &items))).unwrap_or(Character::of(model));
                    {
                        let mut st = self.state.borrow_mut();
                        st.set_preset(who, kind, items);
                        st.save(g);
                    }
                    let _ = g.notify(&format!("Saved {}'s {} outfit ({n} items)", who.title(), kind.name()));
                    self.refresh(menu);
                }
            }
            Event::Selected { page: PRESETS, row }
                if matches!(row, PROW_EQUIP_HOME | PROW_EQUIP_WORKOUT | PROW_EQUIP_OUTSIDE) =>
            {
                let kind = match row {
                    PROW_EQUIP_HOME => PresetKind::Home,
                    PROW_EQUIP_WORKOUT => PresetKind::Workout,
                    _ => PresetKind::Outside,
                };
                let me = g.player()?;
                let model = me.model()?;
                let who = sync_character(g, &self.state, None).unwrap_or(Character::of(model));
                let items = self.state.borrow().preset(who, kind);
                if items.is_empty() {
                    let _ = g.notify(&format!("No {} outfit saved for {} yet", kind.name(), who.title()));
                } else {
                    equip_preset_items(g, &self.state, model, items, true, kind.name())?;
                }
            }
            Event::Selected { page: PRESETS, row: PROW_SET_HOME_POS } => {
                let pos = g.player()?.position()?;
                {
                    let mut st = self.state.borrow_mut();
                    st.home_pos = Some(pos);
                    st.in_home_zone = Some(true);
                    st.save(g);
                }
                let _ = g.notify("Home zone saved at your current position!");
                self.refresh(menu);
            }
            Event::Selected { page: PRESETS, row: PROW_CLAIM_LEGACY } => {
                let who = sync_character(g, &self.state, None).unwrap_or(Character::Jason);
                let (claimed, left) = {
                    let mut st = self.state.borrow_mut();
                    let r = st.claim_legacy(who);
                    st.save(g);
                    r
                };
                let msg = if left > 0 {
                    format!("{} got {claimed} old preset(s); {left} kept (slot already saved)", who.title())
                } else {
                    format!("{} got {claimed} old preset(s)", who.title())
                };
                let _ = g.notify(&msg);
                self.refresh(menu);
            }
            Event::Toggled { page: PRESETS, row: PROW_AUTO_HOME_OUTSIDE, on } => {
                {
                    let mut st = self.state.borrow_mut();
                    st.auto_home_outside = on;
                    st.in_home_zone = None;
                    st.save(g);
                }
                self.sync_watcher(g);
                let _ = g.notify(if on {
                    "Auto-Switch Home <-> Outside: ON"
                } else {
                    "Auto-Switch Home <-> Outside: OFF"
                });
                self.refresh(menu);
            }
            Event::Toggled { page: MAIN, row: ROW_NOTIFY, on } => {
                {
                    let mut st = self.state.borrow_mut();
                    st.notify_on_restore = on;
                    st.save(g);
                }
                let _ = g.notify(&format!("Notify on restore: {}", if on { "on" } else { "off" }));
            }
            Event::Selected { page: MAIN, row: ROW_RESNAPSHOT } => {
                let count = {
                    let mut st = self.state.borrow_mut();
                    snapshot_current(g, &mut st)?
                };
                let _ = g.notify(&format!("Re-snapshotted & saved outfit ({count} items)"));
                self.refresh(menu);
            }
            Event::Selected { page: MAIN, row: ROW_RESTORE_NOW } => {
                let (locked_items, use_clothing_only) = {
                    let mut st = self.state.borrow_mut();
                    let locked = st.locked_items.clone();
                    st.refresh_piece_slots_for(&locked);
                    (locked, st.clothing_only_active())
                };
                if !locked_items.is_empty() {
                    let cur_items = g
                        .player()
                        .ok()
                        .and_then(|me| Outfit::of(g, &me).ok())
                        .map(|cur| {
                            let items = sorted_items(g, cur);
                            cur.release(g);
                            items
                        })
                        .unwrap_or_default();
                    let model = g.player().ok().and_then(|me| me.model().ok());
                    if use_clothing_only && !cur_items.is_empty() {
                        let (merged, changed) = {
                            let mut st = self.state.borrow_mut();
                            st.refresh_piece_slots_for(&cur_items);
                            let memory = model.map(|m| st.kept.memory_for(m)).unwrap_or_default();
                            let slots = st.piece_slots.as_ref().expect("clothing_only_active checked");
                            let changed = diff_clothing_only(&cur_items, &locked_items, slots).is_some();
                            let merged = merge_clothing_only(&cur_items, &locked_items, slots).0;
                            (keep_live_kinds(&cur_items, &merged, &st.kept_kinds, &memory), changed)
                        };
                        apply_items(g, Rc::clone(&self.state), merged, true, changed, "clothing")?;
                    } else {
                        let target = if !cur_items.is_empty() {
                            let mut st = self.state.borrow_mut();
                            st.refresh_piece_slots_for(&cur_items);
                            let memory = model.map(|m| st.kept.memory_for(m)).unwrap_or_default();
                            keep_live_kinds(&cur_items, &locked_items, &st.kept_kinds, &memory)
                        } else {
                            locked_items
                        };
                        let changed = !cur_items.is_empty() && cur_items != target;
                        apply_items(g, Rc::clone(&self.state), target, true, changed, "outfit")?;
                    }
                } else {
                    let _ = g.notify("No outfit snapshotted yet");
                }
            }
            Event::Selected { page: MAIN, row: ROW_CLEAR } => {
                {
                    let mut st = self.state.borrow_mut();
                    st.full_lock = false;
                    st.slot_locks = [false; 7];
                    st.locked_items.clear();
                    st.locked_model = None;
                    st.release_all_sets();
                    st.save(g);
                }
                self.sync_watcher(g);
                let _ = g.notify("Outfit Lock cleared");
                self.refresh(menu);
            }
            _ => {}
        }
        Ok(())
    }
}

fn ensure_watcher(g: &Game<'_>, state: &Rc<RefCell<LockState>>) {
    let mut st = state.borrow_mut();
    if st.any_active() {
        if st.watcher.is_none() {
            let shared = Rc::clone(state);
            st.watcher = Some(g.every(CHECK_INTERVAL_MS, move |g| {
                watch_tick(g, &shared);
                Ok(viper::Flow::Continue)
            }));
        }
    } else if let Some(id) = st.watcher.take() {
        g.cancel(id);
    }
}

fn register(m: &mut Mod) {
    m.author("VIper").description(
        "Prevents forced clothing changes (leaving the house, workouts, activities) with persistent full-outfit, clothing-only (keeps Hair/Skin/Tattoos), per-slot locks, and per-character Home/Workout/Outside presets.",
    );
    let state = Rc::new(RefCell::new(LockState::default()));
    let autoload_state = Rc::clone(&state);
    m.on_start(move |g| {
        let st_rc = Rc::clone(&autoload_state);
        g.every(1000, move |g| {
            if g.player().is_err() {
                return Ok(viper::Flow::Continue);
            }
            let resume = st_rc.borrow_mut().load_saved(g);
            let _ = sync_character(g, &st_rc, None);
            if resume {
                ensure_watcher(g, &st_rc);
                let _ = g.notify("Outfit Lock: restored saved snapshot");
            }
            Ok(viper::Flow::Stop)
        });
        Ok(())
    });
    let unload_state = Rc::clone(&state);
    m.on_unload(move |g| {
        let mut st = unload_state.borrow_mut();
        if let Some(id) = st.watcher.take() {
            g.cancel(id);
        }
        st.release_all_sets();
        Ok(())
    });
    m.menu(Key::F7, OutfitLockMenu { state });
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn item(hash: u32, variant: u32) -> Item {
        Item { hash, variant }
    }

    /// Builds a realistic piece -> Slot map using real GTA VI wardrobe kind hashes via `slot_for_kind`.
    fn sample_catalog() -> BTreeMap<u32, Slot> {
        let pieces: &[(u32, u32)] = &[
            // Clothing pieces
            (0x1001, 0x9925_C067), // hats -> Hats
            (0x1002, 0x119F_1244), // helmets -> Hats
            (0x2001, 0xB717_4333), // tshirts -> Shirt
            (0x2002, 0xB82D_0DBA), // jackets -> Shirt
            (0x2003, 0x3F50_F104), // tanktops -> Shirt
            (0x2004, 0xE06D_30CE), // coats -> Shirt
            (0x2005, 0x485E_E834), // vests -> Shirt
            (0x3001, 0x1D4C_528A), // pants -> Pants
            (0x3002, 0x9173_11A8), // shorts -> Pants
            (0x4001, 0x768B_C00A), // undies -> Underwear
            (0x4002, 0x7B42_0F92), // socks -> Underwear
            (0x5001, 0xD7C6_BADD), // shoes -> Shoes
            (0x5002, 0x777E_C6EF), // boots -> Shoes
            (0x6001, 0xD49A_5421), // shades -> Accessories
            (0x6002, 0x7FE8_4E9E), // watches -> Accessories
            (0x6003, 0xEABE_0032), // gloves -> Accessories
            // Hair / facial hair / brows (Slot::Hair — excluded in Clothing Only mode)
            (0x7001, 0x864B_03AE), // hair -> Hair
            (0x7002, 0x83BC_550A), // haircolor -> Hair
            (0x7003, 0x44D2_709F), // beard -> Hair
            (0x7004, 0x7C50_AD43), // brows -> Hair
            (0x7005, 0x0242_A48F), // makeupbrows -> Hair
            // Body / pubic / genital hair (Non-Clothing / Body Appearance — slot_for_kind returns None)
            (0x7006, 0x7751_84B7), // chesthair
            (0x7007, 0x8C8F_5410), // genitalhair
            (0x7008, 0xCEAA_17C8), // genitalhaircolor
            (0x7009, 0xA228_CC57), // bodyhair
            (0x700A, 0x13CF_4B00), // armpithair
            (0x700B, 0x904B_B7CE), // leghair
            // Non-clothing identity & overlays (slot_for_kind returns None)
            (0x8001, 0x378A_D10C), // heads
            (0x8002, 0x2B7F_9BC8), // skintone
            (0x8003, 0x0458_B227), // skinlayer
            (0x8004, 0x3817_131D), // bodyuppers
            (0x8005, 0x4492_5BFD), // bodylowers
            (0x8006, 0x0FB7_213C), // bodyshapemuscle
            (0x8007, 0x9F7C_E58F), // makeuplipstick
            (0x8008, 0x424F_80A0), // makeupeyeliner
            (0x8009, 0x0D1F_1B4D), // tattoobackfull
            (0x800A, 0x089B_9D09), // tattooarmsleevert
            (0x800B, 0x9D7F_C81C), // tattoofacefull
            (0x800C, 0xF8BB_65BE), // armortorso
        ];
        let mut map = BTreeMap::new();
        for &(piece_hash, kind_hash) in pieces {
            if let Some(slot) = slot_for_kind(kind_hash) {
                map.insert(piece_hash, slot);
            }
        }
        map
    }

    #[test]
    fn clothing_only_classification_filters_hair_skin_body_makeup_tattoos() {
        let catalog = sample_catalog();

        // Clothing slots are preserved
        for hash in [
            0x1001, 0x1002, // Hats
            0x2001, 0x2002, 0x2003, 0x2004, 0x2005, // Tops/Jackets/Coats/Vests
            0x3001, 0x3002, // Pants/Shorts
            0x4001, 0x4002, // Underwear/Socks
            0x5001, 0x5002, // Shoes/Boots
            0x6001, 0x6002, 0x6003, // Accessories
        ] {
            assert!(is_clothing_item(&catalog, hash), "expected 0x{hash:x} to be clothing");
        }

        // Head hair, beard, brows are Slot::Hair (excluded in Clothing Only)
        for hash in [0x7001, 0x7002, 0x7003, 0x7004, 0x7005] {
            assert_eq!(catalog.get(&hash), Some(&Slot::Hair));
            assert!(!is_clothing_item(&catalog, hash), "expected hair 0x{hash:x} to be excluded");
        }

        // Body / pubic / genital hair are Non-Clothing (None)
        for hash in [0x7006, 0x7007, 0x7008, 0x7009, 0x700A, 0x700B] {
            assert_eq!(catalog.get(&hash), None);
            assert!(!is_clothing_item(&catalog, hash), "expected body/genital hair 0x{hash:x} to be excluded");
        }

        // Head, skin, body, body shape, makeup, tattoos, and body armor are excluded
        for hash in [
            0x8001, 0x8002, 0x8003, 0x8004, 0x8005, 0x8006, 0x8007, 0x8008, 0x8009, 0x800A, 0x800B,
            0x800C,
        ] {
            assert_eq!(catalog.get(&hash), None);
            assert!(!is_clothing_item(&catalog, hash), "expected identity/overlay 0x{hash:x} to be excluded");
        }
    }

    #[test]
    fn full_lock_clothing_only_ignores_hair_skin_tattoo_changes() {
        let catalog = sample_catalog();
        let locked = vec![
            item(0x1001, 0), // hat
            item(0x2001, 1), // tshirt
            item(0x3001, 0), // pants
            item(0x4001, 0), // undies
            item(0x5001, 2), // shoes
            item(0x6001, 0), // shades
            item(0x7001, 0), // old hair
            item(0x7003, 0), // old beard
            item(0x8002, 0), // old skintone
            item(0x8009, 0), // old back tattoo
        ];
        // Player gets a new haircut, trims beard, changes skin/makeup, adds arm tattoo, puts on armor
        let current = vec![
            item(0x1001, 0), // same hat
            item(0x2001, 1), // same tshirt
            item(0x3001, 0), // same pants
            item(0x4001, 0), // same undies
            item(0x5001, 2), // same shoes
            item(0x6001, 0), // same shades
            item(0x7001, 5), // NEW hair variant
            item(0x8002, 3), // NEW skin tone
            item(0x8007, 1), // NEW lipstick
            item(0x800A, 0), // NEW arm sleeve tattoo
            item(0x800C, 0), // NEW body armor
        ];

        assert_eq!(diff_clothing_only(&current, &locked, &catalog), None);
    }

    #[test]
    fn full_lock_clothing_only_restores_only_clothing_when_clothes_drift() {
        let catalog = sample_catalog();
        let locked = vec![
            item(0x2001, 1), // locked tshirt
            item(0x3001, 0), // locked pants
            item(0x5001, 2), // locked shoes
            item(0x7001, 0), // old hair
            item(0x8009, 0), // old back tattoo
        ];
        // Game forced workout tanktop + shorts, while player also has new hair + new arm tattoo
        let current = vec![
            item(0x2003, 0), // forced tanktop
            item(0x3002, 0), // forced shorts
            item(0x5001, 2), // shoes
            item(0x7001, 4), // new hair (must NOT be removed or overwritten)
            item(0x800A, 1), // new arm tattoo (must NOT be removed or overwritten)
        ];

        let (to_remove, to_add) =
            diff_clothing_only(&current, &locked, &catalog).expect("expected clothing drift");
        assert_eq!(to_remove, vec![item(0x2003, 0), item(0x3002, 0), item(0x5001, 2)]);
        assert_eq!(to_add, vec![item(0x2001, 1), item(0x3001, 0), item(0x5001, 2)]);
    }

    #[test]
    fn preset_merge_clothing_only_preserves_current_hair_skin_body_tattoos() {
        let catalog = sample_catalog();
        // Player's current state: new haircut, new beard, current skin/head/body, new tattoos, casual clothes
        let current = vec![
            item(0x2001, 0), // casual tshirt
            item(0x3001, 0), // casual pants
            item(0x5002, 0), // casual boots
            item(0x7001, 9), // CURRENT hair
            item(0x7003, 2), // CURRENT beard
            item(0x8001, 0), // CURRENT head
            item(0x8002, 1), // CURRENT skin tone
            item(0x8004, 0), // CURRENT upper body
            item(0x800A, 3), // CURRENT arm tattoo
        ];
        // Saved Workout preset (captured days ago with old hair, old skin, old tattoo)
        let workout_preset = vec![
            item(0x1001, 2), // workout cap (Hats)
            item(0x2003, 1), // workout tanktop (Shirt)
            item(0x3002, 4), // workout shorts (Pants)
            item(0x4002, 0), // workout socks (Underwear)
            item(0x5001, 0), // workout shoes (Shoes)
            item(0x6002, 1), // workout watch (Accessories)
            item(0x7001, 0), // OLD hair (must be skipped!)
            item(0x8002, 0), // OLD skin tone (must be skipped!)
            item(0x8009, 0), // OLD back tattoo (must be skipped!)
        ];

        let (merged, to_remove, to_add) =
            merge_clothing_only(&current, &workout_preset, &catalog);

        // Only current clothing removed
        assert_eq!(to_remove, vec![item(0x2001, 0), item(0x3001, 0), item(0x5002, 0)]);
        // Only preset clothing added (Hats, Shirt, Pants, Underwear/Socks, Shoes, Accessories)
        assert_eq!(
            to_add,
            vec![
                item(0x1001, 2),
                item(0x2003, 1),
                item(0x3002, 4),
                item(0x4002, 0),
                item(0x5001, 0),
                item(0x6002, 1),
            ]
        );
        // Merged keeps current Hair/Beard/Head/Skin/Body/Tattoo + new Workout clothing
        assert!(merged.contains(&item(0x7001, 9)));
        assert!(merged.contains(&item(0x7003, 2)));
        assert!(merged.contains(&item(0x8001, 0)));
        assert!(merged.contains(&item(0x8002, 1)));
        assert!(merged.contains(&item(0x8004, 0)));
        assert!(merged.contains(&item(0x800A, 3)));
        assert!(merged.contains(&item(0x2003, 1)));
        assert!(merged.contains(&item(0x3002, 4)));
        // Old preset hair/skin/tattoo are NOT in merged
        assert!(!merged.contains(&item(0x7001, 0)));
        assert!(!merged.contains(&item(0x8002, 0)));
        assert!(!merged.contains(&item(0x8009, 0)));
    }

    #[test]
    fn hair_slot_lock_respects_clothing_only_toggle() {
        let mut st = LockState::default();
        st.piece_slots = Some(sample_catalog());
        st.slot_locks[Slot::Hair as usize] = true;
        st.slot_locks[Slot::Shirt as usize] = true;

        // Clothing Only OFF: both Hair and Shirt slot locks are active
        st.clothing_only = false;
        assert_eq!(st.is_item_in_locked_slot(0x7001), Some(Slot::Hair));
        assert_eq!(st.is_item_in_locked_slot(0x2001), Some(Slot::Shirt));

        // Clothing Only ON: Hair slot lock is paused, Shirt slot lock stays active
        st.clothing_only = true;
        assert_eq!(st.is_item_in_locked_slot(0x7001), None);
        assert_eq!(st.is_item_in_locked_slot(0x2001), Some(Slot::Shirt));
    }

    #[test]
    fn clothing_only_active_requires_populated_catalog() {
        let mut st = LockState::default();
        st.clothing_only = true;
        assert!(!st.clothing_only_active());
        st.piece_slots = Some(BTreeMap::new());
        assert!(!st.clothing_only_active());
        st.piece_slots = Some(sample_catalog());
        assert!(st.clothing_only_active());
    }

    #[test]
    fn skirts_and_all_wearable_kinds_are_classified_as_clothing() {
        // Skirts must map to Pants/Bottoms and count as wearable clothing.
        assert_eq!(slot_for_kind(0xA0E3_AB7F), Some(Slot::Pants));
        assert!(Slot::Pants.is_clothing());

        // Other full-body/special wearable clothing kinds must also be classified as clothing.
        for (kind, expected) in [
            (0xE067_789F, Slot::Shirt),       // dress
            (0xAC82_AD6B, Slot::Shirt),       // fullbody
            (0x9088_52AF, Slot::Shirt),       // bodysuit
            (0x596D_BAB8, Slot::Shirt),       // costume
            (0x1FA3_2872, Slot::Shirt),       // swimsuit
            (0x76F0_E272, Slot::Shirt),       // aprons
            (0x5AE6_B7F8, Slot::Shirt),       // other clothes group 1
            (0x8821_AB7C, Slot::Shirt),       // other clothes group 2
            (0x9043_C230, Slot::Shirt),       // other clothes group 3
            (0xB0BE_5649, Slot::Shirt),       // fitted
            (0xD3B8_0D0F, Slot::Shirt),       // specialcase
            (0x005C_3AC7, Slot::Shirt),       // hoodiepresets
            (0x7689_01BC, Slot::Shirt),       // hempresets
            (0xEC4B_0EE5, Slot::Shirt),       // garmentlayerpresets
            (0xEE2D_EA2B, Slot::Shirt),       // collarsizepresets
            (0xF987_293B, Slot::Hats),        // hatpresets
            (0xA445_64F4, Slot::Shoes),       // heelpresets
            (0xD8A1_F180, Slot::Accessories), // glassesposition
        ] {
            let slot = slot_for_kind(kind);
            assert_eq!(slot, Some(expected), "kind 0x{kind:08X} should map to {expected:?}");
            assert!(expected.is_clothing());
        }
    }

    #[test]
    fn npc_cache_indexes_skirts_and_restores_grass_skirt_in_clothing_only_and_slot_lock() {
        let cache = NpcCache::parse(NPC_CACHE_BYTES).expect("built-in NPC cache should parse");
        assert!(!cache.sources.is_empty());
        assert!(!cache.pieces.is_empty());

        // Verify real NPC skirt pieces (including grass skirts) are indexed with a valid set source.
        let skirt_pieces: Vec<NpcPiece> =
            cache.pieces.iter().copied().filter(|p| p.kind == 0xA0E3_AB7F).collect();
        assert!(!skirt_pieces.is_empty(), "expected NPC skirt pieces in built-in cache");

        let grass_skirt = skirt_pieces[0];
        assert!(!grass_skirt.body);
        assert_eq!(slot_for_kind(grass_skirt.kind), Some(Slot::Pants));
        assert!(cache.source_of(grass_skirt.hash).is_some());

        // Simulate startup catalog that did NOT yet contain the dynamically streamed skirt.
        let mut catalog = sample_catalog();
        assert!(!catalog.contains_key(&grass_skirt.hash));

        // Resolving from NpcCache classifies the skirt as Slot::Pants (wearable clothing).
        if let Some(p) = cache.find(grass_skirt.hash) {
            if let Some(slot) = slot_for_kind(p.kind) {
                catalog.insert(grass_skirt.hash, slot);
            }
        }
        assert_eq!(catalog.get(&grass_skirt.hash), Some(&Slot::Pants));
        assert!(is_clothing_item(&catalog, grass_skirt.hash));

        // Jason's locked outfit includes the grass skirt + shirt + hair + tattoo.
        let locked = vec![
            item(0x2001, 0),            // tshirt
            item(grass_skirt.hash, 42), // grass skirt
            item(0x5001, 0),            // shoes
            item(0x7001, 0),            // hair
            item(0x8009, 0),            // tattoo
        ];
        // Forced outfit change strips the grass skirt and puts on default shorts; player also changed hair.
        let current = vec![
            item(0x2001, 0), // tshirt
            item(0x3002, 0), // forced shorts
            item(0x5001, 0), // shoes
            item(0x7001, 7), // new hair
            item(0x8009, 0), // tattoo
        ];

        // 1. Clothing Only mode detects the missing skirt and restores it while keeping new hair.
        assert!(diff_clothing_only(&current, &locked, &catalog).is_some());
        let (merged_clothing, to_remove, to_add) = merge_clothing_only(&current, &locked, &catalog);
        assert!(to_remove.contains(&item(0x3002, 0)));
        assert!(to_add.contains(&item(grass_skirt.hash, 42)));
        assert!(merged_clothing.contains(&item(grass_skirt.hash, 42)));
        assert!(!merged_clothing.contains(&item(0x3002, 0)));
        assert!(merged_clothing.contains(&item(0x7001, 7))); // new hair kept

        // 2. Per-slot Pants/Bottoms lock detects drift in Pants and restores the grass skirt only.
        let mut slot_locks = [false; 7];
        slot_locks[Slot::Pants as usize] = true;
        let (merged_slot, drifted) =
            merge_locked_slots(&current, &locked, &catalog, &slot_locks, true)
                .expect("expected Pants/Bottoms drift when grass skirt was replaced");
        assert_eq!(drifted, "Pants");
        assert!(merged_slot.contains(&item(grass_skirt.hash, 42)));
        assert!(!merged_slot.contains(&item(0x3002, 0)));
        assert!(merged_slot.contains(&item(0x7001, 7)));
    }

    #[derive(Default)]
    struct MemStore(BTreeMap<alloc::string::String, alloc::string::String>);

    impl StateStore for MemStore {
        fn get_str(&self, key: &str) -> Option<alloc::string::String> {
            self.0.get(key).cloned()
        }
        fn get_bool(&self, key: &str) -> Option<bool> {
            match self.0.get(key)?.as_str() {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            }
        }
        fn get_i64(&self, key: &str) -> Option<i64> {
            self.0.get(key)?.parse().ok()
        }
        fn set_str(&mut self, key: &str, value: &str) {
            self.0.insert(alloc::string::String::from(key), alloc::string::String::from(value));
        }
        fn set_bool(&mut self, key: &str, value: bool) {
            self.set_str(key, if value { "true" } else { "false" });
        }
        fn set_i64(&mut self, key: &str, value: i64) {
            self.set_str(key, &format!("{value}"));
        }
        fn remove_key(&mut self, key: &str) {
            self.0.remove(key);
        }
        fn entries_with_prefix(&self, prefix: &str) -> Vec<(alloc::string::String, alloc::string::String)> {
            self.0
                .iter()
                .filter_map(|(k, v)| Some((alloc::string::String::from(k.strip_prefix(prefix)?), v.clone())))
                .collect()
        }
    }

    #[test]
    fn clear_heat_on_swap_persistence_and_trigger_logic() {
        // Default is Off (false)
        let mut st = LockState::default();
        assert!(!st.clear_heat_on_swap);

        // Off: does not clear heat even when wanted > 0 and outfit changed
        assert_eq!(st.heat_clear_decision(true, 3, 1_000), HeatClearDecision::NoOp);

        // Persist On -> reload into fresh LockState
        let mut store = MemStore::default();
        st.clear_heat_on_swap = true;
        st.save_to(&mut store);
        assert_eq!(store.get_bool(KEY_CLEAR_HEAT_ON_SWAP), Some(true));

        let mut reloaded = LockState::default();
        reloaded.load_from(&store);
        assert!(reloaded.clear_heat_on_swap);

        // On + wanted == 0 -> no-op
        assert_eq!(reloaded.heat_clear_decision(true, 0, 5_000), HeatClearDecision::NoOp);

        // On + outfit did not change (e.g. Restore Locked Outfit Now while already wearing it) -> no-op
        assert_eq!(reloaded.heat_clear_decision(false, 2, 5_000), HeatClearDecision::NoOp);

        // On + outfit changed + wanted > 0 -> clears heat & notifies
        assert_eq!(reloaded.heat_clear_decision(true, 2, 5_000), HeatClearDecision::ClearAndNotify);
        reloaded.record_heat_cleared(5_000);

        // Within cooldown window -> still clears heat, but silently (no toast spam)
        assert_eq!(
            reloaded.heat_clear_decision(true, 1, 5_000 + HEAT_CLEAR_COOLDOWN_MS - 1),
            HeatClearDecision::ClearSilent
        );

        // After cooldown window -> clears heat & notifies again
        assert_eq!(
            reloaded.heat_clear_decision(true, 4, 5_000 + HEAT_CLEAR_COOLDOWN_MS),
            HeatClearDecision::ClearAndNotify
        );

        // Persist Off -> reload confirms Off
        reloaded.clear_heat_on_swap = false;
        reloaded.save_to(&mut store);
        assert_eq!(store.get_bool(KEY_CLEAR_HEAT_ON_SWAP), Some(false));
        let mut reloaded_off = LockState::default();
        reloaded_off.clear_heat_on_swap = true;
        reloaded_off.load_from(&store);
        assert!(!reloaded_off.clear_heat_on_swap);
        assert_eq!(reloaded_off.heat_clear_decision(true, 5, 20_000), HeatClearDecision::NoOp);
    }

    #[test]
    fn all_body_and_genital_hair_kinds_are_non_clothing_and_preserved_on_restore() {
        let all_body_hair_kinds: &[(u32, u32)] = &[
            (0x9001, 0x8C8F_5410), // genitalhair
            (0x9002, 0xCEAA_17C8), // genitalhaircolor
            (0x9003, 0xA228_CC57), // bodyhair
            (0x9004, 0x1A6F_9D53), // bodyhaircolor
            (0x9005, 0x7751_84B7), // chesthair
            (0x9006, 0xC551_E613), // chesthaircolor
            (0x9007, 0x13CF_4B00), // armpithair
            (0x9008, 0x6F31_50CE), // armpithaircolor
            (0x9009, 0x904B_B7CE), // leghair
            (0x900A, 0x926F_8865), // leghaircolor
        ];

        let catalog = sample_catalog();
        let mut body_hair_kinds = BTreeMap::new();
        for &(piece_hash, kind_hash) in all_body_hair_kinds {
            assert!(is_body_hair_kind(kind_hash), "expected kind 0x{kind_hash:08X} to be body hair");
            assert_eq!(
                slot_for_kind(kind_hash),
                None,
                "body/genital hair kind 0x{kind_hash:08X} must be Non-Clothing (None)"
            );
            assert!(
                !is_clothing_item(&catalog, piece_hash),
                "body/genital hair piece 0x{piece_hash:x} must not be classified as clothing"
            );
            body_hair_kinds.insert(piece_hash, kind_hash);
        }

        // Snapshot taken while clothed (missing genitalhair, genitalhaircolor, chesthair, leghair)
        let locked_snapshot = vec![
            item(0x2001, 1), // locked tshirt
            item(0x3001, 0), // locked pants
            item(0x4001, 0), // locked undies
            item(0x5001, 2), // locked shoes
            item(0x7001, 0), // head hair
        ];
        // Live ped has forced workout shorts + tanktop AND has genital hair, color, chest hair, leg hair
        let live_ped = vec![
            item(0x2003, 0), // forced tanktop
            item(0x3002, 0), // forced shorts
            item(0x4001, 0), // undies
            item(0x5001, 2), // shoes
            item(0x7001, 3), // current head hair
            item(0x9001, 2), // genitalhair
            item(0x9002, 5), // genitalhaircolor
            item(0x9005, 1), // chesthair
            item(0x9009, 4), // leghair
        ];

        // 1. Clothing Only restore preserves all live body/genital hair
        assert!(diff_clothing_only(&live_ped, &locked_snapshot, &catalog).is_some());
        let (merged_clothing, to_remove, to_add) =
            merge_clothing_only(&live_ped, &locked_snapshot, &catalog);
        assert!(to_remove.contains(&item(0x2003, 0)));
        assert!(to_remove.contains(&item(0x3002, 0)));
        assert!(!to_remove.contains(&item(0x9001, 2)));
        assert!(!to_remove.contains(&item(0x9002, 5)));
        assert!(to_add.contains(&item(0x2001, 1)));
        assert!(to_add.contains(&item(0x3001, 0)));
        for expected in [item(0x9001, 2), item(0x9002, 5), item(0x9005, 1), item(0x9009, 4)] {
            assert!(
                merged_clothing.contains(&expected),
                "Clothing Only restore must preserve {expected:?}"
            );
        }

        // 2. Full Lock / Restore Now preserves live genital/body hair missing from snapshot
        let none = KeptMemory::new();
        let full_target = keep_live_kinds(&live_ped, &locked_snapshot, &body_hair_kinds, &none);
        for expected in [
            item(0x2001, 1),
            item(0x3001, 0),
            item(0x9001, 2),
            item(0x9002, 5),
            item(0x9005, 1),
            item(0x9009, 4),
        ] {
            assert!(
                full_target.contains(&expected),
                "Full Lock restore must preserve {expected:?}"
            );
        }

        // 3. Full Lock does NOT trigger false drift when only live genital hair is added on top of snapshot
        let clothed_with_genital_hair = vec![
            item(0x2001, 1),
            item(0x3001, 0),
            item(0x4001, 0),
            item(0x5001, 2),
            item(0x7001, 0),
            item(0x9001, 2),
            item(0x9002, 5),
        ];
        let effective =
            keep_live_kinds(&clothed_with_genital_hair, &locked_snapshot, &body_hair_kinds, &none);
        assert_eq!(effective, clothed_with_genital_hair);

        // 4. If the snapshot ALREADY contains a genitalhair piece and the player later picked another
        //    one (e.g. in the Appearance Menu), the live choice wins and the kind isn't duplicated.
        //    (0.4.4 kept the snapshot's piece here, so auto-restore reverted the choice.)
        let snapshot_with_genital = vec![
            item(0x2001, 1),
            item(0x9001, 7), // snapshot genitalhair style
        ];
        let mut alt_body_hair_kinds = body_hair_kinds.clone();
        alt_body_hair_kinds.insert(0x90FF, 0x8C8F_5410); // alternate genitalhair piece hash
        let live_with_alt_genital = vec![
            item(0x2001, 1),
            item(0x90FF, 1), // different genitalhair piece
            item(0x9002, 5), // genitalhaircolor (missing from snapshot)
        ];
        let merged_no_dup =
            keep_live_kinds(&live_with_alt_genital, &snapshot_with_genital, &alt_body_hair_kinds, &none);
        assert!(!merged_no_dup.contains(&item(0x9001, 7)));
        assert!(merged_no_dup.contains(&item(0x90FF, 1)));
        assert!(merged_no_dup.contains(&item(0x9002, 5)));
        let mut live_sorted = live_with_alt_genital.clone();
        live_sorted.sort_unstable_by_key(|i| (i.hash, i.variant));
        assert_eq!(merged_no_dup, live_sorted);
        // Same piece, other style chosen live: the live style wins.
        let live_restyled = vec![item(0x2001, 1), item(0x9001, 3)];
        assert_eq!(
            keep_live_kinds(&live_restyled, &snapshot_with_genital, &alt_body_hair_kinds, &none),
            live_restyled
        );

        // 5. Per-slot lock (even with Hair + Pants + Underwear locked) never strips genital/body hair
        let mut slot_locks = [false; 7];
        slot_locks[Slot::Hair as usize] = true;
        slot_locks[Slot::Pants as usize] = true;
        slot_locks[Slot::Underwear as usize] = true;
        let (merged_slots, _) =
            merge_locked_slots(&live_ped, &locked_snapshot, &catalog, &slot_locks, false)
                .expect("expected drift in Pants/Hair");
        for expected in [item(0x9001, 2), item(0x9002, 5), item(0x9005, 1), item(0x9009, 4)] {
            assert!(
                merged_slots.contains(&expected),
                "Per-slot restore must preserve {expected:?}"
            );
        }
    }

    fn kept_catalog() -> BTreeMap<u32, u32> {
        let mut kept = BTreeMap::new();
        kept.insert(0x9001, 0x8C8F_5410); // genitalhair
        kept.insert(0x9002, 0xCEAA_17C8); // genitalhaircolor
        kept.insert(0xA001, 0xCC22_98F7); // earlobe earrings
        kept.insert(0xA002, 0x1B2A_E76C); // piercings
        kept.insert(0xA003, 0x3F69_BB8E); // upper ear
        kept
    }

    #[test]
    fn earrings_and_piercings_are_kept_not_accessories() {
        for kind in [
            0x1B2A_E76C, 0x8009_30D2, 0xCC22_98F7, 0x3F69_BB8E, 0x93D0_787E, 0x0F32_7CC6, 0xDF1E_409B,
            0x5C24_26FA, 0xC003_799B,
        ] {
            assert!(is_live_kept_kind(kind), "piercing kind 0x{kind:08X} must be live-kept");
            assert_eq!(slot_for_kind(kind), None, "piercing kind 0x{kind:08X} must not be Accessories");
        }
        // Other jewelry stays in Accessories.
        for kind in [0x284F_1925, 0x7939_AA29, 0x7FE8_4E9E, 0xE42F_A6F7] {
            assert_eq!(slot_for_kind(kind), Some(Slot::Accessories));
        }

        let kept = kept_catalog();
        let none = KeptMemory::new();
        let catalog = sample_catalog();
        // Snapshot / preset saved before the earrings were put on.
        let snapshot = vec![item(0x2001, 1), item(0x3001, 0), item(0x6001, 0)];
        let live = vec![item(0x2003, 0), item(0x3002, 0), item(0x6001, 0), item(0xA001, 2), item(0xA003, 1)];
        // Full lock keeps them.
        let full = keep_live_kinds(&live, &snapshot, &kept, &none);
        assert!(full.contains(&item(0xA001, 2)) && full.contains(&item(0xA003, 1)));
        assert!(full.contains(&item(0x2001, 1)) && !full.contains(&item(0x2003, 0)));
        // Clothing Only keeps them (no longer Accessories clothing).
        let (merged, removed, _) = merge_clothing_only(&live, &snapshot, &catalog);
        assert!(!removed.contains(&item(0xA001, 2)));
        assert!(keep_live_kinds(&live, &merged, &kept, &none).contains(&item(0xA001, 2)));
        // Accessories slot lock keeps them.
        let mut locks = [false; 7];
        locks[Slot::Accessories as usize] = true;
        let live_acc = vec![item(0x6002, 0), item(0xA001, 2)];
        let (slot_merge, _) = merge_locked_slots(&live_acc, &snapshot, &catalog, &locks, false).unwrap();
        assert!(slot_merge.contains(&item(0xA001, 2)));
    }

    #[test]
    fn forced_strip_is_undone_but_deliberate_removal_is_respected() {
        let kept = kept_catalog();
        let model = Model::from_hash(0x1234);
        let mut t = KeptTracker::default();
        let dressed = vec![item(0x2001, 1), item(0x3001, 0), item(0x9001, 4), item(0xA001, 2)];
        t.observe(model, &dressed, &kept);

        // Forced workout outfit: clothes change and earrings + genital hair vanish in the same tick.
        let forced = vec![item(0x2003, 0), item(0x3002, 0)];
        t.observe(model, &forced, &kept);
        let mem = t.memory_for(model);
        let snapshot = vec![item(0x2001, 1), item(0x3001, 0)]; // saved without them
        let target = keep_live_kinds(&forced, &snapshot, &kept, &mem);
        assert_eq!(target, vec![item(0x2001, 1), item(0x3001, 0), item(0x9001, 4), item(0xA001, 2)]);
        // Still remembered on later ticks with the same forced clothes (e.g. a long shower).
        t.observe(model, &forced, &kept);
        assert_eq!(keep_live_kinds(&forced, &snapshot, &kept, &t.memory_for(model)), target);

        // Player takes the earrings off (clothes unchanged): not put back, even if the snapshot has them.
        let mut t2 = KeptTracker::default();
        t2.observe(model, &dressed, &kept);
        let no_earrings = vec![item(0x2001, 1), item(0x3001, 0), item(0x9001, 4)];
        t2.observe(model, &no_earrings, &kept);
        let snap_with = vec![item(0x2001, 1), item(0x3001, 0), item(0xA001, 2)];
        assert_eq!(keep_live_kinds(&no_earrings, &snap_with, &kept, &t2.memory_for(model)), no_earrings);

        // Another model: memory doesn't leak.
        assert!(t.memory_for(Model::from_hash(0x9999)).is_empty());
    }

    #[test]
    fn presets_are_per_character_and_legacy_ones_migrate_to_their_owner() {
        let jason_head = 0xB001;
        let lucia_head = 0xB002;
        let mut st = LockState::default();
        st.piece_slots = Some(sample_catalog());
        st.npc_cache = Some(NpcCache::default());
        st.identity_pieces.insert(jason_head);
        st.identity_pieces.insert(lucia_head);
        for h in [jason_head, lucia_head, 0x2001, 0x2002, 0x3001] {
            st.known_non_clothing.insert(h);
        }

        // Pre-0.4.5 store: shared presets, Home made on Jason, Workout on Lucia, Outside unknown.
        let mut store = MemStore::default();
        store.set_str("outfit_lock.preset.home", &encode_items(&[item(jason_head, 0), item(0x2001, 1)]));
        store.set_str("outfit_lock.preset.workout", &encode_items(&[item(lucia_head, 0), item(0x2002, 0)]));
        store.set_str("outfit_lock.preset.outside", &encode_items(&[item(0x3001, 0)]));
        st.load_from(&store);
        assert_eq!(st.legacy_count(), 3);

        // Playing Jason: only his Home moves.
        let jason_live = vec![item(jason_head, 0), item(0x2002, 0)];
        assert_eq!(st.migrate_legacy(Character::Jason, &jason_live), 1);
        assert_eq!(st.preset(Character::Jason, PresetKind::Home).len(), 2);
        assert!(st.preset(Character::Jason, PresetKind::Workout).is_empty());
        assert!(st.preset(Character::Lucia, PresetKind::Home).is_empty());

        // Switch to Lucia: her Workout moves.
        let lucia_live = vec![item(lucia_head, 0)];
        assert_eq!(st.migrate_legacy(Character::Lucia, &lucia_live), 1);
        assert_eq!(st.preset(Character::Lucia, PresetKind::Workout).len(), 2);
        assert_eq!(st.legacy_count(), 1); // Outside can't be told apart

        // Claim the rest for Lucia.
        assert_eq!(st.claim_legacy(Character::Lucia), (1, 0));
        assert_eq!(st.legacy_count(), 0);

        // Round-trip through the store: legacy keys gone, per-character keys present.
        st.save_to(&mut store);
        assert!(store.get_str("outfit_lock.preset.home").is_none());
        assert!(store.get_str("outfit_lock.preset.jason.home").is_some());
        assert!(store.get_str("outfit_lock.preset.lucia.workout").is_some());
        assert!(store.get_str("outfit_lock.preset.lucia.outside").is_some());
        let mut reloaded = LockState::default();
        reloaded.load_from(&store);
        assert_eq!(reloaded.legacy_count(), 0);
        assert_eq!(reloaded.preset(Character::Jason, PresetKind::Home), st.preset(Character::Jason, PresetKind::Home));
        assert!(reloaded.preset(Character::Jason, PresetKind::Outside).is_empty());

        // Other player models get their own set.
        let other = Character::of(Model::from_hash(0xDEAD_BEEF));
        assert_eq!(Character::from_key(&other.key()), Some(other));
        assert_eq!(Character::of(LEAD_MAN), Character::Jason);
        assert_eq!(Character::of(LEAD_WOMAN), Character::Lucia);
    }
}
