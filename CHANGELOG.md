# Changelog

## v0.5.22-beta.11

- The wardrobe check leaves owned piercings in place. Missing catalog entries, armor, activity outfits, story locks and flag bit 3 alone no longer trigger removal. The check cannot predict whether the game will accept a save.
- If vi_body.dll is loaded, the menu suggests testing with it disabled. Its role in failed saves is unconfirmed.
- Both characters’ old restore exclusions reset once. Earlier versions recorded manual removals and fixer removals identically, so take pieces off again if you want them excluded. This update does not equip anything or edit saved looks. Update both mods to avoid the old fixer creating new exclusions.

## v0.5.22-beta.10

- The fixer leaves saved locks, homes and presets intact and filters automatic restores and queued outfit requests.
- Pieces removed by the fixer stay off for that character until you select them again. Updated versions of Outfit Tools and Appearance Menu share these choices. Saved looks stay unchanged.
- Last Result checks the live outfit again after 3 and 10 seconds. The log identifies pieces added by automatic restores and why.

## v0.5.22-beta.9

- Fixed a movement lock after closing the menu. New keyboard or controller inputs no longer prolong the block, and held menu buttons can only delay movement briefly.

## v0.5.22-beta.8

- **Wardrobe Save Fixer — Full Jason & Lucia Coverage + Unmistakable In-Menu Confirmation**:
  - **Root causes fixed in GTA VI `1.0.2.1` (verified via IDA)**:
    - Replaced default-deny `is_clothing_item` filtering in `Wardrobe Save Fixer` with GTA VI's complete wearable classifier (`is_wardrobe_wearable_item`), catching **Armor** (`armorarm`, `armorloadout`, `armorleg`, `armortorso`), **Piercings/Earrings**, **Wigs/Hair Accessories/Teeth Grills**, **Activity Outfits** (`0x5A9A_00A4` Workout, `0x4A19_048D` Jason shower towel, etc.), and any item with restricted `CItemDatabase` flags — while preserving body/hair/genitals and RAGE9 internal drape presets (`hempresets`, `hoodiepresets`, `collarsizepresets`, etc.).
    - Fixed `CItemInfo + 0x18` restricted flag check to verify **BOTH bit 0 (`0x1`) AND bit 3 (`0x8`)** (`sub_14333A450`: `(flags & 0x9) == 0`).
    - Fixed `CInventory` ownership check to verify `CInventoryItem + 0x18` **`count > 0`** (and restore `count = 1` when an existing entry is depleted), and fixed `UnlockManager` checking (`UNLOCK_0` bit 4 + `UNLOCK_1` bit 2 with `a3 = 0` on `0x0150_03E0`, stripping story-locked vanilla items cleanly instead of leaving them stuck).
    - Scrubs stripped unowned mod anchors from active `locked_items` (saved to `store.txt`), `home_only_sessions`, and clothed presets so `Outfit Lock` never puts a stripped anchor back onto Jason/Lucia.
  - **Unmistakable Confirmation Messages & Full Audit Logging**:
    - Added a live **`Last Result`** status row inside `F7 -> Outfit Lock -> Wardrobe Save Fixer` (updated & refreshed immediately on Diagnose/Fix/Auto-Strip) PLUS deferred post-Wardrobe toast delivery once `SHOP_MENU` closes (since GTA VI suppresses in-world `UI_MSG_QUEUE` hints while `SHOP_MENU` is open) and zero silent failure paths.
    - Logs every worn item (`hash:variant`, resolved name, piece/DB kind, `CItemInfo+0x18` flags, catalog/inventory/count/style/unlock status, and verdict) to `viper.log` on Diagnose/Fix.

## v0.5.22-beta.7

- **New: Wardrobe Save Fixer (`F7 > Outfit Lock > Wardrobe Save Fixer`) — fixes GTA VI's `"Current outfit can't be saved"` / `"Restricted ~1~ can't be saved"` Wardrobe error cleanly and 100% savegame-safely!**
  - **Root cause found in GTA VI `1.0.2.1`**: lingering unowned mod anti-reset anchors (such as Lucia's restricted story prison anklet `0x71FA_0D78` or Jason's bangle `0xBD78_0BCC`), unowned vanilla Wardrobe pieces, or restricted/non-catalog/NPC/pack items (`CItemDatabase` lookup `0x00B1_ED80`, `CItemInfo + 0x18` bit 0, `CATALOG_TREE` `0x0ABB_8E50`, `CInventory` `*(inv + 0x90)`, `UnlockManager`) silently block GTA VI's native `"Save Current Outfit"` button.
  - **Diagnose Current Outfit**: inspects every worn wearable against live `CItemDatabase`, `CItemInfo + 0x18` bit 0, `CATALOG_TREE`, `CInventory`, and `UnlockManager`, notifying the exact breakdown (Mod Anti-Reset Anchor, Unowned Vanilla Wardrobe Item, Restricted / Non-Catalog / NPC / Pack Item, or Bare/0 items) and logging every blocking piece name & hash to `viper.log`.
  - **Fix Current Outfit for Wardrobe Save (1-click)**: strips lingering unowned mod anti-reset anchors when other clothes are worn, cleanly grants legitimate unowned vanilla `CItemDatabase + CATALOG_TREE` items into `CInventory` via GTA VI's native item factory (never forging non-catalog items into savegames!), and strips truly restricted / non-catalog / NPC / pack blocking pieces while keeping all valid Wardrobe items intact.
  - **Auto-Strip Mod Anchor on Wardrobe Open (ON by default, in-game & Launcher UI)**: detects native Safehouse Wardrobe (`CHAN_SHOP_MENU` `0x4CE0_2008`) and automatically strips lingering unowned mod anti-reset anchors whenever real clothes are worn (while leaving bare/naked outfits untouched).
  - **Owned-Anchor Preference**: when `Keep Anchor Accessory` needs an anti-reset anchor for an unclothed outfit, Outfit Tools now prefers an already-owned tiny Wardrobe ring/anklet/bracelet/watch from `CInventory` before ever falling back to `0xBD78_0BCC` / `0x71FA_0D78`.

