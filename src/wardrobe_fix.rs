//! Native Safehouse Wardrobe Save Fixer for GTA VI `1.0.2.1`.
//!
//! Diagnoses and fixes `"Current outfit can't be saved"` / `"Restricted ~1~ can't be saved"`
//! without ever forging non-catalog hashes into `CInventory` or savegames:
//! - Inspects every worn wearable item against `CItemDatabase` (`0x0ABB_75A0` / `0x00B1_ED80`),
//!   `CItemInfo + 0x18` bit 0 (verified `0 = normal/saveable`, `1 = restricted/ephemeral` at
//!   `0x142ebdc27` / `0x142ebd891`), the character's Wardrobe `CATALOG_TREE` (`0x0ABB_8E50`:
//!   Jason `0x5843_69CB`, Lucia `0xD1F7_F979`, excluding `NODE_OUTFITS = 0x0EBA_FD9B`),
//!   `CInventory` clothes ownership (`0x02ED_E700` -> `*(inv + 0x90)`), and the native `UNLOCK`
//!   checks (`0x044D_2510`, `0x0150_0390`, `0x020F_4290` gated by `0x0150_03E0`).
//! - Detects lingering unowned mod anti-reset anchors (`0xBD78_0BCC`, `0x71FA_0D78` Lucia's
//!   story prison anklet, `0x3C0C_BB33`, `0x82F4_0164`, `0x2416_B112`) and strips them safely
//!   whenever real clothes are worn (both on-demand and automatically on Safehouse Wardrobe open).
//! - Cleanly grants legitimate unowned vanilla `CItemDatabase + CATALOG_TREE` items into
//!   `CInventory` using GTA VI's native item factory & container pipeline (100% savegame-safe),
//!   and strips truly restricted / non-catalog / NPC / pack blocking items while keeping all
//!   valid Wardrobe items intact.
//! - Picks an already-owned tiny Wardrobe jewelry anchor (`priority <= 4`) when `Outfit Tools`
//!   needs an anti-reset anchor, before ever falling back to `0xBD78_0BCC` / `0x71FA_0D78`.

use alloc::collections::BTreeSet;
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

/// Special/activity outfit & towel hashes that are never saveable as individual Wardrobe pieces.
const RESTRICTED_ACTIVITY_HASHES: [u32; 7] = [
    0x4A19_048D, // towelshower_mr1
    0xAFFE_B862, // towelshower_fr1
    0x5A9A_00A4, // CHARACTER_PLAYER_OUTFIT_WORKOUT
    0x84E5_08BA, // CHARACTER_PLAYER_OUTFIT_SWIMWEAR
    0x7332_AB2E, // CHARACTER_PLAYER_OUTFIT_SLEEPWEAR_01
    0x6575_0FB3, // CHARACTER_PLAYER_OUTFIT_SLEEPWEAR_02
    0xE3C0_7CEB, // CHARACTER_PLAYER_OUTFIT_ROBES_001
];

/// Returns `true` if `hash` is a known restricted activity / shower-towel garment hash.
#[inline]
pub fn is_restricted_activity_hash(hash: u32) -> bool {
    RESTRICTED_ACTIVITY_HASHES.contains(&hash)
}

/// Live game status of a single worn item against GTA VI's Wardrobe ownership & validity tables.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ItemStatus {
    /// Non-null `CItemInfo*` returned by `CItemDatabase::Lookup` (`0x00B1_ED80`).
    pub in_item_db: bool,
    /// `(CItemInfo + 0x18) & 1 == 0`: normal saveable item (bit 0 set = restricted/ephemeral).
    pub flag_valid: bool,
    /// Present in the character's Wardrobe `CATALOG_TREE` (`0x5843_69CB` / `0xD1F7_F979`, outside `NODE_OUTFITS`).
    pub in_catalog: bool,
    /// Present in the player's `CInventory` clothes container (`*(inv + 0x90)`).
    pub in_inventory: bool,
    /// Unlocked/visible in `UnlockManager` (or not gated by `UnlockManager` at all).
    pub unlocked: bool,
    /// Matches a known shower towel / restricted activity garment.
    pub restricted_activity: bool,
}

impl ItemStatus {
    /// True if the item is natively valid, listed in the Wardrobe catalog, and owned/unlocked.
    #[inline]
    pub const fn is_wardrobe_valid(self) -> bool {
        self.in_item_db
            && self.flag_valid
            && self.in_catalog
            && self.in_inventory
            && self.unlocked
            && !self.restricted_activity
    }

