//! Native Safehouse Wardrobe Save Fixer for GTA VI `1.0.2.1`.
//!
//! Diagnoses and fixes `"Current outfit can't be saved"` / `"Restricted ~1~ can't be saved"`
//! without ever forging non-catalog hashes into `CInventory` or savegames:
//! - Inspects every worn wearable item (including Armor, Piercings, Activity Outfits, Mod Anchors,
//!   and any item with restricted `CItemDatabase` flags — never blindly skipping unknown kinds!)
//!   against `CItemDatabase` (`0x0ABB_75A0` / `0x00B1_ED80`), `CItemInfo + 0x18` bits 0 & 3
//!   (verified `(flags & 0x9) == 0` at `0x142ebdc27`, `0x142ebd891`, and `0x14333a450`), the
//!   character's Wardrobe `CATALOG_TREE` (`0x0ABB_8E50`: Jason `0x5843_69CB`, Lucia `0xD1F7_F979`,
//!   excluding `NODE_OUTFITS = 0x0EBA_FD9B`), `CInventory` clothes ownership (`0x02ED_E700` ->
//!   `*(inv + 0x90)` with verified `count > 0` at `CInventoryItem + 0x18`), and the native
//!   `UnlockManager` unlock/visibility checks (`0x0150_0390` bit 2 & `0x044D_2510` bit 4 gated by
//!   `0x0150_03E0`).
//! - Detects lingering unowned mod anti-reset anchors (`0xBD78_0BCC`, `0x71FA_0D78` Lucia's
//!   story prison anklet, `0x3C0C_BB33`, `0x82F4_0164`, `0x2416_B112`) and strips them safely
//!   whenever real clothes are worn (both on-demand and automatically on Safehouse Wardrobe open).
//! - Cleanly grants legitimate unowned vanilla `CItemDatabase + CATALOG_TREE` items into
//!   `CInventory` (or restores `count = 1` when an existing entry has `count == 0`) using GTA VI's
//!   native item factory & container pipeline (100% savegame-safe), and strips truly restricted /
//!   story-locked / armor / non-catalog / NPC / pack blocking items while keeping all valid
//!   Wardrobe items intact.
//! - Picks an already-owned tiny Wardrobe jewelry anchor (`priority <= 3`) when `Outfit Tools`
//!   needs an anti-reset anchor, before ever falling back to `0xBD78_0BCC` / `0x71FA_0D78`.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use viper::appearance::Item;

use crate::shared;

/// Protagonist model hashes -> Wardrobe catalog root hashes (`CATALOG_TREE = 0x0ABB_8E50`).
pub const WARDROBES: [(u64, u32); 2] = [
    (0xFBF1_DAE4_1545_B75D, 0x5843_69CB), // Jason
    (0x6B13_B6B4_3F95_9856, 0xD1F7_F979), // Lucia
];

/// Whole-outfits node inside `NODE_WARDROBE` (excluded when collecting individual garment lists).
pub const NODE_OUTFITS: u32 = 0x0EBA_FD9B;

/// `CItemInfo + 0x18` restricted flag mask verified in GTA VI `1.0.2.1`:
/// - bit 0 (`0x01`): restricted / ephemeral item (`0x142ebdc27`, `0x142ebd891`, `0x143e9b470`)
/// - bit 3 (`0x08`): non-saveable / non-persistent flag (`0x14333a450`: `(flags & 8) == 0 && (flags & 1) == 0`)
pub const CITEM_RESTRICTED_MASK: u32 = 0x9;

/// Special/activity outfit & towel hashes that are never saveable as individual Wardrobe pieces.
const RESTRICTED_ACTIVITY_HASHES: [u32; 7] = [
    0x4A19_048D, // towelshower_mr1 (Jason)
    0xAFFE_B862, // towelshower_fr1 (Lucia)
    0x5A9A_00A4, // CHARACTER_PLAYER_OUTFIT_WORKOUT
    0x84E5_08BA, // CHARACTER_PLAYER_OUTFIT_SWIMWEAR
    0x7332_AB2E, // CHARACTER_PLAYER_OUTFIT_SLEEPWEAR_01
    0x6575_0FB3, // CHARACTER_PLAYER_OUTFIT_SLEEPWEAR_02
    0xE3C0_7CEB, // CHARACTER_PLAYER_OUTFIT_ROBES_001
];

/// Restricted activity / armor kinds that GTA VI's native Safehouse Wardrobe refuses to save.
pub const RESTRICTED_KINDS: [u32; 5] = [
    0x93D8_D754, // towel (shower towel)
    0x2385_8DCE, // armorarm
    0x6283_5DE4, // armorloadout
    0x8E88_BCDE, // armorleg
    0xF8BB_65BE, // armortorso
];

/// Returns `true` if `hash` is a known restricted activity / shower-towel garment hash.
#[inline]
pub fn is_restricted_activity_hash(hash: u32) -> bool {
    RESTRICTED_ACTIVITY_HASHES.contains(&hash)
}

/// Returns `true` if `kind` is a restricted Wardrobe kind (shower towel or armor).
#[inline]
pub fn is_restricted_kind(kind: u32) -> bool {
    RESTRICTED_KINDS.contains(&kind)
}

/// Returns `true` if `kind` is a wearable clothing, footwear, headwear, accessory, jewelry,
/// piercing, gear, extra, or armor kind in GTA VI `1.0.2.1`.
///
/// Explicitly excludes:
/// - Anatomical / identity kinds (`heads`, `eyes`, `teeth`, `bodyuppers`, `bodylowers`,
///   `bodynipples*`, `bodygenitals*`, `skintone`, `skinlayer`, `bodyshape*`, `hair*`, `beard*`,
///   `mustache*`, `chops*`, `chin*`, `stubble*`, `brows*`, `lashes*`, `bodyhair*`, `chesthair*`,
///   `leghair*`, `armpithair*`, `genitalhair*`, `makeup*`, `tattoo*`, `fingernails`, `toenails`,
///   `marks/*`, `wounds/*`, `mannequin*`)
/// - RAGE9 internal garment drape/position helper presets (`hoodiepresets`, `hempresets`,
///   `garmentlayerpresets`, `collarsizepresets`, `heelpresets`, `hatpresets`, `glassesposition`)
///   which never exist as standalone `CInventory` items!
#[inline]
pub const fn is_wardrobe_wearable_kind(kind: u32) -> bool {
    matches!(
        kind,
        // Headwear & Wigs / Hair Accessories
        0x9925_C067 // hats
        | 0x119F_1244 // helmets
        | 0xB8F8_D0AE // bandanas
        | 0xBCC9_A791 // headphones
        | 0x50FA_3613 // wigs
        | 0x5438_003C // hairaccs
        // Tops, Outerwear, Full Outfits & Other Clothes
        | 0xB717_4333 // tshirts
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
        | 0x5C61_768F // dirtapron
        | 0x5AE6_B7F8 // other clothes group 1
        | 0x8821_AB7C // other clothes group 2
        | 0x9043_C230 // other clothes group 3
        | 0xB0BE_5649 // fitted
        | 0xD3B8_0D0F // specialcase
        // Pants / Bottoms
        | 0x1D4C_528A // pants
        | 0x9173_11A8 // shorts
        | 0xA0E3_AB7F // skirts
        | 0x4E34_7DC1 // basebottoms
        // Underwear & Socks
        | 0x768B_C00A // undies
        | 0xA997_270C // bras
        | 0xB26E_035D // lingerie
        | 0x7B42_0F92 // socks
        // Shoes / Footwear
        | 0xD7C6_BADD // shoes
        | 0x777E_C6EF // boots
        // Eyewear, Masks, Gloves, Jewelry, Piercings, Belts, Bags, Gear, Extras
        | 0xD49A_5421 // shades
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
        | 0x1B2A_E76C // piercings
        | 0x8009_30D2 // bodypiercings
        | 0xCC22_98F7 // piercinginvearlobes
        | 0x0F32_7CC6 // piercinginvlip
        | 0x3F69_BB8E // piercinginvupearlt
        | 0x5C24_26FA // piercinginvbrowrt
        | 0x93D0_787E // piercinginvupearrt
        | 0xC003_799B // piercinginvbrowlt
        | 0xDF1E_409B // piercinginvnose
        | 0xB1B1_9590 // teethaccs (grills)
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
        | 0x5FC2_9285 // neckwear
        | 0x877A_2CF7 // suspenders
        | 0x3F7F_3587 // badges
        | 0x5374_A87E // patches
        | 0xF833_735A // pins
        | 0xF964_BFB7 // tags
        | 0xB448_9362 // tapes
        | 0xA618_C5C9 // medical
        // Restricted wearable kinds (shower towel + all 4 armor slots)
        | 0x93D8_D754 // towel
        | 0x2385_8DCE // armorarm
        | 0x6283_5DE4 // armorloadout
        | 0x8E88_BCDE // armorleg
        | 0xF8BB_65BE // armortorso
    )
}