## v0.5.22-beta.6

- **Fixed: Gym Outfit and Home/previous outfit flashing back and forth continuously when activating home gym equipment with `Home Only` + tight Home Elevation Bounds (`±2 m`).**
  - **Distinguished one-shot intercepted gym swaps (`INTERCEPTED_PLAYER_WORKOUT`) from continuous workout scripts**: previously, frame-0 blocking `CHARACTER_PLAYER_OUTFIT_WORKOUT` (`0x5A9A_00A4`) cleared `me.is_wearing(WORKOUT)` and started `WorkoutTrigger::Activity` instead of `WorkoutTrigger::GameGymSwap`, so after 6 ticks (~2.4 s) at a home gym without a matching continuous script name, Outfit Lock prematurely restored Home/previous outfit while still on the gym equipment — causing GTA VI to re-trigger the gym outfit in an infinite ping-pong loop! Intercepted gym swaps now enter `WorkoutTrigger::GameGymSwap` (staying smoothly active while on the equipment and cleanly restoring Home once stepping off/walking away), sports-tagged custom gym containers blocked inside Home now classify as `INTERCEPTED_PLAYER_WORKOUT` instead of `INTERCEPTED_PLAYER_HOME_DOORWAY`, `evaluate_home_switch_with_doorway` strictly yields whenever `has_workout_session(who)` is active, stale doorway flags are drained while working out, and `tick_workout_cutscene` preserves the Workout guard during scripted gym equipment cameras.
- **QoL: Moved `Contextual Presets` to the top of the Outfit Lock page (right below `Enabled`)** in both the in-game `F7` menu and the Launcher settings UI (`viper_outfit_lock.ui.html`).
- **QoL: Per-Home `Home Elevation (Z) Bounds` override (`F7 > Outfit Lock > Contextual Presets > Homes > Home N`)**:
  - Defaults to **`Global`** (inherits the global `Home Elevation (Z) Bounds` setting) and cycles cleanly through `Global` → `±2 m` → `±3 m` → `±3.5 m` → `±4 m` → `±6 m` → `±10 m` → `Unlimited (2D)` → `Global` per individual Home.
  - Persists cleanly in `outfit_lock.homes` (`x,y,z,radius[,z_tol]`) with 100% backward compatibility for existing 3- and 4-field saved Homes, and translated across all 21 languages (`check-i18n.py`: 0 problems).

## v0.5.22-beta.5

- **Fixed: 4 shower-towel, morning wake-up cutscene, and uncontrolled companion Sleepwear/shower edge cases.**
  - **1. Shower towel -> leaving house / sitting on bed to sleep (Player)**: `guard_should_block` / `detour_ped_apply` now blocks GTA VI's towel-drop -> default-underwear swap at **frame 0** under `GUARD_FLAG_HOME_THRESHOLD` / `GUARD_FLAG_STRICT` (even when `GUARD_FLAG_SLEEP_WATCH` is OFF or `inc.len() <= 2`) and emits `INTERCEPTED_PLAYER_TOWEL_DROP` without mis-triggering Sleepwear when walking out the front door. Broadened sleep/bed scene detection (`on_bed`, `bed_sit`, `bed_enter`, `bed_exit`), allowed active bed/sleep entry (`signals.activity || signals.time_skip`) to transition directly out of a towel into `Sleepwear`, and honored `towel_drop_intercepted` so walking out in a towel or dropping the towel restores `Home Only` / `Outside` / `Home` / `Locked` directly with zero default-underwear flash.
  - **2. Uncontrolled Other Protagonist exiting shower**: fixed the `prev_other == cur` ordering bug in `tick_other` (which previously overwrote `st.other.last_items` before `evaluate_other_lead_full`), added `other_in_shower_or_towel` tracking + `INTERCEPTED_COMPANION_TOWEL_DROP`, and treated post-shower exit as an explicit Home/Sleep re-entry transition so the uncontrolled companion immediately receives their saved `Sleepwear` or `Home` / `Locked` outfit instead of auto-dressing back into GTA VI's nighttime clothing.
  - **3. Player Sleep Outfit during morning wake-up cutscene**: `watch_tick` previously cleared both `0x0277_8520` apply guards and paused Outfit Lock during the safehouse bed/morning wake-up cutscene when `Allow Cutscene Outfits` was ON, letting GTA VI show default underwear until the wake-up cutscene ended. Added `should_guard_sleep_cutscene` + focused `tick_sleep_cutscene` / `tick_other_sleep_cutscene` so safehouse sleep/wake-up cutscenes keep `GUARD_FLAG_SLEEP_WATCH` (+ `GUARD_FLAG_STRICT`) armed and enforce Sleepwear smoothly through wake-up — while still pausing Outfit Lock completely during normal story/mission cutscenes.
  - **4. Uncontrolled Other Protagonist Sleep Outfit on sleep / bed entry / wake-up**: shared the active player's safehouse sleep context (`last_player_sleep_context` & 10 s `last_player_sleep_time_skip_ms`) with a companion in the same interior or within 25 m, checked `active_scenes` for sleep/bed/wake-up scenes on the companion, detected already-worn default morning/night underwear at Home (distinct from their Home preset), ran companion Sleepwear protection during sleep/wake-up cutscenes, bypassed the 1.2 s companion scan throttle on frame-0 guard interceptions (`peek_intercepted_companion_event`), and pre-warmed the companion's `Sleepwear` and `Home` presets in `tick_other`.

## v0.5.22-beta.4