    /// True if the item is a legitimate vanilla Wardrobe item that can be safely granted into
    /// `CInventory` (already has a real `CItemDatabase` row + `CATALOG_TREE` entry, not restricted).
    #[inline]
    pub const fn is_grantable_vanilla(self) -> bool {
        self.in_item_db && self.flag_valid && self.in_catalog && !self.restricted_activity
    }
}

/// Why a worn item blocks GTA VI's native `"Save Current Outfit"` Wardrobe button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockReason {
    /// Leftover unowned mod anti-reset anchor (`0xBD78_0BCC`, `0x71FA_0D78`, `0x3C0C_BB33`,
    /// `0x82F4_0164`, `0x2416_B112`).
    ModAnchor,
    /// Legitimate vanilla Wardrobe item present in `CItemDatabase` + `CATALOG_TREE`, just not
    /// currently owned in `CInventory` (or still unlock-gated).
    UnownedVanilla,
    /// Restricted / non-catalog / NPC / custom-pack / shower-towel / activity item that has no
    /// valid native Wardrobe slot (`!in_item_db || !in_catalog || !flag_valid || restricted_activity`).
    RestrictedOrNonCatalog,
}

/// One blocking item found on the player ped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockedItem {
    pub item: Item,
    pub reason: BlockReason,
}

/// Result of diagnosing the player's current outfit for native Safehouse Wardrobe saving.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diagnosis {
    /// Total wearable clothing/accessory pieces (plus any mod anti-reset anchors) checked.
    pub total_wearables: usize,
    /// Count of wearables that already pass every native Wardrobe save check.
    pub valid_count: usize,
    /// Blocking items preventing native Wardrobe save, in outfit order.
    pub blocked: Vec<BlockedItem>,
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
    /// Restricted / non-catalog / NPC / pack items to strip from the ped.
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

    #[inline]
    pub fn has_any_action(&self) -> bool {
        !self.grant_vanilla.is_empty() || self.needs_apply()
    }
}

/// Classifies one wearable item given its [`ItemStatus`]. Returns `None` if saveable.
pub fn classify_wearable(hash: u32, status: ItemStatus) -> Option<BlockReason> {
    if shared::is_fallback_anchor(hash) {
        return (!status.is_wardrobe_valid()).then_some(BlockReason::ModAnchor);
    }
    if status.is_wardrobe_valid() {
        return None;
    }
    if status.is_grantable_vanilla() {
        // Real vanilla Wardrobe item in CItemDatabase + CATALOG_TREE, just unowned or locked.
        return Some(BlockReason::UnownedVanilla);
    }
    Some(BlockReason::RestrictedOrNonCatalog)
}

/// Diagnoses `cur_items` for native Safehouse Wardrobe saving.
///
/// `is_wearable(hash)` must return `true` for clothing/accessory wearables (and `false` for body,
/// head, hair, skin, face, makeup, tattoos, body hair, and identity pieces). Mod anti-reset anchors
/// (`shared::is_fallback_anchor`) are ALWAYS inspected even if absent from `piece_slots`.
pub fn diagnose_outfit<W, S>(cur_items: &[Item], is_wearable: W, status_of: S) -> Diagnosis
where
    W: Fn(u32) -> bool,
    S: Fn(u32) -> ItemStatus,
{
    let mut diag = Diagnosis::default();
    for &item in cur_items {
        if item.hash == 0 {
            continue;
        }
        let is_anchor = shared::is_fallback_anchor(item.hash);
        if !is_anchor && !is_wearable(item.hash) {
            continue;
        }
        diag.total_wearables += 1;
        let status = status_of(item.hash);
        match classify_wearable(item.hash, status) {
            None => diag.valid_count += 1,
            Some(reason) => diag.blocked.push(BlockedItem { item, reason }),
        }
    }
    diag
}

