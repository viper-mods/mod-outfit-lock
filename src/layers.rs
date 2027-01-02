//! Outfit Layers (formerly Better Outfit Layers): free clothing layering. Wear jackets over
//! dresses, socks with slippers/sandals, several tops (shirt + overshirt / hoodie / jacket), hats
//! with masks / hoods / eyewear, and stacked belts, drop leg pouches, holsters, bags and gear,
//! without the game's wardrobe (or the Appearance Menu) stripping the piece you already wear.
//!
//! - **Free Layering Mode**: when equipping a piece strips a conflicting layer, the displaced
//!   piece is put back on top.
//! - **Base Layer Pinning**: pin the current outfit, arm **Merge Next Equipped Item Onto Base**,
//!   and the next piece you equip is merged onto it.
//! - **Browse & Layer Piece**: layer any loaded piece on top of the outfit (or take a worn one off).
//! - **Undo Last Layer** (16 steps). Settings and the pinned base are saved.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use viper::appearance::Item;
use viper::menu::{Event, Menu, Page, Row};
use viper::{Game, Model, Result};

use crate::shared::{self, CatalogPiece, Core, Keeper};
use crate::{switched, App, TR};

pub const MAIN: u32 = 20;
const BROWSE_CATS: u32 = 21;
const BROWSE_ITEMS: u32 = 22;

pub const ROW_ENABLED: usize = 0;
const ROW_FREE_LAYERING: usize = 1;
const ROW_PIN_BASE: usize = 2;
const ROW_MERGE_NEXT: usize = 3;
const ROW_RULE_SOCKS_FOOTWEAR: usize = 4;
const ROW_RULE_OUTERWEAR_DRESS: usize = 5;
const ROW_RULE_MULTI_TOPS: usize = 6;
const ROW_RULE_HATS_FACEWEAR: usize = 7;
const ROW_RULE_GEAR_BELTS: usize = 8;
const ROW_BROWSE_PIECE: usize = 9;
const ROW_UNDO: usize = 10;
const ROW_CLEAR_PIN: usize = 11;
const ROW_NOTIFY: usize = 12;

const COOLDOWN_TICKS: u8 = 4; // ~1.6s grace window after applying a merged outfit
const MAX_UNDO: usize = 16;
/// A gap this long between two ticks (part off, cutscene, paused game) means the last outfit seen
/// is stale: the next tick takes the current one as the baseline instead of comparing.
const STALE_MS: u64 = 3_000;

// Full-outfit swap threshold: if at least this many clothing items were both removed and added
// simultaneously in a single tick (e.g. equipping a whole ready-made outfit or story swap), do not
// fight it with Free Layering.
const FULL_SWAP_THRESHOLD: usize = 4;

// =================================================================================================
// Clothing Layer Classification & Pure Layer-Merge Engine
// =================================================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(usize)]
enum LayerKind {
    Outerwear = 0,
    Top = 1,
    Dress = 2,
    Bottom = 3,
    Socks = 4,
    Footwear = 5,
    Hat = 6,
    Facewear = 7,
    Underwear = 8,
    GearBelt = 9,
    Accessory = 10,
}

impl LayerKind {
    const BROWSE_CATS: [LayerKind; 9] = [
        LayerKind::Outerwear,
        LayerKind::Top,
        LayerKind::Dress,
        LayerKind::Socks,
        LayerKind::Footwear,
        LayerKind::Hat,
        LayerKind::Facewear,
        LayerKind::GearBelt,
        LayerKind::Accessory,
    ];

    /// The category's name, in the player's language.
    fn label(self) -> String {
        TR.t(match self {
            LayerKind::Outerwear => "layers.cat.outerwear",
            LayerKind::Top => "layers.cat.tops",
            LayerKind::Dress => "layers.cat.dresses",
            LayerKind::Bottom => "layers.cat.bottoms",
            LayerKind::Socks => "layers.cat.socks",
            LayerKind::Footwear => "layers.cat.footwear",
            LayerKind::Hat => "layers.cat.hats",
            LayerKind::Facewear => "layers.cat.facewear",
            LayerKind::Underwear => "layers.cat.underwear",
            LayerKind::GearBelt => "layers.cat.gear",
            LayerKind::Accessory => "layers.cat.accessories",
        })
    }
}