- **Fixed: 1–2 second default-outfit flash when exiting Home with `Home Only (Restore Previous)` and tightened the Home Exit Buffer switch.**
  - **5-second post-exit `GUARD_FLAG_HOME_THRESHOLD` guard window (`HOME_EXIT_GUARD_MS`)**: previously, `GUARD_FLAG_HOME_THRESHOLD` dropped to `0` on the exact tick `in_home_zone` flipped `true -> false` (even before `apply_items` finished streaming or during the post-apply cooldown), allowing GTA VI's safehouse doorway/hallway forced default-outfit swap (`Ped_ApplyOutfitRequest`) to slip through for 1–2 seconds before the original outfit finished restoring. `GUARD_FLAG_HOME_THRESHOLD` now stays armed for 5 seconds after exiting Home (for both player and companion, across `Home Only`, `Home & Outside`, `Outside Only`, and post-Workout/Sleep safehouse exits) and backs it with a reactive fallback restore — while still passing through quick-gear (`mode != 0`), single-slot edits, Wardrobe/Shop, Appearance Menu, VIper menus, and allowed Shower/Towel/Swim/Sleep transitions (and clearing immediately whenever a menu/wardrobe opens or a manual outfit action runs).
  - **Instant `Home Only` (`Home Restore`) pre-warm pinning on Home entry**: entering Home in `Home Only` mode now immediately pins `pre_home_items` into `Core::prepared` *before* applying the Home preset (while every drawable is already resident in RAGE9 streaming memory — ~0.2 ms, zero disk I/O, no 6.5 s wait), and `prewarm_next_preset` tracks `Core::has_prepared(&target)` with a fast `1.2 s` settle window if hair/tattoos/piercings change inside Home — eliminating 1–2 s cold streaming on exit.
  - **Doorway-assisted exit inside the Home Exit Buffer band**: when `detour_ped_apply` intercepts GTA VI's forced safehouse doorway default-outfit swap at frame 0 (`INTERCEPTED_PLAYER_HOME_DOORWAY` / `INTERCEPTED_COMPANION_HOME_DOORWAY`), if the player has already stepped past their configured Home radius/height (`!inside`, inside the `+6 m` / `+1 m` exit buffer band), Outfit Lock immediately completes the `Restore Previous` / `Outside` switch on that tick instead of waiting another 6 metres — while still keeping the Home outfit with zero flash whenever the player is still inside the Home cylinder (e.g. Apartment 202's landing) and preserving full `+6 m` hysteresis when no doorway swap occurs.

## v0.5.22-beta.3

- **Fixed: Sleepwear preset not switching / not kept into the next morning (GTA VI dressing Jason/Lucia in default morning underwear or underwear + shirt).**
  - **Engine-guaranteed sleep time-skip & morning attire detection**: detects GTA VI's 2–16 hour safehouse bed clock jump (`g.clock()` while staying within 25 m), broadened sleep/bed/wake-up AnimScene/script matching (`in_bed`, `get_in_bed`, `get_out_of_bed`, `lie_in_bed`, `safehouse_bed`, `bed_sleep`, `bed_wake`, `wake_up`, `wakeup`, `pajama`, `nightwear`), and intercepts GTA VI's default morning underwear / underwear + shirt attire (no pants, no shoes) at **frame 0** inside `Ped_ApplyOutfitRequest` (`GuardItemKind::CoreUnderwear`).
  - **Keep Sleepwear into the next morning**: active Sleepwear sessions now stay worn and enforced *through* wake-up and into the next morning instead of stripping off 2.4 s after the sleep animation ends — exiting cleanly when leaving Home (or walking > 25 m away when no Homes are saved), starting a Workout, or manually changing/equipping another outfit.
- **Fixed: switching protagonists at Home with a naked Home preset resetting the other protagonist to the default outfit.**
  - **Companion frame-0 seqlock snapshot (`GUARD_COMPANION_CUR_*`)**: `detour_ped_apply` previously passed an empty `cur_hashes` slice for the companion protagonist, causing frame-0 default-outfit blocking to always pass through on the companion. The companion now has its own lock-free seqlock item snapshot and arms `GUARD_FLAG_STRICT` for naked/minimal Home presets!
  - **Immediate protagonist-switch handoff & 10 s post-switch enforcement window**: `sync_character` now clears stale `other_in_home` and `OtherWatch` scan/backoff state on protagonist switches so the newly-backgrounded protagonist is protected on the very next tick, and `other_lead_decision` immediately restores a naked Home companion if GTA VI's switch script resets them to default clothes (even when `Full Lock` is OFF).

## v0.5.22-beta.2

- **Unified Appearance Menu `bbc-mods`-safe anti-reset anchor fallback across EVERY Outfit Tools category & module**:
  - Shared single source of truth (`shared::FALLBACK_ANCHORS_JASON` / `shared::FALLBACK_ANCHORS_LUCIA`) across **Outfit Lock** (Home, Workout, Outside, Sleepwear, Home Only, Full Lock, Slot Locks, Restore Now, Other Protagonist), **Outfit Layers** (`Browse & Layer Piece` layer removal), and **NPC Slot Unequip** (`Keep 1 Tiny Accessory (Anti-Fallback)` on `Include Player` / companion Jason & Lucia).
  - Fixed `ensure_anchor_accessory` priority so Jason/Lucia's Appearance Menu fallback anchor (`0xBD78_0BCC` / `0x71FA_0D78`, or an already-worn Appearance Menu anchor) is always preferred over bulky priority-6 items (gloves, sunglasses, neckwear) and also fires when the ped started unclothed (`piece_slots` empty while `known_non_clothing` is populated).
  - Updated **NPC Slot Unequip** so stripping all clothing on Jason or Lucia cleanly strips all selected slots and injects Appearance Menu's fallback anchor instead of leaving a shoe, shirt, or pants behind (and never strips an already-worn Appearance Menu fallback anchor).
  - Updated **Outfit Layers** (`Browse & Layer Piece`) so removing your last clothing layer keeps/injects Appearance Menu's fallback anchor when `Keep Anchor Accessory` is ON.

