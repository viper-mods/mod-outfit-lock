//! NPC Slot Unequip: takes selected clothing slots (Head, Face, Hair, Torso, Legs, Underwear,
//! Footwear, Accessories, plus Other / NPC-only clothing) off nearby NPCs, and optionally the
//! player. Body and skin pieces are never touched (the game's KINDS table says which kinds are
//! body). Revert All puts the saved outfits back; Auto-Load resumes the settings on start.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use viper::appearance::{Item as OutfitItem, Outfit};
use viper::menu::{Event, Menu, Page, Row};
use viper::{Game, Model, Ped, Result, TaskId};

use crate::shared::{self, Catalog, Core};
use crate::{switched, App, TR};

pub const MAIN: u32 = 30;
pub const ROW_ENABLED: usize = 0;
const ROW_AUTO: usize = 1;
const ROW_SLOT_BASE: usize = 2; // rows 2..=10 (9 slots incl. Other/NPC-Only)
const ROW_APPLY_NOW: usize = 11;
const ROW_REVERT_ALL: usize = 12;
const ROW_RADIUS: usize = 13;
const ROW_INCLUDE_PLAYER: usize = 14;
const ROW_AUTOLOAD: usize = 15;
const ROW_KEEP_ACCESSORY: usize = 16;
const ROW_FORCE_CUTSCENE: usize = 17;
const ROW_CLEAR: usize = 18;

const RADII: [f32; 4] = [25.0, 50.0, 100.0, 150.0];
const TICK_MS: u64 = 200;
const MAX_PEDS_PER_TICK: usize = 24;
const MAX_CACHE_ENTRIES: usize = 512;
const MAX_ORIGINALS: usize = 128;
const RESCAN_TICKS: u32 = 25; // every 5s clear processed cache to catch late-streamed outfits

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Slot {
    Head = 0,
    Face = 1,
    Hair = 2,
    Torso = 3,
    Legs = 4,
    Underwear = 5,
    Footwear = 6,
    Accessories = 7,
    Other = 8,
}

impl Slot {
    const ALL: [Slot; 9] = [
        Slot::Head,
        Slot::Face,
        Slot::Hair,
        Slot::Torso,
        Slot::Legs,
        Slot::Underwear,
        Slot::Footwear,
        Slot::Accessories,
        Slot::Other,
    ];

    const fn bit(self) -> u16 {
        1u16 << (self as u8)
    }

    /// The slot's id in the string tables (`npc.slot.<id>`, `npc.slot_short.<id>`).
    const fn id(self) -> &'static str {
        match self {
            Slot::Head => "head",
            Slot::Face => "face",
            Slot::Hair => "hair",
            Slot::Torso => "torso",
            Slot::Legs => "legs",
            Slot::Underwear => "underwear",
            Slot::Footwear => "footwear",
            Slot::Accessories => "accessories",
            Slot::Other => "npc_only",
        }
    }

    /// The menu row, in the player's language.
    fn label(self) -> String {
        TR.t(&format!("npc.slot.{}", self.id()))
    }

    /// The short name, in the player's language.
    fn short(self) -> String {
        TR.t(&format!("npc.slot_short.{}", self.id()))
    }
}