/// Returns `true` if a worn item should be evaluated by the Wardrobe Save Fixer.
///
/// Inspects:
/// - Any known mod anti-reset anchor (`0xBD78_0BCC`, `0x71FA_0D78`, `0x3C0C_BB33`, `0x82F4_0164`, `0x2416_B112`)
/// - Any known restricted activity / towel hash (`0x4A19_048D`, `0xAFFE_B862`, `0x5A9A_00A4`, ...)
/// - Any piece whose piece-table kind OR `CItemDatabase` kind is a wearable or restricted kind
///   (including Armor, Piercings, Jewelry, Clothing, Footwear, Headwear, Accessories)
/// - Any piece that is listed in `CATALOG_TREE` or has a restricted `CItemDatabase` row (`!flag_valid`)
///
/// Never falsely flags anatomical body/head/eyes/teeth/hair/skin/makeup/tattoo/shape pieces or
/// RAGE9 internal drape presets (`hempresets`, `hoodiepresets`, `collarsizepresets`, etc.).
#[inline]
pub fn is_wardrobe_wearable_item(hash: u32, piece_kind: Option<u32>, status: ItemStatus) -> bool {
    if shared::is_fallback_anchor(hash) || is_restricted_activity_hash(hash) || status.restricted_activity {
        return true;
    }
    if piece_kind.is_some_and(is_restricted_kind) || status.item_db_kind.is_some_and(is_restricted_kind) {
        return true;
    }
    if piece_kind.is_some_and(is_wardrobe_wearable_kind)
        || status.item_db_kind.is_some_and(is_wardrobe_wearable_kind)
    {
        return true;
    }
    // Even if the kind isn't in our static wearable list (e.g., an exotic story/mission/special
    // item), ALWAYS inspect it if it appears in `CATALOG_TREE` OR has a restricted `CItemInfo` row!
    status.in_catalog || (status.in_item_db && !status.flag_valid)
}

/// Live game status of a single worn item against GTA VI's Wardrobe ownership & validity tables.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ItemStatus {
    /// Non-null `CItemInfo*` returned by `CItemDatabase::Lookup` (`0x00B1_ED80`).
    pub in_item_db: bool,
    /// Raw `CItemInfo + 0x18` flags dword (for diagnostics/logging).
    pub raw_flags: u32,
    /// `CItemInfo + 0x0C` kind hash (when `in_item_db == true`).
    pub item_db_kind: Option<u32>,
    /// `(CItemInfo + 0x18) & 0x9 == 0`: normal saveable item (bit 0 or bit 3 set = restricted).
    pub flag_valid: bool,
    /// Present in the character's Wardrobe `CATALOG_TREE` (`0x5843_69CB` / `0xD1F7_F979`, outside `NODE_OUTFITS`).
    pub in_catalog: bool,
    /// Present in the player's `CInventory` clothes container (`*(inv + 0x90)`) with `count > 0`.
    pub in_inventory: bool,
    /// `CInventoryItem + 0x18` count (0 if absent or depleted).
    pub inventory_count: i64,
    /// `CInventoryItem + 0x54` style hash (if present in `CInventory`).
    pub inventory_style: Option<u32>,
    /// Unlocked & visible in `UnlockManager` (or not gated by `UnlockManager` at all).
    pub unlocked: bool,
    /// Matches a known shower towel / restricted activity garment / armor kind.
    pub restricted_activity: bool,
}

impl ItemStatus {
    /// True if the item is natively valid, listed in the Wardrobe catalog, owned (`count > 0`),
    /// and unlocked in `UnlockManager`.
    #[inline]
    pub const fn is_wardrobe_valid(self) -> bool {
        self.in_item_db
            && self.flag_valid
            && self.in_catalog
            && self.in_inventory
            && self.unlocked
            && !self.restricted_activity
    }

    /// True if the item is a legitimate, unlocked vanilla Wardrobe item that can be safely granted
    /// into `CInventory` (real `CItemDatabase` row + `CATALOG_TREE` entry, not restricted, and not
    /// story-locked in `UnlockManager`).
    #[inline]
    pub const fn is_grantable_vanilla(self) -> bool {
        self.in_item_db
            && self.flag_valid
            && self.in_catalog
            && self.unlocked
            && !self.restricted_activity
    }
}

/// Why a worn item blocks GTA VI's native `"Save Current Outfit"` Wardrobe button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockReason {
    /// Leftover unowned mod anti-reset anchor (`0xBD78_0BCC`, `0x71FA_0D78`, `0x3C0C_BB33`,
    /// `0x82F4_0164`, `0x2416_B112`).
    ModAnchor,
    /// Legitimate, unlocked vanilla Wardrobe item present in `CItemDatabase` + `CATALOG_TREE`,
    /// just not currently owned in `CInventory` (or owned with `count == 0`).
    UnownedVanilla,
    /// Restricted / armor / story-locked / non-catalog / NPC / custom-pack / shower-towel /
    /// activity item that cannot be saved in the native Wardrobe.
    RestrictedOrNonCatalog,
}

/// One blocking item found on the player ped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockedItem {
    pub item: Item,
    pub reason: BlockReason,
}

/// Full per-item diagnostic trace recorded during [`diagnose_outfit`] for `viper.log`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InspectedItem {
    pub item: Item,
    pub piece_kind: Option<u32>,
    pub status: ItemStatus,
    pub wearable: bool,
    pub reason: Option<BlockReason>,
}

/// Result of diagnosing the player's current outfit for native Safehouse Wardrobe saving.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diagnosis {
    /// Total wearable clothing/accessory/armor pieces (plus any mod anti-reset anchors) checked.
    pub total_wearables: usize,
    /// Count of wearables that already pass every native Wardrobe save check.
    pub valid_count: usize,
    /// Blocking items preventing native Wardrobe save, in outfit order.
    pub blocked: Vec<BlockedItem>,
    /// Complete audit log of every worn item on the ped (both wearables and skipped identity parts).
    pub inspected: Vec<InspectedItem>,
}

impl Diagnosis {
    #[inline]
    pub fn is_bare(&self) -> bool {
        self.total_wearables == 0
    }

    #[inline]
    pub fn is_saveable(&self) -> bool {
        !self.is_bare() && self.blocked.is_empty()
    }

    pub fn count_reason(&self, reason: BlockReason) -> usize {
        self.blocked.iter().filter(|b| b.reason == reason).count()
    }

    pub fn mod_anchors(&self) -> usize {
        self.count_reason(BlockReason::ModAnchor)
    }

    pub fn unowned_vanilla(&self) -> usize {
        self.count_reason(BlockReason::UnownedVanilla)
    }

    pub fn restricted_or_non_catalog(&self) -> usize {
        self.count_reason(BlockReason::RestrictedOrNonCatalog)
    }
}

/// Action plan computed by [`plan_wardrobe_fix`] to make the current outfit saveable cleanly.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FixPlan {
    /// Legitimate vanilla `CItemDatabase + CATALOG_TREE` items to grant cleanly into `CInventory`.
    pub grant_vanilla: Vec<Item>,
    /// Leftover unowned mod anti-reset anchors to strip from the ped.
    pub strip_anchors: Vec<Item>,
    /// Restricted / armor / story-locked / non-catalog / NPC / pack items to strip from the ped.
    pub strip_restricted: Vec<Item>,
    /// Final sorted outfit items to apply when `needs_apply()` is true.
    pub resulting_items: Vec<Item>,
    /// True if 0 valid Wardrobe wearables remain after stripping blockers (user should equip a
    /// Wardrobe item or save via Outfit Tools presets instead).
    pub warn_bare_after_fix: bool,
    /// True if an unowned mod anchor was left on the ped because stripping it with 0 other
    /// clothes would trigger RAGE9's 0-item jeans+tank fallback reset.
    pub anchor_kept_because_bare: bool,
}