/// Maps a verified GTA VI wardrobe piece `kind` hash to its clothing `LayerKind`.
/// Hair, head, face, skin, body shape, makeup, tattoos, and body armor intentionally return `None`
/// so character identity changes are never treated as clothing layer conflicts.
fn layer_kind_for_hash(kind: u32) -> Option<LayerKind> {
    match kind {
        // Jackets / Outerwear
        0xB82D_0DBA // jackets
        | 0xAC64_1C9A // gilets
        | 0x485E_E834 // vests
        | 0xE06D_30CE // coats
        | 0xD26C_92CC // cape
        => Some(LayerKind::Outerwear),

        // Tops / Shirts / Hoodies / Sweatshirts
        0xB717_4333 // tshirts
        | 0xC2F6_269A // tshirt
        | 0x3F50_F104 // tanktops
        | 0x1B3E_549C // shirts
        | 0x690F_FEE0 // sweatshirts
        | 0x70D4_BE6A // hoodies
        | 0x96B7_9275 // bodice
        | 0x3459_6CE1 // basetops
        | 0x76F0_E272 // aprons
        | 0x5AE6_B7F8 // other clothes group 1
        | 0x8821_AB7C // other clothes group 2
        | 0x9043_C230 // other clothes group 3
        | 0xB0BE_5649 // fitted
        => Some(LayerKind::Top),

        // Dresses / Full Body
        0xE067_789F // dress
        | 0xAC82_AD6B // fullbody
        | 0x9088_52AF // bodysuit
        | 0x596D_BAB8 // costume
        | 0x1FA3_2872 // swimsuit
        => Some(LayerKind::Dress),

        // Bottoms
        0x1D4C_528A // pants
        | 0x9173_11A8 // shorts
        | 0xA0E3_AB7F // skirts
        | 0x4E34_7DC1 // basebottoms
        => Some(LayerKind::Bottom),

        // Socks
        0x7B42_0F92 // socks
        => Some(LayerKind::Socks),

        // Footwear (shoes, slippers, sandals, boots)
        0xD7C6_BADD // shoes
        | 0x777E_C6EF // boots
        => Some(LayerKind::Footwear),

        // Hats / Headwear
        0x9925_C067 // hats
        | 0x119F_1244 // helmets
        | 0xB8F8_D0AE // bandanas
        | 0x50FA_3613 // wigs
        | 0xBCC9_A791 // headphones
        => Some(LayerKind::Hat),

        // Masks / Eyewear / Face wraps
        0x7505_EF42 // masks
        | 0xBF71_8B3A // wraps
        | 0xD49A_5421 // shades
        | 0xAA76_2282 // specs
        | 0x7A4C_DFC3 // goggles
        => Some(LayerKind::Facewear),

        // Underwear
        0x768B_C00A // undies
        | 0xA997_270C // bras
        | 0xB26E_035D // lingerie
        => Some(LayerKind::Underwear),

        // Gear, Belts, Drop Leg Pouches, Holsters, Bags & Tactical Attachments
        0x2BBA_24D3 // beltbuckles (Belts / Buckles)
        | 0xCB93_90D3 // beltattachments (Belts / Attachments — belts, drop leg pouches, utility pouches)
        | 0xE193_801E // holstersleg (Gear / Holsters / Leg)
        | 0x9BD3_32FB // holstersshoulder (Gear / Holsters / Shoulder)
        | 0xBC87_A0F7 // slings (Gear / Slings)
        | 0xE6D5_B700 // gunstraps (Gear / Gun straps)
        | 0xA478_703E // lights (Gear / Lights)
        | 0x2558_4DB6 // camera (Gear / Cameras)
        | 0xA0D2_7180 // backpacks (Bags / Backpacks)
        | 0x9EE0_C21A // loot_bag (Bags / Loot bags)
        | 0x5138_5A91 // loot_parachute (Bags / Parachutes)
        | 0x36F7_8B53 // bagstraps (Bags / Straps)
        | 0x877A_2CF7 // suspenders (Extras / Suspenders)
        | 0x3F7F_3587 // badges (Extras / Badges)
        | 0x5374_A87E // patches (Extras / Patches)
        | 0xF833_735A // pins (Extras / Pins)
        | 0xF964_BFB7 // tags (Extras / Tags)
        | 0xB448_9362 // tapes (Extras / Tapes)
        | 0xA618_C5C9 // medical (Extras / Medical)
        => Some(LayerKind::GearBelt),

        // Jewelry & Accessories
        0xEABE_0032 // gloves
        | 0x7FE8_4E9E // watches
        | 0xE42F_A6F7 // bracelets
        | 0x192E_2C0B // braceletleft
        | 0x284F_1925 // necklaces
        | 0x7939_AA29 // rings
        | 0x1B2A_E76C // piercings
        | 0x8009_30D2 // bodypiercings
        | 0xCC22_98F7 // piercinginvearlobes
        | 0x30A1_9102 // bodychains
        | 0xC612_EE21 // anklets
        | 0x5FC2_9285 // neckwear
        => Some(LayerKind::Accessory),

        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LayerRules {
    free_layering: bool,
    socks_with_footwear: bool,
    outerwear_with_dresses: bool,
    multi_tops: bool,
    hats_with_facewear: bool,
    gear_and_belts: bool,
    notify_on_merge: bool,
}

impl Default for LayerRules {
    fn default() -> Self {
        Self {
            free_layering: true,
            socks_with_footwear: true,
            outerwear_with_dresses: true,
            multi_tops: true,
            hats_with_facewear: true,
            gear_and_belts: true,
            notify_on_merge: true,
        }
    }
}

/// Returns `true` when equipping a piece of kind `added` displaced a piece of kind `removed`
/// and the user's active `LayerRules` say both layers should be kept together.
fn should_preserve_pair(rules: &LayerRules, removed: LayerKind, added: LayerKind) -> bool {
    use LayerKind::*;
    match (removed, added) {
        // Socks + Slippers / Sandals / Shoes / Boots
        (Socks, Footwear) | (Footwear, Socks) => rules.socks_with_footwear,
        // Jackets / Outerwear + Dresses / Full Body
        (Dress, Outerwear) | (Outerwear, Dress) => rules.outerwear_with_dresses,
        // Multi-Tops: Shirt + Overshirt / Hoodie / Jacket / Dress
        (Top, Top) | (Top, Outerwear) | (Outerwear, Top) | (Top, Dress) | (Dress, Top) => rules.multi_tops,
        // Hats + Masks / Hoods / Eyewear (also covers hoodies stripping hats or masks)
        (Hat, Facewear)
        | (Facewear, Hat)
        | (Hat, Top)
        | (Facewear, Top)
        | (Hat, Outerwear)
        | (Facewear, Outerwear)
        | (Facewear, Facewear) => rules.hats_with_facewear,
        // Gear, Belts, Drop Leg Pouches, Holsters, Bags & Tactical Attachments:
        // Allow stacking multiple pieces from Belts / Attachments / Gear (e.g. Belt + Drop Leg
        // Pouch + Leg Holster + Backpack) and prevent clothing swaps from stripping worn gear.
        (GearBelt, GearBelt)
        | (GearBelt, Outerwear)
        | (GearBelt, Top)
        | (GearBelt, Dress)
        | (GearBelt, Bottom)
        | (Bottom, GearBelt)
        | (GearBelt, Accessory)
        | (Accessory, GearBelt) => rules.gear_and_belts,
        _ => false,
    }
}

/// Deduplicates `items` by `hash` (preserving the last occurrence so newer variants win)
/// and returns a canonically sorted `Vec<Item>`.
pub fn normalize_items(items: &[Item]) -> Vec<Item> {
    let mut by_hash: BTreeMap<u32, u32> = BTreeMap::new();
    for &it in items {
        by_hash.insert(it.hash, it.variant);
    }
    by_hash.into_iter().map(|(hash, variant)| Item { hash, variant }).collect()
}

/// Adds `extra` items directly ON TOP of `base` without stripping any existing pieces.
/// If an item with the same `hash` already exists in `base`, its variant is updated to the new one.
fn merge_items_additive(base: &[Item], extra: &[Item]) -> Vec<Item> {
    let mut by_hash: BTreeMap<u32, u32> = BTreeMap::new();
    for &it in base {
        by_hash.insert(it.hash, it.variant);
    }
    for &it in extra {
        by_hash.insert(it.hash, it.variant);
    }
    by_hash.into_iter().map(|(hash, variant)| Item { hash, variant }).collect()
}

/// Removes `hash` from `base`, returning the remaining sorted items.
fn remove_item_hash(base: &[Item], hash: u32) -> Vec<Item> {
    let mut out: Vec<Item> = base.iter().copied().filter(|i| i.hash != hash).collect();
    out.sort_unstable_by_key(|i| (i.hash, i.variant));
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MergeOutcome {
    merged: Vec<Item>,
    preserved_count: usize,
    reason: &'static str,
}

/// Given the player's previous worn items `prev` and current worn items `cur`, computes whether
/// GTA VI's conflict resolver displaced any pieces that should be re-merged under `rules`.
///
/// Returns `None` when:
/// - `rules.free_layering` is `false`
/// - nothing new was added (e.g. the player intentionally removed a piece)
/// - a full outfit swap occurred (`>= FULL_SWAP_THRESHOLD` clothing items both added and removed)
/// - no displaced pieces matched an enabled rule
fn compute_free_layer_merge(
    prev: &[Item],
    cur: &[Item],
    piece_kinds: &BTreeMap<u32, LayerKind>,
    rules: &LayerRules,
) -> Option<MergeOutcome> {
    if !rules.free_layering || prev.is_empty() || cur.is_empty() {
        return None;
    }

    let prev_hashes: BTreeSet<u32> = prev.iter().map(|i| i.hash).collect();
    let cur_hashes: BTreeSet<u32> = cur.iter().map(|i| i.hash).collect();

    let added: Vec<Item> = cur.iter().copied().filter(|i| !prev_hashes.contains(&i.hash)).collect();
    let removed: Vec<Item> = prev.iter().copied().filter(|i| !cur_hashes.contains(&i.hash)).collect();

    if added.is_empty() || removed.is_empty() {
        return None;
    }

    // Do not fight full-outfit swaps (story changes, ready-made outfits).
    let added_clothing = added.iter().filter(|i| piece_kinds.contains_key(&i.hash)).count();
    let removed_clothing = removed.iter().filter(|i| piece_kinds.contains_key(&i.hash)).count();
    if added_clothing >= FULL_SWAP_THRESHOLD && removed_clothing >= FULL_SWAP_THRESHOLD {
        return None;
    }

    let added_kinds: Vec<LayerKind> = added.iter().filter_map(|i| piece_kinds.get(&i.hash).copied()).collect();
    if added_kinds.is_empty() {
        return None;
    }

    let mut to_restore: Vec<Item> = Vec::new();
    let mut first_reason: &'static str = "layered piece";
    for rem in removed {
        let Some(&rem_kind) = piece_kinds.get(&rem.hash) else { continue };
        if let Some(&hit_add) = added_kinds.iter().find(|&&ak| should_preserve_pair(rules, rem_kind, ak)) {
            if to_restore.is_empty() {
                first_reason = match (rem_kind, hit_add) {
                    (LayerKind::Socks, LayerKind::Footwear) | (LayerKind::Footwear, LayerKind::Socks) => "Socks + Footwear",
                    (LayerKind::Dress, LayerKind::Outerwear) | (LayerKind::Outerwear, LayerKind::Dress) => "Jacket + Dress",
                    (LayerKind::Top, LayerKind::Top)
                    | (LayerKind::Top, LayerKind::Outerwear)
                    | (LayerKind::Outerwear, LayerKind::Top)
                    | (LayerKind::Top, LayerKind::Dress)
                    | (LayerKind::Dress, LayerKind::Top) => "Multi-Tops",
                    (LayerKind::GearBelt, _) | (_, LayerKind::GearBelt) => "Gear & Belts",
                    _ => "Hat + Mask/Eyewear",
                };
            }
            to_restore.push(rem);
        }
    }

    if to_restore.is_empty() {
        return None;
    }

    let preserved_count = to_restore.len();
    // Keep all current items (with current variants) and add back displaced items.
    let merged = merge_items_additive(&to_restore, cur);
    Some(MergeOutcome {
        merged,
        preserved_count,
        reason: first_reason,
    })
}

/// When "Merge Next Equipped Item Onto Base" is armed and the player equips new item(s) (`cur`
/// differs from `prev` with at least one newly added hash), merges those newly added item(s)
/// directly ON TOP of `pinned_base` without stripping anything from `pinned_base`.
fn compute_pinned_merge(pinned_base: &[Item], prev: &[Item], cur: &[Item]) -> Option<(Vec<Item>, usize)> {
    if pinned_base.is_empty() || cur.is_empty() {
        return None;
    }
    let prev_hashes: BTreeSet<u32> = prev.iter().map(|i| i.hash).collect();
    let added: Vec<Item> = cur.iter().copied().filter(|i| !prev_hashes.contains(&i.hash)).collect();
    if added.is_empty() {
        return None;
    }
    let merged = merge_items_additive(pinned_base, &added);
    Some((merged, added.len()))
}

// =================================================================================================
// Undo Stack & Persistence Encoding
// =================================================================================================

#[derive(Default)]
struct UndoStack {
    entries: Vec<Vec<Item>>,
}

impl UndoStack {
    fn push(&mut self, items: Vec<Item>) {
        if items.is_empty() {
            return;
        }
        let norm = normalize_items(&items);
        if self.entries.last().is_some_and(|last| last == &norm) {
            return;
        }
        if self.entries.len() >= MAX_UNDO {
            self.entries.remove(0);
        }
        self.entries.push(norm);
    }

    fn pop(&mut self) -> Option<Vec<Item>> {
        self.entries.pop()
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    fn clear(&mut self) {
        self.entries.clear();
    }
}

const RULES_V2_BIT: u8 = 1 << 7;

fn encode_rules(r: &LayerRules) -> u8 {
    let mut bits = RULES_V2_BIT;
    if r.free_layering {
        bits |= 1 << 0;
    }
    if r.socks_with_footwear {
        bits |= 1 << 1;
    }
    if r.outerwear_with_dresses {
        bits |= 1 << 2;
    }
    if r.multi_tops {
        bits |= 1 << 3;
    }
    if r.hats_with_facewear {
        bits |= 1 << 4;
    }
    if r.notify_on_merge {
        bits |= 1 << 5;
    }
    if r.gear_and_belts {
        bits |= 1 << 6;
    }
    bits
}

fn decode_rules(bits: u8) -> LayerRules {
    let is_v2 = (bits & RULES_V2_BIT) != 0;
    LayerRules {
        free_layering: (bits & (1 << 0)) != 0,
        socks_with_footwear: (bits & (1 << 1)) != 0,
        outerwear_with_dresses: (bits & (1 << 2)) != 0,
        multi_tops: (bits & (1 << 3)) != 0,
        hats_with_facewear: (bits & (1 << 4)) != 0,
        gear_and_belts: if is_v2 { (bits & (1 << 6)) != 0 } else { true },
        notify_on_merge: (bits & (1 << 5)) != 0,
    }
}

fn decode_items(raw: &str) -> Vec<Item> {
    normalize_items(&shared::decode_items(raw))
}

// =================================================================================================
// Runtime State
// =================================================================================================

pub struct LayerState {
    core: Rc<RefCell<Core>>,
    /// The part is switched on (Outfit Tools menu).
    pub enabled: bool,
    rules: LayerRules,
    pinned_base: Vec<Item>,
    pinned_model: Option<Model>,
    merge_next_onto_pin: bool,
    last_seen: Vec<Item>,
    last_model: Option<Model>,
    /// The last finished apply (of any part) taken as the baseline.
    seen_gen: u64,
    /// When the watcher last looked (see [`STALE_MS`]).
    last_tick_ms: u64,
    undo: UndoStack,
    piece_kinds: BTreeMap<u32, LayerKind>,
    known_non_clothing: BTreeSet<u32>,
    /// How many catalog entries the maps above were built from.
    classified: usize,
    browse_items: Vec<CatalogPiece>,
    cooldown: u8,
}

impl LayerState {
    pub fn new(core: Rc<RefCell<Core>>) -> Self {
        Self {
            core,
            enabled: true,
            rules: LayerRules::default(),
            pinned_base: Vec::new(),
            pinned_model: None,
            merge_next_onto_pin: false,
            last_seen: Vec::new(),
            last_model: None,
            seen_gen: 0,
            last_tick_ms: 0,
            undo: UndoStack::default(),
            piece_kinds: BTreeMap::new(),
            known_non_clothing: BTreeSet::new(),
            classified: 0,
            browse_items: Vec::new(),
            cooldown: 0,
        }
    }

    /// The watcher has work for Outfit Layers.
    pub fn watching(&self) -> bool {
        self.enabled && (self.rules.free_layering || (self.merge_next_onto_pin && !self.pinned_base.is_empty()))
    }

    /// For the root menu.
    pub fn status(&self) -> String {
        TR.t(if !self.enabled {
            "status.off"
        } else if self.merge_next_onto_pin {
            "layers.status.merge_armed"
        } else if self.rules.free_layering {
            "layers.status.free"
        } else {
            "status.on"
        })
    }

    fn save(&self, g: &Game<'_>) {
        let s = g.store();
        let _ = s.set("layers.rules_bits", i64::from(encode_rules(&self.rules)));
        match self.pinned_model {
            Some(m) if !self.pinned_base.is_empty() => {
                let _ = s.set("layers.pinned_model", format!("{:016x}", m.hash()));
                let _ = s.set("layers.pinned_items", shared::encode_items(&self.pinned_base));
            }
            _ => {
                let _ = s.remove("layers.pinned_model");
                let _ = s.remove("layers.pinned_items");
            }
        }
    }

    pub fn load_saved(&mut self, g: &Game<'_>) {
        let s = g.store();
        if let Some(bits) = s.get_i64("layers.rules_bits") {
            self.rules = decode_rules(bits as u8);
        }
        if let (Some(m_hex), Some(items_str)) = (s.get("layers.pinned_model"), s.get("layers.pinned_items")) {
            if let Ok(mh) = u64::from_str_radix(m_hex.trim(), 16) {
                let items = decode_items(&items_str);
                if !items.is_empty() {
                    self.pinned_model = Some(Model::from_hash(mh));
                    self.pinned_base = items;
                }
            }
        }
        let pinned = self.pinned_base.clone();
        self.refresh_piece_kinds_for(&pinned);
        self.keep_sets();
        viper::log!(
            "outfit-layers: loaded settings (on={}, free={}, socks={}, dress_jacket={}, multi_tops={}, hats={}, gear_belts={}, pinned={})",
            self.enabled,
            self.rules.free_layering,
            self.rules.socks_with_footwear,
            self.rules.outerwear_with_dresses,
            self.rules.multi_tops,
            self.rules.hats_with_facewear,
            self.rules.gear_and_belts,
            self.pinned_base.len()
        );
    }

    /// Classifies `items` through the shared catalog (O(1) live `PIECES_GLOBAL` probes only; never
    /// parses the 916 KB `NPC_CACHE` synchronously on the game thread) and brings the layer map up
    /// to date. Zero-allocation fast-path when every item is already known or missed and the
    /// catalog hasn't grown.
    fn refresh_piece_kinds_for(&mut self, items: &[Item]) {
        let all_known = items
            .iter()
            .all(|i| self.piece_kinds.contains_key(&i.hash) || self.known_non_clothing.contains(&i.hash));
        {
            let c = self.core.borrow();
            if all_known && c.catalog.len() == self.classified {
                return;
            }
        }
        let core = Rc::clone(&self.core);
        let mut c = core.borrow_mut();
        if !all_known {
            c.know_live_items(items);
        }
        let fresh: Vec<(u32, u32)> = if c.catalog.len() != self.classified {
            let slice = c.catalog.entries_since(self.classified).to_vec();
            self.classified = c.catalog.len();
            slice
        } else {
            Vec::new()
        };
        let missed: Vec<u32> = if !all_known {
            items
                .iter()
                .map(|i| i.hash)
                .filter(|&h| {
                    !self.piece_kinds.contains_key(&h)
                        && !self.known_non_clothing.contains(&h)
                        && c.catalog.is_missed(h)
                })
                .collect()
        } else {
            Vec::new()
        };
        drop(c);
        for (hash, kind) in fresh {
            if self.piece_kinds.contains_key(&hash) || self.known_non_clothing.contains(&hash) {
                continue;
            }
            match layer_kind_for_hash(kind) {
                Some(lk) => {
                    self.piece_kinds.insert(hash, lk);
                }
                None => {
                    self.known_non_clothing.insert(hash);
                }
            }
        }
        for hash in missed {
            self.known_non_clothing.insert(hash);
        }
    }

    /// Keeps the NPC sets of the pinned base and the worn outfit loaded.
    fn keep_sets(&self) {
        let mut keep = self.pinned_base.clone();
        keep.extend(self.last_seen.iter().copied());
        self.core.borrow_mut().set_keep(Keeper::Layers, &keep);
    }

    /// Takes `items` (on `model`) as the outfit to compare the next change against.
    pub fn rebase(&mut self, model: Model, items: Vec<Item>) {
        self.last_model = Some(model);
        self.last_seen = items;
        self.keep_sets();
    }

    fn pin(&mut self, model: Model, items: Vec<Item>) {
        self.refresh_piece_kinds_for(&items);
        self.pinned_model = Some(model);
        self.pinned_base = items.clone();
        self.rebase(model, items);
    }
}

fn capture_player_outfit(g: &Game<'_>) -> Result<(Model, Vec<Item>)> {
    let me = g.player()?;
    let model = me.model()?;
    let o = viper::appearance::Outfit::of(g, &me)?;
    let items = normalize_items(&o.items(g));
    o.release(g);
    if items.is_empty() {
        return Err(viper::Error::Refused("current outfit has no items"));
    }
    Ok((model, items))
}

/// Puts `items` on the player through the shared pipeline; announces `announce` when done.
fn apply_items(g: &Game<'_>, app: &App, items: Vec<Item>, announce: Option<String>) -> Result<()> {
    let items = normalize_items(&items);
    let layers = Rc::clone(&app.layers);
    shared::apply(
        g,
        &app.core,
        items,
        "outfit layers",
        alloc::boxed::Box::new(move |g, res| {
            layers.borrow_mut().cooldown = COOLDOWN_TICKS;
            match res {
                Ok(_) => {
                    if let Some(msg) = announce {
                        let _ = g.notify(&msg);
                    }
                }
                Err(e) => viper::log!("outfit-layers: apply failed: {e:?}"),
            }
        }),
    )
}

// =================================================================================================
// Live Layer Watcher
// =================================================================================================

/// One watcher tick for Outfit Layers on the player's current outfit. The caller checked that the
/// part is watching, nothing is being applied and no cutscene plays.
pub fn tick(g: &Game<'_>, app: &App, model: Model, cur_items: &[Item]) {
    let cur_items = normalize_items(cur_items);
    let done_gen = app.core.borrow().done_gen;
    let action: Option<(Vec<Item>, Option<String>)> = {
        let mut st = app.layers.borrow_mut();
        let now = g.now_ms();
        let stale = now.saturating_sub(st.last_tick_ms) > STALE_MS;
        st.last_tick_ms = now;
        if stale {
            st.cooldown = 0;
        }
        if st.cooldown > 0 {
            st.cooldown -= 1;
            return;
        }
        st.refresh_piece_kinds_for(&cur_items);

        // First observation, character swap, a pause, or an outfit this mod just put on: new
        // baseline.
        if stale || st.last_model != Some(model) || st.last_seen.is_empty() || st.seen_gen != done_gen {
            st.seen_gen = done_gen;
            st.rebase(model, cur_items);
            return;
        }
        if cur_items == st.last_seen {
            return;
        }
        let prev = st.last_seen.clone();

        // Priority 1: Armed "Merge Next Equipped Item Onto Base"
        if st.merge_next_onto_pin && st.pinned_model == Some(model) && !st.pinned_base.is_empty() {
            if let Some((merged, added_n)) = compute_pinned_merge(&st.pinned_base, &prev, &cur_items) {
                st.undo.push(prev);
                st.pinned_base = merged.clone();
                st.merge_next_onto_pin = false;
                st.save(g);
                let msg = st
                    .rules
                    .notify_on_merge
                    .then(|| TR.n("layers.merged", added_n as u64, &[]));
                Some((merged, msg))
            } else {
                st.rebase(model, cur_items);
                None
            }
        } else if st.rules.free_layering {
            // Priority 2: Automatic Free Layering Mode
            if let Some(outcome) = compute_free_layer_merge(&prev, &cur_items, &st.piece_kinds, &st.rules) {
                st.undo.push(prev);
                let msg = st.rules.notify_on_merge.then(|| {
                    TR.n(
                        "layers.kept",
                        outcome.preserved_count as u64,
                        &[("what", &reason_text(outcome.reason))],
                    )
                });
                Some((outcome.merged, msg))
            } else {
                st.rebase(model, cur_items);
                None
            }
        } else {
            st.rebase(model, cur_items);
            None
        }
    };

    if let Some((merged, msg)) = action {
        viper::log!("outfit-layers: applying merged outfit ({} items)", merged.len());
        let _ = apply_items(g, app, merged, msg);
    }
}

// =================================================================================================
// Menu pages
// =================================================================================================

/// A free-layering reason (an English id, see `compute_free_layer_merge`) as the player reads it.
fn reason_text(reason: &str) -> String {
    match reason {
        "Socks + Footwear" => TR.t("layers.reason.socks_footwear"),
        "Jacket + Dress" => TR.t("layers.reason.jacket_dress"),
        "Multi-Tops" => TR.t("layers.reason.multi_tops"),
        "Gear & Belts" => TR.t("layers.reason.gear_belts"),
        "Hat + Mask/Eyewear" => TR.t("layers.reason.hat_mask"),
        "layered piece" => TR.t("layers.reason.piece"),
        other => String::from(other),
    }
}

/// The rows of the Outfit Layers page (only the switch while the part is off).
pub fn rows(st: &LayerState) -> Vec<Row> {
    let enabled = Row::toggle(TR.t("common.enabled"), st.enabled).description(TR.t("layers.enabled_desc"));
    if !st.enabled {
        return alloc::vec![enabled];
    }
    let pin_label = if st.pinned_base.is_empty() {
        TR.t("layers.pin")
    } else {
        TR.n("layers.pin_count", st.pinned_base.len() as u64, &[])
    };
    let undo_label = if st.undo.len() == 0 {
        TR.t("layers.undo")
    } else {
        TR.n("layers.undo_count", st.undo.len() as u64, &[])
    };

    alloc::vec![
        enabled,
        Row::toggle(TR.t("layers.free"), st.rules.free_layering).description(TR.t("layers.free_desc")),
        Row::action(pin_label).description(TR.t("layers.pin_desc")),
        Row::toggle(TR.t("layers.merge_next"), st.merge_next_onto_pin).description(TR.t("layers.merge_next_desc")),
        Row::toggle(TR.t("layers.rule_socks"), st.rules.socks_with_footwear).description(TR.t("layers.rule_socks_desc")),
        Row::toggle(TR.t("layers.rule_dress"), st.rules.outerwear_with_dresses).description(TR.t("layers.rule_dress_desc")),
        Row::toggle(TR.t("layers.rule_tops"), st.rules.multi_tops).description(TR.t("layers.rule_tops_desc")),
        Row::toggle(TR.t("layers.rule_hats"), st.rules.hats_with_facewear).description(TR.t("layers.rule_hats_desc")),
        Row::toggle(TR.t("layers.rule_gear"), st.rules.gear_and_belts).description(TR.t("layers.rule_gear_desc")),
        Row::submenu(TR.t("layers.browse")).description(TR.t("layers.browse_desc")),
        Row::action(undo_label).description(TR.t("layers.undo_desc")),
        Row::action(TR.t("layers.clear_pin")).description(TR.t("layers.clear_pin_desc")),
        Row::toggle(TR.t("layers.notify"), st.rules.notify_on_merge).description(TR.t("layers.notify_desc")),
    ]
}

fn browse_cat_rows() -> Vec<Row> {
    LayerKind::BROWSE_CATS
        .iter()
        .map(|cat| {
            Row::submenu(cat.label()).description(TR.t("layers.cat_desc"))
        })
        .collect()
}

fn browse_item_rows(g: &Game<'_>, st: &LayerState) -> Vec<Row> {
    let worn: BTreeSet<u32> = capture_player_outfit(g)
        .map(|(_, items)| items.into_iter().map(|i| i.hash).collect())
        .unwrap_or_default();
    if st.browse_items.is_empty() {
        return alloc::vec![Row::action(TR.t("layers.no_pieces")).description(TR.t("layers.no_pieces_desc"))];
    }
    st.browse_items
        .iter()
        .map(|p| {
            let is_worn = worn.contains(&p.hash);
            let title = if is_worn {
                TR.f("layers.worn", &[("piece", &p.label)])
            } else {
                p.label.clone()
            };
            Row::action(title).description(TR.t(if is_worn {
                "layers.piece_worn_desc"
            } else {
                "layers.piece_desc"
            }))
        })
        .collect()
}

/// The Outfit Layers page; takes the current outfit as the baseline if there is none.
pub fn page(g: &Game<'_>, app: &App) -> Page {
    if let Ok((model, items)) = capture_player_outfit(g) {
        let mut st = app.layers.borrow_mut();
        st.refresh_piece_kinds_for(&items);
        if st.last_seen.is_empty() || st.last_model != Some(model) {
            st.rebase(model, items);
        }
    }
    Page::new(MAIN, TR.t("part.layers"), rows(&app.layers.borrow()))
}

/// Rebuilds the open Outfit Layers main page, if it is open.
pub fn refresh(app: &App, menu: &mut Menu) {
    if menu.page().is_some_and(|p| p.id == MAIN) {
        let rows = rows(&app.layers.borrow());
        if let Some(p) = menu.page_mut() {
            p.set_rows(rows);
        }
    }
}

/// Changes a rule and announces it; `label` is its key in the string tables.
fn set_rule(g: &Game<'_>, app: &App, label: &str, on: bool, f: impl FnOnce(&mut LayerRules)) {
    {
        let mut st = app.layers.borrow_mut();
        f(&mut st.rules);
        st.save(g);
    }
    let _ = g.notify(&switched(&TR.t(label), on));
}

/// Handles an event on an Outfit Layers page (the Enabled switch is handled by the caller).
pub fn event(g: &Game<'_>, app: &App, menu: &mut Menu, e: Event) -> Result<()> {
    match e {
        Event::Toggled {
            page: MAIN,
            row: ROW_FREE_LAYERING,
            on,
        } => {
            set_rule(g, app, "layers.free", on, |r| r.free_layering = on);
            app.sync_watcher(g);
            refresh(app, menu);
        }
        Event::Selected {
            page: MAIN,
            row: ROW_PIN_BASE,
        } => {
            let (model, items) = capture_player_outfit(g)?;
            let count = items.len();
            {
                let mut st = app.layers.borrow_mut();
                st.pin(model, items);
                st.save(g);
            }
            let _ = g.notify(&TR.n("layers.pinned", count as u64, &[]));
            refresh(app, menu);
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_MERGE_NEXT,
            on,
        } => {
            if on {
                let has_pin = !app.layers.borrow().pinned_base.is_empty();
                if !has_pin {
                    // Auto-pin current outfit so the user can do it in one click.
                    let (model, items) = capture_player_outfit(g)?;
                    let mut st = app.layers.borrow_mut();
                    st.pin(model, items);
                    st.merge_next_onto_pin = true;
                    st.save(g);
                } else {
                    app.layers.borrow_mut().merge_next_onto_pin = true;
                }
                app.sync_watcher(g);
                let _ = g.notify(&TR.t("layers.merge_armed"));
            } else {
                app.layers.borrow_mut().merge_next_onto_pin = false;
                app.sync_watcher(g);
                let _ = g.notify(&TR.t("layers.merge_off"));
            }
            refresh(app, menu);
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_RULE_SOCKS_FOOTWEAR,
            on,
        } => {
            set_rule(g, app, "layers.rule_socks_short", on, |r| r.socks_with_footwear = on);
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_RULE_OUTERWEAR_DRESS,
            on,
        } => {
            set_rule(g, app, "layers.rule_dress_short", on, |r| r.outerwear_with_dresses = on);
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_RULE_MULTI_TOPS,
            on,
        } => {
            set_rule(g, app, "layers.rule_tops_short", on, |r| r.multi_tops = on);
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_RULE_HATS_FACEWEAR,
            on,
        } => {
            set_rule(g, app, "layers.rule_hats_short", on, |r| r.hats_with_facewear = on);
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_RULE_GEAR_BELTS,
            on,
        } => {
            set_rule(g, app, "layers.rule_gear_short", on, |r| r.gear_and_belts = on);
        }
        Event::Selected {
            page: MAIN,
            row: ROW_BROWSE_PIECE,
        } => {
            menu.push(Page::new(BROWSE_CATS, TR.t("layers.browse"), browse_cat_rows()));
        }
        Event::Selected { page: BROWSE_CATS, row } => {
            if let Some(&cat) = LayerKind::BROWSE_CATS.get(row) {
                let catalog = shared::browse_pieces(|kind| layer_kind_for_hash(kind) == Some(cat));
                app.layers.borrow_mut().browse_items = catalog;
                let rows = browse_item_rows(g, &app.layers.borrow());
                menu.push(Page::new(BROWSE_ITEMS, cat.label(), rows));
            }
        }
        Event::Selected { page: BROWSE_ITEMS, row } => {
            let picked = app.layers.borrow().browse_items.get(row).cloned();
            if let Some(piece) = picked {
                let (model, cur_items) = capture_player_outfit(g)?;
                let already_worn = cur_items.iter().any(|i| i.hash == piece.hash);
                let (mut next_items, msg) = if already_worn {
                    (remove_item_hash(&cur_items, piece.hash), TR.f("layers.removed", &[("piece", &piece.label)]))
                } else {
                    (
                        merge_items_additive(
                            &cur_items,
                            &[Item {
                                hash: piece.hash,
                                variant: piece.default_variant,
                            }],
                        ),
                        TR.f("layers.layered", &[("piece", &piece.label)]),
                    )
                };
                if already_worn {
                    let mut lock_st = app.lock.borrow_mut();
                    if lock_st.keep_anchor_enabled() {
                        lock_st.refresh_live_piece_slots_for(&cur_items);
                        lock_st.ensure_anchor_accessory(model, &cur_items, &mut next_items);
                    }
                }
                if !already_worn {
                    app.core.borrow_mut().holds.wear(g, model.hash(), piece.hash);
                }
                app.layers.borrow_mut().undo.push(cur_items);
                apply_items(g, app, next_items, Some(msg))?;
                let rows = browse_item_rows(g, &app.layers.borrow());
                if let Some(p) = menu.page_mut() {
                    if p.id == BROWSE_ITEMS {
                        p.set_rows(rows);
                    }
                }
            }
        }
        Event::Selected { page: MAIN, row: ROW_UNDO } => {
            let prev = app.layers.borrow_mut().undo.pop();
            if let Some(items) = prev {
                apply_items(g, app, items, Some(TR.t("layers.undone")))?;
                refresh(app, menu);
            } else {
                let _ = g.notify(&TR.t("layers.nothing_to_undo"));
            }
        }
        Event::Selected {
            page: MAIN,
            row: ROW_CLEAR_PIN,
        } => {
            {
                let mut st = app.layers.borrow_mut();
                st.pinned_base.clear();
                st.pinned_model = None;
                st.merge_next_onto_pin = false;
                st.keep_sets();
                st.save(g);
            }
            app.core.borrow_mut().release_unused_sets();
            app.sync_watcher(g);
            let _ = g.notify(&TR.t("layers.pin_cleared"));
            refresh(app, menu);
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_NOTIFY,
            on,
        } => {
            set_rule(g, app, "layers.notify", on, |r| r.notify_on_merge = on);
        }
        _ => {}
    }
    Ok(())
}

// =================================================================================================
// Host Unit Tests
// =================================================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn item(hash: u32, variant: u32) -> Item {
        Item { hash, variant }
    }

    fn sample_piece_kinds() -> BTreeMap<u32, LayerKind> {
        let entries: &[(u32, u32)] = &[
            (0x1001, 0xE067_789F), // dress -> Dress
            (0x1002, 0xB82D_0DBA), // jacket -> Outerwear
            (0x1003, 0xE06D_30CE), // coat -> Outerwear
            (0x2001, 0x7B42_0F92), // socks -> Socks
            (0x2002, 0xD7C6_BADD), // slippers/shoes -> Footwear
            (0x2003, 0x777E_C6EF), // boots -> Footwear
            (0x3001, 0xB717_4333), // tshirt -> Top
            (0x3002, 0x1B3E_549C), // overshirt -> Top
            (0x3003, 0x70D4_BE6A), // hoodie -> Top
            (0x4001, 0x9925_C067), // hat -> Hat
            (0x4002, 0x7505_EF42), // mask -> Facewear
            (0x4003, 0xD49A_5421), // shades -> Facewear
            (0x5001, 0x1D4C_528A), // pants -> Bottom
            (0x5002, 0x9173_11A8), // shorts -> Bottom
            (0x6001, 0x284F_1925), // necklace -> Accessory
            (0x7001, 0xCB93_90D3), // belt (beltattachments) -> GearBelt
            (0x7002, 0xCB93_90D3), // drop leg pouch (beltattachments) -> GearBelt
            (0x7003, 0x2BBA_24D3), // belt buckle (beltbuckles) -> GearBelt
            (0x7004, 0xE193_801E), // leg holster (holstersleg) -> GearBelt
            (0x7005, 0x9BD3_32FB), // shoulder holster (holstersshoulder) -> GearBelt
            (0x7006, 0xA0D2_7180), // backpack (backpacks) -> GearBelt
        ];
        let mut map = BTreeMap::new();
        for &(h, kind_hash) in entries {
            if let Some(lk) = layer_kind_for_hash(kind_hash) {
                map.insert(h, lk);
            }
        }
        map
    }

    #[test]
    fn dress_plus_jacket_preserves_dress() {
        let kinds = sample_piece_kinds();
        let rules = LayerRules::default();
        // Player wears Dress (0x1001) + Hair (0x9001, non-clothing).
        let prev = vec![item(0x1001, 1), item(0x9001, 0)];
        // Player equips Jacket (0x1002), and GTA VI strips Dress (0x1001).
        let cur = vec![item(0x1002, 2), item(0x9001, 0)];

        let outcome = compute_free_layer_merge(&prev, &cur, &kinds, &rules).expect("should preserve displaced dress");
        assert_eq!(outcome.preserved_count, 1);
        assert_eq!(outcome.reason, "Jacket + Dress");
        assert_eq!(outcome.merged, vec![item(0x1001, 1), item(0x1002, 2), item(0x9001, 0)]);
    }

    #[test]
    fn socks_plus_slippers_preserves_socks_and_respects_toggle() {
        let kinds = sample_piece_kinds();
        let mut rules = LayerRules::default();
        let prev = vec![item(0x2001, 1), item(0x5001, 1)]; // Socks + Pants
        let cur = vec![item(0x2002, 3), item(0x5001, 1)]; // Slippers stripped Socks

        let outcome = compute_free_layer_merge(&prev, &cur, &kinds, &rules).expect("should preserve socks under slippers");
        assert_eq!(outcome.preserved_count, 1);
        assert_eq!(outcome.reason, "Socks + Footwear");
        assert_eq!(outcome.merged, vec![item(0x2001, 1), item(0x2002, 3), item(0x5001, 1)]);

        // Turning off socks_with_footwear disables this preservation.
        rules.socks_with_footwear = false;
        assert!(compute_free_layer_merge(&prev, &cur, &kinds, &rules).is_none());
    }

    #[test]
    fn multi_tops_shirt_plus_overshirt() {
        let kinds = sample_piece_kinds();
        let rules = LayerRules::default();
        let prev = vec![item(0x3001, 1), item(0x5001, 1)]; // T-shirt + Pants
        let cur = vec![item(0x3002, 4), item(0x5001, 1)]; // Overshirt stripped T-shirt

        let outcome = compute_free_layer_merge(&prev, &cur, &kinds, &rules).expect("should preserve first top");
        assert_eq!(outcome.preserved_count, 1);
        assert_eq!(outcome.reason, "Multi-Tops");
        assert_eq!(outcome.merged, vec![item(0x3001, 1), item(0x3002, 4), item(0x5001, 1)]);
    }

    #[test]
    fn hat_plus_mask_and_hoodie_preserves_hat() {
        let kinds = sample_piece_kinds();
        let rules = LayerRules::default();
        let prev = vec![item(0x4001, 1), item(0x3001, 1)]; // Hat + T-shirt
        let cur = vec![item(0x4002, 2), item(0x3001, 1)]; // Mask stripped Hat

        let outcome = compute_free_layer_merge(&prev, &cur, &kinds, &rules).expect("should preserve hat with mask");
        assert_eq!(outcome.preserved_count, 1);
        assert_eq!(outcome.reason, "Hat + Mask/Eyewear");
        assert_eq!(outcome.merged, vec![item(0x3001, 1), item(0x4001, 1), item(0x4002, 2)]);
    }

    #[test]
    fn deliberate_removal_does_not_readd_piece() {
        let kinds = sample_piece_kinds();
        let rules = LayerRules::default();
        let prev = vec![item(0x1001, 1), item(0x1002, 2)];
        // Player explicitly takes off Jacket (0x1002) without equipping anything new.
        let cur = vec![item(0x1001, 1)];
        assert!(compute_free_layer_merge(&prev, &cur, &kinds, &rules).is_none());
    }

    #[test]
    fn full_outfit_swap_is_not_blocked() {
        let kinds = sample_piece_kinds();
        let rules = LayerRules::default();
        let prev = vec![item(0x1001, 1), item(0x2001, 1), item(0x3001, 1), item(0x4001, 1)];
        let cur = vec![item(0x1002, 2), item(0x2002, 2), item(0x3002, 2), item(0x4002, 2)];
        assert!(compute_free_layer_merge(&prev, &cur, &kinds, &rules).is_none());
    }

    #[test]
    fn pinned_base_merge_and_deduplication() {
        let pinned = vec![item(0x1001, 1), item(0x2001, 1), item(0x9001, 0)];
        let prev = pinned.clone();
        // Player equips Jacket (0x1002) and updates Dress variant to 9; GTA VI stripped Socks.
        let cur = vec![item(0x1001, 9), item(0x1002, 3), item(0x9001, 0)];

        let (merged, added_n) = compute_pinned_merge(&pinned, &prev, &cur).expect("should merge new jacket onto pin");
        assert_eq!(added_n, 1);
        // Dress, Jacket, Socks, Hair all present with no duplicates.
        assert_eq!(merged, vec![item(0x1001, 1), item(0x1002, 3), item(0x2001, 1), item(0x9001, 0)]);

        // Additive merge deduplicates by hash and lets newer variant win.
        let dedup = merge_items_additive(&[item(0x1001, 1), item(0x2001, 1)], &[item(0x1001, 5)]);
        assert_eq!(dedup, vec![item(0x1001, 5), item(0x2001, 1)]);
    }

    #[test]
    fn undo_stack_deduplicates_and_caps_at_max() {
        let mut stack = UndoStack::default();
        stack.push(vec![item(0x1001, 1)]);
        stack.push(vec![item(0x1001, 1)]); // consecutive duplicate ignored
        assert_eq!(stack.len(), 1);

        for i in 2..=(MAX_UNDO as u32 + 5) {
            stack.push(vec![item(0x1000 + i, 1)]);
        }
        assert_eq!(stack.len(), MAX_UNDO);
        let top = stack.pop().unwrap();
        assert_eq!(top, vec![item(0x1000 + MAX_UNDO as u32 + 5, 1)]);
        stack.clear();
        assert_eq!(stack.len(), 0);
    }

    #[test]
    fn persistence_roundtrip_items_and_rules() {
        let items = vec![item(0xDEAD_BEEF, 42), item(0x0000_1234, 7)];
        let encoded = shared::encode_items(&items);
        let decoded = decode_items(&encoded);
        assert_eq!(decoded, normalize_items(&items));

        let custom = LayerRules {
            free_layering: true,
            socks_with_footwear: false,
            outerwear_with_dresses: true,
            multi_tops: false,
            hats_with_facewear: true,
            gear_and_belts: false,
            notify_on_merge: false,
        };
        assert_eq!(decode_rules(encode_rules(&custom)), custom);
        assert_eq!(decode_rules(encode_rules(&LayerRules::default())), LayerRules::default());

        // Legacy v0.1.0 bitmask (bit 7 unset) upgrades with gear_and_belts enabled by default.
        let legacy_v1_bits: u8 = 0b0011_1111;
        let upgraded = decode_rules(legacy_v1_bits);
        assert!(upgraded.free_layering);
        assert!(upgraded.gear_and_belts);
    }

    #[test]
    fn belt_plus_drop_leg_pouch_stacks_both_pieces() {
        let kinds = sample_piece_kinds();
        let mut rules = LayerRules::default();
        // Player wears Pants (0x5001) + Belt (0x7001, kind beltattachments).
        let prev = vec![item(0x5001, 1), item(0x7001, 2)];
        // Player equips Drop Leg Pouch (0x7002, also kind beltattachments); Appearance Menu / game strips Belt.
        let cur = vec![item(0x5001, 1), item(0x7002, 4)];

        let outcome = compute_free_layer_merge(&prev, &cur, &kinds, &rules).expect("should preserve belt when equipping drop leg pouch");
        assert_eq!(outcome.preserved_count, 1);
        assert_eq!(outcome.reason, "Gear & Belts");
        assert_eq!(outcome.merged, vec![item(0x5001, 1), item(0x7001, 2), item(0x7002, 4)]);

        // Turning off gear_and_belts disables multi-gear stacking.
        rules.gear_and_belts = false;
        assert!(compute_free_layer_merge(&prev, &cur, &kinds, &rules).is_none());
    }

    #[test]
    fn multi_gear_stacks_belt_pouch_buckle_and_holster() {
        let kinds = sample_piece_kinds();
        let rules = LayerRules::default();
        // Player already stacked Belt (0x7001) + Drop Leg Pouch (0x7002) + Pants (0x5001).
        let prev = vec![item(0x5001, 1), item(0x7001, 2), item(0x7002, 4)];
        // Player equips Leg Holster (0x7004) or another belt attachment and the menu strips both prior belt attachments.
        let cur = vec![item(0x5001, 1), item(0x7004, 1)];

        let outcome =
            compute_free_layer_merge(&prev, &cur, &kinds, &rules).expect("should preserve both belt and drop leg pouch alongside holster");
        assert_eq!(outcome.preserved_count, 2);
        assert_eq!(outcome.reason, "Gear & Belts");
        assert_eq!(
            outcome.merged,
            vec![item(0x5001, 1), item(0x7001, 2), item(0x7002, 4), item(0x7004, 1)]
        );

        // Wearing Belt + Drop Leg Pouch and putting on a Jacket (0x1002) keeps the gear too.
        let prev2 = vec![item(0x5001, 1), item(0x7001, 2), item(0x7002, 4)];
        let cur2 = vec![item(0x1002, 3), item(0x5001, 1)];
        let outcome2 =
            compute_free_layer_merge(&prev2, &cur2, &kinds, &rules).expect("should preserve gear & belts when equipping outerwear");
        assert_eq!(outcome2.preserved_count, 2);
        assert_eq!(
            outcome2.merged,
            vec![item(0x1002, 3), item(0x5001, 1), item(0x7001, 2), item(0x7002, 4)]
        );
    }

    #[test]
    fn gear_belt_browse_category_and_kind_mapping() {
        assert!(LayerKind::BROWSE_CATS.contains(&LayerKind::GearBelt));
        assert_eq!(LayerKind::GearBelt.label(), "Gear, Belts & Attachments");
        for kind_hash in [
            0x2BBA_24D3, // beltbuckles
            0xCB93_90D3, // beltattachments
            0xE193_801E, // holstersleg
            0x9BD3_32FB, // holstersshoulder
            0xBC87_A0F7, // slings
            0xE6D5_B700, // gunstraps
            0xA478_703E, // lights
            0x2558_4DB6, // camera
            0xA0D2_7180, // backpacks
            0x9EE0_C21A, // loot_bag
            0x36F7_8B53, // bagstraps
        ] {
            assert_eq!(layer_kind_for_hash(kind_hash), Some(LayerKind::GearBelt));
        }
    }
}