/// Maps a GTA VI wardrobe piece `kind` hash to one of the named slots.
fn slot_for_kind(kind: u32) -> Option<Slot> {
    match kind {
        // Head (hats, helmets, bandanas, wigs, headphones)
        0x9925_C067 // hats
        | 0x119F_1244 // helmets
        | 0xB8F8_D0AE // bandanas
        | 0x50FA_3613 // wigs
        | 0xBCC9_A791 // headphones
        => Some(Slot::Head),

        // Face (eyewear, masks, wraps, facial piercings)
        0xD49A_5421 // shades
        | 0xAA76_2282 // specs
        | 0x7A4C_DFC3 // goggles
        | 0x7505_EF42 // masks
        | 0xBF71_8B3A // wraps
        | 0x1B2A_E76C // piercings
        | 0xCC22_98F7 // piercinginvearlobes
        => Some(Slot::Face),

        // Hair (head + facial hair)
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
        => Some(Slot::Hair),

        // Torso (shirts, tops, jackets, full-body)
        0xB717_4333 // tshirts
        | 0xC2F6_269A // tshirt
        | 0x3F50_F104 // tanktops
        | 0x1B3E_549C // shirts
        | 0x690F_FEE0 // sweatshirts
        | 0x70D4_BE6A // hoodies
        | 0x96B7_9275 // bodice
        | 0xB82D_0DBA // jackets
        | 0xAC64_1C9A // gilets
        | 0x3459_6CE1 // basetops
        | 0xE067_789F // dress
        | 0xAC82_AD6B // fullbody
        | 0x596D_BAB8 // costume
        | 0x1FA3_2872 // swimsuit
        => Some(Slot::Torso),

        // Legs (pants, shorts, skirts)
        0x1D4C_528A // pants
        | 0x9173_11A8 // shorts
        | 0xA0E3_AB7F // skirts
        | 0x4E34_7DC1 // basebottoms
        => Some(Slot::Legs),

        // Underwear & Socks
        0x768B_C00A // undies
        | 0xA997_270C // bras
        | 0xB26E_035D // lingerie
        | 0x7B42_0F92 // socks
        => Some(Slot::Underwear),

        // Footwear (shoes, boots)
        0xD7C6_BADD // shoes
        | 0x777E_C6EF // boots
        => Some(Slot::Footwear),

        // Accessories (gloves, jewelry, bags, belts, gear)
        0xEABE_0032 // gloves
        | 0x7FE8_4E9E // watches
        | 0xE42F_A6F7 // bracelets
        | 0x192E_2C0B // braceletleft
        | 0x284F_1925 // necklaces
        | 0x7939_AA29 // rings
        | 0x8009_30D2 // bodypiercings
        | 0x30A1_9102 // bodychains
        | 0xC612_EE21 // anklets
        | 0x2BBA_24D3 // beltbuckles
        | 0xCB93_90D3 // beltattachments
        | 0xA0D2_7180 // backpacks
        | 0x9EE0_C21A // loot_bag
        | 0x36F7_8B53 // bagstraps
        | 0xE193_801E // holstersleg
        | 0x9BD3_32FB // holstersshoulder
        | 0xBC87_A0F7 // slings
        | 0xE6D5_B700 // gunstraps
        | 0xA478_703E // lights
        | 0x2558_4DB6 // camera
        | 0x93D8_D754 // towel
        => Some(Slot::Accessories),

        _ => None,
    }
}

/// The slot of a piece: a named slot by its kind, `Other` for a kind the game marks as removable
/// clothing (not body/skin), `None` for body, skin, kindless and unknown pieces (never stripped).
fn slot_of(c: &mut Catalog, hash: u32) -> Option<Slot> {
    let kind = c.kind(hash).filter(|&k| k != 0)?;
    slot_for_kind(kind).or_else(|| (c.kind_is_body(kind) == Some(false)).then_some(Slot::Other))
}

fn classify(core: &Rc<RefCell<Core>>, items: &[OutfitItem]) -> Vec<Option<Slot>> {
    let mut c = core.borrow_mut();
    c.know_items(items);
    items.iter().map(|i| slot_of(&mut c.catalog, i.hash)).collect()
}

pub struct NpcState {
    core: Rc<RefCell<Core>>,
    /// The part is switched on (Outfit Tools menu).
    pub enabled: bool,
    auto_strip: bool,
    slot_mask: u16,
    radius_idx: usize,
    include_player: bool,
    autoload: bool,
    keep_one_accessory: bool,
    force_cutscene: bool,
    /// Maps raw ped script handle -> last applied `slot_mask` so each NPC is stripped once per pass.
    processed: BTreeMap<[u64; 2], u16>,
    /// Original outfit snapshots for Revert All.
    originals: BTreeMap<[u64; 2], Vec<OutfitItem>>,
    tick_counter: u32,
    task: Option<TaskId>,
}