## v0.5.22-beta.1

- **New: Per-protagonist Sleepwear Preset & Auto-Switch Sleepwear (`F7 > Outfit Lock > Contextual Presets` + Launcher UI).**
  - Added **Save Current Outfit as: Sleepwear** and **Equip & Lock: Sleepwear Outfit** for each protagonist (Jason & Lucia each keep their own saved Sleepwear preset, supporting Appearance Menu, Modmee, and native wardrobe outfits — both clothed and unclothed).
  - Added **Auto-Switch Sleepwear Outfit** toggle (ON by default whenever a Sleepwear preset is saved; also configurable in the VIper Launcher Settings UI `viper_outfit_lock.ui.html`). Automatically intercepts GTA VI's default sleepwear/robe outfit swaps (`CHARACTER_PLAYER_OUTFIT_SLEEPWEAR_01`, `SLEEPWEAR_02`, `ROBES_001`) at frame 0 via `Ped_ApplyOutfitRequest` (`GUARD_FLAG_SLEEP_WATCH`) and watches active sleep scenes/scripts (`AWARD_ACTION_SLEEP_001`, `sleep`, `go_to_bed`, `bed_rest`), pre-warming your Sleepwear preset for instant swaps and restoring your Home / Outside / Locked / previous outfit when done (works for both protagonists!).
  - **Appearance Menu Anti-Reset Anchor Fallback for Unclothed Outfits**: extended `Keep Anchor Accessory (Anti-Outfit-Reset)` (`ensure_anchor_accessory`) with Appearance Menu's 5 `bbc-mods`-safe fallback anchor hashes (`0xBD78_0BCC`, `0x3C0C_BB33`, `0x82F4_0164` for Jason; `0x71FA_0D78`, `0x2416_B112` for Lucia) so unclothed Sleepwear (and unclothed Home/Workout/Outside) presets never trigger RAGE9's 0-item default-outfit reset even when no live or remembered jewelry/piercing is worn.

## v0.5.21