impl FixPlan {
    #[inline]
    pub fn needs_apply(&self) -> bool {
        !self.strip_anchors.is_empty() || !self.strip_restricted.is_empty()
    }
}

/// Classifies one wearable item given its [`ItemStatus`]. Returns `None` if saveable.
pub fn classify_wearable(hash: u32, status: ItemStatus) -> Option<BlockReason> {
    if shared::is_fallback_anchor(hash) {
        return (hash == 0x71FA_0D78 || !status.is_wardrobe_valid()).then_some(BlockReason::ModAnchor);
    }
    if status.restricted_activity || (status.in_item_db && !status.flag_valid) {
        return Some(BlockReason::RestrictedOrNonCatalog);
    }
    if status.is_wardrobe_valid() {
        return None;
    }
    if status.is_grantable_vanilla() {
        // Real unlocked vanilla Wardrobe item in CItemDatabase + CATALOG_TREE, just unowned (or count==0).
        return Some(BlockReason::UnownedVanilla);
    }
    Some(BlockReason::RestrictedOrNonCatalog)
}

/// Diagnoses `cur_items` for native Safehouse Wardrobe saving.
///
/// Uses [`is_wardrobe_wearable_item`] so every wearable slot (including Armor, Piercings,
/// Activity Outfits, Mod Anchors, and any item with restricted `CItemDatabase` flags) is checked,
/// while anatomical body/hair/skin/tattoo/makeup/shape pieces and RAGE9 drape presets are skipped.
pub fn diagnose_outfit<K, S>(cur_items: &[Item], kind_of: K, status_of: S) -> Diagnosis
where
    K: Fn(u32) -> Option<u32>,
    S: Fn(u32, Option<u32>) -> ItemStatus,
{
    let mut diag = Diagnosis::default();
    for &item in cur_items {
        if item.hash == 0 {
            continue;
        }
        let piece_kind = kind_of(item.hash);
        let status = status_of(item.hash, piece_kind);
        let wearable = is_wardrobe_wearable_item(item.hash, piece_kind, status);
        if !wearable {
            diag.inspected.push(InspectedItem {
                item,
                piece_kind,
                status,
                wearable: false,
                reason: None,
            });
            continue;
        }
        diag.total_wearables += 1;
        let reason = classify_wearable(item.hash, status);
        match reason {
            None => diag.valid_count += 1,
            Some(r) => diag.blocked.push(BlockedItem { item, reason: r }),
        }
        diag.inspected.push(InspectedItem {
            item,
            piece_kind,
            status,
            wearable: true,
            reason,
        });
    }
    diag
}

/// Builds a 100% savegame-safe fix plan from `cur_items` and its [`Diagnosis`].
///
/// - Legitimate unowned unlocked vanilla Wardrobe items (`BlockReason::UnownedVanilla`) are queued
///   in `grant_vanilla` (never forged!).
/// - Truly restricted / armor / story-locked / non-catalog / NPC / pack items
///   (`BlockReason::RestrictedOrNonCatalog`) are queued in `strip_restricted`.
/// - Leftover unowned mod anti-reset anchors (`BlockReason::ModAnchor`) are queued in
///   `strip_anchors` **when at least 1 valid (or newly granted vanilla) Wardrobe wearable will
///   remain on the ped**; if stripping the anchor would leave 0 wearables (completely bare),
///   we keep the anchor to avoid RAGE9's 0-item jeans+tank fallback and set
///   `anchor_kept_because_bare = true` + `warn_bare_after_fix = true`.
pub fn plan_wardrobe_fix(cur_items: &[Item], diag: &Diagnosis) -> FixPlan {
    let mut plan = FixPlan::default();
    let mut grant_hashes = BTreeSet::new();
    let mut strip_hashes = BTreeSet::new();

    for &b in &diag.blocked {
        match b.reason {
            BlockReason::UnownedVanilla => {
                if grant_hashes.insert(b.item.hash) {
                    plan.grant_vanilla.push(b.item);
                }
            }
            BlockReason::RestrictedOrNonCatalog => {
                strip_hashes.insert(b.item.hash);
                plan.strip_restricted.push(b.item);
            }
            BlockReason::ModAnchor => {}
        }
    }

    // How many valid Wardrobe wearables will exist after granting vanilla items & stripping restricted ones?
    let remaining_valid_wearables = diag.valid_count + plan.grant_vanilla.len();
    for &b in &diag.blocked {
        if b.reason == BlockReason::ModAnchor {
            if remaining_valid_wearables > 0 {
                strip_hashes.insert(b.item.hash);
                plan.strip_anchors.push(b.item);
            } else {
                plan.anchor_kept_because_bare = true;
            }
        }
    }

    plan.warn_bare_after_fix = remaining_valid_wearables == 0;
    if !strip_hashes.is_empty() {
        plan.resulting_items = cur_items
            .iter()
            .copied()
            .filter(|i| !strip_hashes.contains(&i.hash))
            .collect();
        plan.resulting_items.sort_unstable_by_key(|i| (i.hash, i.variant));
        plan.resulting_items.dedup();
    }
    plan
}

/// Pure helper for **`Auto-Strip Mod Anchor on Wardrobe Open`**:
///
/// Returns `Some(cleaned_items)` if `cur_items` has BOTH:
/// 1. At least one leftover unowned mod anti-reset anchor (`shared::is_fallback_anchor(h)` and
///    `(h == 0x71FA_0D78 || !is_owned_valid(h))`), AND
/// 2. At least one other real non-anchor clothing/accessory wearable (`is_wearable(h)` and
///    `!shared::is_fallback_anchor(h)`).
///
/// Returns `None` when the ped is bare/unclothed (e.g. `bbc-mods` Naked or unclothed preset —
/// NEVER strips the only anti-reset anchor!) or when no unowned mod anchor is worn.
pub fn plan_auto_strip_anchor<W, O>(
    cur_items: &[Item],
    is_wearable: W,
    is_owned_valid: O,
) -> Option<Vec<Item>>
where
    W: Fn(u32) -> bool,
    O: Fn(u32) -> bool,
{
    let mut has_real_clothing = false;
    let mut unowned_anchors = BTreeSet::new();
    for &it in cur_items {
        if it.hash == 0 {
            continue;
        }
        if shared::is_fallback_anchor(it.hash) {
            if it.hash == 0x71FA_0D78 || !is_owned_valid(it.hash) {
                unowned_anchors.insert(it.hash);
            }
        } else if is_wearable(it.hash) {
            has_real_clothing = true;
        }
    }
    if !has_real_clothing || unowned_anchors.is_empty() {
        return None;
    }
    let mut out: Vec<Item> = cur_items
        .iter()
        .copied()
        .filter(|i| !unowned_anchors.contains(&i.hash))
        .collect();
    out.sort_unstable_by_key(|i| (i.hash, i.variant));
    out.dedup();
    (out != cur_items).then_some(out)
}

/// Picks the smallest unobtrusive **owned** Wardrobe jewelry accessory (`priority <= 3`: rings,
/// anklets, bracelets, watches — never necklaces, piercings, or bulky prio-6 gear) that is BOTH
/// owned in `CInventory` (`count > 0`) AND listed in the character's Wardrobe `CATALOG_TREE`
/// (and not restricted).
///
/// Used by `Outfit Tools` so unclothed presets prefer a real owned Wardrobe anchor over unowned
/// fallback hashes (`0xBD78_0BCC` / `0x71FA_0D78`).
pub fn pick_best_owned_anchor<R, P>(
    owned: &BTreeSet<u32>,
    listed: &BTreeSet<u32>,
    mut is_restricted: R,
    priority_of: P,
) -> Option<Item>
where
    R: FnMut(u32) -> bool,
    P: Fn(u32) -> Option<u8>,
{
    owned
        .iter()
        .copied()
        .filter(|&h| {
            h != 0
                && !shared::is_fallback_anchor(h)
                && listed.contains(&h)
                && !is_restricted(h)
        })
        .filter_map(|h| {
            let prio = priority_of(h)?;
            (prio <= 3).then_some((prio, h))
        })
        .min()
        .map(|(_, hash)| Item { hash, variant: 0 })
}

/// Live `CInventory` entry details for one clothing hash (`count` at `+0x18`, `style` at `+0x54`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OwnedEntry {
    pub count: i64,
    pub style: u32,
}

/// Result of granting a legitimate vanilla Wardrobe item into `CInventory`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrantOutcome {
    Granted,
    AlreadyOwned,
}