impl NpcState {
    pub fn new(core: Rc<RefCell<Core>>) -> Self {
        Self {
            core,
            enabled: true,
            auto_strip: false,
            slot_mask: 0,
            radius_idx: 1, // 50m
            include_player: false,
            autoload: true,
            keep_one_accessory: true,
            force_cutscene: false,
            processed: BTreeMap::new(),
            originals: BTreeMap::new(),
            tick_counter: 0,
            task: None,
        }
    }

    /// For the root menu.
    pub fn status(&self) -> String {
        TR.t(if !self.enabled {
            "status.off"
        } else if self.auto_strip && self.slot_mask != 0 {
            "npc.status.auto"
        } else {
            "status.on"
        })
    }

    fn save(&self, g: &Game<'_>) {
        let s = g.store();
        let _ = s.set("npc_unequip.autoload", self.autoload);
        let _ = s.set("npc_unequip.auto_strip", self.auto_strip);
        let _ = s.set("npc_unequip.slot_mask", self.slot_mask as i64);
        let _ = s.set("npc_unequip.radius_idx", self.radius_idx as i64);
        let _ = s.set("npc_unequip.include_player", self.include_player);
        let _ = s.set("npc_unequip.keep_one_accessory", self.keep_one_accessory);
        let _ = s.set("npc_unequip.force_cutscene", self.force_cutscene);
    }

    /// Loads the saved settings (only with Auto-Load on); returns whether Auto-Strip resumes.
    pub fn load_saved(&mut self, g: &Game<'_>) -> bool {
        let s = g.store();
        let autoload = s.get_bool("npc_unequip.autoload").unwrap_or(false);
        self.autoload = autoload;
        if !autoload {
            return false;
        }
        self.auto_strip = s.get_bool("npc_unequip.auto_strip").unwrap_or(false);
        if let Some(m) = s.get_i64("npc_unequip.slot_mask") {
            self.slot_mask = (m as u16) & 0x01FF;
        }
        if let Some(r) = s.get_i64("npc_unequip.radius_idx") {
            self.radius_idx = (r as usize).min(RADII.len() - 1);
        }
        self.include_player = s.get_bool("npc_unequip.include_player").unwrap_or(false);
        self.keep_one_accessory = s.get_bool("npc_unequip.keep_one_accessory").unwrap_or(true);
        self.force_cutscene = s.get_bool("npc_unequip.force_cutscene").unwrap_or(false);
        self.enabled && self.auto_strip && self.slot_mask != 0
    }

    fn radius(&self) -> f32 {
        RADII[self.radius_idx.min(RADII.len() - 1)]
    }

    fn slot_enabled(&self, slot: Slot) -> bool {
        self.slot_mask & slot.bit() != 0
    }

    fn set_slot(&mut self, slot: Slot, on: bool) {
        if on {
            self.slot_mask |= slot.bit();
        } else {
            self.slot_mask &= !slot.bit();
        }
    }

    fn title(&self) -> String {
        if !self.enabled || self.slot_mask == 0 {
            return TR.t("part.npc");
        }
        let mut names: Vec<String> = Vec::new();
        for s in Slot::ALL {
            if self.slot_enabled(s) {
                names.push(s.short());
            }
        }
        let mode = TR.t(if self.auto_strip { "npc.mode_auto" } else { "npc.mode_manual" });
        TR.f(
            "npc.title_active",
            &[("mode", &mode), ("radius", &format!("{:.0}", self.radius())), ("slots", &names.join(", "))],
        )
    }