- **Fixed: outfit & quick-wheel accessory (hat / glasses / mask) swap hitching and `Appearance Menu` hook coexistence.**
  - **Chained `Ped_ApplyOutfitRequest` (`0x02778520`) forced-swap guard**: upgraded `install_apply_guard` to cleanly chain onto pre-existing `E9` / `FF 25` detours (such as `Appearance Menu`'s `char_swap` or `bbc-mods`) instead of giving up (`Ok(None)`) and falling back to double-rebuild reactive restores.
  - **Eliminated `OUTFIT_CONTAINER_LOCK` + `VirtualQuery` overhead on Outside outfits and quick-gear toggles**: added an O(1) lock-free `guard_fast_decision` path inside `detour_ped_apply` that resolves exact preset hashes (`Swimwear`, `Sleepwear`, `Robes`, `Workout`), layered/partial applies (`mode != 0`), and non-strict Outside states (`!strict_or_home`) in ~5 ns before ever calling `OUTFIT_CONTAINER_FIND` or `SafeMem`, and doubled `SafeMem`'s region cache to 32 slots.
  - **Eliminated 4× `OUTFIT_LOCK` + script-pool alloc/free contention on every steady-state tick**: added a `SafeMem`-guarded lock-free `PedClothComponent` fingerprint cache (`read_ped_items_cached`) for both the player (`watch_tick`, 400 ms) and companion (`tick_other`, 1200 ms), skipping `Outfit::of` completely when clothes haven't changed and yielding cleanly when `PedClothComponent` reports `count == 0` mid-rebuild on GTA VI's clothing worker thread.
  - **Eliminated synchronous 916 KB `NPC_CACHE` parses & infinite miss re-probes on hot ticks**: routed `layers::tick` and `lock::tick` / `tick_other` preset refreshes strictly through `know_live_items` and absorbed `Catalog::is_missed` hashes into `known_non_clothing` so `all_known` converges immediately after one probe.
  - **Eliminated synchronous `FlushFileBuffers` log stalls on mirrored companion accessory toggles & redundant `PED_IS_WEARING` calls**: removed the unconditional diagnostic `outfit changed` log in `tick_other`, combined companion dress logs into one line, updated `last_outfit_change_ms` on companion changes, invalidated `HomeOnly` pre-warm slots on re-entry, and cached `PED_IS_WEARING(WORKOUT/SWIMWEAR/SLEEPWEAR/ROBES)` per `(ped_addr, items_sig)`.

## v0.5.20

- **Fixed: interaction-wheel hat, glasses, and mask equips on Jason blocked by the `v0.5.19` forced-swap guard.**
  - Upgraded the frame-0 `Ped_ApplyOutfitRequest` (`0x02778520`) interceptor (`guard_should_block` / `detour_ped_apply`) to be **slot-aware and fail-open**: it now classifies newly added items via lock-free O(1) `PIECES_GLOBAL` probes (`CoreShirt`, `CorePants`, `CoreShoes`, `QuickGear`, `Other`), fast-paths layered/partial applies (`mode != 0`), falls back to `CONT_ITEM_COUNT`/`CONT_ITEMS` (`+0x8C`/`+0x90`) when `CONT_LIVE_ITEM_COUNT` (`+0x18C`) is empty, and never blocks unreadable/non-custom wheel requests or non-clothing multi-hash swaps (Jason's hair-tuck + beard/stubble/mustache/body-hair morphs). Still blocks genuine multi-slot forced default-outfit swaps (`>= 2` core clothing slots added simultaneously) and forced Workout/disallowed special swaps at frame 0.
- **Fixed: remaining hitching when manually adding/removing hats, masks, or glasses while wearing your Outside outfit.**
  - Added `Catalog::know_live` / `refresh_live_piece_slots_for` so live ped observations (`watch_tick` / `tick_other`) probe `PIECES_GLOBAL` in O(1) only and **never** trigger a synchronous 916 KB `NPC_CACHE` parse on the main game thread.
  - Added per-preset `prewarmed_preset_keys` tracking so toggling hats, glasses, or masks (and any resulting hair-tuck hash swap) no longer invalidates or re-streams already pre-warmed `Home` / `Workout` `PreparedOutfit` handles in the background.
  - Extended `preserve_companion_quick_gear` to also preserve the companion protagonist's live `Slot::Hair` (hair-tuck / beard-trim) when mirroring a hat or mask, preventing redundant companion ped rebuilds.

## v0.5.19

- **Fixed: zero-frame default-outfit flash & remaining hitch on automatic outfit swaps and hat/glasses/mask toggles.**
  - **Engine-level zero-flash `Ped_ApplyOutfitRequest` (`0x02778520`) forced-swap guard**: blocks GTA VI's doorway / apartment forced-clothing threshold swaps (e.g. stepping onto Apartment 202's landing while still inside your Home cylinder) and forced default gym swaps at **frame 0** before `PedOutfitComponent::ApplyOutfit` runs — eliminating the brief flash/switch to GTA VI's default graphic tee + camo shorts + sneakers even when `Full Outfit Lock` is OFF and only `Auto-Switch Home <-> Outside` is enabled. Always passes through 1–2 piece quick-gear changes (hats, glasses, masks + hair-tuck), Appearance Menu / VIper menus, native Wardrobe / Shop scenes, cutscenes, and your individually allowed Shower / Towel / Swim / Sleep events.
  - **Eliminated the 0.8 s post-swap disk-flush & handle-churn freeze**: automatic Home / Outside / Workout threshold swaps update in-memory state only (zero `store.txt` `FlushFileBuffers` / `MoveFileExW(WRITE_THROUGH)` calls on the game thread), and `PreparedOutfit` handles (LRU cap 8) are now **reused in place** across repeated swaps instead of released and re-created every 2 seconds (verified live in GTA VI at ~0.20 ms per repeat swap).
  - **Zero-churn hat, glasses, and mask toggles**: `prewarm_next_preset` now waits `4.5 s` after any live outfit change (`PREWARM_SETTLE_MS`), preventing background outfit-handle creation/streaming churn while toggling hats, glasses, or masks, and extended companion quick-gear unequip grace to `4.5 s`.
- **Fixed: `"Equipment"`-only Gym Outfit Switching now activates for the off-character (companion protagonist).**
  - When `Workout Trigger` is set to `Equipment` (equipment-only) and the active protagonist starts using gym equipment (home gym or public gym), Outfit Lock now shares the active workout context (`last_player_workout_context`) with the companion protagonist in the same interior or within `25 m` (respecting 3D Z elevation bounds), switches them into their own saved `Workout` preset (also honoring intercepted companion gym swaps & active workout AnimScenes), and cleanly restores their previous outfit once the workout finishes.

## v0.5.18

- **Fixed: remaining 0.5–1 s outfit-swap hitch/freeze (profiled & eliminated live in GTA VI).**
  - **Background `PreparedOutfit` pre-streaming cache (LRU cap 4)**: upcoming contextual presets (`Home`, `Outside`, `Workout`, and `Home Only` pre-home restore) are quietly pre-streamed into GTA VI's outfit request cache while idle (~0.24 ms setup). When you cross a doorway threshold or trigger a workout, `shared::apply_to` hits the pre-streamed request and calls `PED_APPLY_OUTFIT_REQUEST` synchronously on that exact tick — dropping live GTA VI swap completion from **1,197 ms (cold)** down to **0 ms wall-clock / 0.28 ms main-thread**.
  - **Zero disk writes on automatic threshold swaps**: automatic Home <-> Outside transitions with Full/Slot locks OFF no longer flush `store.txt` to disk.
  - **No gym-staff ped-pool scans in Home buildings or right after swaps**: interiors visited inside a saved Home (apartment, hallway, lobby, garage) are remembered and excluded from full ped-pool gym staff scans (`GYM_STAFF_SCAN_MS` raised to 30 s, post-apply 2.5 s quiet window, alternating non-urgent script polling).
- **New: 3D Elevation (Z-Height) Bounds on Home & outdoor gym zones (`F7 > Outfit Lock > Contextual Presets / Homes` + Launcher UI).**
  - Configurable vertical height tolerance (`±2 m`, `±3 m`, **`±3.5 m` default**, `±4 m`, `±6 m`, `±10 m`, or `Unlimited (2D)`), so standing in a ground-floor lobby or underground parking garage directly below an apartment marker never triggers your upstairs Home outfit. Existing saved Homes migrate cleanly preserving their full `(x, y, z, radius)` coordinates.
- **New: Individual optional exception toggles (`Allow Shower`, `Allow Towel`, `Allow Swim / Scuba`, `Allow Sleep`) + Launcher Settings UI (`viper_outfit_lock.ui.html`).**
  - Split the legacy combined `Allow Shower / Towel / Swim / Scuba` toggle into 4 independent persisted toggles (`Allow Shower`, `Allow Towel`, `Allow Swim / Scuba`, and `Allow Sleep` backed by verified GTA VI sleepwear/robe outfit & sleep/shower action hashes), cleanly migrating existing `allow_special` preferences.
  - Added a custom VIper Launcher HTML settings UI (`viper_outfit_lock.ui.html`) exposing all 4 activity toggles, Home Elevation (Z) Bounds, Home/Outside Mode, Home Exit Buffer, Auto-Workout, Workout Trigger, Keep Anchor Accessory, and hotkeys. Translated across all 21 languages (`check-i18n.py`: 0 problems).

## v0.5.17

- **Fixed: remaining 1–2 second hitch/freeze when changing clothing (measured & eliminated in live GTA VI).**
  - **Eliminated spurious NPC-set disk streaming stalls & synchronous 916 KB `NPC_CACHE` parses on normal clothing swaps**: `Core::hold_sets_for` now probes `PIECES_GLOBAL` in O(1) first and skips items already loaded in the live catalog (previously, any protagonist/wardrobe item that also appeared in `NPC_CACHE` parsed the 916 KB NPC index and fired a `SET_REQUEST` NPC model+set stream, stalling swaps by 1,000+ ms!). `Core::release_unused_sets` now returns immediately in 0 ns when no NPC sets are held, and `Catalog::know` probes `PIECES_GLOBAL` before touching `NPC_CACHE`.
  - **Eliminated 40 ms startup & 10 ms per-piece 20,000-entry catalog scans**: `Catalog` now resolves worn/preset/locked pieces on demand via O(1) SwissTable probes into `PIECES_GLOBAL` (no eager 19,829-piece table scan at startup) and exposes append-only delta cursors (`entries_since`, `sports_since`), dropping `+1` newly streamed garment classification in both `Outfit Lock` and `Outfit Layers` from ~9.6 ms down to `< 0.1 ms`.
  - **Eliminated `OUTFIT_LOCK` contention storms during outfit swaps**: cached `allow_supported()` / `sets_supported()` once per session, pre-marked already-worn items as allowed, batched `allow_items` into a single `OUTFIT_LOCK` acquisition (after lock-free `has_style` filtering), and cached the 12-byte streaming request ID inside `stream()` so per-frame `OUTFIT_REQUEST_IS_LOADED` polls never re-acquire `OUTFIT_LOCK`.
  - **Eliminated spurious `"hair & piercings"` re-applies on unlocked clothing changes**: when a player changes an unlocked garment in Wardrobe or Appearance Menu (`Slot Locks` / `Clothing Only`) that natively hides a piercing or body hair, Outfit Lock no longer triggers a redundant full-outfit re-apply (while still restoring body hair and piercings whenever a locked outfit/slot actually drifts).
  - **Completed companion headwear unequip grace coverage & reduced steady-state overhead**: unequipping pre-worn hats, glasses, or masks now also arms the 2.5 s companion grace window (`QUICK_GEAR_UNEQUIP_GRACE_MS`), `watch_tick` shares a single `anim_scenes()` poll with workout detection, deferred store flushes (`DEFERRED_SAVE_MS = 2.5 s`) cover both manual and automatic preset equips, and removed the post-dress 800 ms diagnostic `Outfit::of` read on the companion protagonist.

## v0.5.16

- **New: `Keep Anchor Accessory (Anti-Outfit-Reset)` toggle in `F7 > Outfit Lock` (default ON, persisted in `store.txt` and `settings.toml`).**
  - Matches `NPC Slot Unequip`'s anti-fallback guard inside **Outfit Lock** (presets, Home/Outside/Workout auto-switch, Full Lock restores, Restore Locked Outfit Now, and companion protagonist): whenever an outfit or preset would leave **0 wearable clothing/piercing items** (e.g., a bare Home preset with only body/skin/hair/genitals), Outfit Lock keeps 1 tiny unobtrusive accessory (preferring a live ring, anklet, bracelet, watch, necklace, or piercing, else the smallest tiny accessory previously seen on that character or in their saved presets) so GTA VI does not force a default outfit switch (blue jeans + black tank top).
  - Complete no-op whenever the outfit already wears any clothing item or piercing/earring, and never fights Appearance Menu or loops against itself.

## v0.5.15

- **Fixed: main-thread hitch / freeze when unequipping headwear, masks, or glasses (and when new AnimScenes / newly streamed pieces appear).**
  - Replaced `NAMES_GLOBAL` full-table linear scans in `shared::resolve_name` / `read_names_for`
    with GTA VI's exact verified **O(1) SwissTable probe** (`0x04DA8300`: `h2 = hash & 0x7F`,
    `group = (hash >> 7) & (n - 1)`, stop on `0x80` EMPTY) batched over a single `SafeMem` cache
    (`resolve_names`), eliminating 50–300 ms main-thread freezes whenever unequipping a hat, mask,
    or glasses spawns a new AnimScene or script hash checked by Auto-Workout.
  - Replaced full 20,000-piece rescans in `Catalog::know()` and `pieces_listed()` with GTA VI's
    verified **O(1) SwissTable probe** into `PIECES_GLOBAL` (`0x03E4A0BD`), so newly streamed hair
    / eyewear / headwear pieces classify in nanoseconds without triggering full catalog rescans.
  - Added a 2.5 s unequip grace window (`QUICK_GEAR_UNEQUIP_GRACE_MS`) after the main player takes
    off a hat, glasses, or mask so GTA VI finishes the companion's native unequip animation without
    `tick_other` firing a redundant ped rebuild.
  - Added zero-allocation fast-paths to `layers::refresh_piece_kinds_for` and `lock::tick`'s
    preset / locked-outfit slot checks.