#[cfg(all(not(test), target_os = "windows", target_arch = "x86_64"))]
pub use runtime::*;

#[cfg(all(not(test), target_os = "windows", target_arch = "x86_64"))]
mod runtime {
    use super::*;
    use crate::shared::SafeMem;
    use viper_rt::link::game_base;
    use viper_rt::sys;

    /// `UIAppManager*` pointer (`0x0999_ABD8`) and `CHAN_SHOP_MENU` (`0x4CE0_2008`, Safehouse Wardrobe / shops).
    const RVA_UIAPP_MGR_PTR: usize = 0x0999_ABD8;
    const CHAN_SHOP_MENU: u32 = 0x4CE0_2008;

    /// Item database (`CItemDatabase*`), catalog tree (`CATALOG_TREE*`), and unlock manager (`UnlockManager*`).
    const DATABASE: usize = 0x0ABB_75A0;
    const SETS: usize = 0x0ABB_8E50;
    const UNLOCK_MGR_PTR: usize = 0x0A92_2F90;

    /// Catalog node array entry size (`0x18` bytes; item hash at `+0`).
    const ENTRY: usize = 0x18;
    const LISTS_MOST: u16 = 4096;

    /// Verified GTA VI `1.0.2.1` functions + prologue bytes.
    const LOOKUP: (u32, &[u8]) = (
        0x00B1_ED80,
        &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x89, 0xD6, 0x48, 0x89, 0xCF],
    );
    /// Verified in IDA: `0x044D_2510` checks bit 4 (`visible`), `0x0150_0390` checks bit 2 (`unlocked`).
    /// Note: `0x020F_4290` checks bit 8 which is default-FALSE when the unlock table is empty, so
    /// it MUST NOT be required here!
    const UNLOCKS_REQUIRED: [(u32, &[u8]); 2] = [
        (0x044D_2510, &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x3D]),
        (0x0150_0390, &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x3D]),
    ];
    const UNLOCK_HAS_ENTRY: (u32, &[u8]) = (0x0150_03E0, &[0x56, 0x53, 0x85, 0xD2, 0x74]);
    const INVENTORY: (u32, &[u8]) = (0x02ED_E700, &[0x48, 0x8B, 0x05]);
    const FACTORY: (u32, &[u8]) = (
        0x02EB_AE30,
        &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x8B, 0x79, 0x60],
    );
    const ID_FIND: (u32, &[u8]) = (
        0x0541_6470,
        &[0x48, 0x83, 0x3A, 0x00, 0x74, 0x18, 0x48, 0x83, 0x7A, 0x08, 0x00, 0x49, 0x89, 0xD0],
    );
    const ID_ADD: (u32, &[u8]) = (
        0x0179_1CF0,
        &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30],
    );
    const SET_COUNT: usize = 0x02EB_B700;
    const ADD_CHILD: usize = 0x02EB_B590;
    const ANY_SLOT: u32 = 0x1B69_504D;

    /// Deterministic non-colliding `"OTWD"` inventory item ID prefix (disjoint from Appearance Menu's `"AMWD"`).
    const ID_PREFIX: (u64, u64) = (0x8000_0000_0000_0000, 0x4F54_5744_0000_0000);

    fn valid_ptr(p: usize) -> bool {
        (0x1_0000..0x7FFF_FFFE_0000).contains(&p)
    }

    fn rd<T: Copy>(mem: &mut SafeMem, at: usize) -> Option<T> {
        mem.get(at)
    }

    fn write_bytes(at: usize, data: &[u8]) -> bool {
        if !valid_ptr(at) || data.is_empty() {
            return false;
        }
        let Some(end) = at.checked_add(data.len()) else {
            return false;
        };
        let mut p = at;
        while p < end {
            let Some(r) = sys::query(p).filter(|r| r.writable()) else {
                return false;
            };
            let hi = r.base.saturating_add(r.size);
            if hi <= p {
                return false;
            }
            p = hi;
        }
        // SAFETY: range verified committed and writable via `sys::query`.
        unsafe {
            core::ptr::copy_nonoverlapping(data.as_ptr(), at as *mut u8, data.len());
        }
        true
    }

    fn starts(mem: &mut SafeMem, f: (u32, &[u8]), allow_hooked: bool) -> bool {
        let base = game_base();
        if base == 0 {
            return false;
        }
        let addr = base + f.0 as usize;
        if allow_hooked {
            if matches!(rd::<u8>(mem, addr), Some(0xE9 | 0xFF)) {
                return true;
            }
        }
        for (i, &want) in f.1.iter().enumerate() {
            if rd::<u8>(mem, addr + i) != Some(want) {
                return false;
            }
        }
        true
    }

    fn array(mem: &mut SafeMem, at: usize) -> Option<(usize, u16)> {
        let p = rd::<usize>(mem, at)?;
        let n = rd::<u16>(mem, at + 8)?;
        if n == 0 {
            return Some((0, 0));
        }
        (valid_ptr(p) && p % 4 == 0).then_some((p, n))
    }

    fn find_sorted(mem: &mut SafeMem, table: usize, count: u16, len: usize, key: u32) -> Option<(usize, bool)> {
        let (mut lo, mut hi) = (0usize, count as usize);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if rd::<u32>(mem, table + mid * len)? < key {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        Some((lo, lo < count as usize && rd::<u32>(mem, table + lo * len)? == key))
    }

    /// Read-only check whether GTA VI's native `SHOP_MENU` (`0x4CE0_2008`, Safehouse Wardrobe /
    /// shops) `UIApp` is currently active on screen (`state == 2`).
    pub fn is_shop_menu_active() -> bool {
        let base = game_base();
        if base == 0 {
            return false;
        }
        let mut mem = SafeMem::default();
        let Some(mgr) = rd::<usize>(&mut mem, base + RVA_UIAPP_MGR_PTR).filter(|&p| valid_ptr(p)) else {
            return false;
        };
        let Some(entries) = rd::<usize>(&mut mem, mgr + 0x20).filter(|&p| valid_ptr(p)) else {
            return false;
        };
        let count = rd::<u16>(&mut mem, mgr + 0x28).unwrap_or(0).min(64) as usize;
        for i in 0..count {
            if rd::<u32>(&mut mem, entries + i * 16) == Some(CHAN_SHOP_MENU) {
                if let Some(app) = rd::<usize>(&mut mem, entries + i * 16 + 8).filter(|&p| valid_ptr(p)) {
                    return rd::<u8>(&mut mem, app + 0x3A) == Some(2);
                }
            }
        }
        false
    }

    fn catalog_nodes(mem: &mut SafeMem, at: usize) -> Vec<usize> {
        let Some((p, n)) = array(mem, at).filter(|a| a.1 < LISTS_MOST) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(n as usize);
        for i in 0..n as usize {
            if let Some(node) = rd::<usize>(mem, p + i * 8) {
                if valid_ptr(node) && rd::<u32>(mem, node).is_some() {
                    out.push(node);
                }
            }
        }
        out
    }

    /// Returns every clothing/accessory item hash listed in `model`'s native Wardrobe catalog
    /// (`CATALOG_TREE = 0x0ABB_8E50`, outside `NODE_OUTFITS = 0x0EBA_FD9B`).
    pub fn listed_wardrobe_items(model: u64) -> BTreeSet<u32> {
        let mut out = BTreeSet::new();
        let base = game_base();
        if base == 0 {
            return out;
        }
        let Some(wardrobe) = WARDROBES.iter().find(|w| w.0 == model).map(|w| w.1) else {
            return out;
        };
        let mut mem = SafeMem::default();
        let Some(db) = rd::<usize>(&mut mem, base + SETS).filter(|&p| valid_ptr(p)) else {
            return out;
        };
        let Some((sets, n)) = array(&mut mem, db + 0x10).filter(|a| a.1 < LISTS_MOST) else {
            return out;
        };
        for i in 0..n as usize {
            let set = sets + i * 0x28;
            if rd::<u32>(&mut mem, set) != Some(wardrobe) {
                continue;
            }
            let mut open: Vec<(usize, u32)> = catalog_nodes(&mut mem, set + 8)
                .into_iter()
                .map(|n| (n, 0))
                .collect();
            let mut left = 4096u32;
            while let Some((node, depth)) = open.pop() {
                left -= 1;
                if left == 0 {
                    break;
                }
                if rd::<u32>(&mut mem, node).is_none_or(|k| k == NODE_OUTFITS) {
                    continue;
                }
                if let Some((at, count)) = array(&mut mem, node + 0x28).filter(|a| a.1 > 0 && a.1 < LISTS_MOST) {
                    for k in 0..count as usize {
                        if let Some(h) = rd::<u32>(&mut mem, at + k * ENTRY) {
                            if h != 0 {
                                out.insert(h);
                            }
                        }
                    }
                }
                if depth < 10 {
                    open.extend(
                        catalog_nodes(&mut mem, node + 0x18)
                            .into_iter()
                            .map(|n| (n, depth + 1)),
                    );
                }
            }
        }
        out
    }

    struct ClothesInventory {
        inventory: usize,
        part: usize,
        items: Vec<usize>,
    }

    fn clothes_inventory(mem: &mut SafeMem) -> Option<ClothesInventory> {
        let base = game_base();
        if base == 0 || !starts(mem, INVENTORY, false) {
            return None;
        }
        // SAFETY: `INVENTORY` prologue verified; takes no args and returns active player's `CInventory*`.
        let f: unsafe extern "win64" fn() -> usize = unsafe { core::mem::transmute(base + INVENTORY.0 as usize) };
        let inventory = unsafe { f() };
        if !valid_ptr(inventory) {
            return None;
        }
        let part = rd::<usize>(mem, inventory + 0x90).filter(|&p| valid_ptr(p))?;
        let (list, n) = array(mem, part + 8).filter(|a| a.1 <= 8192)?;
        let items = (0..n as usize)
            .filter_map(|i| rd::<usize>(mem, list + i * 8))
            .filter(|&p| valid_ptr(p))
            .collect();
        Some(ClothesInventory { inventory, part, items })
    }

    fn inventory_item_hash(mem: &mut SafeMem, item: usize) -> Option<u32> {
        let info = rd::<usize>(mem, item + 0x38).filter(|&p| valid_ptr(p))?;
        rd::<u32>(mem, info + 8)
    }

    /// Reads `CInventoryItem + 0x18` (verified in IDA `SET_COUNT = 0x142EBB700`: `*(_QWORD *)(a1 + 24) = a2`).
    fn inventory_item_count(mem: &mut SafeMem, item: usize) -> i64 {
        rd::<i64>(mem, item + 0x18).unwrap_or(0)
    }

    fn inventory_item_style(mem: &mut SafeMem, item: usize) -> u32 {
        rd::<u32>(mem, item + 0x54).unwrap_or(0)
    }

    /// Returns a map of every clothing item hash present in the active player's `CInventory`
    /// (`*(inv + 0x90)`) to its highest observed `(count, style)`.
    pub fn owned_inventory_entries() -> BTreeMap<u32, OwnedEntry> {
        let mut mem = SafeMem::default();
        let Some(c) = clothes_inventory(&mut mem) else {
            return BTreeMap::new();
        };
        let mut out: BTreeMap<u32, OwnedEntry> = BTreeMap::new();
        for &item in &c.items {
            let Some(hash) = inventory_item_hash(&mut mem, item) else {
                continue;
            };
            let count = inventory_item_count(&mut mem, item);
            let style = inventory_item_style(&mut mem, item);
            out.entry(hash)
                .and_modify(|e| {
                    if count > e.count {
                        e.count = count;
                        e.style = style;
                    }
                })
                .or_insert(OwnedEntry { count, style });
        }
        out
    }

    /// Returns every clothing item hash currently owned (`count > 0`) in the active player's
    /// `CInventory` (`*(inv + 0x90)`).
    pub fn owned_inventory_items() -> BTreeSet<u32> {
        owned_inventory_entries()
            .into_iter()
            .filter_map(|(h, e)| (e.count > 0).then_some(h))
            .collect()
    }

    fn lookup_item_info(mem: &mut SafeMem, hash: u32) -> Option<usize> {
        let base = game_base();
        if base == 0 || hash == 0 || !starts(mem, LOOKUP, true) {
            return None;
        }
        let mgr = rd::<usize>(mem, base + DATABASE).filter(|&p| valid_ptr(p))?;
        // SAFETY: `LOOKUP` prologue verified (or chained hook); read-only `CItemDatabase::Lookup`.
        let f: unsafe extern "win64" fn(usize, u32) -> usize =
            unsafe { core::mem::transmute(base + LOOKUP.0 as usize) };
        let info = unsafe { f(mgr, hash) };
        valid_ptr(info).then_some(info)
    }

    fn is_item_unlocked(mem: &mut SafeMem, hash: u32) -> bool {
        let base = game_base();
        if base == 0 || hash == 0 {
            return true;
        }
        // Only treat an item as locked if it actually has an explicit entry in `UnlockManager`!
        // Pass `a3 = 0` to `0x0150_03E0` (verified in IDA: `a3 = 1` bypasses hash table lookup
        // and falsely claims every hash has an entry!).
        if !starts(mem, UNLOCK_HAS_ENTRY, false) {
            return true;
        }
        let Some(mgr) = rd::<usize>(mem, base + UNLOCK_MGR_PTR).filter(|&p| valid_ptr(p)) else {
            return true;
        };
        // If `*(mgr + 4) == 0`, the unlock table is empty -> starter/default items are unlocked.
        if rd::<u32>(mem, mgr + 4).unwrap_or(0) == 0 {
            return true;
        }
        // SAFETY: `UNLOCK_HAS_ENTRY` prologue verified; read-only hash table membership query.
        let has_entry: unsafe extern "win64" fn(usize, u32, u8) -> u8 =
            unsafe { core::mem::transmute(base + UNLOCK_HAS_ENTRY.0 as usize) };
        if unsafe { has_entry(mgr, hash, 0) } == 0 {
            return true;
        }
        for &u in &UNLOCKS_REQUIRED {
            if !starts(mem, u, true) {
                continue;
            }
            // SAFETY: unlock check prologue verified (or chained hook); read-only query.
            let f: unsafe extern "win64" fn(u32, u32) -> u8 =
                unsafe { core::mem::transmute(base + u.0 as usize) };
            if unsafe { f(hash, 0) } == 0 {
                return false;
            }
        }
        true
    }

    /// Inspects one item hash against live `CItemDatabase`, `CItemInfo + 0x18` bits 0 & 3,
    /// `CATALOG_TREE`, `CInventory` (`count > 0`), and `UnlockManager` (bits 2 & 4).
    pub fn inspect_item_live(
        hash: u32,
        piece_kind: Option<u32>,
        listed: &BTreeSet<u32>,
        owned: &BTreeMap<u32, OwnedEntry>,
        extra_restricted: bool,
    ) -> ItemStatus {
        let mut mem = SafeMem::default();
        let info = lookup_item_info(&mut mem, hash);
        let in_item_db = info.is_some();
        let raw_flags = info
            .and_then(|p| rd::<u32>(&mut mem, p + 0x18))
            .unwrap_or(0);
        let item_db_kind = info.and_then(|p| rd::<u32>(&mut mem, p + 0x0C)).filter(|&k| k != 0);
        // Verified at `0x142ebdc27` / `0x142ebd891` / `0x14333a450`: bits 0 & 3 must both be 0.
        let flag_valid = in_item_db && (raw_flags & CITEM_RESTRICTED_MASK) == 0;
        let in_catalog = listed.contains(&hash);
        let owned_entry = owned.get(&hash).copied();
        let inventory_count = owned_entry.map_or(0, |e| e.count);
        let inventory_style = owned_entry.map(|e| e.style);
        let in_inventory = inventory_count > 0;
        let unlocked = is_item_unlocked(&mut mem, hash);
        let restricted_activity = extra_restricted
            || is_restricted_activity_hash(hash)
            || piece_kind.is_some_and(is_restricted_kind)
            || item_db_kind.is_some_and(is_restricted_kind);
        ItemStatus {
            in_item_db,
            raw_flags,
            item_db_kind,
            flag_valid,
            in_catalog,
            in_inventory,
            inventory_count,
            inventory_style,
            unlocked,
            restricted_activity,
        }
    }

    fn by_id(core: usize, id: usize) -> usize {
        let base = game_base();
        // SAFETY: caller verified `ID_FIND` prologue and `core` validity.
        let f: unsafe extern "win64" fn(usize, usize) -> usize =
            unsafe { core::mem::transmute(base + ID_FIND.0 as usize) };
        unsafe { f(core, id) }
    }

    fn slot_of(mem: &mut SafeMem, info: usize) -> Option<u32> {
        let base = game_base();
        let mgr = rd::<usize>(mem, base + DATABASE).filter(|&p| valid_ptr(p))?;
        let kind = rd::<u32>(mem, info + 0x0C)?;
        let (kinds, n) = array(mem, mgr + 8)?;
        let (i, there) = find_sorted(mem, kinds, n, 0x38, kind)?;
        let (slots, n) = array(mem, kinds + i * 0x38 + 0x28).filter(|a| there && a.1 > 0 && a.1 < 16)?;
        (0..n as usize)
            .filter_map(|idx| rd::<u32>(mem, slots + idx * 4))
            .find(|&s| s != ANY_SLOT && s != 0)
    }

    #[repr(C, align(16))]
    struct Order([u8; 0x100]);

    #[repr(C, align(16))]
    struct Place {
        groups: usize,
        room: u32,
        index: u32,
        new: u8,
        pad: [u8; 47],
    }

    /// Cleanly grants a **legitimate vanilla Wardrobe item** into the active player's `CInventory`.
    ///
    /// **100% savegame-safe**: strictly refuses any item that is NOT already listed in `model`'s
    /// `CATALOG_TREE` or does NOT have a real, non-restricted `CItemDatabase` row (`(flags & 9) == 0`).
    /// Never forges non-catalog / NPC / custom-pack hashes into `CInventory`!
    pub fn grant_vanilla_inventory_item(
        model: u64,
        hash: u32,
        style: u32,
        listed: &BTreeSet<u32>,
    ) -> Result<GrantOutcome, &'static str> {
        let base = game_base();
        if base == 0 {
            return Err("no game");
        }
        if shared::is_fallback_anchor(hash) || is_restricted_activity_hash(hash) || !listed.contains(&hash) {
            return Err("not a vanilla wardrobe item");
        }
        let mut mem = SafeMem::default();
        if !starts(&mut mem, FACTORY, false)
            || !starts(&mut mem, INVENTORY, false)
            || !starts(&mut mem, ID_FIND, false)
            || !starts(&mut mem, ID_ADD, false)
        {
            return Err("unsupported game build");
        }
        let info = lookup_item_info(&mut mem, hash).ok_or("no item db row")?;
        let flags = rd::<u32>(&mut mem, info + 0x18).ok_or("no flags")?;
        if (flags & CITEM_RESTRICTED_MASK) != 0 {
            return Err("restricted item flag");
        }
        if rd::<u32>(&mut mem, info + 0x0C).is_some_and(is_restricted_kind) {
            return Err("restricted item kind");
        }
        let c = clothes_inventory(&mut mem).ok_or("no inventory")?;
        let method = |mem: &mut SafeMem, obj: usize, at: usize| {
            let vt = rd::<usize>(mem, obj).filter(|&p| valid_ptr(p))?;
            rd::<usize>(mem, vt + at)
        };
        if let Some(&have) = c
            .items
            .iter()
            .find(|&&i| inventory_item_hash(&mut mem, i) == Some(hash))
        {
            let mut restored_count = false;
            if inventory_item_count(&mut mem, have) <= 0
                && method(&mut mem, have, 0x80) == Some(base + SET_COUNT)
            {
                // SAFETY: verified `CInventoryItem` vtable slot `0x80 == SET_COUNT`.
                unsafe {
                    let set_count: unsafe extern "win64" fn(usize, u64) =
                        core::mem::transmute(base + SET_COUNT);
                    set_count(have, 1);
                }
                restored_count = true;
            }
            if style != 0 && rd::<u32>(&mut mem, have + 0x54) != Some(style) {
                let _ = write_bytes(have + 0x54, &style.to_le_bytes());
            }
            return Ok(if restored_count {
                GrantOutcome::Granted
            } else {
                GrantOutcome::AlreadyOwned
            });
        }
        let slot = slot_of(&mut mem, info).ok_or("no slot")?;
        let core = [rd::<usize>(&mut mem, c.inventory + 0x10).unwrap_or(0), c.inventory]
            .into_iter()
            .filter(|&p| {
                valid_ptr(p)
                    && rd::<u32>(&mut mem, p + 0x60).is_some_and(|n| n > 0 && n < 0x100_0000)
                    && rd::<usize>(&mut mem, p + 0x68)
                        .filter(|&g| valid_ptr(g))
                        .and_then(|g| rd::<u64>(&mut mem, g))
                        .is_some()
            })
            .find(|&p| by_id(p, c.part + 0x20) == c.part)
            .ok_or("no id table")?;

        if method(&mut mem, c.part, 0x48) != Some(base + ADD_CHILD) {
            return Err("unexpected container vtable");
        }
        let mut order = Order([0u8; 0x100]);
        order.0[..8].copy_from_slice(&ID_PREFIX.0.to_le_bytes());
        order.0[8..16].copy_from_slice(&(ID_PREFIX.1 | u64::from(hash)).to_le_bytes());
        order.0[0x38..0x3C].copy_from_slice(&hash.to_le_bytes());
        order.0[0x3C..0x40].copy_from_slice(&slot.to_le_bytes());
        order.0[0x60..0x68].copy_from_slice(&info.to_le_bytes());
        if by_id(core, order.0.as_ptr() as usize) != 0 {
            return Ok(GrantOutcome::AlreadyOwned);
        }
        let kind = rd::<u32>(&mut mem, info + 0x0C);
        let mut half = 0u32;
        for &i in &c.items {
            let item_kind = rd::<usize>(&mut mem, i + 0x38)
                .filter(|&f| valid_ptr(f))
                .and_then(|f| rd::<u32>(&mut mem, f + 0x0C));
            if item_kind == kind {
                if let Some(p) = rd::<[u32; 2]>(&mut mem, i + 0x50) {
                    if p[1] != 0 {
                        half = p[0];
                        break;
                    }
                }
            }
        }

        // SAFETY: every prologue & vtable slot verified against GTA VI 1.0.2.1; `hash` verified in
        // `CItemDatabase` (non-restricted) and `model`'s `CATALOG_TREE`.
        let _ = model;
        unsafe {
            let make: unsafe extern "win64" fn(*mut u8) -> usize =
                core::mem::transmute(base + FACTORY.0 as usize);
            let item = make(order.0.as_mut_ptr());
            if !valid_ptr(item) || method(&mut mem, item, 0x80) != Some(base + SET_COUNT) {
                return Err("factory failed");
            }
            let set_count: unsafe extern "win64" fn(usize, u64) =
                core::mem::transmute(base + SET_COUNT);
            set_count(item, 1);
            let _ = write_bytes(item + 0x40, &slot.to_le_bytes());
            let _ = write_bytes(item + 0x50, &half.to_le_bytes());
            let _ = write_bytes(item + 0x54, &style.to_le_bytes());
            let add: unsafe extern "win64" fn(usize, usize, u32) -> u8 =
                core::mem::transmute(base + ADD_CHILD);
            if add(c.part, item, slot) == 0 {
                return Err("container refused item");
            }
            let enter: unsafe extern "win64" fn(usize, *mut Place, usize) =
                core::mem::transmute(base + ID_ADD.0 as usize);
            let mut p = Place {
                groups: 0,
                room: 0,
                index: 0,
                new: 0,
                pad: [0; 47],
            };
            enter(core + 0x60, &mut p, item + 0x20);
            if p.new == 0 || !valid_ptr(p.groups) || p.index >= p.room {
                return Err("id table insert failed");
            }
            let id = rd::<[u8; 16]>(&mut mem, item + 0x20).ok_or("missing item id")?;
            let place = p.groups + (p.index as usize >> 4) * 0x190 + (p.index as usize & 0xF) * 0x18;
            if !write_bytes(place + 0x10, &id) || !write_bytes(place + 0x20, &item.to_le_bytes()) {
                return Err("id table write failed");
            }
            if by_id(core, item + 0x20) != item {
                return Err("id verification failed");
            }
        }
        Ok(GrantOutcome::Granted)
    }

    /// Finds the smallest already-owned tiny Wardrobe jewelry anchor (`priority <= 3`: rings,
    /// anklets, bracelets, watches) in the active player's `CInventory` (`count > 0`) +
    /// `CATALOG_TREE` so unclothed outfits don't need unowned fallback hashes (`0xBD78_0BCC` / `0x71FA_0D78`).
    pub fn best_owned_anchor_live<P>(model: u64, priority_of: P) -> Option<Item>
    where
        P: Fn(u32) -> Option<u8>,
    {
        let owned = owned_inventory_items();
        if owned.is_empty() {
            return None;
        }
        let listed = listed_wardrobe_items(model);
        if listed.is_empty() {
            return None;
        }
        let mut mem = SafeMem::default();
        pick_best_owned_anchor(
            &owned,
            &listed,
            |h| {
                if is_restricted_activity_hash(h) {
                    return true;
                }
                let Some(info) = lookup_item_info(&mut mem, h) else {
                    return true;
                };
                if rd::<u32>(&mut mem, info + 0x0C).is_some_and(is_restricted_kind) {
                    return true;
                }
                if rd::<u32>(&mut mem, info + 0x18).is_none_or(|flags| (flags & CITEM_RESTRICTED_MASK) != 0) {
                    return true;
                }
                !is_item_unlocked(&mut mem, h)
            },
            priority_of,
        )
    }
}