    fn rows(&self) -> Vec<Row> {
        let enabled = Row::toggle(TR.t("common.enabled"), self.enabled).description(TR.t("npc.enabled_desc"));
        if !self.enabled {
            return alloc::vec![enabled];
        }
        let mut rows = Vec::with_capacity(19);
        rows.push(enabled);
        rows.push(Row::toggle(TR.t("npc.auto"), self.auto_strip).description(TR.t("npc.auto_desc")));
        for s in Slot::ALL {
            rows.push(Row::toggle(s.label(), self.slot_enabled(s)).description(TR.t(if s == Slot::Other {
                "npc.slot_desc_other"
            } else {
                "npc.slot_desc"
            })));
        }
        rows.push(Row::action(TR.t("npc.apply_now")).description(TR.t("npc.apply_now_desc")));
        rows.push(
            Row::action(TR.f("npc.revert_all", &[("count", &format!("{}", self.originals.len()))]))
                .description(TR.t("npc.revert_all_desc")),
        );
        rows.push(
            Row::action(TR.f("npc.radius", &[("radius", &format!("{:.0}", self.radius()))])).description(TR.t("npc.radius_desc")),
        );
        rows.push(Row::toggle(TR.t("npc.include_player"), self.include_player).description(TR.t("npc.include_player_desc")));
        rows.push(Row::toggle(TR.t("npc.autoload"), self.autoload).description(TR.t("npc.autoload_desc")));
        rows.push(Row::toggle(TR.t("npc.keep_accessory"), self.keep_one_accessory).description(TR.t("npc.keep_accessory_desc")));
        rows.push(Row::toggle(TR.t("npc.force_cutscene"), self.force_cutscene).description(TR.t("npc.force_cutscene_desc")));
        rows.push(Row::action(TR.t("npc.clear")).description(TR.t("npc.clear_desc")));
        rows
    }
}

enum StripOutcome {
    /// Outfit not ready yet (e.g. still streaming) — retry on a future tick.
    NotReady,
    /// Outfit loaded and nothing matched `slot_mask`.
    NoMatch,
    /// Modified and queued `outfit.apply`.
    Modified,
}

/// Computes which item hashes to remove from `items` and whether to add an Appearance Menu
/// `bbc-mods`-safe fallback anchor for Jason/Lucia so stripping all clothing slots never triggers
/// RAGE9's 0-item default-outfit reset. Pure function (unit-tested).
fn plan_npc_strip(
    model: Option<Model>,
    items: &[OutfitItem],
    slots: &[Option<Slot>],
    slot_mask: u16,
    keep_one_accessory: bool,
) -> (Vec<u32>, Option<OutfitItem>) {
    let mut total_clothing = 0usize;
    let mut to_remove: Vec<(u32, Slot)> = Vec::new();
    for (item, &slot) in items.iter().zip(slots) {
        // Only remove pieces explicitly classified as clothing (including Slot::Other, which
        // strictly requires the game's body flag to be off). Unclassified / body / skin meshes
        // are never stripped so characters never turn invisible.
        if let Some(slot) = slot {
            if slot != Slot::Hair {
                total_clothing += 1;
            }
            if slot_mask & slot.bit() != 0 {
                to_remove.push((item.hash, slot));
            }
        }
    }

    if to_remove.is_empty() {
        return (Vec::new(), None);
    }

    // Anti-fallback: GTA VI resets a ped (especially Lucia/Jason) to default minimum clothes
    // (blue jeans + black tank top) if 0 non-body clothing items remain in the outfit.
    let mut add_anchor: Option<OutfitItem> = None;
    let removing_clothing = to_remove.iter().filter(|(_, s)| *s != Slot::Hair).count();
    let has_kept_fallback_anchor = items
        .iter()
        .any(|i| shared::is_fallback_anchor(i.hash) && !to_remove.iter().any(|&(h, _)| h == i.hash));

    if keep_one_accessory && total_clothing > 0 && removing_clothing >= total_clothing && !has_kept_fallback_anchor {
        // 1. Prefer sparing an already-worn Appearance Menu fallback anchor or tiny accessory.
        if let Some(idx) = to_remove
            .iter()
            .position(|&(h, _)| shared::is_fallback_anchor(h))
            .or_else(|| to_remove.iter().position(|(_, s)| *s == Slot::Accessories))
        {
            to_remove.remove(idx);
        } else if let Some(anchor) = model.and_then(|m| shared::fallback_anchor_for_model(m, items)) {
            // 2. For Jason / Lucia with no accessory to spare: strip all selected clothing cleanly
            //    and inject Appearance Menu's bbc-mods-safe fallback anchor instead of leaving a
            //    shoe, shirt, or pants behind!
            add_anchor = Some(anchor);
        } else {
            // 3. Regular NPCs: spare 1 smallest piece to prevent default-outfit fallback.
            let spare_idx = to_remove
                .iter()
                .position(|(_, s)| *s == Slot::Face)
                .or_else(|| to_remove.iter().position(|(_, s)| *s == Slot::Head))
                .or_else(|| to_remove.iter().position(|(_, s)| *s == Slot::Footwear))
                .or_else(|| to_remove.iter().rposition(|(_, s)| *s != Slot::Hair));
            if let Some(idx) = spare_idx {
                to_remove.remove(idx);
            }
        }
    }

    // Also never empty the entire outfit (unless we're adding a fallback anchor).
    if add_anchor.is_none() && to_remove.len() >= items.len() {
        to_remove.truncate(items.len() - 1);
    }

    (to_remove.into_iter().map(|(h, _)| h).collect(), add_anchor)
}