/// Builds a 100% savegame-safe fix plan from `cur_items` and its [`Diagnosis`].
///
/// - Legitimate unowned vanilla Wardrobe items (`BlockReason::UnownedVanilla`) are queued in
///   `grant_vanilla` (only when `item.in_inventory` can be added natively; never forged!).
/// - Truly restricted / non-catalog / NPC / pack items (`BlockReason::RestrictedOrNonCatalog`)
///   are queued in `strip_restricted`.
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
///    `!is_owned_valid(h)`), AND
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
            if !is_owned_valid(it.hash) {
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
/// owned in `CInventory` AND listed in the character's Wardrobe `CATALOG_TREE` (and not restricted).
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
    const UNLOCKS: [(u32, &[u8]); 3] = [
        (0x044D_2510, &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x3D]),
        (0x0150_0390, &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x3D]),
        (0x020F_4290, &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x3D]),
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
        // SAFETY: `INVENTORY` prologue verified; takes no args and returns player `CInventory*`.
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

    /// Returns every clothing item hash currently owned in the active player's `CInventory` (`*(inv + 0x90)`).
    pub fn owned_inventory_items() -> BTreeSet<u32> {
        let mut mem = SafeMem::default();
        let Some(c) = clothes_inventory(&mut mem) else {
            return BTreeSet::new();
        };
        c.items
            .iter()
            .filter_map(|&item| inventory_item_hash(&mut mem, item))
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
        // Only treat an item as locked if it is explicitly registered in `UnlockManager`!
        // Starter/default clothes with no unlock entry are always unlocked.
        if !starts(mem, UNLOCK_HAS_ENTRY, false) {
            return true;
        }
        let Some(mgr) = rd::<usize>(mem, base + UNLOCK_MGR_PTR).filter(|&p| valid_ptr(p)) else {
            return true;
        };
        let r8 = rd::<u8>(mem, mgr + 0x48).map_or(0, |b| (b & 2) >> 1);
        // SAFETY: `UNLOCK_HAS_ENTRY` prologue verified; read-only hash table membership query.
        let has_entry: unsafe extern "win64" fn(usize, u32, u8) -> u8 =
            unsafe { core::mem::transmute(base + UNLOCK_HAS_ENTRY.0 as usize) };
        if unsafe { has_entry(mgr, hash, r8) } == 0 {
            return true;
        }
        for &u in &UNLOCKS {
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

    /// Inspects one item hash against live `CItemDatabase`, `CItemInfo + 0x18` bit 0, `CATALOG_TREE`,
    /// `CInventory`, and `UnlockManager`.
    pub fn inspect_item_live(
        hash: u32,
        listed: &BTreeSet<u32>,
        owned: &BTreeSet<u32>,
        restricted_activity: bool,
    ) -> ItemStatus {
        let mut mem = SafeMem::default();
        let info = lookup_item_info(&mut mem, hash);
        let in_item_db = info.is_some();
        // Verified at `0x142ebdc27` / `0x142ebd891`: bit 0 == 0 is valid/saveable, bit 0 == 1 is restricted.
        let flag_valid = info
            .and_then(|p| rd::<u8>(&mut mem, p + 0x18))
            .is_some_and(|flags| (flags & 1) == 0);
        let in_catalog = listed.contains(&hash);
        let in_inventory = owned.contains(&hash);
        let unlocked = in_inventory || is_item_unlocked(&mut mem, hash);
        ItemStatus {
            in_item_db,
            flag_valid,
            in_catalog,
            in_inventory,
            unlocked,
            restricted_activity: restricted_activity || is_restricted_activity_hash(hash),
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
    /// `CATALOG_TREE` or does NOT have a real, non-restricted `CItemDatabase` row (`(flags & 1) == 0`).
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
        let flags = rd::<u8>(&mut mem, info + 0x18).ok_or("no flags")?;
        if (flags & 1) != 0 {
            return Err("restricted item flag");
        }
        let c = clothes_inventory(&mut mem).ok_or("no inventory")?;
        if let Some(&have) = c
            .items
            .iter()
            .find(|&&i| inventory_item_hash(&mut mem, i) == Some(hash))
        {
            if style != 0 && rd::<u32>(&mut mem, have + 0x54) != Some(style) {
                let _ = write_bytes(have + 0x54, &style.to_le_bytes());
            }
            return Ok(GrantOutcome::AlreadyOwned);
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

        let method = |mem: &mut SafeMem, obj: usize, at: usize| {
            let vt = rd::<usize>(mem, obj).filter(|&p| valid_ptr(p))?;
            rd::<usize>(mem, vt + at)
        };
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
    /// anklets, bracelets, watches) in the active player's `CInventory` + `CATALOG_TREE` so
    /// unclothed outfits don't need unowned fallback hashes (`0xBD78_0BCC` / `0x71FA_0D78`).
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
                rd::<u8>(&mut mem, info + 0x18).is_none_or(|flags| (flags & 1) != 0)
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

    pub fn owned_inventory_items() -> BTreeSet<u32> {
        BTreeSet::new()
    }

    pub fn inspect_item_live(
        _hash: u32,
        _listed: &BTreeSet<u32>,
        _owned: &BTreeSet<u32>,
        _restricted_activity: bool,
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

    fn item(hash: u32, variant: u32) -> Item {
        Item { hash, variant }
    }

    fn valid_status() -> ItemStatus {
        ItemStatus {
            in_item_db: true,
            flag_valid: true,
            in_catalog: true,
            in_inventory: true,
            unlocked: true,
            restricted_activity: false,
        }
    }

    #[test]
    fn diagnoses_mod_anchor_unowned_vanilla_and_restricted_separately() {
        let body = item(0x9001, 0);
        let shirt = item(0x2001, 0); // valid owned vanilla
        let pants = item(0x3001, 0); // unowned vanilla (in DB + catalog, not in inventory)
        let npc_hat = item(0x1001, 0); // NPC piece (not in DB, not in catalog)
        let restricted_item = item(0x2002, 0); // in DB + catalog, but bit 0 restricted (`flag_valid = false`)
        let lucia_prison_anklet = item(0x71FA_0D78, 0); // unowned mod anti-reset anchor!
        let cur = vec![body, shirt, pants, npc_hat, restricted_item, lucia_prison_anklet];

        let is_wearable = |h: u32| h != body.hash;
        let status_of = |h: u32| match h {
            0x2001 => valid_status(),
            0x3001 => ItemStatus {
                in_inventory: false,
                ..valid_status()
            },
            0x1001 => ItemStatus::default(),
            0x2002 => ItemStatus {
                flag_valid: false,
                ..valid_status()
            },
            0x71FA_0D78 => ItemStatus::default(),
            _ => ItemStatus::default(),
        };

        let diag = diagnose_outfit(&cur, is_wearable, status_of);
        assert_eq!(diag.total_wearables, 5);
        assert_eq!(diag.valid_count, 1);
        assert_eq!(diag.mod_anchors(), 1);
        assert_eq!(diag.unowned_vanilla(), 1);
        assert_eq!(diag.restricted_or_non_catalog(), 2);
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
    fn fix_plan_never_forges_non_catalog_or_restricted_items_into_grant_list() {
        let body = item(0x9001, 0);
        let shower_towel = item(0xAFFE_B862, 0);
        let npc_jacket = item(0x2099, 0);
        let restricted_flag = item(0x2098, 0);
        let cur = vec![body, shower_towel, npc_jacket, restricted_flag];

        let diag = diagnose_outfit(
            &cur,
            |h| h != body.hash,
            |h| match h {
                0xAFFE_B862 => ItemStatus {
                    in_item_db: true,
                    flag_valid: true,
                    in_catalog: false,
                    in_inventory: false,
                    unlocked: true,
                    restricted_activity: true,
                },
                0x2098 => ItemStatus {
                    in_item_db: true,
                    flag_valid: false,
                    in_catalog: true,
                    in_inventory: false,
                    unlocked: true,
                    restricted_activity: false,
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

        let diag = diagnose_outfit(&cur, |h| h != body.hash, |_| ItemStatus::default());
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

        // 1. Bare ped wearing ONLY mod anchor -> None (never strip and break naked preset!)
        let bare = vec![body, lucia_anklet];
        assert_eq!(plan_auto_strip_anchor(&bare, |h| h != body.hash, |_| false), None);

        // 2. Clothed ped with lingering unowned Lucia prison anklet -> strips anklet cleanly!
        let clothed_with_anchor = vec![body, shirt, lucia_anklet];
        let cleaned = plan_auto_strip_anchor(&clothed_with_anchor, |h| h != body.hash, |_| false)
            .expect("must strip lingering unowned mod anchor when real clothes are worn");
        assert_eq!(cleaned, vec![shirt, body]);
        assert!(cleaned.contains(&body) && cleaned.contains(&shirt));
        assert!(!cleaned.contains(&lucia_anklet));

        // 3. Clothed ped where anchor IS legitimately owned -> None (leave owned jewelry alone!)
        assert_eq!(
            plan_auto_strip_anchor(&clothed_with_anchor, |h| h != body.hash, |h| h == lucia_anklet.hash),
            None
        );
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