## v0.5.14

- **Fixed: companion protagonist stripping hats, glasses, and masks ~1 s after the main character equips one (with "Also Apply to the Other Protagonist" enabled).**
  - Made companion Home <-> Outside Auto-Switch match the main protagonist's semantics: when
    neither `Full Outfit Lock` nor any `Slot Lock` is enabled, the other protagonist only switches
    outfits on Home <-> Outside zone crossings instead of continuously re-applying their preset or
    falling through to stale `lead_locks` every 1.2 s (also prevents `Home Only` outside Home from
    clobbering the restored previous outfit).
  - Even when steady-state locking (`Full Lock` or `lead_locks`) IS active on the companion,
    Outfit Lock now tracks hats, glasses/shades, and masks equipped on the main protagonist and
    preserves the companion's GTA VI-synced hat/glasses/mask while the player wears theirs (still
    blocking unrelated forced hats and motorcycle/flight helmets).

## v0.5.13

- **Fixed: body & genital hair reverting on startup / save load and character switch.**
  - `keep_live_kinds` no longer falls back to old body/genital hair or piercings baked into saved
    snapshots or Home/Workout/Outside presets when the live ped does not wear them (e.g. shaved
    characters on startup, save load, or character switch). Live ped state always wins, and
    mid-session forced strips are still undone from per-character memory.
  - Upgraded `KeptTracker` to track live-kept body/genital hair, genital shape (`bodygenitals` /
    `bodygenitals2`), and piercings **per character model** so switching Jason <-> Lucia never
    wipes either protagonist's memory.