/// Removes every item matching `slot_mask` from `ped`.
/// Never empties the outfit completely (the game resets an empty outfit back to defaults).
fn strip_ped(
    g: &Game<'_>,
    ped: &Ped<'_>,
    key: [u64; 2],
    slot_mask: u16,
    keep_one_accessory: bool,
    core: &Rc<RefCell<Core>>,
    originals: &mut BTreeMap<[u64; 2], Vec<OutfitItem>>,
) -> Result<StripOutcome> {
    if slot_mask == 0 || !ped.is_alive() {
        return Ok(StripOutcome::NoMatch);
    }
    let outfit = Outfit::of(g, ped)?;
    let items = outfit.items(g);
    if items.len() <= 1 {
        outfit.release(g);
        return Ok(StripOutcome::NotReady);
    }

    let slots = classify(core, &items);
    let model = ped.model().ok();
    let (to_remove, add_anchor) = plan_npc_strip(model, &items, &slots, slot_mask, keep_one_accessory);
    if to_remove.is_empty() && add_anchor.is_none() {
        outfit.release(g);
        return Ok(StripOutcome::NoMatch);
    }

    // Snapshot original outfit before first modification so Revert All can restore it.
    if !originals.contains_key(&key) {
        if originals.len() >= MAX_ORIGINALS {
            if let Some(&first_k) = originals.keys().next() {
                originals.remove(&first_k);
            }
        }
        originals.insert(key, items);
    }

    let mut changed = 0usize;
    for hash in to_remove {
        if outfit.remove(g, hash).is_ok() {
            changed += 1;
        }
    }
    if let Some(anchor) = add_anchor {
        if outfit.add(g, anchor).is_ok() {
            changed += 1;
        }
    }

    let ok = if changed > 0 {
        outfit.apply(g, ped, |_g, _res| Ok(())).is_ok()
    } else {
        false
    };
    outfit.release(g);
    Ok(if ok { StripOutcome::Modified } else { StripOutcome::NotReady })
}

