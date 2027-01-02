//! Outfit Lock: prevents forced clothing changes (leaving the house, workouts, activity outfit
//! swaps), for the **full outfit** or for **single clothing slots** (Hats, Hair, Shirts/Tops,
//! Pants/Bottoms, Underwear, Shoes, Accessories), so unlocked slots still change freely.
//!
//! A **Clothing Only** toggle keeps haircut, facial hair, skin, body shape, makeup and tattoos out
//! of the lock and of the per-character (Jason / Lucia) Home / Workout / Outside presets. Body and
//! genital hair and every piercing/earring always follow what the ped wears live.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use viper::appearance::{Item, Outfit};
use viper::menu::{Event, Menu, Page, Row};
use viper::{Error, Game, Model, Ped, Result, Vec3};

use crate::shared::{self, decode_items, encode_items, Core, Keeper, StateStore};
use crate::wardrobe_fix::{self, BlockReason, GrantOutcome};
use crate::{App, TR};

pub const MAIN: u32 = 10;
pub const PRESETS: u32 = 11;
/// The list of Homes.
pub const HOMES: u32 = 12;
/// One Home: radius, move, remove.
pub const HOME: u32 = 13;
/// Native Safehouse Wardrobe Save Fixer submenu.
pub const WARDROBE_FIX: u32 = 14;

pub const ROW_ENABLED: usize = 0;
const ROW_PRESETS_SUBMENU: usize = 1;
const ROW_FULL_LOCK: usize = 2;
const ROW_CLOTHING_ONLY: usize = 3;
const ROW_SLOT_BASE: usize = 4; // rows 4..=10 are individual slots
const ROW_ALLOW_SHOWER: usize = 11;
const ROW_ALLOW_TOWEL: usize = 12;
const ROW_ALLOW_SWIM: usize = 13;
const ROW_ALLOW_SLEEP: usize = 14;
const ROW_ALLOW_CUTSCENE: usize = 15;
const ROW_KEEP_ANCHOR: usize = 16;
const ROW_WARDROBE_FIX: usize = 17;
const ROW_OTHER_LEAD: usize = 18;
const ROW_CLEAR_HEAT: usize = 19;
const ROW_RESNAPSHOT: usize = 20;
const ROW_RESTORE_NOW: usize = 21;
const ROW_NOTIFY: usize = 22;
const ROW_CLEAR: usize = 23;

// Wardrobe Save Fixer submenu rows.
const WROW_DIAGNOSE: usize = 0;
const WROW_FIX_NOW: usize = 1;
const WROW_AUTO_STRIP_ANCHOR: usize = 2;
const WROW_STATUS: usize = 3;

// Presets submenu rows
const PROW_SAVE_HOME: usize = 0;
const PROW_EQUIP_HOME: usize = 1;
const PROW_SAVE_WORKOUT: usize = 2;
const PROW_EQUIP_WORKOUT: usize = 3;
const PROW_SAVE_OUTSIDE: usize = 4;
const PROW_EQUIP_OUTSIDE: usize = 5;
const PROW_SAVE_SLEEPWEAR: usize = 6;
const PROW_EQUIP_SLEEPWEAR: usize = 7;
const PROW_ADD_HOME: usize = 8;
const PROW_HOMES: usize = 9;
const PROW_AUTO_HOME_OUTSIDE: usize = 10;
const PROW_HOME_SWITCH_MODE: usize = 11;
const PROW_HOME_EXIT_BUFFER: usize = 12;
const PROW_HOME_Z_TOLERANCE: usize = 13;
const PROW_AUTO_WORKOUT: usize = 14;
const PROW_WORKOUT_MODE: usize = 15;
const PROW_MARK_GYM: usize = 16;
const PROW_AUTO_SLEEPWEAR: usize = 17;
const PROW_CLAIM_LEGACY: usize = 18;

// Homes page rows: "Add current spot", "Home Exit Buffer", "Home Elevation", then one row per Home.
const HROW_ADD: usize = 0;
const HROW_EXIT_BUFFER: usize = 1;
const HROW_Z_TOLERANCE: usize = 2;
const HROW_FIRST_HOME: usize = 3;

// One Home's page rows.
const EROW_RADIUS: usize = 0;
const EROW_Z_TOLERANCE: usize = 1;
const EROW_MOVE_HERE: usize = 2;
const EROW_REMOVE: usize = 3;

/// The horizontal radii a Home cycles through (metres). 18 m is the radius every Home had before 0.5.10.
const HOME_RADII: [f32; 9] = [5.0, 10.0, 18.0, 25.0, 40.0, 60.0, 100.0, 150.0, 250.0];
const DEFAULT_HOME_RADIUS: f32 = 18.0;
/// You leave a Home this far past its radius when Home Exit Buffer is on (hysteresis).
const HOME_EXIT_MARGIN: f32 = 6.0;
/// Vertical elevation (Z) tolerance choices for Home / outdoor gym zones (metres; `0.0` = Unlimited 2D).
/// Default `3.5 m` covers a full apartment floor while rejecting lobbies and underground garages below.
const HOME_Z_TOLERANCES: [f32; 7] = [2.0, 3.0, 3.5, 4.0, 6.0, 10.0, 0.0];
const DEFAULT_HOME_Z_TOLERANCE: f32 = 3.5;
/// Small vertical hysteresis margin (metres) when Home Exit Buffer is ON.
const HOME_Z_EXIT_MARGIN: f32 = 1.0;
const MAX_HOMES: usize = 10;
/// `x,y,z,radius;x,y,z,radius;...`
const KEY_HOMES: &str = "outfit_lock.homes";
/// Before 0.5.10: the one Home zone, `x,y,z` (radius 18 m). Migrated to [`KEY_HOMES`].
const KEY_HOME_POS_LEGACY: &str = "outfit_lock.home_pos";
const KEY_HOME_EXIT_BUFFER: &str = "outfit_lock.home_exit_buffer";
const KEY_HOME_SWITCH_MODE: &str = "outfit_lock.home_switch_mode";
const KEY_HOME_Z_TOLERANCE: &str = "outfit_lock.home_z_tolerance";
const KEY_ALLOW_SHOWER: &str = "outfit_lock.allow_shower";
const KEY_ALLOW_TOWEL: &str = "outfit_lock.allow_towel";
const KEY_ALLOW_SWIM: &str = "outfit_lock.allow_swim";
const KEY_ALLOW_SLEEP: &str = "outfit_lock.allow_sleep";
const SETTING_HOME_EXIT_BUFFER: &str = "home_exit_buffer";
const SETTING_HOME_SWITCH_MODE: &str = "home_switch_mode";
const SETTING_HOME_Z_TOLERANCE: &str = "home_z_tolerance";
const SETTING_ALLOW_SHOWER: &str = "allow_shower";
const SETTING_ALLOW_TOWEL: &str = "allow_towel";
const SETTING_ALLOW_SWIM: &str = "allow_swim";
const SETTING_ALLOW_SLEEP: &str = "allow_sleep";

const COOLDOWN_TICKS: u8 = 4; // ~1.6s grace window after each restore
const HEAT_CLEAR_COOLDOWN_MS: u64 = 3_000;
const KEY_OTHER_LEAD: &str = "outfit_lock.other_lead";
/// `outfit_lock.lead.<jason|lucia>`: the outfit last locked or equipped on that protagonist.
const LEAD_PREFIX: &str = "outfit_lock.lead.";
/// The other protagonist is looked for at most this often.
const OTHER_SCAN_MS: u64 = 1_200;
/// At least this long between two restores of the other protagonist.
const OTHER_MIN_GAP_MS: u64 = 4_000;
/// This many restores within `OTHER_FIGHT_WINDOW_MS` means something (a mission, a cutscene
/// set-up, another mod) keeps dressing them: leave them alone for `OTHER_BACKOFF_MS`.
const OTHER_FIGHT_RESTORES: usize = 3;
const OTHER_FIGHT_WINDOW_MS: u64 = 60_000;
const OTHER_BACKOFF_MS: u64 = 180_000;
const KEY_CLEAR_HEAT_ON_SWAP: &str = "outfit_lock.clear_heat_on_swap";
const KEY_KEEP_ANCHOR: &str = "outfit_lock.keep_anchor_accessory";
const SETTING_KEEP_ANCHOR: &str = "keep_anchor_accessory";
const KEY_AUTO_STRIP_ANCHOR: &str = "outfit_lock.auto_strip_anchor_wardrobe";
const SETTING_AUTO_STRIP_ANCHOR: &str = "auto_strip_anchor_wardrobe";
/// Refresh cached owned tiny Wardrobe anchor from `CInventory` at most once per 15 s per model.
const OWNED_ANCHOR_SCAN_MS: u64 = 15_000;

// Auto-Switch Workout & Sleepwear constants (all hashes verified directly against GTA VI's live memory).
const KEY_AUTO_WORKOUT: &str = "outfit_lock.auto_workout";
const KEY_WORKOUT_MODE: &str = "outfit_lock.workout_mode";
const KEY_GYMS: &str = "outfit_lock.gyms";
const KEY_AUTO_SLEEPWEAR: &str = "outfit_lock.auto_sleepwear";
const SETTING_AUTO_WORKOUT: &str = "auto_workout";
const SETTING_WORKOUT_MODE: &str = "workout_mode";
const SETTING_AUTO_SLEEPWEAR: &str = "auto_sleepwear";
/// `CHARACTER_PLAYER_OUTFIT_*` hashes verified directly from GTA VI's live `NAMES_GLOBAL`.
const CHARACTER_PLAYER_OUTFIT_WORKOUT: u32 = 0x5A9A_00A4;
const CHARACTER_PLAYER_OUTFIT_SWIMWEAR: u32 = 0x84E5_08BA;
const CHARACTER_PLAYER_OUTFIT_SLEEPWEAR_01: u32 = 0x7332_AB2E;
const CHARACTER_PLAYER_OUTFIT_SLEEPWEAR_02: u32 = 0x6575_0FB3;
const CHARACTER_PLAYER_OUTFIT_ROBES_001: u32 = 0xE3C0_7CEB;
/// Verified GTA VI sleep / shower action & garment hashes (`NAMES_GLOBAL`).
const AWARD_ACTION_SLEEP_001: u32 = 0x42DD_A765;
const AWARD_ACTION_SHOWER_001: u32 = 0xF9AD_5AEF;
const GARMENT_TOWELSHOWER_MR1: u32 = 0x4A19_048D;
const GARMENT_TOWELSHOWER_FR1: u32 = 0xAFFE_B862;
const KIND_TOWEL: u32 = 0x93D8_D754;
const KIND_SWIMSUIT: u32 = 0x1FA3_2872;
const KIND_GOGGLES: u32 = 0x7A4C_DFC3;
/// Verified GTA VI gym/workout activity, script, and AnimScene name hashes (`NAMES_GLOBAL`).
const WORKOUT_ACTIVITY_HASHES: [u32; 11] = [
    0x0474_30EA, // Gym
    0xDE5B_B51D, // GymBenchPress
    0x2F84_BFE0, // GymBike
    0x6CDF_0456, // GymPullups
    0x438A_F1AC, // GymPullupsHigh
    0xF5F1_BE35, // GymTreadmill
    0xEF16_8A41, // AWARD_SWITCH_SCENE_WORKOUT_BENCH_001
    0xE466_65FC, // AWARD_SWITCH_SCENE_WORKOUT_BENCH_BASEMENT_001
    0x954C_D286, // AWARD_SWITCH_SCENE_WORKOUT_LEG_PRESS_001
    0x628C_CAFF, // AWARD_SWITCH_SCENE_WORKOUT_PULLUP_001
    0xAFD5_ADEB, // AWARD_SWITCH_SCENE_WORKOUT_PULLUP_BASEMENT_001
];
/// Verified GTA VI public gym staff NPC models (used to auto-detect public gym interiors).
const GYM_STAFF_MODELS: [Model; 4] = [
    Model::from_hash(0x0237_0CF1_84B2_5628), // s_f_x_aa_gymstaffhigh_00
    Model::from_hash(0x26F7_75E4_D8D5_6413), // s_f_x_aa_gymstaffcasual_00
    Model::from_hash(0x7C7B_C910_976E_E5FC), // s_m_x_aa_gymstaffcasual_00
    Model::from_hash(0x9558_BC9C_C4E7_FB41), // s_m_x_aa_gymstaffhigh_00
];
const KIND_BRAS: u32 = 0xA997_270C;
const DEFAULT_GYM_RADIUS: f32 = 25.0;
const GYM_EXIT_MARGIN: f32 = 6.0;
const MAX_GYMS: usize = 10;
/// Re-scan a non-gym interior for gym staff NPCs at most every 30 s (prevents repeated `g.peds()`
/// sweeps in apartment hallways, lobbies, and garages).
const GYM_STAFF_SCAN_MS: u64 = 30_000;
/// Minimum interval between background preset pre-warming calls (at most 1 preset per 2 s while idle).
const PREWARM_INTERVAL_MS: u64 = 2_000;
/// Outfit must stay settled for at least this long after any live clothing/hat/glasses/mask change
/// or apply before background pre-warming runs (eliminates pre-warm churn during accessory toggles).
const PREWARM_SETTLE_MS: u64 = 4_500;
/// Faster settle window for refreshing a `HomeOnly` pre-home restore target if hair/tattoos/body-hair
/// changed while inside Home so leaving Home still hits `Core::prepared` synchronously (~0.2 ms).
const HOME_ONLY_PREWARM_SETTLE_MS: u64 = 1_200;
/// Post-Home-exit guard window (ms): keeps `GUARD_FLAG_HOME_THRESHOLD` armed right after leaving
/// Home (during restore streaming, post-apply cooldown, and doorway/hallway clearance) so GTA VI's
/// safehouse exit script can NEVER flash the default outfit for 1–2 seconds over the restored outfit.
const HOME_EXIT_GUARD_MS: u64 = 5_000;
/// Window (ms) during which a player safehouse sleep time-skip is shared with a companion in the
/// same safehouse so both protagonists wake up in their Sleepwear presets seamlessly.
const SLEEP_SHARE_TIME_SKIP_MS: u64 = 12_000;
/// Delay before flushing manual preset/lock updates to `store.txt` (keeps swap frames
/// completely free of synchronous `FlushFileBuffers` / `MoveFileExW(WRITE_THROUGH)` stalls).
const DEFERRED_SAVE_MS: u64 = 2_500;
/// Ticks inside a gym zone before entering Workout (~0.8 s at 400 ms watcher tick).
const WORKOUT_ZONE_ENTER_TICKS: u8 = 2;
/// Consecutive ticks with no workout signal before restoring the previous outfit (~2.4 s).
const WORKOUT_EXIT_TICKS: u8 = 6;
/// Cadence for the other protagonist (scanned every `OTHER_SCAN_MS` = 1.2 s: ~1.2 s enter, ~2.4 s exit).
const OTHER_WORKOUT_ENTER_TICKS: u8 = 1;
const OTHER_WORKOUT_EXIT_TICKS: u8 = 2;
/// Minimum ticks before a non-sports outfit swap ends a `GameGymSwap`-triggered session (~2.4 s).
const WORKOUT_SWAP_GRACE_TICKS: u8 = 6;
/// Walking this far from where a `GameGymSwap` started exits the workout session (with hysteresis).
const WORKOUT_SWAP_WALK_DIST: f32 = 8.0;
/// Walking this far from where a `GameSleepSwap` / bed started exits Sleepwear when no Homes are saved.
const SLEEP_LEAVE_DIST: f32 = 25.0;
/// In-game clock jump range (2 to 16 hours in minutes) treated as a safehouse bed sleep time-skip.
const SLEEP_TIME_SKIP_MIN_MINS: u32 = 120;
const SLEEP_TIME_SKIP_MAX_MINS: u32 = 960;
/// Maximum player displacement (metres) during a sleep time-skip.
const SLEEP_TIME_SKIP_MAX_MOVE: f32 = 25.0;
/// Post-protagonist-switch enforcement window (ms) so delayed GTA VI switch-script default-outfit
/// resets on the newly-backgrounded protagonist at Home are immediately overridden.
const OTHER_SWITCH_GRACE_MS: u64 = 10_000;
/// Non-PresetKind slot tags for `prewarmed_preset_keys` (kept disjoint from `PresetKind as u8`).
const PREWARM_TAG_HOME_ONLY_RESTORE: u8 = 10;
const PREWARM_TAG_WORKOUT_RESTORE: u8 = 11;
const PREWARM_TAG_SLEEP_RESTORE: u8 = 12;
const MAX_WORKOUT_NAME_CACHE: usize = 8192;
/// Grace window (ms) after the main player unequips a hat / glasses / mask so GTA VI finishes
/// the companion protagonist's native unequip animation without `tick_other` triggering a
/// redundant `Outfit::apply` ped rebuild.
const QUICK_GEAR_UNEQUIP_GRACE_MS: u64 = 4_500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HomeSwitchMode {
    /// Default: equips Home preset inside any Home, Outside preset when leaving.
    Both,
    /// Equips Home preset on entering a Home, and restores whatever outfit the player was
    /// wearing right before entering (including native wardrobe outfits) when leaving.
    HomeOnly,
    /// Leaves clothes untouched inside Homes; equips Outside preset when transitioning outside.
    OutsideOnly,
}

impl HomeSwitchMode {
    const fn key(self) -> &'static str {
        match self {
            HomeSwitchMode::Both => "both",
            HomeSwitchMode::HomeOnly => "home_only",
            HomeSwitchMode::OutsideOnly => "outside_only",
        }
    }

    fn from_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "both" | "home_and_outside" | "all" => Some(HomeSwitchMode::Both),
            "home_only" | "home" => Some(HomeSwitchMode::HomeOnly),
            "outside_only" | "outside" => Some(HomeSwitchMode::OutsideOnly),
            _ => None,
        }
    }

    const fn next(self) -> Self {
        match self {
            HomeSwitchMode::Both => HomeSwitchMode::HomeOnly,
            HomeSwitchMode::HomeOnly => HomeSwitchMode::OutsideOnly,
            HomeSwitchMode::OutsideOnly => HomeSwitchMode::Both,
        }
    }

    fn label_tr(self) -> String {
        TR.t(match self {
            HomeSwitchMode::Both => "lock.home_mode.both",
            HomeSwitchMode::HomeOnly => "lock.home_mode.home_only",
            HomeSwitchMode::OutsideOnly => "lock.home_mode.outside_only",
        })
    }
}

/// Active in-memory `HomeOnly` session for one protagonist: holds the temporary Home preset and
/// the exact outfit worn right before entering Home (so persisted `locked_items` is untouched).
#[derive(Clone, Debug, PartialEq)]
struct HomeOnlySession {
    home_items: Vec<Item>,
    pre_home_items: Vec<Item>,
}

#[derive(Clone, Debug, PartialEq)]
enum HomeSwitchAction {
    None,
    EquipPreset { kind: PresetKind, items: Vec<Item> },
    EquipHomeOnly { items: Vec<Item> },
    RestorePreHome { items: Vec<Item> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkoutMode {
    /// Switch to Workout on gym equipment/activities, game gym outfit swaps, AND inside gyms.
    EquipmentAndGyms,
    /// Switch to Workout only on gym equipment/activities and game gym outfit swaps.
    EquipmentOnly,
}

impl WorkoutMode {
    const fn key(self) -> &'static str {
        match self {
            WorkoutMode::EquipmentAndGyms => "equipment_and_gyms",
            WorkoutMode::EquipmentOnly => "equipment_only",
        }
    }

    fn from_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "equipment_and_gyms" | "both" | "all" => Some(WorkoutMode::EquipmentAndGyms),
            "equipment_only" | "equipment" => Some(WorkoutMode::EquipmentOnly),
            _ => None,
        }
    }

    const fn next(self) -> Self {
        match self {
            WorkoutMode::EquipmentAndGyms => WorkoutMode::EquipmentOnly,
            WorkoutMode::EquipmentOnly => WorkoutMode::EquipmentAndGyms,
        }
    }

    fn label_tr(self) -> String {
        TR.t(match self {
            WorkoutMode::EquipmentAndGyms => "lock.workout_mode.both",
            WorkoutMode::EquipmentOnly => "lock.workout_mode.equipment",
        })
    }
}

/// A player-marked Gym / Workout spot: an interior (by 64-bit name hash) or an outdoor radius.
#[derive(Clone, Copy, Debug, PartialEq)]
enum GymZone {
    Interior(u64),
    Outdoor { pos: Vec3, radius: f32 },
}

impl GymZone {
    fn contains_outdoor_3d(&self, p: Vec3, extra_margin: f32, z_tol: f32) -> bool {
        match *self {
            GymZone::Outdoor { pos, radius } => {
                let xy = Vec3::new(p.x - pos.x, p.y - pos.y, 0.0).length();
                xy < radius + extra_margin && (z_tol <= 0.0 || (p.z - pos.z).abs() <= z_tol)
            }
            GymZone::Interior(_) => false,
        }
    }

    #[cfg(test)]
    fn contains_outdoor(&self, p: Vec3, extra_margin: f32) -> bool {
        self.contains_outdoor_3d(p, extra_margin, 0.0)
    }
}

/// Active special-event outfit categories detected on a ped (each controlled by its own toggle).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SpecialEvents {
    shower: bool,
    towel: bool,
    swim: bool,
    sleep: bool,
}

impl SpecialEvents {
    fn any(self) -> bool {
        self.shower || self.towel || self.swim || self.sleep
    }
}

/// Dynamic matcher for unseen GTA VI sleep / shower AnimScene or script names resolved from `NAMES_GLOBAL`.
fn special_activity_kind_from_name(name: &str) -> (bool, bool) {
    let lower = name.to_ascii_lowercase();
    let is_shower = lower.contains("shower") && !lower.contains("towel");
    let is_sleep = (lower.contains("sleep")
        || lower.contains("go_to_bed")
        || lower.contains("bed_rest")
        || lower.contains("in_bed")
        || lower.contains("on_bed")
        || lower.contains("bed_sit")
        || lower.contains("bed_enter")
        || lower.contains("bed_exit")
        || lower.contains("get_in_bed")
        || lower.contains("get_out_of_bed")
        || lower.contains("lie_in_bed")
        || lower.contains("safehouse_bed")
        || lower.contains("bed_sleep")
        || lower.contains("bed_wake")
        || lower.contains("wake_up")
        || lower.contains("wakeup")
        || lower.contains("pajama")
        || lower.contains("pyjama")
        || lower.contains("nightwear"))
        && !lower.contains("sleeper")
        && !lower.contains("ambient")
        && !lower.contains("bedside")
        && !lower.contains("bedroom");
    (is_shower, is_sleep)
}

/// Forward wrap-around delta in minutes between two 24-hour clock readings (`0..1440`).
const fn clock_forward_delta_minutes(prev: u32, cur: u32) -> u32 {
    (cur + 1440 - prev) % 1440
}

/// Dynamic matcher for native GTA VI Wardrobe, Clothing Shop, Barber, or Tattoo script/AnimScene
/// names so the zero-flash forced-outfit guard always passes intentional shopping/wardrobe changes.
fn is_wardrobe_or_shop_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("wardrobe")
        || lower.contains("closet")
        || lower.contains("clothes_shop")
        || lower.contains("clothing_shop")
        || lower.contains("clothing_store")
        || lower.contains("shop_clothes")
        || lower.contains("fitting_room")
        || lower.contains("dressing_room")
        || lower.contains("barber")
        || lower.contains("hairdress")
        || lower.contains("tattoo_shop")
        || lower.contains("tattoo_parlor")
}

fn next_home_z_tolerance(cur: f32) -> f32 {
    if cur <= 0.0 {
        return HOME_Z_TOLERANCES[0];
    }
    HOME_Z_TOLERANCES
        .iter()
        .copied()
        .find(|&v| v > cur + 0.1)
        .unwrap_or(0.0)
}

fn format_z_tolerance_label(z_tol: f32) -> String {
    if z_tol <= 0.0 {
        TR.t("lock.home_z_unlimited")
    } else if (z_tol - (z_tol as i32 as f32)).abs() < 0.05 {
        TR.f("lock.home_z_metres", &[("z", &format!("{:.0}", z_tol))])
    } else {
        TR.f("lock.home_z_metres", &[("z", &format!("{:.1}", z_tol))])
    }
}

/// Formats an individual Home's Z-bounds detail: `"Global (±3.5 m)"` when inheriting the global
/// setting, or the explicit override (`"±2 m"` / `"Unlimited (2D)"`).
fn format_home_z_override_label(override_z: Option<f32>, global_z: f32) -> String {
    match override_z {
        None => TR.f("lock.home_z_global", &[("z", &format_z_tolerance_label(global_z))]),
        Some(z) => format_z_tolerance_label(z),
    }
}

fn parse_z_tolerance(raw: &str) -> Option<f32> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("unlimited") || trimmed.eq_ignore_ascii_case("2d") || trimmed.eq_ignore_ascii_case("off") {
        return Some(0.0);
    }
    let v: f32 = trimmed.parse().ok()?;
    (v.is_finite() && v >= 0.0 && v <= 500.0).then_some(v)
}

fn encode_gyms(gyms: &[GymZone]) -> String {
    let parts: Vec<String> = gyms
        .iter()
        .map(|z| match *z {
            GymZone::Interior(h) => format!("i:{h:016x}"),
            GymZone::Outdoor { pos, radius } => {
                format!("p:{:.2},{:.2},{:.2},{:.0}", pos.x, pos.y, pos.z, radius)
            }
        })
        .collect();
    parts.join(";")
}

fn decode_gyms(raw: &str) -> Vec<GymZone> {
    let mut out = Vec::new();
    for part in raw.split(';') {
        let part = part.trim();
        if let Some(hex) = part.strip_prefix("i:") {
            if let Ok(h) = u64::from_str_radix(hex.trim(), 16) {
                if h != 0 {
                    out.push(GymZone::Interior(h));
                }
            }
        } else if let Some(coords) = part.strip_prefix("p:") {
            let nums: Vec<f32> = coords.split(',').filter_map(|n| n.trim().parse::<f32>().ok()).collect();
            if nums.len() >= 3 && nums.len() == coords.split(',').count() && nums.iter().all(|n| n.is_finite()) {
                let radius = nums.get(3).copied().filter(|r| *r >= 1.0).unwrap_or(DEFAULT_GYM_RADIUS);
                out.push(GymZone::Outdoor {
                    pos: Vec3::new(nums[0], nums[1], nums[2]),
                    radius,
                });
            }
        }
        if out.len() == MAX_GYMS {
            break;
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkoutTrigger {
    Activity,
    GameGymSwap,
    GymZone,
}

impl WorkoutTrigger {
    const fn name(self) -> &'static str {
        match self {
            WorkoutTrigger::Activity => "activity",
            WorkoutTrigger::GameGymSwap => "game gym outfit swap",
            WorkoutTrigger::GymZone => "gym interior/spot",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct WorkoutSignals {
    activity: bool,
    interior_hash: Option<u64>,
    in_gym_zone: bool,
    pos: Option<Vec3>,
    live_special: SpecialEvents,
}

#[derive(Clone, Debug, PartialEq)]
struct WorkoutSession {
    trigger: WorkoutTrigger,
    /// The saved Workout preset items being protected for this session.
    active_items: Vec<Item>,
    /// What to put back on when the workout finishes (unless Auto-Home/Outside picks a zone preset).
    restore_items: Vec<Item>,
    /// Where the workout started (used for `GameGymSwap` walk-away exit).
    start_pos: Option<Vec3>,
    /// Consecutive ticks without an active workout signal (exit hysteresis).
    absent_ticks: u8,
    /// Total ticks elapsed in this workout session.
    age_ticks: u8,
}

#[derive(Clone, Debug, PartialEq)]
enum WorkoutAction {
    None,
    EquipWorkout {
        items: Vec<Item>,
        trigger: WorkoutTrigger,
    },
    EnforceWorkout {
        items: Vec<Item>,
    },
    Restore {
        items: Vec<Item>,
        reason: &'static str,
        update_home_zone: Option<bool>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SleepTrigger {
    Activity,
    TimeSkip,
    GameSleepSwap,
}

impl SleepTrigger {
    const fn name(self) -> &'static str {
        match self {
            SleepTrigger::Activity => "sleep activity",
            SleepTrigger::TimeSkip => "sleep time-skip",
            SleepTrigger::GameSleepSwap => "game sleepwear swap",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct SleepSignals {
    activity: bool,
    time_skip: bool,
    wearing_game_sleepwear: bool,
    morning_attire_swap: bool,
    pos: Option<Vec3>,
    live_special: SpecialEvents,
}

#[derive(Clone, Debug, PartialEq)]
struct SleepSession {
    trigger: SleepTrigger,
    /// The saved Sleepwear preset items being protected for this session (kept into the next morning!).
    active_items: Vec<Item>,
    /// What to put back on when leaving Home / walking away from the safehouse.
    restore_items: Vec<Item>,
    /// Where the sleep session started (used to exit when no Homes are saved and player walks away).
    start_pos: Option<Vec3>,
}

#[derive(Clone, Debug, PartialEq)]
enum SleepAction {
    None,
    EquipSleepwear {
        items: Vec<Item>,
        trigger: SleepTrigger,
    },
    EnforceSleepwear {
        items: Vec<Item>,
    },
    Restore {
        items: Vec<Item>,
        reason: &'static str,
        update_home_zone: Option<bool>,
    },
}

fn is_known_workout_hash(hash: u32) -> bool {
    WORKOUT_ACTIVITY_HASHES.contains(&hash)
}

/// Dynamic matcher for unseen GTA VI workout/gym script or AnimScene names resolved from
/// `NAMES_GLOBAL`. Excludes NPC/ambient/shop/membership/tattoo/flirt names to prevent false triggers.
fn is_workout_activity_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    for reject in [
        "staff",
        "guest",
        "tattoo",
        "membership",
        "award_flow",
        "flirt",
        "shop",
        "shooting",
        "npc",
        "ambient",
        "manager",
        "reception",
        "clerk",
        "ped_",
        "clothing",
        "mannequin",
    ] {
        if lower.contains(reject) {
            return false;
        }
    }
    lower.contains("workout")
        || lower.starts_with("gym")
        || lower.contains("_gym_")
        || lower.ends_with("_gym")
        || lower.contains("benchpress")
        || lower.contains("bench_press")
        || lower.contains("treadmill")
        || lower.contains("pullup")
        || lower.contains("pull_up")
        || lower.contains("chinup")
        || lower.contains("chin_up")
        || lower.contains("pushup")
        || lower.contains("push_up")
        || lower.contains("situp")
        || lower.contains("sit_up")
        || lower.contains("leg_press")
        || lower.contains("legpress")
        || lower.contains("punching_bag")
        || lower.contains("punchingbag")
        || lower.contains("exercise_bike")
        || lower.contains("barbell")
        || lower.contains("dumbbell")
        || lower.contains("kettlebell")
        || lower.contains("lift_weight")
        || lower.contains("free_weight")
        || lower.contains("weight_bench")
        || lower.contains("squat_rack")
        || lower.contains("calisthenics")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeatClearDecision {
    /// Toggle is off, outfit did not change, or player has no wanted level.
    NoOp,
    /// Clear wanted level and show the toast (outside cooldown window).
    ClearAndNotify,
    /// Clear wanted level silently (inside toast cooldown window to avoid toast spam).
    ClearSilent,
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

    /// The slot's id in the string tables (`lock.slot.<id>`, `lock.slot_short.<id>`).
    const fn id(self) -> &'static str {
        match self {
            Slot::Hats => "hats",
            Slot::Hair => "hair",
            Slot::Shirt => "shirts",
            Slot::Pants => "pants",
            Slot::Underwear => "underwear",
            Slot::Shoes => "shoes",
            Slot::Accessories => "accessories",
        }
    }

    /// The menu row, in the player's language.
    fn label_tr(self) -> String {
        TR.t(&format!("lock.slot.{}", self.id()))
    }

    /// The short name, in the player's language.
    fn short_tr(self) -> String {
        TR.t(&format!("lock.slot_short.{}", self.id()))
    }

    /// The short English name (also the restore reason a slot drift reports).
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

/// Lower-body genital shape kinds in GTA VI's wardrobe catalog (`bodygenitals`, `bodygenitals2`).
/// Kept from the live ped alongside body/genital hair so Outfit Lock never reverts Appearance Menu
/// body-detail choices on load, character switch, or Full Outfit Lock restore.
const fn is_genital_shape_kind(kind: u32) -> bool {
    matches!(kind, 0x2A7A_13A4 | 0xC8BC_4E01)
}

/// Kinds whose live state on the ped always wins over a snapshot or preset (body/genital hair,
/// genital shape, and piercings/earrings): whatever the player picked last (e.g. in the Appearance
/// Menu) stays, and old snapshots/presets never re-inject removed body/genital hair on startup,
/// save load, or character switch.
const fn is_live_kept_kind(kind: u32) -> bool {
    is_body_hair_kind(kind) || is_genital_shape_kind(kind) || is_piercing_kind(kind)
}

/// Kinds that identify which character a saved outfit was made on (head, upper and lower body).
const fn is_identity_kind(kind: u32) -> bool {
    matches!(kind, 0x378A_D10C | 0x3817_131D | 0x4492_5BFD)
}

/// Priority for picking 1 tiny unobtrusive anchor accessory to keep on a ped when an outfit has
/// 0 clothing items (preventing GTA VI from forcing a default outfit switch to jeans + tank top).
/// Lower values are preferred; `0..=5` are tiny jewelry/piercing pieces eligible for cross-outfit
/// memory, `6` are small accessories kept only if already live, and `None` excludes bulky gear
/// (backpacks, towels, goggles, masks, holsters) and normal clothing.
const fn anchor_priority_for_kind(kind: u32) -> Option<u8> {
    if is_piercing_kind(kind) {
        return Some(5);
    }
    match kind {
        0x7939_AA29 => Some(0), // rings
        0xC612_EE21 => Some(1), // anklets
        0xE42F_A6F7 | 0x192E_2C0B => Some(2), // bracelets / braceletleft
        0x7FE8_4E9E => Some(3), // watches
        0x284F_1925 => Some(4), // necklaces
        0xEABE_0032 // gloves
        | 0x30A1_9102 // bodychains
        | 0x2BBA_24D3 // beltbuckles
        | 0xF833_735A // pins
        | 0xF964_BFB7 // tags
        | 0x3F7F_3587 // badges
        | 0x5374_A87E // patches
        | 0x5FC2_9285 // neckwear
        | 0xD49A_5421 // shades
        | 0xAA76_2282 // specs
        => Some(6),
        _ => None,
    }
}

/// Quick-equip headwear / eyewear / mask groups that GTA VI's duo/companion AI mirrors onto the
/// other protagonist when the active player equips one from the item wheel. Intentionally excludes
/// `helmets` (`0x119F_1244`) and diving `goggles` (`0x7A4C_DFC3`) so forced bike/flight helmets
/// and scuba gear are still handled normally.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum QuickGearGroup {
    Hat = 1 << 0,
    Glasses = 1 << 1,
    Mask = 1 << 2,
}

fn quick_gear_group_for_kind(kind: u32) -> Option<QuickGearGroup> {
    match kind {
        0x9925_C067 // hats
        | 0xB8F8_D0AE // bandanas
        | 0xF987_293B // hatpresets
        => Some(QuickGearGroup::Hat),

        0xD49A_5421 // shades
        | 0xAA76_2282 // specs
        | 0xD8A1_F180 // glassesposition
        => Some(QuickGearGroup::Glasses),

        0x7505_EF42 // masks
        | 0xBF71_8B3A // wraps
        => Some(QuickGearGroup::Mask),

        _ => None,
    }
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
fn diff_clothing_only(cur_items: &[Item], locked_items: &[Item], piece_slots: &BTreeMap<u32, Slot>) -> Option<(Vec<Item>, Vec<Item>)> {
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
fn merge_clothing_only(cur_items: &[Item], target_items: &[Item], piece_slots: &BTreeMap<u32, Slot>) -> (Vec<Item>, Vec<Item>, Vec<Item>) {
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

/// Builds the outfit to put on from `target` (a snapshot, preset or merge), but with every
/// live-kept kind (body/genital hair, genital shape, piercings/earrings) taken from the ped as it
/// is now:
/// - the ped wears that kind: keep exactly what it wears (save / Appearance Menu choice wins over
///   any snapshot or preset);
/// - the ped lost it in a mid-session forced clothing swap: put back what it wore right before
///   (`memory`);
/// - otherwise (e.g. shaved / removed on startup, save load, or character switch): leave it absent
///   — NEVER fall back to old body/genital hair baked into a saved snapshot or preset!
fn keep_live_kinds(cur_items: &[Item], target_items: &[Item], kept_kinds: &BTreeMap<u32, u32>, memory: &KeptMemory) -> Vec<Item> {
    let mut live: BTreeMap<u32, Vec<Item>> = BTreeMap::new();
    for &item in cur_items {
        if let Some(&kind) = kept_kinds.get(&item.hash) {
            live.entry(kind).or_default().push(item);
        }
    }
    let mut merged: Vec<Item> = Vec::with_capacity(target_items.len() + live.len());
    for &item in target_items {
        if !kept_kinds.contains_key(&item.hash) {
            merged.push(item);
        }
    }
    let kinds: BTreeSet<u32> = live.keys().chain(memory.keys()).copied().collect();
    for kind in kinds {
        let chosen = live.get(&kind).or_else(|| memory.get(&kind));
        if let Some(items) = chosen {
            merged.extend(items.iter().copied());
        }
    }
    merged.sort_unstable_by_key(|i| (i.hash, i.variant));
    merged.dedup();
    merged
}

/// Per-model memory for live-kept kinds (body/genital hair, genital shape, piercings).
#[derive(Default)]
struct ModelKept {
    memory: KeptMemory,
    last_clothes: Option<Vec<Item>>,
    last_kinds: BTreeSet<u32>,
}

/// Tracks live-kept kinds **per character model** across watcher ticks, character switches, and
/// companion observations so switching Jason <-> Lucia never wipes either character's body/genital
/// hair memory, a forced clothing swap that strips them can be undone, and a deliberate removal
/// (or shaved state on startup/save load) is always respected.
#[derive(Default)]
struct KeptTracker {
    by_model: BTreeMap<u64, ModelKept>,
}

impl KeptTracker {
    fn observe(&mut self, model: Model, cur_items: &[Item], kept_kinds: &BTreeMap<u32, u32>) {
        let entry = self.by_model.entry(model.hash()).or_default();
        let mut live: BTreeMap<u32, Vec<Item>> = BTreeMap::new();
        let mut clothes: Vec<Item> = Vec::new();
        for &item in cur_items {
            match kept_kinds.get(&item.hash) {
                Some(&kind) => live.entry(kind).or_default().push(item),
                None => clothes.push(item),
            }
        }
        clothes.sort_unstable_by_key(|i| (i.hash, i.variant));
        let forced = entry.last_clothes.as_ref().is_some_and(|last| *last != clothes);
        for &kind in &entry.last_kinds {
            if !live.contains_key(&kind) && !forced {
                // Gone while the clothes stayed: the player took it off on purpose.
                entry.memory.insert(kind, Vec::new());
            }
        }
        entry.last_kinds = live.keys().copied().collect();
        for (kind, items) in live {
            entry.memory.insert(kind, items);
        }
        entry.last_clothes = Some(clothes);
    }

    fn memory_for(&self, model: Model) -> KeptMemory {
        self.by_model
            .get(&model.hash())
            .map(|e| e.memory.clone())
            .unwrap_or_default()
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
    let mut cur_locked: Vec<Item> = cur_items.iter().copied().filter(|i| locked_slot_of(i.hash).is_some()).collect();
    let mut want_locked: Vec<Item> = locked_items.iter().copied().filter(|i| locked_slot_of(i.hash).is_some()).collect();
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
    let mut merged: Vec<Item> = cur_items.iter().copied().filter(|i| locked_slot_of(i.hash).is_none()).collect();
    for item in want_locked {
        if !merged.iter().any(|existing| existing.hash == item.hash) {
            merged.push(item);
        }
    }
    merged.sort_unstable_by_key(|i| (i.hash, i.variant));
    merged.dedup();
    Some((merged, first_slot))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PresetKind {
    Home = 0,
    Workout = 1,
    Outside = 2,
    Sleepwear = 3,
}

impl PresetKind {
    const ALL: [PresetKind; 4] = [
        PresetKind::Home,
        PresetKind::Workout,
        PresetKind::Outside,
        PresetKind::Sleepwear,
    ];
    const fn key(self) -> &'static str {
        match self {
            PresetKind::Home => "home",
            PresetKind::Workout => "workout",
            PresetKind::Outside => "outside",
            PresetKind::Sleepwear => "sleepwear",
        }
    }
    const fn name(self) -> &'static str {
        match self {
            PresetKind::Home => "Home",
            PresetKind::Workout => "Workout",
            PresetKind::Outside => "Outside",
            PresetKind::Sleepwear => "Sleepwear",
        }
    }

    /// The preset's name, in the player's language.
    fn name_tr(self) -> String {
        TR.t(&format!("lock.preset.{}", self.key()))
    }
}

/// Jason's and Lucia's player models (the same ones the Appearance Menu uses).
const LEAD_MAN: Model = shared::LEAD_MAN;
const LEAD_WOMAN: Model = shared::LEAD_WOMAN;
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

    fn key(self) -> String {
        match self {
            Character::Jason => String::from("jason"),
            Character::Lucia => String::from("lucia"),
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

    /// [`Character::name`] for the player: Jason and Lucia as they are, "this character" translated.
    fn name_tr(self) -> String {
        match self {
            Character::Other(_) => TR.t("lock.char.this_character"),
            _ => String::from(self.name()),
        }
    }

    /// [`Character::title`] for the player.
    fn title_tr(self) -> String {
        match self {
            Character::Other(_) => TR.t("lock.char.other_model"),
            _ => String::from(self.title()),
        }
    }
}

/// A restore reason (an English id, also logged) as the player reads it.
fn reason_text(reason: &str) -> String {
    let key = match reason {
        "clothing" => "lock.reason.clothing",
        "full outfit" => "lock.reason.full_outfit",
        "hair & piercings" => "lock.reason.hair_piercings",
        "locked outfit" => "lock.reason.locked_outfit",
        "previous outfit" => "lock.reason.previous_outfit",
        "outfit" => "lock.reason.outfit",
        "locked slots" => "lock.reason.locked_slots",
        _ => {
            if let Some(k) = PresetKind::ALL.iter().find(|k| k.name() == reason) {
                return k.name_tr();
            }
            if let Some(s) = Slot::ALL.iter().find(|s| s.short() == reason) {
                return s.short_tr();
            }
            return String::from(reason);
        }
    };
    TR.t(key)
}

type PresetSet = [Vec<Item>; 4];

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

/// Per-ped cache of `PED_IS_WEARING(WORKOUT / SWIMWEAR / SLEEPWEAR / ROBES)` keyed by
/// `(ped_addr, items_sig)` so steady-state 400 ms / 1200 ms watcher ticks make ZERO redundant
/// `PED_IS_WEARING` native calls while the ped's outfit hasn't changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct WearingCache {
    ped_addr: usize,
    items_sig: u64,
    valid: bool,
    workout: bool,
    swim: bool,
    sleep: bool,
}

impl WearingCache {
    fn get(&self, ped_addr: usize, items_sig: u64) -> Option<(bool, bool, bool)> {
        (self.valid && self.ped_addr == ped_addr && self.items_sig == items_sig)
            .then_some((self.workout, self.swim, self.sleep))
    }

    fn set(&mut self, ped_addr: usize, items_sig: u64, workout: bool, swim: bool, sleep: bool) {
        self.ped_addr = ped_addr;
        self.items_sig = items_sig;
        self.valid = true;
        self.workout = workout;
        self.swim = swim;
        self.sleep = sleep;
    }
}

fn items_signature(items: &[Item]) -> u64 {
    shared::fold_cloth_fingerprint(items.len(), items.iter().map(|i| (i.hash, i.variant)))
}

pub struct LockState {
    core: Rc<RefCell<Core>>,
    /// The part is switched on (Outfit Tools menu).
    pub enabled: bool,
    full_lock: bool,
    clothing_only: bool,
    slot_locks: [bool; 7],
    notify_on_restore: bool,
    /// Independent special-event allow toggles (broken out from legacy `allow_special_events`).
    allow_shower: bool,
    allow_towel: bool,
    allow_swim: bool,
    allow_sleep: bool,
    allow_cutscenes: bool,
    /// When ON (default), ensures Outfit Lock never applies a 0-clothing outfit without at least 1
    /// tiny anchor accessory (ring, anklet, bracelet, watch, necklace, or piercing) so GTA VI does
    /// not force a default outfit switch (blue jeans + black tank top).
    keep_anchor_accessory: bool,
    clear_heat_on_swap: bool,
    last_heat_clear_ms: Option<u64>,
    auto_home_outside: bool,
    /// When true (default), leaving a Home requires passing radius + 6 m (and Z + 1 m); when false, exact bounds.
    home_exit_buffer: bool,
    /// Vertical elevation tolerance (metres) for Home & outdoor gym zones (`0.0` = Unlimited 2D).
    home_z_tolerance: f32,
    /// Decoupled Home / Outside Auto-Switch behavior (`Both`, `HomeOnly`, `OutsideOnly`).
    home_switch_mode: HomeSwitchMode,
    /// Per-protagonist active `HomeOnly` sessions (pre-home outfit snapshot + temporary Home preset).
    home_only_sessions: BTreeMap<String, HomeOnlySession>,
    /// Per-protagonist Home-zone tracking for "Also Apply to the Other Protagonist".
    other_in_home: BTreeMap<String, bool>,
    /// Post-exit guard deadline (ms) keeping `GUARD_FLAG_HOME_THRESHOLD` armed after leaving Home so
    /// delayed GTA VI safehouse doorway forced default-outfit swaps are blocked at frame 0.
    home_exit_guard_until_ms: u64,
    /// Restored target outfit held during `home_exit_guard_until_ms` for reactive fallback recovery
    /// if a forced multi-slot doorway swap ever bypassed `0x0277_8520` while `Full Lock` is OFF.
    home_exit_restore_target: Option<(Character, Vec<Item>)>,
    /// Per-protagonist post-exit `GUARD_FLAG_HOME_THRESHOLD` deadline (ms) for the companion.
    other_home_exit_guard_until: BTreeMap<String, u64>,
    /// Tracks whether each companion protagonist was observed in shower/towel state so exiting the
    /// shower immediately re-applies their Sleepwear / Home / Locked outfit instead of letting
    /// GTA VI auto-dress them into default nighttime clothing.
    other_in_shower_or_towel: BTreeMap<String, bool>,
    /// Interiors observed while inside a saved Home (never scanned repeatedly as public gyms).
    home_interiors: BTreeSet<u64>,
    /// Automatically equip the saved Workout preset during workouts and restore after.
    auto_workout: bool,
    workout_mode: WorkoutMode,
    /// Automatically equip the saved Sleepwear preset when sleeping and restore after.
    auto_sleepwear: bool,
    /// Player-marked gym interiors and outdoor workout spots.
    gyms: Vec<GymZone>,
    /// Public gym interior name hashes discovered via gym staff NPCs (cached per session).
    detected_gym_interiors: BTreeSet<u64>,
    last_gym_scan_ms: u64,
    last_gym_scan_interior: Option<u64>,
    /// Last timestamp when an outfit apply ran (suppresses gym ped-pool scans right after a swap).
    last_apply_ms: u64,
    /// Last timestamp when background preset pre-warming ran.
    last_prewarm_ms: u64,
    /// `(character_key, slot_tag)` presets already pre-warmed into `Core::prepared` so adding or
    /// removing hats, glasses, or masks (and any resulting hair-tuck hash swap) NEVER triggers
    /// redundant background `Outfit::new` + `engine::outfit_request` streaming churn!
    prewarmed_preset_keys: BTreeSet<(String, u8)>,
    /// Last live player outfit observed + timestamp when it last changed (debounces pre-warming
    /// so adding/removing hats, glasses, or masks triggers zero background streaming churn).
    last_player_items: Vec<Item>,
    last_outfit_change_ms: u64,
    player_wearing_cache: WearingCache,
    other_wearing_cache: WearingCache,
    /// Alternates non-urgent `g.scripts()` checks to halve steady-state tick cost.
    workout_poll_parity: bool,
    /// Active player's current gym context `(interior_hash, pos)` so a companion protagonist at the
    /// same gym switches into their own Workout preset in sync (`Equipment & Gyms` mode).
    last_player_gym_context: Option<(Option<u64>, Option<Vec3>)>,
    /// Active player's current equipment-workout context `(interior_hash, pos)` so a companion
    /// protagonist nearby / in the same interior ALSO switches into their Workout preset in
    /// `Equipment Only` mode!
    last_player_workout_context: Option<(Option<u64>, Option<Vec3>)>,
    /// Active player's current safehouse sleep context `(interior_hash, pos)` so the uncontrolled
    /// companion protagonist in the same safehouse also switches into their Sleepwear preset when
    /// going to bed / waking up.
    last_player_sleep_context: Option<(Option<u64>, Option<Vec3>)>,
    /// Timestamp (ms) of the most recent safehouse sleep time-skip observed on the player (shared
    /// with a nearby companion for `SLEEP_SHARE_TIME_SKIP_MS`).
    last_player_sleep_time_skip_ms: u64,
    /// Session cache of `NAMES_GLOBAL` workout/gym checks for unseen script/AnimScene hashes.
    workout_name_cache: BTreeMap<u32, bool>,
    /// Session cache of `NAMES_GLOBAL` `(is_shower, is_sleep)` checks for unseen script/AnimScene hashes.
    special_name_cache: BTreeMap<u32, (bool, bool)>,
    /// Session cache of `NAMES_GLOBAL` native wardrobe/shop script/AnimScene checks.
    wardrobe_name_cache: BTreeMap<u32, bool>,
    /// The places that count as Home for Auto-Switch, each with its own radius.
    homes: Vec<Home>,
    in_home_zone: Option<bool>,
    /// The Home the Home page edits (index into `homes`).
    editing_home: usize,
    /// Per-character presets, by `Character::key`.
    presets: BTreeMap<String, PresetSet>,
    /// Pre-0.4.5 presets shared by both protagonists, not yet given to one of them.
    legacy_presets: PresetSet,
    /// The character whose presets the menu and auto-switch use (from the player model).
    character: Option<Character>,
    locked_items: Vec<Item>,
    locked_model: Option<Model>,
    /// Piece -> slot, for the clothing pieces of the shared catalog.
    piece_slots: BTreeMap<u32, Slot>,
    known_non_clothing: BTreeSet<u32>,
    /// Piece -> kind, for live-kept kinds (body/genital hair, piercings/earrings).
    kept_kinds: BTreeMap<u32, u32>,
    kept: KeptTracker,
    /// Head / upper body / lower body pieces: tell Jason's outfits from Lucia's.
    identity_pieces: BTreeSet<u32>,
    /// Towel pieces (`kind = 0x93D8_D754`).
    towel_pieces: BTreeSet<u32>,
    /// Swimsuit and diving goggle pieces (`kind = 0x1FA3_2872 | 0x7A4C_DFC3`).
    swim_pieces: BTreeSet<u32>,
    /// Bra pieces (`kind = 0xA997_270C`): paired with `sports_pieces` to catch Lucia's sports bras.
    bra_pieces: BTreeSet<u32>,
    /// Pieces tagged as sports/track wear in the live catalog (`0xA947_3AB4`).
    sports_pieces: BTreeSet<u32>,
    /// Piece -> quick-equip group (hat / glasses / mask) for companion gear sync preservation.
    quick_gear_pieces: BTreeMap<u32, QuickGearGroup>,
    /// Piece -> anchor priority (`0..=6`) for tiny unobtrusive accessories (anti-outfit-reset).
    anchor_pieces: BTreeMap<u32, u8>,
    /// Piercing / earring pieces (`is_piercing_kind`), which also satisfy GTA VI's non-empty check.
    piercing_pieces: BTreeSet<u32>,
    /// Smallest tiny jewelry/piercing accessory (`priority <= 5`) last observed on each model.
    last_anchor_by_model: BTreeMap<u64, Item>,
    /// Auto-strip lingering unowned mod anti-reset anchors (`0xBD78_0BCC`, `0x71FA_0D78`, etc.)
    /// when opening the native Safehouse Wardrobe while wearing real clothes.
    auto_strip_anchor_wardrobe: bool,
    /// Smallest already-owned tiny Wardrobe jewelry anchor (`priority <= 3`) per protagonist model.
    owned_anchor_by_model: BTreeMap<u64, Item>,
    /// Last scan timestamp (ms) per protagonist model for `owned_anchor_by_model`.
    owned_anchor_scanned_ms: BTreeMap<u64, u64>,
    /// Outfit signature already auto-stripped during the current Wardrobe open session (prevents loops).
    last_wardrobe_auto_strip_sig: Option<(u64, Vec<Item>)>,
    /// Short status badge shown inside the Wardrobe Save Fixer submenu (`WROW_STATUS` detail).
    last_wardrobe_status_badge: Option<String>,
    /// Full last Wardrobe Save Fixer message shown inside the submenu (`WROW_STATUS` description)
    /// so confirmation is unmistakable even when GTA VI's `SHOP_MENU` hides `g.notify` toasts!
    last_wardrobe_status_msg: Option<String>,
    /// Toast queued while GTA VI's `SHOP_MENU` (Wardrobe) was open and hiding `UI_MSG_QUEUE`;
    /// flushed immediately on the first tick after exiting the Wardrobe.
    pending_post_wardrobe_toast: Option<String>,
    /// Protagonist model last observed by `observe_player_quick_gear`.
    player_quick_gear_model: Option<Model>,
    /// Active player's previous quick-equip items per `QuickGearGroup` bit.
    player_last_quick_gear: BTreeMap<u8, Vec<Item>>,
    /// Bitmask of `QuickGearGroup`s the active player equipped during gameplay and is still wearing.
    player_equipped_quick_gear: u8,
    /// Per-group (`Hat`, `Glasses`, `Mask`) grace deadlines (ms) after the main player unequips a
    /// quick-gear item so the companion can finish their native unequip animation without a
    /// redundant ped rebuild.
    player_quick_gear_grace_until: [u64; 3],
    sports_synced: usize,
    /// How many catalog entries the maps above were built from.
    classified: usize,
    /// Last observed outfit per protagonist (`Character::key`) for detecting single-tick game gym
    /// outfit swaps & restoring unlocked outfits without cross-character wipes.
    last_observed_items: BTreeMap<String, Vec<Item>>,
    /// Per-protagonist entry debounce counter for gym zone auto-switch.
    workout_zone_ticks: BTreeMap<String, u8>,
    /// Per-protagonist active automatic workout session (survives character switching mid-gym!).
    workout_sessions: BTreeMap<String, WorkoutSession>,
    /// Per-protagonist gym-zone re-entry suppression after a manual outfit action.
    workout_suppressed_gym: BTreeMap<String, bool>,
    /// Per-protagonist active automatic sleep session (survives character switching & stays into morning!).
    sleep_sessions: BTreeMap<String, SleepSession>,
    /// Last observed in-game clock (`hour * 60 + minute`) and player position for sleep time-skip detection.
    last_clock_minutes: Option<u32>,
    last_clock_pos: Option<Vec3>,
    /// Post-protagonist-switch grace deadline (ms) for immediate companion Home/naked enforcement.
    other_switch_grace_until: u64,
    /// Generation counter for coalescing deferred automatic threshold store saves.
    deferred_save_gen: u64,
    cooldown: u8,
    /// "Also Apply to the Other Protagonist" (off by default).
    other_lead: bool,
    /// The outfit last locked or equipped on Jason / Lucia, by `Character::key`.
    lead_locks: BTreeMap<String, Vec<Item>>,
    other: OtherWatch,
}

/// A place that counts as Home for Auto-Switch: inside `radius` metres of `pos`, with an optional
/// per-home vertical elevation (`Z`) bound override (`None` = inherit global `home_z_tolerance`,
/// `Some(0.0)` = Unlimited 2D / Off, `Some(z)` = `±z` metres).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Home {
    pos: Vec3,
    radius: f32,
    z_tolerance: Option<f32>,
}

impl Home {
    fn new(pos: Vec3) -> Self {
        Self {
            pos,
            radius: DEFAULT_HOME_RADIUS,
            z_tolerance: None,
        }
    }

    /// Effective vertical elevation tolerance for this Home: per-home override when set, else
    /// the global `home_z_tolerance`.
    #[inline]
    fn effective_z_tolerance(&self, global_z_tol: f32) -> f32 {
        self.z_tolerance.unwrap_or(global_z_tol)
    }

    /// Cycles the per-home Z-bounds override: `None` (Global) → `±2 m` → … → `±10 m` →
    /// `Unlimited (2D)` (`0.0`) → `None` (Global).
    fn next_z_tolerance(&self) -> Option<f32> {
        match self.z_tolerance {
            None => Some(HOME_Z_TOLERANCES[0]),
            Some(cur) => {
                let idx = HOME_Z_TOLERANCES.iter().position(|&v| (v - cur).abs() < 0.05);
                match idx {
                    Some(i) if i + 1 < HOME_Z_TOLERANCES.len() => Some(HOME_Z_TOLERANCES[i + 1]),
                    Some(_) => None,
                    None => Some(HOME_Z_TOLERANCES[0]),
                }
            }
        }
    }

    fn dist(&self, p: Vec3) -> f32 {
        self.pos.distance(p)
    }

    /// Horizontal (XY) distance from the Home marker, ignoring elevation.
    fn xy_dist(&self, p: Vec3) -> f32 {
        Vec3::new(p.x - self.pos.x, p.y - self.pos.y, 0.0).length()
    }

    /// Absolute vertical elevation difference (`|Δz|`) from the Home marker.
    fn dz(&self, p: Vec3) -> f32 {
        (p.z - self.pos.z).abs()
    }

    /// Inside the Home cylinder: within horizontal `radius` AND within `z_tol` vertical metres
    /// (or any elevation when `z_tol <= 0.0`).
    fn contains_3d(&self, p: Vec3, z_tol: f32) -> bool {
        self.xy_dist(p) < self.radius && (z_tol <= 0.0 || self.dz(p) <= z_tol)
    }

    /// Clearly out of the Home cylinder: past horizontal `radius + xy_margin` OR past vertical
    /// `z_tol + z_margin` (when `z_tol > 0.0`).
    fn left_3d(&self, p: Vec3, xy_margin: f32, z_tol: f32, z_margin: f32) -> bool {
        let xy_out = if xy_margin <= 0.0 {
            self.xy_dist(p) >= self.radius
        } else {
            self.xy_dist(p) > self.radius + xy_margin
        };
        let z_out = z_tol > 0.0
            && if z_margin <= 0.0 {
                self.dz(p) > z_tol
            } else {
                self.dz(p) > z_tol + z_margin
            };
        xy_out || z_out
    }

    /// Inside the Home (2D / default-unlimited helper for tests).
    #[cfg(test)]
    fn contains(&self, p: Vec3) -> bool {
        self.contains_3d(p, 0.0)
    }

    /// Clearly out of the Home with the default hysteresis margin (2D helper for tests).
    #[cfg(test)]
    fn left(&self, p: Vec3) -> bool {
        self.left_3d(p, HOME_EXIT_MARGIN, 0.0, 0.0)
    }

    /// The next radius in [`HOME_RADII`] (wrapping round).
    fn next_radius(&self) -> f32 {
        HOME_RADII.iter().copied().find(|&r| r > self.radius + 0.5).unwrap_or(HOME_RADII[0])
    }
}

fn encode_homes(homes: &[Home]) -> String {
    let parts: Vec<String> = homes
        .iter()
        .map(|h| match h.z_tolerance {
            None => format!("{:.2},{:.2},{:.2},{:.0}", h.pos.x, h.pos.y, h.pos.z, h.radius),
            Some(z) => format!("{:.2},{:.2},{:.2},{:.0},{:.1}", h.pos.x, h.pos.y, h.pos.z, h.radius, z),
        })
        .collect();
    parts.join(";")
}

/// Parses `x,y,z[,radius[,z_tol]]` entries separated by `;` (missing radius defaults to 18 m;
/// missing `z_tol` defaults to `None` = inherit global `home_z_tolerance`, preserving 100%
/// backward compatibility with existing saved Homes).
fn decode_homes(raw: &str) -> Vec<Home> {
    let mut out = Vec::new();
    for part in raw.split(';') {
        let fields = part.split(',').count();
        let nums: Vec<f32> = part.split(',').filter_map(|n| n.trim().parse::<f32>().ok()).collect();
        if !(3..=5).contains(&fields) || nums.len() != fields || nums.iter().any(|n| !n.is_finite()) {
            continue;
        }
        let radius = nums.get(3).copied().filter(|r| *r >= 1.0).unwrap_or(DEFAULT_HOME_RADIUS);
        let z_tolerance = match nums.get(4).copied() {
            Some(z) if z >= 0.0 => Some(z),
            Some(_) => continue,
            None => None,
        };
        out.push(Home {
            pos: Vec3::new(nums[0], nums[1], nums[2]),
            radius,
            z_tolerance,
        });
        if out.len() == MAX_HOMES {
            break;
        }
    }
    out
}

/// Rate limit and back-off for dressing the other protagonist.
#[derive(Default)]
struct OtherWatch {
    last_scan_ms: u64,
    last_apply_ms: Option<u64>,
    restores: Vec<u64>,
    backoff_until: u64,
    /// The ped dressed last (address) and whether one was seen at the last scan, for the log.
    seen: Option<usize>,
    /// What they wore at the last scan, for the log.
    last_items: Vec<Item>,
}

/// `+added -removed` between two sorted outfits, for the log.
fn outfit_diff(from: &[Item], to: &[Item]) -> String {
    let mut out = String::new();
    for i in to.iter().filter(|i| !from.contains(i)) {
        out.push_str(&format!(" +{:08x}:{}", i.hash, i.variant));
    }
    for i in from.iter().filter(|i| !to.contains(i)) {
        out.push_str(&format!(" -{:08x}:{}", i.hash, i.variant));
    }
    out
}

impl OtherWatch {
    /// May the other protagonist be dressed now?
    fn may_apply(&self, now: u64) -> bool {
        now >= self.backoff_until && self.last_apply_ms.is_none_or(|t| now.saturating_sub(t) >= OTHER_MIN_GAP_MS)
    }

    /// Records a restore; true when it starts a back-off (too many restores in a row).
    fn record(&mut self, now: u64) -> bool {
        self.last_apply_ms = Some(now);
        self.restores.retain(|&t| now.saturating_sub(t) < OTHER_FIGHT_WINDOW_MS);
        self.restores.push(now);
        if self.restores.len() > OTHER_FIGHT_RESTORES {
            self.restores.clear();
            self.backoff_until = now + OTHER_BACKOFF_MS;
            return true;
        }
        false
    }
}

impl LockState {
    pub fn new(core: Rc<RefCell<Core>>) -> Self {
        Self {
            core,
            enabled: true,
            full_lock: false,
            clothing_only: false,
            slot_locks: [false; 7],
            notify_on_restore: true,
            allow_shower: true,
            allow_towel: true,
            allow_swim: true,
            allow_sleep: true,
            allow_cutscenes: true,
            keep_anchor_accessory: true,
            clear_heat_on_swap: false,
            last_heat_clear_ms: None,
            auto_home_outside: false,
            home_exit_buffer: true,
            home_z_tolerance: DEFAULT_HOME_Z_TOLERANCE,
            home_switch_mode: HomeSwitchMode::Both,
            home_only_sessions: BTreeMap::new(),
            other_in_home: BTreeMap::new(),
            home_exit_guard_until_ms: 0,
            home_exit_restore_target: None,
            other_home_exit_guard_until: BTreeMap::new(),
            other_in_shower_or_towel: BTreeMap::new(),
            home_interiors: BTreeSet::new(),
            auto_workout: true,
            workout_mode: WorkoutMode::EquipmentAndGyms,
            auto_sleepwear: true,
            gyms: Vec::new(),
            detected_gym_interiors: BTreeSet::new(),
            last_gym_scan_ms: 0,
            last_gym_scan_interior: None,
            last_apply_ms: 0,
            last_prewarm_ms: 0,
            prewarmed_preset_keys: BTreeSet::new(),
            last_player_items: Vec::new(),
            last_outfit_change_ms: 0,
            player_wearing_cache: WearingCache::default(),
            other_wearing_cache: WearingCache::default(),
            workout_poll_parity: false,
            last_player_gym_context: None,
            last_player_workout_context: None,
            last_player_sleep_context: None,
            last_player_sleep_time_skip_ms: 0,
            workout_name_cache: BTreeMap::new(),
            special_name_cache: BTreeMap::new(),
            wardrobe_name_cache: BTreeMap::new(),
            homes: Vec::new(),
            in_home_zone: None,
            editing_home: 0,
            presets: BTreeMap::new(),
            legacy_presets: [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
            character: None,
            locked_items: Vec::new(),
            locked_model: None,
            piece_slots: BTreeMap::new(),
            known_non_clothing: BTreeSet::new(),
            kept_kinds: BTreeMap::new(),
            kept: KeptTracker::default(),
            identity_pieces: BTreeSet::new(),
            towel_pieces: BTreeSet::new(),
            swim_pieces: BTreeSet::new(),
            bra_pieces: BTreeSet::new(),
            sports_pieces: BTreeSet::new(),
            quick_gear_pieces: BTreeMap::new(),
            anchor_pieces: BTreeMap::new(),
            piercing_pieces: BTreeSet::new(),
            last_anchor_by_model: BTreeMap::new(),
            auto_strip_anchor_wardrobe: true,
            owned_anchor_by_model: BTreeMap::new(),
            owned_anchor_scanned_ms: BTreeMap::new(),
            last_wardrobe_auto_strip_sig: None,
            last_wardrobe_status_badge: None,
            last_wardrobe_status_msg: None,
            pending_post_wardrobe_toast: None,
            player_quick_gear_model: None,
            player_last_quick_gear: BTreeMap::new(),
            player_equipped_quick_gear: 0,
            player_quick_gear_grace_until: [0; 3],
            sports_synced: 0,
            classified: 0,
            last_observed_items: BTreeMap::new(),
            workout_zone_ticks: BTreeMap::new(),
            workout_sessions: BTreeMap::new(),
            workout_suppressed_gym: BTreeMap::new(),
            sleep_sessions: BTreeMap::new(),
            last_clock_minutes: None,
            last_clock_pos: None,
            other_switch_grace_until: 0,
            deferred_save_gen: 0,
            cooldown: 0,
            other_lead: false,
            lead_locks: BTreeMap::new(),
            other: OtherWatch::default(),
        }
    }

    fn has_snapshot(&self) -> bool {
        !self.locked_items.is_empty()
    }

    fn has_any_workout_preset(&self) -> bool {
        self.presets.values().any(|set| !set[PresetKind::Workout as usize].is_empty())
            || !self.legacy_presets[PresetKind::Workout as usize].is_empty()
    }

    fn auto_workout_watching(&self) -> bool {
        self.auto_workout && self.has_any_workout_preset()
    }

    fn has_any_sleepwear_preset(&self) -> bool {
        self.presets.values().any(|set| !set[PresetKind::Sleepwear as usize].is_empty())
    }

    fn auto_sleepwear_watching(&self) -> bool {
        self.auto_sleepwear && self.has_any_sleepwear_preset()
    }

    fn any_active(&self) -> bool {
        self.full_lock
            || self.slot_locks.iter().any(|&b| b)
            || self.auto_home_outside
            || self.auto_workout_watching()
            || self.auto_sleepwear_watching()
    }

    /// "Allow Cutscene Outfits" is on: the lock pauses during cutscenes.
    pub fn allows_cutscenes(&self) -> bool {
        self.allow_cutscenes
    }

    /// The watcher has work for Outfit Lock.
    pub fn watching(&self) -> bool {
        self.enabled && (self.any_active() || self.other_lead || self.auto_strip_anchor_wardrobe)
    }

    /// The watcher has work for the other protagonist: either "Also Apply to the Other
    /// Protagonist" is on, or Auto-Switch Workout / Sleepwear is active (so both Jason & Lucia
    /// auto-switch into their own Workout / Sleepwear presets).
    pub fn watches_other(&self) -> bool {
        self.enabled
            && (self.other_lead
                || self.auto_workout_watching()
                || !self.workout_sessions.is_empty()
                || self.auto_sleepwear_watching()
                || !self.sleep_sessions.is_empty())
    }

    /// For the root menu.
    pub fn status(&self) -> String {
        TR.t(if !self.enabled {
            "status.off"
        } else if self.full_lock {
            "lock.status.full"
        } else if self.slot_locks.iter().any(|&b| b) {
            "lock.status.slots"
        } else if self.auto_home_outside || self.auto_workout_watching() || self.auto_sleepwear_watching() {
            "lock.status.auto_presets"
        } else {
            "status.on"
        })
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
            Some(last) if now_ms.saturating_sub(last) < HEAT_CLEAR_COOLDOWN_MS => HeatClearDecision::ClearSilent,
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
        s.set_bool(KEY_ALLOW_SHOWER, self.allow_shower);
        s.set_bool(KEY_ALLOW_TOWEL, self.allow_towel);
        s.set_bool(KEY_ALLOW_SWIM, self.allow_swim);
        s.set_bool(KEY_ALLOW_SLEEP, self.allow_sleep);
        s.set_bool("outfit_lock.allow_cutscene", self.allow_cutscenes);
        s.set_bool(KEY_KEEP_ANCHOR, self.keep_anchor_accessory);
        s.set_bool(KEY_AUTO_STRIP_ANCHOR, self.auto_strip_anchor_wardrobe);
        s.set_bool(KEY_CLEAR_HEAT_ON_SWAP, self.clear_heat_on_swap);
        s.set_bool("outfit_lock.auto_home_outside", self.auto_home_outside);
        s.set_bool(KEY_HOME_EXIT_BUFFER, self.home_exit_buffer);
        s.set_str(KEY_HOME_Z_TOLERANCE, &format!("{:.1}", self.home_z_tolerance));
        s.set_str(KEY_HOME_SWITCH_MODE, self.home_switch_mode.key());
        s.set_bool(KEY_AUTO_WORKOUT, self.auto_workout);
        s.set_str(KEY_WORKOUT_MODE, self.workout_mode.key());
        s.set_bool(KEY_AUTO_SLEEPWEAR, self.auto_sleepwear);
        if self.gyms.is_empty() {
            s.remove_key(KEY_GYMS);
        } else {
            s.set_str(KEY_GYMS, &encode_gyms(&self.gyms));
        }
        s.set_bool(KEY_OTHER_LEAD, self.other_lead);
        for who in [Character::Jason, Character::Lucia] {
            let k = format!("{LEAD_PREFIX}{}", who.key());
            match self.lead_locks.get(&who.key()) {
                Some(items) if !items.is_empty() => s.set_str(&k, &encode_items(items)),
                _ => s.remove_key(&k),
            }
        }
        if self.homes.is_empty() {
            s.remove_key(KEY_HOMES);
        } else {
            s.set_str(KEY_HOMES, &encode_homes(&self.homes));
        }
        s.remove_key(KEY_HOME_POS_LEGACY);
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

    fn save_setting(&self, g: &Game<'_>, key: &str, value: impl core::fmt::Display) {
        let cfg = g.settings();
        let _ = cfg.set(key, value);
        let _ = cfg.save();
    }

    fn load_from(&mut self, s: &impl StateStore) -> u8 {
        self.clothing_only = s.get_bool("outfit_lock.clothing_only").unwrap_or(false);
        self.notify_on_restore = s.get_bool("outfit_lock.notify").unwrap_or(true);
        let legacy_special = s.get_bool("outfit_lock.allow_special").unwrap_or(true);
        self.allow_shower = s.get_bool(KEY_ALLOW_SHOWER).unwrap_or(legacy_special);
        self.allow_towel = s.get_bool(KEY_ALLOW_TOWEL).unwrap_or(legacy_special);
        self.allow_swim = s.get_bool(KEY_ALLOW_SWIM).unwrap_or(legacy_special);
        self.allow_sleep = s.get_bool(KEY_ALLOW_SLEEP).unwrap_or(legacy_special);
        self.allow_cutscenes = s.get_bool("outfit_lock.allow_cutscene").unwrap_or(true);
        self.keep_anchor_accessory = s.get_bool(KEY_KEEP_ANCHOR).unwrap_or(true);
        self.auto_strip_anchor_wardrobe = s.get_bool(KEY_AUTO_STRIP_ANCHOR).unwrap_or(true);
        self.clear_heat_on_swap = s.get_bool(KEY_CLEAR_HEAT_ON_SWAP).unwrap_or(false);
        self.auto_home_outside = s.get_bool("outfit_lock.auto_home_outside").unwrap_or(false);
        self.home_exit_buffer = s.get_bool(KEY_HOME_EXIT_BUFFER).unwrap_or(true);
        self.home_z_tolerance = s
            .get_str(KEY_HOME_Z_TOLERANCE)
            .and_then(|raw| parse_z_tolerance(&raw))
            .unwrap_or(DEFAULT_HOME_Z_TOLERANCE);
        self.home_switch_mode = s
            .get_str(KEY_HOME_SWITCH_MODE)
            .and_then(|raw| HomeSwitchMode::from_key(&raw))
            .unwrap_or(HomeSwitchMode::Both);
        self.auto_workout = s.get_bool(KEY_AUTO_WORKOUT).unwrap_or(true);
        self.workout_mode = s
            .get_str(KEY_WORKOUT_MODE)
            .and_then(|raw| WorkoutMode::from_key(&raw))
            .unwrap_or(WorkoutMode::EquipmentAndGyms);
        self.auto_sleepwear = s.get_bool(KEY_AUTO_SLEEPWEAR).unwrap_or(true);
        self.gyms = s.get_str(KEY_GYMS).map(|raw| decode_gyms(&raw)).unwrap_or_default();
        self.other_lead = s.get_bool(KEY_OTHER_LEAD).unwrap_or(false);
        for who in [Character::Jason, Character::Lucia] {
            if let Some(raw) = s.get_str(&format!("{LEAD_PREFIX}{}", who.key())) {
                let items = decode_items(&raw);
                if !items.is_empty() {
                    self.lead_locks.insert(who.key(), items);
                }
            }
        }
        // The Homes; before 0.5.10 one Home zone with an 18 m radius.
        self.homes = match s.get_str(KEY_HOMES) {
            Some(raw) => decode_homes(&raw),
            None => s.get_str(KEY_HOME_POS_LEGACY).map(|raw| decode_homes(&raw)).unwrap_or_default(),
        };
        for (rest, raw) in s.entries_with_prefix(PRESET_PREFIX) {
            // "home" (pre-0.4.5, shared) or "<character>.home".
            let (who, kind) = match rest.rsplit_once('.') {
                Some((who, kind)) => (Some(who), kind),
                None => (None, rest.as_str()),
            };
            let Some(kind) = PresetKind::ALL.into_iter().find(|k| k.key() == kind) else {
                continue;
            };
            let items = decode_items(&raw);
            match who {
                None => self.legacy_presets[kind as usize] = items,
                Some(who) if Character::from_key(who).is_some() => {
                    self.presets.entry(String::from(who)).or_default()[kind as usize] = items;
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
                    let model = Model::from_hash(model_hash);
                    // Saved before the per-protagonist record existed: it is this lead's outfit.
                    let who = Character::of(model);
                    if !matches!(who, Character::Other(_)) && !self.lead_locks.contains_key(&who.key()) {
                        self.lead_locks.insert(who.key(), items.clone());
                    }
                    self.locked_items = items;
                    self.locked_model = Some(model);
                    self.full_lock = full;
                    self.set_slot_mask(mask);
                }
            }
        }
        mask
    }

    pub fn load_saved(&mut self, g: &Game<'_>) -> bool {
        let s = g.store();
        let mask = self.load_from(&s);
        let cfg = g.settings();
        if let Some(v) = cfg.get_bool(SETTING_ALLOW_SHOWER) {
            self.allow_shower = v;
        }
        if let Some(v) = cfg.get_bool(SETTING_ALLOW_TOWEL) {
            self.allow_towel = v;
        }
        if let Some(v) = cfg.get_bool(SETTING_ALLOW_SWIM) {
            self.allow_swim = v;
        }
        if let Some(v) = cfg.get_bool(SETTING_ALLOW_SLEEP) {
            self.allow_sleep = v;
        }
        if let Some(v) = cfg.get_bool(SETTING_HOME_EXIT_BUFFER) {
            self.home_exit_buffer = v;
        }
        if let Some(v) = cfg.get(SETTING_HOME_Z_TOLERANCE).and_then(|raw| parse_z_tolerance(&raw)) {
            self.home_z_tolerance = v;
        }
        if let Some(mode) = cfg.get(SETTING_HOME_SWITCH_MODE).and_then(|raw| HomeSwitchMode::from_key(&raw)) {
            self.home_switch_mode = mode;
        }
        if let Some(v) = cfg.get_bool(SETTING_AUTO_WORKOUT) {
            self.auto_workout = v;
        }
        if let Some(mode) = cfg.get(SETTING_WORKOUT_MODE).and_then(|raw| WorkoutMode::from_key(&raw)) {
            self.workout_mode = mode;
        }
        if let Some(v) = cfg.get_bool(SETTING_AUTO_SLEEPWEAR) {
            self.auto_sleepwear = v;
        }
        if let Some(v) = cfg.get_bool(SETTING_KEEP_ANCHOR) {
            self.keep_anchor_accessory = v;
        }
        if let Some(v) = cfg.get_bool(SETTING_AUTO_STRIP_ANCHOR) {
            self.auto_strip_anchor_wardrobe = v;
        }
        let locked = self.locked_items.clone();
        self.refresh_piece_slots_for(&locked);
        viper::log!(
            "outfit-lock: restored saved state ({} locked items, full={}, clothing_only={}, allow=[shower={},towel={},swim={},sleep={}], keep_anchor={}, clear_heat={}, mask=0x{:02x}, auto_home={}, home_mode={}, exit_buf={}, z_tol={:.1}, auto_workout={}, workout_mode={}, auto_sleepwear={}, gyms={}, homes=[{}])",
            self.locked_items.len(),
            self.full_lock,
            self.clothing_only,
            self.allow_shower,
            self.allow_towel,
            self.allow_swim,
            self.allow_sleep,
            self.keep_anchor_accessory,
            self.clear_heat_on_swap,
            mask,
            self.auto_home_outside,
            self.home_switch_mode.key(),
            self.home_exit_buffer,
            self.home_z_tolerance,
            self.auto_workout,
            self.workout_mode.key(),
            self.auto_sleepwear,
            self.gyms.len(),
            encode_homes(&self.homes)
        );
        self.any_active()
    }

    fn classify(&mut self, hash: u32, kind: u32) {
        if kind == KIND_TOWEL || matches!(hash, GARMENT_TOWELSHOWER_MR1 | GARMENT_TOWELSHOWER_FR1) {
            self.towel_pieces.insert(hash);
        }
        if matches!(kind, KIND_SWIMSUIT | KIND_GOGGLES) {
            self.swim_pieces.insert(hash);
        }
        if kind == KIND_BRAS {
            self.bra_pieces.insert(hash);
        }
        if is_live_kept_kind(kind) {
            self.kept_kinds.insert(hash, kind);
        }
        if is_piercing_kind(kind) {
            self.piercing_pieces.insert(hash);
        }
        if let Some(prio) = anchor_priority_for_kind(kind) {
            self.anchor_pieces.insert(hash, prio);
        }
        if is_identity_kind(kind) {
            self.identity_pieces.insert(hash);
        }
        if let Some(group) = quick_gear_group_for_kind(kind) {
            self.quick_gear_pieces.insert(hash, group);
        }
        if let Some(s) = slot_for_kind(kind) {
            self.piece_slots.insert(hash, s);
        } else {
            self.known_non_clothing.insert(hash);
        }
    }

    /// Ensures every hash in `items` is classified (the shared catalog reads NPC-only pieces from
    /// the NPC index and rescans the live wardrobe catalog for newly streamed ones), then brings
    /// the slot maps up to date with the catalog. Fast-paths with zero allocations when every hash
    /// is already classified and the catalog hasn't grown.
    fn refresh_piece_slots_for(&mut self, items: &[Item]) {
        self.refresh_piece_slots_inner(items, false);
    }

    /// Live-ped fast path (`watch_tick` / `tick_other`): probes `PIECES_GLOBAL` only without ever
    /// parsing the 916 KB `NPC_CACHE` synchronously on the game thread when a new hat, glasses,
    /// mask, or hair-tuck piece appears on the player.
    pub(crate) fn refresh_live_piece_slots_for(&mut self, items: &[Item]) {
        self.refresh_piece_slots_inner(items, true);
    }

    fn refresh_piece_slots_inner(&mut self, items: &[Item], live_only: bool) {
        let all_known = items
            .iter()
            .all(|i| self.piece_slots.contains_key(&i.hash) || self.known_non_clothing.contains(&i.hash));
        {
            let c = self.core.borrow();
            if all_known && c.catalog.len() == self.classified && c.catalog.sports_len() == self.sports_synced {
                return;
            }
        }
        let core = Rc::clone(&self.core);
        let mut c = core.borrow_mut();
        if !all_known {
            if live_only {
                c.know_live_items(items);
            } else {
                c.know_items(items);
            }
        }
        let need_kinds = c.catalog.len() != self.classified;
        let fresh: Vec<(u32, u32)> = if need_kinds {
            let slice = c.catalog.entries_since(self.classified).to_vec();
            self.classified = c.catalog.len();
            slice
        } else {
            Vec::new()
        };
        let fresh_sports: Vec<u32> = {
            let count = c.catalog.sports_len();
            if count != self.sports_synced {
                let slice = c.catalog.sports_since(self.sports_synced).to_vec();
                self.sports_synced = count;
                slice
            } else {
                Vec::new()
            }
        };
        // Mark hashes confirmed absent from `PIECES_GLOBAL` as known non-clothing so `all_known`
        // converges to `true` after one O(1) probe instead of re-entering on every 400 ms tick!
        let missed: Vec<u32> = if !all_known {
            items
                .iter()
                .map(|i| i.hash)
                .filter(|&h| {
                    !self.piece_slots.contains_key(&h)
                        && !self.known_non_clothing.contains(&h)
                        && c.catalog.is_missed(h)
                })
                .collect()
        } else {
            Vec::new()
        };
        drop(c);
        for (hash, kind) in fresh {
            self.classify(hash, kind);
        }
        for hash in fresh_sports {
            self.sports_pieces.insert(hash);
        }
        for hash in missed {
            self.known_non_clothing.insert(hash);
        }
    }

    /// Keeps the NPC sets of the locked outfit loaded, releases the rest.
    fn keep_locked_sets(&self) {
        let mut c = self.core.borrow_mut();
        c.set_keep(Keeper::Lock, &self.locked_items);
        c.release_unused_sets();
    }

    fn detect_special_events(&self, items: &[Item], live: SpecialEvents) -> SpecialEvents {
        let towel = live.towel
            || items
                .iter()
                .any(|i| self.towel_pieces.contains(&i.hash) || matches!(i.hash, GARMENT_TOWELSHOWER_MR1 | GARMENT_TOWELSHOWER_FR1));
        let swim = live.swim || items.iter().any(|i| self.swim_pieces.contains(&i.hash));
        let sleep = live.sleep;
        // Showering either activates a shower script/scene or strips the ped to <= 2 items.
        let shower = live.shower || (!towel && !swim && !sleep && items.len() <= 2);
        SpecialEvents {
            shower,
            towel,
            swim,
            sleep,
        }
    }

    fn allows_special(&self, ev: SpecialEvents) -> bool {
        (ev.shower && self.allow_shower)
            || (ev.towel && self.allow_towel)
            || (ev.swim && self.allow_swim)
            || (ev.sleep && self.allow_sleep)
    }

    fn special_allowed_for(&self, items: &[Item], live: SpecialEvents) -> bool {
        self.allows_special(self.detect_special_events(items, live))
    }

    #[cfg(test)]
    fn is_special_event_outfit(&self, items: &[Item]) -> bool {
        self.detect_special_events(items, SpecialEvents::default()).any()
    }

    /// Checks whether any hash in `hashes` is a verified or dynamically resolved GTA VI
    /// shower or sleep activity (`NAMES_GLOBAL`, cached per session).
    fn special_activity_from_hashes(&mut self, hashes: impl IntoIterator<Item = u32>) -> (bool, bool) {
        let mut is_shower = false;
        let mut is_sleep = false;
        let mut unseen: Vec<u32> = Vec::new();
        for hash in hashes {
            if hash == 0 {
                continue;
            }
            if hash == AWARD_ACTION_SHOWER_001 {
                is_shower = true;
                continue;
            }
            if hash == AWARD_ACTION_SLEEP_001 {
                is_sleep = true;
                continue;
            }
            if let Some(&(sh, sl)) = self.special_name_cache.get(&hash) {
                is_shower |= sh;
                is_sleep |= sl;
                continue;
            }
            unseen.push(hash);
        }
        if !unseen.is_empty() {
            let resolved = shared::resolve_names(&unseen);
            for hash in unseen {
                let pair = resolved
                    .get(&hash)
                    .map(|n| special_activity_kind_from_name(n))
                    .unwrap_or((false, false));
                if self.special_name_cache.len() < MAX_WORKOUT_NAME_CACHE {
                    self.special_name_cache.insert(hash, pair);
                }
                is_shower |= pair.0;
                is_sleep |= pair.1;
            }
        }
        (is_shower, is_sleep)
    }

    fn clothing_only_active(&self) -> bool {
        self.clothing_only && !self.piece_slots.is_empty()
    }

    #[cfg(test)]
    fn is_item_in_locked_slot(&self, hash: u32) -> Option<Slot> {
        let s = *self.piece_slots.get(&hash)?;
        if self.clothing_only && !s.is_clothing() {
            return None;
        }
        self.slot_locks[s as usize].then_some(s)
    }

    fn locked_clothing_count(&self) -> usize {
        if self.piece_slots.is_empty() {
            self.locked_items.len()
        } else {
            self.locked_items
                .iter()
                .filter(|i| is_clothing_item(&self.piece_slots, i.hash))
                .count()
        }
    }

    /// Active horizontal exit hysteresis buffer (metres): `+6 m` when Home Exit Buffer is on, `0 m` when off.
    fn home_exit_margin(&self) -> f32 {
        if self.home_exit_buffer {
            HOME_EXIT_MARGIN
        } else {
            0.0
        }
    }

    /// Active vertical exit hysteresis buffer (metres): `+1 m` when Home Exit Buffer is on, `0 m` when off.
    fn home_z_exit_margin(&self) -> f32 {
        if self.home_exit_buffer {
            HOME_Z_EXIT_MARGIN
        } else {
            0.0
        }
    }

    /// Arms the 5-second post-exit `GUARD_FLAG_HOME_THRESHOLD` window so delayed GTA VI safehouse
    /// doorway default-outfit swaps during restore streaming or hallway clearance are blocked at
    /// frame 0 (and backed by `home_exit_restore_target` for reactive fallback).
    fn arm_home_exit_guard(&mut self, who: Character, target: Vec<Item>) {
        let now = self.core.borrow().now;
        self.home_exit_guard_until_ms = now.saturating_add(HOME_EXIT_GUARD_MS);
        self.home_exit_restore_target = (!target.is_empty()).then_some((who, target));
    }

    /// Clears the post-exit guard window (e.g. on re-entering Home, opening Wardrobe/Shop/menu,
    /// character switch, or manual outfit/preset action).
    fn clear_home_exit_guard(&mut self) {
        self.home_exit_guard_until_ms = 0;
        self.home_exit_restore_target = None;
    }

    /// True while `who` is inside the short post-Home-exit transition guard window.
    fn is_home_exit_guard_active(&self, who: Character) -> bool {
        self.auto_home_outside
            && self.home_exit_guard_until_ms != 0
            && self.core.borrow().now < self.home_exit_guard_until_ms
            && self.home_exit_restore_target.as_ref().is_none_or(|(w, _)| *w == who)
    }

    /// Auto-Switch at `pos`: `Some(true)` to switch to Home (inside any Home's 3D cylinder),
    /// `Some(false)` to switch to Outside (past every Home's cylinder plus the configured exit
    /// buffer, OR past the configured cylinder when GTA VI's safehouse doorway exit script just
    /// fired a forced default-outfit swap), `None` to stay (no Homes, no change, or inside the
    /// exit buffer band with no doorway swap).
    fn home_switch_with_doorway(&self, pos: Vec3, doorway_swap: bool) -> Option<bool> {
        if self.homes.is_empty() {
            return None;
        }
        let margin = self.home_exit_margin();
        let z_tol = self.home_z_tolerance;
        let z_margin = self.home_z_exit_margin();
        let inside = self
            .homes
            .iter()
            .any(|h| h.contains_3d(pos, h.effective_z_tolerance(z_tol)));
        let outside = self
            .homes
            .iter()
            .all(|h| h.left_3d(pos, margin, h.effective_z_tolerance(z_tol), z_margin));
        match self.in_home_zone {
            Some(true) if outside => Some(false),
            // Tightened Home Exit Buffer: once the player has ALREADY crossed past every Home's
            // configured radius/height (`!inside`, inside the +6 m / +1 m exit buffer band) AND
            // GTA VI's safehouse doorway exit script fires its forced default-outfit swap
            // (intercepted at frame 0 by `detour_ped_apply`), complete the Home exit IMMEDIATELY
            // instead of waiting another 6 metres! While still INSIDE any Home cylinder
            // (`inside == true`, e.g. Apartment 202's landing), stay in the Home outfit.
            Some(true) if !inside && doorway_swap => Some(false),
            Some(false) | None if inside => Some(true),
            None if outside => Some(false),
            _ => None,
        }
    }

    #[cfg(test)]
    fn home_switch(&self, pos: Vec3) -> Option<bool> {
        self.home_switch_with_doorway(pos, false)
    }

    /// Evaluates one Home <-> Outside transition for `who` at `pos`, respecting `home_switch_mode`
    /// (`Both`, `HomeOnly` with live pre-home snapshot & restore, `OutsideOnly`),
    /// `home_exit_buffer`, and optional frame-0 intercepted doorway exit swaps (`doorway_swap`).
    /// Pure (no game calls) so every mode & edge case is unit-tested.
    fn evaluate_home_switch_with_doorway(
        &mut self,
        who: Character,
        model: Model,
        cur_items: &[Item],
        pos: Vec3,
        doorway_swap: bool,
    ) -> HomeSwitchAction {
        if !self.auto_home_outside || self.has_workout_session(who) {
            return HomeSwitchAction::None;
        }
        let Some(now_home) = self.home_switch_with_doorway(pos, doorway_swap) else {
            return HomeSwitchAction::None;
        };
        let was_home = self.in_home_zone == Some(true);
        self.in_home_zone = Some(now_home);
        if now_home {
            self.clear_home_exit_guard();
        }
        match (self.home_switch_mode, now_home) {
            (HomeSwitchMode::Both, true) => {
                let items = self.preset(who, PresetKind::Home);
                if items.is_empty() {
                    HomeSwitchAction::None
                } else {
                    HomeSwitchAction::EquipPreset {
                        kind: PresetKind::Home,
                        items,
                    }
                }
            }
            (HomeSwitchMode::Both | HomeSwitchMode::OutsideOnly, false) => {
                let items = self.preset(who, PresetKind::Outside);
                if items.is_empty() {
                    HomeSwitchAction::None
                } else {
                    if was_home {
                        self.arm_home_exit_guard(who, items.clone());
                    }
                    HomeSwitchAction::EquipPreset {
                        kind: PresetKind::Outside,
                        items,
                    }
                }
            }
            (HomeSwitchMode::OutsideOnly, true) => HomeSwitchAction::None,
            (HomeSwitchMode::HomeOnly, true) => {
                let home_preset = self.preset(who, PresetKind::Home);
                if home_preset.is_empty() {
                    return HomeSwitchAction::None;
                }
                let key = who.key();
                let pre_home_items = match self.home_only_sessions.get(&key) {
                    Some(existing) => existing.pre_home_items.clone(),
                    None => cur_items.to_vec(),
                };
                let target = self.merge_workout_target(model, cur_items, &home_preset);
                self.prewarmed_preset_keys.remove(&(key.clone(), PREWARM_TAG_HOME_ONLY_RESTORE));
                self.home_only_sessions.insert(
                    key,
                    HomeOnlySession {
                        home_items: home_preset,
                        pre_home_items,
                    },
                );
                HomeSwitchAction::EquipHomeOnly { items: target }
            }
            (HomeSwitchMode::HomeOnly, false) => {
                let Some(sess) = self.home_only_sessions.remove(&who.key()) else {
                    return HomeSwitchAction::None;
                };
                if sess.pre_home_items.is_empty() {
                    return HomeSwitchAction::None;
                }
                let target = self.merge_workout_target(model, cur_items, &sess.pre_home_items);
                if was_home {
                    self.arm_home_exit_guard(who, target.clone());
                }
                HomeSwitchAction::RestorePreHome { items: target }
            }
        }
    }

    #[cfg(test)]
    fn evaluate_home_switch(&mut self, who: Character, model: Model, cur_items: &[Item], pos: Vec3) -> HomeSwitchAction {
        self.evaluate_home_switch_with_doorway(who, model, cur_items, pos, false)
    }

    /// The Home `pos` is inside (the nearest one when several overlap), respecting per-home &
    /// global Z elevation bounds.
    fn home_at(&self, pos: Vec3) -> Option<usize> {
        let z_tol = self.home_z_tolerance;
        self.homes
            .iter()
            .enumerate()
            .filter(|(_, h)| h.contains_3d(pos, h.effective_z_tolerance(z_tol)))
            .min_by(|a, b| a.1.dist(pos).total_cmp(&b.1.dist(pos)))
            .map(|(i, _)| i)
    }

    /// For the log: each Home's horizontal/vertical distance and cylinder bounds from `pos`.
    fn homes_summary(&self, pos: Vec3) -> String {
        let z_tol = self.home_z_tolerance;
        let parts: Vec<String> = self
            .homes
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let hz = h.effective_z_tolerance(z_tol);
                if hz > 0.0 {
                    format!(
                        "home {} xy {:.1} m dz {:.1} m (r {:.0}, z ±{:.1})",
                        i + 1,
                        h.xy_dist(pos),
                        h.dz(pos),
                        h.radius,
                        hz
                    )
                } else {
                    format!("home {} xy {:.1} m (r {:.0}, 2D)", i + 1, h.xy_dist(pos), h.radius)
                }
            })
            .collect();
        parts.join(", ")
    }

    /// "Add Current Spot as a Home": inside a Home, moves that Home to `pos`; else adds a Home at
    /// `pos`. Returns the Home's index and whether it was added, or `None` at [`MAX_HOMES`].
    fn add_or_move_home(&mut self, pos: Vec3) -> Option<(usize, bool)> {
        if let Some(i) = self.home_at(pos) {
            self.homes[i].pos = pos;
            self.in_home_zone = Some(true);
            return Some((i, false));
        }
        if self.homes.len() >= MAX_HOMES {
            return None;
        }
        self.homes.push(Home::new(pos));
        self.in_home_zone = Some(true);
        Some((self.homes.len() - 1, true))
    }

    /// Whether `hash` is a sports/track top (including sports bras, excluding swimsuits & towels).
    fn is_sports_top(&self, hash: u32) -> bool {
        if !self.sports_pieces.contains(&hash)
            || self.towel_pieces.contains(&hash)
            || self.swim_pieces.contains(&hash)
        {
            return false;
        }
        self.piece_slots.get(&hash) == Some(&Slot::Shirt) || self.bra_pieces.contains(&hash)
    }

    /// Whether `hash` is a sports/track bottom (shorts, track pants, base sports bottoms).
    fn is_sports_bottom(&self, hash: u32) -> bool {
        if !self.sports_pieces.contains(&hash)
            || self.towel_pieces.contains(&hash)
            || self.swim_pieces.contains(&hash)
        {
            return false;
        }
        self.piece_slots.get(&hash) == Some(&Slot::Pants)
    }

    /// True if `items` represents an active sports/gym outfit (sports top + sports bottom, OR
    /// shirtless with sports bottoms). Never matches sports socks alone or swimsuits.
    fn is_wearing_sports_outfit(&self, items: &[Item]) -> bool {
        if self.sports_pieces.is_empty() {
            return false;
        }
        let has_sports_top = items.iter().any(|i| self.is_sports_top(i.hash));
        let has_sports_bottom = items.iter().any(|i| self.is_sports_bottom(i.hash));
        let has_any_shirt = items.iter().any(|i| self.piece_slots.get(&i.hash) == Some(&Slot::Shirt));
        (has_sports_top && has_sports_bottom) || (has_sports_bottom && !has_any_shirt)
    }

    /// Detects a single-tick transition where GTA VI auto-equips its default gym outfit (e.g.
    /// stepping onto home gym equipment): newly added items contain BOTH a sports top and sports
    /// bottom, OR a sports bottom while stripping the previous shirt. Ignores sports socks alone,
    /// swimsuits/towels/sleepwear, and outfits that already match the player's saved Workout preset.
    fn is_game_gym_outfit_swap(&self, prev: &[Item], cur: &[Item], workout_preset: &[Item]) -> bool {
        if prev.is_empty() || prev == cur || self.sports_pieces.is_empty() {
            return false;
        }
        if self.detect_special_events(cur, SpecialEvents::default()).any() {
            return false;
        }
        // Already wearing the player's own Workout preset.
        if cur == workout_preset
            || (!self.piece_slots.is_empty() && diff_clothing_only(cur, workout_preset, &self.piece_slots).is_none())
        {
            return false;
        }
        // Must be a fresh transition into sports wear (not already wearing a sports outfit).
        if self.is_wearing_sports_outfit(prev) {
            return false;
        }
        let added_sports_top = cur.iter().any(|i| !prev.contains(i) && self.is_sports_top(i.hash));
        let added_sports_bottom = cur.iter().any(|i| !prev.contains(i) && self.is_sports_bottom(i.hash));
        if added_sports_top && added_sports_bottom {
            return true;
        }
        let removed_shirt = prev
            .iter()
            .any(|i| !cur.contains(i) && self.piece_slots.get(&i.hash) == Some(&Slot::Shirt));
        let has_any_shirt = cur.iter().any(|i| self.piece_slots.get(&i.hash) == Some(&Slot::Shirt));
        added_sports_bottom && removed_shirt && !has_any_shirt
    }

    /// Merges a target preset or restore outfit onto `cur_items` respecting Clothing Only,
    /// live-kept body/genital hair & piercings, and the anti-outfit-reset anchor accessory guard.
    fn merge_workout_target(&self, model: Model, cur_items: &[Item], target_items: &[Item]) -> Vec<Item> {
        let memory = self.kept.memory_for(model);
        let base = if self.clothing_only_active() {
            merge_clothing_only(cur_items, target_items, &self.piece_slots).0
        } else {
            target_items.to_vec()
        };
        let mut merged = keep_live_kinds(cur_items, &base, &self.kept_kinds, &memory);
        self.ensure_anchor_accessory(model, cur_items, &mut merged);
        self.core.borrow().holds.filter(model.hash(), &mut merged);
        merged
    }

    pub fn keep_anchor_enabled(&self) -> bool {
        self.keep_anchor_accessory
    }

    /// True if `items` contains at least 1 wearable clothing, piercing/earring, or Appearance Menu
    /// fallback anchor piece that prevents GTA VI's 0-clothing default-outfit fallback.
    fn has_anti_reset_item(&self, items: &[Item]) -> bool {
        items.iter().any(|i| {
            is_clothing_item(&self.piece_slots, i.hash)
                || self.piercing_pieces.contains(&i.hash)
                || shared::is_fallback_anchor(i.hash)
        })
    }

    /// Picks the smallest unobtrusive anchor accessory in `items` whose priority is `<= max_prio`.
    fn best_anchor_in(&self, items: &[Item], max_prio: u8) -> Option<Item> {
        items
            .iter()
            .copied()
            .filter_map(|i| self.anchor_pieces.get(&i.hash).copied().filter(|&p| p <= max_prio).map(|p| (p, i)))
            .min_by_key(|&(p, i)| (p, i.hash, i.variant))
            .map(|(_, i)| i)
    }

    /// Remembers the smallest tiny jewelry/piercing accessory (`priority <= 5`) observed on `model`
    /// so we can restore a tiny unobtrusive anchor if a 0-clothing preset/lock would otherwise
    /// trigger GTA VI's forced default outfit switch.
    fn observe_anchor_accessory(&mut self, model: Model, cur_items: &[Item]) {
        if let Some(best) = self.best_anchor_in(cur_items, 5) {
            self.last_anchor_by_model.insert(model.hash(), best);
        }
    }

    /// Refreshes the cached already-owned tiny Wardrobe jewelry anchor (`priority <= 3`: rings,
    /// anklets, bracelets, watches) from `CInventory` + `CATALOG_TREE` for `model` (throttled).
    fn refresh_owned_anchor_if_needed(&mut self, model: Model, now_ms: u64) {
        let mh = model.hash();
        if !wardrobe_fix::WARDROBES.iter().any(|&(m, _)| m == mh) {
            return;
        }
        if let Some(&last) = self.owned_anchor_scanned_ms.get(&mh) {
            if now_ms.saturating_sub(last) < OWNED_ANCHOR_SCAN_MS {
                return;
            }
        }
        self.owned_anchor_scanned_ms.insert(mh, now_ms);
        let owned = wardrobe_fix::owned_inventory_items();
        if !owned.is_empty() {
            self.core.borrow_mut().catalog.know_live(owned.iter().copied(), now_ms);
        }
        let anchor_map = &self.anchor_pieces;
        let core_ref = self.core.borrow();
        let best = wardrobe_fix::best_owned_anchor_live(mh, |h| {
            anchor_map
                .get(&h)
                .copied()
                .or_else(|| core_ref.catalog.kind(h).and_then(anchor_priority_for_kind))
        });
        drop(core_ref);
        match best {
            Some(it) => {
                self.owned_anchor_by_model.insert(mh, it);
            }
            None => {
                self.owned_anchor_by_model.remove(&mh);
            }
        }
    }

    /// Ensures `target` holds at least 1 wearable accessory when `keep_anchor_accessory` is ON and
    /// `target` would otherwise have 0 clothing/piercing items (preventing GTA VI from forcing a
    /// default outfit switch to blue jeans + black tank top). Complete no-op whenever `target`
    /// already wears any clothing item, piercing/earring, or Appearance Menu fallback anchor.
    ///
    /// Priority order:
    /// 1. Live tiny jewelry/piercing (`priority <= 5`) already worn in `cur_items`
    /// 2. Already-owned tiny Wardrobe jewelry (`priority <= 3`: rings, anklets, bracelets, watches)
    ///    in the character's `CInventory` + `CATALOG_TREE` (preferred over unowned fallback hashes)
    /// 3. Remembered tiny jewelry/piercing for `model` (`priority <= 5`)
    /// 4. Tiny jewelry/piercing from `who`'s saved presets / lead locks (`priority <= 5`)
    /// 5. Any Appearance Menu `bbc-mods`-safe fallback anchor already worn in `cur_items`
    /// 6. Appearance Menu's `bbc-mods`-safe fallback anchor for Jason/Lucia (`0xBD78_0BCC` / `0x71FA_0D78`)
    /// 7. Priority-6 accessory in `cur_items` (only for non-protagonist models)
    pub fn ensure_anchor_accessory(&self, model: Model, cur_items: &[Item], target: &mut Vec<Item>) {
        if !self.keep_anchor_accessory
            || (self.piece_slots.is_empty() && self.known_non_clothing.is_empty())
            || self.has_anti_reset_item(target)
        {
            return;
        }
        let who = Character::of(model);
        let anchor = self
            .best_anchor_in(cur_items, 5)
            .filter(|i| !shared::is_fallback_anchor(i.hash))
            .or_else(|| self.owned_anchor_by_model.get(&model.hash()).copied())
            .or_else(|| {
                self.last_anchor_by_model
                    .get(&model.hash())
                    .copied()
                    .filter(|i| !shared::is_fallback_anchor(i.hash))
            })
            .or_else(|| {
                let key = who.key();
                let mut best: Option<(u8, Item)> = None;
                let mut consider = |slice: &[Item]| {
                    if let Some(item) = self.best_anchor_in(slice, 5) {
                        if shared::is_fallback_anchor(item.hash) {
                            return;
                        }
                        let p = self.anchor_pieces.get(&item.hash).copied().unwrap_or(5);
                        if best.is_none_or(|(bp, bi)| (p, item.hash, item.variant) < (bp, bi.hash, bi.variant)) {
                            best = Some((p, item));
                        }
                    }
                };
                if let Some(set) = self.presets.get(&key) {
                    for p in set {
                        consider(p);
                    }
                }
                if let Some(lead) = self.lead_locks.get(&key) {
                    consider(lead);
                }
                best.map(|(_, i)| i)
            })
            .or_else(|| shared::live_fallback_anchor_for_model(model, cur_items))
            .or_else(|| shared::fallback_anchor_for_model(model, cur_items))
            .or_else(|| self.best_anchor_in(cur_items, 6));
        if let Some(item) = anchor {
            if !target.contains(&item) {
                target.push(item);
                target.sort_unstable_by_key(|i| (i.hash, i.variant));
                target.dedup();
            }
        }
    }

    /// Chooses what outfit to restore when a workout session ends: Home or Outside preset (or the
    /// captured pre-home outfit in `HomeOnly` mode) if Auto-Switch is active, otherwise the saved
    /// pre-workout outfit (`session.restore_items`).
    fn build_workout_restore(
        &mut self,
        who: Character,
        model: Model,
        cur_items: &[Item],
        session: &WorkoutSession,
        pos: Option<Vec3>,
    ) -> (Vec<Item>, &'static str, Option<bool>) {
        if self.auto_home_outside && !self.homes.is_empty() {
            if let Some(p) = pos {
                let margin = self.home_exit_margin();
                let z_tol = self.home_z_tolerance;
                let z_margin = self.home_z_exit_margin();
                let inside_home = self
                    .homes
                    .iter()
                    .any(|h| h.contains_3d(p, h.effective_z_tolerance(z_tol)));
                let outside_all = self
                    .homes
                    .iter()
                    .all(|h| h.left_3d(p, margin, h.effective_z_tolerance(z_tol), z_margin));
                let now_home = if inside_home {
                    true
                } else if outside_all {
                    false
                } else {
                    self.in_home_zone.unwrap_or(false)
                };
                match (self.home_switch_mode, now_home) {
                    (HomeSwitchMode::Both, _) => {
                        let kind = if now_home { PresetKind::Home } else { PresetKind::Outside };
                        let preset = self.preset(who, kind);
                        if !preset.is_empty() {
                            let target = self.merge_workout_target(model, cur_items, &preset);
                            return (target, kind.name(), Some(now_home));
                        }
                    }
                    (HomeSwitchMode::HomeOnly, true) => {
                        let preset = self.preset(who, PresetKind::Home);
                        if !preset.is_empty() {
                            let target = self.merge_workout_target(model, cur_items, &preset);
                            return (target, PresetKind::Home.name(), Some(true));
                        }
                    }
                    (HomeSwitchMode::HomeOnly, false) => {
                        if let Some(sess) = self.home_only_sessions.remove(&who.key()) {
                            if !sess.pre_home_items.is_empty() {
                                let target = self.merge_workout_target(model, cur_items, &sess.pre_home_items);
                                return (target, "previous outfit", Some(false));
                            }
                        }
                    }
                    (HomeSwitchMode::OutsideOnly, false) => {
                        let preset = self.preset(who, PresetKind::Outside);
                        if !preset.is_empty() {
                            let target = self.merge_workout_target(model, cur_items, &preset);
                            return (target, PresetKind::Outside.name(), Some(false));
                        }
                    }
                    (HomeSwitchMode::OutsideOnly, true) => {}
                }
            }
        }
        let target = self.merge_workout_target(model, cur_items, &session.restore_items);
        let reason = if self.full_lock && self.locked_model == Some(model) && !self.locked_items.is_empty() {
            "locked outfit"
        } else {
            "previous outfit"
        };
        (target, reason, None)
    }

    /// Cancels an active automatic workout session for `who` (e.g. manual preset equip or re-snapshot).
    fn cancel_workout_session_for(&mut self, who: Character, suppress_current_gym: bool) {
        let key = who.key();
        self.workout_sessions.remove(&key);
        self.workout_zone_ticks.remove(&key);
        if suppress_current_gym {
            self.workout_suppressed_gym.insert(key, true);
        }
    }

    /// Cancels every protagonist's active automatic workout session (e.g. toggling Auto-Workout off
    /// or clearing all locks).
    fn cancel_all_workout_sessions(&mut self, suppress_current_gym: bool) {
        self.workout_sessions.clear();
        self.workout_zone_ticks.clear();
        if suppress_current_gym {
            for who in [Character::Jason, Character::Lucia] {
                self.workout_suppressed_gym.insert(who.key(), true);
            }
            if let Some(who) = self.character {
                self.workout_suppressed_gym.insert(who.key(), true);
            }
        } else {
            self.workout_suppressed_gym.clear();
        }
    }

    fn has_workout_session(&self, who: Character) -> bool {
        self.workout_sessions.contains_key(&who.key())
    }

    fn cancel_sleep_session_for(&mut self, who: Character) {
        self.sleep_sessions.remove(&who.key());
    }

    fn cancel_all_sleep_sessions(&mut self) {
        self.sleep_sessions.clear();
    }

    fn has_sleep_session(&self, who: Character) -> bool {
        self.sleep_sessions.contains_key(&who.key())
    }

    /// True if `items` is a naked/minimal outfit (`<= 1` non-anchor wearable clothing item).
    fn is_minimal_outfit(&self, items: &[Item]) -> bool {
        (!self.piece_slots.is_empty() || !self.known_non_clothing.is_empty())
            && items
                .iter()
                .filter(|i| is_clothing_item(&self.piece_slots, i.hash) && !shared::is_fallback_anchor(i.hash))
                .count()
                <= 1
    }

    /// True if `items` matches GTA VI's default morning/sleep attire: wears underwear/bra/lingerie
    /// (and optionally a shirt/top) with NO pants/bottoms and NO shoes (and not towel/swimwear).
    fn is_wearing_morning_attire(&self, items: &[Item]) -> bool {
        if self.piece_slots.is_empty() {
            return false;
        }
        if items
            .iter()
            .any(|i| self.towel_pieces.contains(&i.hash) || self.swim_pieces.contains(&i.hash))
        {
            return false;
        }
        let has_underwear = items.iter().any(|i| self.piece_slots.get(&i.hash) == Some(&Slot::Underwear));
        let has_pants = items.iter().any(|i| self.piece_slots.get(&i.hash) == Some(&Slot::Pants));
        let has_shoes = items.iter().any(|i| self.piece_slots.get(&i.hash) == Some(&Slot::Shoes));
        has_underwear && !has_pants && !has_shoes
    }

    /// Detects a transition into GTA VI's default morning attire (underwear or underwear + shirt,
    /// stripping pants/shoes or replacing an unclothed/different outfit) that doesn't already match
    /// the player's saved Sleepwear preset.
    fn is_game_sleep_outfit_swap(&self, prev: &[Item], cur: &[Item], sleepwear_preset: &[Item]) -> bool {
        if cur.is_empty() || prev == cur || self.piece_slots.is_empty() {
            return false;
        }
        if !self.is_wearing_morning_attire(cur) {
            return false;
        }
        if cur == sleepwear_preset || diff_clothing_only(cur, sleepwear_preset, &self.piece_slots).is_none() {
            return false;
        }
        if !prev.is_empty() && self.is_wearing_morning_attire(prev) {
            return false;
        }
        true
    }

    /// Detects a safehouse bed sleep time-skip (in-game clock jumped forward 2–16 hours while the
    /// player moved `<= 25 m`). Updates `last_clock_minutes` / `last_clock_pos` in place.
    fn detect_sleep_time_skip(&mut self, clock_minutes: u32, pos: Option<Vec3>) -> bool {
        let skipped = match self.last_clock_minutes {
            Some(prev_min) => {
                let delta = clock_forward_delta_minutes(prev_min, clock_minutes);
                let stayed_near = match (self.last_clock_pos, pos) {
                    (Some(a), Some(b)) => a.distance(b) <= SLEEP_TIME_SKIP_MAX_MOVE,
                    _ => true,
                };
                stayed_near && (SLEEP_TIME_SKIP_MIN_MINS..=SLEEP_TIME_SKIP_MAX_MINS).contains(&delta)
            }
            None => false,
        };
        self.last_clock_minutes = Some(clock_minutes);
        if pos.is_some() {
            self.last_clock_pos = pos;
        }
        skipped
    }

    /// Evaluates one tick of the automatic Sleepwear preset state machine for `who`.
    /// Keeps the saved Sleepwear preset into the next morning (blocking GTA VI's default morning
    /// underwear / underwear+shirt attire) until the player leaves Home (or walks > 25 m away when
    /// no Homes are saved), starts a Workout, or manually changes/equips another outfit.
    fn evaluate_sleep(&mut self, who: Character, model: Model, cur_items: &[Item], signals: SleepSignals) -> SleepAction {
        let key = who.key();
        let sleepwear_preset = self.preset(who, PresetKind::Sleepwear);
        if !self.auto_sleepwear || sleepwear_preset.is_empty() {
            self.sleep_sessions.remove(&key);
            return SleepAction::None;
        }

        // Non-sleep special events (Shower / Towel / Swim) pause Sleepwear enforcement while already
        // in a Sleepwear session (so stepping out of bed straight into the shower works seamlessly).
        // When *entering* sleep via active bed/sleep activity or time-skip (e.g. sitting on the bed
        // right after coming out of the shower in a towel!), do NOT let `Allow Towel` block the
        // transition into Sleepwear (only active in-shower or swimming still blocks it).
        let non_sleep_special = SpecialEvents {
            sleep: false,
            ..signals.live_special
        };
        let other_special = self.special_allowed_for(cur_items, non_sleep_special);
        let entry_special = if signals.activity || signals.time_skip {
            let mut ev = self.detect_special_events(cur_items, non_sleep_special);
            ev.towel = false;
            self.allows_special(ev)
        } else {
            other_special
        };

        if let Some(mut session) = self.sleep_sessions.remove(&key) {
            if signals.activity {
                session.trigger = SleepTrigger::Activity;
            }
            if session.start_pos.is_none() {
                session.start_pos = signals.pos;
            }

            // Exit morning Sleepwear cleanly when leaving Home (if Auto-Home/Outside is active
            // with saved Homes) OR when walking > 25 m away from the bed (when no Homes are saved).
            let left_safehouse = if !signals.activity {
                if self.auto_home_outside && !self.homes.is_empty() {
                    if let Some(p) = signals.pos {
                        let margin = self.home_exit_margin();
                        let z_tol = self.home_z_tolerance;
                        let z_margin = self.home_z_exit_margin();
                        self.homes
                            .iter()
                            .all(|h| h.left_3d(p, margin, h.effective_z_tolerance(z_tol), z_margin))
                    } else {
                        false
                    }
                } else if self.homes.is_empty() {
                    match (session.start_pos, signals.pos) {
                        (Some(a), Some(b)) => a.distance(b) > SLEEP_LEAVE_DIST,
                        _ => false,
                    }
                } else {
                    false
                }
            } else {
                false
            };

            if left_safehouse {
                let dummy_workout = WorkoutSession {
                    trigger: WorkoutTrigger::Activity,
                    active_items: session.active_items,
                    restore_items: session.restore_items,
                    start_pos: session.start_pos,
                    absent_ticks: 0,
                    age_ticks: 0,
                };
                let (restore_target, reason, update_home_zone) =
                    self.build_workout_restore(who, model, cur_items, &dummy_workout, signals.pos);
                if other_special {
                    return SleepAction::None;
                }
                return SleepAction::Restore {
                    items: restore_target,
                    reason,
                    update_home_zone,
                };
            }

            // Still sleeping or woke up inside the safehouse: KEEP & ENFORCE Sleepwear into the
            // next morning (so GTA VI's default morning underwear/shirt can NEVER overwrite it!).
            let action = if !other_special {
                let target = self.merge_workout_target(model, cur_items, &session.active_items);
                if target != cur_items {
                    SleepAction::EnforceSleepwear { items: target }
                } else {
                    SleepAction::None
                }
            } else {
                SleepAction::None
            };
            self.sleep_sessions.insert(key, session);
            return action;
        }

        if entry_special {
            return SleepAction::None;
        }

        let sleepwear_target = self.merge_workout_target(model, cur_items, &sleepwear_preset);
        let already_wearing_preset = cur_items == sleepwear_target.as_slice()
            || (!self.piece_slots.is_empty()
                && diff_clothing_only(cur_items, &sleepwear_target, &self.piece_slots).is_none());

        let inside_home = signals.pos.is_some_and(|p| self.home_at(p).is_some()) || self.in_home_zone == Some(true);
        let trigger = if signals.activity {
            Some(SleepTrigger::Activity)
        } else if signals.time_skip && (inside_home || signals.wearing_game_sleepwear || signals.morning_attire_swap) {
            Some(SleepTrigger::TimeSkip)
        } else if (signals.wearing_game_sleepwear || signals.morning_attire_swap) && !already_wearing_preset {
            Some(SleepTrigger::GameSleepSwap)
        } else {
            None
        };

        let Some(trigger) = trigger else {
            return SleepAction::None;
        };

        let restore_items = if self.full_lock && self.locked_model == Some(model) && !self.locked_items.is_empty() {
            self.locked_items.clone()
        } else if let Some(prev) = self.last_observed_items.get(&key).filter(|v| !v.is_empty()) {
            prev.clone()
        } else if let Some(lead) = self.lead_locks.get(&key).filter(|v| !v.is_empty()) {
            lead.clone()
        } else if self.locked_model == Some(model) && !self.locked_items.is_empty() {
            self.locked_items.clone()
        } else {
            cur_items.to_vec()
        };

        self.prewarmed_preset_keys.remove(&(key.clone(), PREWARM_TAG_SLEEP_RESTORE));
        self.sleep_sessions.insert(
            key,
            SleepSession {
                trigger,
                active_items: sleepwear_preset,
                restore_items,
                start_pos: signals.pos,
            },
        );
        SleepAction::EquipSleepwear {
            items: sleepwear_target,
            trigger,
        }
    }

    /// Evaluates one tick of the automatic Workout preset state machine for `who` (default active
    /// player cadence). Pure (no game calls) so every transition, debounce, hysteresis, and
    /// dual-protagonist path is directly unit-tested.
    #[cfg(test)]
    fn evaluate_workout(&mut self, who: Character, model: Model, cur_items: &[Item], signals: WorkoutSignals) -> WorkoutAction {
        self.evaluate_workout_with_signals(
            who,
            model,
            cur_items,
            signals,
            false,
            WORKOUT_ZONE_ENTER_TICKS,
            WORKOUT_EXIT_TICKS,
        )
    }

    /// Evaluates one tick of the per-protagonist automatic Workout state machine with configurable
    /// entry/exit debounce tick counts (so active player at 400 ms and companion protagonist at
    /// 1200 ms share the exact same ~1 s enter / ~2.4 s exit real-time feel).
    fn evaluate_workout_with_cadence(
        &mut self,
        who: Character,
        model: Model,
        cur_items: &[Item],
        signals: WorkoutSignals,
        enter_ticks: u8,
        exit_ticks: u8,
    ) -> WorkoutAction {
        self.evaluate_workout_with_signals(who, model, cur_items, signals, false, enter_ticks, exit_ticks)
    }

    /// Core Workout state machine separating continuous workout signals (`signals.activity`) from
    /// one-shot frame-0 intercepted gym swaps (`intercepted_gym_swap`):
    /// - Entering via `intercepted_gym_swap` without a continuous script/AnimScene enters
    ///   `WorkoutTrigger::GameGymSwap`, staying stably active while the player remains on the
    ///   equipment instead of prematurely exiting after 6 ticks (~2.4 s) and flashing back and
    ///   forth with `Home` / `HomeOnly`!
    /// - While active, `Workout` has strictly higher contextual priority than `Home / Outside`.
    #[allow(clippy::too_many_arguments)]
    fn evaluate_workout_with_signals(
        &mut self,
        who: Character,
        model: Model,
        cur_items: &[Item],
        signals: WorkoutSignals,
        intercepted_gym_swap: bool,
        enter_ticks: u8,
        exit_ticks: u8,
    ) -> WorkoutAction {
        let key = who.key();
        let workout_preset = self.preset(who, PresetKind::Workout);
        if !self.auto_workout || workout_preset.is_empty() {
            self.workout_sessions.remove(&key);
            self.workout_zone_ticks.remove(&key);
            self.last_observed_items.insert(key, cur_items.to_vec());
            return WorkoutAction::None;
        }

        let in_effective_gym = self.workout_mode == WorkoutMode::EquipmentAndGyms && signals.in_gym_zone;
        if !in_effective_gym {
            self.workout_suppressed_gym.remove(&key);
        }
        let special = self.special_allowed_for(cur_items, signals.live_special);

        // Active workout session for `who`: enforce Workout preset and handle clean debounced exit.
        if let Some(mut session) = self.workout_sessions.remove(&key) {
            session.age_ticks = session.age_ticks.saturating_add(1);
            if signals.activity {
                session.trigger = WorkoutTrigger::Activity;
                session.absent_ticks = 0;
            } else if intercepted_gym_swap {
                // GTA VI re-fired its gym equipment outfit swap while we're still on the
                // equipment: refresh the session without dropping into premature Home restore!
                session.absent_ticks = 0;
            } else if in_effective_gym {
                if session.trigger == WorkoutTrigger::GameGymSwap {
                    session.trigger = WorkoutTrigger::GymZone;
                }
                session.absent_ticks = 0;
            }

            let mut still_active = signals.activity || intercepted_gym_swap || in_effective_gym;
            let mut immediate_exit = false;

            if !still_active && session.trigger == WorkoutTrigger::GameGymSwap {
                let target_now = self.merge_workout_target(model, cur_items, &session.active_items);
                let drifted = !special && target_now != cur_items;
                if drifted && session.age_ticks >= WORKOUT_SWAP_GRACE_TICKS && !self.is_wearing_sports_outfit(cur_items) {
                    // Game swapped the character out of workout gear back into regular clothes.
                    immediate_exit = true;
                } else {
                    let walked_away = match (session.start_pos, signals.pos) {
                        (Some(a), Some(b)) => a.distance(b) > WORKOUT_SWAP_WALK_DIST,
                        _ => false,
                    };
                    if !walked_away {
                        still_active = true;
                    }
                }
            }

            if !immediate_exit && still_active {
                session.absent_ticks = 0;
                let action = if !special {
                    let target = self.merge_workout_target(model, cur_items, &session.active_items);
                    if target != cur_items {
                        WorkoutAction::EnforceWorkout { items: target }
                    } else {
                        WorkoutAction::None
                    }
                } else {
                    WorkoutAction::None
                };
                self.workout_sessions.insert(key.clone(), session);
                self.last_observed_items.insert(key, cur_items.to_vec());
                return action;
            }

            if !immediate_exit {
                session.absent_ticks = session.absent_ticks.saturating_add(1);
                if session.absent_ticks < exit_ticks {
                    self.workout_sessions.insert(key.clone(), session);
                    self.last_observed_items.insert(key, cur_items.to_vec());
                    return WorkoutAction::None;
                }
            }

            // Workout ended for `who`: restore Home / Outside / Locked / pre-workout outfit.
            let (restore_target, reason, update_home_zone) =
                self.build_workout_restore(who, model, cur_items, &session, signals.pos);
            self.last_observed_items.insert(key, cur_items.to_vec());
            if special {
                return WorkoutAction::None;
            }
            return WorkoutAction::Restore {
                items: restore_target,
                reason,
                update_home_zone,
            };
        }

        // Not currently in a workout session for `who`: check entry signals.
        if special {
            self.workout_zone_ticks.remove(&key);
            self.last_observed_items.insert(key, cur_items.to_vec());
            return WorkoutAction::None;
        }

        let prev_items = self.last_observed_items.get(&key).map(|v| v.as_slice()).unwrap_or(&[]);
        let game_swap = self.is_game_gym_outfit_swap(prev_items, cur_items, &workout_preset);
        let suppressed = self.workout_suppressed_gym.get(&key).copied().unwrap_or(false);
        let trigger = if signals.activity {
            self.workout_zone_ticks.remove(&key);
            Some(WorkoutTrigger::Activity)
        } else if intercepted_gym_swap || game_swap {
            self.workout_zone_ticks.remove(&key);
            Some(WorkoutTrigger::GameGymSwap)
        } else if in_effective_gym && !suppressed {
            let ticks = self.workout_zone_ticks.entry(key.clone()).or_insert(0);
            *ticks = ticks.saturating_add(1);
            if *ticks >= enter_ticks {
                *ticks = 0;
                Some(WorkoutTrigger::GymZone)
            } else {
                None
            }
        } else {
            self.workout_zone_ticks.remove(&key);
            None
        };

        let Some(trigger) = trigger else {
            self.last_observed_items.insert(key, cur_items.to_vec());
            return WorkoutAction::None;
        };

        let restore_items = if self.full_lock && self.locked_model == Some(model) && !self.locked_items.is_empty() {
            self.locked_items.clone()
        } else if let Some(prev) = self.last_observed_items.get(&key).filter(|v| !v.is_empty()) {
            prev.clone()
        } else if let Some(lead) = self.lead_locks.get(&key).filter(|v| !v.is_empty()) {
            lead.clone()
        } else if self.locked_model == Some(model) && !self.locked_items.is_empty() {
            self.locked_items.clone()
        } else {
            cur_items.to_vec()
        };

        let workout_target = self.merge_workout_target(model, cur_items, &workout_preset);
        self.workout_sessions.insert(
            key.clone(),
            WorkoutSession {
                trigger,
                active_items: workout_preset,
                restore_items,
                start_pos: signals.pos,
                absent_ticks: 0,
                age_ticks: 0,
            },
        );
        self.last_observed_items.insert(key, cur_items.to_vec());
        WorkoutAction::EquipWorkout {
            items: workout_target,
            trigger,
        }
    }

    /// Checks whether any hash in `hashes` is a verified or dynamically resolved GTA VI
    /// workout/gym activity, resolving unseen hashes in a single O(k) batch against `NAMES_GLOBAL`
    /// (O(1) SwissTable probes + shared `SafeMem`, zero full-table scans!).
    fn any_workout_hash(&mut self, hashes: impl IntoIterator<Item = u32>) -> bool {
        let mut unseen: Vec<u32> = Vec::new();
        for hash in hashes {
            if hash == 0 {
                continue;
            }
            if is_known_workout_hash(hash) {
                return true;
            }
            if let Some(&cached) = self.workout_name_cache.get(&hash) {
                if cached {
                    return true;
                }
                continue;
            }
            unseen.push(hash);
        }
        if unseen.is_empty() {
            return false;
        }
        let resolved = shared::resolve_names(&unseen);
        let mut hit = false;
        for hash in unseen {
            let matched = resolved.get(&hash).is_some_and(|n| is_workout_activity_name(n));
            if self.workout_name_cache.len() < MAX_WORKOUT_NAME_CACHE {
                self.workout_name_cache.insert(hash, matched);
            }
            if matched {
                hit = true;
            }
        }
        hit
    }

    /// Whether `interior_hash` or `pos` lies inside a detected public gym or player-marked gym spot
    /// for `who` (applying exit margin & Z elevation tolerance when `who` is outdoors).
    fn in_gym_zone_for(&self, who: Character, interior_hash: Option<u64>, pos: Option<Vec3>) -> bool {
        if let Some(h) = interior_hash {
            if self.detected_gym_interiors.contains(&h)
                || self.gyms.iter().any(|z| matches!(*z, GymZone::Interior(zh) if zh == h))
            {
                return true;
            }
        }
        if let Some(p) = pos {
            let in_session = self
                .workout_sessions
                .get(&who.key())
                .is_some_and(|s| s.trigger == WorkoutTrigger::GymZone);
            let margin = if in_session { GYM_EXIT_MARGIN } else { 0.0 };
            let z_tol = if self.home_z_tolerance > 0.0 && in_session {
                self.home_z_tolerance + HOME_Z_EXIT_MARGIN
            } else {
                self.home_z_tolerance
            };
            if self.gyms.iter().any(|z| z.contains_outdoor_3d(p, margin, z_tol)) {
                return true;
            }
        }
        false
    }

    #[cfg(test)]
    fn in_gym_zone(&self, interior_hash: Option<u64>, pos: Option<Vec3>) -> bool {
        let who = self.character.unwrap_or(Character::Jason);
        self.in_gym_zone_for(who, interior_hash, pos)
    }

    /// True when the companion protagonist at `(other_interior, other_pos)` is in the same gym as
    /// the active player (same gym interior, or within `DEFAULT_GYM_RADIUS` and Z tolerance of an
    /// outdoor gym).
    fn companion_shares_player_gym(&self, other_interior: Option<u64>, other_pos: Option<Vec3>) -> bool {
        let Some((p_int, p_pos)) = self.last_player_gym_context else {
            return false;
        };
        if let Some(h) = p_int {
            return other_interior == Some(h);
        }
        if other_interior.is_some() {
            return false;
        }
        match (p_pos, other_pos) {
            (Some(a), Some(b)) => {
                let xy = Vec3::new(a.x - b.x, a.y - b.y, 0.0).length();
                xy <= DEFAULT_GYM_RADIUS
                    && (self.home_z_tolerance <= 0.0 || (a.z - b.z).abs() <= self.home_z_tolerance)
            }
            _ => false,
        }
    }

    /// True when the active player is actively working out on gym equipment AND the companion
    /// protagonist at `(other_interior, other_pos)` is right there with them (same interior, OR
    /// within `DEFAULT_GYM_RADIUS` and Z tolerance). Fixes `"Equipment"`-only gym auto-switch for
    /// the off-character!
    fn companion_shares_player_workout(&self, other_interior: Option<u64>, other_pos: Option<Vec3>) -> bool {
        let Some((p_int, p_pos)) = self.last_player_workout_context else {
            return false;
        };
        if let Some(h) = p_int {
            if other_interior == Some(h) {
                return true;
            }
        }
        match (p_pos, other_pos) {
            (Some(a), Some(b)) => {
                let xy = Vec3::new(a.x - b.x, a.y - b.y, 0.0).length();
                xy <= DEFAULT_GYM_RADIUS
                    && (self.home_z_tolerance <= 0.0 || (a.z - b.z).abs() <= self.home_z_tolerance)
            }
            _ => false,
        }
    }

    /// True if the companion protagonist is in the same safehouse interior or within
    /// `SLEEP_LEAVE_DIST` (25 m, respecting 3D Z elevation) of the active player's sleep context.
    fn companion_shares_player_sleep(&self, other_interior: Option<u64>, other_pos: Option<Vec3>) -> bool {
        let Some((p_int, p_pos)) = self.last_player_sleep_context else {
            return false;
        };
        if let Some(h) = p_int {
            if other_interior == Some(h) {
                return true;
            }
        }
        match (p_pos, other_pos) {
            (Some(a), Some(b)) => {
                let xy = Vec3::new(a.x - b.x, a.y - b.y, 0.0).length();
                xy <= SLEEP_LEAVE_DIST
                    && (self.home_z_tolerance <= 0.0 || (a.z - b.z).abs() <= self.home_z_tolerance)
            }
            _ => false,
        }
    }

    fn player_sleep_time_skip_recent(&self) -> bool {
        self.last_player_sleep_time_skip_ms != 0
            && self
                .core
                .borrow()
                .now
                .saturating_sub(self.last_player_sleep_time_skip_ms)
                <= SLEEP_SHARE_TIME_SKIP_MS
    }

    fn player_has_active_sleep_session(&self) -> bool {
        self.character
            .is_some_and(|who| self.sleep_sessions.contains_key(&who.key()))
    }

    /// True when a running cutscene/camera is an active gym-equipment AnimScene during a Workout
    /// session so the Workout frame-0 guard stays armed across scripted gym-equipment cameras.
    pub fn should_guard_workout_cutscene(&mut self, active_scenes: &[u32]) -> bool {
        if !self.enabled || !self.auto_workout_watching() || active_scenes.is_empty() {
            return false;
        }
        self.any_workout_hash(active_scenes.iter().copied())
    }

    /// Pure decision for whether a running cutscene is a safehouse sleep / morning wake-up
    /// cutscene whose `Ped_ApplyOutfitRequest` Sleepwear guard MUST stay armed even when
    /// `Allow Cutscene Outfits` is ON (so GTA VI never flashes default underwear while waking up).
    /// Normal story/mission cutscenes far from bed/Home without sleep scenes return `false`.
    fn should_guard_sleep_cutscene_pure(
        &mut self,
        active_scenes: &[u32],
        player_pos: Option<Vec3>,
        script_sleep_active: bool,
    ) -> bool {
        if !self.enabled || !self.auto_sleepwear_watching() {
            return false;
        }
        if script_sleep_active {
            return true;
        }
        if !active_scenes.is_empty() && self.special_activity_from_hashes(active_scenes.iter().copied()).1 {
            return true;
        }
        if self.sleep_sessions.is_empty() {
            return false;
        }
        match player_pos {
            None => true,
            Some(p) => {
                self.in_home_zone == Some(true)
                    || self.home_at(p).is_some()
                    || self.sleep_sessions.values().any(|s| match s.start_pos {
                        Some(a) => a.distance(p) <= SLEEP_LEAVE_DIST,
                        None => true,
                    })
            }
        }
    }

    /// Checks whether any hash in `hashes` belongs to a native GTA VI Wardrobe, Clothing Shop,
    /// Barber, or Tattoo script/AnimScene (`NAMES_GLOBAL`, cached per session).
    fn any_wardrobe_or_shop_hash(&mut self, hashes: impl IntoIterator<Item = u32>) -> bool {
        let mut unseen: Vec<u32> = Vec::new();
        for hash in hashes {
            if hash == 0 {
                continue;
            }
            if let Some(&cached) = self.wardrobe_name_cache.get(&hash) {
                if cached {
                    return true;
                }
                continue;
            }
            unseen.push(hash);
        }
        if unseen.is_empty() {
            return false;
        }
        let resolved = shared::resolve_names(&unseen);
        let mut hit = false;
        for hash in unseen {
            let matched = resolved.get(&hash).is_some_and(|n| is_wardrobe_or_shop_name(n));
            if self.wardrobe_name_cache.len() < MAX_WORKOUT_NAME_CACHE {
                self.wardrobe_name_cache.insert(hash, matched);
            }
            if matched {
                hit = true;
            }
        }
        hit
    }

    fn guard_allow_mask(&self) -> u8 {
        let mut m = 0u8;
        if self.allow_shower {
            m |= shared::GUARD_ALLOW_SHOWER;
        }
        if self.allow_towel {
            m |= shared::GUARD_ALLOW_TOWEL;
        }
        if self.allow_swim {
            m |= shared::GUARD_ALLOW_SWIM;
        }
        if self.allow_sleep {
            m |= shared::GUARD_ALLOW_SLEEP;
        }
        m
    }

    fn player_guard_flags(&self, who: Character, cur_items: &[Item]) -> u8 {
        if !self.enabled {
            return 0;
        }
        let mut flags = 0u8;
        let has_home_preset = !self.preset(who, PresetKind::Home).is_empty();
        let in_home_protected = self.auto_home_outside
            && self.in_home_zone == Some(true)
            && self.home_switch_mode != HomeSwitchMode::OutsideOnly
            && has_home_preset;
        let minimal_outfit = self.keep_anchor_accessory && self.is_minimal_outfit(cur_items);
        if self.full_lock || self.has_workout_session(who) || self.has_sleep_session(who) || minimal_outfit {
            flags |= shared::GUARD_FLAG_STRICT;
        }
        if in_home_protected || self.is_home_exit_guard_active(who) {
            flags |= shared::GUARD_FLAG_HOME_THRESHOLD;
        }
        if self.auto_workout && !self.preset(who, PresetKind::Workout).is_empty() {
            flags |= shared::GUARD_FLAG_WORKOUT_WATCH;
        }
        if self.auto_sleepwear && !self.preset(who, PresetKind::Sleepwear).is_empty() {
            flags |= shared::GUARD_FLAG_SLEEP_WATCH;
        }
        flags
    }

    fn companion_guard_flags(&self, other_who: Character, cur_items: &[Item]) -> u8 {
        if !self.enabled {
            return 0;
        }
        let mut flags = 0u8;
        let home_preset = self.preset(other_who, PresetKind::Home);
        let in_home_protected = self.other_lead
            && self.auto_home_outside
            && self.other_in_home.get(&other_who.key()) == Some(&true)
            && self.home_switch_mode != HomeSwitchMode::OutsideOnly
            && !home_preset.is_empty();
        let in_switch_grace = self.core.borrow().now < self.other_switch_grace_until;
        let minimal_companion = self.keep_anchor_accessory
            && self.other_lead
            && (self.is_minimal_outfit(cur_items) || (in_home_protected && self.is_minimal_outfit(&home_preset)));
        let in_other_home_exit_guard = self.other_lead
            && self.auto_home_outside
            && self
                .other_home_exit_guard_until
                .get(&other_who.key())
                .is_some_and(|&until| self.core.borrow().now < until);
        if self.has_workout_session(other_who)
            || self.has_sleep_session(other_who)
            || (self.other_lead && (self.full_lock || in_switch_grace))
            || minimal_companion
        {
            flags |= shared::GUARD_FLAG_STRICT;
        }
        if in_home_protected || in_other_home_exit_guard {
            flags |= shared::GUARD_FLAG_HOME_THRESHOLD;
        }
        if self.auto_workout && !self.preset(other_who, PresetKind::Workout).is_empty() {
            flags |= shared::GUARD_FLAG_WORKOUT_WATCH;
        }
        if self.auto_sleepwear && !self.preset(other_who, PresetKind::Sleepwear).is_empty() {
            flags |= shared::GUARD_FLAG_SLEEP_WATCH;
        }
        flags
    }

    /// Detects a sudden multi-slot forced clothing swap (e.g. GTA VI's Apartment 202 doorway
    /// threshold replacing a bare/minimal Home preset with default graphic tee + camo shorts +
    /// sneakers) while ignoring 1-2 item quick-gear (hat/glasses/mask) or single-item Wardrobe edits.
    fn is_forced_multi_slot_swap(&self, prev: &[Item], cur: &[Item]) -> bool {
        if prev.is_empty() || prev == cur || self.piece_slots.is_empty() {
            return false;
        }
        let mut added_core_slots = 0u8;
        let mut added_clothing = 0usize;
        for i in cur {
            if prev.contains(i) {
                continue;
            }
            if let Some(&slot) = self.piece_slots.get(&i.hash) {
                if slot.is_clothing() {
                    added_clothing += 1;
                    match slot {
                        Slot::Shirt => added_core_slots |= 1 << 0,
                        Slot::Pants => added_core_slots |= 1 << 1,
                        Slot::Shoes => added_core_slots |= 1 << 2,
                        _ => {}
                    }
                }
            }
        }
        // Forced default threshold adds at least 2 core clothing slots (e.g. Shirt + Pants or
        // Shirt/Pants + Shoes) simultaneously in a single tick.
        added_core_slots.count_ones() >= 2 && added_clothing >= 2
    }

    /// Adds or removes the current interior (or outdoor 25 m spot) from `self.gyms`.
    /// Returns `Ok((added, is_interior))` or `Err(())` when `MAX_GYMS` is reached.
    fn toggle_mark_gym(&mut self, interior_hash: Option<u64>, pos: Vec3) -> core::result::Result<(bool, bool), ()> {
        if let Some(h) = interior_hash {
            if let Some(idx) = self.gyms.iter().position(|z| matches!(*z, GymZone::Interior(zh) if zh == h)) {
                self.gyms.remove(idx);
                return Ok((false, true));
            }
            if self.gyms.len() >= MAX_GYMS {
                return Err(());
            }
            self.gyms.push(GymZone::Interior(h));
            return Ok((true, true));
        }
        if let Some(idx) = self
            .gyms
            .iter()
            .position(|z| z.contains_outdoor_3d(pos, 0.0, self.home_z_tolerance))
        {
            self.gyms.remove(idx);
            return Ok((false, false));
        }
        if self.gyms.len() >= MAX_GYMS {
            return Err(());
        }
        self.gyms.push(GymZone::Outdoor {
            pos,
            radius: DEFAULT_GYM_RADIUS,
        });
        Ok((true, false))
    }

    // Saved locks and presets stay intact. Discard stale working copies as soon
    // as either fixer acts, including snapshots taken before a transition.
    pub fn filter_sessions(&mut self, g: &Game<'_>, model: Model) {
        let key = Character::of(model).key();
        let mh = model.hash();
        let mut core = self.core.borrow_mut();
        let holds = &mut core.holds;
        if self.locked_model == Some(model) { holds.warn(g, mh, &self.locked_items); }
        if let Some(items) = self.lead_locks.get(&key) { holds.warn(g, mh, items); }
        if let Some(set) = self.presets.get(&key) {
            for items in set { holds.warn(g, mh, items); }
        }
        if let Some(s) = self.home_only_sessions.get_mut(&key) {
            holds.filter(mh, &mut s.home_items);
            holds.filter(mh, &mut s.pre_home_items);
        }
        if let Some(s) = self.workout_sessions.get_mut(&key) {
            holds.filter(mh, &mut s.active_items);
            holds.filter(mh, &mut s.restore_items);
        }
        if let Some(s) = self.sleep_sessions.get_mut(&key) {
            holds.filter(mh, &mut s.active_items);
            holds.filter(mh, &mut s.restore_items);
        }
        if let Some((who, items)) = &mut self.home_exit_restore_target {
            if *who == Character::of(model) { holds.filter(mh, items); }
        }
        if let Some(k) = self.kept.by_model.get_mut(&mh) {
            for items in k.memory.values_mut() { holds.filter(mh, items); }
        }
        self.last_anchor_by_model.retain(|&m, i| m != mh || !holds.blocks(m, &[*i]));
    }

    fn preset(&self, who: Character, kind: PresetKind) -> Vec<Item> {
        self.presets
            .get(&who.key())
            .map(|set| set[kind as usize].clone())
            .unwrap_or_default()
    }

    fn set_preset(&mut self, who: Character, kind: PresetKind, items: Vec<Item>) {
        let key = who.key();
        self.prewarmed_preset_keys.remove(&(key.clone(), kind as u8));
        self.presets.entry(key).or_default()[kind as usize] = items;
    }

    fn should_prewarm_slot(&self, key: &str, slot_tag: u8, core_prepared_len: usize) -> bool {
        core_prepared_len == 0 || !self.prewarmed_preset_keys.contains(&(String::from(key), slot_tag))
    }

    fn mark_prewarmed_slot(&mut self, key: &str, slot_tag: u8) {
        self.prewarmed_preset_keys.insert((String::from(key), slot_tag));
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

    fn set_locked_items_in_memory(&mut self, model: Model, items: Vec<Item>) -> bool {
        let who = Character::of(model);
        let changed = self.locked_model != Some(model)
            || self.locked_items != items
            || (!matches!(who, Character::Other(_)) && self.lead_locks.get(&who.key()) != Some(&items));
        if !matches!(who, Character::Other(_)) {
            self.lead_locks.insert(who.key(), items.clone());
        }
        self.locked_items = items;
        self.locked_model = Some(model);
        self.cooldown = 0;
        let locked = self.locked_items.clone();
        self.refresh_piece_slots_for(&locked);
        self.keep_locked_sets();
        changed
    }

    fn set_locked_items(&mut self, g: &Game<'_>, model: Model, items: Vec<Item>) {
        if self.set_locked_items_in_memory(model, items) {
            self.save(g);
        }
    }
}

/// Updates the in-memory lock snapshot and schedules a coalesced store write off the transition
/// tick (`DEFERRED_SAVE_MS` later) so Home/Outside/Workout threshold swaps never stutter on
/// store serialization.
fn set_locked_items_deferred(g: &Game<'_>, state: &Rc<RefCell<LockState>>, model: Model, items: Vec<Item>) {
    let gen = {
        let mut st = state.borrow_mut();
        if !st.set_locked_items_in_memory(model, items) {
            return;
        }
        st.deferred_save_gen = st.deferred_save_gen.wrapping_add(1);
        st.deferred_save_gen
    };
    let lock = Rc::clone(state);
    g.after(DEFERRED_SAVE_MS, move |g| {
        let st = lock.borrow();
        if st.deferred_save_gen == gen {
            st.save(g);
        }
        Ok(())
    });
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

/// Puts `items` on the player through the shared pipeline; then runs Outfit Lock's own follow-up
/// (grace window, optional heat clear, notification).
fn apply_items(g: &Game<'_>, app: &App, items: Vec<Item>, announce: bool, clear_heat: bool, reason: &'static str) -> Result<()> {
    let notify = {
        let mut st = app.lock.borrow_mut();
        st.last_apply_ms = g.now_ms();
        announce || st.notify_on_restore
    };
    let lock = Rc::clone(&app.lock);
    shared::apply(
        g,
        &app.core,
        items,
        reason,
        alloc::boxed::Box::new(move |g, res| finish_apply(g, &lock, notify, clear_heat, reason, res.map(|_| ()))),
    )
}

fn finish_apply(g: &Game<'_>, state: &Rc<RefCell<LockState>>, notify: bool, clear_heat: bool, reason: &'static str, res: Result<()>) {
    let mut st = state.borrow_mut();
    st.cooldown = COOLDOWN_TICKS;
    st.last_apply_ms = g.now_ms();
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
                                viper::log!("outfit-lock: cleared wanted level ({wanted} -> 0) on outfit change ({reason})");
                                if decision == HeatClearDecision::ClearAndNotify {
                                    st.record_heat_cleared(now_ms);
                                    let _ = g.notify(&TR.t("lock.heat_cleared"));
                                    heat_toasted = true;
                                }
                            }
                            Err(e) => {
                                viper::log!("outfit-lock: failed to clear wanted level on outfit change ({reason}): {e:?}");
                            }
                        }
                    }
                }
            }
            if !heat_toasted && notify {
                let _ = g.notify(&TR.f("lock.restored", &[("what", &reason_text(reason))]));
            }
        }
        Err(e) => {
            viper::log!("outfit-lock: restore failed ({reason}): {e:?}");
        }
    }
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
/// Works out which character is played now (see [`sync_character`]).
pub fn sync_player(g: &Game<'_>, state: &Rc<RefCell<LockState>>) {
    let _ = sync_character(g, state, None);
}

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
        if let Some(old_who) = st.character {
            // Switched protagonist: re-evaluate Home/Outside zone for the new active protagonist,
            // AND reset companion tracking/backoff for the newly-backgrounded protagonist (`old_who`)
            // + arm a 10 s post-switch enforcement window so GTA VI's switch script cannot reset a
            // naked Home companion back to default clothes!
            st.in_home_zone = None;
            st.clear_home_exit_guard();
            st.other_in_home.remove(&old_who.key());
            st.other_home_exit_guard_until.remove(&old_who.key());
            st.other_in_shower_or_towel.remove(&old_who.key());
            st.other = OtherWatch::default();
            let now = st.core.borrow().now;
            st.other_switch_grace_until = now.saturating_add(OTHER_SWITCH_GRACE_MS);
        }
        st.character = Some(who);
    }
    if st.migrate_legacy(who, items) > 0 {
        st.save(g);
    }
    Some(who)
}

/// Computes the merged target for equipping a preset on `cur_items` and returns `(target, changed)`.
/// When `changed == false`, the ped already wears every piece of `target` so the caller can skip
/// streaming/applying completely (zero hitching on no-op threshold crossings!).
fn plan_preset_equip(
    st: &mut LockState,
    model: Model,
    cur_items: &[Item],
    preset_items: Vec<Item>,
) -> (Vec<Item>, bool) {
    st.refresh_piece_slots_for(&preset_items);
    let use_clothing_only = st.clothing_only_active();
    if !cur_items.is_empty() {
        st.refresh_piece_slots_for(cur_items);
        let memory = st.kept.memory_for(model);
        let base = if use_clothing_only {
            merge_clothing_only(cur_items, &preset_items, &st.piece_slots).0
        } else {
            preset_items
        };
        let mut merged = keep_live_kinds(cur_items, &base, &st.kept_kinds, &memory);
        st.ensure_anchor_accessory(model, cur_items, &mut merged);
        st.core.borrow().holds.filter(model.hash(), &mut merged);
        let changed = merged != cur_items;
        (merged, changed)
    } else {
        // Never force-apply old preset body/genital hair if live items weren't readable.
        let mut filtered: Vec<Item> = preset_items
            .into_iter()
            .filter(|i| !st.kept_kinds.contains_key(&i.hash))
            .collect();
        st.ensure_anchor_accessory(model, &[], &mut filtered);
        (filtered, true)
    }
}

fn equip_preset_items(g: &Game<'_>, app: &App, model: Model, preset_items: Vec<Item>, announce: bool, reason: &'static str) -> Result<()> {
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
    equip_preset_items_with_live(g, app, model, &cur_items, preset_items, announce, reason)
}

fn equip_preset_items_with_live(
    g: &Game<'_>,
    app: &App,
    model: Model,
    cur_items: &[Item],
    preset_items: Vec<Item>,
    announce: bool,
    reason: &'static str,
) -> Result<()> {
    let state = &app.lock;
    let (target, changed) = {
        let mut st = state.borrow_mut();
        let mut preset_items = preset_items;
        app.core.borrow_mut().holds.saved(g, model.hash(), &mut preset_items);
        let (target, changed) = plan_preset_equip(&mut st, model, cur_items, preset_items);
        // Automatic threshold swaps (`!announce`) update `locked_items` IN MEMORY ONLY — NEVER
        // flushing `store.txt` (`FlushFileBuffers` + `MoveFileExW(WRITE_THROUGH)`) mid-stride!
        // Only manual F7 menu equips (`announce`) schedule a deferred store save.
        if !announce && (st.full_lock || st.slot_locks.iter().any(|&b| b)) {
            st.set_locked_items_in_memory(model, target.clone());
        }
        if !announce && st.is_home_exit_guard_active(Character::of(model)) {
            st.home_exit_restore_target = Some((Character::of(model), target.clone()));
        }
        (target, changed)
    };
    if announce {
        set_locked_items_deferred(g, state, model, target.clone());
    }
    if !changed {
        if announce {
            let _ = g.notify(&TR.f("lock.restored", &[("what", &reason_text(reason))]));
        }
        return Ok(());
    }
    apply_items(g, app, target, announce, true, reason)
}

/// Queries `(is_wearing_workout, is_wearing_swim, is_wearing_sleep)` for `ped`, reusing the
/// cached result whenever `(ped_addr, items_sig)` is unchanged (eliminating 5 redundant
/// `PED_IS_WEARING` native calls per tick on steady-state gameplay!).
fn cached_ped_wearing_flags(
    state: &Rc<RefCell<LockState>>,
    ped: &Ped<'_>,
    cur_items: &[Item],
    is_player: bool,
) -> (bool, bool, bool) {
    let addr = ped.entity().address();
    let sig = items_signature(cur_items);
    let (want_swim, want_sleep) = {
        let st = state.borrow();
        let cache = if is_player {
            &st.player_wearing_cache
        } else {
            &st.other_wearing_cache
        };
        if let Some(hit) = cache.get(addr, sig) {
            return hit;
        }
        (st.allow_swim, st.allow_sleep || st.auto_sleepwear_watching())
    };
    let workout = ped.is_wearing(CHARACTER_PLAYER_OUTFIT_WORKOUT).unwrap_or(false);
    let swim = want_swim && ped.is_wearing(CHARACTER_PLAYER_OUTFIT_SWIMWEAR).unwrap_or(false);
    let sleep = want_sleep
        && (ped.is_wearing(CHARACTER_PLAYER_OUTFIT_SLEEPWEAR_01).unwrap_or(false)
            || ped.is_wearing(CHARACTER_PLAYER_OUTFIT_SLEEPWEAR_02).unwrap_or(false)
            || ped.is_wearing(CHARACTER_PLAYER_OUTFIT_ROBES_001).unwrap_or(false));
    let mut st = state.borrow_mut();
    let cache = if is_player {
        &mut st.player_wearing_cache
    } else {
        &mut st.other_wearing_cache
    };
    cache.set(addr, sig, workout, swim, sleep);
    (workout, swim, sleep)
}

/// Reads GTA VI's live special-event state (swimwear / sleepwear / robes / shower or sleep
/// AnimScenes and optionally running scripts) for `ped`.
fn collect_live_special_events(
    g: &Game<'_>,
    state: &Rc<RefCell<LockState>>,
    ped: &Ped<'_>,
    cur_items: &[Item],
    is_player: bool,
    active_scenes: &[u32],
    check_scripts: bool,
) -> SpecialEvents {
    let (want_shower, want_swim, want_sleep) = {
        let st = state.borrow();
        (st.allow_shower, st.allow_swim, st.allow_sleep)
    };
    let mut ev = SpecialEvents::default();
    if want_swim || want_sleep {
        let (_, swim, sleep) = cached_ped_wearing_flags(state, ped, cur_items, is_player);
        ev.swim = want_swim && swim;
        ev.sleep = want_sleep && sleep;
    }
    if (want_shower || want_sleep) && !active_scenes.is_empty() {
        let (sh, sl) = state
            .borrow_mut()
            .special_activity_from_hashes(active_scenes.iter().copied());
        ev.shower |= sh;
        ev.sleep |= sl;
    }
    if check_scripts && ((want_shower && !ev.shower) || (want_sleep && !ev.sleep)) {
        let scripts = g.scripts();
        let (sh, sl) = state
            .borrow_mut()
            .special_activity_from_hashes(scripts.into_iter().map(|s| s.name_hash()));
        ev.shower |= sh;
        ev.sleep |= sl;
    }
    ev
}

/// Pre-warms at most ONE upcoming contextual preset (Home, Outside, HomeOnly restore, or Workout)
/// in the background while idle so crossing a doorway or stepping onto gym equipment applies via
/// `shared::apply_to`'s instant prepared-request fast path with zero streaming stall!
fn prewarm_next_preset(g: &Game<'_>, app: &App, who: Character, model: Model, cur_items: &[Item]) {
    let now = g.now_ms();
    if app.core.borrow().applying() {
        return;
    }
    let candidates: Vec<(String, u8, Vec<Item>)> = {
        let mut st = app.lock.borrow_mut();
        if now.saturating_sub(st.last_prewarm_ms) < PREWARM_INTERVAL_MS {
            return;
        }
        let settled_full = now.saturating_sub(st.last_apply_ms) >= PREWARM_SETTLE_MS
            && now.saturating_sub(st.last_outfit_change_ms) >= PREWARM_SETTLE_MS;
        let settled_home_only = now.saturating_sub(st.last_apply_ms) >= HOME_ONLY_PREWARM_SETTLE_MS
            && now.saturating_sub(st.last_outfit_change_ms) >= HOME_ONLY_PREWARM_SETTLE_MS;
        if !settled_full && !settled_home_only {
            return;
        }
        let prepared_len = app.core.borrow().prepared_len();
        let mut out: Vec<(String, u8, Vec<Item>)> = Vec::new();
        let key = who.key();
        // 1. Next Home <-> Outside transition target.
        if st.auto_home_outside && !st.homes.is_empty() {
            match st.in_home_zone {
                Some(true) => match st.home_switch_mode {
                    HomeSwitchMode::HomeOnly => {
                        if let Some(sess) = st.home_only_sessions.get(&key) {
                            if !sess.pre_home_items.is_empty() {
                                let target = st.merge_workout_target(model, cur_items, &sess.pre_home_items);
                                if !app.core.borrow().has_prepared(&target) {
                                    out.push((key.clone(), PREWARM_TAG_HOME_ONLY_RESTORE, target));
                                }
                            }
                        }
                    }
                    HomeSwitchMode::Both | HomeSwitchMode::OutsideOnly if settled_full => {
                        let slot_tag = PresetKind::Outside as u8;
                        let preset = st.preset(who, PresetKind::Outside);
                        if !preset.is_empty() && st.should_prewarm_slot(&key, slot_tag, prepared_len) {
                            let (target, changed) = plan_preset_equip(&mut st, model, cur_items, preset);
                            if changed {
                                out.push((key.clone(), slot_tag, target));
                            }
                        }
                    }
                    HomeSwitchMode::Both | HomeSwitchMode::OutsideOnly => {}
                },
                Some(false) | None if settled_full => {
                    let kind = match st.home_switch_mode {
                        HomeSwitchMode::Both | HomeSwitchMode::HomeOnly => PresetKind::Home,
                        HomeSwitchMode::OutsideOnly => PresetKind::Outside,
                    };
                    let slot_tag = kind as u8;
                    let preset = st.preset(who, kind);
                    if !preset.is_empty() && st.should_prewarm_slot(&key, slot_tag, prepared_len) {
                        let (target, changed) = plan_preset_equip(&mut st, model, cur_items, preset);
                        if changed {
                            out.push((key.clone(), slot_tag, target));
                        }
                    }
                }
                Some(false) | None => {}
            }
        }
        // 2. Next Workout or post-Workout restore target.
        if settled_full && st.auto_workout {
            if let Some(sess) = st.workout_sessions.get(&key) {
                if !sess.restore_items.is_empty()
                    && st.should_prewarm_slot(&key, PREWARM_TAG_WORKOUT_RESTORE, prepared_len)
                {
                    let target = st.merge_workout_target(model, cur_items, &sess.restore_items);
                    out.push((key.clone(), PREWARM_TAG_WORKOUT_RESTORE, target));
                }
            } else {
                let slot_tag = PresetKind::Workout as u8;
                let preset = st.preset(who, PresetKind::Workout);
                if !preset.is_empty() && st.should_prewarm_slot(&key, slot_tag, prepared_len) {
                    let (target, changed) = plan_preset_equip(&mut st, model, cur_items, preset);
                    if changed {
                        out.push((key.clone(), slot_tag, target));
                    }
                }
            }
        }
        // 3. Next Sleepwear or post-Sleep restore target.
        if settled_full && st.auto_sleepwear {
            if let Some(sess) = st.sleep_sessions.get(&key) {
                if !sess.restore_items.is_empty()
                    && st.should_prewarm_slot(&key, PREWARM_TAG_SLEEP_RESTORE, prepared_len)
                {
                    let target = st.merge_workout_target(model, cur_items, &sess.restore_items);
                    out.push((key.clone(), PREWARM_TAG_SLEEP_RESTORE, target));
                }
            } else {
                let slot_tag = PresetKind::Sleepwear as u8;
                let preset = st.preset(who, PresetKind::Sleepwear);
                if !preset.is_empty() && st.should_prewarm_slot(&key, slot_tag, prepared_len) {
                    let (target, changed) = plan_preset_equip(&mut st, model, cur_items, preset);
                    if changed {
                        out.push((key.clone(), slot_tag, target));
                    }
                }
            }
        }
        if !out.is_empty() {
            st.last_prewarm_ms = now;
        }
        out
    };

    for (key, slot_tag, target) in candidates {
        if target.is_empty() || target == cur_items {
            continue;
        }
        if app.core.borrow().has_prepared(&target) {
            app.lock.borrow_mut().mark_prewarmed_slot(&key, slot_tag);
            continue;
        }
        if shared::prewarm(g, &app.core, target) {
            app.lock.borrow_mut().mark_prewarmed_slot(&key, slot_tag);
        }
        break;
    }
}

/// Reads GTA VI's live workout/gym signals for the player:
/// - Signal A: `me.is_wearing(CHARACTER_PLAYER_OUTFIT_WORKOUT)`, active workout scripts (`g.scripts()`),
///   or active workout `AnimScene`s (`shared::active_anim_scene_hashes()`).
/// - Signal C: player is inside a detected public gym interior (auto-identified via gym staff NPCs)
///   or a player-marked gym interior / outdoor workout spot.
fn collect_workout_signals(
    g: &Game<'_>,
    state: &Rc<RefCell<LockState>>,
    who: Character,
    me: &Ped<'_>,
    cur_items: &[Item],
    active_scenes: &[u32],
) -> (WorkoutSignals, bool) {
    let pos = me.position().ok();
    let (wearing_workout, _, _) = cached_ped_wearing_flags(state, me, cur_items, true);
    let intercepted_gym_swap = shared::take_intercepted_player_workout();
    let mut activity = wearing_workout;
    let mut live_special = collect_live_special_events(g, state, me, cur_items, true, active_scenes, false);

    let poll_scripts = {
        let mut st = state.borrow_mut();
        st.workout_poll_parity = !st.workout_poll_parity;
        st.workout_poll_parity || st.has_workout_session(who)
    };
    if !activity && poll_scripts {
        let scripts = g.scripts();
        let hashes: Vec<u32> = scripts.into_iter().map(|s| s.name_hash()).collect();
        let mut st = state.borrow_mut();
        activity = st.any_workout_hash(hashes.iter().copied());
        if st.allow_shower || st.allow_sleep {
            let (sh, sl) = st.special_activity_from_hashes(hashes.iter().copied());
            live_special.shower |= sh;
            live_special.sleep |= sl;
        }
    }
    if !activity && !active_scenes.is_empty() {
        let mut st = state.borrow_mut();
        activity = st.any_workout_hash(active_scenes.iter().copied());
    }

    let interior_id = me.entity().interior().ok().flatten();
    let interior_hash = interior_id.and_then(shared::interior_info).map(|(_, h)| h);

    let mut in_gym_zone = state.borrow().in_gym_zone_for(who, interior_hash, pos);
    if !in_gym_zone {
        if let (Some(int_id), Some(int_hash)) = (interior_id, interior_hash) {
            let now = g.now_ms();
            let should_scan = {
                let mut st = state.borrow_mut();
                let z_tol = st.home_z_tolerance;
                let inside_saved_home = pos.is_some_and(|p| {
                    st.homes
                        .iter()
                        .any(|h| h.contains_3d(p, h.effective_z_tolerance(z_tol)))
                });
                if inside_saved_home {
                    st.home_interiors.insert(int_hash);
                }
                // Never run a full ped-pool gym staff scan inside a Home building (apartment,
                // hallway, lobby, garage) or right after an outfit swap!
                let is_home_building = inside_saved_home || st.home_interiors.contains(&int_hash);
                let recent_apply = now.saturating_sub(st.last_apply_ms) < 2_500;
                let entered_new_interior = st.last_gym_scan_interior != Some(int_hash);
                if !is_home_building
                    && !recent_apply
                    && st.workout_mode == WorkoutMode::EquipmentAndGyms
                    && (entered_new_interior || now.saturating_sub(st.last_gym_scan_ms) >= GYM_STAFF_SCAN_MS)
                {
                    st.last_gym_scan_ms = now;
                    st.last_gym_scan_interior = Some(int_hash);
                    true
                } else {
                    false
                }
            };
            if should_scan {
                let me_addr = me.entity().address();
                let has_gym_staff = g.peds().into_iter().any(|p| {
                    p.entity().address() != me_addr
                        && p.is_alive()
                        && p.model().ok().is_some_and(|m| GYM_STAFF_MODELS.contains(&m))
                        && p.entity().interior().ok().flatten() == Some(int_id)
                });
                if has_gym_staff {
                    state.borrow_mut().detected_gym_interiors.insert(int_hash);
                    viper::log!(
                        "outfit-lock: auto-detected public gym interior {:016x} via gym staff NPC",
                        int_hash
                    );
                    in_gym_zone = true;
                }
            }
        } else {
            state.borrow_mut().last_gym_scan_interior = None;
        }
    }

    {
        let mut st = state.borrow_mut();
        st.last_player_gym_context = if in_gym_zone {
            Some((interior_hash, pos))
        } else {
            None
        };
        let active_equip_workout = activity
            || intercepted_gym_swap
            || st
                .workout_sessions
                .get(&who.key())
                .is_some_and(|s| matches!(s.trigger, WorkoutTrigger::Activity | WorkoutTrigger::GameGymSwap));
        st.last_player_workout_context = if active_equip_workout {
            Some((interior_hash, pos))
        } else {
            None
        };
    }

    (
        WorkoutSignals {
            activity,
            interior_hash,
            in_gym_zone,
            pos,
            live_special,
        },
        intercepted_gym_swap,
    )
}

/// Reads GTA VI's live sleep signals for the player:
/// - `shared::take_intercepted_player_sleep()` (frame-0 `Ped_ApplyOutfitRequest(SLEEPWEAR/ROBES/morning undies)`)
/// - Active sleep / bed / wake-up AnimScenes & scripts (`AWARD_ACTION_SLEEP_001`, `sleep`, `bed`, `wake_up`, ...)
/// - Engine-guaranteed safehouse time-of-day skip (`g.clock()` jumping 2–16 hours while near bed)
/// - `me.is_wearing(SLEEPWEAR_01 | SLEEPWEAR_02 | ROBES_001)` & default morning attire swap detection
fn collect_sleep_signals(
    g: &Game<'_>,
    state: &Rc<RefCell<LockState>>,
    who: Character,
    me: &Ped<'_>,
    prev_items: &[Item],
    cur_items: &[Item],
    active_scenes: &[u32],
) -> SleepSignals {
    let pos = me.position().ok();
    let interior_hash = me
        .entity()
        .interior()
        .ok()
        .flatten()
        .and_then(shared::interior_info)
        .map(|(_, h)| h);
    let (h, m) = g.clock();
    let clock_mins = (h % 24) * 60 + (m % 60);
    let (_, _, wearing_game_sleepwear) = cached_ped_wearing_flags(state, me, cur_items, true);
    let mut activity = shared::take_intercepted_player_sleep();
    let mut live_special = collect_live_special_events(g, state, me, cur_items, true, active_scenes, false);

    let (time_skip, morning_attire_swap) = {
        let mut st = state.borrow_mut();
        let ts = st.detect_sleep_time_skip(clock_mins, pos);
        if ts {
            let now = st.core.borrow().now;
            st.last_player_sleep_time_skip_ms = now;
        }
        let preset = st.preset(who, PresetKind::Sleepwear);
        let ms = st.is_game_sleep_outfit_swap(prev_items, cur_items, &preset);
        (ts, ms)
    };

    if !active_scenes.is_empty() {
        let (sh, sl) = state
            .borrow_mut()
            .special_activity_from_hashes(active_scenes.iter().copied());
        live_special.shower |= sh;
        activity |= sl;
    }

    let poll_scripts = {
        let st = state.borrow();
        st.workout_poll_parity || st.has_sleep_session(who)
    };
    if !activity && poll_scripts {
        let scripts = g.scripts();
        let (sh, sl) = state
            .borrow_mut()
            .special_activity_from_hashes(scripts.into_iter().map(|s| s.name_hash()));
        live_special.shower |= sh;
        activity |= sl;
    }

    {
        let mut st = state.borrow_mut();
        let sleep_active_here = activity
            || time_skip
            || wearing_game_sleepwear
            || st.has_sleep_session(who)
            || st.player_sleep_time_skip_recent();
        if sleep_active_here {
            st.last_player_sleep_context = Some((interior_hash, pos));
        } else {
            st.last_player_sleep_context = None;
        }
    }

    SleepSignals {
        activity,
        time_skip,
        wearing_game_sleepwear,
        morning_attire_swap,
        pos,
        live_special,
    }
}

/// True when a running cutscene is a safehouse sleep / morning wake-up cutscene that should keep
/// the Sleepwear frame-0 guard & enforcement active even with `Allow Cutscene Outfits` ON.
pub fn should_guard_sleep_cutscene(g: &Game<'_>, state: &Rc<RefCell<LockState>>, active_scenes: &[u32]) -> bool {
    let player_pos = g.player().ok().and_then(|me| me.position().ok());
    let fast_hit = state
        .borrow_mut()
        .should_guard_sleep_cutscene_pure(active_scenes, player_pos, false);
    if fast_hit {
        return true;
    }
    let check_scripts = {
        let st = state.borrow();
        st.enabled
            && st.auto_sleepwear_watching()
            && (st.in_home_zone == Some(true) || player_pos.is_some_and(|p| st.home_at(p).is_some()))
    };
    if !check_scripts {
        return false;
    }
    let scripts = g.scripts();
    let script_sleep = state
        .borrow_mut()
        .special_activity_from_hashes(scripts.into_iter().map(|s| s.name_hash()))
        .1;
    state
        .borrow_mut()
        .should_guard_sleep_cutscene_pure(active_scenes, player_pos, script_sleep)
}

/// Minimal cutscene-safe Sleepwear tick: runs ONLY during safehouse bed/morning wake-up cutscenes
/// when `Allow Cutscene Outfits` paused full `tick()`. Keeps `GUARD_FLAG_SLEEP_WATCH` (+
/// `GUARD_FLAG_STRICT` during an active sleep session) armed at frame 0 and equips/enforces the
/// player's Sleepwear preset smoothly without touching story cutscenes or any other lock mode.
pub fn tick_sleep_cutscene(
    g: &Game<'_>,
    app: &App,
    me: &Ped<'_>,
    model: Model,
    cur_items: &[Item],
    active_scenes: &[u32],
) -> bool {
    let state = &app.lock;
    let me_addr = me.entity().address();
    let (prev_player_items, wardrobe_open, in_cooldown) = {
        let mut st = state.borrow_mut();
        let now_ms = st.core.borrow().now;
        st.refresh_live_piece_slots_for(cur_items);
        let prev = st.last_player_items.clone();
        if st.last_player_items != cur_items {
            st.last_player_items = cur_items.to_vec();
            st.last_outfit_change_ms = now_ms;
        }
        let wardrobe_open = !active_scenes.is_empty() && st.any_wardrobe_or_shop_hash(active_scenes.iter().copied());
        let LockState { kept, kept_kinds, .. } = &mut *st;
        kept.observe(model, cur_items, kept_kinds);
        st.observe_anchor_accessory(model, cur_items);
        if st.cooldown > 0 {
            st.cooldown -= 1;
            (prev, wardrobe_open, true)
        } else {
            (prev, wardrobe_open, false)
        }
    };
    let suppress_ui = wardrobe_open || viper::host::any_menu_blocking();
    let who = sync_character(g, state, Some((model, cur_items))).unwrap_or_else(|| Character::of(model));
    // Publish ONLY sleep-relevant guard flags during a wake-up cutscene so story/cutscene swaps
    // outside sleepwear/morning underwear are never touched while morning underwear IS blocked!
    let (flags, allow_mask) = {
        let st = state.borrow();
        let mut f = 0u8;
        if st.enabled && st.auto_sleepwear && !st.preset(who, PresetKind::Sleepwear).is_empty() {
            f |= shared::GUARD_FLAG_SLEEP_WATCH;
        }
        if st.enabled && st.has_sleep_session(who) {
            f |= shared::GUARD_FLAG_STRICT;
        }
        (f, st.guard_allow_mask())
    };
    shared::update_apply_guard_player(me_addr, flags, allow_mask, suppress_ui, cur_items);
    if in_cooldown || suppress_ui {
        return false;
    }

    let should_eval_sleep = {
        let mut st = state.borrow_mut();
        let has_preset = st.refresh_preset_slots_for(who, PresetKind::Sleepwear);
        (st.auto_sleepwear && has_preset) || st.has_sleep_session(who)
    };
    if should_eval_sleep {
        let signals = collect_sleep_signals(g, state, who, me, &prev_player_items, cur_items, active_scenes);
        let action = state.borrow_mut().evaluate_sleep(who, model, cur_items, signals);
        match action {
            SleepAction::EquipSleepwear { items, trigger } => {
                state.borrow_mut().clear_home_exit_guard();
                viper::log!(
                    "outfit-lock: auto-switch (wake/sleep scene) -> {} Sleepwear ({})",
                    who.name(),
                    trigger.name()
                );
                if items != cur_items {
                    let _ = apply_items(g, app, items, false, false, PresetKind::Sleepwear.name());
                    return true;
                }
            }
            SleepAction::EnforceSleepwear { items } => {
                viper::log!(
                    "outfit-lock: enforcing {} Sleepwear preset during wake/sleep cutscene",
                    who.name()
                );
                if items != cur_items {
                    let _ = apply_items(g, app, items, false, false, PresetKind::Sleepwear.name());
                    return true;
                }
            }
            SleepAction::Restore { .. } | SleepAction::None => {}
        }
    } else if state.borrow().auto_sleepwear_watching() {
        let _ = collect_sleep_signals(g, state, who, me, &prev_player_items, cur_items, active_scenes);
    }
    false
}

/// Minimal cutscene-safe Workout tick: runs ONLY during scripted gym-equipment cameras so
/// `GUARD_FLAG_WORKOUT_WATCH` (+ `GUARD_FLAG_STRICT` during an active workout session) stays armed
/// without interfering with normal story cutscenes.
pub fn tick_workout_cutscene(
    g: &Game<'_>,
    app: &App,
    me: &Ped<'_>,
    model: Model,
    cur_items: &[Item],
    active_scenes: &[u32],
) -> bool {
    let state = &app.lock;
    let me_addr = me.entity().address();
    let (wardrobe_open, in_cooldown) = {
        let mut st = state.borrow_mut();
        let now_ms = st.core.borrow().now;
        st.refresh_live_piece_slots_for(cur_items);
        if st.last_player_items != cur_items {
            st.last_player_items = cur_items.to_vec();
            st.last_outfit_change_ms = now_ms;
        }
        let wardrobe_open = !active_scenes.is_empty() && st.any_wardrobe_or_shop_hash(active_scenes.iter().copied());
        let LockState { kept, kept_kinds, .. } = &mut *st;
        kept.observe(model, cur_items, kept_kinds);
        st.observe_anchor_accessory(model, cur_items);
        if st.cooldown > 0 {
            st.cooldown -= 1;
            (wardrobe_open, true)
        } else {
            (wardrobe_open, false)
        }
    };
    let suppress_ui = wardrobe_open || viper::host::any_menu_blocking();
    let who = sync_character(g, state, Some((model, cur_items))).unwrap_or_else(|| Character::of(model));
    let (flags, allow_mask) = {
        let st = state.borrow();
        let mut f = 0u8;
        if st.enabled && st.auto_workout && !st.preset(who, PresetKind::Workout).is_empty() {
            f |= shared::GUARD_FLAG_WORKOUT_WATCH;
        }
        if st.enabled && st.has_workout_session(who) {
            f |= shared::GUARD_FLAG_STRICT;
        }
        (f, st.guard_allow_mask())
    };
    shared::update_apply_guard_player(me_addr, flags, allow_mask, suppress_ui, cur_items);
    if in_cooldown || suppress_ui {
        return false;
    }
    let should_eval_workout = {
        let mut st = state.borrow_mut();
        let has_preset = st.refresh_preset_slots_for(who, PresetKind::Workout);
        (st.auto_workout && has_preset) || st.has_workout_session(who)
    };
    if should_eval_workout {
        let (signals, intercepted_gym_swap) = collect_workout_signals(g, state, who, me, cur_items, active_scenes);
        let action = state.borrow_mut().evaluate_workout_with_signals(
            who,
            model,
            cur_items,
            signals,
            intercepted_gym_swap,
            WORKOUT_ZONE_ENTER_TICKS,
            WORKOUT_EXIT_TICKS,
        );
        match action {
            WorkoutAction::EquipWorkout { items, trigger } => {
                let _ = shared::take_intercepted_player_home_doorway();
                {
                    let mut st = state.borrow_mut();
                    st.clear_home_exit_guard();
                    st.cancel_sleep_session_for(who);
                    st.last_player_workout_context = Some((signals.interior_hash, signals.pos));
                }
                viper::log!("outfit-lock: auto-switch (gym cam) -> {} Workout ({})", who.name(), trigger.name());
                if items != cur_items {
                    let _ = apply_items(g, app, items, false, false, PresetKind::Workout.name());
                    return true;
                }
            }
            WorkoutAction::EnforceWorkout { items } => {
                let _ = shared::take_intercepted_player_home_doorway();
                if items != cur_items {
                    let _ = apply_items(g, app, items, false, false, PresetKind::Workout.name());
                    return true;
                }
            }
            WorkoutAction::Restore { .. } | WorkoutAction::None => {}
        }
    }
    false
}

fn sync_player_apply_guard(state: &Rc<RefCell<LockState>>, player_addr: usize, who: Character, suppress_ui: bool, cur_items: &[Item]) {
    let (flags, allow_mask) = {
        let st = state.borrow();
        (st.player_guard_flags(who, cur_items), st.guard_allow_mask())
    };
    shared::update_apply_guard_player(player_addr, flags, allow_mask, suppress_ui, cur_items);
}

/// One watcher tick for Outfit Lock, on the player's current outfit (`cur_items`, sorted). The
/// caller checked that the lock is watching, nothing is being applied, and (with "Allow Cutscene
/// Outfits") no cutscene plays. Returns whether it started dressing the player.
pub fn tick(g: &Game<'_>, app: &App, me: &Ped<'_>, model: Model, cur_items: &[Item], active_scenes: &[u32]) -> bool {
    let state = &app.lock;
    let me_addr = me.entity().address();
    let (full_lock, has_slot_locks, locked_model, auto_home) = {
        let st = state.borrow();
        (
            st.full_lock,
            st.slot_locks.iter().any(|&b| b),
            st.locked_model,
            st.auto_home_outside,
        )
    };

    // Watch body/genital hair and piercings every tick (also during the post-restore cooldown),
    // so a forced change that strips them can be undone and a deliberate removal is respected.
    // Also track quick-equip hats/glasses/masks equipped on the main protagonist so `tick_other`
    // doesn't strip the companion's GTA VI-mirrored hat/glasses/mask 1 second later.
    let (prev_player_items, wardrobe_open, in_cooldown) = {
        let mut st = state.borrow_mut();
        let now_ms = st.core.borrow().now;
        st.refresh_live_piece_slots_for(cur_items);
        let prev = st.last_player_items.clone();
        if st.last_player_items != cur_items {
            st.last_player_items = cur_items.to_vec();
            st.last_outfit_change_ms = now_ms;
        }
        let wardrobe_open = wardrobe_fix::is_shop_menu_active()
            || (!active_scenes.is_empty() && st.any_wardrobe_or_shop_hash(active_scenes.iter().copied()));
        if !wardrobe_open {
            st.last_wardrobe_auto_strip_sig = None;
        }
        let deferred_toast = if !wardrobe_open {
            st.pending_post_wardrobe_toast.take()
        } else {
            None
        };
        if let Some(msg) = deferred_toast {
            let _ = g.notify(&msg);
        }
        st.refresh_owned_anchor_if_needed(model, now_ms);
        let LockState { kept, kept_kinds, .. } = &mut *st;
        kept.observe(model, cur_items, kept_kinds);
        st.observe_anchor_accessory(model, cur_items);
        if st.cooldown > 0 {
            st.rebase_player_quick_gear(model, cur_items);
            st.cooldown -= 1;
            (prev, wardrobe_open, true)
        } else {
            st.observe_player_quick_gear(model, cur_items, now_ms);
            (prev, wardrobe_open, false)
        }
    };
    let suppress_ui = wardrobe_open || viper::host::any_menu_blocking();
    if suppress_ui {
        state.borrow_mut().clear_home_exit_guard();
    }
    if in_cooldown {
        sync_player_apply_guard(state, me_addr, Character::of(model), suppress_ui, cur_items);
        return false;
    }
    let Some(who) = sync_character(g, state, Some((model, cur_items))) else {
        return false;
    };
    sync_player_apply_guard(state, me_addr, who, suppress_ui, cur_items);

    // Auto-Strip Mod Anchor on Wardrobe Open: if the player opened the native Safehouse Wardrobe
    // while wearing real clothes alongside a lingering unowned mod anti-reset anchor (e.g. Lucia's
    // story prison anklet `0x71FA_0D78` or Jason's bangle `0xBD78_0BCC`), strip the unowned anchor
    // cleanly once so GTA VI's "Save Current Outfit" works without "Current outfit can't be saved".
    if wardrobe_open && state.borrow().auto_strip_anchor_wardrobe {
        let mh = model.hash();
        let has_fallback_anchor = cur_items.iter().any(|i| shared::is_fallback_anchor(i.hash));
        let already_tried = state
            .borrow()
            .last_wardrobe_auto_strip_sig
            .as_ref()
            .is_some_and(|(m, items)| *m == mh && items.as_slice() == cur_items);
        if has_fallback_anchor && !already_tried {
            let owned = wardrobe_fix::owned_inventory_entries();
            let cleaned = {
                let st = state.borrow();
                let core_ref = st.core.borrow();
                wardrobe_fix::plan_auto_strip_anchor(
                    cur_items,
                    |h| {
                        is_clothing_item(&st.piece_slots, h)
                            || core_ref
                                .catalog
                                .kind(h)
                                .is_some_and(wardrobe_fix::is_wardrobe_wearable_kind)
                    },
                    |h| owned.is_empty() || owned.get(&h).is_some_and(|e| e.count > 0),
                )
            };
            if let Some(target) = cleaned {
                let stripped_count = cur_items.len().saturating_sub(target.len());
                let msg = TR.n("lock.wardrobe_auto_stripped", stripped_count as u64, &[]);
                {
                    let mut st = state.borrow_mut();
                    st.last_wardrobe_auto_strip_sig = Some((mh, cur_items.to_vec()));
                    app.core.borrow_mut().holds.fix(g, mh, cur_items, &target);
                    st.filter_sessions(g, model);
                    st.last_wardrobe_status_badge = Some(format!("-{stripped_count}"));
                    st.last_wardrobe_status_msg = Some(msg.clone());
                    // GTA VI suppresses `UI_MSG_QUEUE` while `SHOP_MENU` is open, so also flush on close.
                    st.pending_post_wardrobe_toast = Some(msg.clone());
                }
                viper::log!(
                    "outfit-lock: wardrobe open ({}) -> auto-stripping {stripped_count} lingering unowned mod anchor(s) so native Wardrobe saving works",
                    who.name()
                );
                let _ = apply_items(g, app, target, false, false, "wardrobe anchor cleanup");
                let _ = g.notify(&msg);
                return true;
            }
        }
    }
    if !state.borrow().any_active() {
        return false;
    }

    // Auto-switch Workout preset: runs BEFORE Full Lock / Slot Locks and Auto-Home so game-forced
    // gym swaps and gym equipment activities cleanly switch to the player's Workout preset (when
    // saved) and restore their Home / Outside / Locked / previous outfit when done.
    let should_eval_workout = {
        let mut st = state.borrow_mut();
        let has_preset = st.refresh_preset_slots_for(who, PresetKind::Workout);
        (st.auto_workout && has_preset) || st.has_workout_session(who)
    };
    if should_eval_workout {
        let (signals, intercepted_gym_swap) = collect_workout_signals(g, state, who, me, cur_items, active_scenes);
        let action = state.borrow_mut().evaluate_workout_with_signals(
            who,
            model,
            cur_items,
            signals,
            intercepted_gym_swap,
            WORKOUT_ZONE_ENTER_TICKS,
            WORKOUT_EXIT_TICKS,
        );
        match action {
            WorkoutAction::EquipWorkout { items, trigger } => {
                let _ = shared::take_intercepted_player_home_doorway();
                {
                    let mut st = state.borrow_mut();
                    st.clear_home_exit_guard();
                    st.cancel_sleep_session_for(who);
                    if matches!(trigger, WorkoutTrigger::Activity | WorkoutTrigger::GameGymSwap) {
                        st.last_player_workout_context = Some((signals.interior_hash, signals.pos));
                    }
                }
                sync_player_apply_guard(state, me_addr, who, suppress_ui, cur_items);
                viper::log!("outfit-lock: auto-switch -> {} Workout ({})", who.name(), trigger.name());
                if items != cur_items {
                    let _ = apply_items(g, app, items, false, false, PresetKind::Workout.name());
                    return true;
                }
                return false;
            }
            WorkoutAction::EnforceWorkout { items } => {
                let _ = shared::take_intercepted_player_home_doorway();
                sync_player_apply_guard(state, me_addr, who, suppress_ui, cur_items);
                viper::log!("outfit-lock: enforcing {} Workout preset during active workout", who.name());
                let _ = apply_items(g, app, items, false, false, PresetKind::Workout.name());
                return true;
            }
            WorkoutAction::Restore {
                items,
                reason,
                update_home_zone,
            } => {
                let _ = shared::take_intercepted_player_home_doorway();
                viper::log!("outfit-lock: {} workout finished -> restoring {reason}", who.name());
                {
                    let mut st = state.borrow_mut();
                    st.last_player_workout_context = None;
                    if let Some(now_home) = update_home_zone {
                        let was_home = st.in_home_zone == Some(true);
                        st.in_home_zone = Some(now_home);
                        if was_home && !now_home {
                            st.arm_home_exit_guard(who, items.clone());
                        } else if now_home {
                            st.clear_home_exit_guard();
                        }
                        if st.home_switch_mode != HomeSwitchMode::HomeOnly
                            && (st.full_lock || st.slot_locks.iter().any(|&b| b))
                        {
                            // In-memory only: never flush `store.txt` on an automatic workout restore!
                            st.set_locked_items_in_memory(model, items.clone());
                        }
                    }
                }
                sync_player_apply_guard(state, me_addr, who, suppress_ui, cur_items);
                if items != cur_items {
                    let _ = apply_items(g, app, items, false, false, reason);
                    return true;
                }
                return false;
            }
            WorkoutAction::None => {
                // While an automatic workout session is active for `who`, pause Home <-> Outside
                // and normal lock restoration so they don't fight the Workout preset (and drain
                // any stale doorway interception flags + pre-warm the restore outfit).
                if state.borrow().has_workout_session(who) {
                    let _ = shared::take_intercepted_player_home_doorway();
                    sync_player_apply_guard(state, me_addr, who, suppress_ui, cur_items);
                    prewarm_next_preset(g, app, who, model, cur_items);
                    return false;
                }
            }
        }
    } else if state.borrow().auto_workout_watching() {
        // Active player has no Workout preset, but the companion protagonist does: still detect
        // public gym interiors and equipment workouts so the companion auto-switches in sync.
        let _ = collect_workout_signals(g, state, who, me, cur_items, active_scenes);
    }

    // Auto-switch Sleepwear preset: runs right after Workout and BEFORE Home <-> Outside / Full
    // Lock so going to bed cleanly switches to the character's saved Sleepwear preset (clothed or
    // unclothed with anti-reset anchor) and restores their Home / Outside / Locked / previous
    // outfit when waking up.
    let should_eval_sleep = {
        let mut st = state.borrow_mut();
        let has_preset = st.refresh_preset_slots_for(who, PresetKind::Sleepwear);
        (st.auto_sleepwear && has_preset) || st.has_sleep_session(who)
    };
    if should_eval_sleep {
        let signals = collect_sleep_signals(g, state, who, me, &prev_player_items, cur_items, active_scenes);
        let action = state.borrow_mut().evaluate_sleep(who, model, cur_items, signals);
        match action {
            SleepAction::EquipSleepwear { items, trigger } => {
                state.borrow_mut().clear_home_exit_guard();
                sync_player_apply_guard(state, me_addr, who, suppress_ui, cur_items);
                viper::log!("outfit-lock: auto-switch -> {} Sleepwear ({})", who.name(), trigger.name());
                if items != cur_items {
                    let _ = apply_items(g, app, items, false, false, PresetKind::Sleepwear.name());
                    return true;
                }
                return false;
            }
            SleepAction::EnforceSleepwear { items } => {
                sync_player_apply_guard(state, me_addr, who, suppress_ui, cur_items);
                viper::log!("outfit-lock: enforcing {} Sleepwear preset during sleep", who.name());
                let _ = apply_items(g, app, items, false, false, PresetKind::Sleepwear.name());
                return true;
            }
            SleepAction::Restore {
                items,
                reason,
                update_home_zone,
            } => {
                viper::log!("outfit-lock: {} sleep finished -> restoring {reason}", who.name());
                {
                    let mut st = state.borrow_mut();
                    if let Some(now_home) = update_home_zone {
                        let was_home = st.in_home_zone == Some(true);
                        st.in_home_zone = Some(now_home);
                        if was_home && !now_home {
                            st.arm_home_exit_guard(who, items.clone());
                        } else if now_home {
                            st.clear_home_exit_guard();
                        }
                        if st.home_switch_mode != HomeSwitchMode::HomeOnly
                            && (st.full_lock || st.slot_locks.iter().any(|&b| b))
                        {
                            st.set_locked_items_in_memory(model, items.clone());
                        }
                    }
                }
                sync_player_apply_guard(state, me_addr, who, suppress_ui, cur_items);
                if items != cur_items {
                    let _ = apply_items(g, app, items, false, false, reason);
                    return true;
                }
                return false;
            }
            SleepAction::None => {
                if state.borrow().has_sleep_session(who) {
                    sync_player_apply_guard(state, me_addr, who, suppress_ui, cur_items);
                    prewarm_next_preset(g, app, who, model, cur_items);
                    return false;
                }
            }
        }
    } else if state.borrow().auto_sleepwear_watching() {
        // Active player has no Sleepwear preset, but the companion protagonist does: still detect
        // safehouse bed scenes & sleep time-skips so the companion auto-switches in sync.
        let _ = collect_sleep_signals(g, state, who, me, &prev_player_items, cur_items, active_scenes);
    }

    // Auto-switch Home <-> Outside preset (respecting 3D Z elevation, HomeSwitchMode, and Exit Buffer).
    let intercepted_doorway = shared::take_intercepted_player_home_doorway();
    let intercepted_towel_drop = shared::take_intercepted_player_towel_drop();
    if auto_home {
        if let Ok(pos) = me.position() {
            let mut doorway_swap = intercepted_doorway || intercepted_towel_drop;
            if !doorway_swap && !suppress_ui {
                let looks_forced_in_home = {
                    let st = state.borrow();
                    st.in_home_zone == Some(true)
                        && st.home_switch_mode != HomeSwitchMode::OutsideOnly
                        && st.is_forced_multi_slot_swap(&prev_player_items, cur_items)
                };
                if looks_forced_in_home {
                    let live_special = collect_live_special_events(g, state, me, cur_items, true, active_scenes, true);
                    if !state.borrow().special_allowed_for(cur_items, live_special) {
                        doorway_swap = true;
                    }
                }
            }
            let (action, summary) = {
                let mut st = state.borrow_mut();
                st.refresh_preset_slots_for(who, PresetKind::Home);
                st.refresh_preset_slots_for(who, PresetKind::Outside);
                let act = st.evaluate_home_switch_with_doorway(who, model, cur_items, pos, doorway_swap);
                let sum = if !matches!(act, HomeSwitchAction::None) {
                    st.homes_summary(pos)
                } else {
                    String::new()
                };
                (act, sum)
            };
            sync_player_apply_guard(state, me_addr, who, suppress_ui, cur_items);
            match action {
                HomeSwitchAction::EquipPreset { kind, items } => {
                    viper::log!(
                        "outfit-lock: auto-switch -> {} at ({:.1}, {:.1}, {:.1}); {}",
                        kind.name(),
                        pos.x,
                        pos.y,
                        pos.z,
                        summary
                    );
                    let _ = equip_preset_items_with_live(g, app, model, cur_items, items, false, kind.name());
                    return true;
                }
                HomeSwitchAction::EquipHomeOnly { items } => {
                    viper::log!(
                        "outfit-lock: auto-switch (Home Only) -> Home at ({:.1}, {:.1}, {:.1}); {}",
                        pos.x,
                        pos.y,
                        pos.z,
                        summary
                    );
                    // Pin `pre_home_items` into `Core::prepared` RIGHT NOW before applying Home:
                    // every piece of `pre_home_items` is already resident in RAGE9 streaming memory
                    // (0 ms disk I/O), so crossing back out of Home restores it instantaneously!
                    let pre_home = {
                        let st = state.borrow();
                        st.home_only_sessions
                            .get(&who.key())
                            .map(|s| s.pre_home_items.clone())
                            .unwrap_or_default()
                    };
                    if !pre_home.is_empty() && !app.core.borrow().has_prepared(&pre_home) {
                        if shared::prewarm(g, &app.core, pre_home) {
                            state.borrow_mut().mark_prewarmed_slot(&who.key(), PREWARM_TAG_HOME_ONLY_RESTORE);
                        }
                    }
                    if items != cur_items {
                        let _ = apply_items(g, app, items, false, true, PresetKind::Home.name());
                        return true;
                    }
                    return false;
                }
                HomeSwitchAction::RestorePreHome { items } => {
                    viper::log!(
                        "outfit-lock: auto-switch (Home Only) -> previous outfit at ({:.1}, {:.1}, {:.1}); {}",
                        pos.x,
                        pos.y,
                        pos.z,
                        summary
                    );
                    if items != cur_items {
                        let _ = apply_items(g, app, items, false, true, "previous outfit");
                        return true;
                    }
                    return false;
                }
                HomeSwitchAction::None => {}
            }
        }
    }

    // Fallback guard when Full Lock is OFF while inside a Home zone OR within the 5 s post-exit
    // transition guard window: if GTA VI's doorway forced-clothing threshold ever bypassed the
    // `0x02778520` detour and replaced a Home or freshly-restored exit outfit with multi-slot
    // default clothes — OR if GTA VI just tried to drop a shower towel into default underwear
    // (`intercepted_towel_drop`) — restore the pre-warmed target immediately!
    if !full_lock && !has_slot_locks && auto_home && !suppress_ui {
        let fallback_restore: Option<(Vec<Item>, &'static str)> = {
            let mut st = state.borrow_mut();
            if intercepted_towel_drop || st.is_forced_multi_slot_swap(&prev_player_items, cur_items) {
                if st.in_home_zone == Some(true) && st.home_switch_mode != HomeSwitchMode::OutsideOnly {
                    let preset = st.preset(who, PresetKind::Home);
                    if !preset.is_empty() {
                        let (target, changed) = plan_preset_equip(&mut st, model, cur_items, preset);
                        changed.then_some((target, PresetKind::Home.name()))
                    } else {
                        None
                    }
                } else if st.is_home_exit_guard_active(who) {
                    st.home_exit_restore_target
                        .as_ref()
                        .filter(|(target_who, target)| *target_who == who && !target.is_empty() && target.as_slice() != cur_items)
                        .map(|(_, target)| (target.clone(), "previous outfit"))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some((target, reason)) = fallback_restore {
            let live_special = collect_live_special_events(g, state, me, cur_items, true, active_scenes, true);
            let allowed = {
                let st = state.borrow();
                let mut ev = st.detect_special_events(cur_items, live_special);
                if intercepted_towel_drop {
                    ev.towel = false;
                }
                st.allows_special(ev)
            };
            if !allowed {
                viper::log!("outfit-lock: blocked forced doorway/towel default swap; restoring {reason}");
                let _ = apply_items(g, app, target, false, false, reason);
                return true;
            }
        }
    }

    if (!full_lock && !has_slot_locks) || Some(model) != locked_model || !state.borrow().has_snapshot() {
        prewarm_next_preset(g, app, who, model, cur_items);
        return false;
    }

    {
        let mut st = state.borrow_mut();
        st.refresh_active_locked_slots(who);
    }

    // Every mode builds its target, then takes body/genital hair and piercings from the live ped
    // (or puts back what a forced change stripped). A restore runs when the locked part drifted
    // and no allowed special event (Shower / Towel / Swim / Sleep) is active.
    let action: Option<(Vec<Item>, &'static str)> = {
        let st = state.borrow();
        let effective_locked = st
            .home_only_sessions
            .get(&who.key())
            .map(|s| s.home_items.as_slice())
            .unwrap_or(st.locked_items.as_slice());
        let memory = st.kept.memory_for(model);
        let (base, drifted): (Vec<Item>, Option<&'static str>) = if full_lock {
            if st.clothing_only_active() {
                let drift = diff_clothing_only(cur_items, effective_locked, &st.piece_slots).is_some();
                let (merged, _, _) = merge_clothing_only(cur_items, effective_locked, &st.piece_slots);
                (merged, drift.then_some("clothing"))
            } else {
                (effective_locked.to_vec(), Some("full outfit"))
            }
        } else {
            match merge_locked_slots(cur_items, effective_locked, &st.piece_slots, &st.slot_locks, st.clothing_only) {
                Some((merged, slot)) => (merged, Some(slot)),
                None => (cur_items.to_vec(), None),
            }
        };
        let mut target = keep_live_kinds(cur_items, &base, &st.kept_kinds, &memory);
        st.ensure_anchor_accessory(model, cur_items, &mut target);
        app.core.borrow_mut().holds.saved(g, model.hash(), &mut target);
        if target == cur_items {
            None
        } else if let Some(reason) = drifted {
            Some((target, reason))
        } else {
            // No locked slot or locked clothing drifted (e.g. player changed an unlocked garment
            // in Wardrobe or Appearance Menu that natively hides a piercing or body hair): do NOT
            // fight the intentional clothing change with a redundant full-outfit re-apply.
            None
        }
    };
    if let Some((target, reason)) = action {
        // Only check live Shower / Towel / Swim / Sleep events when drift is actually detected
        // (zero steady-state script/native overhead on idle ticks!). When GTA VI just tried to drop
        // a shower towel into default underwear (`intercepted_towel_drop`), restore the locked
        // outfit directly over the towel so default underwear never flashes.
        let live_special = collect_live_special_events(g, state, me, cur_items, true, active_scenes, true);
        let allowed = {
            let st = state.borrow();
            let mut ev = st.detect_special_events(cur_items, live_special);
            if intercepted_towel_drop {
                ev.towel = false;
            }
            st.allows_special(ev)
        };
        if allowed {
            return false;
        }
        viper::log!("outfit-lock: detected {reason} change; restoring");
        let _ = apply_items(g, app, target, false, false, reason);
        return true;
    }
    prewarm_next_preset(g, app, who, model, cur_items);
    false
}

/// The protagonist the player isn't playing: Lucia while playing Jason and the other way round.
fn other_lead_of(who: Character) -> Option<(Character, Model)> {
    match who {
        Character::Jason => Some((Character::Lucia, LEAD_WOMAN)),
        Character::Lucia => Some((Character::Jason, LEAD_MAN)),
        Character::Other(_) => None,
    }
}

/// Decision for the other protagonist when `other_lead` is enabled.
#[derive(Clone, Debug, PartialEq, Eq)]
enum OtherDecision {
    /// Intentional Home <-> Outside zone crossing: apply once (and bypass anti-fight backoff).
    ZoneTransition { items: Vec<Item>, reason: &'static str },
    /// Steady-state lock enforcement (Full Lock, Slot Locks, or `lead_locks` when Auto-Switch is off).
    Enforce { items: Vec<Item>, reason: &'static str },
}

impl LockState {
    /// Zero-allocation helper that returns whether `who` has a non-empty `kind` preset and only
    /// clones/refreshes slot maps if any piece is still unclassified or the catalog grew.
    fn refresh_preset_slots_for(&mut self, who: Character, kind: PresetKind) -> bool {
        let key = who.key();
        let slice: &[Item] = self
            .presets
            .get(&key)
            .map(|set| set[kind as usize].as_slice())
            .unwrap_or(&[]);
        if slice.is_empty() {
            return false;
        }
        let all_known = slice
            .iter()
            .all(|i| self.piece_slots.contains_key(&i.hash) || self.known_non_clothing.contains(&i.hash));
        let catalog_unchanged = {
            let c = self.core.borrow();
            c.catalog.len() == self.classified && c.catalog.sports_len() == self.sports_synced
        };
        if !all_known || !catalog_unchanged {
            let owned = slice.to_vec();
            self.refresh_live_piece_slots_for(&owned);
        }
        true
    }

    /// Zero-allocation helper to refresh slot classification for `who`'s active locked items.
    fn refresh_active_locked_slots(&mut self, who: Character) {
        let key = who.key();
        let slice: &[Item] = self
            .home_only_sessions
            .get(&key)
            .map(|s| s.home_items.as_slice())
            .unwrap_or(self.locked_items.as_slice());
        if slice.is_empty() {
            return;
        }
        let all_known = slice
            .iter()
            .all(|i| self.piece_slots.contains_key(&i.hash) || self.known_non_clothing.contains(&i.hash));
        let catalog_unchanged = {
            let c = self.core.borrow();
            c.catalog.len() == self.classified && c.catalog.sports_len() == self.sports_synced
        };
        if !all_known || !catalog_unchanged {
            let owned = slice.to_vec();
            self.refresh_live_piece_slots_for(&owned);
        }
    }

    fn group_quick_gear(&self, items: &[Item]) -> BTreeMap<u8, Vec<Item>> {
        let mut by_group: BTreeMap<u8, Vec<Item>> = BTreeMap::new();
        for &item in items {
            if let Some(&group) = self.quick_gear_pieces.get(&item.hash) {
                by_group.entry(group as u8).or_default().push(item);
            }
        }
        for list in by_group.values_mut() {
            list.sort_unstable_by_key(|i| (i.hash, i.variant));
            list.dedup();
        }
        by_group
    }

    /// Updates the player quick-gear baseline without marking anything as newly equipped (used
    /// during post-apply cooldown so Outfit Lock's own preset/restore swaps aren't misread as
    /// manual quick-equip actions).
    fn rebase_player_quick_gear(&mut self, model: Model, cur_items: &[Item]) {
        let live = self.group_quick_gear(cur_items);
        let live_mask: u8 = live.keys().copied().fold(0u8, |acc, bit| acc | bit);
        if self.player_quick_gear_model != Some(model) {
            self.player_quick_gear_model = Some(model);
            self.player_equipped_quick_gear = 0;
            self.player_quick_gear_grace_until = [0; 3];
        } else {
            self.player_equipped_quick_gear &= live_mask;
        }
        self.player_last_quick_gear = live;
    }

    /// Records which quick-equip gear groups (hat / glasses / mask) the active protagonist has
    /// equipped during gameplay and is still wearing (plus a short `QUICK_GEAR_UNEQUIP_GRACE_MS`
    /// grace window on unequip so GTA VI finishes the companion's unequip animation without
    /// `tick_other` triggering a redundant ped rebuild).
    fn observe_player_quick_gear(&mut self, model: Model, cur_items: &[Item], now_ms: u64) {
        let live = self.group_quick_gear(cur_items);
        if self.player_quick_gear_model != Some(model) {
            self.player_quick_gear_model = Some(model);
            self.player_last_quick_gear = live;
            self.player_equipped_quick_gear = 0;
            self.player_quick_gear_grace_until = [0; 3];
            return;
        }
        let prev_mask: u8 = self.player_last_quick_gear.keys().copied().fold(0u8, |acc, bit| acc | bit);
        let live_mask: u8 = live.keys().copied().fold(0u8, |acc, bit| acc | bit);
        let removed_mask = (self.player_equipped_quick_gear | prev_mask) & !live_mask;
        for (idx, group) in [QuickGearGroup::Hat, QuickGearGroup::Glasses, QuickGearGroup::Mask]
            .into_iter()
            .enumerate()
        {
            let bit = group as u8;
            if (removed_mask & bit) != 0 {
                self.player_quick_gear_grace_until[idx] = now_ms.saturating_add(QUICK_GEAR_UNEQUIP_GRACE_MS);
            } else if (live_mask & bit) != 0 {
                self.player_quick_gear_grace_until[idx] = 0;
            }
        }
        self.player_equipped_quick_gear &= live_mask;
        for (&bit, live_items) in &live {
            if self.player_last_quick_gear.get(&bit) != Some(live_items) {
                self.player_equipped_quick_gear |= bit;
            }
        }
        self.player_last_quick_gear = live;
    }

    fn active_player_quick_gear_mask(&self) -> u8 {
        let now_ms = self.core.borrow().now;
        let mut mask = self.player_equipped_quick_gear;
        for (idx, group) in [QuickGearGroup::Hat, QuickGearGroup::Glasses, QuickGearGroup::Mask]
            .into_iter()
            .enumerate()
        {
            let until = self.player_quick_gear_grace_until[idx];
            if until != 0 && now_ms < until {
                mask |= group as u8;
            }
        }
        mask
    }

    /// Keeps any quick-equip hat / glasses / mask currently worn by the companion protagonist when
    /// the active player equipped that same gear group (or just unequipped it within the grace
    /// window so GTA VI finishes the companion's native unequip animation cleanly). Also preserves
    /// the companion's live `Slot::Hair` (hair-tuck / beard-trim) while a Hat or Mask is active so
    /// `tick_other` never triggers a redundant full ped rebuild hitch!
    fn preserve_companion_quick_gear(&self, cur: &[Item], target: &mut Vec<Item>) {
        let active_mask = self.active_player_quick_gear_mask();
        if active_mask == 0 || self.quick_gear_pieces.is_empty() {
            return;
        }
        let cur_groups = self.group_quick_gear(cur);
        let mut preserved_head_gear = false;
        for bit in [QuickGearGroup::Hat as u8, QuickGearGroup::Glasses as u8, QuickGearGroup::Mask as u8] {
            if (active_mask & bit) == 0 {
                continue;
            }
            let Some(live_items) = cur_groups.get(&bit).filter(|v| !v.is_empty()) else {
                continue;
            };
            target.retain(|i| self.quick_gear_pieces.get(&i.hash).map(|&g| g as u8) != Some(bit));
            target.extend(live_items.iter().copied());
            if bit == (QuickGearGroup::Hat as u8) || bit == (QuickGearGroup::Mask as u8) {
                preserved_head_gear = true;
            }
        }
        if preserved_head_gear {
            target.retain(|i| self.piece_slots.get(&i.hash) != Some(&Slot::Hair));
            target.extend(
                cur.iter()
                    .copied()
                    .filter(|i| self.piece_slots.get(&i.hash) == Some(&Slot::Hair)),
            );
        }
    }

    /// Decides whether the other protagonist `who` should switch outfits for a Home <-> Outside
    /// zone transition or be enforced under the active lock mode.
    ///
    /// Mirrors the main protagonist's semantics:
    /// - When `auto_home_outside` is ON and neither `full_lock` nor any `slot_locks` is active,
    ///   only zone crossings (`prev_home != now_home`) dress the companion — steady-state ticks
    ///   leave them alone (so hats/glasses/masks and native outfits stay untouched).
    /// - In `HomeOnly` mode outside Home and `OutsideOnly` mode inside Home, never falls through
    ///   to stale `lead_locks`.
    fn other_lead_decision_with_signals(
        &mut self,
        who: Character,
        cur: &[Item],
        pos: Option<Vec3>,
        doorway_swap: bool,
        exited_shower_or_towel: bool,
    ) -> Option<OtherDecision> {
        let has_lock = self.full_lock || self.slot_locks.iter().any(|&b| b);
        if self.auto_home_outside && !self.homes.is_empty() {
            if let Some(p) = pos {
                let key = who.key();
                let margin = self.home_exit_margin();
                let z_tol = self.home_z_tolerance;
                let z_margin = self.home_z_exit_margin();
                let inside = self
                    .homes
                    .iter()
                    .any(|h| h.contains_3d(p, h.effective_z_tolerance(z_tol)));
                let outside = self
                    .homes
                    .iter()
                    .all(|h| h.left_3d(p, margin, h.effective_z_tolerance(z_tol), z_margin));
                let prev_home = self.other_in_home.get(&key).copied();
                let now_home = if inside {
                    Some(true)
                } else if outside || (prev_home == Some(true) && doorway_swap) {
                    Some(false)
                } else {
                    prev_home
                };
                let transitioned = now_home.is_some() && now_home != prev_home;
                let now_ms = self.core.borrow().now;
                let in_switch_grace = now_ms < self.other_switch_grace_until;
                if let Some(h) = now_home {
                    self.other_in_home.insert(key.clone(), h);
                    if h {
                        self.other_home_exit_guard_until.remove(&key);
                    } else if prev_home == Some(true) {
                        self.other_home_exit_guard_until
                            .insert(key.clone(), now_ms.saturating_add(HOME_EXIT_GUARD_MS));
                    }
                }
                return match (self.home_switch_mode, now_home) {
                    (HomeSwitchMode::Both, Some(home)) => {
                        let kind = if home { PresetKind::Home } else { PresetKind::Outside };
                        let preset = self.preset(who, kind);
                        let naked_home_reset = home
                            && !preset.is_empty()
                            && self.is_minimal_outfit(&preset)
                            && !self.is_minimal_outfit(cur);
                        let chosen = if !preset.is_empty() {
                            Some((preset, kind.name()))
                        } else {
                            self.lead_locks
                                .get(&key)
                                .filter(|i| !i.is_empty())
                                .map(|i| (i.clone(), "locked outfit"))
                        };
                        match chosen {
                            Some((items, reason))
                                if transitioned
                                    || exited_shower_or_towel
                                    || (home && (in_switch_grace || naked_home_reset)) =>
                            {
                                Some(OtherDecision::ZoneTransition { items, reason })
                            }
                            Some((items, reason)) if has_lock => Some(OtherDecision::Enforce { items, reason }),
                            _ => None,
                        }
                    }
                    (HomeSwitchMode::HomeOnly, Some(true)) => {
                        let items = self.preset(who, PresetKind::Home);
                        if items.is_empty() {
                            return None;
                        }
                        let naked_home_reset = self.is_minimal_outfit(&items) && !self.is_minimal_outfit(cur);
                        let entered = !self.home_only_sessions.contains_key(&key);
                        if entered {
                            let pre = if !cur.is_empty() {
                                cur.to_vec()
                            } else {
                                self.lead_locks.get(&key).cloned().unwrap_or_default()
                            };
                            self.home_only_sessions.insert(
                                key,
                                HomeOnlySession {
                                    home_items: items.clone(),
                                    pre_home_items: pre,
                                },
                            );
                        }
                        if entered || transitioned || exited_shower_or_towel || in_switch_grace || naked_home_reset {
                            Some(OtherDecision::ZoneTransition {
                                items,
                                reason: PresetKind::Home.name(),
                            })
                        } else if has_lock {
                            Some(OtherDecision::Enforce {
                                items,
                                reason: PresetKind::Home.name(),
                            })
                        } else {
                            None
                        }
                    }
                    (HomeSwitchMode::HomeOnly, Some(false)) => {
                        if let Some(sess) = self.home_only_sessions.remove(&key) {
                            if !sess.pre_home_items.is_empty() {
                                return Some(OtherDecision::ZoneTransition {
                                    items: sess.pre_home_items,
                                    reason: "previous outfit",
                                });
                            }
                        }
                        None
                    }
                    (HomeSwitchMode::OutsideOnly, Some(false)) => {
                        let items = self.preset(who, PresetKind::Outside);
                        if items.is_empty() {
                            return None;
                        }
                        if transitioned || exited_shower_or_towel {
                            Some(OtherDecision::ZoneTransition {
                                items,
                                reason: PresetKind::Outside.name(),
                            })
                        } else if has_lock {
                            Some(OtherDecision::Enforce {
                                items,
                                reason: PresetKind::Outside.name(),
                            })
                        } else {
                            None
                        }
                    }
                    (HomeSwitchMode::OutsideOnly, Some(true)) => None,
                    (_, None) => None,
                };
            }
        }
        self.lead_locks
            .get(&who.key())
            .filter(|i| !i.is_empty())
            .map(|i| {
                if exited_shower_or_towel {
                    OtherDecision::ZoneTransition {
                        items: i.clone(),
                        reason: "locked outfit",
                    }
                } else {
                    OtherDecision::Enforce {
                        items: i.clone(),
                        reason: "locked outfit",
                    }
                }
            })
    }

    #[cfg(test)]
    fn other_lead_decision_with_doorway(
        &mut self,
        who: Character,
        cur: &[Item],
        pos: Option<Vec3>,
        doorway_swap: bool,
    ) -> Option<OtherDecision> {
        self.other_lead_decision_with_signals(who, cur, pos, doorway_swap, false)
    }

    /// What the other protagonist `who` should wear at `pos` (test helper wrapping
    /// [`Self::other_lead_decision`]).
    #[cfg(test)]
    fn other_lead_outfit(&mut self, who: Character, cur: &[Item], pos: Option<Vec3>) -> Option<(Vec<Item>, &'static str)> {
        match self.other_lead_decision(who, cur, pos)? {
            OtherDecision::ZoneTransition { items, reason } | OtherDecision::Enforce { items, reason } => Some((items, reason)),
        }
    }

    /// The outfit to put on the other protagonist who wears `cur` (sorted), under the same rules
    /// as the player's lock (Clothing Only, slot locks, body hair and piercings kept, and
    /// player-synced quick-equip hats/glasses/masks preserved); `None` when nothing needs changing.
    fn other_lead_target(&self, model: Model, cur: &[Item], wanted: &[Item]) -> Option<Vec<Item>> {
        let slot_mode = !self.full_lock && self.slot_locks.iter().any(|&b| b);
        let base = if slot_mode {
            match merge_locked_slots(cur, wanted, &self.piece_slots, &self.slot_locks, self.clothing_only) {
                Some((merged, _)) => merged,
                None => cur.to_vec(),
            }
        } else if self.clothing_only_active() {
            merge_clothing_only(cur, wanted, &self.piece_slots).0
        } else {
            wanted.to_vec()
        };
        let memory = self.kept.memory_for(model);
        let mut target = keep_live_kinds(cur, &base, &self.kept_kinds, &memory);
        if !slot_mode {
            self.preserve_companion_quick_gear(cur, &mut target);
        }
        self.ensure_anchor_accessory(model, cur, &mut target);
        self.core.borrow().holds.filter(model.hash(), &mut target);
        target.sort_unstable_by_key(|i| (i.hash, i.variant));
        target.dedup();
        (target != cur).then_some(target)
    }

    /// Evaluates one companion-protagonist watcher decision for `other_who` (`other_model`) at
    /// `(other_interior, pos)` with live `cur` items and optional workout `activity`.
    /// Returns `Some((target, reason, intentional_transition))` when the companion should be dressed.
    /// Pure (no game calls) so simultaneous Jason + Lucia gym/Home transitions are unit-tested.
    #[cfg(test)]
    fn evaluate_other_lead(
        &mut self,
        other_who: Character,
        other_model: Model,
        cur: &[Item],
        other_interior: Option<u64>,
        pos: Option<Vec3>,
        workout_activity: bool,
    ) -> Option<(Vec<Item>, &'static str, bool)> {
        self.evaluate_other_lead_with_special(
            other_who,
            other_model,
            cur,
            other_interior,
            pos,
            workout_activity,
            SpecialEvents::default(),
        )
    }

    #[cfg(test)]
    fn evaluate_other_lead_with_special(
        &mut self,
        other_who: Character,
        other_model: Model,
        cur: &[Item],
        other_interior: Option<u64>,
        pos: Option<Vec3>,
        workout_activity: bool,
        live_special: SpecialEvents,
    ) -> Option<(Vec<Item>, &'static str, bool)> {
        let prev = self.other.last_items.clone();
        self.evaluate_other_lead_full(
            other_who,
            other_model,
            &prev,
            cur,
            other_interior,
            pos,
            workout_activity,
            false,
            false,
            false,
            false,
            live_special,
        )
    }

    #[cfg(test)]
    fn other_lead_decision(&mut self, who: Character, cur: &[Item], pos: Option<Vec3>) -> Option<OtherDecision> {
        self.other_lead_decision_with_signals(who, cur, pos, false, false)
    }

    /// Evaluates ONLY the companion's Sleepwear state machine (shared by `evaluate_other_lead_full`
    /// and `tick_other_sleep_cutscene`).
    #[allow(clippy::too_many_arguments)]
    fn evaluate_other_sleep_only(
        &mut self,
        other_who: Character,
        other_model: Model,
        prev_other: &[Item],
        cur: &[Item],
        other_interior: Option<u64>,
        pos: Option<Vec3>,
        sleep_activity: bool,
        active_scenes_sleep: bool,
        exited_shower_or_towel: bool,
        live_special: SpecialEvents,
    ) -> Option<Option<(Vec<Item>, &'static str, bool)>> {
        let has_other_sleepwear = self.refresh_preset_slots_for(other_who, PresetKind::Sleepwear);
        if !((self.auto_sleepwear && has_other_sleepwear) || self.has_sleep_session(other_who)) {
            return None;
        }
        let other_key = other_who.key();
        let sleep_preset = self.preset(other_who, PresetKind::Sleepwear);
        let shares_sleep = self.companion_shares_player_sleep(other_interior, pos);
        let other_inside_home =
            pos.is_some_and(|p| self.home_at(p).is_some()) || self.other_in_home.get(&other_key) == Some(&true);
        let shared_time_skip = shares_sleep && self.player_sleep_time_skip_recent();
        let effective_sleep_activity = sleep_activity
            || (active_scenes_sleep && (other_inside_home || shares_sleep))
            || (shares_sleep && self.player_has_active_sleep_session());

        let home_preset = self.preset(other_who, PresetKind::Home);
        let already_matches_home = !home_preset.is_empty()
            && (cur == home_preset.as_slice()
                || (!self.piece_slots.is_empty()
                    && diff_clothing_only(cur, &home_preset, &self.piece_slots).is_none()));
        let already_matches_sleep = !sleep_preset.is_empty()
            && (cur == sleep_preset.as_slice()
                || (!self.piece_slots.is_empty()
                    && diff_clothing_only(cur, &sleep_preset, &self.piece_slots).is_none()));
        let wearing_game_morning_at_home = !already_matches_sleep
            && !already_matches_home
            && self.is_wearing_morning_attire(cur)
            && (other_inside_home || shares_sleep || exited_shower_or_towel);
        let morning_attire_swap =
            self.is_game_sleep_outfit_swap(prev_other, cur, &sleep_preset) || wearing_game_morning_at_home;

        let sleep_signals = SleepSignals {
            activity: effective_sleep_activity,
            time_skip: shared_time_skip,
            wearing_game_sleepwear: live_special.sleep,
            morning_attire_swap,
            pos,
            live_special,
        };
        match self.evaluate_sleep(other_who, other_model, cur, sleep_signals) {
            SleepAction::EquipSleepwear { items, .. } => {
                Some((items != cur).then_some((items, PresetKind::Sleepwear.name(), true)))
            }
            SleepAction::EnforceSleepwear { items } => {
                Some((items != cur).then_some((items, PresetKind::Sleepwear.name(), false)))
            }
            SleepAction::Restore {
                items,
                reason,
                update_home_zone,
            } => {
                if let Some(now_home) = update_home_zone {
                    let was_home = self.other_in_home.get(&other_key) == Some(&true);
                    self.other_in_home.insert(other_key.clone(), now_home);
                    if was_home && !now_home {
                        let now_ms = self.core.borrow().now;
                        self.other_home_exit_guard_until
                            .insert(other_key, now_ms.saturating_add(HOME_EXIT_GUARD_MS));
                    } else if now_home {
                        self.other_home_exit_guard_until.remove(&other_key);
                    }
                }
                Some((items != cur).then_some((items, reason, true)))
            }
            SleepAction::None => {
                if self.has_sleep_session(other_who) {
                    Some(None)
                } else {
                    None
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn evaluate_other_lead_full(
        &mut self,
        other_who: Character,
        other_model: Model,
        prev_other: &[Item],
        cur: &[Item],
        other_interior: Option<u64>,
        pos: Option<Vec3>,
        workout_activity: bool,
        sleep_activity: bool,
        active_scenes_sleep: bool,
        doorway_swap: bool,
        towel_drop_intercepted: bool,
        live_special: SpecialEvents,
    ) -> Option<(Vec<Item>, &'static str, bool)> {
        self.refresh_live_piece_slots_for(cur);
        let LockState { kept, kept_kinds, .. } = self;
        kept.observe(other_model, cur, kept_kinds);
        self.observe_anchor_accessory(other_model, cur);

        let other_key = other_who.key();
        let cur_special = self.detect_special_events(cur, live_special);
        let prev_was_shower_or_towel = self.other_in_shower_or_towel.get(&other_key).copied().unwrap_or(false)
            || (!prev_other.is_empty() && {
                let ps = self.detect_special_events(prev_other, SpecialEvents::default());
                ps.shower || ps.towel
            });
        let exited_shower_or_towel =
            towel_drop_intercepted || (prev_was_shower_or_towel && !cur_special.shower && !cur_special.towel);
        if !towel_drop_intercepted && (cur_special.shower || cur_special.towel) {
            self.other_in_shower_or_towel.insert(other_key.clone(), true);
        } else {
            self.other_in_shower_or_towel.remove(&other_key);
        }

        // 1. Dual-protagonist Gym / Workout Auto-Switch (works whenever `auto_workout` is ON and
        //    the other protagonist has a saved Workout preset, even if `other_lead` is OFF!).
        let has_other_workout = self.refresh_preset_slots_for(other_who, PresetKind::Workout);
        if (self.auto_workout && has_other_workout) || self.has_workout_session(other_who) {
            let in_gym_zone = self.in_gym_zone_for(other_who, other_interior, pos)
                || self.companion_shares_player_gym(other_interior, pos);
            let effective_activity = workout_activity || self.companion_shares_player_workout(other_interior, pos);
            let signals = WorkoutSignals {
                activity: effective_activity,
                interior_hash: other_interior,
                in_gym_zone,
                pos,
                live_special,
            };
            match self.evaluate_workout_with_cadence(
                other_who,
                other_model,
                cur,
                signals,
                OTHER_WORKOUT_ENTER_TICKS,
                OTHER_WORKOUT_EXIT_TICKS,
            ) {
                WorkoutAction::EquipWorkout { items, .. } => {
                    return (items != cur).then_some((items, PresetKind::Workout.name(), true));
                }
                WorkoutAction::EnforceWorkout { items } => {
                    return (items != cur).then_some((items, PresetKind::Workout.name(), false));
                }
                WorkoutAction::Restore {
                    items,
                    reason,
                    update_home_zone,
                } => {
                    if let Some(now_home) = update_home_zone {
                        self.other_in_home.insert(other_who.key(), now_home);
                    }
                    return (items != cur).then_some((items, reason, true));
                }
                WorkoutAction::None => {
                    // While `other_who` is in an active workout session, pause Home/Outside and
                    // normal lead-lock overrides so they don't strip their Workout preset!
                    if self.has_workout_session(other_who) {
                        return None;
                    }
                }
            }
        }

        // 1b. Dual-protagonist Sleepwear Auto-Switch (works whenever `auto_sleepwear` is ON and
        //     the other protagonist has a saved Sleepwear preset, even if `other_lead` is OFF!).
        if let Some(res) = self.evaluate_other_sleep_only(
            other_who,
            other_model,
            prev_other,
            cur,
            other_interior,
            pos,
            sleep_activity,
            active_scenes_sleep,
            exited_shower_or_towel,
            live_special,
        ) {
            return res;
        }

        // 2. General "Also Apply to the Other Protagonist" (Home/Outside + lead_locks).
        if !self.other_lead {
            return None;
        }
        let effective_doorway = doorway_swap || towel_drop_intercepted;
        let special_blocks = |st: &Self| -> bool {
            let mut ev = st.detect_special_events(cur, live_special);
            if exited_shower_or_towel {
                // Stepping out of the shower: GTA VI often auto-dresses the uncontrolled companion
                // into nighttime/sleepwear clothes; do NOT let `Allow Sleep` or a dropped towel
                // suppress their Home/Locked outfit!
                ev.towel = false;
                ev.sleep = false;
            }
            st.allows_special(ev)
        };
        match self.other_lead_decision_with_signals(
            other_who,
            cur,
            pos,
            effective_doorway,
            exited_shower_or_towel,
        )? {
            OtherDecision::ZoneTransition { items, reason } => {
                self.refresh_live_piece_slots_for(&items);
                if special_blocks(self) {
                    return None;
                }
                let mut target = self.merge_workout_target(other_model, cur, &items);
                target.sort_unstable_by_key(|i| (i.hash, i.variant));
                target.dedup();
                (target != cur).then_some((target, reason, true))
            }
            OtherDecision::Enforce { items, reason } => {
                self.refresh_live_piece_slots_for(&items);
                if special_blocks(self) {
                    return None;
                }
                let target = self.other_lead_target(other_model, cur, &items)?;
                Some((target, reason, false))
            }
        }
    }
}

/// Companion-protagonist Sleepwear tick during safehouse bed / morning wake-up cutscenes: keeps
/// `GUARD_COMPANION_FLAGS` armed with `GUARD_FLAG_SLEEP_WATCH` (+ `GUARD_FLAG_STRICT` during an
/// active sleep session) and applies/enforces the companion's Sleepwear preset smoothly through
/// wake-up without touching unrelated story cutscenes.
pub fn tick_other_sleep_cutscene(g: &Game<'_>, app: &App, player_model: Model, active_scenes: &[u32]) -> bool {
    let state = &app.lock;
    let now = g.now_ms();
    let (other_who, other_model) = {
        let mut st = state.borrow_mut();
        if !st.enabled || (!st.auto_sleepwear_watching() && st.sleep_sessions.is_empty()) {
            return false;
        }
        let urgent = shared::peek_intercepted_companion_event();
        if !urgent && now.saturating_sub(st.other.last_scan_ms) < OTHER_SCAN_MS {
            return false;
        }
        st.other.last_scan_ms = now;
        match other_lead_of(Character::of(player_model)) {
            Some(o) => o,
            None => return false,
        }
    };
    let me_addr = g.player().map(|p| p.entity().address()).unwrap_or(0);
    let found: Vec<Ped<'_>> = g
        .peds()
        .into_iter()
        .filter(|p| p.entity().address() != me_addr && p.is_alive() && p.model().ok() == Some(other_model))
        .collect();
    let ped = match found.as_slice() {
        [p] => p,
        _ => return false,
    };
    let addr = ped.entity().address();
    let Ok(handle) = ped.entity().handle() else { return false };
    let Some(cur) = shared::read_ped_items_cached(g, &app.core, ped, other_model, false) else {
        return false;
    };
    let pos = ped.position().ok();
    let other_interior = ped
        .entity()
        .interior()
        .ok()
        .flatten()
        .and_then(shared::interior_info)
        .map(|(_, h)| h);
    let active_scenes_sleep = !active_scenes.is_empty()
        && state
            .borrow_mut()
            .special_activity_from_hashes(active_scenes.iter().copied())
            .1;
    let (_, _, other_wearing_sleep) = cached_ped_wearing_flags(state, ped, &cur, false);
    let sleep_activity = shared::take_intercepted_companion_sleep();
    let companion_towel_drop = shared::take_intercepted_companion_towel_drop();
    let mut other_live_special = collect_live_special_events(g, state, ped, &cur, false, &[], false);
    other_live_special.sleep |= other_wearing_sleep;
    let (target, reason) = {
        let mut st = state.borrow_mut();
        let prev_other = st.other.last_items.clone();
        st.other.last_items = cur.clone();
        st.refresh_live_piece_slots_for(&cur);
        let LockState { kept, kept_kinds, .. } = &mut *st;
        kept.observe(other_model, &cur, kept_kinds);
        st.observe_anchor_accessory(other_model, &cur);
        let evaluated = st
            .evaluate_other_sleep_only(
                other_who,
                other_model,
                &prev_other,
                &cur,
                other_interior,
                pos,
                sleep_activity,
                active_scenes_sleep,
                companion_towel_drop,
                other_live_special,
            )
            .flatten();
        let mut flags = 0u8;
        if st.enabled && st.auto_sleepwear && !st.preset(other_who, PresetKind::Sleepwear).is_empty() {
            flags |= shared::GUARD_FLAG_SLEEP_WATCH;
        }
        if st.enabled && st.has_sleep_session(other_who) {
            flags |= shared::GUARD_FLAG_STRICT;
        }
        shared::update_apply_guard_companion(addr, flags, &cur);
        let Some((target, reason, _intentional)) = evaluated else {
            return false;
        };
        st.other.last_apply_ms = Some(now);
        st.core.borrow_mut().set_keep(Keeper::Other, &target);
        st.other.last_items = target.clone();
        (target, reason)
    };
    viper::log!(
        "outfit-lock: dressing {} in their {reason} during wake/sleep cutscene ({} items, was {})",
        other_who.name(),
        target.len(),
        cur.len()
    );
    shared::apply_to(
        g,
        &app.core,
        Some(handle),
        target,
        reason,
        alloc::boxed::Box::new(move |_g, res| {
            if let Err(e) = res {
                viper::log!("outfit-lock: dressing {} failed: {e:?}", other_who.name());
            }
        }),
    )
    .is_ok()
}

/// "Also Apply to the Other Protagonist" & Dual-Protagonist Gym/Sleep Auto-Switch: finds the
/// protagonist the player isn't playing (one ped of that model in the world) and keeps them in
/// their Workout/Sleepwear presets (and in their Home/Outside/locked outfit when `other_lead` is
/// on). The caller checked that nothing is being applied and no cutscene plays. Returns whether it
/// started dressing.
pub fn tick_other(g: &Game<'_>, app: &App, player_model: Model, active_scenes: &[u32]) -> bool {
    let state = &app.lock;
    let now = g.now_ms();
    let (other_who, other_model) = {
        let mut st = state.borrow_mut();
        let urgent = shared::peek_intercepted_companion_event();
        if !st.watches_other() || (!urgent && now.saturating_sub(st.other.last_scan_ms) < OTHER_SCAN_MS) {
            return false;
        }
        st.other.last_scan_ms = now;
        match other_lead_of(Character::of(player_model)) {
            Some(o) => o,
            None => {
                shared::update_apply_guard_companion(0, 0, &[]);
                return false;
            }
        }
    };
    let me_addr = g.player().map(|p| p.entity().address()).unwrap_or(0);
    let found: Vec<Ped<'_>> = g
        .peds()
        .into_iter()
        .filter(|p| p.entity().address() != me_addr && p.is_alive() && p.model().ok() == Some(other_model))
        .collect();
    // One ped of the other lead's model: that's them. Several (multiplayer puppets, a mod's
    // copies) can't be told apart, so none is touched.
    let ped = match found.as_slice() {
        [p] => p,
        _ => {
            shared::update_apply_guard_companion(0, 0, &[]);
            let mut st = state.borrow_mut();
            if st.other.seen.take().is_some() {
                viper::log!("outfit-lock: {} left the world ({} peds of that model)", other_who.name(), found.len());
            }
            return false;
        }
    };
    let addr = ped.entity().address();
    let Ok(handle) = ped.entity().handle() else { return false };
    let Some(cur) = shared::read_ped_items_cached(g, &app.core, ped, other_model, false) else {
        return false;
    };
    let pos = ped.position().ok();
    let other_interior = ped
        .entity()
        .interior()
        .ok()
        .flatten()
        .and_then(shared::interior_info)
        .map(|(_, h)| h);
    let active_scenes_workout = !active_scenes.is_empty() && state.borrow_mut().any_workout_hash(active_scenes.iter().copied());
    let active_scenes_sleep = !active_scenes.is_empty()
        && state
            .borrow_mut()
            .special_activity_from_hashes(active_scenes.iter().copied())
            .1;
    let (other_wearing_workout, _, other_wearing_sleep) = cached_ped_wearing_flags(state, ped, &cur, false);
    let workout_activity = other_wearing_workout
        || shared::take_intercepted_companion_workout()
        || (active_scenes_workout && state.borrow().is_wearing_sports_outfit(&cur));
    let sleep_activity = shared::take_intercepted_companion_sleep();
    let companion_doorway = shared::take_intercepted_companion_home_doorway();
    let companion_towel_drop = shared::take_intercepted_companion_towel_drop();
    let mut other_live_special = collect_live_special_events(g, state, ped, &cur, false, &[], false);
    other_live_special.sleep |= other_wearing_sleep;
    let (target, reason) = {
        let mut st = state.borrow_mut();
        if st.other.seen != Some(addr) {
            st.other.seen = Some(addr);
            viper::log!(
                "outfit-lock: {} is in the world ({} items worn)",
                other_who.name(),
                cur.len()
            );
        }
        let prev_other = st.other.last_items.clone();
        if !prev_other.is_empty() && prev_other != cur {
            // Debounce background prewarm on companion outfit/accessory changes too, and avoid
            // firing synchronous `FlushFileBuffers` log writes on every mirrored hat/glasses toggle.
            st.last_outfit_change_ms = now;
        }
        st.other.last_items = cur.clone();
        let evaluated = st.evaluate_other_lead_full(
            other_who,
            other_model,
            &prev_other,
            &cur,
            other_interior,
            pos,
            workout_activity,
            sleep_activity,
            active_scenes_sleep,
            companion_doorway,
            companion_towel_drop,
            other_live_special,
        );
        shared::update_apply_guard_companion(addr, st.companion_guard_flags(other_who, &cur), &cur);
        let Some((target, reason, intentional)) = evaluated else {
            // Pre-warm the companion's Workout / Sleepwear / Home presets while idle so
            // Equipment-only, Sleepwear, and post-shower switches apply instantaneously too.
            if now.saturating_sub(st.last_prewarm_ms) >= PREWARM_INTERVAL_MS
                && now.saturating_sub(st.last_apply_ms) >= PREWARM_SETTLE_MS
                && now.saturating_sub(st.last_outfit_change_ms) >= PREWARM_SETTLE_MS
            {
                let other_key = other_who.key();
                let prepared_len = st.core.borrow().prepared_len();
                let kinds_to_warm: [Option<PresetKind>; 3] = [
                    st.auto_sleepwear.then_some(PresetKind::Sleepwear),
                    st.auto_workout.then_some(PresetKind::Workout),
                    (st.other_lead && st.auto_home_outside).then_some(PresetKind::Home),
                ];
                for kind in kinds_to_warm.into_iter().flatten() {
                    let preset = st.preset(other_who, kind);
                    if !preset.is_empty() && st.should_prewarm_slot(&other_key, kind as u8, prepared_len) {
                        let candidate = st.merge_workout_target(other_model, &cur, &preset);
                        if !candidate.is_empty() && candidate != cur && !st.core.borrow().has_prepared(&candidate) {
                            st.last_prewarm_ms = now;
                            drop(st);
                            if shared::prewarm(g, &app.core, candidate) {
                                state.borrow_mut().mark_prewarmed_slot(&other_key, kind as u8);
                            }
                            break;
                        } else if !candidate.is_empty() && st.core.borrow().has_prepared(&candidate) {
                            st.mark_prewarmed_slot(&other_key, kind as u8);
                        }
                    }
                }
            }
            return false;
        };
        if !intentional {
            if !st.other.may_apply(now) {
                return false;
            }
            if st.other.record(now) {
                viper::log!(
                    "outfit-lock: {}'s outfit keeps being changed (a mission?); leaving it for {} s",
                    other_who.name(),
                    OTHER_BACKOFF_MS / 1000
                );
                return false;
            }
        } else {
            st.other.last_apply_ms = Some(now);
        }
        st.core.borrow_mut().set_keep(Keeper::Other, &target);
        // The dressed outfit is the new baseline (no "changed" line for our own change).
        st.other.last_items = target.clone();
        (target, reason)
    };
    viper::log!(
        "outfit-lock: dressing {} in their {reason} ({} items, was {}; diff:{})",
        other_who.name(),
        target.len(),
        cur.len(),
        outfit_diff(&cur, &target)
    );
    let res = shared::apply_to(
        g,
        &app.core,
        Some(handle),
        target,
        reason,
        alloc::boxed::Box::new(move |_g, res| {
            if let Err(e) = res {
                viper::log!("outfit-lock: dressing {} failed: {e:?}", other_who.name());
            }
        }),
    );
    res.is_ok()
}

/// The rows of the Outfit Lock page (only the switch while the part is off).
pub fn rows(st: &LockState) -> Vec<Row> {
    let enabled = Row::toggle(TR.t("common.enabled"), st.enabled).description(TR.t("lock.enabled_desc"));
    if !st.enabled {
        return alloc::vec![enabled];
    }
    let full_label = TR.t(if st.clothing_only {
        "lock.full_clothing_only"
    } else {
        "lock.full_all_slots"
    });
    let full_desc = if st.has_snapshot() {
        if st.clothing_only {
            TR.n("lock.full_desc_clothing", st.locked_clothing_count() as u64, &[])
        } else {
            TR.n("lock.full_desc_all", st.locked_items.len() as u64, &[])
        }
    } else if st.clothing_only {
        TR.t("lock.full_desc_new_clothing")
    } else {
        TR.t("lock.full_desc_new_all")
    };
    let mut rows = Vec::with_capacity(24);
    rows.push(enabled);
    rows.push(Row::submenu(TR.t("lock.presets")).description(TR.t("lock.presets_desc")));
    rows.push(Row::toggle(full_label, st.full_lock).description(full_desc));
    rows.push(Row::toggle(TR.t("lock.clothing_only"), st.clothing_only).description(TR.t("lock.clothing_only_desc")));
    for slot in Slot::ALL {
        let slot_desc = TR.t(if slot == Slot::Hair && st.clothing_only {
            "lock.slot_desc_hair_paused"
        } else {
            "lock.slot_desc"
        });
        rows.push(Row::toggle(slot.label_tr(), st.slot_locks[slot as usize]).description(slot_desc));
    }
    rows.push(Row::toggle(TR.t("lock.allow_shower"), st.allow_shower).description(TR.t("lock.allow_shower_desc")));
    rows.push(Row::toggle(TR.t("lock.allow_towel"), st.allow_towel).description(TR.t("lock.allow_towel_desc")));
    rows.push(Row::toggle(TR.t("lock.allow_swim"), st.allow_swim).description(TR.t("lock.allow_swim_desc")));
    rows.push(Row::toggle(TR.t("lock.allow_sleep"), st.allow_sleep).description(TR.t("lock.allow_sleep_desc")));
    rows.push(Row::toggle(TR.t("lock.allow_cutscene"), st.allow_cutscenes).description(TR.t("lock.allow_cutscene_desc")));
    rows.push(Row::toggle(TR.t("lock.keep_anchor"), st.keep_anchor_accessory).description(TR.t("lock.keep_anchor_desc")));
    rows.push(Row::submenu(TR.t("lock.wardrobe_fix")).description(TR.t("lock.wardrobe_fix_desc")));
    rows.push(Row::toggle(TR.t("lock.other_lead"), st.other_lead).description(TR.t("lock.other_lead_desc")));
    rows.push(Row::toggle(TR.t("lock.clear_heat"), st.clear_heat_on_swap).description(TR.t("lock.clear_heat_desc")));
    rows.push(Row::action(TR.t("lock.resnapshot")).description(TR.t("lock.resnapshot_desc")));
    rows.push(Row::action(TR.t("lock.restore_now")).description(TR.t("lock.restore_now_desc")));
    rows.push(Row::toggle(TR.t("lock.notify"), st.notify_on_restore).description(TR.t("lock.notify_desc")));
    rows.push(Row::action(TR.t("lock.clear_all")).description(TR.t("lock.clear_all_desc")));
    rows
}

/// The rows of the presets page.
fn preset_rows(st: &LockState) -> Vec<Row> {
    let who = st.character.unwrap_or(Character::Jason);
    let fmt_cnt = |k: PresetKind| {
        let n = st.preset(who, k).len();
        if n == 0 {
            TR.t("lock.preset_not_saved")
        } else {
            TR.n("lock.preset_items", n as u64, &[])
        }
    };
    let name = who.name_tr();
    let equip_desc = TR.f(
        if st.clothing_only {
            "lock.equip_desc_clothing"
        } else {
            "lock.equip_desc_all"
        },
        &[("who", &name)],
    );
    let save_desc = TR.f("lock.save_desc", &[("who", &name)]);
    let mut rows = Vec::with_capacity(19);
    for kind in PresetKind::ALL {
        let preset = kind.name_tr();
        rows.push(
            Row::action(TR.f("lock.save_as", &[("preset", &preset)]))
                .detail(fmt_cnt(kind))
                .description(save_desc.clone()),
        );
        rows.push(
            Row::action(TR.f("lock.equip_lock", &[("preset", &preset)]))
                .detail(fmt_cnt(kind))
                .description(equip_desc.clone()),
        );
    }
    rows.push(Row::action(TR.t("lock.add_home")).description(TR.t("lock.add_home_desc")));
    rows.push(
        Row::submenu(TR.t("lock.homes"))
            .detail(homes_count(st))
            .description(TR.t("lock.homes_desc")),
    );
    rows.push(Row::toggle(TR.t("lock.auto_switch"), st.auto_home_outside).description(TR.t("lock.auto_switch_desc")));
    rows.push(
        Row::action(TR.t("lock.home_mode"))
            .detail(st.home_switch_mode.label_tr())
            .description(TR.t("lock.home_mode_desc")),
    );
    rows.push(
        Row::toggle(TR.t("lock.home_exit_buffer"), st.home_exit_buffer).description(TR.f(
            "lock.home_exit_buffer_desc",
            &[("margin", &metres(HOME_EXIT_MARGIN))],
        )),
    );
    rows.push(
        Row::action(TR.t("lock.home_z"))
            .detail(format_z_tolerance_label(st.home_z_tolerance))
            .description(TR.t("lock.home_z_desc")),
    );
    rows.push(Row::toggle(TR.t("lock.auto_workout"), st.auto_workout).description(TR.t("lock.auto_workout_desc")));
    rows.push(
        Row::action(TR.t("lock.workout_mode"))
            .detail(st.workout_mode.label_tr())
            .description(TR.t("lock.workout_mode_desc")),
    );
    rows.push(
        Row::action(TR.t("lock.mark_gym"))
            .detail(gyms_count(st))
            .description(TR.t("lock.mark_gym_desc")),
    );
    rows.push(Row::toggle(TR.t("lock.auto_sleepwear"), st.auto_sleepwear).description(TR.t("lock.auto_sleepwear_desc")));
    let legacy = st.legacy_count();
    if legacy > 0 {
        rows.push(
            Row::action(TR.f("lock.claim_legacy", &[("who", &who.title_tr())]))
                .detail(TR.n("lock.claim_legacy_left", legacy as u64, &[]))
                .description(TR.t("lock.claim_legacy_desc")),
        );
    }
    rows
}

/// "Saved: 2" / "None yet".
fn gyms_count(st: &LockState) -> String {
    if st.gyms.is_empty() {
        TR.t("lock.homes_none")
    } else {
        TR.f("lock.homes_count", &[("count", &format!("{}", st.gyms.len()))])
    }
}

/// "2 Homes" / "No Home yet".
fn homes_count(st: &LockState) -> String {
    if st.homes.is_empty() {
        TR.t("lock.homes_none")
    } else {
        TR.f("lock.homes_count", &[("count", &format!("{}", st.homes.len()))])
    }
}

fn metres(v: f32) -> String {
    format!("{v:.0}")
}

/// The Homes page: "Add Current Spot as a Home", "Home Exit Buffer", "Home Elevation", then each
/// Home with its radius and how far the player (at `pos`) is from it.
fn homes_rows(st: &LockState, pos: Option<Vec3>) -> Vec<Row> {
    let mut rows = Vec::with_capacity(st.homes.len() + 3);
    rows.push(
        Row::action(TR.t("lock.add_home"))
            .detail(homes_count(st))
            .description(TR.t("lock.add_home_desc")),
    );
    rows.push(
        Row::toggle(TR.t("lock.home_exit_buffer"), st.home_exit_buffer).description(TR.f(
            "lock.home_exit_buffer_desc",
            &[("margin", &metres(HOME_EXIT_MARGIN))],
        )),
    );
    rows.push(
        Row::action(TR.t("lock.home_z"))
            .detail(format_z_tolerance_label(st.home_z_tolerance))
            .description(TR.t("lock.home_z_desc")),
    );
    let here = pos.and_then(|p| st.home_at(p));
    let margin = st.home_exit_margin();
    for (i, h) in st.homes.iter().enumerate() {
        let n = format!("{}", i + 1);
        let detail = match pos {
            Some(_) if here == Some(i) => TR.f("lock.home_detail_here", &[("radius", &metres(h.radius))]),
            Some(p) => TR.f(
                "lock.home_detail_away",
                &[("radius", &metres(h.radius)), ("dist", &metres(h.dist(p)))],
            ),
            None => TR.f("lock.home_detail", &[("radius", &metres(h.radius))]),
        };
        rows.push(Row::submenu(TR.f("lock.home_n", &[("n", &n)])).detail(detail).description(TR.f(
            "lock.home_desc",
            &[
                ("x", &metres(h.pos.x)),
                ("y", &metres(h.pos.y)),
                ("z", &metres(h.pos.z)),
                ("radius", &metres(h.radius)),
                ("exit", &metres(h.radius + margin)),
            ],
        )));
    }
    rows
}

/// One Home's page: radius, per-home elevation (Z) bounds override, move here, remove.
fn home_rows(st: &LockState, pos: Option<Vec3>) -> Vec<Row> {
    let Some(h) = st.homes.get(st.editing_home) else {
        return Vec::new();
    };
    let radii: Vec<String> = HOME_RADII.iter().map(|&r| metres(r)).collect();
    let desc = if st.home_exit_buffer {
        TR.f(
            "lock.home_radius_desc",
            &[("radii", &radii.join(" / ")), ("margin", &metres(HOME_EXIT_MARGIN))],
        )
    } else {
        TR.f("lock.home_radius_desc_exact", &[("radii", &radii.join(" / "))])
    };
    let mut radius = Row::action(TR.f("lock.home_radius", &[("radius", &metres(h.radius))])).description(desc);
    if let Some(p) = pos {
        radius = radius.detail(TR.f("lock.home_dist", &[("dist", &metres(h.dist(p)))]));
    }
    let z_row = Row::action(TR.t("lock.home_z"))
        .detail(format_home_z_override_label(h.z_tolerance, st.home_z_tolerance))
        .description(TR.t("lock.home_z_override_desc"));
    alloc::vec![
        radius,
        z_row,
        Row::action(TR.t("lock.home_move")).description(TR.t("lock.home_move_desc")),
        Row::action(TR.t("lock.home_remove")).description(TR.t("lock.home_remove_desc")),
    ]
}

/// The rows of the Wardrobe Save Fixer submenu.
fn wardrobe_fix_rows(st: &LockState) -> Vec<Row> {
    let status_detail = st
        .last_wardrobe_status_badge
        .clone()
        .unwrap_or_else(|| TR.t("lock.wardrobe_status_ready"));
    let status_desc = st
        .last_wardrobe_status_msg
        .clone()
        .unwrap_or_else(|| TR.t("lock.wardrobe_diagnose_desc"));
    let mut rows = alloc::vec![
        Row::action(TR.t("lock.wardrobe_diagnose")).description(TR.t("lock.wardrobe_diagnose_desc")),
        Row::action(TR.t("lock.wardrobe_fix_now")).description(TR.t("lock.wardrobe_fix_now_desc")),
        Row::toggle(TR.t("lock.auto_strip_anchor"), st.auto_strip_anchor_wardrobe)
            .description(TR.t("lock.auto_strip_anchor_desc")),
        Row::action(TR.t("lock.wardrobe_status"))
            .detail(status_detail)
            .description(status_desc),
    ];
    if crate::wardrobe_hold::body_loaded() {
        let hint = TR.t("lock.wardrobe_body");
        rows.push(Row::action(hint.clone()).description(hint));
    }
    rows
}

fn player_pos(g: &Game<'_>) -> Option<Vec3> {
    g.player().ok()?.position().ok()
}

/// The Outfit Lock page.
pub fn page(g: &Game<'_>, app: &App) -> Page {
    let _ = sync_character(g, &app.lock, None);
    Page::new(MAIN, TR.t("part.lock"), rows(&app.lock.borrow()))
}

/// Rebuilds the open Outfit Lock page, if one is open.
pub fn refresh(g: &Game<'_>, app: &App, menu: &mut Menu) {
    let id = menu.page_mut().map(|p| p.id);
    let rows = match id {
        Some(MAIN) => rows(&app.lock.borrow()),
        Some(PRESETS) => preset_rows(&app.lock.borrow()),
        Some(HOMES) => homes_rows(&app.lock.borrow(), player_pos(g)),
        Some(HOME) => home_rows(&app.lock.borrow(), player_pos(g)),
        Some(WARDROBE_FIX) => wardrobe_fix_rows(&app.lock.borrow()),
        _ => return,
    };
    if let Some(p) = menu.page_mut() {
        p.set_rows(rows);
    }
}

/// Runs a live Wardrobe Save diagnosis on the active player ped (Jason or Lucia).
/// Always returns a user-facing error message on failure so pressing Diagnose/Fix NEVER fails silently.
fn diagnose_live_player(
    g: &Game<'_>,
    state: &Rc<RefCell<LockState>>,
) -> core::result::Result<(Model, Vec<Item>, BTreeSet<u32>, usize, wardrobe_fix::Diagnosis), String> {
    let me = g.player().map_err(|_| TR.t("lock.wardrobe_err_read"))?;
    let model = me.model().map_err(|_| TR.t("lock.wardrobe_err_read"))?;
    let mh = model.hash();
    if !wardrobe_fix::WARDROBES.iter().any(|&(m, _)| m == mh) {
        return Err(TR.t("lock.wardrobe_only_protagonists"));
    }
    let outfit = Outfit::of(g, &me).map_err(|_| TR.t("lock.wardrobe_err_read"))?;
    let cur_items = sorted_items(g, outfit);
    outfit.release(g);
    let listed = wardrobe_fix::listed_wardrobe_items(mh);
    let owned = wardrobe_fix::owned_inventory_entries();
    let owned_count = owned.values().filter(|e| e.count > 0).count();
    if listed.is_empty() {
        viper::log!(
            "outfit-lock: wardrobe diagnose failed: CATALOG_TREE returned 0 listed items for model {:016X} (owned_entries={})",
            mh,
            owned.len()
        );
        return Err(TR.t("lock.wardrobe_db_unavailable"));
    }
    let diag = {
        let mut st = state.borrow_mut();
        st.refresh_piece_slots_for(&cur_items);
        let core_ref = st.core.borrow();
        let towel_pieces = &st.towel_pieces;
        wardrobe_fix::diagnose_outfit(
            &cur_items,
            |h| core_ref.catalog.kind(h),
            |h, k| wardrobe_fix::inspect_item_live(h, k, &listed, &owned, towel_pieces.contains(&h)),
        )
    };
    Ok((model, cur_items, listed, owned_count, diag))
}

/// Records the latest Wardrobe Fixer result inside `LockState`, refreshes the submenu so the user
/// gets immediate visible confirmation even inside GTA VI's `SHOP_MENU`, fires `g.notify`, and
/// queues a deferred toast if `SHOP_MENU` is currently open.
fn report_wardrobe_status(
    g: &Game<'_>,
    app: &App,
    menu: &mut Menu,
    badge: String,
    msg: String,
) {
    {
        let mut st = app.lock.borrow_mut();
        st.last_wardrobe_status_badge = Some(badge);
        st.last_wardrobe_status_msg = Some(msg.clone());
        if wardrobe_fix::is_shop_menu_active() {
            st.pending_post_wardrobe_toast = Some(msg.clone());
        }
    }
    refresh(g, app, menu);
    let _ = g.notify(&msg);
}

pub fn recheck(g: &Game<'_>, app: &App) {
    app.core.borrow_mut().holds.release_legacy(g);
    if app.core.borrow().holds.checks.iter().all(Option::is_none) { return; }
    let Ok(model) = g.player().and_then(|p| p.model()) else { return };
    let Some(sec) = app.core.borrow_mut().holds.due(model.hash(), g.now_ms()) else { return };
    let result = match diagnose_live_player(g, &app.lock) {
        Ok((_, _, _, _, d)) if d.is_clean() => format!("{sec}s: {}", format_diagnosis_summary(&d)),
        Ok((_, _, _, _, d)) if d.is_bare() => format!("{sec}s: bare"),
        Ok((_, _, _, _, d)) => {
            let hashes: Vec<_> = d.blocked.iter().map(|b| b.item.hash).collect();
            let names = shared::resolve_names(&hashes);
            let labels: Vec<_> = hashes.iter().map(|&h| {
                app.core.borrow().holds.label(model.hash(), h, names.get(&h).map_or("", |s| s.as_str()))
            }).collect();
            format!("{sec}s: {}", labels.join(", "))
        }
        Err(e) => format!("{sec}s: {e}"),
    };
    viper::log!("outfit-tools: wardrobe {result}");
    let mut st = app.lock.borrow_mut();
    st.last_wardrobe_status_badge = Some(result.clone());
    st.last_wardrobe_status_msg = Some(result);
}

fn format_diagnosis_summary(diag: &wardrobe_fix::Diagnosis) -> String {
    if diag.is_bare() {
        return TR.t("lock.wardrobe_diag_bare");
    }
    if diag.is_clean() {
        let mut msg = TR.n("lock.wardrobe_diag_ok", diag.valid_count as u64, &[]);
        if diag.inspected.iter().any(|i| i.wearable && !i.status.in_catalog && i.status.in_inventory) {
            msg.push_str(" ");
            msg.push_str(&TR.t("lock.wardrobe_info"));
        }
        return msg;
    }
    let mut parts: Vec<String> = Vec::new();
    let anchors = diag.mod_anchors();
    if anchors > 0 {
        parts.push(TR.n("lock.wardrobe_part_anchor", anchors as u64, &[]));
    }
    let unowned = diag.unowned_vanilla();
    if unowned > 0 {
        parts.push(TR.n("lock.wardrobe_part_unowned", unowned as u64, &[]));
    }
    let restricted = diag.restricted();
    if restricted > 0 {
        parts.push(TR.n("lock.wardrobe_part_restricted", restricted as u64, &[]));
    }
    TR.f(
        "lock.wardrobe_diag_blocked",
        &[
            ("count", &format!("{}", diag.blocked.len())),
            ("details", &parts.join(", ")),
        ],
    )
}

fn log_diagnosis_details(model: Model, listed_count: usize, owned_count: usize, diag: &wardrobe_fix::Diagnosis) {
    let who = Character::of(model).name();
    let hashes: Vec<u32> = diag.inspected.iter().map(|i| i.item.hash).collect();
    let names = shared::resolve_names(&hashes);
    viper::log!(
        "outfit-lock: wardrobe diagnose ({who}, {:016X}): clean={} bare={} wearables={} unchanged={} changes={} (anchors={}, unowned_vanilla={}, restricted={}) [catalog={}, owned={}]",
        model.hash(),
        diag.is_clean(),
        diag.is_bare(),
        diag.total_wearables,
        diag.valid_count,
        diag.blocked.len(),
        diag.mod_anchors(),
        diag.unowned_vanilla(),
        diag.restricted(),
        listed_count,
        owned_count,
    );
    for entry in &diag.inspected {
        let label = names
            .get(&entry.item.hash)
            .map(|s| s.as_str())
            .unwrap_or("unnamed");
        let verdict = if !entry.wearable {
            "skip-identity"
        } else {
            match entry.reason {
                None if !entry.status.in_catalog => "INFO:NotListed",
                None => "OK",
                Some(BlockReason::ModAnchor) => "CHECK:ModAnchor",
                Some(BlockReason::UnownedVanilla) => "CHECK:UnownedVanilla",
                Some(BlockReason::Restricted) => "CHECK:Restricted",
            }
        };
        let st = entry.status;
        let pk = entry.piece_kind.unwrap_or(0);
        let dk = st.item_db_kind.unwrap_or(0);
        let inv_style = st.inventory_style.unwrap_or(0);
        viper::log!(
            "  [{verdict}] {:08X}:{:08X} ({label}) pkind={pk:08X} dkind={dk:08X} db={} flags=0x{:X} cat={} inv={} cnt={} istyle={inv_style:08X} unl={} rest={}",
            entry.item.hash,
            entry.item.variant,
            u8::from(st.in_item_db),
            st.raw_flags,
            u8::from(st.in_catalog),
            u8::from(st.in_inventory),
            st.inventory_count,
            u8::from(st.unlocked),
            u8::from(st.restricted_activity),
        );
    }
}

/// Handles an event on an Outfit Lock page (the Enabled switch is handled by the caller).
pub fn event(g: &Game<'_>, app: &App, menu: &mut Menu, event: Event) -> Result<()> {
    match event {
        Event::Toggled {
            page: MAIN,
            row: ROW_FULL_LOCK,
            on,
        } => {
            if on {
                let count = {
                    let mut st = app.lock.borrow_mut();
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
                app.sync_watcher(g);
                let _ = g.notify(&TR.n("lock.full_locked", count as u64, &[]));
            } else {
                {
                    let mut st = app.lock.borrow_mut();
                    st.full_lock = false;
                    st.save(g);
                }
                app.sync_watcher(g);
                let _ = g.notify(&TR.t("lock.full_off"));
            }
            refresh(g, app, menu);
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_CLOTHING_ONLY,
            on,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.clothing_only = on;
                st.prewarmed_preset_keys.clear();
                if on {
                    let locked = st.locked_items.clone();
                    st.refresh_piece_slots_for(&locked);
                }
                st.save(g);
            }
            let _ = g.notify(&TR.t(if on {
                "lock.clothing_only_on"
            } else {
                "lock.clothing_only_off"
            }));
            refresh(g, app, menu);
        }
        Event::Toggled { page: MAIN, row, on } if (ROW_SLOT_BASE..ROW_SLOT_BASE + 7).contains(&row) => {
            let idx = row - ROW_SLOT_BASE;
            let slot = Slot::ALL[idx];
            let clothing_only = {
                let mut st = app.lock.borrow_mut();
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
            app.sync_watcher(g);
            let msg = if slot == Slot::Hair && on && clothing_only {
                TR.t("lock.hair_locked_paused")
            } else {
                TR.f(
                    if on { "lock.slot_locked" } else { "lock.slot_unlocked" },
                    &[("slot", &slot.short_tr())],
                )
            };
            let _ = g.notify(&msg);
            refresh(g, app, menu);
        }
        Event::Selected {
            page: MAIN,
            row: ROW_PRESETS_SUBMENU,
        } => {
            let who = sync_character(g, &app.lock, None).unwrap_or(Character::Jason);
            menu.push(Page::new(
                PRESETS,
                TR.f("lock.presets_title", &[("who", &who.title_tr())]),
                preset_rows(&app.lock.borrow()),
            ));
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_ALLOW_SHOWER,
            on,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.allow_shower = on;
                st.save(g);
                st.save_setting(g, SETTING_ALLOW_SHOWER, on);
            }
            let _ = g.notify(&TR.t(if on {
                "lock.allow_shower_on"
            } else {
                "lock.allow_shower_off"
            }));
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_ALLOW_TOWEL,
            on,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.allow_towel = on;
                st.save(g);
                st.save_setting(g, SETTING_ALLOW_TOWEL, on);
            }
            let _ = g.notify(&TR.t(if on {
                "lock.allow_towel_on"
            } else {
                "lock.allow_towel_off"
            }));
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_ALLOW_SWIM,
            on,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.allow_swim = on;
                st.save(g);
                st.save_setting(g, SETTING_ALLOW_SWIM, on);
            }
            let _ = g.notify(&TR.t(if on {
                "lock.allow_swim_on"
            } else {
                "lock.allow_swim_off"
            }));
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_ALLOW_SLEEP,
            on,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.allow_sleep = on;
                st.save(g);
                st.save_setting(g, SETTING_ALLOW_SLEEP, on);
            }
            let _ = g.notify(&TR.t(if on {
                "lock.allow_sleep_on"
            } else {
                "lock.allow_sleep_off"
            }));
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_ALLOW_CUTSCENE,
            on,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.allow_cutscenes = on;
                st.save(g);
            }
            let _ = g.notify(&TR.t(if on {
                "lock.allow_cutscene_on"
            } else {
                "lock.allow_cutscene_off"
            }));
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_KEEP_ANCHOR,
            on,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.keep_anchor_accessory = on;
                st.save(g);
                st.save_setting(g, SETTING_KEEP_ANCHOR, on);
            }
            let _ = g.notify(&TR.t(if on {
                "lock.keep_anchor_on"
            } else {
                "lock.keep_anchor_off"
            }));
            refresh(g, app, menu);
        }
        Event::Selected {
            page: MAIN,
            row: ROW_WARDROBE_FIX,
        } => {
            menu.push(Page::new(
                WARDROBE_FIX,
                TR.t("lock.wardrobe_fix"),
                wardrobe_fix_rows(&app.lock.borrow()),
            ));
        }
        Event::Selected {
            page: WARDROBE_FIX,
            row: WROW_DIAGNOSE,
        } => match diagnose_live_player(g, &app.lock) {
            Ok((model, _cur, listed, owned_count, diag)) => {
                log_diagnosis_details(model, listed.len(), owned_count, &diag);
                let badge = if diag.is_bare() {
                    String::from("0 items")
                } else if diag.is_clean() {
                    format!("OK ({})", diag.valid_count)
                } else {
                    format!("{}", diag.blocked.len())
                };
                report_wardrobe_status(g, app, menu, badge, format_diagnosis_summary(&diag));
            }
            Err(err_msg) => {
                viper::log!("outfit-lock: wardrobe diagnose error: {err_msg}");
                report_wardrobe_status(g, app, menu, String::from("Error"), err_msg);
            }
        },
        Event::Selected {
            page: WARDROBE_FIX,
            row: WROW_FIX_NOW,
        } => match diagnose_live_player(g, &app.lock) {
            Ok((model, cur_items, listed, owned_count, diag)) => {
                log_diagnosis_details(model, listed.len(), owned_count, &diag);
                if diag.is_bare() {
                    report_wardrobe_status(g, app, menu, String::from("0 items"), TR.t("lock.wardrobe_diag_bare"));
                } else if diag.is_clean() {
                    report_wardrobe_status(
                        g,
                        app,
                        menu,
                        format!("OK ({})", diag.valid_count),
                        format_diagnosis_summary(&diag),
                    );
                } else {
                    let plan = wardrobe_fix::plan_wardrobe_fix(&cur_items, &diag);
                    let mut granted = 0usize;
                    let mut grant_failed = 0usize;
                    for it in &plan.grant_vanilla {
                        match wardrobe_fix::grant_vanilla_inventory_item(
                            model.hash(),
                            it.hash,
                            it.variant,
                            &listed,
                        ) {
                            Ok(GrantOutcome::Granted) => {
                                granted += 1;
                                viper::log!(
                                    "outfit-lock: wardrobe fix granted vanilla item {:08X}:{:08X} into CInventory",
                                    it.hash,
                                    it.variant
                                );
                            }
                            Ok(GrantOutcome::AlreadyOwned) => {}
                            Err(e) => {
                                grant_failed += 1;
                                viper::log!(
                                    "outfit-lock: wardrobe fix could not grant {:08X}: {e}",
                                    it.hash
                                );
                            }
                        }
                    }
                    if !plan.needs_apply() {
                        app.core.borrow_mut().holds.fix(g, model.hash(), &cur_items, &cur_items);
                    }
                    let stripped_anchors = plan.strip_anchors.len();
                    let stripped_restricted = plan.strip_restricted.len();
                    if plan.needs_apply() {
                        let target = plan.resulting_items.clone();
                        app.lock.borrow_mut().last_wardrobe_auto_strip_sig = Some((model.hash(), target.clone()));
                        app.core.borrow_mut().holds.fix(g, model.hash(), &cur_items, &target);
                        app.lock.borrow_mut().filter_sessions(g, model);
                        let _ = apply_items(g, app, target, false, false, "wardrobe save fix");
                    }
                    let mut parts: Vec<String> = Vec::new();
                    if stripped_anchors > 0 {
                        parts.push(TR.n("lock.wardrobe_fixed_anchor", stripped_anchors as u64, &[]));
                    }
                    if granted > 0 {
                        parts.push(TR.n("lock.wardrobe_fixed_granted", granted as u64, &[]));
                    }
                    if stripped_restricted > 0 {
                        parts.push(TR.n("lock.wardrobe_fixed_restricted", stripped_restricted as u64, &[]));
                    }
                    let (badge, msg) = if plan.anchor_kept_because_bare {
                        (String::from("Bare"), TR.t("lock.wardrobe_fix_bare_anchor"))
                    } else if parts.is_empty() {
                        if grant_failed > 0 {
                            (
                                format!("{grant_failed} failed"),
                                TR.n("lock.wardrobe_fix_grant_failed", grant_failed as u64, &[]),
                            )
                        } else {
                            (String::from("OK"), TR.t("lock.wardrobe_fix_nothing"))
                        }
                    } else if plan.warn_bare_after_fix {
                        (
                            format!("-{}", stripped_anchors + stripped_restricted),
                            TR.f("lock.wardrobe_fix_done_bare", &[("details", &parts.join(", "))]),
                        )
                    } else {
                        (
                            format!("+{granted} / -{}", stripped_anchors + stripped_restricted),
                            TR.f("lock.wardrobe_fix_done", &[("details", &parts.join(", "))]),
                        )
                    };
                    report_wardrobe_status(g, app, menu, badge, msg);
                }
            }
            Err(err_msg) => {
                viper::log!("outfit-lock: wardrobe fix error: {err_msg}");
                report_wardrobe_status(g, app, menu, String::from("Error"), err_msg);
            }
        },
        Event::Selected {
            page: WARDROBE_FIX,
            row: WROW_STATUS,
        } => {
            let msg = app
                .lock
                .borrow()
                .last_wardrobe_status_msg
                .clone()
                .unwrap_or_else(|| TR.t("lock.wardrobe_diagnose_desc"));
            let _ = g.notify(&msg);
        }
        Event::Toggled {
            page: WARDROBE_FIX,
            row: WROW_AUTO_STRIP_ANCHOR,
            on,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.auto_strip_anchor_wardrobe = on;
                st.last_wardrobe_auto_strip_sig = None;
                st.save(g);
                st.save_setting(g, SETTING_AUTO_STRIP_ANCHOR, on);
            }
            app.sync_watcher(g);
            let _ = g.notify(&TR.t(if on {
                "lock.auto_strip_anchor_on"
            } else {
                "lock.auto_strip_anchor_off"
            }));
            refresh(g, app, menu);
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_OTHER_LEAD,
            on,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.other_lead = on;
                st.other = OtherWatch::default();
                if !on {
                    st.other_in_shower_or_towel.clear();
                    st.core.borrow_mut().set_keep(Keeper::Other, &[]);
                }
                st.save(g);
            }
            app.sync_watcher(g);
            let _ = g.notify(&TR.t(if on {
                "lock.other_lead_on"
            } else {
                "lock.other_lead_off"
            }));
            refresh(g, app, menu);
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_CLEAR_HEAT,
            on,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.clear_heat_on_swap = on;
                st.save(g);
            }
            let _ = g.notify(&TR.t(if on {
                "lock.clear_heat_on"
            } else {
                "lock.clear_heat_off"
            }));
            refresh(g, app, menu);
        }
        Event::Selected { page: PRESETS, row }
            if matches!(
                row,
                PROW_SAVE_HOME | PROW_SAVE_WORKOUT | PROW_SAVE_OUTSIDE | PROW_SAVE_SLEEPWEAR
            ) =>
        {
            let kind = match row {
                PROW_SAVE_HOME => PresetKind::Home,
                PROW_SAVE_WORKOUT => PresetKind::Workout,
                PROW_SAVE_OUTSIDE => PresetKind::Outside,
                _ => PresetKind::Sleepwear,
            };
            let me = g.player()?;
            let model = me.model()?;
            let cur = Outfit::of(g, &me)?;
            let items = sorted_items(g, cur);
            cur.release(g);
            if items.is_empty() {
                let _ = g.notify(&TR.t("lock.read_failed"));
            } else {
                let n = items.len();
                let who = sync_character(g, &app.lock, Some((model, &items))).unwrap_or(Character::of(model));
                {
                    let mut st = app.lock.borrow_mut();
                    st.set_preset(who, kind, items);
                    st.save(g);
                }
                app.sync_watcher(g);
                let _ = g.notify(&TR.n(
                    "lock.preset_saved",
                    n as u64,
                    &[("who", &who.title_tr()), ("preset", &kind.name_tr())],
                ));
                refresh(g, app, menu);
            }
        }
        Event::Selected { page: PRESETS, row }
            if matches!(
                row,
                PROW_EQUIP_HOME | PROW_EQUIP_WORKOUT | PROW_EQUIP_OUTSIDE | PROW_EQUIP_SLEEPWEAR
            ) =>
        {
            let kind = match row {
                PROW_EQUIP_HOME => PresetKind::Home,
                PROW_EQUIP_WORKOUT => PresetKind::Workout,
                PROW_EQUIP_OUTSIDE => PresetKind::Outside,
                _ => PresetKind::Sleepwear,
            };
            let me = g.player()?;
            let model = me.model()?;
            let who = sync_character(g, &app.lock, None).unwrap_or(Character::of(model));
            let items = app.lock.borrow().preset(who, kind);
            if items.is_empty() {
                let _ = g.notify(&TR.f(
                    "lock.preset_missing",
                    &[("preset", &kind.name_tr()), ("who", &who.title_tr())],
                ));
            } else {
                {
                    let mut st = app.lock.borrow_mut();
                    st.cancel_workout_session_for(who, true);
                    st.cancel_sleep_session_for(who);
                    st.home_only_sessions.remove(&who.key());
                    st.clear_home_exit_guard();
                }
                equip_preset_items(g, app, model, items, true, kind.name())?;
            }
        }
        Event::Selected {
            page: PRESETS,
            row: PROW_ADD_HOME,
        }
        | Event::Selected {
            page: HOMES,
            row: HROW_ADD,
        } => {
            let pos = g.player()?.position()?;
            let res = {
                let mut st = app.lock.borrow_mut();
                let r = st.add_or_move_home(pos);
                if r.is_some() {
                    st.save(g);
                }
                viper::log!(
                    "outfit-lock: add home at ({:.1}, {:.1}, {:.1}): {:?}; homes=[{}]",
                    pos.x,
                    pos.y,
                    pos.z,
                    r,
                    encode_homes(&st.homes)
                );
                r.map(|(i, added)| (i, added, st.homes[i].radius))
            };
            let msg = match res {
                Some((i, true, r)) => TR.f("lock.home_added", &[("n", &format!("{}", i + 1)), ("radius", &metres(r))]),
                Some((i, false, _)) => TR.f("lock.home_moved", &[("n", &format!("{}", i + 1))]),
                None => TR.f("lock.homes_full", &[("max", &format!("{MAX_HOMES}"))]),
            };
            let _ = g.notify(&msg);
            refresh(g, app, menu);
        }
        Event::Selected {
            page: PRESETS,
            row: PROW_HOMES,
        } => {
            let rows = homes_rows(&app.lock.borrow(), player_pos(g));
            menu.push(Page::new(HOMES, TR.t("lock.homes_title"), rows));
        }
        Event::Selected { page: HOMES, row } if row >= HROW_FIRST_HOME => {
            let i = row - HROW_FIRST_HOME;
            let rows = {
                let mut st = app.lock.borrow_mut();
                if i >= st.homes.len() {
                    return Ok(());
                }
                st.editing_home = i;
                home_rows(&st, player_pos(g))
            };
            menu.push(Page::new(HOME, TR.f("lock.home_n", &[("n", &format!("{}", i + 1))]), rows));
        }
        Event::Selected {
            page: HOME,
            row: EROW_RADIUS,
        } => {
            let r = {
                let mut st = app.lock.borrow_mut();
                let i = st.editing_home;
                let Some(h) = st.homes.get_mut(i) else {
                    return Ok(());
                };
                h.radius = h.next_radius();
                let r = h.radius;
                st.in_home_zone = None;
                st.save(g);
                viper::log!(
                    "outfit-lock: home {} radius -> {:.0} m; homes=[{}]",
                    i + 1,
                    r,
                    encode_homes(&st.homes)
                );
                r
            };
            let _ = g.notify(&TR.f("lock.home_radius_set", &[("radius", &metres(r))]));
            refresh(g, app, menu);
        }
        Event::Selected {
            page: HOME,
            row: EROW_Z_TOLERANCE,
        } => {
            let (n, label) = {
                let mut st = app.lock.borrow_mut();
                let i = st.editing_home;
                let global_z = st.home_z_tolerance;
                let Some(h) = st.homes.get_mut(i) else {
                    return Ok(());
                };
                h.z_tolerance = h.next_z_tolerance();
                let z_override = h.z_tolerance;
                st.in_home_zone = None;
                st.other_in_home.clear();
                st.save(g);
                viper::log!(
                    "outfit-lock: home {} elevation override -> {:?}; homes=[{}]",
                    i + 1,
                    z_override,
                    encode_homes(&st.homes)
                );
                (i + 1, format_home_z_override_label(z_override, global_z))
            };
            let _ = g.notify(&TR.f(
                "lock.home_z_override_set",
                &[("n", &format!("{n}")), ("z", &label)],
            ));
            refresh(g, app, menu);
        }
        Event::Selected {
            page: HOME,
            row: EROW_MOVE_HERE,
        } => {
            let pos = g.player()?.position()?;
            {
                let mut st = app.lock.borrow_mut();
                let i = st.editing_home;
                let Some(h) = st.homes.get_mut(i) else {
                    return Ok(());
                };
                h.pos = pos;
                st.in_home_zone = None;
                st.save(g);
                viper::log!("outfit-lock: home {} moved; homes=[{}]", i + 1, encode_homes(&st.homes));
            }
            let n = format!("{}", app.lock.borrow().editing_home + 1);
            let _ = g.notify(&TR.f("lock.home_moved", &[("n", &n)]));
            refresh(g, app, menu);
        }
        Event::Selected {
            page: HOME,
            row: EROW_REMOVE,
        } => {
            let n = {
                let mut st = app.lock.borrow_mut();
                let i = st.editing_home;
                if i >= st.homes.len() {
                    return Ok(());
                }
                st.homes.remove(i);
                st.in_home_zone = None;
                st.save(g);
                viper::log!("outfit-lock: home {} removed; homes=[{}]", i + 1, encode_homes(&st.homes));
                i + 1
            };
            let _ = g.notify(&TR.f("lock.home_removed", &[("n", &format!("{n}"))]));
            // Back to the list of Homes.
            menu.input(viper::menu::Input::Back);
            refresh(g, app, menu);
        }
        Event::Selected {
            page: PRESETS,
            row: PROW_CLAIM_LEGACY,
        } => {
            let who = sync_character(g, &app.lock, None).unwrap_or(Character::Jason);
            let (claimed, left) = {
                let mut st = app.lock.borrow_mut();
                let r = st.claim_legacy(who);
                st.save(g);
                r
            };
            let got = TR.n("lock.claimed", claimed as u64, &[("who", &who.title_tr())]);
            let msg = if left > 0 {
                TR.f(
                    "lock.claimed_kept",
                    &[("claimed", &got), ("kept", &TR.n("lock.claimed_left", left as u64, &[]))],
                )
            } else {
                got
            };
            let _ = g.notify(&msg);
            refresh(g, app, menu);
        }
        Event::Toggled {
            page: PRESETS,
            row: PROW_AUTO_HOME_OUTSIDE,
            on,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.auto_home_outside = on;
                st.in_home_zone = None;
                st.clear_home_exit_guard();
                if !on {
                    st.home_only_sessions.clear();
                    st.other_in_home.clear();
                    st.other_home_exit_guard_until.clear();
                }
                st.save(g);
            }
            app.sync_watcher(g);
            let _ = g.notify(&TR.t(if on {
                "lock.auto_switch_on"
            } else {
                "lock.auto_switch_off"
            }));
            refresh(g, app, menu);
        }
        Event::Selected {
            page: PRESETS,
            row: PROW_HOME_SWITCH_MODE,
        } => {
            let mode = {
                let mut st = app.lock.borrow_mut();
                st.home_switch_mode = st.home_switch_mode.next();
                st.in_home_zone = None;
                st.clear_home_exit_guard();
                st.home_only_sessions.clear();
                st.other_in_home.clear();
                st.other_home_exit_guard_until.clear();
                st.other_in_shower_or_towel.clear();
                st.save(g);
                st.save_setting(g, SETTING_HOME_SWITCH_MODE, st.home_switch_mode.key());
                st.home_switch_mode
            };
            let _ = g.notify(&TR.f("lock.home_mode_set", &[("mode", &mode.label_tr())]));
            refresh(g, app, menu);
        }
        Event::Toggled {
            page: PRESETS,
            row: PROW_HOME_EXIT_BUFFER,
            on,
        }
        | Event::Toggled {
            page: HOMES,
            row: HROW_EXIT_BUFFER,
            on,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.home_exit_buffer = on;
                st.in_home_zone = None;
                st.other_in_home.clear();
                st.save(g);
                st.save_setting(g, SETTING_HOME_EXIT_BUFFER, on);
            }
            let msg = if on {
                TR.f("lock.home_exit_buffer_on", &[("margin", &metres(HOME_EXIT_MARGIN))])
            } else {
                TR.t("lock.home_exit_buffer_off")
            };
            let _ = g.notify(&msg);
            refresh(g, app, menu);
        }
        Event::Selected {
            page: PRESETS,
            row: PROW_HOME_Z_TOLERANCE,
        }
        | Event::Selected {
            page: HOMES,
            row: HROW_Z_TOLERANCE,
        } => {
            let z_tol = {
                let mut st = app.lock.borrow_mut();
                st.home_z_tolerance = next_home_z_tolerance(st.home_z_tolerance);
                st.in_home_zone = None;
                st.other_in_home.clear();
                st.save(g);
                st.save_setting(g, SETTING_HOME_Z_TOLERANCE, format!("{:.1}", st.home_z_tolerance));
                st.home_z_tolerance
            };
            let _ = g.notify(&TR.f("lock.home_z_set", &[("z", &format_z_tolerance_label(z_tol))]));
            refresh(g, app, menu);
        }
        Event::Toggled {
            page: PRESETS,
            row: PROW_AUTO_WORKOUT,
            on,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.auto_workout = on;
                if !on {
                    st.cancel_all_workout_sessions(false);
                }
                st.save(g);
                st.save_setting(g, SETTING_AUTO_WORKOUT, on);
            }
            app.sync_watcher(g);
            let _ = g.notify(&TR.t(if on {
                "lock.auto_workout_on"
            } else {
                "lock.auto_workout_off"
            }));
            refresh(g, app, menu);
        }
        Event::Selected {
            page: PRESETS,
            row: PROW_WORKOUT_MODE,
        } => {
            let mode = {
                let mut st = app.lock.borrow_mut();
                st.workout_mode = st.workout_mode.next();
                st.workout_zone_ticks.clear();
                st.save(g);
                st.save_setting(g, SETTING_WORKOUT_MODE, st.workout_mode.key());
                st.workout_mode
            };
            let _ = g.notify(&TR.f("lock.workout_mode_set", &[("mode", &mode.label_tr())]));
            refresh(g, app, menu);
        }
        Event::Selected {
            page: PRESETS,
            row: PROW_MARK_GYM,
        } => {
            let me = g.player()?;
            let pos = me.position()?;
            let interior_hash = me
                .entity()
                .interior()
                .ok()
                .flatten()
                .and_then(shared::interior_info)
                .map(|(_, h)| h);
            let res = {
                let mut st = app.lock.borrow_mut();
                let r = st.toggle_mark_gym(interior_hash, pos);
                if r.is_ok() {
                    st.workout_suppressed_gym.clear();
                    st.save(g);
                }
                viper::log!(
                    "outfit-lock: toggle gym spot at ({:.1}, {:.1}, {:.1}) interior={:?}: {:?}; gyms=[{}]",
                    pos.x,
                    pos.y,
                    pos.z,
                    interior_hash,
                    r,
                    encode_gyms(&st.gyms)
                );
                r
            };
            let msg = match res {
                Ok((true, true)) => TR.t("lock.gym_added_interior"),
                Ok((true, false)) => TR.f("lock.gym_added_spot", &[("radius", &metres(DEFAULT_GYM_RADIUS))]),
                Ok((false, _)) => TR.t("lock.gym_removed"),
                Err(()) => TR.f("lock.gyms_full", &[("max", &format!("{MAX_GYMS}"))]),
            };
            let _ = g.notify(&msg);
            refresh(g, app, menu);
        }
        Event::Toggled {
            page: PRESETS,
            row: PROW_AUTO_SLEEPWEAR,
            on,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.auto_sleepwear = on;
                if !on {
                    st.cancel_all_sleep_sessions();
                }
                st.save(g);
                st.save_setting(g, SETTING_AUTO_SLEEPWEAR, on);
            }
            app.sync_watcher(g);
            let _ = g.notify(&TR.t(if on {
                "lock.auto_sleepwear_on"
            } else {
                "lock.auto_sleepwear_off"
            }));
            refresh(g, app, menu);
        }
        Event::Toggled {
            page: MAIN,
            row: ROW_NOTIFY,
            on,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.notify_on_restore = on;
                st.save(g);
            }
            let _ = g.notify(&TR.t(if on { "lock.notify_on" } else { "lock.notify_off" }));
        }
        Event::Selected {
            page: MAIN,
            row: ROW_RESNAPSHOT,
        } => {
            let count = {
                let mut st = app.lock.borrow_mut();
                if let Some(who) = st.character {
                    st.cancel_workout_session_for(who, true);
                    st.cancel_sleep_session_for(who);
                    st.home_only_sessions.remove(&who.key());
                } else {
                    st.cancel_all_workout_sessions(true);
                    st.cancel_all_sleep_sessions();
                }
                st.clear_home_exit_guard();
                snapshot_current(g, &mut st)?
            };
            let _ = g.notify(&TR.n("lock.resnapshotted", count as u64, &[]));
            refresh(g, app, menu);
        }
        Event::Selected {
            page: MAIN,
            row: ROW_RESTORE_NOW,
        } => {
            let (locked_items, use_clothing_only) = {
                let mut st = app.lock.borrow_mut();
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
                        let mut st = app.lock.borrow_mut();
                        st.refresh_piece_slots_for(&cur_items);
                        let memory = model.map(|m| st.kept.memory_for(m)).unwrap_or_default();
                        let changed = diff_clothing_only(&cur_items, &locked_items, &st.piece_slots).is_some();
                        let merged = merge_clothing_only(&cur_items, &locked_items, &st.piece_slots).0;
                        let mut merged = keep_live_kinds(&cur_items, &merged, &st.kept_kinds, &memory);
                        if let Some(m) = model {
                            st.ensure_anchor_accessory(m, &cur_items, &mut merged);
                        }
                        (merged, changed)
                    };
                    apply_items(g, app, merged, true, changed, "clothing")?;
                } else {
                    let target = if !cur_items.is_empty() {
                        let mut st = app.lock.borrow_mut();
                        st.refresh_piece_slots_for(&cur_items);
                        let memory = model.map(|m| st.kept.memory_for(m)).unwrap_or_default();
                        let mut target = keep_live_kinds(&cur_items, &locked_items, &st.kept_kinds, &memory);
                        if let Some(m) = model {
                            st.ensure_anchor_accessory(m, &cur_items, &mut target);
                        }
                        target
                    } else {
                        let mut target = locked_items;
                        if let Some(m) = model {
                            app.lock.borrow().ensure_anchor_accessory(m, &[], &mut target);
                        }
                        target
                    };
                    let changed = !cur_items.is_empty() && cur_items != target;
                    apply_items(g, app, target, true, changed, "outfit")?;
                }
            } else {
                let _ = g.notify(&TR.t("lock.no_snapshot"));
            }
        }
        Event::Selected {
            page: MAIN,
            row: ROW_CLEAR,
        } => {
            {
                let mut st = app.lock.borrow_mut();
                st.full_lock = false;
                st.slot_locks = [false; 7];
                st.locked_items.clear();
                st.locked_model = None;
                st.lead_locks.clear();
                st.home_only_sessions.clear();
                st.clear_home_exit_guard();
                st.other_in_home.clear();
                st.other_home_exit_guard_until.clear();
                st.other_in_shower_or_towel.clear();
                st.cancel_all_workout_sessions(true);
                st.cancel_all_sleep_sessions();
                st.keep_locked_sets();
                st.core.borrow_mut().set_keep(Keeper::Other, &[]);
                st.save(g);
            }
            app.sync_watcher(g);
            let _ = g.notify(&TR.t("lock.cleared"));
            refresh(g, app, menu);
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::{NpcCache, NpcPiece};
    use alloc::vec;

    /// A lock state on an empty test catalog (no game reads).
    fn test_state() -> LockState {
        let mut core = Core::default();
        core.catalog = crate::shared::Catalog::with_kinds(&[]);
        LockState::new(Rc::new(RefCell::new(core)))
    }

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
            assert!(
                !is_clothing_item(&catalog, hash),
                "expected body/genital hair 0x{hash:x} to be excluded"
            );
        }

        // Head, skin, body, body shape, makeup, tattoos, and body armor are excluded
        for hash in [
            0x8001, 0x8002, 0x8003, 0x8004, 0x8005, 0x8006, 0x8007, 0x8008, 0x8009, 0x800A, 0x800B, 0x800C,
        ] {
            assert_eq!(catalog.get(&hash), None);
            assert!(
                !is_clothing_item(&catalog, hash),
                "expected identity/overlay 0x{hash:x} to be excluded"
            );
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

        let (to_remove, to_add) = diff_clothing_only(&current, &locked, &catalog).expect("expected clothing drift");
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

        let (merged, to_remove, to_add) = merge_clothing_only(&current, &workout_preset, &catalog);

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
        let mut st = test_state();
        st.piece_slots = sample_catalog();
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
        let mut st = test_state();
        st.clothing_only = true;
        assert!(!st.clothing_only_active());
        st.piece_slots = BTreeMap::new();
        assert!(!st.clothing_only_active());
        st.piece_slots = sample_catalog();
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
        let cache = NpcCache::parse(viper_npc_index::NPC_CACHE).expect("built-in NPC cache should parse");
        assert!(!cache.sources.is_empty());
        assert!(!cache.pieces.is_empty());

        // Verify real NPC skirt pieces (including grass skirts) are indexed with a valid set source.
        let skirt_pieces: Vec<NpcPiece> = cache.pieces.iter().copied().filter(|p| p.kind == 0xA0E3_AB7F).collect();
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
        let (merged_slot, drifted) = merge_locked_slots(&current, &locked, &catalog, &slot_locks, true)
            .expect("expected Pants/Bottoms drift when grass skirt was replaced");
        assert_eq!(drifted, "Pants");
        assert!(merged_slot.contains(&item(grass_skirt.hash, 42)));
        assert!(!merged_slot.contains(&item(0x3002, 0)));
        assert!(merged_slot.contains(&item(0x7001, 7)));
    }

    #[derive(Default)]
    struct MemStore(BTreeMap<String, String>);

    impl StateStore for MemStore {
        fn get_str(&self, key: &str) -> Option<String> {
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
            self.0.insert(String::from(key), String::from(value));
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
        fn entries_with_prefix(&self, prefix: &str) -> Vec<(String, String)> {
            self.0
                .iter()
                .filter_map(|(k, v)| Some((String::from(k.strip_prefix(prefix)?), v.clone())))
                .collect()
        }
    }

    #[test]
    fn clear_heat_on_swap_persistence_and_trigger_logic() {
        // Default is Off (false)
        let mut st = test_state();
        assert!(!st.clear_heat_on_swap);

        // Off: does not clear heat even when wanted > 0 and outfit changed
        assert_eq!(st.heat_clear_decision(true, 3, 1_000), HeatClearDecision::NoOp);

        // Persist On -> reload into fresh LockState
        let mut store = MemStore::default();
        st.clear_heat_on_swap = true;
        st.save_to(&mut store);
        assert_eq!(store.get_bool(KEY_CLEAR_HEAT_ON_SWAP), Some(true));

        let mut reloaded = test_state();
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
        let mut reloaded_off = test_state();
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
        let (merged_clothing, to_remove, to_add) = merge_clothing_only(&live_ped, &locked_snapshot, &catalog);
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
            assert!(full_target.contains(&expected), "Full Lock restore must preserve {expected:?}");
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
        let effective = keep_live_kinds(&clothed_with_genital_hair, &locked_snapshot, &body_hair_kinds, &none);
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
        let merged_no_dup = keep_live_kinds(&live_with_alt_genital, &snapshot_with_genital, &alt_body_hair_kinds, &none);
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
            merge_locked_slots(&live_ped, &locked_snapshot, &catalog, &slot_locks, false).expect("expected drift in Pants/Hair");
        for expected in [item(0x9001, 2), item(0x9002, 5), item(0x9005, 1), item(0x9009, 4)] {
            assert!(merged_slots.contains(&expected), "Per-slot restore must preserve {expected:?}");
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
            0x1B2A_E76C,
            0x8009_30D2,
            0xCC22_98F7,
            0x3F69_BB8E,
            0x93D0_787E,
            0x0F32_7CC6,
            0xDF1E_409B,
            0x5C24_26FA,
            0xC003_799B,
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
        let mut st = test_state();
        st.piece_slots = sample_catalog();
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
        let mut reloaded = test_state();
        reloaded.load_from(&store);
        assert_eq!(reloaded.legacy_count(), 0);
        assert_eq!(
            reloaded.preset(Character::Jason, PresetKind::Home),
            st.preset(Character::Jason, PresetKind::Home)
        );
        assert!(reloaded.preset(Character::Jason, PresetKind::Outside).is_empty());

        // Other player models get their own set.
        let other = Character::of(Model::from_hash(0xDEAD_BEEF));
        assert_eq!(Character::from_key(&other.key()), Some(other));
        assert_eq!(Character::of(LEAD_MAN), Character::Jason);
        assert_eq!(Character::of(LEAD_WOMAN), Character::Lucia);
    }

    #[test]
    fn other_protagonist_gets_their_own_lock_with_the_same_rules() {
        let mut st = test_state();
        st.piece_slots = sample_catalog();
        let shirt_a = item(0x2001, 0);
        let shirt_b = item(0x2002, 0);
        let hair = item(0xB00B, 0);
        st.known_non_clothing.insert(hair.hash);
        assert_eq!(other_lead_of(Character::Jason).map(|o| o.0), Some(Character::Lucia));
        assert_eq!(other_lead_of(Character::Lucia).map(|o| o.0), Some(Character::Jason));
        assert!(other_lead_of(Character::Other(1)).is_none());

        // Nothing locked on Lucia yet: nothing to do.
        assert!(st.other_lead_outfit(Character::Lucia, &[], None).is_none());

        // Lucia's outfit (locked while playing her) persists, off by default, and round-trips.
        st.lead_locks.insert(Character::Lucia.key(), vec![hair, shirt_a]);
        let mut store = MemStore::default();
        st.save_to(&mut store);
        assert_eq!(store.get_bool("outfit_lock.other_lead"), Some(false));
        let mut reloaded = test_state();
        reloaded.load_from(&store);
        assert!(!reloaded.other_lead);
        assert_eq!(reloaded.lead_locks.get("lucia"), Some(&vec![shirt_a, hair]));
        assert!(!reloaded.lead_locks.contains_key("jason"));

        // The game puts her in shirt B: full lock brings back shirt A.
        let (wanted, reason) = st.other_lead_outfit(Character::Lucia, &[], None).unwrap();
        assert_eq!(reason, "locked outfit");
        let cur = vec![hair, shirt_b];
        let mut want = vec![hair, shirt_a];
        want.sort_unstable_by_key(|i| (i.hash, i.variant));
        assert_eq!(st.other_lead_target(LEAD_WOMAN, &cur, &wanted), Some(want.clone()));
        // Already in it: nothing.
        assert_eq!(st.other_lead_target(LEAD_WOMAN, &want, &wanted), None);

        // Auto-Switch: her Home preset near home beats the locked outfit.
        st.auto_home_outside = true;
        st.homes = vec![Home::new(Vec3::new(0.0, 0.0, 0.0))];
        st.set_preset(Character::Lucia, PresetKind::Home, vec![shirt_b]);
        let (home, r) = st
            .other_lead_outfit(Character::Lucia, &cur, Some(Vec3::new(1.0, 1.0, 0.0)))
            .unwrap();
        assert_eq!((home, r), (vec![shirt_b], "Home"));
        // Outside with no Outside preset: the locked outfit.
        let (_, r) = st
            .other_lead_outfit(Character::Lucia, &cur, Some(Vec3::new(100.0, 0.0, 0.0)))
            .unwrap();
        assert_eq!(r, "locked outfit");
    }

    #[test]
    fn locking_an_outfit_on_a_lead_is_remembered_for_that_lead_only() {
        let mut store = MemStore::default();
        store.set_str("outfit_lock.model", &format!("{:016x}", LEAD_MAN.hash()));
        store.set_str("outfit_lock.items", &encode_items(&[item(0x2001, 0)]));
        let mut st = test_state();
        st.load_from(&store);
        // A snapshot saved before 0.5.6 counts as Jason's.
        assert_eq!(st.lead_locks.get("jason"), Some(&vec![item(0x2001, 0)]));
        assert!(st.lead_locks.get("lucia").is_none());
    }

    #[test]
    fn other_protagonist_rate_limit_and_backoff() {
        let mut w = OtherWatch::default();
        assert!(w.may_apply(0));
        assert!(!w.record(1_000));
        assert!(!w.may_apply(2_000)); // too soon after the last one
        assert!(w.may_apply(5_000));
        assert!(!w.record(5_000));
        assert!(!w.record(9_000));
        // The fourth restore within a minute: something keeps changing it; back off.
        assert!(w.record(13_000));
        assert!(!w.may_apply(13_000 + OTHER_BACKOFF_MS - 1));
        assert!(w.may_apply(13_000 + OTHER_BACKOFF_MS));
        // Restores spread out over minutes never back off.
        let mut w = OtherWatch::default();
        for i in 0..10u64 {
            assert!(!w.record(i * 30_000));
        }
    }

    #[test]
    fn legacy_home_zone_migrates_to_one_home_with_the_old_radius() {
        let mut store = MemStore::default();
        store.set_str(KEY_HOME_POS_LEGACY, "100.50,-200.25,10.00");
        store.set_bool("outfit_lock.auto_home_outside", true);
        let mut st = test_state();
        st.load_from(&store);
        assert!(st.auto_home_outside);
        assert_eq!(
            st.homes,
            vec![Home {
                pos: Vec3::new(100.5, -200.25, 10.0),
                radius: 18.0, z_tolerance: None
            }]
        );
        // Same zone as before 0.5.10: Home under 18 m, Outside past 24 m.
        st.in_home_zone = None;
        assert_eq!(st.home_switch(Vec3::new(117.0, -200.25, 10.0)), Some(true));
        st.in_home_zone = Some(true);
        assert_eq!(st.home_switch(Vec3::new(123.0, -200.25, 10.0)), None);
        assert_eq!(st.home_switch(Vec3::new(125.0, -200.25, 10.0)), Some(false));
        // Saving writes the new key and drops the old one.
        st.save_to(&mut store);
        assert_eq!(store.get_str(KEY_HOMES).as_deref(), Some("100.50,-200.25,10.00,18"));
        assert!(store.get_str(KEY_HOME_POS_LEGACY).is_none());
        let mut again = test_state();
        again.load_from(&store);
        assert_eq!(again.homes, st.homes);
    }

    #[test]
    fn several_homes_each_with_its_own_radius() {
        let mut st = test_state();
        assert_eq!(st.home_switch(Vec3::new(0.0, 0.0, 0.0)), None, "no Homes: never switches");
        assert_eq!(st.add_or_move_home(Vec3::new(0.0, 0.0, 0.0)), Some((0, true)));
        assert_eq!(st.add_or_move_home(Vec3::new(1000.0, 0.0, 0.0)), Some((1, true)));
        st.homes[1].radius = 100.0;
        // Standing inside Home 1 again moves it instead of adding a third.
        assert_eq!(st.add_or_move_home(Vec3::new(5.0, 0.0, 0.0)), Some((0, false)));
        assert_eq!(st.homes[0].pos, Vec3::new(5.0, 0.0, 0.0));
        assert_eq!(st.homes.len(), 2);

        st.in_home_zone = Some(true);
        // Between the Homes: outside both (Home 1: 18 m + 6, Home 2: 100 m + 6).
        assert_eq!(st.home_switch(Vec3::new(500.0, 0.0, 0.0)), Some(false));
        st.in_home_zone = Some(false);
        // 90 m from Home 2 is inside its 100 m radius.
        assert_eq!(st.home_switch(Vec3::new(910.0, 0.0, 0.0)), Some(true));
        assert_eq!(st.home_at(Vec3::new(910.0, 0.0, 0.0)), Some(1));
        st.in_home_zone = Some(true);
        // 104 m: past the radius but inside the margin, stays Home.
        assert_eq!(st.home_switch(Vec3::new(896.0, 0.0, 0.0)), None);
        assert_eq!(st.home_switch(Vec3::new(890.0, 0.0, 0.0)), Some(false));

        // The radius cycles through the choices and wraps.
        let mut h = Home::new(Vec3::default());
        let mut seen = vec![h.radius];
        for _ in 0..HOME_RADII.len() {
            h.radius = h.next_radius();
            seen.push(h.radius);
        }
        assert_eq!(seen, vec![18.0, 25.0, 40.0, 60.0, 100.0, 150.0, 250.0, 5.0, 10.0, 18.0]);

        // Persisted and read back.
        let mut store = MemStore::default();
        st.save_to(&mut store);
        let mut again = test_state();
        again.load_from(&store);
        assert_eq!(again.homes, st.homes);
        assert_eq!(store.get_str(KEY_HOMES).as_deref(), Some("5.00,0.00,0.00,18;1000.00,0.00,0.00,100"));

        // No more than MAX_HOMES.
        let mut full = test_state();
        for i in 0..MAX_HOMES {
            assert!(full.add_or_move_home(Vec3::new(1000.0 * i as f32, 0.0, 0.0)).is_some());
        }
        assert_eq!(full.add_or_move_home(Vec3::new(-5000.0, 0.0, 0.0)), None);
        // Removing every Home clears the key.
        full.homes.clear();
        full.save_to(&mut store);
        assert!(store.get_str(KEY_HOMES).is_none());
    }

    #[test]
    fn decode_homes_skips_garbage() {
        assert_eq!(
            decode_homes("1,2,3,40;bad;4,5;7,8,9;nan,1,1,1;1,2,3,0"),
            vec![
                Home {
                    pos: Vec3::new(1.0, 2.0, 3.0),
                    radius: 40.0, z_tolerance: None
                },
                Home {
                    pos: Vec3::new(7.0, 8.0, 9.0),
                    radius: 18.0, z_tolerance: None
                },
                Home {
                    pos: Vec3::new(1.0, 2.0, 3.0),
                    radius: 18.0, z_tolerance: None
                },
            ]
        );
        assert!(decode_homes("").is_empty());
    }

    /// Helper: a test LockState with a populated catalog including sports tops/bottoms/bras/socks
    /// and a swimsuit (special event piece).
    fn workout_test_state() -> LockState {
        let mut core = Core::default();
        let kinds: &[(u32, u32)] = &[
            (0x2001, 0xB717_4333), // casual tshirt -> Shirt
            (0x2002, 0xB82D_0DBA), // casual jacket -> Shirt
            (0x2003, 0x3F50_F104), // tanktop sports -> Shirt (sports)
            (0x2004, 0x3F50_F104), // player's custom workout tanktop -> Shirt (sports)
            (0x3001, 0x1D4C_528A), // casual pants -> Pants
            (0x3002, 0x9173_11A8), // shorts sports -> Pants (sports)
            (0x3003, 0x9173_11A8), // player's custom workout shorts -> Pants (sports)
            (0x3004, 0x4E34_7DC1), // basebottoms sports -> Pants (sports)
            (0x4002, 0x7B42_0F92), // socks sports -> Underwear (sports)
            (0x4003, 0xA997_270C), // bras sports -> Underwear + bra_pieces (sports top)
            (0x5001, 0xD7C6_BADD), // shoes -> Shoes
            (0x5002, 0x777E_C6EF), // boots -> Shoes
            (0x7001, 0x864B_03AE), // hair -> Hair
            (0x8001, 0x378A_D10C), // head -> non-clothing
            (0x9901, 0x1FA3_2872), // swimsuit sport -> special event (must NOT trigger workout)
        ];
        let sports: &[u32] = &[0x2003, 0x2004, 0x3002, 0x3003, 0x3004, 0x4002, 0x4003, 0x9901];
        core.catalog = crate::shared::Catalog::with_kinds_and_sports(kinds, sports);
        let mut st = LockState::new(Rc::new(RefCell::new(core)));
        st.refresh_piece_slots_for(&[]);
        st
    }

    #[test]
    fn workout_noop_when_no_workout_preset_or_disabled() {
        let mut st = workout_test_state();
        assert!(st.auto_workout);
        assert!(!st.auto_workout_watching());
        assert!(!st.any_active());

        let casual = vec![item(0x2001, 0), item(0x3001, 0), item(0x5001, 0), item(0x8001, 0)];
        let game_gym = vec![item(0x2003, 0), item(0x3002, 0), item(0x5001, 0), item(0x8001, 0)];

        // No Workout preset saved: activity, gym zone, and sports swap are all no-ops.
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &casual,
                WorkoutSignals {
                    activity: true,
                    in_gym_zone: true,
                    ..Default::default()
                }
            ),
            WorkoutAction::None
        );
        assert_eq!(
            st.evaluate_workout(Character::Jason, LEAD_MAN, &game_gym, WorkoutSignals::default()),
            WorkoutAction::None
        );
        assert!(!st.has_workout_session(Character::Jason));

        // Save a Workout preset for Jason: watcher becomes active, Lucia still has none.
        let workout = vec![item(0x2004, 1), item(0x3003, 2), item(0x5001, 0), item(0x8001, 0)];
        st.set_preset(Character::Jason, PresetKind::Workout, workout);
        assert!(st.auto_workout_watching());
        assert!(st.any_active());

        // Lucia still has no Workout preset -> no-op.
        assert_eq!(
            st.evaluate_workout(
                Character::Lucia,
                LEAD_WOMAN,
                &casual,
                WorkoutSignals {
                    activity: true,
                    ..Default::default()
                }
            ),
            WorkoutAction::None
        );

        // Disabled -> no-op even for Jason.
        st.auto_workout = false;
        assert!(!st.auto_workout_watching());
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &casual,
                WorkoutSignals {
                    activity: true,
                    ..Default::default()
                }
            ),
            WorkoutAction::None
        );
    }

    #[test]
    fn workout_activity_auto_entry_hysteresis_and_restore_to_locked_outfit() {
        let mut st = workout_test_state();
        let locked = vec![item(0x2001, 1), item(0x3001, 0), item(0x5001, 0), item(0x8001, 0)];
        let workout = vec![item(0x2004, 1), item(0x3003, 2), item(0x5001, 0), item(0x8001, 0)];
        let game_gym = vec![item(0x2003, 0), item(0x3002, 0), item(0x5001, 0), item(0x8001, 0)];
        st.full_lock = true;
        st.locked_model = Some(LEAD_MAN);
        st.locked_items = locked.clone();
        st.set_preset(Character::Jason, PresetKind::Workout, workout.clone());

        // Baseline idle tick: no trigger.
        assert_eq!(
            st.evaluate_workout(Character::Jason, LEAD_MAN, &locked, WorkoutSignals::default()),
            WorkoutAction::None
        );

        // Active workout script/scene starts -> immediate Workout switch (1 tick).
        let act = st.evaluate_workout(
            Character::Jason,
            LEAD_MAN,
            &locked,
            WorkoutSignals {
                activity: true,
                ..Default::default()
            },
        );
        assert_eq!(
            act,
            WorkoutAction::EquipWorkout {
                items: workout.clone(),
                trigger: WorkoutTrigger::Activity,
            }
        );
        assert!(st.has_workout_session(Character::Jason));
        // Saved locked_items must NOT be overwritten during the workout.
        assert_eq!(st.locked_items, locked);

        // Mid-workout: game tries to force its default gym clothes -> Workout preset enforced.
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &game_gym,
                WorkoutSignals {
                    activity: true,
                    ..Default::default()
                },
            ),
            WorkoutAction::EnforceWorkout { items: workout.clone() }
        );

        // Brief signal dropout (3 ticks < WORKOUT_EXIT_TICKS): stays in workout (hysteresis).
        for _ in 0..3 {
            assert_eq!(
                st.evaluate_workout(Character::Jason, LEAD_MAN, &workout, WorkoutSignals::default()),
                WorkoutAction::None
            );
            assert!(st.has_workout_session(Character::Jason));
        }

        // Signal resumes -> resets absent counter cleanly.
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &workout,
                WorkoutSignals {
                    activity: true,
                    ..Default::default()
                },
            ),
            WorkoutAction::None
        );
        assert_eq!(st.workout_sessions.get("jason").unwrap().absent_ticks, 0);

        // Workout ends: requires WORKOUT_EXIT_TICKS continuous absent ticks before restoring.
        for _ in 0..(WORKOUT_EXIT_TICKS - 1) {
            assert_eq!(
                st.evaluate_workout(Character::Jason, LEAD_MAN, &workout, WorkoutSignals::default()),
                WorkoutAction::None
            );
            assert!(st.has_workout_session(Character::Jason));
        }
        let restore = st.evaluate_workout(Character::Jason, LEAD_MAN, &workout, WorkoutSignals::default());
        assert_eq!(
            restore,
            WorkoutAction::Restore {
                items: locked.clone(),
                reason: "locked outfit",
                update_home_zone: None,
            }
        );
        assert!(!st.has_workout_session(Character::Jason));
        assert!(st.full_lock);
        assert_eq!(st.locked_items, locked);
    }

    #[test]
    fn workout_game_gym_swap_detects_sports_and_shirtless_without_false_positives() {
        let mut st = workout_test_state();
        let casual = vec![item(0x2001, 0), item(0x3001, 0), item(0x5001, 0), item(0x8001, 0)];
        let casual_with_sports_socks = vec![
            item(0x2001, 0),
            item(0x3001, 0),
            item(0x4002, 0), // SOCKSSPORTS alone
            item(0x5001, 0),
            item(0x8001, 0),
        ];
        let swimsuit_outfit = vec![item(0x3002, 0), item(0x5001, 0), item(0x8001, 0), item(0x9901, 0)];
        let game_gym_jason = vec![item(0x2003, 0), item(0x3002, 0), item(0x5001, 0), item(0x8001, 0)];
        let game_gym_shirtless = vec![item(0x3002, 0), item(0x5001, 0), item(0x8001, 0)];
        let game_gym_lucia = vec![item(0x3004, 0), item(0x4003, 0), item(0x5001, 0), item(0x8001, 0)];
        let workout = vec![item(0x2004, 1), item(0x3003, 2), item(0x5001, 0), item(0x8001, 0)];
        st.set_preset(Character::Jason, PresetKind::Workout, workout.clone());
        st.set_preset(Character::Lucia, PresetKind::Workout, workout.clone());

        // Unlocked player: tick 0 already wearing sports clothes must NOT false-trigger.
        assert_eq!(
            st.evaluate_workout(Character::Jason, LEAD_MAN, &game_gym_jason, WorkoutSignals::default()),
            WorkoutAction::None
        );

        // Normal casual clothes + putting on sports socks alone must NOT trigger.
        let mut st = workout_test_state();
        st.set_preset(Character::Jason, PresetKind::Workout, workout.clone());
        st.set_preset(Character::Lucia, PresetKind::Workout, workout.clone());
        let gym_pos = Some(Vec3::new(10.0, 20.0, 3.0));
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &casual,
                WorkoutSignals {
                    pos: gym_pos,
                    ..Default::default()
                }
            ),
            WorkoutAction::None
        );
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &casual_with_sports_socks,
                WorkoutSignals {
                    pos: gym_pos,
                    ..Default::default()
                }
            ),
            WorkoutAction::None
        );
        // Swimsuit sport must NOT trigger.
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &swimsuit_outfit,
                WorkoutSignals {
                    pos: gym_pos,
                    ..Default::default()
                }
            ),
            WorkoutAction::None
        );

        // Back to casual, then game auto-equips sports tank + sports shorts -> immediate GameGymSwap!
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &casual,
                WorkoutSignals {
                    pos: gym_pos,
                    ..Default::default()
                }
            ),
            WorkoutAction::None
        );
        let entered = st.evaluate_workout(
            Character::Jason,
            LEAD_MAN,
            &game_gym_jason,
            WorkoutSignals {
                pos: gym_pos,
                ..Default::default()
            },
        );
        assert_eq!(
            entered,
            WorkoutAction::EquipWorkout {
                items: workout.clone(),
                trigger: WorkoutTrigger::GameGymSwap,
            }
        );

        // Staying next to equipment keeps Workout active; walking >8m away exits after hysteresis
        // and restores the unlocked pre-workout casual outfit without enabling full_lock.
        for _ in 0..WORKOUT_SWAP_GRACE_TICKS {
            assert_eq!(
                st.evaluate_workout(
                    Character::Jason,
                    LEAD_MAN,
                    &workout,
                    WorkoutSignals {
                        pos: gym_pos,
                        ..Default::default()
                    }
                ),
                WorkoutAction::None
            );
        }
        let far_pos = Some(Vec3::new(30.0, 20.0, 3.0));
        for _ in 0..(WORKOUT_EXIT_TICKS - 1) {
            assert_eq!(
                st.evaluate_workout(
                    Character::Jason,
                    LEAD_MAN,
                    &workout,
                    WorkoutSignals {
                        pos: far_pos,
                        ..Default::default()
                    }
                ),
                WorkoutAction::None
            );
        }
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &workout,
                WorkoutSignals {
                    pos: far_pos,
                    ..Default::default()
                }
            ),
            WorkoutAction::Restore {
                items: casual.clone(),
                reason: "previous outfit",
                update_home_zone: None,
            }
        );
        assert!(!st.full_lock);
        assert!(st.locked_items.is_empty());

        // Shirtless swap (shirt stripped + sports shorts added) also triggers GameGymSwap, and
        // game swapping back to non-sports clothes after grace period ends the workout cleanly.
        assert_eq!(
            st.evaluate_workout(Character::Jason, LEAD_MAN, &casual, WorkoutSignals { pos: gym_pos, ..Default::default() }),
            WorkoutAction::None
        );
        assert!(matches!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &game_gym_shirtless,
                WorkoutSignals {
                    pos: gym_pos,
                    ..Default::default()
                }
            ),
            WorkoutAction::EquipWorkout {
                trigger: WorkoutTrigger::GameGymSwap,
                ..
            }
        ));
        for _ in 0..WORKOUT_SWAP_GRACE_TICKS {
            assert_eq!(
                st.evaluate_workout(
                    Character::Jason,
                    LEAD_MAN,
                    &workout,
                    WorkoutSignals {
                        pos: gym_pos,
                        ..Default::default()
                    }
                ),
                WorkoutAction::None
            );
        }
        // Game swaps player back to non-sports outfit while still standing near bench -> restores casual.
        let other_casual = vec![item(0x2002, 0), item(0x3001, 0), item(0x5002, 0), item(0x8001, 0)];
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &other_casual,
                WorkoutSignals {
                    pos: gym_pos,
                    ..Default::default()
                }
            ),
            WorkoutAction::Restore {
                items: casual.clone(),
                reason: "previous outfit",
                update_home_zone: None,
            }
        );

        // Lucia sports bra + sports base bottoms swap triggers GameGymSwap too!
        assert_eq!(
            st.evaluate_workout(Character::Lucia, LEAD_WOMAN, &casual, WorkoutSignals::default()),
            WorkoutAction::None
        );
        assert!(matches!(
            st.evaluate_workout(Character::Lucia, LEAD_WOMAN, &game_gym_lucia, WorkoutSignals::default()),
            WorkoutAction::EquipWorkout {
                trigger: WorkoutTrigger::GameGymSwap,
                ..
            }
        ));
    }

    #[test]
    fn workout_restore_respects_auto_home_and_outside_presets() {
        let mut st = workout_test_state();
        let home_outfit = vec![item(0x2001, 0), item(0x3001, 0), item(0x5001, 0), item(0x8001, 0)];
        let outside_outfit = vec![item(0x2002, 0), item(0x3001, 1), item(0x5002, 0), item(0x8001, 0)];
        let workout = vec![item(0x2004, 1), item(0x3003, 2), item(0x5001, 0), item(0x8001, 0)];
        st.auto_home_outside = true;
        st.homes = vec![Home::new(Vec3::new(0.0, 0.0, 0.0))];
        st.set_preset(Character::Jason, PresetKind::Home, home_outfit.clone());
        st.set_preset(Character::Jason, PresetKind::Outside, outside_outfit.clone());
        st.set_preset(Character::Jason, PresetKind::Workout, workout.clone());

        // 1. Workout inside Home -> restores Home preset.
        let at_home = Some(Vec3::new(2.0, 0.0, 0.0));
        assert!(matches!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &home_outfit,
                WorkoutSignals {
                    activity: true,
                    pos: at_home,
                    ..Default::default()
                }
            ),
            WorkoutAction::EquipWorkout { .. }
        ));
        for _ in 0..(WORKOUT_EXIT_TICKS - 1) {
            assert_eq!(
                st.evaluate_workout(
                    Character::Jason,
                    LEAD_MAN,
                    &workout,
                    WorkoutSignals {
                        pos: at_home,
                        ..Default::default()
                    }
                ),
                WorkoutAction::None
            );
        }
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &workout,
                WorkoutSignals {
                    pos: at_home,
                    ..Default::default()
                }
            ),
            WorkoutAction::Restore {
                items: home_outfit.clone(),
                reason: "Home",
                update_home_zone: Some(true),
            }
        );

        // 2. Workout at a public gym outside all Homes -> restores Outside preset.
        let at_gym = Some(Vec3::new(500.0, 500.0, 0.0));
        assert!(matches!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &outside_outfit,
                WorkoutSignals {
                    activity: true,
                    pos: at_gym,
                    ..Default::default()
                }
            ),
            WorkoutAction::EquipWorkout { .. }
        ));
        for _ in 0..(WORKOUT_EXIT_TICKS - 1) {
            assert_eq!(
                st.evaluate_workout(
                    Character::Jason,
                    LEAD_MAN,
                    &workout,
                    WorkoutSignals {
                        pos: at_gym,
                        ..Default::default()
                    }
                ),
                WorkoutAction::None
            );
        }
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &workout,
                WorkoutSignals {
                    pos: at_gym,
                    ..Default::default()
                }
            ),
            WorkoutAction::Restore {
                items: outside_outfit,
                reason: "Outside",
                update_home_zone: Some(false),
            }
        );
    }

    #[test]
    fn workout_gym_zone_debounce_mode_toggle_and_manual_suppress() {
        let mut st = workout_test_state();
        let casual = vec![item(0x2001, 0), item(0x3001, 0), item(0x5001, 0), item(0x8001, 0)];
        let workout = vec![item(0x2004, 1), item(0x3003, 2), item(0x5001, 0), item(0x8001, 0)];
        st.set_preset(Character::Jason, PresetKind::Workout, workout.clone());

        let gym_sig = WorkoutSignals {
            in_gym_zone: true,
            interior_hash: Some(0x1122_3344_5566_7788),
            ..Default::default()
        };

        // EquipmentOnly ignores gym interior entry (only triggers on equipment/activity).
        st.workout_mode = WorkoutMode::EquipmentOnly;
        for _ in 0..5 {
            assert_eq!(
                st.evaluate_workout(Character::Jason, LEAD_MAN, &casual, gym_sig),
                WorkoutAction::None
            );
        }

        // EquipmentAndGyms requires WORKOUT_ZONE_ENTER_TICKS (2) ticks before switching.
        st.workout_mode = WorkoutMode::EquipmentAndGyms;
        assert_eq!(
            st.evaluate_workout(Character::Jason, LEAD_MAN, &casual, gym_sig),
            WorkoutAction::None
        );
        assert_eq!(
            st.evaluate_workout(Character::Jason, LEAD_MAN, &casual, gym_sig),
            WorkoutAction::EquipWorkout {
                items: workout.clone(),
                trigger: WorkoutTrigger::GymZone,
            }
        );

        // Manual cancel while inside gym suppresses gym-zone re-entry until leaving...
        st.cancel_workout_session_for(Character::Jason, true);
        for _ in 0..4 {
            assert_eq!(
                st.evaluate_workout(Character::Jason, LEAD_MAN, &casual, gym_sig),
                WorkoutAction::None
            );
        }
        // ...but actively using gym equipment still switches immediately!
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &casual,
                WorkoutSignals {
                    activity: true,
                    ..gym_sig
                }
            ),
            WorkoutAction::EquipWorkout {
                items: workout,
                trigger: WorkoutTrigger::Activity,
            }
        );

        // Leaving the gym clears suppression.
        st.cancel_workout_session_for(Character::Jason, true);
        assert!(st.workout_suppressed_gym.get("jason").copied().unwrap_or(false));
        assert_eq!(
            st.evaluate_workout(Character::Jason, LEAD_MAN, &casual, WorkoutSignals::default()),
            WorkoutAction::None
        );
        assert!(!st.workout_suppressed_gym.get("jason").copied().unwrap_or(false));
    }

    #[test]
    fn workout_settings_gyms_and_dynamic_names_round_trip() {
        let mut st = workout_test_state();
        assert!(st.auto_workout);
        assert_eq!(st.workout_mode, WorkoutMode::EquipmentAndGyms);

        // Toggle indoor gym interior and outdoor spot.
        assert_eq!(st.toggle_mark_gym(Some(0xDEAD_BEEF_CAFE_BABE), Vec3::default()), Ok((true, true)));
        assert_eq!(st.toggle_mark_gym(None, Vec3::new(100.0, 200.0, 5.0)), Ok((true, false)));
        assert!(st.in_gym_zone(Some(0xDEAD_BEEF_CAFE_BABE), None));
        assert!(st.in_gym_zone(None, Some(Vec3::new(110.0, 200.0, 5.0))));
        assert!(!st.in_gym_zone(None, Some(Vec3::new(200.0, 200.0, 5.0))));

        // Persist & reload.
        st.auto_workout = false;
        st.workout_mode = WorkoutMode::EquipmentOnly;
        let mut store = MemStore::default();
        st.save_to(&mut store);

        let mut reloaded = workout_test_state();
        reloaded.load_from(&store);
        assert!(!reloaded.auto_workout);
        assert_eq!(reloaded.workout_mode, WorkoutMode::EquipmentOnly);
        assert_eq!(reloaded.gyms, st.gyms);

        // Removing existing gym interior toggles it off.
        assert_eq!(
            reloaded.toggle_mark_gym(Some(0xDEAD_BEEF_CAFE_BABE), Vec3::default()),
            Ok((false, true))
        );
        assert!(!reloaded.in_gym_zone(Some(0xDEAD_BEEF_CAFE_BABE), None));

        // Verified workout hashes & dynamic name filter.
        assert!(is_known_workout_hash(0xDE5B_B51D)); // GymBenchPress
        assert!(is_known_workout_hash(0xF5F1_BE35)); // GymTreadmill
        assert!(is_workout_activity_name("GymBenchPress"));
        assert!(is_workout_activity_name("AWARD_SWITCH_SCENE_WORKOUT_BENCH_001"));
        assert!(is_workout_activity_name("minigame_gym_pullup"));
        assert!(!is_workout_activity_name("s_f_x_aa_gymstaffhigh_00"));
        assert!(!is_workout_activity_name("GYM_MEMBERSHIP_UI"));
        assert!(!is_workout_activity_name("ambient_gym_guest"));
        assert!(!is_workout_activity_name("tattoo_gym_arm"));
    }

    #[test]
    fn home_five_metre_radius_and_exit_buffer_toggle() {
        let mut st = workout_test_state();
        st.homes = vec![Home {
            pos: Vec3::new(0.0, 0.0, 0.0),
            radius: 5.0, z_tolerance: None
        }];
        assert!(HOME_RADII.contains(&5.0));
        assert_eq!(st.homes[0].next_radius(), 10.0);

        // With Home Exit Buffer ON (default, +6 m): inside < 5 m, buffer band 5..=11 m, outside > 11 m.
        assert!(st.home_exit_buffer);
        st.in_home_zone = None;
        assert_eq!(st.home_switch(Vec3::new(4.9, 0.0, 0.0)), Some(true));
        st.in_home_zone = Some(true);
        assert_eq!(st.home_switch(Vec3::new(5.1, 0.0, 0.0)), None);
        assert_eq!(st.home_switch(Vec3::new(10.9, 0.0, 0.0)), None);
        assert_eq!(st.home_switch(Vec3::new(11.1, 0.0, 0.0)), Some(false));

        // With Home Exit Buffer OFF (0 m exact): leaving triggers immediately at >= 5.0 m!
        st.home_exit_buffer = false;
        st.in_home_zone = None;
        assert_eq!(st.home_switch(Vec3::new(4.9, 0.0, 0.0)), Some(true));
        st.in_home_zone = Some(true);
        assert_eq!(st.home_switch(Vec3::new(4.95, 0.0, 0.0)), None);
        assert_eq!(st.home_switch(Vec3::new(5.0, 0.0, 0.0)), Some(false));
        assert_eq!(st.home_switch(Vec3::new(5.05, 0.0, 0.0)), Some(false));
        st.in_home_zone = Some(false);
        assert_eq!(st.home_switch(Vec3::new(4.95, 0.0, 0.0)), Some(true));
    }

    #[test]
    fn home_switch_mode_both_home_only_and_outside_only() {
        let mut st = workout_test_state();
        st.auto_home_outside = true;
        st.home_exit_buffer = false;
        st.homes = vec![Home {
            pos: Vec3::new(0.0, 0.0, 0.0),
            radius: 5.0, z_tolerance: None
        }];

        let native_wardrobe = vec![item(0x2002, 3), item(0x3001, 2), item(0x5002, 1), item(0x7001, 5), item(0x8001, 0)];
        let home_preset = vec![item(0x2001, 0), item(0x3001, 0), item(0x5001, 0), item(0x7001, 0), item(0x8001, 0)];
        let outside_preset = vec![item(0x2002, 0), item(0x3001, 1), item(0x5002, 0), item(0x7001, 0), item(0x8001, 0)];
        st.set_preset(Character::Jason, PresetKind::Home, home_preset.clone());
        st.set_preset(Character::Jason, PresetKind::Outside, outside_preset.clone());

        let inside = Vec3::new(2.0, 0.0, 0.0);
        let outside = Vec3::new(6.0, 0.0, 0.0);

        // 1. Both (default): equips Home inside, Outside outside.
        assert_eq!(st.home_switch_mode, HomeSwitchMode::Both);
        assert_eq!(
            st.evaluate_home_switch(Character::Jason, LEAD_MAN, &native_wardrobe, inside),
            HomeSwitchAction::EquipPreset {
                kind: PresetKind::Home,
                items: home_preset.clone(),
            }
        );
        assert_eq!(
            st.evaluate_home_switch(Character::Jason, LEAD_MAN, &home_preset, outside),
            HomeSwitchAction::EquipPreset {
                kind: PresetKind::Outside,
                items: outside_preset.clone(),
            }
        );

        // 2. HomeOnly: captures live pre-home native wardrobe outfit on entry, equips Home
        //    (respecting Clothing Only without overwriting locked_items), and restores exact
        //    pre-home outfit when leaving!
        st.home_switch_mode = HomeSwitchMode::HomeOnly;
        st.clothing_only = true;
        st.in_home_zone = Some(false);
        st.locked_items = vec![item(0x2002, 9)];
        let entered = st.evaluate_home_switch(Character::Jason, LEAD_MAN, &native_wardrobe, inside);
        let expected_home_clothing_only = vec![
            item(0x2001, 0), // home shirt
            item(0x3001, 0), // home pants
            item(0x5001, 0), // home shoes
            item(0x7001, 5), // live hair preserved (Clothing Only!)
            item(0x8001, 0), // live head preserved
        ];
        assert_eq!(
            entered,
            HomeSwitchAction::EquipHomeOnly {
                items: expected_home_clothing_only.clone(),
            }
        );
        // Persisted locked_items was NOT overwritten!
        assert_eq!(st.locked_items, vec![item(0x2002, 9)]);
        assert!(st.home_only_sessions.contains_key("jason"));

        // Leaving Home restores the exact pre-home native wardrobe outfit (even if player got a haircut inside).
        let home_with_new_hair = vec![item(0x2001, 0), item(0x3001, 0), item(0x5001, 0), item(0x7001, 8), item(0x8001, 0)];
        let left = st.evaluate_home_switch(Character::Jason, LEAD_MAN, &home_with_new_hair, outside);
        let expected_restored = vec![
            item(0x2002, 3), // pre-home jacket restored
            item(0x3001, 2), // pre-home pants restored
            item(0x5002, 1), // pre-home boots restored
            item(0x7001, 8), // live hair preserved
            item(0x8001, 0), // live head preserved
        ];
        assert_eq!(left, HomeSwitchAction::RestorePreHome { items: expected_restored });
        assert!(!st.home_only_sessions.contains_key("jason"));

        // 3. OutsideOnly: entering Home does nothing (leaves native wardrobe untouched), leaving equips Outside.
        st.home_switch_mode = HomeSwitchMode::OutsideOnly;
        st.in_home_zone = Some(false);
        assert_eq!(
            st.evaluate_home_switch(Character::Jason, LEAD_MAN, &native_wardrobe, inside),
            HomeSwitchAction::None
        );
        assert_eq!(st.in_home_zone, Some(true));
        assert_eq!(
            st.evaluate_home_switch(Character::Jason, LEAD_MAN, &native_wardrobe, outside),
            HomeSwitchAction::EquipPreset {
                kind: PresetKind::Outside,
                items: outside_preset,
            }
        );
        assert_eq!(st.in_home_zone, Some(false));
    }

    #[test]
    fn home_only_interacts_cleanly_with_workout_and_other_protagonist() {
        let mut st = workout_test_state();
        st.auto_home_outside = true;
        st.home_switch_mode = HomeSwitchMode::HomeOnly;
        st.home_exit_buffer = false;
        st.homes = vec![Home {
            pos: Vec3::new(0.0, 0.0, 0.0),
            radius: 5.0, z_tolerance: None
        }];

        let jason_street = vec![item(0x2002, 3), item(0x3001, 2), item(0x5002, 1), item(0x8001, 0)];
        let jason_home = vec![item(0x2001, 0), item(0x3001, 0), item(0x5001, 0), item(0x8001, 0)];
        let jason_workout = vec![item(0x2004, 1), item(0x3003, 2), item(0x5001, 0), item(0x8001, 0)];
        let lucia_street = vec![item(0x2002, 7), item(0x3001, 4), item(0x5002, 2), item(0x8001, 0)];
        let lucia_home = vec![item(0x2001, 5), item(0x3001, 5), item(0x5001, 5), item(0x8001, 0)];
        st.set_preset(Character::Jason, PresetKind::Home, jason_home.clone());
        st.set_preset(Character::Jason, PresetKind::Workout, jason_workout.clone());
        st.set_preset(Character::Lucia, PresetKind::Home, lucia_home.clone());

        let inside = Vec3::new(2.0, 0.0, 0.0);
        let outside = Vec3::new(8.0, 0.0, 0.0);

        // Jason walks into Home in HomeOnly mode -> captures jason_street, equips jason_home.
        st.in_home_zone = Some(false);
        assert_eq!(
            st.evaluate_home_switch(Character::Jason, LEAD_MAN, &jason_street, inside),
            HomeSwitchAction::EquipHomeOnly { items: jason_home.clone() }
        );

        // Jason starts a home gym workout inside Home -> equips jason_workout.
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &jason_home,
                WorkoutSignals {
                    activity: true,
                    pos: Some(inside),
                    ..Default::default()
                }
            ),
            WorkoutAction::EquipWorkout {
                items: jason_workout.clone(),
                trigger: WorkoutTrigger::Activity,
            }
        );

        // Jason finishes workout while still inside Home -> restores Home preset, keeping jason_street!
        for _ in 0..(WORKOUT_EXIT_TICKS - 1) {
            assert_eq!(
                st.evaluate_workout(
                    Character::Jason,
                    LEAD_MAN,
                    &jason_workout,
                    WorkoutSignals {
                        pos: Some(inside),
                        ..Default::default()
                    }
                ),
                WorkoutAction::None
            );
        }
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &jason_workout,
                WorkoutSignals {
                    pos: Some(inside),
                    ..Default::default()
                }
            ),
            WorkoutAction::Restore {
                items: jason_home.clone(),
                reason: "Home",
                update_home_zone: Some(true),
            }
        );
        assert!(st.home_only_sessions.contains_key("jason"));

        // Lucia (other protagonist) independently enters Home in HomeOnly mode -> gets her own session!
        assert_eq!(
            st.other_lead_outfit(Character::Lucia, &lucia_street, Some(inside)),
            Some((lucia_home.clone(), "Home"))
        );
        assert!(st.home_only_sessions.contains_key("lucia"));
        assert!(st.home_only_sessions.contains_key("jason"));

        // Lucia walks out -> restores lucia_street without touching Jason's session!
        assert_eq!(
            st.other_lead_outfit(Character::Lucia, &lucia_home, Some(outside)),
            Some((lucia_street.clone(), "previous outfit"))
        );
        assert!(!st.home_only_sessions.contains_key("lucia"));
        assert!(st.home_only_sessions.contains_key("jason"));

        // Jason walks out of Home after his workout -> restores jason_street!
        assert_eq!(
            st.evaluate_home_switch(Character::Jason, LEAD_MAN, &jason_home, outside),
            HomeSwitchAction::RestorePreHome { items: jason_street.clone() }
        );
        assert!(!st.home_only_sessions.contains_key("jason"));

        // Also test: walking out of Home while finishing a workout in HomeOnly mode restores pre-home directly!
        assert_eq!(
            st.evaluate_home_switch(Character::Jason, LEAD_MAN, &jason_street, inside),
            HomeSwitchAction::EquipHomeOnly { items: jason_home.clone() }
        );
        assert!(matches!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &jason_home,
                WorkoutSignals {
                    activity: true,
                    pos: Some(inside),
                    ..Default::default()
                }
            ),
            WorkoutAction::EquipWorkout { .. }
        ));
        for _ in 0..(WORKOUT_EXIT_TICKS - 1) {
            assert_eq!(
                st.evaluate_workout(
                    Character::Jason,
                    LEAD_MAN,
                    &jason_workout,
                    WorkoutSignals {
                        pos: Some(outside),
                        ..Default::default()
                    }
                ),
                WorkoutAction::None
            );
        }
        assert_eq!(
            st.evaluate_workout(
                Character::Jason,
                LEAD_MAN,
                &jason_workout,
                WorkoutSignals {
                    pos: Some(outside),
                    ..Default::default()
                }
            ),
            WorkoutAction::Restore {
                items: jason_street,
                reason: "previous outfit",
                update_home_zone: Some(false),
            }
        );
        assert!(!st.home_only_sessions.contains_key("jason"));

        // OutsideOnly leaves the other protagonist untouched inside Home!
        st.home_switch_mode = HomeSwitchMode::OutsideOnly;
        assert_eq!(st.other_lead_outfit(Character::Lucia, &lucia_street, Some(inside)), None);
    }

    #[test]
    fn home_exit_buffer_and_switch_mode_persistence_round_trip() {
        let mut st = workout_test_state();
        assert!(st.home_exit_buffer);
        assert_eq!(st.home_switch_mode, HomeSwitchMode::Both);

        st.home_exit_buffer = false;
        st.home_switch_mode = HomeSwitchMode::HomeOnly;
        st.homes = vec![Home {
            pos: Vec3::new(12.5, -34.0, 4.0),
            radius: 5.0, z_tolerance: None
        }];
        let mut store = MemStore::default();
        st.save_to(&mut store);
        assert_eq!(store.get_bool(KEY_HOME_EXIT_BUFFER), Some(false));
        assert_eq!(store.get_str(KEY_HOME_SWITCH_MODE).as_deref(), Some("home_only"));
        assert_eq!(store.get_str(KEY_HOMES).as_deref(), Some("12.50,-34.00,4.00,5"));

        let mut reloaded = workout_test_state();
        reloaded.load_from(&store);
        assert!(!reloaded.home_exit_buffer);
        assert_eq!(reloaded.home_switch_mode, HomeSwitchMode::HomeOnly);
        assert_eq!(reloaded.homes, st.homes);

        // Cycle mode: HomeOnly -> OutsideOnly -> Both -> HomeOnly
        assert_eq!(HomeSwitchMode::Both.next(), HomeSwitchMode::HomeOnly);
        assert_eq!(HomeSwitchMode::HomeOnly.next(), HomeSwitchMode::OutsideOnly);
        assert_eq!(HomeSwitchMode::OutsideOnly.next(), HomeSwitchMode::Both);

        // OutsideOnly round-trip
        reloaded.home_switch_mode = HomeSwitchMode::OutsideOnly;
        reloaded.home_exit_buffer = true;
        reloaded.save_to(&mut store);
        let mut reloaded2 = workout_test_state();
        reloaded2.load_from(&store);
        assert!(reloaded2.home_exit_buffer);
        assert_eq!(reloaded2.home_switch_mode, HomeSwitchMode::OutsideOnly);
    }

    #[test]
    fn body_genital_hair_never_reverts_on_startup_save_load_or_character_switch() {
        let mut kept = kept_catalog();
        kept.insert(0x9003, 0xA228_CC57); // bodyhair
        kept.insert(0x9004, 0x2A7A_13A4); // bodygenitals
        kept.insert(0x9005, 0xC8BC_4E01); // bodygenitals2
        assert!(is_live_kept_kind(0x2A7A_13A4));
        assert!(is_live_kept_kind(0xC8BC_4E01));

        // 1. Fresh startup / save load: Lucia is shaved (no genitalhair / bodyhair on live ped),
        //    while her saved Home preset still has old genitalhair + bodyhair baked in.
        //    With empty KeptMemory (just loaded!), keep_live_kinds MUST NOT inject old hair!
        let shaved_lucia_live = vec![item(0x2001, 0), item(0x3001, 0), item(0x9004, 2)];
        let preset_with_old_hair = vec![
            item(0x2002, 1),
            item(0x3002, 0),
            item(0x9001, 7), // old genitalhair in preset
            item(0x9003, 3), // old bodyhair in preset
            item(0x9004, 1), // old genital shape in preset
        ];
        let fresh_memory = KeptMemory::new();
        let on_load = keep_live_kinds(&shaved_lucia_live, &preset_with_old_hair, &kept, &fresh_memory);
        assert!(!on_load.contains(&item(0x9001, 7)), "old genitalhair must NOT be re-added on load");
        assert!(!on_load.contains(&item(0x9003, 3)), "old bodyhair must NOT be re-added on load");
        assert!(on_load.contains(&item(0x9004, 2)), "live genital shape must win over preset");
        assert!(on_load.contains(&item(0x2002, 1)) && on_load.contains(&item(0x3002, 0)));

        // 2. Character switch (Jason <-> Lucia): per-model KeptTracker keeps BOTH characters'
        //    body/genital hair memory independently without wiping either one!
        let mut tracker = KeptTracker::default();
        let jason_styled = vec![item(0x2001, 0), item(0x3001, 0), item(0x9003, 5)];
        let lucia_shaved = vec![item(0x2002, 0), item(0x3002, 0)];
        tracker.observe(LEAD_MAN, &jason_styled, &kept);
        // Switch to Lucia -> observe shaved Lucia -> Jason's memory MUST stay intact!
        tracker.observe(LEAD_WOMAN, &lucia_shaved, &kept);
        assert_eq!(
            tracker.memory_for(LEAD_MAN).get(&0xA228_CC57),
            Some(&vec![item(0x9003, 5)]),
            "switching to Lucia must not wipe Jason's body hair memory"
        );
        // Lucia stays shaved even when equipping a preset containing old genitalhair.
        let lucia_target = keep_live_kinds(&lucia_shaved, &preset_with_old_hair, &kept, &tracker.memory_for(LEAD_WOMAN));
        assert!(!lucia_target.contains(&item(0x9001, 7)));
        assert!(!lucia_target.contains(&item(0x9003, 3)));

        // Switch back to Jason: suppose the character-switch outfit swap changed his clothes AND
        // stripped his bodyhair in the same tick -> Jason's retained memory restores it!
        let jason_force_swapped = vec![item(0x2003, 0), item(0x3002, 0)];
        tracker.observe(LEAD_MAN, &jason_force_swapped, &kept);
        let jason_restored = keep_live_kinds(
            &jason_force_swapped,
            &vec![item(0x2001, 0), item(0x3001, 0)],
            &kept,
            &tracker.memory_for(LEAD_MAN),
        );
        assert!(jason_restored.contains(&item(0x9003, 5)));
    }

    #[test]
    fn diff_only_preset_equip_skips_redundant_apply_when_already_wearing() {
        let mut st = workout_test_state();
        st.clothing_only = true;
        st.kept_kinds.insert(0x9001, 0x8C8F_5410); // genitalhair
        st.known_non_clothing.insert(0x9001);

        // Live ped already wears the exact clothing items of the Home preset, with different head
        // hair (0x1002) and shaved genital hair (absent).
        let live = vec![item(0x1002, 0), item(0x2001, 1), item(0x3001, 0), item(0x5001, 0)];
        let home_preset = vec![
            item(0x1001, 0), // old head hair (ignored in Clothing Only)
            item(0x2001, 1),
            item(0x3001, 0),
            item(0x5001, 0),
            item(0x9001, 4), // old genitalhair (never re-added)
        ];
        let (target, changed) = plan_preset_equip(&mut st, LEAD_WOMAN, &live, home_preset);
        assert_eq!(target, live);
        assert!(!changed, "must skip redundant apply when clothing already matches");

        // Changing even a single clothing piece reports changed=true and builds exact merged target.
        let outside_preset = vec![item(0x1001, 0), item(0x2002, 3), item(0x3001, 0), item(0x5001, 0)];
        let (target2, changed2) = plan_preset_equip(&mut st, LEAD_WOMAN, &live, outside_preset);
        assert!(changed2);
        assert!(target2.contains(&item(0x1002, 0)));
        assert!(target2.contains(&item(0x2002, 3)));
        assert!(!target2.contains(&item(0x2001, 1)));
    }

    #[test]
    fn dual_protagonist_gym_autoswitch_persists_protects_and_survives_char_switch() {
        let mut st = workout_test_state();
        let gym_int = 0x7777_8888_9999_AAAAu64;
        st.detected_gym_interiors.insert(gym_int);
        st.auto_home_outside = true;
        st.homes = vec![Home::new(Vec3::new(0.0, 0.0, 0.0))];
        st.other_lead = false; // Even with other_lead OFF, both protagonists switch at the gym!

        let jason_outside = vec![item(0x2001, 1), item(0x3001, 0), item(0x5001, 0), item(0x8001, 0)];
        let jason_workout = vec![item(0x2004, 1), item(0x3003, 2), item(0x5001, 0), item(0x8001, 0)];
        let lucia_outside = vec![item(0x2002, 2), item(0x3001, 1), item(0x5001, 0), item(0x8001, 0)];
        let lucia_workout = vec![item(0x2003, 3), item(0x3002, 1), item(0x5001, 0), item(0x8001, 0)];

        // 1. Save separate Workout presets for Jason and Lucia -> persist & reload cleanly.
        st.set_preset(Character::Jason, PresetKind::Outside, jason_outside.clone());
        st.set_preset(Character::Jason, PresetKind::Workout, jason_workout.clone());
        st.set_preset(Character::Lucia, PresetKind::Outside, lucia_outside.clone());
        st.set_preset(Character::Lucia, PresetKind::Workout, lucia_workout.clone());

        let mut store = MemStore::default();
        st.save_to(&mut store);
        assert!(store.get_str("outfit_lock.preset.jason.workout").is_some());
        assert!(store.get_str("outfit_lock.preset.lucia.workout").is_some());
        let mut reloaded = workout_test_state();
        reloaded.load_from(&store);
        assert_eq!(reloaded.preset(Character::Jason, PresetKind::Workout), jason_workout);
        assert_eq!(reloaded.preset(Character::Lucia, PresetKind::Workout), lucia_workout);
        assert!(reloaded.watches_other(), "dual workout presets activate companion gym watching");

        // 2. Both Jason (active) and Lucia (companion) walk into the gym together.
        let gym_pos = Vec3::new(500.0, 500.0, 10.0);
        let gym_sig = WorkoutSignals {
            activity: false,
            interior_hash: Some(gym_int),
            in_gym_zone: true,
            pos: Some(gym_pos),
            live_special: SpecialEvents::default(),
        };
        st.last_player_gym_context = Some((Some(gym_int), Some(gym_pos)));

        // Jason enters gym (2 ticks at 400ms cadence).
        assert_eq!(st.evaluate_workout(Character::Jason, LEAD_MAN, &jason_outside, gym_sig), WorkoutAction::None);
        assert_eq!(
            st.evaluate_workout(Character::Jason, LEAD_MAN, &jason_outside, gym_sig),
            WorkoutAction::EquipWorkout {
                items: jason_workout.clone(),
                trigger: WorkoutTrigger::GymZone,
            }
        );

        // Lucia (companion) enters the same gym -> switches to Lucia's Workout preset on tick 1!
        let lucia_enter = st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &lucia_outside, Some(gym_int), Some(gym_pos), false);
        assert_eq!(lucia_enter, Some((lucia_workout.clone(), "Workout", true)));
        assert!(st.has_workout_session(Character::Jason));
        assert!(st.has_workout_session(Character::Lucia));

        // 3. Even with `other_lead = true`, neither character's Outside preset fights their Workout preset!
        st.other_lead = true;
        assert_eq!(
            st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &lucia_workout, Some(gym_int), Some(gym_pos), false),
            None
        );

        // 4. Character switch mid-gym (Jason -> Lucia active, Jason becomes companion):
        //    BOTH workout sessions survive intact!
        assert_eq!(st.evaluate_workout(Character::Lucia, LEAD_WOMAN, &lucia_workout, gym_sig), WorkoutAction::None);
        assert_eq!(
            st.evaluate_other_lead(Character::Jason, LEAD_MAN, &jason_workout, Some(gym_int), Some(gym_pos), false),
            None
        );
        assert!(st.has_workout_session(Character::Jason));
        assert!(st.has_workout_session(Character::Lucia));

        // 5. Both leave the gym -> BOTH cleanly restore their respective Outside presets!
        let outside_pos = Vec3::new(600.0, 600.0, 10.0);
        let outside_sig = WorkoutSignals {
            activity: false,
            interior_hash: None,
            in_gym_zone: false,
            pos: Some(outside_pos),
            live_special: SpecialEvents::default(),
        };
        st.last_player_gym_context = None;

        // Active Lucia exits after WORKOUT_EXIT_TICKS.
        for _ in 0..(WORKOUT_EXIT_TICKS - 1) {
            assert_eq!(st.evaluate_workout(Character::Lucia, LEAD_WOMAN, &lucia_workout, outside_sig), WorkoutAction::None);
        }
        assert_eq!(
            st.evaluate_workout(Character::Lucia, LEAD_WOMAN, &lucia_workout, outside_sig),
            WorkoutAction::Restore {
                items: lucia_outside.clone(),
                reason: "Outside",
                update_home_zone: Some(false),
            }
        );

        // Companion Jason exits after OTHER_WORKOUT_EXIT_TICKS.
        assert_eq!(
            st.evaluate_other_lead(Character::Jason, LEAD_MAN, &jason_workout, None, Some(outside_pos), false),
            None
        );
        assert_eq!(
            st.evaluate_other_lead(Character::Jason, LEAD_MAN, &jason_workout, None, Some(outside_pos), false),
            Some((jason_outside, "Outside", true))
        );
        assert!(!st.has_workout_session(Character::Jason));
        assert!(!st.has_workout_session(Character::Lucia));
    }

    #[test]
    fn other_protagonist_autoswitch_does_not_strip_hat_glasses_or_mask_without_lock() {
        let mut core = Core::default();
        let hat = item(0x1001, 0);
        let glasses = item(0x6001, 0);
        let mask = item(0x6002, 0);
        let shirt_home = item(0x2001, 0);
        let shirt_out = item(0x2002, 0);
        let shirt_stale = item(0x2003, 0);
        let pants = item(0x3001, 0);
        let shoes = item(0x5001, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (hat.hash, 0x9925_C067),     // hats
            (glasses.hash, 0xD49A_5421), // shades
            (mask.hash, 0x7505_EF42),    // masks
            (shirt_home.hash, 0xB717_4333),
            (shirt_out.hash, 0xB82D_0DBA),
            (shirt_stale.hash, 0x3F50_F104),
            (pants.hash, 0x1D4C_528A),
            (shoes.hash, 0xD7C6_BADD),
        ]);
        let mut st = LockState::new(Rc::new(RefCell::new(core)));
        st.other_lead = true;
        st.auto_home_outside = true;
        st.full_lock = false;
        st.slot_locks = [false; 7];
        st.homes = vec![Home::new(Vec3::new(0.0, 0.0, 0.0))];

        let mut lucia_home = vec![shirt_home, pants, shoes];
        lucia_home.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut lucia_out = vec![shirt_out, pants, shoes];
        lucia_out.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut lucia_stale_lock = vec![shirt_stale, pants, shoes];
        lucia_stale_lock.sort_unstable_by_key(|i| (i.hash, i.variant));
        st.set_preset(Character::Lucia, PresetKind::Home, lucia_home.clone());
        st.set_preset(Character::Lucia, PresetKind::Outside, lucia_out.clone());
        // Even with a stale `lead_locks` entry from earlier preset equips:
        st.lead_locks.insert(Character::Lucia.key(), lucia_stale_lock);

        let inside = Vec3::new(2.0, 0.0, 0.0);
        let outside = Vec3::new(100.0, 0.0, 0.0);

        // 1. Both mode: Lucia enters Outside -> switches ONCE (intentional transition).
        assert_eq!(
            st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &lucia_home, None, Some(outside), false),
            Some((lucia_out.clone(), "Outside", true))
        );
        // Now the player equips a hat, glasses, and mask, and GTA VI mirrors them onto Lucia.
        // Without Full Lock or Slot Locks, steady-state ticks MUST NOT strip them!
        for gear in [hat, glasses, mask] {
            let mut cur_with_gear = lucia_out.clone();
            cur_with_gear.push(gear);
            cur_with_gear.sort_unstable_by_key(|i| (i.hash, i.variant));
            assert_eq!(
                st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &cur_with_gear, None, Some(outside), false),
                None,
                "companion auto-switch without lock must not strip mirrored gear {gear:?}"
            );
        }

        // 2. HomeOnly mode: Lucia enters Home -> switches to Home ONCE, leaves -> restores previous ONCE,
        //    and subsequent ticks outside Home never strip hat/glasses/mask or fall through to stale lead_locks!
        st.home_switch_mode = HomeSwitchMode::HomeOnly;
        st.other_in_home.clear();
        let mut lucia_native = vec![shirt_out, pants, shoes, glasses];
        lucia_native.sort_unstable_by_key(|i| (i.hash, i.variant));
        assert_eq!(
            st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &lucia_native, None, Some(inside), false),
            Some((lucia_home.clone(), "Home", true))
        );
        // Inside Home without lock: equipping a hat stays on.
        let mut home_with_hat = lucia_home.clone();
        home_with_hat.push(hat);
        home_with_hat.sort_unstable_by_key(|i| (i.hash, i.variant));
        assert_eq!(
            st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &home_with_hat, None, Some(inside), false),
            None
        );
        // Leaving Home restores pre-home outfit ONCE.
        assert_eq!(
            st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &lucia_home, None, Some(outside), false),
            Some((lucia_native.clone(), "previous outfit", true))
        );
        // Next tick outside Home with a mask equipped: stays untouched (never clobbered by stale lead_locks!).
        let mut native_with_mask = lucia_native.clone();
        native_with_mask.push(mask);
        native_with_mask.sort_unstable_by_key(|i| (i.hash, i.variant));
        assert_eq!(
            st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &native_with_mask, None, Some(outside), false),
            None
        );
    }

    #[test]
    fn other_protagonist_preserves_synced_quick_equip_hat_glasses_mask_under_lock() {
        let mut core = Core::default();
        let jason_cap = item(0x1001, 0);
        let lucia_hat = item(0x1003, 0);
        let helmet = item(0x1002, 0);
        let jason_shades = item(0x6001, 0);
        let lucia_shades = item(0x6011, 0);
        let jason_mask = item(0x6002, 0);
        let lucia_mask = item(0x6012, 0);
        let shirt_a = item(0x2001, 0);
        let shirt_b = item(0x2002, 0);
        let pants = item(0x3001, 0);
        let shoes = item(0x5001, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (jason_cap.hash, 0x9925_C067),    // hats
            (lucia_hat.hash, 0x9925_C067),    // hats
            (helmet.hash, 0x119F_1244),       // helmets (NOT quick-gear)
            (jason_shades.hash, 0xD49A_5421), // shades
            (lucia_shades.hash, 0xD49A_5421), // shades
            (jason_mask.hash, 0x7505_EF42),   // masks
            (lucia_mask.hash, 0x7505_EF42),   // masks
            (shirt_a.hash, 0xB717_4333),
            (shirt_b.hash, 0xB82D_0DBA),
            (pants.hash, 0x1D4C_528A),
            (shoes.hash, 0xD7C6_BADD),
        ]);
        let mut st = LockState::new(Rc::new(RefCell::new(core)));
        st.other_lead = true;
        st.full_lock = true;
        st.auto_home_outside = false;

        let mut jason_base = vec![shirt_a, pants, shoes];
        jason_base.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut lucia_locked = vec![shirt_a, pants, shoes];
        lucia_locked.sort_unstable_by_key(|i| (i.hash, i.variant));
        st.refresh_piece_slots_for(&[
            jason_cap,
            lucia_hat,
            helmet,
            jason_shades,
            lucia_shades,
            jason_mask,
            lucia_mask,
            shirt_a,
            shirt_b,
            pants,
            shoes,
        ]);
        st.lead_locks.insert(Character::Lucia.key(), lucia_locked.clone());

        // Baseline observation on Jason (no hat/glasses/mask equipped yet).
        st.core.borrow_mut().now = 1_000;
        st.observe_player_quick_gear(LEAD_MAN, &jason_base, 1_000);
        assert_eq!(st.player_equipped_quick_gear, 0);

        // If a random hat or motorcycle helmet appears on Lucia when Jason did NOT equip one,
        // Full Lock still removes it!
        let mut lucia_random_hat = lucia_locked.clone();
        lucia_random_hat.push(lucia_hat);
        lucia_random_hat.sort_unstable_by_key(|i| (i.hash, i.variant));
        assert_eq!(
            st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &lucia_random_hat, None, None, false),
            Some((lucia_locked.clone(), "locked outfit", false))
        );

        // Jason equips a hat, shades, and mask from the wheel -> GTA VI mirrors them onto Lucia.
        let mut now_ms = 2_000u64;
        for (p_gear, c_gear) in [
            (jason_cap, lucia_hat),
            (jason_shades, lucia_shades),
            (jason_mask, lucia_mask),
        ] {
            now_ms += 10_000;
            st.core.borrow_mut().now = now_ms;
            let mut jason_with = jason_base.clone();
            jason_with.push(p_gear);
            jason_with.sort_unstable_by_key(|i| (i.hash, i.variant));
            st.observe_player_quick_gear(LEAD_MAN, &jason_with, now_ms);

            let mut lucia_with = lucia_locked.clone();
            lucia_with.push(c_gear);
            lucia_with.sort_unstable_by_key(|i| (i.hash, i.variant));
            assert_eq!(
                st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &lucia_with, None, None, false),
                None,
                "companion locked outfit must keep synced quick-equip gear {c_gear:?} while main player wears {p_gear:?}"
            );

            // Even if Lucia's shirt simultaneously drifts, restoring her shirt preserves her synced gear!
            let mut lucia_drifted = vec![shirt_b, pants, shoes, c_gear];
            lucia_drifted.sort_unstable_by_key(|i| (i.hash, i.variant));
            assert_eq!(
                st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &lucia_drifted, None, None, false),
                Some((lucia_with.clone(), "locked outfit", false))
            );

            // Forced motorcycle helmet on Lucia is STILL removed even while Jason wears a hat!
            let mut lucia_helmet = lucia_locked.clone();
            lucia_helmet.push(helmet);
            lucia_helmet.sort_unstable_by_key(|i| (i.hash, i.variant));
            assert_eq!(
                st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &lucia_helmet, None, None, false),
                Some((lucia_locked.clone(), "locked outfit", false))
            );

            // Jason takes off the gear -> within QUICK_GEAR_UNEQUIP_GRACE_MS, companion stays
            // undisturbed while GTA VI finishes her native unequip animation (zero redundant rebuild!).
            now_ms += 1_000;
            st.core.borrow_mut().now = now_ms;
            st.observe_player_quick_gear(LEAD_MAN, &jason_base, now_ms);
            assert_eq!(st.player_equipped_quick_gear, 0);
            st.core.borrow_mut().now = now_ms + 1_000;
            assert_eq!(
                st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &lucia_with, None, None, false),
                None,
                "unequip grace window prevents redundant companion ped rebuild mid-animation"
            );

            // Once the grace window expires, if stray gear somehow remained on Lucia, Full Lock cleans it up.
            st.core.borrow_mut().now = now_ms + QUICK_GEAR_UNEQUIP_GRACE_MS;
            assert_eq!(
                st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &lucia_with, None, None, false),
                Some((lucia_locked.clone(), "locked outfit", false))
            );
        }

        // Rebase during post-apply cooldown (e.g. Outfit Lock itself equipping a preset with a cap)
        // must NOT falsely flag quick-equip gear as manually equipped.
        let mut jason_preset_with_cap = jason_base.clone();
        jason_preset_with_cap.push(jason_cap);
        jason_preset_with_cap.sort_unstable_by_key(|i| (i.hash, i.variant));
        st.rebase_player_quick_gear(LEAD_MAN, &jason_preset_with_cap);
        assert_eq!(st.player_equipped_quick_gear, 0);
    }

    #[test]
    fn keep_anchor_accessory_prevents_zero_clothing_reset_and_persists() {
        let mut core = Core::default();
        let body_skin = item(0x9001, 0);
        let genital_hair = item(0x9002, 0);
        let hair = item(0x8001, 0);
        let ring = item(0x6001, 0);
        let necklace = item(0x6002, 0);
        let earring = item(0x6003, 0);
        let backpack = item(0x6004, 0);
        let shirt = item(0x2001, 0);
        let jeans = item(0x3001, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (body_skin.hash, 0x0000_0001),    // body (non-clothing)
            (genital_hair.hash, 0x8C8F_5410), // genitalhair (body hair, non-clothing)
            (hair.hash, 0x864B_03AE),         // hair (non-clothing)
            (ring.hash, 0x7939_AA29),         // rings (prio 0 — tiniest anchor)
            (necklace.hash, 0x284F_1925),     // necklaces (prio 4)
            (earring.hash, 0xCC22_98F7),      // piercinginvearlobes (prio 5)
            (backpack.hash, 0xA0D2_7180),     // backpacks (bulky — never picked as anchor)
            (shirt.hash, 0xB717_4333),        // tshirts
            (jeans.hash, 0x1D4C_528A),        // pants
        ]);
        let mut st = LockState::new(Rc::new(RefCell::new(core)));
        assert!(st.keep_anchor_accessory, "Keep Anchor Accessory defaults to ON");

        // Persistence round-trip (false -> true).
        let mut store = MemStore::default();
        st.keep_anchor_accessory = false;
        st.save_to(&mut store);
        assert_eq!(store.get_bool(KEY_KEEP_ANCHOR), Some(false));
        let mut reloaded = test_state();
        reloaded.load_from(&store);
        assert!(!reloaded.keep_anchor_accessory);
        st.keep_anchor_accessory = true;
        st.save_to(&mut store);
        reloaded.load_from(&store);
        assert!(reloaded.keep_anchor_accessory);

        let all = [body_skin, genital_hair, hair, ring, necklace, earring, backpack, shirt, jeans];
        st.refresh_piece_slots_for(&all);

        // 1. Outfit already wearing clothing OR a piercing/earring -> complete NO-OP.
        let mut clothed = vec![body_skin, hair, shirt, jeans];
        clothed.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut target_clothed = clothed.clone();
        st.ensure_anchor_accessory(LEAD_WOMAN, &clothed, &mut target_clothed);
        assert_eq!(target_clothed, clothed);

        let mut bare_with_earring = vec![body_skin, genital_hair, hair, earring];
        bare_with_earring.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut target_earring = bare_with_earring.clone();
        st.ensure_anchor_accessory(LEAD_WOMAN, &bare_with_earring, &mut target_earring);
        assert_eq!(target_earring, bare_with_earring);

        // 2. Equipping a 0-clothing bare Home preset while currently wearing shirt + jeans + ring + necklace:
        //    spares ONLY the tiniest accessory (ring, prio 0) so GTA VI won't force default jeans+tank!
        let mut bare_preset = vec![body_skin, genital_hair, hair];
        bare_preset.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut cur_dressed = vec![body_skin, genital_hair, hair, ring, necklace, backpack, shirt, jeans];
        cur_dressed.sort_unstable_by_key(|i| (i.hash, i.variant));
        st.observe_anchor_accessory(LEAD_WOMAN, &cur_dressed);
        let (planned, changed) = plan_preset_equip(&mut st, LEAD_WOMAN, &cur_dressed, bare_preset.clone());
        assert!(changed);
        let mut expected_bare_anchored = vec![body_skin, genital_hair, hair, ring];
        expected_bare_anchored.sort_unstable_by_key(|i| (i.hash, i.variant));
        assert_eq!(planned, expected_bare_anchored, "must spare ring (not shirt/jeans/backpack)");

        // 3. When already wearing the anchored bare outfit, re-planning or steady-state lock is a NO-OP (zero loop!).
        let (planned_again, changed_again) = plan_preset_equip(&mut st, LEAD_WOMAN, &expected_bare_anchored, bare_preset.clone());
        assert_eq!(planned_again, expected_bare_anchored);
        assert!(!changed_again);

        // 4. If GTA VI forces default jeans + shirt (stripping the ring) onto a locked 0-clothing companion,
        //    other_lead_target restores bare + remembered ring (NOT jeans/shirt!).
        st.full_lock = true;
        st.other_lead = true;
        st.lead_locks.insert(Character::Lucia.key(), bare_preset.clone());
        let mut forced_default = vec![body_skin, genital_hair, hair, shirt, jeans];
        forced_default.sort_unstable_by_key(|i| (i.hash, i.variant));
        assert_eq!(
            st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &forced_default, None, None, false),
            Some((expected_bare_anchored.clone(), "locked outfit", false))
        );
        // Once restored to bare + ring, subsequent companion ticks are NO-OPs!
        assert_eq!(
            st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &expected_bare_anchored, None, None, false),
            None
        );

        // 5. Turning Keep Anchor Accessory OFF allows pure 0-clothing outfits cleanly.
        st.keep_anchor_accessory = false;
        let (planned_off, _) = plan_preset_equip(&mut st, LEAD_WOMAN, &cur_dressed, bare_preset.clone());
        assert_eq!(planned_off, bare_preset);
    }

    #[test]
    fn pre_worn_quick_gear_unequip_arms_companion_grace_window() {
        let mut core = Core::default();
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (0x4101, 0x9925_C067), // hat
            (0x4102, 0xD49A_5421), // shades
            (0x4103, 0x7505_EF42), // mask
            (0x4104, 0xB717_4333), // tshirt
        ]);
        let mut st = LockState::new(Rc::new(RefCell::new(core)));
        let hat = item(0x4101, 1);
        let shades = item(0x4102, 1);
        let mask = item(0x4103, 1);
        let shirt = item(0x4104, 1);
        let mut initial = vec![hat, shades, mask, shirt];
        initial.sort_unstable_by_key(|i| (i.hash, i.variant));
        st.refresh_piece_slots_for(&initial);

        // Initial observation on save load / startup: player is ALREADY wearing hat + shades + mask.
        st.core.borrow_mut().now = 10_000;
        st.observe_player_quick_gear(LEAD_MAN, &initial, 10_000);
        assert_eq!(st.active_player_quick_gear_mask(), 0);

        // Player takes off the pre-worn hat & shades: companion grace window MUST arm immediately!
        let mut unequipped = vec![mask, shirt];
        unequipped.sort_unstable_by_key(|i| (i.hash, i.variant));
        st.core.borrow_mut().now = 10_400;
        st.observe_player_quick_gear(LEAD_MAN, &unequipped, 10_400);
        let mask_now = st.active_player_quick_gear_mask();
        assert_ne!(mask_now & (QuickGearGroup::Hat as u8), 0, "pre-worn hat unequip must arm grace");
        assert_ne!(mask_now & (QuickGearGroup::Glasses as u8), 0, "pre-worn shades unequip must arm grace");
        assert_eq!(mask_now & (QuickGearGroup::Mask as u8), 0, "still-worn pre-existing mask not falsely flagged");

        // After QUICK_GEAR_UNEQUIP_GRACE_MS elapses, grace cleanly expires.
        st.core.borrow_mut().now = 10_400 + QUICK_GEAR_UNEQUIP_GRACE_MS;
        assert_eq!(st.active_player_quick_gear_mask(), 0);
    }

    #[test]
    fn home_elevation_z_bounds_reject_lobby_and_garage_and_support_unlimited_2d() {
        let mut st = test_state();
        st.auto_home_outside = true;
        // Apartment marker on floor 3 at z = 30.0, horizontal radius 18 m, default Z tolerance ±3.5 m.
        let apt = Home {
            pos: Vec3::new(100.0, 200.0, 30.0),
            radius: 18.0, z_tolerance: None
        };
        st.homes = vec![apt];
        assert_eq!(st.home_z_tolerance, DEFAULT_HOME_Z_TOLERANCE);

        // Same floor inside apartment -> inside Home.
        assert_eq!(st.home_switch(Vec3::new(105.0, 200.0, 31.5)), Some(true));
        st.in_home_zone = Some(true);

        // Still on same floor within Z tolerance + 1 m exit buffer (dz = 4.2 m) -> stays inside.
        assert_eq!(st.home_switch(Vec3::new(105.0, 200.0, 25.8)), None);

        // Down in lobby (z = 22.0, dz = 8.0 m) or underground garage (z = 12.0, dz = 18.0 m),
        // even directly beneath the marker (xy = 0 m!) -> cleanly switches to Outside!
        assert_eq!(st.home_switch(Vec3::new(100.0, 200.0, 22.0)), Some(false));
        assert_eq!(st.home_switch(Vec3::new(100.0, 200.0, 12.0)), Some(false));
        assert_eq!(st.home_at(Vec3::new(100.0, 200.0, 12.0)), None);

        // Rooftop above (z = 38.0, dz = 8.0 m) -> outside!
        assert_eq!(st.home_switch(Vec3::new(100.0, 200.0, 38.0)), Some(false));

        // Turning Home Exit Buffer OFF triggers immediately past exact Z tolerance (dz = 3.6 m > 3.5 m).
        st.home_exit_buffer = false;
        assert_eq!(st.home_switch(Vec3::new(100.0, 200.0, 26.4)), Some(false));

        // Switching Home Elevation to Unlimited (0.0 = 2D) matches lobby & garage directly below.
        st.home_z_tolerance = 0.0;
        st.in_home_zone = Some(false);
        assert_eq!(st.home_switch(Vec3::new(100.0, 200.0, 12.0)), Some(true));
        assert_eq!(st.home_at(Vec3::new(100.0, 200.0, 12.0)), Some(0));

        // Cycling through HOME_Z_TOLERANCES wraps cleanly back to 2.0 -> ... -> 0.0 -> 2.0.
        let mut cur = HOME_Z_TOLERANCES[0];
        for &expected in &HOME_Z_TOLERANCES[1..] {
            cur = next_home_z_tolerance(cur);
            assert_eq!(cur, expected);
        }
        assert_eq!(next_home_z_tolerance(0.0), HOME_Z_TOLERANCES[0]);

        // Persistence round-trip for home_z_tolerance.
        st.home_z_tolerance = 4.0;
        let mut store = MemStore::default();
        st.save_to(&mut store);
        assert_eq!(store.get_str(KEY_HOME_Z_TOLERANCE).as_deref(), Some("4.0"));
        let mut reloaded = test_state();
        reloaded.load_from(&store);
        assert_eq!(reloaded.home_z_tolerance, 4.0);
        assert_eq!(parse_z_tolerance("unlimited"), Some(0.0));
        assert_eq!(parse_z_tolerance("2d"), Some(0.0));
        assert_eq!(parse_z_tolerance("3.5"), Some(3.5));

        // Outdoor gym also respects home_z_tolerance.
        let outdoor_gym = GymZone::Outdoor {
            pos: Vec3::new(50.0, 50.0, 20.0),
            radius: 25.0,
        };
        assert!(outdoor_gym.contains_outdoor_3d(Vec3::new(55.0, 50.0, 22.0), 0.0, 3.5));
        assert!(!outdoor_gym.contains_outdoor_3d(Vec3::new(55.0, 50.0, 10.0), 0.0, 3.5));
        assert!(outdoor_gym.contains_outdoor_3d(Vec3::new(55.0, 50.0, 10.0), 0.0, 0.0));
    }

    #[test]
    fn independent_special_toggles_and_legacy_migration() {
        // 1. Legacy `outfit_lock.allow_special = false` migrates cleanly to all 4 toggles = false.
        let mut legacy_store = MemStore::default();
        legacy_store.set_bool("outfit_lock.allow_special", false);
        let mut migrated = test_state();
        migrated.load_from(&legacy_store);
        assert!(!migrated.allow_shower);
        assert!(!migrated.allow_towel);
        assert!(!migrated.allow_swim);
        assert!(!migrated.allow_sleep);

        // 2. Individual overrides persist independently without clobbering each other.
        migrated.allow_shower = true;
        migrated.allow_towel = false;
        migrated.allow_swim = true;
        migrated.allow_sleep = false;
        let mut store = MemStore::default();
        migrated.save_to(&mut store);
        let mut reloaded = test_state();
        reloaded.load_from(&store);
        assert!(reloaded.allow_shower);
        assert!(!reloaded.allow_towel);
        assert!(reloaded.allow_swim);
        assert!(!reloaded.allow_sleep);

        // 3. Each category (Shower, Towel, Swim, Sleep) is gated strictly by its own toggle.
        let mut core = Core::default();
        let towel = item(GARMENT_TOWELSHOWER_MR1, 0);
        let swimsuit = item(0x5501, 0);
        let goggles = item(0x5502, 0);
        let shirt = item(0x2001, 0);
        let pants = item(0x3001, 0);
        let shoes = item(0x5001, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (towel.hash, KIND_TOWEL),
            (swimsuit.hash, KIND_SWIMSUIT),
            (goggles.hash, KIND_GOGGLES),
            (shirt.hash, 0xB717_4333),
            (pants.hash, 0x1D4C_528A),
            (shoes.hash, 0xD7C6_BADD),
        ]);
        let mut st = LockState::new(Rc::new(RefCell::new(core)));
        st.refresh_piece_slots_for(&[towel, swimsuit, goggles, shirt, pants, shoes]);

        let bare_shower = vec![item(0x9001, 0)]; // <= 2 items
        let wearing_towel = vec![towel, item(0x9001, 0), item(0x9002, 0)];
        let wearing_swim = vec![swimsuit, item(0x9001, 0), item(0x9002, 0)];
        let wearing_regular = vec![shirt, pants, shoes];
        let live_sleep = SpecialEvents {
            sleep: true,
            ..SpecialEvents::default()
        };
        let live_shower = SpecialEvents {
            shower: true,
            ..SpecialEvents::default()
        };

        // Shower only ON -> bare shower & live shower scene allowed; towel/swim/sleep blocked.
        st.allow_shower = true;
        st.allow_towel = false;
        st.allow_swim = false;
        st.allow_sleep = false;
        assert!(st.special_allowed_for(&bare_shower, SpecialEvents::default()));
        assert!(st.special_allowed_for(&wearing_regular, live_shower));
        assert!(!st.special_allowed_for(&wearing_towel, SpecialEvents::default()));
        assert!(!st.special_allowed_for(&wearing_swim, SpecialEvents::default()));
        assert!(!st.special_allowed_for(&wearing_regular, live_sleep));

        // Towel only ON -> towel allowed; bare shower/swim/sleep blocked.
        st.allow_shower = false;
        st.allow_towel = true;
        assert!(st.special_allowed_for(&wearing_towel, SpecialEvents::default()));
        assert!(!st.special_allowed_for(&bare_shower, SpecialEvents::default()));
        assert!(!st.special_allowed_for(&wearing_swim, SpecialEvents::default()));
        assert!(!st.special_allowed_for(&wearing_regular, live_sleep));

        // Swim only ON -> swimsuit & goggles allowed; others blocked.
        st.allow_towel = false;
        st.allow_swim = true;
        assert!(st.special_allowed_for(&wearing_swim, SpecialEvents::default()));
        assert!(st.special_allowed_for(&[goggles, shirt, pants], SpecialEvents::default()));
        assert!(!st.special_allowed_for(&wearing_towel, SpecialEvents::default()));
        assert!(!st.special_allowed_for(&wearing_regular, live_sleep));

        // Sleep only ON -> sleepwear / sleep action allowed; others blocked.
        st.allow_swim = false;
        st.allow_sleep = true;
        assert!(st.special_allowed_for(&wearing_regular, live_sleep));
        assert!(!st.special_allowed_for(&wearing_swim, SpecialEvents::default()));
        assert!(!st.special_allowed_for(&wearing_towel, SpecialEvents::default()));
        assert!(!st.special_allowed_for(&bare_shower, SpecialEvents::default()));

        // Dynamic activity name matcher catches sleep/shower and rejects false positives.
        assert_eq!(special_activity_kind_from_name("AWARD_ACTION_SLEEP_001"), (false, true));
        assert_eq!(special_activity_kind_from_name("AWARD_ACTION_SHOWER_001"), (true, false));
        assert_eq!(special_activity_kind_from_name("GARMENT_S01_TOWELSHOWER_MR1_002_001"), (false, false));
        assert_eq!(special_activity_kind_from_name("ambient_sleeper_ped"), (false, false));
    }

    #[test]
    fn equipment_only_workout_activates_and_restores_for_off_character() {
        let mut core = Core::default();
        let l_head = item(0x9101, 0);
        let l_shirt = item(0x2101, 0);
        let l_pants = item(0x3101, 0);
        let l_gym_top = item(0x2199, 0);
        let l_gym_shorts = item(0x3199, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (l_shirt.hash, 0xB717_4333),
            (l_pants.hash, 0x1D4C_528A),
            (l_gym_top.hash, 0xB717_4333),
            (l_gym_shorts.hash, 0x1D4C_528A),
        ]);
        let mut st = LockState::new(Rc::new(RefCell::new(core)));
        st.auto_workout = true;
        st.workout_mode = WorkoutMode::EquipmentOnly;
        st.other_lead = false; // Must work even with other_lead OFF!
        st.home_z_tolerance = 3.5;

        let lucia_street = vec![l_shirt, l_pants, l_head];
        let lucia_workout = vec![l_gym_top, l_gym_shorts, l_head];
        st.set_preset(Character::Lucia, PresetKind::Workout, lucia_workout.clone());

        let gym_int = Some(0x1122_3344_5566_7788u64);
        st.detected_gym_interiors.insert(0x1122_3344_5566_7788u64);
        let gym_pos = Some(Vec3::new(100.0, 200.0, 10.0));

        // 1. Simply walking into a public gym with EquipmentOnly selected must NOT switch Lucia.
        st.last_player_gym_context = Some((gym_int, gym_pos));
        st.last_player_workout_context = None;
        for _ in 0..4 {
            assert_eq!(
                st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &lucia_street, gym_int, gym_pos, false),
                None,
                "EquipmentOnly must not switch companion on gym interior alone"
            );
        }

        // 2. Active player starts using gym equipment on a DIFFERENT floor (Δz = 7 m > 3.5 m)
        //    outside the same interior -> must NOT trigger companion.
        st.last_player_workout_context = Some((None, Some(Vec3::new(100.0, 200.0, 17.0))));
        assert_eq!(
            st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &lucia_street, None, gym_pos, false),
            None,
            "companion on a different floor must not trigger"
        );

        // 3. Active player starts using gym equipment right next to Lucia (same interior OR
        //    within 25 m & Z tolerance) -> Lucia immediately switches to her Workout preset!
        st.last_player_workout_context = Some((gym_int, gym_pos));
        let equipped = st
            .evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &lucia_street, gym_int, gym_pos, false)
            .expect("companion must switch to Workout in EquipmentOnly mode when active player works out");
        assert_eq!(equipped.0, lucia_workout);
        assert_eq!(equipped.1, "Workout");
        assert!(equipped.2, "workout equip is an intentional transition");
        assert!(st.has_workout_session(Character::Lucia));

        // 4. Equipment workout ends -> after exit hysteresis ticks, Lucia cleanly restores her street outfit!
        st.last_player_workout_context = None;
        let mut restored = None;
        for _ in 0..=(OTHER_WORKOUT_EXIT_TICKS + 2) {
            if let Some(res) = st.evaluate_other_lead(Character::Lucia, LEAD_WOMAN, &lucia_workout, gym_int, gym_pos, false) {
                restored = Some(res);
                break;
            }
        }
        let (restored_items, reason, intentional) = restored.expect("companion must restore after equipment workout ends");
        assert_eq!(restored_items, lucia_street);
        assert_eq!(reason, "previous outfit");
        assert!(intentional);
        assert!(!st.has_workout_session(Character::Lucia));
    }

    #[test]
    fn forced_multi_slot_swap_detects_apartment_threshold_and_ignores_quick_gear() {
        let mut core = Core::default();
        let body = item(0x9001, 0);
        let hair = item(0x9002, 0);
        let hair_tucked = item(0x9003, 0);
        let necklace = item(0x6001, 0);
        let hat = item(0x1001, 0);
        let glasses = item(0x1002, 0);
        let shirt = item(0x2001, 0);
        let pants = item(0x3001, 0);
        let shoes = item(0x5001, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (hat.hash, 0xAF0B_EE3D),
            (glasses.hash, 0x0CF9_839C),
            (shirt.hash, 0xB717_4333),
            (pants.hash, 0x1D4C_528A),
            (shoes.hash, 0xD7C6_BADD),
            (necklace.hash, 0x9F16_A225),
        ]);
        let mut st = LockState::new(Rc::new(RefCell::new(core)));
        st.refresh_piece_slots_for(&[body, hair, hair_tucked, necklace, hat, glasses, shirt, pants, shoes]);

        let home_bare = vec![body, hair, necklace];
        let apartment_forced_default = vec![body, hair, necklace, shirt, pants, shoes];
        let quick_hat_and_tuck = vec![body, hair_tucked, necklace, hat];
        let quick_glasses = vec![body, hair, necklace, glasses];
        let single_shirt_wardrobe = vec![body, hair, necklace, shirt];

        assert!(
            st.is_forced_multi_slot_swap(&home_bare, &apartment_forced_default),
            "forced doorway default swap (shirt + pants + shoes) must be caught"
        );
        assert!(
            !st.is_forced_multi_slot_swap(&home_bare, &quick_hat_and_tuck),
            "quick-equip hat + hair tuck must NOT be treated as a forced swap"
        );
        assert!(
            !st.is_forced_multi_slot_swap(&home_bare, &quick_glasses),
            "quick-equip glasses must NOT be treated as a forced swap"
        );
        assert!(
            !st.is_forced_multi_slot_swap(&home_bare, &single_shirt_wardrobe),
            "single-item Wardrobe shirt edit must NOT be treated as a forced swap"
        );
    }

    #[test]
    fn prewarm_slot_tracking_prevents_accessory_churn_and_invalidates_on_preset_edit() {
        let mut st = LockState::new(Rc::new(RefCell::new(Core::default())));
        let jason_key = Character::Jason.key();
        let home_tag = PresetKind::Home as u8;

        // Before pre-warming (or when cache is empty), slot is eligible to pre-warm.
        assert!(st.should_prewarm_slot(&jason_key, home_tag, 0));
        assert!(st.should_prewarm_slot(&jason_key, home_tag, 1));

        // Once pre-warmed, manually adding/removing hats, glasses, or masks (hair-tuck)
        // must NOT trigger redundant re-prewarming while the prepared cache is resident.
        st.mark_prewarmed_slot(&jason_key, home_tag);
        assert!(
            !st.should_prewarm_slot(&jason_key, home_tag, 1),
            "already-warmed Home preset must not re-stream on accessory/hair-tuck edits"
        );
        // Editing/saving the Home preset invalidates its pre-warmed slot cleanly.
        st.set_preset(Character::Jason, PresetKind::Home, vec![item(0x2001, 0)]);
        assert!(
            st.should_prewarm_slot(&jason_key, home_tag, 1),
            "editing a preset must invalidate its pre-warmed slot"
        );
    }

    #[test]
    fn companion_quick_gear_preserves_hair_tuck_and_beard_trim_without_rebuild() {
        let mut core = Core::default();
        let body = item(0x9001, 0);
        let hair = item(0x9002, 0);
        let hair_tucked = item(0x9003, 0);
        let beard = item(0x9004, 0);
        let beard_trimmed = item(0x9005, 0);
        let shirt = item(0x2001, 0);
        let pants = item(0x3001, 0);
        let hat = item(0x1001, 0);
        let mask = item(0x1002, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (hair.hash, 0x864B_03AE),          // hair
            (hair_tucked.hash, 0x864B_03AE),   // hair
            (beard.hash, 0x44D2_709F),         // beard
            (beard_trimmed.hash, 0x44D2_709F), // beard
            (shirt.hash, 0xB717_4333),         // tshirts
            (pants.hash, 0x1D4C_528A),         // pants
            (hat.hash, 0x9925_C067),           // hats
            (mask.hash, 0x7505_EF42),          // masks
        ]);
        let mut st = LockState::new(Rc::new(RefCell::new(core)));
        st.refresh_piece_slots_for(&[body, hair, hair_tucked, beard, beard_trimmed, shirt, pants, hat, mask]);
        st.enabled = true;
        st.full_lock = true;
        st.clothing_only = false; // Full outfit lock (even hair/beard locked normally)
        st.other_lead = true;

        let lucia_base = vec![body, shirt, pants];
        let mut lucia_with_mask = vec![mask, shirt, pants, body];
        lucia_with_mask.sort_unstable_by_key(|i| (i.hash, i.variant));

        let mut jason_locked = vec![shirt, pants, body, hair, beard];
        jason_locked.sort_unstable_by_key(|i| (i.hash, i.variant));
        st.lead_locks.insert(Character::Jason.key(), jason_locked);

        // Baseline observation on Lucia (no gear).
        st.observe_player_quick_gear(LEAD_WOMAN, &lucia_base, 1_000);
        // Lucia equips a mask -> GTA VI mirrors mask onto Jason AND tucks Jason's hair + trims beard!
        st.observe_player_quick_gear(LEAD_WOMAN, &lucia_with_mask, 1_400);
        let mut jason_cur_with_mask_and_tuck = vec![mask, shirt, pants, body, hair_tucked, beard_trimmed];
        jason_cur_with_mask_and_tuck.sort_unstable_by_key(|i| (i.hash, i.variant));

        // Companion watcher MUST return None (zero redundant ped rebuild hitch!).
        assert_eq!(
            st.evaluate_other_lead(Character::Jason, LEAD_MAN, &jason_cur_with_mask_and_tuck, None, None, false),
            None,
            "companion quick-gear must preserve hair-tuck & beard-trim without triggering a ped rebuild"
        );
    }

    #[test]
    fn wearing_cache_hits_on_unchanged_outfit_and_invalidates_on_change() {
        let mut cache = WearingCache::default();
        let outfit_a = vec![item(0x1001, 0), item(0x2002, 1)];
        let outfit_b = vec![item(0x1001, 0), item(0x2002, 1), item(0x3003, 0)];
        let sig_a = items_signature(&outfit_a);
        let sig_b = items_signature(&outfit_b);
        assert_ne!(sig_a, sig_b);

        assert_eq!(cache.get(0x10000, sig_a), None);
        cache.set(0x10000, sig_a, false, true, false);
        assert_eq!(cache.get(0x10000, sig_a), Some((false, true, false)));
        assert_eq!(cache.get(0x10000, sig_b), None, "outfit change must miss cache");
        assert_eq!(cache.get(0x20000, sig_a), None, "different ped pointer must miss cache");
    }

    #[test]
    fn missed_catalog_hashes_converge_without_repeated_preset_reprobes() {
        let core = Rc::new(RefCell::new(Core::default()));
        // Simulate an unindexed/internal hash missed during live probing.
        core.borrow_mut().catalog.know_live([0xDEAD_BEEF], 100);
        let mut st = LockState::new(Rc::clone(&core));
        st.set_preset(Character::Jason, PresetKind::Home, vec![item(0xDEAD_BEEF, 0)]);
        // First refresh records missed hashes when live_hdr was present; verify `is_missed` path
        // converges cleanly when catalog marks a miss.
        let preset = st.preset(Character::Jason, PresetKind::Home);
        st.refresh_live_piece_slots_for(&preset);
        // When `is_missed` is true, `known_non_clothing` must absorb the hash immediately so
        // `refresh_preset_slots_for` never loops cloning the preset on every 400 ms tick.
        if core.borrow().catalog.is_missed(0xDEAD_BEEF) {
            assert!(st.known_non_clothing.contains(&0xDEAD_BEEF));
        }
    }

    #[test]
    fn sleepwear_presets_per_character_persistence_and_fallback_anchors_for_unclothed() {
        let mut core = Core::default();
        let body = item(0x9001, 0);
        let hair = item(0x8001, 0);
        let shirt = item(0x2001, 0);
        let pants = item(0x3001, 0);
        let pajama_top = item(0x2099, 0);
        let pajama_pants = item(0x3099, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (body.hash, 0x0000_0001),         // body (non-clothing)
            (hair.hash, 0x864B_03AE),         // hair (non-clothing)
            (shirt.hash, 0xB717_4333),        // tshirts
            (pants.hash, 0x1D4C_528A),        // pants
            (pajama_top.hash, 0xB717_4333),   // sleepwear shirt
            (pajama_pants.hash, 0x1D4C_528A), // sleepwear pants
        ]);
        let mut st = LockState::new(Rc::new(RefCell::new(core)));
        assert!(st.auto_sleepwear, "Auto-Switch Sleepwear defaults to ON");
        assert!(!st.auto_sleepwear_watching(), "inactive until at least one Sleepwear preset is saved");

        // Clothed Sleepwear for Jason, completely unclothed (0 clothing items, 0 jewelry) Sleepwear for Lucia.
        let mut jason_sleep_clothed = vec![body, hair, pajama_top, pajama_pants];
        jason_sleep_clothed.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut lucia_sleep_unclothed = vec![body, hair];
        lucia_sleep_unclothed.sort_unstable_by_key(|i| (i.hash, i.variant));

        st.set_preset(Character::Jason, PresetKind::Sleepwear, jason_sleep_clothed.clone());
        st.set_preset(Character::Lucia, PresetKind::Sleepwear, lucia_sleep_unclothed.clone());
        assert!(st.auto_sleepwear_watching());
        assert!(st.watching());
        assert!(st.watches_other());

        // Persistence round-trip for per-character Sleepwear presets + auto_sleepwear toggle.
        let mut store = MemStore::default();
        st.auto_sleepwear = false;
        st.save_to(&mut store);
        assert_eq!(store.get_bool(KEY_AUTO_SLEEPWEAR), Some(false));
        let mut reloaded = test_state();
        reloaded.load_from(&store);
        assert!(!reloaded.auto_sleepwear);
        assert_eq!(reloaded.preset(Character::Jason, PresetKind::Sleepwear), jason_sleep_clothed);
        assert_eq!(reloaded.preset(Character::Lucia, PresetKind::Sleepwear), lucia_sleep_unclothed);

        st.auto_sleepwear = true;
        st.refresh_piece_slots_for(&[body, hair, shirt, pants, pajama_top, pajama_pants]);

        // 1. Clothed Sleepwear for Jason: NO extra fallback anchor added.
        let mut cur_dressed = vec![body, hair, shirt, pants];
        cur_dressed.sort_unstable_by_key(|i| (i.hash, i.variant));
        let (planned_jason, changed_jason) =
            plan_preset_equip(&mut st, LEAD_MAN, &cur_dressed, jason_sleep_clothed.clone());
        assert!(changed_jason);
        assert_eq!(planned_jason, jason_sleep_clothed);

        // 2. Unclothed Sleepwear for Lucia with NO live/remembered jewelry: injects Appearance Menu's
        //    bbc-mods-safe Lucia fallback anchor (0x71FA_0D78) so RAGE9 won't reset to default clothes!
        let (planned_lucia, changed_lucia) =
            plan_preset_equip(&mut st, LEAD_WOMAN, &cur_dressed, lucia_sleep_unclothed.clone());
        assert!(changed_lucia);
        let lucia_anchor = item(shared::FALLBACK_ANCHORS_LUCIA[0], 0);
        assert!(
            planned_lucia.contains(&lucia_anchor),
            "unclothed Lucia Sleepwear must include Appearance Menu fallback anchor 0x71FA_0D78"
        );
        assert!(!planned_lucia.contains(&shirt) && !planned_lucia.contains(&pants));

        // 3. Re-planning when already wearing the anchored unclothed Sleepwear is a NO-OP (zero loop!).
        let (planned_lucia_again, changed_lucia_again) =
            plan_preset_equip(&mut st, LEAD_WOMAN, &planned_lucia, lucia_sleep_unclothed.clone());
        assert_eq!(planned_lucia_again, planned_lucia);
        assert!(!changed_lucia_again);

        // 4. Unclothed Sleepwear for Jason with NO live/remembered jewelry injects Jason's fallback anchor (0xBD78_0BCC),
        //    and preserves an already-worn Appearance Menu anchor (e.g. 0x3C0C_BB33) without adding a second one!
        let mut jason_sleep_unclothed = vec![body, hair];
        jason_sleep_unclothed.sort_unstable_by_key(|i| (i.hash, i.variant));
        let (planned_jason_bare, _) =
            plan_preset_equip(&mut st, LEAD_MAN, &cur_dressed, jason_sleep_unclothed.clone());
        assert!(planned_jason_bare.contains(&item(shared::FALLBACK_ANCHORS_JASON[0], 0)));

        let mut jason_with_alt_anchor = vec![body, hair, item(shared::FALLBACK_ANCHORS_JASON[1], 0)];
        jason_with_alt_anchor.sort_unstable_by_key(|i| (i.hash, i.variant));
        let (planned_jason_alt, changed_alt) =
            plan_preset_equip(&mut st, LEAD_MAN, &jason_with_alt_anchor, jason_sleep_unclothed);
        assert_eq!(planned_jason_alt, jason_with_alt_anchor);
        assert!(!changed_alt);

        // 5. Presets submenu rows include Sleepwear Save/Equip + Auto-Switch Sleepwear toggle.
        st.character = Some(Character::Lucia);
        let menu_rows = preset_rows(&st);
        assert!(menu_rows.len() >= PROW_AUTO_SLEEPWEAR + 1);
    }

    #[test]
    fn sleepwear_auto_switch_activity_game_swap_guard_flags_and_companion() {
        let mut core = Core::default();
        let body = item(0x9001, 0);
        let hair = item(0x8001, 0);
        let shirt = item(0x2001, 0);
        let pants = item(0x3001, 0);
        let home_shirt = item(0x2010, 0);
        let home_pants = item(0x3010, 0);
        let pj_top = item(0x2099, 0);
        let pj_bottom = item(0x3099, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (body.hash, 0x0000_0001),
            (hair.hash, 0x864B_03AE),
            (shirt.hash, 0xB717_4333),
            (pants.hash, 0x1D4C_528A),
            (home_shirt.hash, 0xB717_4333),
            (home_pants.hash, 0x1D4C_528A),
            (pj_top.hash, 0xB717_4333),
            (pj_bottom.hash, 0x1D4C_528A),
        ]);
        let mut st = LockState::new(Rc::new(RefCell::new(core)));
        st.refresh_piece_slots_for(&[body, hair, shirt, pants, home_shirt, home_pants, pj_top, pj_bottom]);
        st.allow_sleep = true; // Auto-Switch Sleepwear must take precedence when a Sleepwear preset is saved!
        st.auto_sleepwear = true;

        let mut jason_street = vec![body, hair, shirt, pants];
        jason_street.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut jason_home = vec![body, hair, home_shirt, home_pants];
        jason_home.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut jason_sleep = vec![body, hair, pj_top, pj_bottom];
        jason_sleep.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut lucia_sleep_unclothed = vec![body, hair];
        lucia_sleep_unclothed.sort_unstable_by_key(|i| (i.hash, i.variant));

        st.set_preset(Character::Jason, PresetKind::Home, jason_home.clone());
        st.set_preset(Character::Jason, PresetKind::Sleepwear, jason_sleep.clone());
        st.set_preset(Character::Lucia, PresetKind::Sleepwear, lucia_sleep_unclothed.clone());

        // Guard flags include GUARD_FLAG_SLEEP_WATCH when Sleepwear preset is saved.
        assert_ne!(
            st.player_guard_flags(Character::Jason, &jason_street) & shared::GUARD_FLAG_SLEEP_WATCH,
            0
        );
        assert_ne!(
            st.companion_guard_flags(Character::Lucia, &jason_street) & shared::GUARD_FLAG_SLEEP_WATCH,
            0
        );

        let bed_pos = Vec3::new(10.0, 20.0, 5.0);
        // 1. Sleep activity starts -> equips Jason's Sleepwear preset immediately!
        let act = st.evaluate_sleep(
            Character::Jason,
            LEAD_MAN,
            &jason_street,
            SleepSignals {
                activity: true,
                time_skip: false,
                wearing_game_sleepwear: false,
                morning_attire_swap: false,
                pos: Some(bed_pos),
                live_special: SpecialEvents {
                    sleep: true,
                    ..SpecialEvents::default()
                },
            },
        );
        assert_eq!(
            act,
            SleepAction::EquipSleepwear {
                items: jason_sleep.clone(),
                trigger: SleepTrigger::Activity,
            }
        );
        assert!(st.has_sleep_session(Character::Jason));
        assert_ne!(
            st.player_guard_flags(Character::Jason, &jason_sleep) & shared::GUARD_FLAG_STRICT,
            0,
            "active sleep session must arm strict guard against default-outfit resets"
        );

        // 2. Next morning after waking up (`activity = false`), if GTA VI forces default morning
        //    attire (or street clothes) back on while still at bed/home, Sleepwear is KEPT & ENFORCED!
        for _ in 0..10 {
            let enforce = st.evaluate_sleep(
                Character::Jason,
                LEAD_MAN,
                &jason_street,
                SleepSignals {
                    activity: false,
                    time_skip: false,
                    wearing_game_sleepwear: false,
                    morning_attire_swap: false,
                    pos: Some(bed_pos),
                    live_special: SpecialEvents::default(),
                },
            );
            assert_eq!(
                enforce,
                SleepAction::EnforceSleepwear { items: jason_sleep.clone() },
                "Sleepwear must stay kept & enforced into the next morning while in the safehouse"
            );
            assert!(st.has_sleep_session(Character::Jason));
        }

        // 3. Walking > 25 m away from the safehouse (when no Homes are saved) exits Sleepwear and
        //    restores the pre-sleep outfit!
        let far_pos = Vec3::new(50.0, 20.0, 5.0);
        let restored = st.evaluate_sleep(
            Character::Jason,
            LEAD_MAN,
            &jason_sleep,
            SleepSignals {
                activity: false,
                time_skip: false,
                wearing_game_sleepwear: false,
                morning_attire_swap: false,
                pos: Some(far_pos),
                live_special: SpecialEvents::default(),
            },
        );
        assert_eq!(
            restored,
            SleepAction::Restore {
                items: jason_street.clone(),
                reason: "previous outfit",
                update_home_zone: None,
            }
        );
        assert!(!st.has_sleep_session(Character::Jason));

        // 4. Time-of-day skip (23:00 -> 06:00 = 420 min jump at Home) + morning underwear swap
        //    triggers Sleepwear even if no sleep AnimScene was seen (e.g. during sleep fade/cutscene)!
        st.homes.push(Home::new(bed_pos));
        st.auto_home_outside = true;
        st.in_home_zone = Some(true);
        assert!(!st.detect_sleep_time_skip(23 * 60, Some(bed_pos)));
        assert!(st.detect_sleep_time_skip(6 * 60, Some(bed_pos)), "7-hour clock jump at bed must trigger time_skip");
        let ts_act = st.evaluate_sleep(
            Character::Jason,
            LEAD_MAN,
            &jason_street,
            SleepSignals {
                activity: false,
                time_skip: true,
                wearing_game_sleepwear: false,
                morning_attire_swap: false,
                pos: Some(bed_pos),
                live_special: SpecialEvents::default(),
            },
        );
        assert_eq!(
            ts_act,
            SleepAction::EquipSleepwear {
                items: jason_sleep.clone(),
                trigger: SleepTrigger::TimeSkip,
            }
        );
        // Leaving Home exits morning Sleepwear cleanly!
        let outside_pos = Vec3::new(100.0, 20.0, 5.0);
        let left_act = st.evaluate_sleep(
            Character::Jason,
            LEAD_MAN,
            &jason_sleep,
            SleepSignals {
                activity: false,
                time_skip: false,
                wearing_game_sleepwear: false,
                morning_attire_swap: false,
                pos: Some(outside_pos),
                live_special: SpecialEvents::default(),
            },
        );
        assert!(matches!(left_act, SleepAction::Restore { .. }));
        assert!(!st.has_sleep_session(Character::Jason));

        // 5. Dual-protagonist: companion Lucia swaps into her unclothed Sleepwear (with fallback anchor)
        //    when sleep is intercepted, even with `other_lead == false`!
        st.other_lead = false;
        let (lucia_target, lucia_reason, intentional) = st
            .evaluate_other_lead_full(
                Character::Lucia,
                LEAD_WOMAN,
                &[],
                &jason_street,
                None,
                Some(bed_pos),
                false,
                true,
                false,
                false,
                false,
                SpecialEvents::default(),
            )
            .expect("companion Lucia must auto-switch into her Sleepwear preset");
        assert_eq!(lucia_reason, "Sleepwear");
        assert!(intentional);
        assert!(lucia_target.contains(&item(shared::FALLBACK_ANCHORS_LUCIA[0], 0)));
        assert!(!lucia_target.contains(&shirt) && !lucia_target.contains(&pants));
    }

    #[test]
    fn naked_home_preset_other_protagonist_never_resets_to_default_on_switch_at_home() {
        let mut core = Core::default();
        let body = item(0x9001, 0);
        let hair = item(0x8001, 0);
        let shirt = item(0x2001, 0);
        let pants = item(0x3001, 0);
        let shoes = item(0x5001, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (body.hash, 0x0000_0001),
            (hair.hash, 0x864B_03AE),
            (shirt.hash, 0xB717_4333),
            (pants.hash, 0x1D4C_528A),
            (shoes.hash, 0xD7C6_BADD),
        ]);
        let mut st = LockState::new(Rc::new(RefCell::new(core)));
        st.refresh_piece_slots_for(&[body, hair, shirt, pants, shoes]);

        let home_pos = Vec3::new(10.0, 20.0, 5.0);
        st.homes.push(Home::new(home_pos));
        st.auto_home_outside = true;
        st.other_lead = true;
        st.full_lock = false; // Even with Full Lock OFF, naked Home preset must hold on companion!

        let mut naked_home = vec![body, hair];
        naked_home.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut default_clothes = vec![body, hair, shirt, pants, shoes];
        default_clothes.sort_unstable_by_key(|i| (i.hash, i.variant));

        st.set_preset(Character::Jason, PresetKind::Home, naked_home.clone());
        st.set_preset(Character::Lucia, PresetKind::Home, naked_home.clone());

        // Simulate Jason already tracked as `in_home = true` before a protagonist switch (so
        // `transitioned == false`), and GTA VI's switch script resets Jason to default clothes!
        st.other_in_home.insert(Character::Jason.key(), true);
        let guard_flags = st.companion_guard_flags(Character::Jason, &naked_home);
        assert_ne!(
            guard_flags & shared::GUARD_FLAG_STRICT,
            0,
            "naked Home companion must arm GUARD_FLAG_STRICT for frame-0 blocking"
        );
        assert_ne!(guard_flags & shared::GUARD_FLAG_HOME_THRESHOLD, 0);

        let restored = st
            .evaluate_other_lead_full(
                Character::Jason,
                LEAD_MAN,
                &[],
                &default_clothes,
                None,
                Some(home_pos),
                false,
                false,
                false,
                false,
                false,
                SpecialEvents::default(),
            )
            .expect("naked Home companion reset to default clothes must be restored immediately");
        assert_eq!(restored.1, "Home");
        assert!(restored.2, "must be treated as intentional Home restore (bypasses backoff)");
        assert!(restored.0.contains(&item(shared::FALLBACK_ANCHORS_JASON[0], 0)));
        assert!(!restored.0.contains(&shirt) && !restored.0.contains(&pants) && !restored.0.contains(&shoes));
    }

    #[test]
    fn all_presets_use_appearance_menu_fallback_anchors_over_bulky_prio6_and_on_empty_piece_slots() {
        // 1. Even when the catalog has ONLY non-clothing items (piece_slots is empty, e.g.
        //    player loaded unclothed from Appearance Menu / Modmee), ensure_anchor_accessory MUST
        //    still inject Jason's / Lucia's bbc-mods-safe fallback anchor!
        let mut core = Core::default();
        let body = item(0x9001, 0);
        let hair = item(0x8001, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (body.hash, 0x0000_0001), // body (non-clothing -> known_non_clothing only!)
        ]);
        let mut st = LockState::new(Rc::new(RefCell::new(core)));
        st.refresh_piece_slots_for(&[body]);
        assert!(st.piece_slots.is_empty(), "piece_slots empty when only body observed");
        assert!(!st.known_non_clothing.is_empty());

        let mut bare_jason = vec![body];
        st.ensure_anchor_accessory(LEAD_MAN, &[body], &mut bare_jason);
        assert!(
            bare_jason.contains(&item(shared::FALLBACK_ANCHORS_JASON[0], 0)),
            "must inject Jason fallback anchor 0xBD78_0BCC even when piece_slots is empty"
        );
        let mut bare_lucia = vec![body];
        st.ensure_anchor_accessory(LEAD_WOMAN, &[body], &mut bare_lucia);
        assert!(
            bare_lucia.contains(&item(shared::FALLBACK_ANCHORS_LUCIA[0], 0)),
            "must inject Lucia fallback anchor 0x71FA_0D78 even when piece_slots is empty"
        );

        // 2. Across EVERY preset category (Home, Workout, Outside, Sleepwear), when the ped wears
        //    bulky prio-6 accessories (gloves/shades) and no prio<=5 jewelry, switching to an
        //    unclothed preset MUST pick Appearance Menu's fallback anchor instead of leaving
        //    gloves or sunglasses on the unclothed protagonist!
        let mut core2 = Core::default();
        let shirt = item(0x2001, 0);
        let pants = item(0x3001, 0);
        let shades = item(0x6010, 0);
        let gloves = item(0x6011, 0);
        core2.catalog = crate::shared::Catalog::with_kinds(&[
            (body.hash, 0x0000_0001),
            (hair.hash, 0x864B_03AE),
            (shirt.hash, 0xB717_4333),
            (pants.hash, 0x1D4C_528A),
            (shades.hash, 0xD49A_5421), // prio 6 (bulky eyewear)
            (gloves.hash, 0xEABE_0032), // prio 6 (bulky gloves)
        ]);
        let mut st2 = LockState::new(Rc::new(RefCell::new(core2)));
        st2.refresh_piece_slots_for(&[body, hair, shirt, pants, shades, gloves]);
        let mut cur_with_shades = vec![body, hair, shirt, pants, shades, gloves];
        cur_with_shades.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut unclothed_preset = vec![body, hair];
        unclothed_preset.sort_unstable_by_key(|i| (i.hash, i.variant));

        for kind in PresetKind::ALL {
            st2.set_preset(Character::Jason, kind, unclothed_preset.clone());
            st2.set_preset(Character::Lucia, kind, unclothed_preset.clone());

            let p_j = st2.preset(Character::Jason, kind);
            let (planned_j, _) = plan_preset_equip(&mut st2, LEAD_MAN, &cur_with_shades, p_j);
            assert!(
                planned_j.contains(&item(shared::FALLBACK_ANCHORS_JASON[0], 0)),
                "Jason {:?} preset must use fallback anchor 0xBD78_0BCC",
                kind
            );
            assert!(
                !planned_j.contains(&shades) && !planned_j.contains(&gloves),
                "Jason {:?} preset must not leave sunglasses/gloves on unclothed outfit",
                kind
            );

            let p_l = st2.preset(Character::Lucia, kind);
            let (planned_l, _) = plan_preset_equip(&mut st2, LEAD_WOMAN, &cur_with_shades, p_l);
            assert!(
                planned_l.contains(&item(shared::FALLBACK_ANCHORS_LUCIA[0], 0)),
                "Lucia {:?} preset must use fallback anchor 0x71FA_0D78",
                kind
            );
            assert!(
                !planned_l.contains(&shades) && !planned_l.contains(&gloves),
                "Lucia {:?} preset must not leave sunglasses/gloves on unclothed outfit",
                kind
            );
        }
    }

    #[test]
    fn home_only_exit_buffer_tightens_on_doorway_swap_and_keeps_post_exit_guard() {
        let mut core = Core::default();
        let body = item(0x1001, 0);
        let hair = item(0x1002, 0);
        let street_shirt = item(0x2001, 0);
        let street_pants = item(0x3001, 0);
        let street_shoes = item(0x4001, 0);
        let home_shirt = item(0x2002, 0);
        let home_shorts = item(0x3002, 0);
        let def_shirt = item(0x2099, 0);
        let def_pants = item(0x3099, 0);
        let def_shoes = item(0x4099, 0);
        let hat = item(0x6001, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (body.hash, 0x0000_0001),
            (hair.hash, 0x864B_03AE),
            (street_shirt.hash, 0xB717_4333),
            (street_pants.hash, 0x1D4C_528A),
            (street_shoes.hash, 0xD7C6_BADD),
            (home_shirt.hash, 0x3F50_F104),
            (home_shorts.hash, 0x9173_11A8),
            (def_shirt.hash, 0xB717_4333),
            (def_pants.hash, 0x1D4C_528A),
            (def_shoes.hash, 0xD7C6_BADD),
            (hat.hash, 0x9925_C067),
        ]);
        core.now = 10_000;
        let core_rc = Rc::new(RefCell::new(core));
        let mut st = LockState::new(Rc::clone(&core_rc));
        st.auto_home_outside = true;
        st.home_switch_mode = HomeSwitchMode::HomeOnly; // Home Restore ON, Outside Outfit OFF
        st.home_exit_buffer = true; // +6 m exit buffer
        st.full_lock = false;
        st.homes.push(Home {
            pos: Vec3::new(100.0, 200.0, 30.0),
            radius: 5.0, z_tolerance: None
        });

        let mut street = vec![body, hair, street_shirt, street_pants, street_shoes];
        street.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut home_outfit = vec![body, hair, home_shirt, home_shorts];
        home_outfit.sort_unstable_by_key(|i| (i.hash, i.variant));
        st.refresh_piece_slots_for(&street);
        st.refresh_piece_slots_for(&home_outfit);
        st.set_preset(Character::Jason, PresetKind::Home, home_outfit.clone());

        let inside_pos = Vec3::new(103.0, 200.0, 30.0); // 3 m < 5 m radius
        let buffer_pos = Vec3::new(106.5, 200.0, 30.0); // 6.5 m: inside +6 m exit buffer (5..=11 m)

        // 1. Enter Home wearing street outfit -> captures street, equips Home preset.
        st.in_home_zone = Some(false);
        assert_eq!(
            st.evaluate_home_switch_with_doorway(Character::Jason, LEAD_MAN, &street, inside_pos, false),
            HomeSwitchAction::EquipHomeOnly {
                items: home_outfit.clone()
            }
        );
        assert_eq!(st.in_home_zone, Some(true));

        // 2. Still INSIDE the Home cylinder (`3 m < 5 m`, e.g. Apartment 202 balcony/landing):
        //    even if GTA VI fires a doorway default swap, stay in Home outfit (do NOT exit early).
        assert_eq!(
            st.evaluate_home_switch_with_doorway(Character::Jason, LEAD_MAN, &home_outfit, inside_pos, true),
            HomeSwitchAction::None
        );
        assert_eq!(st.in_home_zone, Some(true));

        // 3. Past radius (`6.5 m`, inside the +6 m exit buffer) with NO doorway swap:
        //    normal hysteresis holds so standing near the boundary never flip-flops.
        assert_eq!(
            st.evaluate_home_switch_with_doorway(Character::Jason, LEAD_MAN, &home_outfit, buffer_pos, false),
            HomeSwitchAction::None
        );
        assert_eq!(st.in_home_zone, Some(true));

        // 4. Past radius (`6.5 m`, inside the +6 m exit buffer) AND GTA VI's doorway exit script
        //    fires a forced default swap (intercepted at frame 0): IMMEDIATELY restores the original
        //    street outfit instead of waiting another 6 m (1–2 s)!
        core_rc.borrow_mut().now = 20_000;
        assert_eq!(
            st.evaluate_home_switch_with_doorway(Character::Jason, LEAD_MAN, &home_outfit, buffer_pos, true),
            HomeSwitchAction::RestorePreHome { items: street.clone() }
        );
        assert_eq!(st.in_home_zone, Some(false));

        // 5. Post-exit guard window (`HOME_EXIT_GUARD_MS = 5 s`): EVEN WITH `Full Lock` OFF and
        //    clothed `street` restored (`!is_minimal_outfit`), `GUARD_FLAG_HOME_THRESHOLD` stays
        //    armed so delayed GTA VI doorway/hallway default swaps are blocked at frame 0!
        let exit_flags = st.player_guard_flags(Character::Jason, &street);
        assert_ne!(
            exit_flags & shared::GUARD_FLAG_HOME_THRESHOLD,
            0,
            "GUARD_FLAG_HOME_THRESHOLD must stay armed during post-exit transition window"
        );
        assert_eq!(st.home_exit_restore_target, Some((Character::Jason, street.clone())));

        let cur_hashes: Vec<u32> = street.iter().map(|i| i.hash).collect();
        let forced_default = [
            (body.hash, shared::GuardItemKind::Other),
            (def_shirt.hash, shared::GuardItemKind::CoreShirt),
            (def_pants.hash, shared::GuardItemKind::CorePants),
            (def_shoes.hash, shared::GuardItemKind::CoreShoes),
        ];
        let allow_all = st.guard_allow_mask();
        assert_eq!(
            shared::guard_should_block(exit_flags, false, allow_all, 0xAABB_CCDD, 0, &cur_hashes, Some(&forced_default)),
            (true, false),
            "delayed GTA VI default-outfit swap right after leaving Home must be blocked at frame 0"
        );

        // Quick-gear (`mode != 0` or hat), single-slot edits, and Wardrobe/menus STILL pass through!
        let quick_hat = [(hat.hash, shared::GuardItemKind::QuickGear)];
        assert_eq!(
            shared::guard_should_block(exit_flags, false, allow_all, 0x1111, 1, &cur_hashes, Some(&quick_hat)),
            (false, false)
        );
        assert_eq!(
            shared::guard_should_block(exit_flags, false, allow_all, 0x1111, 0, &cur_hashes, Some(&quick_hat)),
            (false, false)
        );
        let single_shirt = [(def_shirt.hash, shared::GuardItemKind::CoreShirt)];
        assert_eq!(
            shared::guard_should_block(exit_flags, false, allow_all, 0x2222, 0, &cur_hashes, Some(&single_shirt)),
            (false, false)
        );
        assert_eq!(
            shared::guard_should_block(exit_flags, true, allow_all, 0xAABB_CCDD, 0, &cur_hashes, Some(&forced_default)),
            (false, false),
            "Wardrobe / Appearance Menu / VIper menu must always pass through during post-exit window"
        );

        // 6. After `HOME_EXIT_GUARD_MS` expires, `GUARD_FLAG_HOME_THRESHOLD` cleanly drops back to 0.
        core_rc.borrow_mut().now = 20_000 + HOME_EXIT_GUARD_MS;
        assert_eq!(
            st.player_guard_flags(Character::Jason, &street) & shared::GUARD_FLAG_HOME_THRESHOLD,
            0,
            "post-exit guard must expire cleanly after HOME_EXIT_GUARD_MS"
        );
    }

    #[test]
    fn home_exit_guard_covers_exact_buffer_off_both_mode_and_companion() {
        let mut core = Core::default();
        let body = item(0x1001, 0);
        let shirt_a = item(0x2001, 0);
        let pants_a = item(0x3001, 0);
        let shirt_b = item(0x2002, 0);
        let pants_b = item(0x3002, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (body.hash, 0x0000_0001),
            (shirt_a.hash, 0xB717_4333),
            (pants_a.hash, 0x1D4C_528A),
            (shirt_b.hash, 0xB717_4333),
            (pants_b.hash, 0x1D4C_528A),
        ]);
        core.now = 5_000;
        let core_rc = Rc::new(RefCell::new(core));
        let mut st = LockState::new(Rc::clone(&core_rc));
        st.auto_home_outside = true;
        st.full_lock = false;
        st.homes.push(Home {
            pos: Vec3::new(0.0, 0.0, 0.0),
            radius: 5.0, z_tolerance: None
        });
        let street = vec![body, shirt_a, pants_a];
        let home_outfit = vec![body, shirt_b, pants_b];
        st.refresh_piece_slots_for(&street);
        st.refresh_piece_slots_for(&home_outfit);
        st.set_preset(Character::Jason, PresetKind::Home, home_outfit.clone());
        st.set_preset(Character::Jason, PresetKind::Outside, street.clone());
        st.set_preset(Character::Lucia, PresetKind::Home, home_outfit.clone());

        // 1. HomeOnly with Exit Buffer OFF (0 m exact): crossing 5.1 m restores street & arms guard.
        st.home_switch_mode = HomeSwitchMode::HomeOnly;
        st.home_exit_buffer = false;
        st.in_home_zone = Some(false);
        let _ = st.evaluate_home_switch(Character::Jason, LEAD_MAN, &street, Vec3::new(2.0, 0.0, 0.0));
        assert_eq!(
            st.evaluate_home_switch(Character::Jason, LEAD_MAN, &home_outfit, Vec3::new(5.1, 0.0, 0.0)),
            HomeSwitchAction::RestorePreHome { items: street.clone() }
        );
        assert_ne!(
            st.player_guard_flags(Character::Jason, &street) & shared::GUARD_FLAG_HOME_THRESHOLD,
            0
        );
        // Re-entering Home immediately clears the post-exit guard target.
        let _ = st.evaluate_home_switch(Character::Jason, LEAD_MAN, &street, Vec3::new(1.0, 0.0, 0.0));
        assert_eq!(st.home_exit_restore_target, None);

        // 2. Both mode (Outside preset ON) with Exit Buffer ON: exiting past radius + doorway swap
        //    equips Outside and arms the 5 s post-exit guard window.
        st.home_switch_mode = HomeSwitchMode::Both;
        st.home_exit_buffer = true;
        st.in_home_zone = Some(true);
        core_rc.borrow_mut().now = 30_000;
        assert_eq!(
            st.evaluate_home_switch_with_doorway(
                Character::Jason,
                LEAD_MAN,
                &home_outfit,
                Vec3::new(7.0, 0.0, 0.0),
                true,
            ),
            HomeSwitchAction::EquipPreset {
                kind: PresetKind::Outside,
                items: street.clone(),
            }
        );
        assert_ne!(
            st.player_guard_flags(Character::Jason, &street) & shared::GUARD_FLAG_HOME_THRESHOLD,
            0
        );

        // 3. Companion protagonist (`HomeOnly` + `other_lead`): doorway swap inside exit buffer
        //    immediately restores Lucia's pre-home outfit and arms companion post-exit guard!
        st.other_lead = true;
        st.home_switch_mode = HomeSwitchMode::HomeOnly;
        st.home_exit_buffer = true;
        st.other_in_home.clear();
        st.home_only_sessions.clear();
        core_rc.borrow_mut().now = 50_000;
        assert_eq!(
            st.other_lead_decision_with_doorway(Character::Lucia, &street, Some(Vec3::new(2.0, 0.0, 0.0)), false),
            Some(OtherDecision::ZoneTransition {
                items: home_outfit.clone(),
                reason: "Home",
            })
        );
        assert_eq!(
            st.other_lead_decision_with_doorway(Character::Lucia, &home_outfit, Some(Vec3::new(7.0, 0.0, 0.0)), true),
            Some(OtherDecision::ZoneTransition {
                items: street.clone(),
                reason: "previous outfit",
            })
        );
        assert_ne!(
            st.companion_guard_flags(Character::Lucia, &street) & shared::GUARD_FLAG_HOME_THRESHOLD,
            0,
            "companion must keep GUARD_FLAG_HOME_THRESHOLD armed during post-exit window"
        );
        core_rc.borrow_mut().now = 50_000 + HOME_EXIT_GUARD_MS;
        assert_eq!(
            st.companion_guard_flags(Character::Lucia, &street) & shared::GUARD_FLAG_HOME_THRESHOLD,
            0,
            "companion post-exit guard must expire cleanly after HOME_EXIT_GUARD_MS"
        );
    }

    #[test]
    fn towel_to_bed_sleep_and_towel_to_leave_house_never_flash_default_underwear() {
        // Verify sitting on bed to sleep scene names are classified as sleep activities.
        assert_eq!(special_activity_kind_from_name("sit_on_bed_jason"), (false, true));
        assert_eq!(special_activity_kind_from_name("safehouse_bed_sit"), (false, true));
        assert_eq!(special_activity_kind_from_name("bed_enter_anim"), (false, true));
        assert_eq!(special_activity_kind_from_name("bedroom_ambient"), (false, false));

        let mut core = Core::default();
        let body = item(0x1001, 0);
        let hair = item(0x1002, 0);
        let shirt = item(0x2001, 0);
        let pants = item(0x3001, 0);
        let shoes = item(0x4001, 0);
        let sleep_top = item(0x2010, 0);
        let home_shorts = item(0x3010, 0);
        let towel = item(GARMENT_TOWELSHOWER_MR1, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (body.hash, 0x0000_0001),
            (hair.hash, 0x864B_03AE),
            (shirt.hash, 0xB717_4333),
            (pants.hash, 0x1D4C_528A),
            (shoes.hash, 0xD7C6_BADD),
            (sleep_top.hash, 0x3F50_F104),
            (home_shorts.hash, 0x9173_11A8),
            (towel.hash, KIND_TOWEL),
        ]);
        core.now = 15_000;
        let core_rc = Rc::new(RefCell::new(core));
        let mut st = LockState::new(Rc::clone(&core_rc));
        st.auto_home_outside = true;
        st.home_switch_mode = HomeSwitchMode::HomeOnly;
        st.home_exit_buffer = true;
        st.allow_towel = true;
        st.auto_sleepwear = true;
        st.homes.push(Home {
            pos: Vec3::new(0.0, 0.0, 0.0),
            radius: 5.0, z_tolerance: None
        });

        let mut street = vec![body, hair, shirt, pants, shoes];
        street.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut home_outfit = vec![body, hair, home_shorts];
        home_outfit.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut sleep_outfit = vec![body, hair, sleep_top];
        sleep_outfit.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut in_towel = vec![body, hair, towel];
        in_towel.sort_unstable_by_key(|i| (i.hash, i.variant));

        st.refresh_piece_slots_for(&street);
        st.refresh_piece_slots_for(&home_outfit);
        st.refresh_piece_slots_for(&sleep_outfit);
        st.refresh_piece_slots_for(&in_towel);
        st.set_preset(Character::Jason, PresetKind::Home, home_outfit.clone());
        st.set_preset(Character::Jason, PresetKind::Sleepwear, sleep_outfit.clone());

        // 1. Enter Home -> equips Home; then player showers and comes out in a towel.
        st.in_home_zone = Some(false);
        let _ = st.evaluate_home_switch(Character::Jason, LEAD_MAN, &street, Vec3::new(1.0, 0.0, 0.0));
        assert_eq!(st.in_home_zone, Some(true));

        // 2. Sitting on the bed to sleep while STILL wearing the shower towel (`Allow Towel` ON!):
        //    active bed/sleep signal MUST transition directly towel -> Sleepwear (not blocked by towel!).
        let sleep_act = st.evaluate_sleep(
            Character::Jason,
            LEAD_MAN,
            &in_towel,
            SleepSignals {
                activity: true,
                time_skip: false,
                wearing_game_sleepwear: false,
                morning_attire_swap: false,
                pos: Some(Vec3::new(1.0, 0.0, 0.0)),
                live_special: SpecialEvents {
                    towel: true,
                    ..SpecialEvents::default()
                },
            },
        );
        assert_eq!(
            sleep_act,
            SleepAction::EquipSleepwear {
                items: sleep_outfit.clone(),
                trigger: SleepTrigger::Activity,
            },
            "sitting on bed in a shower towel must switch straight to Sleepwear without flashing default underwear"
        );

        // 3. Cancel sleep and test leaving the house in a towel (doorway/towel drop in exit buffer):
        //    immediately restores pre-home street outfit and arms 5 s post-exit guard!
        st.cancel_sleep_session_for(Character::Jason);
        let leave_act = st.evaluate_home_switch_with_doorway(
            Character::Jason,
            LEAD_MAN,
            &in_towel,
            Vec3::new(6.5, 0.0, 0.0),
            true,
        );
        assert_eq!(
            leave_act,
            HomeSwitchAction::RestorePreHome { items: street.clone() },
            "leaving the house from a shower towel must immediately restore the pre-home outfit"
        );
        assert_ne!(
            st.player_guard_flags(Character::Jason, &street) & shared::GUARD_FLAG_HOME_THRESHOLD,
            0
        );
    }

    #[test]
    fn other_protagonist_exiting_shower_restores_home_or_sleep_instead_of_nighttime_clothes() {
        let mut core = Core::default();
        let body = item(0x1001, 0);
        let hair = item(0x1002, 0);
        let home_top = item(0x2001, 0);
        let home_shorts = item(0x3001, 0);
        let night_undies = item(0x5001, 0);
        let night_shirt = item(0x2009, 0);
        let sleep_top = item(0x2011, 0);
        let towel = item(GARMENT_TOWELSHOWER_FR1, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (body.hash, 0x0000_0001),
            (hair.hash, 0x864B_03AE),
            (home_top.hash, 0x3F50_F104),
            (home_shorts.hash, 0x9173_11A8),
            (night_undies.hash, 0x768B_C00A),
            (night_shirt.hash, 0xB717_4333),
            (sleep_top.hash, 0x3F50_F104),
            (towel.hash, KIND_TOWEL),
        ]);
        let core_rc = Rc::new(RefCell::new(core));
        let mut st = LockState::new(Rc::clone(&core_rc));
        st.other_lead = true;
        st.auto_home_outside = true;
        st.home_switch_mode = HomeSwitchMode::Both;
        st.full_lock = false; // Even with Full Lock OFF, post-shower exit must restore Home!
        st.allow_shower = true;
        st.allow_towel = true;
        st.allow_sleep = true;
        let home_pos = Vec3::new(10.0, 10.0, 5.0);
        st.homes.push(Home::new(home_pos));

        let mut lucia_home = vec![body, hair, home_top, home_shorts];
        lucia_home.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut lucia_towel = vec![body, hair, towel];
        lucia_towel.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut lucia_nighttime = vec![body, hair, night_undies, night_shirt];
        lucia_nighttime.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut lucia_sleep = vec![body, hair, sleep_top];
        lucia_sleep.sort_unstable_by_key(|i| (i.hash, i.variant));

        st.refresh_piece_slots_for(&lucia_home);
        st.refresh_piece_slots_for(&lucia_towel);
        st.refresh_piece_slots_for(&lucia_nighttime);
        st.refresh_piece_slots_for(&lucia_sleep);
        st.set_preset(Character::Lucia, PresetKind::Home, lucia_home.clone());
        st.other_in_home.insert(Character::Lucia.key(), true);

        // Case A: No Sleepwear preset saved. Lucia is in a shower towel -> allowed (returns None).
        assert_eq!(
            st.evaluate_other_lead_full(
                Character::Lucia,
                LEAD_WOMAN,
                &lucia_home,
                &lucia_towel,
                None,
                Some(home_pos),
                false,
                false,
                false,
                false,
                false,
                SpecialEvents {
                    towel: true,
                    ..SpecialEvents::default()
                },
            ),
            None,
            "wearing towel after shower must be allowed"
        );
        assert_eq!(st.other_in_shower_or_towel.get(&Character::Lucia.key()), Some(&true));

        // Lucia exits shower and GTA VI auto-dresses her in nighttime clothing (even with
        // `live_special.sleep = true` and `Allow Sleep = ON`!): MUST restore her Home preset!
        let post_shower = st
            .evaluate_other_lead_full(
                Character::Lucia,
                LEAD_WOMAN,
                &lucia_towel,
                &lucia_nighttime,
                None,
                Some(home_pos),
                false,
                false,
                false,
                false,
                false,
                SpecialEvents {
                    sleep: true,
                    ..SpecialEvents::default()
                },
            )
            .expect("companion exiting shower into nighttime clothing must restore Home preset");
        assert_eq!(post_shower.0, lucia_home);
        assert_eq!(post_shower.1, "Home");
        assert!(post_shower.2, "post-shower Home restore must be treated as intentional");

        // Case B: Lucia ALSO has a saved Sleepwear preset & `auto_sleepwear = true`.
        // She showers (towel), then exits shower into GTA VI's nighttime underwear -> gets Sleepwear!
        st.auto_sleepwear = true;
        st.set_preset(Character::Lucia, PresetKind::Sleepwear, lucia_sleep.clone());
        assert_eq!(
            st.evaluate_other_lead_full(
                Character::Lucia,
                LEAD_WOMAN,
                &lucia_home,
                &lucia_towel,
                None,
                Some(home_pos),
                false,
                false,
                false,
                false,
                false,
                SpecialEvents {
                    towel: true,
                    ..SpecialEvents::default()
                },
            ),
            None
        );
        let post_shower_sleep = st
            .evaluate_other_lead_full(
                Character::Lucia,
                LEAD_WOMAN,
                &lucia_towel,
                &lucia_nighttime,
                None,
                Some(home_pos),
                false,
                false,
                false,
                false,
                false,
                SpecialEvents {
                    sleep: true,
                    ..SpecialEvents::default()
                },
            )
            .expect("companion exiting shower into nighttime clothing with Sleepwear preset must get Sleepwear");
        assert_eq!(post_shower_sleep.0, lucia_sleep);
        assert_eq!(post_shower_sleep.1, "Sleepwear");
    }

    #[test]
    fn morning_wakeup_cutscene_keeps_sleepwear_guard_armed_while_story_cutscenes_pause() {
        let mut st = test_state();
        st.auto_sleepwear = true;
        st.allow_cutscenes = true;
        let bed_pos = Vec3::new(100.0, 200.0, 30.0);
        let far_mission_pos = Vec3::new(800.0, 900.0, 30.0);
        st.homes.push(Home::new(bed_pos));
        let sleep_outfit = vec![item(0x1001, 0), item(0x2010, 0)];
        st.set_preset(Character::Jason, PresetKind::Sleepwear, sleep_outfit.clone());

        // 1. Story cutscene far away with NO sleep session & NO sleep scene -> MUST NOT override
        //    `Allow Cutscene Outfits`!
        assert!(
            !st.should_guard_sleep_cutscene_pure(&[], Some(far_mission_pos), false),
            "normal story cutscene must still respect Allow Cutscene Outfits"
        );

        // 2. Active sleep/wake-up AnimScene hash (AWARD_ACTION_SLEEP_001) or script -> MUST guard!
        assert!(
            st.should_guard_sleep_cutscene_pure(&[AWARD_ACTION_SLEEP_001], Some(bed_pos), false),
            "bed/sleep AnimScene cutscene must keep Sleepwear guard armed"
        );
        assert!(
            st.should_guard_sleep_cutscene_pure(&[], Some(bed_pos), true),
            "bed/wake-up script cutscene must keep Sleepwear guard armed"
        );

        // 3. Active Sleepwear session waking up at Home (even without a named AnimScene hash in
        //    `active_scenes`) -> MUST guard during wake-up cutscene, while a far-away cutscene does not!
        st.sleep_sessions.insert(
            Character::Jason.key(),
            SleepSession {
                trigger: SleepTrigger::Activity,
                active_items: sleep_outfit.clone(),
                restore_items: vec![item(0x1001, 0), item(0x2001, 0)],
                start_pos: Some(bed_pos),
            },
        );
        assert!(
            st.should_guard_sleep_cutscene_pure(&[], Some(bed_pos), false),
            "active sleep session at bed must keep Sleepwear guard armed through morning wake-up cutscene"
        );
        assert!(
            !st.should_guard_sleep_cutscene_pure(&[], Some(far_mission_pos), false),
            "unrelated cutscene far from Home/bed must still pause even if an old sleep session exists"
        );

        // 4. Verify frame-0 guard blocks morning underwear during wake-up cutscene!
        let cur_hashes = [0x1001u32, 0x2010];
        let morning_undies = [
            (0x1001u32, shared::GuardItemKind::Other),
            (0x5001u32, shared::GuardItemKind::CoreUnderwear),
        ];
        assert_eq!(
            shared::guard_should_block(
                shared::GUARD_FLAG_SLEEP_WATCH | shared::GUARD_FLAG_STRICT,
                false,
                st.guard_allow_mask(),
                0x1234_5678,
                0,
                &cur_hashes,
                Some(&morning_undies)
            ),
            (true, false),
            "default morning underwear must be blocked at frame 0 during wake-up cutscene"
        );
    }

    #[test]
    fn uncontrolled_other_protagonist_sleepwear_applies_on_bed_entry_shared_sleep_and_wakeup() {
        let mut core = Core::default();
        let body = item(0x1001, 0);
        let hair = item(0x1002, 0);
        let shirt = item(0x2001, 0);
        let pants = item(0x3001, 0);
        let shoes = item(0x4001, 0);
        let undies = item(0x5001, 0);
        let sleep_top = item(0x2011, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (body.hash, 0x0000_0001),
            (hair.hash, 0x864B_03AE),
            (shirt.hash, 0xB717_4333),
            (pants.hash, 0x1D4C_528A),
            (shoes.hash, 0xD7C6_BADD),
            (undies.hash, 0x768B_C00A),
            (sleep_top.hash, 0x3F50_F104),
        ]);
        core.now = 40_000;
        let core_rc = Rc::new(RefCell::new(core));
        let mut st = LockState::new(Rc::clone(&core_rc));
        st.auto_sleepwear = true;
        st.other_lead = false; // Even with "Also Apply to Other Protagonist" OFF!
        st.character = Some(Character::Jason);
        let bed_pos = Vec3::new(50.0, 60.0, 10.0);
        let far_pos = Vec3::new(500.0, 600.0, 10.0);
        st.homes.push(Home::new(bed_pos));

        let mut lucia_street = vec![body, hair, shirt, pants, shoes];
        lucia_street.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut lucia_undies = vec![body, hair, undies];
        lucia_undies.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut lucia_sleep = vec![body, hair, sleep_top];
        lucia_sleep.sort_unstable_by_key(|i| (i.hash, i.variant));
        st.refresh_piece_slots_for(&lucia_street);
        st.refresh_piece_slots_for(&lucia_undies);
        st.refresh_piece_slots_for(&lucia_sleep);
        st.set_preset(Character::Lucia, PresetKind::Sleepwear, lucia_sleep.clone());

        // 1. Companion swaps on her own into GTA VI default morning/night underwear (fixed prev_other!):
        let res1 = st.evaluate_other_lead_full(
            Character::Lucia,
            LEAD_WOMAN,
            &lucia_street,
            &lucia_street,
            None,
            Some(bed_pos),
            false,
            false,
            false,
            false,
            false,
            SpecialEvents::default(),
        );
        assert_eq!(res1, None, "normal street outfit should not trigger Sleepwear");
        let res_swap = st
            .evaluate_other_lead_full(
                Character::Lucia,
                LEAD_WOMAN,
                &lucia_street,
                &lucia_undies,
                None,
                Some(bed_pos),
                false,
                false,
                false,
                false,
                false,
                SpecialEvents::default(),
            )
            .expect("uncontrolled companion swapping to default underwear must get Sleepwear preset");
        assert_eq!(res_swap.0, lucia_sleep);
        assert_eq!(res_swap.1, "Sleepwear");

        // 2. Companion ALREADY wearing default underwear at Home on first sight (empty prev_other):
        st.cancel_all_sleep_sessions();
        let res_already = st
            .evaluate_other_lead_full(
                Character::Lucia,
                LEAD_WOMAN,
                &[],
                &lucia_undies,
                None,
                Some(bed_pos),
                false,
                false,
                false,
                false,
                false,
                SpecialEvents::default(),
            )
            .expect("uncontrolled companion already in bed wearing default underwear at Home must get Sleepwear");
        assert_eq!(res_already.0, lucia_sleep);

        // 3. Player goes to sleep / time-skips in the same safehouse -> companion in same safehouse
        //    automatically gets her Sleepwear preset without swapping control!
        st.cancel_all_sleep_sessions();
        st.last_player_sleep_context = Some((Some(0xDEAD_BEEF), Some(bed_pos)));
        st.last_player_sleep_time_skip_ms = 40_000;
        let res_shared = st
            .evaluate_other_lead_full(
                Character::Lucia,
                LEAD_WOMAN,
                &lucia_street,
                &lucia_street,
                Some(0xDEAD_BEEF),
                Some(bed_pos),
                false,
                false,
                false,
                false,
                false,
                SpecialEvents::default(),
            )
            .expect("companion in same safehouse as sleeping/time-skipped player must get Sleepwear");
        assert_eq!(res_shared.0, lucia_sleep);
        assert_eq!(res_shared.1, "Sleepwear");

        // 4. Companion far away across the city does NOT get Sleepwear when player sleeps at Home.
        st.cancel_all_sleep_sessions();
        let res_far = st.evaluate_other_lead_full(
            Character::Lucia,
            LEAD_WOMAN,
            &lucia_street,
            &lucia_street,
            None,
            Some(far_pos),
            false,
            false,
            false,
            false,
            false,
            SpecialEvents::default(),
        );
        assert_eq!(res_far, None, "companion 500 m away must not switch to Sleepwear");

        // 5. Companion at Home during a bed/sleep AnimScene while player is awake (`active_scenes_sleep = true`):
        st.last_player_sleep_context = None;
        st.last_player_sleep_time_skip_ms = 0;
        let res_scene = st
            .evaluate_other_lead_full(
                Character::Lucia,
                LEAD_WOMAN,
                &lucia_street,
                &lucia_street,
                None,
                Some(bed_pos),
                false,
                false,
                true,
                false,
                false,
                SpecialEvents::default(),
            )
            .expect("companion at Home during an active bed/sleep AnimScene must get Sleepwear");
        assert_eq!(res_scene.0, lucia_sleep);
        assert_eq!(res_scene.1, "Sleepwear");
    }

    #[test]
    fn home_only_plus_home_gym_equipment_never_flashes_back_and_forth() {
        let mut core = Core::default();
        let body = item(0x1001, 0);
        let hair = item(0x1002, 0);
        let street_shirt = item(0x2001, 0);
        let street_pants = item(0x3001, 0);
        let street_shoes = item(0x4001, 0);
        let home_shorts = item(0x3002, 0);
        let workout_tank = item(0x2010, 0);
        let workout_shorts = item(0x3010, 0);
        let workout_shoes = item(0x4010, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (body.hash, 0x0000_0001),
            (hair.hash, 0x864B_03AE),
            (street_shirt.hash, 0xB717_4333),
            (street_pants.hash, 0x1D4C_528A),
            (street_shoes.hash, 0xD7C6_BADD),
            (home_shorts.hash, 0x9173_11A8),
            (workout_tank.hash, 0x3F50_F104),
            (workout_shorts.hash, 0x9173_11A8),
            (workout_shoes.hash, 0xD7C6_BADD),
        ]);
        let core_rc = Rc::new(RefCell::new(core));
        let mut st = LockState::new(Rc::clone(&core_rc));

        // Exact Prince Sora Chapter 1 house setup:
        // Workout Trigger: Equipment & Gyms, Home/Outside Mode: Home Only,
        // Home Exit Buffer: ON, Home Elevation Bounds: ±2 m, Auto-Switch Workout: ON.
        st.auto_home_outside = true;
        st.home_switch_mode = HomeSwitchMode::HomeOnly;
        st.home_exit_buffer = true;
        st.home_z_tolerance = 2.0;
        st.auto_workout = true;
        st.workout_mode = WorkoutMode::EquipmentAndGyms;
        st.full_lock = false;

        let house_pos = Vec3::new(100.0, 200.0, 10.0);
        let gym_equip_pos = Vec3::new(104.0, 200.0, 12.1); // backyard/deck bench near ±2 m Z edge!
        st.homes.push(Home {
            pos: house_pos,
            radius: 18.0,
            z_tolerance: None,
        });

        let mut street = vec![body, hair, street_shirt, street_pants, street_shoes];
        street.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut home_outfit = vec![body, hair, home_shorts];
        home_outfit.sort_unstable_by_key(|i| (i.hash, i.variant));
        let mut workout_outfit = vec![body, hair, workout_tank, workout_shorts, workout_shoes];
        workout_outfit.sort_unstable_by_key(|i| (i.hash, i.variant));

        st.refresh_piece_slots_for(&street);
        st.refresh_piece_slots_for(&home_outfit);
        st.refresh_piece_slots_for(&workout_outfit);
        st.set_preset(Character::Jason, PresetKind::Home, home_outfit.clone());
        st.set_preset(Character::Jason, PresetKind::Workout, workout_outfit.clone());

        // 1. Enter Chapter 1 house in HomeOnly mode -> captures street, equips Home outfit.
        st.in_home_zone = Some(false);
        assert_eq!(
            st.evaluate_home_switch(Character::Jason, LEAD_MAN, &street, house_pos),
            HomeSwitchAction::EquipHomeOnly {
                items: home_outfit.clone()
            }
        );
        assert_eq!(st.in_home_zone, Some(true));

        // 2. Activate home gym equipment: frame-0 detour intercepts CHARACTER_PLAYER_OUTFIT_WORKOUT
        //    (`intercepted_gym_swap = true`) while continuous `signals.activity = false`.
        let equip_act = st.evaluate_workout_with_signals(
            Character::Jason,
            LEAD_MAN,
            &home_outfit,
            WorkoutSignals {
                activity: false,
                pos: Some(gym_equip_pos),
                ..Default::default()
            },
            true,
            WORKOUT_ZONE_ENTER_TICKS,
            WORKOUT_EXIT_TICKS,
        );
        assert_eq!(
            equip_act,
            WorkoutAction::EquipWorkout {
                items: workout_outfit.clone(),
                trigger: WorkoutTrigger::GameGymSwap,
            }
        );
        assert!(st.has_workout_session(Character::Jason));

        // 3. Stay on the gym equipment for 20 consecutive ticks (> 8 s, far past WORKOUT_EXIT_TICKS=6):
        //    Workout MUST stay stably active (zero premature restore!) AND Home/Outside switch MUST
        //    strictly yield to Workout even at the ±2 m Z-edge with a doorway flag!
        for _ in 0..20 {
            let act = st.evaluate_workout_with_signals(
                Character::Jason,
                LEAD_MAN,
                &workout_outfit,
                WorkoutSignals {
                    activity: false,
                    pos: Some(gym_equip_pos),
                    ..Default::default()
                },
                false,
                WORKOUT_ZONE_ENTER_TICKS,
                WORKOUT_EXIT_TICKS,
            );
            assert_eq!(
                act,
                WorkoutAction::None,
                "must NOT prematurely restore Home/previous while still on home gym equipment"
            );
            assert!(st.has_workout_session(Character::Jason));
            assert_eq!(
                st.evaluate_home_switch_with_doorway(Character::Jason, LEAD_MAN, &workout_outfit, gym_equip_pos, true),
                HomeSwitchAction::None,
                "Workout must strictly outrank Home/Outside while workout_session is active"
            );
        }

        // 4. Verify scripted gym-equipment camera (`GymBenchPress`) is guarded while normal scenes are not.
        assert!(st.should_guard_workout_cutscene(&[0xDE5B_B51D])); // GymBenchPress
        assert!(!st.should_guard_workout_cutscene(&[0x1234_5678]));

        // 5. Step off the gym equipment and walk back into the house (> WORKOUT_SWAP_WALK_DIST = 8 m):
        //    after WORKOUT_EXIT_TICKS, cleanly restores the Home outfit and keeps HomeOnly session intact!
        let walked_inside_house = Vec3::new(94.0, 200.0, 10.0); // 10.2 m from gym_equip_pos, 6 m from house_pos (inside Home!)
        let mut restored = None;
        for _ in 0..WORKOUT_EXIT_TICKS {
            let act = st.evaluate_workout_with_signals(
                Character::Jason,
                LEAD_MAN,
                &workout_outfit,
                WorkoutSignals {
                    activity: false,
                    pos: Some(walked_inside_house),
                    ..Default::default()
                },
                false,
                WORKOUT_ZONE_ENTER_TICKS,
                WORKOUT_EXIT_TICKS,
            );
            if !matches!(act, WorkoutAction::None) {
                restored = Some(act);
            }
        }
        assert_eq!(
            restored,
            Some(WorkoutAction::Restore {
                items: home_outfit.clone(),
                reason: "Home",
                update_home_zone: Some(true),
            }),
            "stepping off gym equipment back inside Home must cleanly restore Home preset"
        );
        assert!(
            st.home_only_sessions.contains_key(&Character::Jason.key()),
            "HomeOnly pre-home session must remain intact after home workout so leaving Home later restores street outfit"
        );
    }

    #[test]
    fn per_home_z_bounds_override_inherits_global_and_persists_with_backward_compat() {
        let mut st = test_state();
        st.auto_home_outside = true;
        st.home_exit_buffer = false;
        st.home_z_tolerance = 3.5; // Global default: ±3.5 m

        // Home 1: Global (None) -> inherits global home_z_tolerance (3.5 m)
        // Home 2: Unlimited 2D override (Some(0.0)) -> ignores height even when global is tight!
        // Home 3: Tight ±2.0 m override (Some(2.0)) -> rejects dz=2.5 m even when global is Unlimited 2D!
        let h1 = Home {
            pos: Vec3::new(0.0, 0.0, 30.0),
            radius: 10.0,
            z_tolerance: None,
        };
        let h2 = Home {
            pos: Vec3::new(100.0, 0.0, 30.0),
            radius: 10.0,
            z_tolerance: Some(0.0),
        };
        let h3 = Home {
            pos: Vec3::new(200.0, 0.0, 30.0),
            radius: 10.0,
            z_tolerance: Some(2.0),
        };
        st.homes = vec![h1, h2, h3];

        // Global = 3.5 m:
        // - Home 1 inherits 3.5 m: inside at dz=2.5 m, outside at dz=5.0 m.
        assert_eq!(st.home_at(Vec3::new(0.0, 0.0, 32.5)), Some(0));
        assert_eq!(st.home_at(Vec3::new(0.0, 0.0, 35.0)), None);
        // - Home 2 overrides to Unlimited 2D (0.0): still inside at dz=20.0 m!
        assert_eq!(st.home_at(Vec3::new(100.0, 0.0, 10.0)), Some(1));
        // - Home 3 overrides to ±2.0 m: inside at dz=1.5 m, rejected at dz=2.5 m!
        assert_eq!(st.home_at(Vec3::new(200.0, 0.0, 31.5)), Some(2));
        assert_eq!(st.home_at(Vec3::new(200.0, 0.0, 32.5)), None);

        // Changing global to Unlimited (0.0):
        // - Home 1 (Global) now accepts dz=20.0 m!
        // - Home 3 (override ±2.0 m) STILL rejects dz=2.5 m!
        st.home_z_tolerance = 0.0;
        assert_eq!(st.home_at(Vec3::new(0.0, 0.0, 10.0)), Some(0));
        assert_eq!(st.home_at(Vec3::new(200.0, 0.0, 32.5)), None);

        // Changing global to tight ±2.0 m:
        // - Home 1 (Global) now rejects dz=2.5 m!
        // - Home 2 (override Unlimited 2D) STILL accepts dz=20.0 m!
        st.home_z_tolerance = 2.0;
        assert_eq!(st.home_at(Vec3::new(0.0, 0.0, 32.5)), None);
        assert_eq!(st.home_at(Vec3::new(100.0, 0.0, 10.0)), Some(1));

        // Verify per-home Z-bounds cycle: None (Global) -> 2.0 -> 3.0 -> 3.5 -> 4.0 -> 6.0 -> 10.0 -> 0.0 -> None.
        let mut h = Home::new(Vec3::new(0.0, 0.0, 0.0));
        assert_eq!(h.z_tolerance, None);
        for &expected in &HOME_Z_TOLERANCES {
            h.z_tolerance = h.next_z_tolerance();
            assert_eq!(h.z_tolerance, Some(expected));
        }
        h.z_tolerance = h.next_z_tolerance();
        assert_eq!(h.z_tolerance, None, "must wrap back from Unlimited (0.0) to Global (None)");

        // Verify backward-compatible persistence:
        // - 3-field & 4-field legacy strings decode with z_tolerance = None.
        // - 5-field strings round-trip explicit z_tolerance (including 0.0 Unlimited 2D).
        // - Negative z_tolerance or >5 fields are rejected cleanly.
        let legacy = decode_homes("1,2,3;10,20,30,25;100,200,300,18,2.0;400,500,600,40,0.0;7,8,9,18,-1.0;1,2,3,4,5,6");
        assert_eq!(
            legacy,
            vec![
                Home { pos: Vec3::new(1.0, 2.0, 3.0), radius: 18.0, z_tolerance: None },
                Home { pos: Vec3::new(10.0, 20.0, 30.0), radius: 25.0, z_tolerance: None },
                Home { pos: Vec3::new(100.0, 200.0, 300.0), radius: 18.0, z_tolerance: Some(2.0) },
                Home { pos: Vec3::new(400.0, 500.0, 600.0), radius: 40.0, z_tolerance: Some(0.0) },
            ]
        );
        let encoded = encode_homes(&st.homes);
        assert_eq!(encoded, "0.00,0.00,30.00,10;100.00,0.00,30.00,10,0.0;200.00,0.00,30.00,10,2.0");
        assert_eq!(decode_homes(&encoded), st.homes);

        // Verify individual Home editor page has EROW_Z_TOLERANCE with Global / override labels.
        st.home_z_tolerance = 3.5;
        st.editing_home = 0;
        let rows0 = home_rows(&st, None);
        assert_eq!(rows0.len(), 4);
        assert_eq!(rows0[EROW_Z_TOLERANCE].detail, "Global (±3.5 m)");
        st.editing_home = 1;
        let rows1 = home_rows(&st, None);
        assert_eq!(rows1[EROW_Z_TOLERANCE].detail, "Unlimited (2D)");
        st.editing_home = 2;
        let rows2 = home_rows(&st, None);
        assert_eq!(rows2[EROW_Z_TOLERANCE].detail, "±2 m");
    }

    #[test]
    fn contextual_presets_is_right_below_enabled_on_main_lock_page() {
        let st = test_state();
        let main_rows = rows(&st);
        assert_eq!(ROW_ENABLED, 0);
        assert_eq!(ROW_PRESETS_SUBMENU, 1);
        assert_eq!(ROW_FULL_LOCK, 2);
        assert_eq!(ROW_CLOTHING_ONLY, 3);
        assert_eq!(ROW_SLOT_BASE, 4);
        assert_eq!(main_rows.len(), 24);
        assert_eq!(main_rows[ROW_ENABLED].label, TR.t("common.enabled"));
        assert_eq!(main_rows[ROW_PRESETS_SUBMENU].label, TR.t("lock.presets"));
        assert_eq!(main_rows[ROW_CLOTHING_ONLY].label, TR.t("lock.clothing_only"));
        assert_eq!(main_rows[ROW_WARDROBE_FIX].label, TR.t("lock.wardrobe_fix"));
    }

    #[test]
    fn ensure_anchor_prefers_owned_wardrobe_jewelry_over_unowned_fallback() {
        let mut core = Core::default();
        let body = item(0x9001, 0);
        let owned_ring = item(0x6050, 0);
        core.catalog = crate::shared::Catalog::with_kinds(&[
            (body.hash, 0x0000_0001),
            (owned_ring.hash, 0x7939_AA29), // rings -> prio 0
        ]);
        let mut st = LockState::new(Rc::new(RefCell::new(core)));
        st.refresh_piece_slots_for(&[body, owned_ring]);
        st.owned_anchor_by_model.insert(LEAD_WOMAN.hash(), owned_ring);

        let mut bare_lucia = vec![body];
        st.ensure_anchor_accessory(LEAD_WOMAN, &[body], &mut bare_lucia);
        assert!(
            bare_lucia.contains(&owned_ring),
            "must prefer already-owned tiny Wardrobe jewelry over unowned Lucia prison anklet 0x71FA_0D78"
        );
        assert!(
            !bare_lucia.contains(&item(shared::FALLBACK_ANCHORS_LUCIA[0], 0)),
            "must not attach unowned 0x71FA_0D78 when an owned tiny Wardrobe ring is cached"
        );
    }

    #[test]
    fn held_items_do_not_escape_workout_or_preset_merges_or_change_saved_looks() {
        let mut st = test_state();
        st.clothing_only = false;
        st.keep_anchor_accessory = false;
        let nose = item(0x01C26B79, 1);
        let shirt = item(0x2001, 0);
        let saved = vec![shirt, nose];
        st.set_preset(Character::Jason, PresetKind::Home, saved.clone());
        st.lead_locks.insert(Character::Jason.key(), saved.clone());
        st.core.borrow_mut().holds.update(LEAD_MAN.hash(), nose.hash, true, "test");
        assert_eq!(st.merge_workout_target(LEAD_MAN, &[shirt], &saved), vec![shirt]);
        assert_eq!(st.merge_workout_target(LEAD_WOMAN, &[shirt], &saved), saved);
        assert_eq!(plan_preset_equip(&mut st, LEAD_MAN, &[shirt], saved.clone()), (vec![shirt], false));
        assert_eq!(st.preset(Character::Jason, PresetKind::Home), saved);
        assert_eq!(st.lead_locks[&Character::Jason.key()], saved);
    }

    #[test]
    fn wardrobe_fix_toggle_persists_and_submenu_rows_match() {
        let mut st = test_state();
        assert!(st.auto_strip_anchor_wardrobe, "default ON");
        assert!(st.watching(), "auto_strip_anchor_wardrobe keeps watcher active when enabled");
        let wrows = wardrobe_fix_rows(&st);
        assert_eq!(wrows.len(), 4);
        assert_eq!(wrows[WROW_DIAGNOSE].label, TR.t("lock.wardrobe_diagnose"));
        assert_eq!(wrows[WROW_FIX_NOW].label, TR.t("lock.wardrobe_fix_now"));
        assert_eq!(wrows[WROW_AUTO_STRIP_ANCHOR].label, TR.t("lock.auto_strip_anchor"));
        assert_eq!(wrows[WROW_STATUS].label, TR.t("lock.wardrobe_status"));
        assert_eq!(wrows[WROW_STATUS].detail, TR.t("lock.wardrobe_status_ready"));

        st.last_wardrobe_status_badge = Some(String::from("Fixed (2)"));
        st.last_wardrobe_status_msg = Some(String::from("Wardrobe Fix: stripped 2 restricted items"));
        let wrows_after = wardrobe_fix_rows(&st);
        assert_eq!(wrows_after[WROW_STATUS].detail, "Fixed (2)");
        assert_eq!(
            wrows_after[WROW_STATUS].description,
            "Wardrobe Fix: stripped 2 restricted items"
        );

        let mut store = MemStore::default();
        st.auto_strip_anchor_wardrobe = false;
        st.save_to(&mut store);
        let mut loaded = test_state();
        loaded.load_from(&store);
        assert!(!loaded.auto_strip_anchor_wardrobe);
        assert!(!loaded.watching());
    }
}