- **Fixed: hitching during Home / Outside / Workout threshold transitions.**
  - Upgraded `SafeMem` from a 1-slot to a 16-slot region cache (eliminating tens of thousands of
    redundant `VirtualQuery` syscalls during wardrobe catalog scans), stopped `Catalog::rescan`
    from re-walking all ~15,000 non-sports items on every rescan, and cached permanently unindexed
    hashes (`misses`) with a 10 s rescan cooldown.
  - Cached session `allow_item` unlocks in `Core` (avoiding 35–45 `OUTFIT_LOCK` acquisitions on
    every outfit swap), added fast-path no-op diff checks in `equip_preset_items` (skipping
    redundant outfit rebuilds when clothes already match), deferred automatic threshold store
    saves off the swap frame (1.5 s coalesced), and skipped full ped-pool gym staff scans inside
    saved Homes.
- **Fixed: Gym / Workout Auto-Switch now works for BOTH protagonists simultaneously.**
  - Stored active workout sessions, gym debounce counters, and observed baselines **per
    protagonist** (`jason` / `lucia`) so switching characters mid-gym preserves both workout
    sessions instead of wiping them.
  - Extended companion protagonist watching (`tick_other`) to auto-switch and protect the other
    protagonist's own saved `Workout` preset whenever both Jason and Lucia visit a gym together
    (and cleanly restore each character's Home / Outside / locked / pre-workout outfit when
    leaving).

## v0.5.12

- **New: `5 m` Home radius** (F7 > Outfit Lock > Contextual Presets > Homes). Per-home radii now
  cycle `5 / 10 / 18 / 25 / 40 / 60 / 100 / 150 / 250 m` (all existing Homes keep their saved
  radii).
- **New: `Home Exit Buffer (+6 m)` toggle** (under Contextual Presets and Homes, persisted in
  `settings.toml` / `viper.toml` as `home_exit_buffer = true` by default). Turn it OFF for an exact
  `0 m` boundary that triggers immediately past your configured radius instead of waiting `+6 m`.