fn revert_all(g: &Game<'_>, st: &mut NpcState) -> usize {
    let Ok(me) = g.player() else {
        return 0;
    };
    let Ok(pos) = me.position() else {
        return 0;
    };
    let mut restored = 0usize;

    let try_restore = |ped: &Ped<'_>, orig_items: &[OutfitItem]| -> bool {
        let Ok(outfit) = Outfit::new(g) else {
            return false;
        };
        for item in orig_items {
            let _ = outfit.add(g, *item);
        }
        let ok = outfit.apply(g, ped, |_g, _res| Ok(())).is_ok();
        outfit.release(g);
        ok
    };

    if let Ok(h) = me.entity().handle() {
        if let Some(items) = st.originals.remove(&h.0) {
            if try_restore(&me, &items) {
                restored += 1;
            }
        }
    }

    for ped in g.peds_near(pos, 250.0) {
        let Ok(h) = ped.entity().handle() else {
            continue;
        };
        if let Some(items) = st.originals.remove(&h.0) {
            if try_restore(&ped, &items) {
                restored += 1;
            }
        }
    }

    st.originals.clear();
    st.processed.clear();
    restored
}

fn sweep_nearby(g: &Game<'_>, st: &mut NpcState, limit: usize) -> (usize, usize) {
    if st.slot_mask == 0 {
        return (0, 0);
    }
    let Ok(me) = g.player() else {
        return (0, 0);
    };
    let Ok(pos) = me.position() else {
        return (0, 0);
    };

    if st.processed.len() > MAX_CACHE_ENTRIES {
        st.processed.clear();
    }

    let core = Rc::clone(&st.core);
    let mask = st.slot_mask;
    let keep_acc = st.keep_one_accessory;
    let radius = st.radius();
    let mut checked = 0usize;
    let mut modified = 0usize;

    if st.include_player {
        if let Ok(h) = me.entity().handle() {
            let key = h.0;
            if st.processed.get(&key).copied() != Some(mask) {
                match strip_ped(g, &me, key, mask, keep_acc, &core, &mut st.originals) {
                    Ok(StripOutcome::Modified) => {
                        modified += 1;
                        st.processed.insert(key, mask);
                    }
                    Ok(StripOutcome::NoMatch) => {
                        st.processed.insert(key, mask);
                    }
                    _ => {}
                }
            }
        }
    }

    for ped in g.peds_near(pos, radius) {
        if checked >= limit {
            break;
        }
        let Ok(handle) = ped.entity().handle() else {
            continue;
        };
        let key = handle.0;
        if st.processed.get(&key).copied() == Some(mask) {
            continue;
        }
        checked += 1;
        match strip_ped(g, &ped, key, mask, keep_acc, &core, &mut st.originals) {
            Ok(StripOutcome::Modified) => {
                modified += 1;
                st.processed.insert(key, mask);
            }
            Ok(StripOutcome::NoMatch) => {
                st.processed.insert(key, mask);
            }
            // Do NOT cache NotReady or transient errors — retry on next tick.
            _ => {}
        }
    }

    (checked, modified)
}

/// Starts or stops the Auto-Strip task to match the settings.
pub fn ensure_auto_task(g: &Game<'_>, app: &App) {
    let mut st = app.npc.borrow_mut();
    let need_task = st.enabled && st.auto_strip && st.slot_mask != 0;
    if need_task {
        if st.task.is_none() {
            let app_cl = app.clone();
            st.task = Some(g.every(TICK_MS, move |g| {
                app_cl.core.borrow_mut().now = g.now_ms();
                let mut st = app_cl.npc.borrow_mut();
                if st.enabled && st.auto_strip && st.slot_mask != 0 {
                    st.tick_counter = st.tick_counter.wrapping_add(1);
                    if (st.force_cutscene && g.cutscene_active()) || st.tick_counter.is_multiple_of(RESCAN_TICKS) {
                        st.processed.clear();
                    }
                    let _ = sweep_nearby(g, &mut st, MAX_PEDS_PER_TICK);
                }
                Ok(viper::Flow::Continue)
            }));
        }
    } else if let Some(id) = st.task.take() {
        g.cancel(id);
    }
}

/// Stops the Auto-Strip task (unload).
pub fn stop(g: &Game<'_>, app: &App) {
    if let Some(id) = app.npc.borrow_mut().task.take() {
        g.cancel(id);
    }
}