#[cfg(not(all(not(test), target_os = "windows", target_arch = "x86_64")))]
pub use stub::*;

#[cfg(not(all(not(test), target_os = "windows", target_arch = "x86_64")))]
mod stub {
    use super::*;

    pub fn is_shop_menu_active() -> bool {
        false
    }

    pub fn listed_wardrobe_items(_model: u64) -> BTreeSet<u32> {
        BTreeSet::new()
    }

    pub fn owned_inventory_entries() -> BTreeMap<u32, OwnedEntry> {
        BTreeMap::new()
    }

    pub fn owned_inventory_items() -> BTreeSet<u32> {
        BTreeSet::new()
    }

    pub fn inspect_item_live(
        _hash: u32,
        _piece_kind: Option<u32>,
        _listed: &BTreeSet<u32>,
        _owned: &BTreeMap<u32, OwnedEntry>,
        _extra_restricted: bool,
    ) -> ItemStatus {
        ItemStatus::default()
    }

    pub fn grant_vanilla_inventory_item(
        _model: u64,
        _hash: u32,
        _style: u32,
        _listed: &BTreeSet<u32>,
    ) -> Result<GrantOutcome, &'static str> {
        Err("no game")
    }

    pub fn best_owned_anchor_live<P>(_model: u64, _priority_of: P) -> Option<Item>
    where
        P: Fn(u32) -> Option<u8>,
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::collections::BTreeMap;
    use alloc::vec;

    const KIND_BODY_UPPERS: u32 = 0x3817_131D;
    const KIND_GENITALS: u32 = 0x2A7A_13A4;
    const KIND_HAIR: u32 = 0x864B_03AE;
    const KIND_HEM_PRESET: u32 = 0x7689_01BC;
    const KIND_SHIRTS: u32 = 0x1B3E_549C;
    const KIND_PANTS: u32 = 0x1D4C_528A;
    const KIND_HATS: u32 = 0x9925_C067;
    const KIND_ARMOR_TORSO: u32 = 0xF8BB_65BE;
    const KIND_PIERCINGS: u32 = 0x1B2A_E76C;

    fn item(hash: u32, variant: u32) -> Item {
        Item { hash, variant }
    }

    fn valid_status(kind: u32) -> ItemStatus {
        ItemStatus {
            in_item_db: true,
            raw_flags: 0,
            item_db_kind: Some(kind),
            flag_valid: true,
            in_catalog: true,
            in_inventory: true,
            inventory_count: 1,
            inventory_style: Some(0),
            unlocked: true,
            restricted_activity: false,
        }
    }

    #[test]
    fn diagnoses_mod_anchor_unowned_vanilla_and_restricted_separately() {
        let body = item(0x9001, 0);
        let shirt = item(0x2001, 0); // valid owned vanilla
        let pants = item(0x3001, 0); // unowned vanilla (in DB + catalog + unlocked, not in inventory)
        let npc_hat = item(0x1001, 0); // NPC piece (not in DB, not in catalog)
        let restricted_item = item(0x2002, 0); // in DB + catalog, but bit 0 restricted (`flag_valid = false`)
        let lucia_prison_anklet = item(0x71FA_0D78, 0); // unowned mod anti-reset anchor!
        let cur = vec![body, shirt, pants, npc_hat, restricted_item, lucia_prison_anklet];

        let kind_of = |h: u32| match h {
            0x9001 => Some(KIND_BODY_UPPERS),
            0x2001 | 0x2002 => Some(KIND_SHIRTS),
            0x3001 => Some(KIND_PANTS),
            0x1001 => Some(KIND_HATS),
            _ => None,
        };
        let status_of = |h: u32, _k: Option<u32>| match h {
            0x2001 => valid_status(KIND_SHIRTS),
            0x3001 => ItemStatus {
                in_inventory: false,
                inventory_count: 0,
                ..valid_status(KIND_PANTS)
            },
            0x1001 => ItemStatus::default(),
            0x2002 => ItemStatus {
                raw_flags: 1,
                flag_valid: false,
                ..valid_status(KIND_SHIRTS)
            },
            0x71FA_0D78 => ItemStatus::default(),
            _ => ItemStatus::default(),
        };

        let diag = diagnose_outfit(&cur, kind_of, status_of);
        assert_eq!(diag.total_wearables, 5);
        assert_eq!(diag.valid_count, 1);
        assert_eq!(diag.mod_anchors(), 1);
        assert_eq!(diag.unowned_vanilla(), 1);
        assert_eq!(diag.restricted_or_non_catalog(), 2);
        assert_eq!(diag.inspected.len(), 6);
        assert!(!diag.is_saveable());
        assert!(!diag.is_bare());

        let plan = plan_wardrobe_fix(&cur, &diag);
        assert_eq!(plan.grant_vanilla, vec![pants]);
        assert_eq!(plan.strip_anchors, vec![lucia_prison_anklet]);
        assert_eq!(plan.strip_restricted, vec![npc_hat, restricted_item]);
        assert!(!plan.warn_bare_after_fix);
        assert!(!plan.anchor_kept_because_bare);
        assert!(plan.needs_apply());
        assert!(plan.resulting_items.contains(&body));
        assert!(plan.resulting_items.contains(&shirt));
        assert!(plan.resulting_items.contains(&pants));
        assert!(!plan.resulting_items.contains(&lucia_prison_anklet));
        assert!(!plan.resulting_items.contains(&npc_hat));
        assert!(!plan.resulting_items.contains(&restricted_item));
    }

    #[test]
    fn jason_catches_armor_bit3_restricted_story_locked_count0_and_activity_without_flagging_body_or_hem_presets() {
        let jason_body = item(0x9001, 0);
        let jason_hair = item(0x9002, 0);
        let jason_genitals = item(0x7D49_E472, 0x44E2_1C90);
        let hem_preset = item(0x9003, 0); // RAGE9 drape helper (`hempresets`) — NOT a Wardrobe blocker!
        let valid_shirt = item(0x2001, 0);
        let armor_vest = item(0x4001, 0); // `armortorso` (previously skipped by default-deny `is_clothing_item`!)
        let bit3_story_pants = item(0x4002, 0); // `CItemInfo + 0x18` bit 3 (`0x8`) set (IDA `0x14333a450`)!
        let story_locked_hat = item(0x4003, 0); // in DB + catalog + inventory, but locked in UnlockManager!
        let count_zero_piercing = item(0x4004, 0); // `piercings` kind, in DB + catalog + unlocked, `count == 0`!
        let jason_workout = item(0x5A9A_00A4, 0); // whole activity outfit (no piece_slots entry!)
        let jason_bangle = item(0xBD78_0BCC, 0); // lingering unowned Jason anti-reset anchor

        let cur = vec![
            jason_body,
            jason_hair,
            jason_genitals,
            hem_preset,
            valid_shirt,
            armor_vest,
            bit3_story_pants,
            story_locked_hat,
            count_zero_piercing,
            jason_workout,
            jason_bangle,
        ];

        let kind_of = |h: u32| match h {
            0x9001 => Some(KIND_BODY_UPPERS),
            0x9002 => Some(KIND_HAIR),
            0x7D49_E472 => Some(KIND_GENITALS),
            0x9003 => Some(KIND_HEM_PRESET),
            0x2001 => Some(KIND_SHIRTS),
            0x4001 => Some(KIND_ARMOR_TORSO),
            0x4002 => Some(KIND_PANTS),
            0x4003 => Some(KIND_HATS),
            0x4004 => Some(KIND_PIERCINGS),
            _ => None,
        };
        let status_of = |h: u32, k: Option<u32>| match h {
            0x2001 => valid_status(KIND_SHIRTS),
            0x4001 => ItemStatus {
                restricted_activity: k.is_some_and(is_restricted_kind),
                ..valid_status(KIND_ARMOR_TORSO)
            },
            0x4002 => ItemStatus {
                raw_flags: 0x8,
                flag_valid: false,
                ..valid_status(KIND_PANTS)
            },
            0x4003 => ItemStatus {
                unlocked: false,
                ..valid_status(KIND_HATS)
            },
            0x4004 => ItemStatus {
                in_inventory: false,
                inventory_count: 0,
                ..valid_status(KIND_PIERCINGS)
            },
            0x5A9A_00A4 => ItemStatus {
                restricted_activity: true,
                ..ItemStatus::default()
            },
            0xBD78_0BCC => ItemStatus::default(),
            _ => ItemStatus::default(),
        };

        let diag = diagnose_outfit(&cur, kind_of, status_of);
        // 4 non-wearables skipped (body, hair, genitals, hem_preset); 7 wearables inspected!
        assert_eq!(diag.total_wearables, 7);
        assert_eq!(diag.valid_count, 1);
        assert_eq!(diag.mod_anchors(), 1);
        assert_eq!(diag.unowned_vanilla(), 1);
        assert_eq!(diag.restricted_or_non_catalog(), 4);

        let plan = plan_wardrobe_fix(&cur, &diag);
        assert_eq!(plan.grant_vanilla, vec![count_zero_piercing]);
        assert_eq!(plan.strip_anchors, vec![jason_bangle]);
        assert_eq!(
            plan.strip_restricted,
            vec![armor_vest, bit3_story_pants, story_locked_hat, jason_workout]
        );
        // Body, hair, genitals, hem_preset, valid_shirt, and granted piercing ALL preserved!
        assert!(plan.resulting_items.contains(&jason_body));
        assert!(plan.resulting_items.contains(&jason_hair));
        assert!(plan.resulting_items.contains(&jason_genitals));
        assert!(plan.resulting_items.contains(&hem_preset));
        assert!(plan.resulting_items.contains(&valid_shirt));
        assert!(plan.resulting_items.contains(&count_zero_piercing));
        assert!(!plan.resulting_items.contains(&armor_vest));
        assert!(!plan.resulting_items.contains(&bit3_story_pants));
        assert!(!plan.resulting_items.contains(&story_locked_hat));
        assert!(!plan.resulting_items.contains(&jason_workout));
        assert!(!plan.resulting_items.contains(&jason_bangle));
    }

    #[test]
    fn fix_plan_never_forges_non_catalog_or_restricted_items_into_grant_list() {
        let body = item(0x9001, 0);
        let shower_towel = item(0x4A19_048D, 0); // Jason's shower towel
        let npc_jacket = item(0x2099, 0);
        let restricted_flag = item(0x2098, 0);
        let cur = vec![body, shower_towel, npc_jacket, restricted_flag];

        let diag = diagnose_outfit(
            &cur,
            |h| match h {
                0x9001 => Some(KIND_BODY_UPPERS),
                0x2099 | 0x2098 => Some(KIND_SHIRTS),
                _ => None,
            },
            |h, _| match h {
                0x4A19_048D => ItemStatus {
                    in_item_db: true,
                    flag_valid: true,
                    in_catalog: false,
                    in_inventory: false,
                    unlocked: true,
                    restricted_activity: true,
                    ..ItemStatus::default()
                },
                0x2098 => ItemStatus {
                    in_item_db: true,
                    raw_flags: 1,
                    flag_valid: false,
                    in_catalog: true,
                    in_inventory: false,
                    unlocked: true,
                    restricted_activity: false,
                    ..ItemStatus::default()
                },
                _ => ItemStatus::default(),
            },
        );
        let plan = plan_wardrobe_fix(&cur, &diag);
        assert!(plan.grant_vanilla.is_empty(), "must NEVER grant non-catalog or restricted items");
        assert_eq!(plan.strip_restricted.len(), 3);
        assert!(plan.warn_bare_after_fix);
        assert_eq!(plan.resulting_items, vec![body]);
    }

    #[test]
    fn bare_ped_with_only_mod_anchor_keeps_anchor_to_prevent_jeans_tank_reset() {
        let body = item(0x9001, 0);
        let jason_bangle = item(0xBD78_0BCC, 0);
        let cur = vec![body, jason_bangle];

        let diag = diagnose_outfit(
            &cur,
            |h| (h == 0x9001).then_some(KIND_BODY_UPPERS),
            |_, _| ItemStatus::default(),
        );
        assert_eq!(diag.total_wearables, 1);
        assert_eq!(diag.mod_anchors(), 1);
        assert!(!diag.is_saveable());

        let plan = plan_wardrobe_fix(&cur, &diag);
        assert!(plan.strip_anchors.is_empty());
        assert!(plan.anchor_kept_because_bare);
        assert!(plan.warn_bare_after_fix);
        assert!(!plan.needs_apply());
    }

    #[test]
    fn auto_strip_anchor_on_wardrobe_open_strips_only_when_real_clothes_worn() {
        let body = item(0x9001, 0);
        let shirt = item(0x2001, 0);
        let lucia_anklet = item(0x71FA_0D78, 0);
        let jason_bangle = item(0xBD78_0BCC, 0);

        // 1. Bare ped wearing ONLY mod anchor -> None (never strip and break naked preset!)
        let bare = vec![body, lucia_anklet];
        assert_eq!(plan_auto_strip_anchor(&bare, |h| h != body.hash, |_| false), None);

        // 2. Clothed ped with lingering unowned Lucia prison anklet -> strips anklet cleanly!
        let clothed_with_anchor = vec![body, shirt, lucia_anklet];
        let cleaned = plan_auto_strip_anchor(&clothed_with_anchor, |h| h != body.hash, |_| false)
            .expect("must strip lingering unowned mod anchor when real clothes are worn");
        assert_eq!(cleaned, vec![shirt, body]);

        // 3. Clothed Jason with unowned bangle -> strips bangle cleanly!
        let jason_clothed = vec![body, shirt, jason_bangle];
        let cleaned_j = plan_auto_strip_anchor(&jason_clothed, |h| h != body.hash, |_| false)
            .expect("must strip lingering Jason bangle when real clothes are worn");
        assert_eq!(cleaned_j, vec![shirt, body]);

        // 4. Clothed Jason where bangle IS legitimately owned -> None (leave owned jewelry alone!)
        assert_eq!(
            plan_auto_strip_anchor(&jason_clothed, |h| h != body.hash, |h| h == jason_bangle.hash),
            None
        );

        // 5. Lucia prison anklet is ALWAYS restricted even if somehow marked owned!
        assert!(plan_auto_strip_anchor(&clothed_with_anchor, |h| h != body.hash, |_| true).is_some());
    }

    #[test]
    fn pick_best_owned_anchor_prefers_tiny_owned_wardrobe_jewelry_and_excludes_fallbacks_and_bulky() {
        let mut owned = BTreeSet::new();
        let mut listed = BTreeSet::new();
        let mut anchors = BTreeMap::new();

        // Fallback anchor (even if somehow in owned/listed, excluded by pick_best_owned_anchor)
        owned.insert(0x71FA_0D78);
        listed.insert(0x71FA_0D78);
        anchors.insert(0x71FA_0D78, 1);

        // Bulky prio-6 sunglasses (owned + listed, must NOT be picked!)
        owned.insert(0x6010);
        listed.insert(0x6010);
        anchors.insert(0x6010, 6);

        // Owned prio-1 anklet that is restricted (`flag_valid = false`) -> skipped
        owned.insert(0x6020);
        listed.insert(0x6020);
        anchors.insert(0x6020, 1);

        // Unowned prio-0 ring (listed, NOT owned) -> skipped
        listed.insert(0x6030);
        anchors.insert(0x6030, 0);

        // Owned + listed prio-2 bracelet -> valid!
        owned.insert(0x6040);
        listed.insert(0x6040);
        anchors.insert(0x6040, 2);

        // Owned + listed prio-0 ring -> best!
        owned.insert(0x6050);
        listed.insert(0x6050);
        anchors.insert(0x6050, 0);

        let best = pick_best_owned_anchor(&owned, &listed, |h| h == 0x6020, |h| anchors.get(&h).copied());
        assert_eq!(best, Some(item(0x6050, 0)));
    }
}