- **New: Decoupled `Home / Outside Mode`** (under Contextual Presets, persisted in `settings.toml` /
  `viper.toml` as `home_switch_mode`), cycling across three modes:
  - **Home & Outside** (default): equips your Home preset inside any Home and Outside preset outside.
  - **Home Only (Restore Previous)**: snapshots whatever outfit you are wearing right before entering
    a Home (including outfits picked in GTA VI's native wardrobe), equips your Home preset while
    inside, and restores that exact pre-home outfit when you leave (respecting Clothing Only, live
    body/genital hair & piercings, Workout Auto-Switch, and per-protagonist isolation — without
    overwriting your persisted lock snapshot).
  - **Outside Only**: leaves your clothes untouched when entering a Home and equips your Outside
    preset whenever you transition outside all Homes.

## v0.5.11

- **New: Automatic Workout preset switching** (F7 > Outfit Lock > Contextual Presets). When the current
  character has a saved **Workout** preset, Outfit Lock now automatically equips and protects it during
  home or public gym workouts and restores your Home, Outside, Locked, or pre-workout outfit once you
  finish (with debounce/hysteresis so there is zero flicker):
  - Detects active GTA VI workout activities (`Gym`, `GymBenchPress`, `GymBike`, `GymPullups`,
    `GymPullupsHigh`, `GymTreadmill`, workout AnimScenes, and the `CHARACTER_PLAYER_OUTFIT_WORKOUT`
    outfit state).
  - Detects when the game auto-equips its default sports/gym outfit on home gym equipment (works even
    while Full Outfit Lock is on, overriding the game's default gym clothes with your custom Workout
    preset instead of keeping street clothes on).
  - Auto-detects public gym interiors (including locker rooms) via live gym staff NPCs, and lets you
    manually toggle **Mark Current Gym / Workout Spot** for custom interiors or outdoor spots (25 m).
  - **Auto-Switch Workout Outfit** toggle (ON by default; a complete no-op until you save a Workout
    preset) and **Workout Trigger** mode (**Equipment & Gyms** vs **Equipment Only**), persisted in
    mod settings (`viper.toml` / `settings.toml`) and store, with full translations across all 21
    languages.

## v0.5.10

- **New: several Homes, each with its own radius** (F7 > Outfit Lock > Contextual Presets). Auto-Switch
  Home <-> Outside used to know one Home spot with a fixed 18 m radius. Now:
  - **Add Current Spot as a Home** marks where you stand as a Home (up to 10). Standing inside a Home,
    it moves that Home to your spot instead of adding another.
  - **Homes** lists them with their radius and how far away you are. Open one to change its
    **Radius** (10 / 18 / 25 / 40 / 60 / 100 / 150 / 250 m), **Move This Home Here** or
    **Remove This Home**.
  - You count as Home inside any Home's radius and as Outside once you are 6 m past every Home's
    radius. The other protagonist (Also Apply to the Other Protagonist) uses the same Homes.
  - Your existing Home zone carries over as Home 1 with its old 18 m radius, so nothing changes
    until you add Homes or change a radius. Homes are saved with the mod's settings.

## v0.5.9

- **Fixed: double presses in mod menus.** With several mods installed, one tap of an arrow key,
  Enter, the D-pad or A / Cross could count twice (moving two rows, or selecting and then closing
  the menu). Built on VIper 08494111, which stops the controller copy that older mods needed from
  being read a second time; one updated mod with a menu fixes it for every mod menu.

## v0.5.8

- **Menus and messages in 21 languages**: this mod now follows the language picked in the VIper launcher (or `language` under `[viper]`): English, Spanish, Brazilian Portuguese, French, German, Italian, Russian, Polish, Turkish, Ukrainian, Dutch, Czech, Swedish, Danish, Norwegian, Finnish, Romanian, Hungarian, Greek, Indonesian and Vietnamese. The menu font now draws Latin-Extended, Greek and Cyrillic text (VIper fc226270).

## v0.5.7

- **New controller chord: View + D-pad down** (hold it, 600 ms) opens the mod menus, instead of L3 + R3, which also is the game's focus mode. Change it with `pad_menu_chord` under `[viper]` in this mod's settings (for example `"L3+R3"` for the old one), and `pad_menu_hold_ms` for the hold time. Every mod uses the same chord. Arrow keys and controller buttons count once in menus. New: `game_language` under `[viper]` runs the game in any of its 13 languages, Japanese included (VIper 3b3fe10f).

## v0.5.6

- **New: Also Apply to the Other Protagonist** (F7 > Outfit Lock, off by default). While you play
  Jason, Lucia keeps her own locked outfit whenever the game has her in the world, and the other
  way round. She gets the outfit you last locked or equipped on her (Lock Full Outfit,
  Re-Snapshot, or one of her presets), or with Auto-Switch on, her own Home / Outside preset for
  where she stands. The same rules as your own lock apply: Clothing Only, slot locks, and body/genital
  hair and piercings kept as she wears them.
- When the game changes her clothes, they are put back (at most once every 4 s). Nothing is changed
  during cutscenes, or during shower/swim/scuba outfits with that option on. If something keeps
  re-dressing her (a mission that needs a specific outfit), Outfit Lock leaves her alone for
  3 minutes.
- When two or more peds share her model (multiplayer players, another mod's copies), none of them
  is touched.
- An outfit you locked before this version counts as that character's. Clear All Locks also clears
  the other protagonist's outfit.

## v0.5.5

- **Controller menus work alongside every other mod**: **L3 + R3** opens the newest mod's "VIper Mods" picker even when older mods are installed, and while any mod menu is open the game gets no controller or menu-key input at all (B no longer punches, D-pad up no longer opens the phone) until you let go of the buttons. Native DualSense under every runtime, LARP included (VIper 707533a1).

## v0.5.4

- **Controller menus**: this mod's menu now works with a controller, a native DualSense included. Press **L3 + R3** to open it (with several mods, pick it in the "VIper Mods" list); the D-pad or left stick moves, A / Cross selects, B / Circle goes back, LB / RB change pages, and L3 + R3 closes it. `[viper] pad_menu = false` in its settings turns this off (VIper aa18256e).

## v0.5.3

- **Fix: no more crash when the menu opens.** The previous release was built on a VIper menu change (text that shrinks to fit) that made the game crash with a "device removed" error whenever this mod's menu opened. The menu is back to the VIper 0.2.24 one; your keys and settings are kept (VIper 8711262f).

## v0.5.2

- Built on VIper framework 9d713180: menu text that is too long now shrinks, then ends in "…".
- New default key for opening NPC Slot Unequip directly: **Num 5** (was Shift+F8). Keyboard and
  Mouse Settings binds Shift to sprint, so Shift+F8 also sprinted. This mod never wrote that key
  into the settings file, so a key there (including one carried over from NPC Slot Unequip) is
  yours and stays. The menu names the key you actually have.

## v0.5.1

- New default key for opening NPC Slot Unequip directly: Shift+F8 (was F8), so it no longer
  shares a key with another store mod or with the F5-F12 keys the launcher gives mods' menus. A
  key you set yourself (`npc_menu`, including the menu key carried over from NPC Slot Unequip) is
  kept. The menu names the key you actually have bound.

## v0.5.0

Outfit Lock becomes **Outfit Tools**: Outfit Lock, Better Outfit Layers and NPC Slot Unequip in one
mod with one menu. Every feature of the three mods is kept.

- One menu on F7 with a section per part: **Outfit Lock**, **Outfit Layers** (formerly Better
  Outfit Layers) and **NPC Slot Unequip**. Each section starts with its own **Enabled** switch, so
  you can keep only the parts you want.
- Keys: F7 (`menu`) still opens the menu, now at the Outfit Tools page. F8 (`npc_menu`) opens NPC
  Slot Unequip directly, as before. Better Outfit Layers had no fixed key (the launcher gave it a
  free F5-F12 key); its page is now in the F7 menu, and a new unbound `layers_menu` action can open
  it directly if you bind it in Key Bindings. A key you rebound in the old NPC Slot Unequip mod is
  not carried over: rebind `npc_menu` once.
- Settings migration: on first start, the saved settings of Better Outfit Layers (layering rules,
  notifications, pinned base outfit) and NPC Slot Unequip (slots, Auto-Strip, radius, player,
  Auto-Load, anti-fallback, cutscene re-strip) are copied in. Outfit Lock's own snapshot, locks
  and presets stay as they are.
- Outfit Layers starts switched on only if you used Better Outfit Layers; otherwise turn it on in
  F7 > Outfit Layers. Outfit Lock and NPC Slot Unequip start switched on.
- The parts share one wardrobe catalog, one NPC clothing index (now from the `viper-npc-index`
  crate) and one way of dressing the player, so Outfit Lock and Outfit Layers never dress you at
  the same time, and Outfit Layers no longer re-adds pieces right after an Outfit Lock restore.
- Fix: a restore that failed while NPC clothing sets were loading could leave Outfit Lock waiting
  forever; it now gives up cleanly and tries again.
- While you wear a piece the wardrobe catalog doesn't list yet, it is read again at most once a
  second (it was read on every check).

## v0.4.5

- First release built from this repository (moved out of the VIper monorepo, where it was
  `mods/examples/outfit-lock`). Same behaviour as the store's v0.4.5.