/// The NPC Slot Unequip page.
pub fn page(app: &App) -> Page {
    let st = app.npc.borrow();
    Page::new(MAIN, st.title(), st.rows())
}

/// Rebuilds the open NPC Slot Unequip page, if it is open.
pub fn refresh(app: &App, menu: &mut Menu) {
    if menu.page().is_some_and(|p| p.id == MAIN) {
        let (title, rows) = {
            let st = app.npc.borrow();
            (st.title(), st.rows())
        };
        if let Some(page) = menu.page_mut() {
            page.title = title;
            page.set_rows(rows);
        }
    }
}

/// Handles an event on the NPC Slot Unequip page (the Enabled switch is handled by the caller).
pub fn event(g: &Game<'_>, app: &App, menu: &mut Menu, event: Event) -> Result<()> {
    match event {
        Event::Toggled {
            page: MAIN,
            row: ROW_AUTO,
            on,
        } => {
            {
                let mut st = app.npc.borrow_mut();
                st.auto_strip = on;
                st.processed.clear();
                if on && st.slot_mask != 0 {
                    let _ = sweep_nearby(g, &mut st, MAX_PEDS_PER_TICK);
                }
                st.save(g);
            }
            ensure_auto_task(g, app);
            refresh(app, menu);
            let _ = g.notify(&TR.t(if on { "npc.auto_on" } else { "npc.auto_off" }));
        }
        Event::Toggled { page: MAIN, row, on } if (ROW_SLOT_BASE..ROW_SLOT_BASE + Slot::ALL.len()).contains(&row) => {
            let slot = Slot::ALL[row - ROW_SLOT_BASE];
            {
                let mut st = app.npc.borrow_mut();
                st.set_slot(slot, on);
                st.processed.clear();
                st.save(g);
            }
            ensure_auto_task(g, app);
            refresh(app, menu);
            let _ = g.notify(&TR.f(
                if on { "npc.slot_will_unequip" } else { "npc.slot_keep" },
                &[("slot", &slot.short())],
            ));
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_INCLUDE_PLAYER,
            on,
        } => {
            {
                let mut st = app.npc.borrow_mut();
                st.include_player = on;
                st.processed.clear();
                st.save(g);
            }
            refresh(app, menu);
            let _ = g.notify(&switched(&TR.t("npc.include_player"), on));
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_AUTOLOAD,
            on,
        } => {
            {
                let mut st = app.npc.borrow_mut();
                st.autoload = on;
                st.save(g);
            }
            refresh(app, menu);
            let _ = g.notify(&TR.t(if on { "npc.autoload_on" } else { "npc.autoload_off" }));
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_KEEP_ACCESSORY,
            on,
        } => {
            {
                let mut st = app.npc.borrow_mut();
                st.keep_one_accessory = on;
                st.processed.clear();
                st.save(g);
            }
            refresh(app, menu);
            let _ = g.notify(&switched(&TR.t("npc.keep_accessory"), on));
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_FORCE_CUTSCENE,
            on,
        } => {
            {
                let mut st = app.npc.borrow_mut();
                st.force_cutscene = on;
                st.processed.clear();
                st.save(g);
            }
            refresh(app, menu);
            let _ = g.notify(&switched(&TR.t("npc.force_cutscene"), on));
        }
        Event::Selected {
            page: MAIN,
            row: ROW_APPLY_NOW,
        } => {
            let (checked, modified) = {
                let mut st = app.npc.borrow_mut();
                st.processed.clear();
                sweep_nearby(g, &mut st, 128)
            };
            refresh(app, menu);
            let _ = g.notify(&TR.n("npc.updated", checked as u64, &[("modified", &format!("{modified}"))]));
        }
        Event::Selected {
            page: MAIN,
            row: ROW_REVERT_ALL,
        } => {
            let restored = {
                let mut st = app.npc.borrow_mut();
                st.auto_strip = false;
                if let Some(id) = st.task.take() {
                    g.cancel(id);
                }
                st.save(g);
                revert_all(g, &mut st)
            };
            refresh(app, menu);
            let _ = g.notify(&TR.n("npc.reverted", restored as u64, &[]));
        }
        Event::Selected {
            page: MAIN,
            row: ROW_RADIUS,
        } => {
            let r = {
                let mut st = app.npc.borrow_mut();
                st.radius_idx = (st.radius_idx + 1) % RADII.len();
                st.processed.clear();
                st.save(g);
                st.radius()
            };
            refresh(app, menu);
            let _ = g.notify(&TR.f("npc.radius_set", &[("radius", &format!("{r:.0}"))]));
        }
        Event::Selected {
            page: MAIN,
            row: ROW_CLEAR,
        } => {
            {
                let mut st = app.npc.borrow_mut();
                st.auto_strip = false;
                st.slot_mask = 0;
                st.processed.clear();
                st.save(g);
            }
            ensure_auto_task(g, app);
            refresh(app, menu);
            let _ = g.notify(&TR.t("npc.cleared"));
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn item(hash: u32) -> OutfitItem {
        OutfitItem { hash, variant: 0 }
    }

    #[test]
    fn plan_npc_strip_uses_appearance_menu_fallback_anchors_for_jason_and_lucia() {
        let body = item(0x9001);
        let shirt = item(0x2001);
        let pants = item(0x3001);
        let shoes = item(0x5001);
        let items = vec![body, shirt, pants, shoes];
        let slots = vec![None, Some(Slot::Torso), Some(Slot::Legs), Some(Slot::Footwear)];
        let all_mask = Slot::Torso.bit() | Slot::Legs.bit() | Slot::Footwear.bit();

        // 1. Lucia with no accessory worn: strips ALL 3 clothing pieces and adds 0x71FA_0D78!
        let (remove_l, add_l) = plan_npc_strip(Some(shared::LEAD_WOMAN), &items, &slots, all_mask, true);
        assert_eq!(remove_l, vec![shirt.hash, pants.hash, shoes.hash]);
        assert_eq!(add_l, Some(item(shared::FALLBACK_ANCHORS_LUCIA[0])));

        // 2. Jason with no accessory worn: strips ALL 3 clothing pieces and adds 0xBD78_0BCC!
        let (remove_j, add_j) = plan_npc_strip(Some(shared::LEAD_MAN), &items, &slots, all_mask, true);
        assert_eq!(remove_j, vec![shirt.hash, pants.hash, shoes.hash]);
        assert_eq!(add_j, Some(item(shared::FALLBACK_ANCHORS_JASON[0])));

        // 3. Lucia already wearing Appearance Menu's 0x2416_B112 anchor: preserves it, adds nothing extra!
        let anchor_l2 = item(shared::FALLBACK_ANCHORS_LUCIA[1]);
        let items_with_anchor = vec![body, shirt, pants, anchor_l2];
        let slots_with_anchor = vec![None, Some(Slot::Torso), Some(Slot::Legs), Some(Slot::Accessories)];
        let mask_with_acc = all_mask | Slot::Accessories.bit();
        let (remove_la, add_la) = plan_npc_strip(
            Some(shared::LEAD_WOMAN),
            &items_with_anchor,
            &slots_with_anchor,
            mask_with_acc,
            true,
        );
        assert_eq!(remove_la, vec![shirt.hash, pants.hash]);
        assert_eq!(add_la, None);

        // 4. Regular NPC (non-protagonist): keeps sparing 1 smallest piece (shoes) and adds no protagonist anchor.
        let npc_model = Model::from_hash(0x1234_5678_9ABC_DEF0);
        let (remove_npc, add_npc) = plan_npc_strip(Some(npc_model), &items, &slots, all_mask, true);
        assert_eq!(remove_npc, vec![shirt.hash, pants.hash]);
        assert_eq!(add_npc, None);
    }
}
