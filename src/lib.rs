//! Outfit Tools: one mod for everything about clothes, in one menu (**F7**):
//!
//! - **Outfit Lock**: lock the full outfit or single slots against forced clothing changes, with
//!   per-character Home / Workout / Outside presets ([`lock`]).
//! - **Outfit Layers** (formerly Better Outfit Layers): free layering, base layer pinning, a piece
//!   browser and undo ([`layers`]).
//! - **NPC Slot Unequip**: take chosen clothing slots off nearby NPCs ([`npc`]); **Numpad5**
//!   (`npc_menu`) opens it directly.
//!
//! Each part has its own Enabled switch. On first start the settings of the separate Better Outfit
//! Layers and NPC Slot Unequip mods are carried over (Outfit Lock's own settings stay where they
//! are: this mod is the Outfit Lock mod, renamed).

#![cfg_attr(not(test), no_std)]
#![cfg_attr(test, allow(dead_code))]

extern crate alloc;

mod layers;
mod lock;
mod npc;
mod shared;
mod wardrobe_fix;
mod wardrobe_hold;

use alloc::rc::Rc;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

use viper::appearance::Outfit;
use viper::menu::{Event, Menu, MenuHandler, Page, Row};
use viper::{Chord, Game, Key, Mod, Result, TaskId};

use crate::shared::{parse_store_text, Core};

#[cfg(not(test))]
viper::register!(register);

const MOD_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The mod's text in every language the in-game menu draws (`i18n/*.toml`, English the source).
pub(crate) static TR: viper::i18n::Strings = viper::i18n::Strings::new(&[
    ("en", include_str!("../i18n/en.toml")),
    ("es", include_str!("../i18n/es.toml")),
    ("pt-BR", include_str!("../i18n/pt-BR.toml")),
    ("fr", include_str!("../i18n/fr.toml")),
    ("de", include_str!("../i18n/de.toml")),
    ("it", include_str!("../i18n/it.toml")),
    ("ru", include_str!("../i18n/ru.toml")),
    ("pl", include_str!("../i18n/pl.toml")),
    ("tr", include_str!("../i18n/tr.toml")),
    ("uk", include_str!("../i18n/uk.toml")),
    ("nl", include_str!("../i18n/nl.toml")),
    ("cs", include_str!("../i18n/cs.toml")),
    ("sv", include_str!("../i18n/sv.toml")),
    ("da", include_str!("../i18n/da.toml")),
    ("nb", include_str!("../i18n/nb.toml")),
    ("fi", include_str!("../i18n/fi.toml")),
    ("ro", include_str!("../i18n/ro.toml")),
    ("hu", include_str!("../i18n/hu.toml")),
    ("el", include_str!("../i18n/el.toml")),
    ("id", include_str!("../i18n/id.toml")),
    ("vi", include_str!("../i18n/vi.toml")),
]);

/// `"{name}: ON"` / `"{name}: OFF"`, for a switch's notification.
pub(crate) fn switched(name: &str, on: bool) -> String {
    let state = TR.t(if on { "common.on" } else { "common.off" });
    TR.f("common.switched", &[("name", name), ("state", &state)])
}

const ROOT: u32 = 0;
const ROW_LOCK: usize = 0;
const ROW_LAYERS: usize = 1;
const ROW_NPC: usize = 2;

/// How often the outfit watcher (Outfit Lock and Outfit Layers) looks at the player.
const WATCH_MS: u64 = 400;

const KEY_LOCK_ON: &str = "outfit_tools.lock_enabled";
const KEY_LAYERS_ON: &str = "outfit_tools.layers_enabled";
const KEY_NPC_ON: &str = "outfit_tools.npc_enabled";
/// Set once the settings of the replaced mods were carried over.
const KEY_MIGRATED: &str = "outfit_tools.migrated";

/// The mods Outfit Tools replaced: package (their folder under `mods\`) and their store prefix.
const OLD_LAYERS: (&str, &str) = ("viper-better-outfit-layers", "layers.");
const OLD_NPC: (&str, &str) = ("viper-npc-slot-unequip", "npc_unequip.");

/// The parts, sharing one core. Cheap to clone (all handles).
#[derive(Clone)]
pub struct App {
    pub core: Rc<RefCell<Core>>,
    pub lock: Rc<RefCell<lock::LockState>>,
    pub layers: Rc<RefCell<layers::LayerState>>,
    pub npc: Rc<RefCell<npc::NpcState>>,
    watcher: Rc<Cell<Option<TaskId>>>,
    /// The key that opens NPC Slot Unequip directly, as bound (for the menu text).
    npc_key: Rc<String>,
}

/// `npc_menu`'s default: number-pad 5. Not a bare F key (the launcher hands out F5-F12 as mods'
/// menus) and no Ctrl / Shift / Alt chord (Keyboard and Mouse Settings binds Shift to sprint, so
/// Shift+F8, the default in 0.5.1, also sprinted).
const NPC_MENU_KEY: &str = "Numpad5";

/// A `[keys]` entry as text for the player: the default when unset, else its first key, or
/// `None` when unbound.
fn key_label(raw: Option<&str>, default: &str) -> Option<String> {
    let v = raw.map(str::trim).unwrap_or(default);
    let first = v.split(',').next().unwrap_or("").trim();
    if first.is_empty() || first.eq_ignore_ascii_case("none") {
        return None;
    }
    // The number pad as the player reads it: `Num 5` for `Numpad5`.
    let lower = first.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("numpad").or_else(|| lower.strip_prefix("num")) {
        let sym = match rest {
            "divide" | "slash" => "/",
            "multiply" | "star" => "*",
            "subtract" | "minus" => "-",
            "add" | "plus" => "+",
            "decimal" | "dot" => ".",
            d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => d,
            _ => return Some(first.to_string()),
        };
        return Some(alloc::format!("Num {sym}"));
    }
    Some(first.to_string())
}

impl App {
    fn new() -> Self {
        let core = Rc::new(RefCell::new(Core::default()));
        Self {
            lock: Rc::new(RefCell::new(lock::LockState::new(Rc::clone(&core)))),
            layers: Rc::new(RefCell::new(layers::LayerState::new(Rc::clone(&core)))),
            npc: Rc::new(RefCell::new(npc::NpcState::new(Rc::clone(&core)))),
            core,
            watcher: Rc::new(Cell::new(None)),
            npc_key: Rc::new(key_label(None, NPC_MENU_KEY).unwrap_or_default()),
        }
    }

    /// Keeps the shared clock current (the catalog rescans are timed with it).
    fn touch(&self, g: &Game<'_>) {
        self.core.borrow_mut().now = g.now_ms();
    }

    /// Starts the outfit watcher while Outfit Lock or Outfit Layers has work, stops it otherwise.
    pub fn sync_watcher(&self, g: &Game<'_>) {
        let need = self.lock.borrow().watching() || self.layers.borrow().watching();
        match (need, self.watcher.get()) {
            (true, None) => {
                let app = self.clone();
                self.watcher.set(Some(g.every(WATCH_MS, move |g| {
                    app.watch_tick(g);
                    Ok(viper::Flow::Continue)
                })));
            }
            (false, Some(id)) => {
                self.watcher.set(None);
                g.cancel(id);
                shared::update_apply_guard_player(0, 0, 0, true, &[]);
                shared::update_apply_guard_companion(0, 0, &[]);
            }
            _ => {}
        }
    }

    /// Reads the player's outfit once and hands it to Outfit Lock, then (if the lock didn't start
    /// dressing the player) to Outfit Layers.
    fn watch_tick(&self, g: &Game<'_>) {
        self.touch(g);
        if self.core.borrow().applying() {
            return;
        }
        let (lock_on, lock_allows_cutscenes) = {
            let st = self.lock.borrow();
            (st.watching(), st.allows_cutscenes())
        };
        let layers_on = self.layers.borrow().watching();
        let (cutscene, active_scenes) = if lock_on || layers_on {
            shared::poll_cutscene_and_scenes()
        } else {
            (false, Vec::new())
        };
        let sleep_cutscene_guard = cutscene
            && lock_on
            && lock::should_guard_sleep_cutscene(g, &self.lock, &active_scenes);
        let workout_cutscene_guard = cutscene
            && lock_on
            && !sleep_cutscene_guard
            && self.lock.borrow_mut().should_guard_workout_cutscene(&active_scenes);
        let lock_runs = lock_on && !(lock_allows_cutscenes && cutscene);
        let layers_runs = layers_on && !cutscene;
        if !lock_runs && !sleep_cutscene_guard && !workout_cutscene_guard {
            shared::update_apply_guard_player(0, 0, 0, true, &[]);
            shared::update_apply_guard_companion(0, 0, &[]);
        }
        if !lock_runs && !sleep_cutscene_guard && !workout_cutscene_guard && !layers_runs {
            return;
        }
        let Ok(me) = g.player() else { return };
        if !me.is_alive() {
            return;
        }
        let Ok(model) = me.model() else { return };
        let Some(items) = shared::read_ped_items_cached(g, &self.core, &me, model, true) else {
            return;
        };
        // Pre-mark already-worn items as allowed so future restores/swaps never contend on
        // `OUTFIT_LOCK` for pieces the game already permitted on the player.
        self.core.borrow_mut().mark_worn_allowed(&items);
        let dressing = if lock_runs {
            lock::tick(g, self, &me, model, &items, &active_scenes)
        } else if sleep_cutscene_guard {
            lock::tick_sleep_cutscene(g, self, &me, model, &items, &active_scenes)
        } else if workout_cutscene_guard {
            lock::tick_workout_cutscene(g, self, &me, model, &items, &active_scenes)
        } else {
            false
        };
        if !dressing && layers_runs && !self.core.borrow().applying() {
            layers::tick(g, self, model, &items);
        }
        // The other protagonist: normally paused during story cutscenes, EXCEPT during an active
        // safehouse sleep/wake-up cutscene where we ONLY guard/apply their Sleepwear preset!
        if !dressing && lock_on && !self.core.borrow().applying() {
            if !cutscene {
                lock::tick_other(g, self, model, &active_scenes);
            } else if sleep_cutscene_guard {
                lock::tick_other_sleep_cutscene(g, self, model, &active_scenes);
            }
        }
    }

    fn set_enabled(&self, g: &Game<'_>, row: usize, on: bool) {
        let (key, name) = match row {
            ROW_LOCK => {
                self.lock.borrow_mut().enabled = on;
                (KEY_LOCK_ON, "part.lock")
            }
            ROW_LAYERS => {
                self.layers.borrow_mut().enabled = on;
                (KEY_LAYERS_ON, "part.layers")
            }
            _ => {
                self.npc.borrow_mut().enabled = on;
                (KEY_NPC_ON, "part.npc")
            }
        };
        let _ = g.store().set(key, on);
        self.sync_watcher(g);
        npc::ensure_auto_task(g, self);
        let _ = g.notify(&switched(&TR.t(name), on));
    }

    /// First start: loads everything (after carrying over the replaced mods' settings once) and
    /// resumes what was running.
    fn start(&self, g: &Game<'_>) {
        self.touch(g);
        migrate(g);
        {
            let s = g.store();
            self.lock.borrow_mut().enabled = s.get_bool(KEY_LOCK_ON).unwrap_or(true);
            self.layers.borrow_mut().enabled = s.get_bool(KEY_LAYERS_ON).unwrap_or(false);
            self.npc.borrow_mut().enabled = s.get_bool(KEY_NPC_ON).unwrap_or(true);
        }
        let lock_active = self.lock.borrow_mut().load_saved(g);
        let lock_resumes = lock_active && self.lock.borrow().watching();
        lock::sync_player(g, &self.lock);
        self.layers.borrow_mut().load_saved(g);
        if let Ok(me) = g.player() {
            if let (Ok(model), Ok(o)) = (me.model(), Outfit::of(g, &me)) {
                let items = o.items(g);
                o.release(g);
                if !items.is_empty() {
                    self.layers.borrow_mut().rebase(model, layers::normalize_items(&items));
                }
            }
        }
        let npc_resumes = self.npc.borrow_mut().load_saved(g);
        self.sync_watcher(g);
        npc::ensure_auto_task(g, self);
        shared::install_apply_guard();
        if lock_resumes {
            let _ = g.notify(&TR.t("root.restored_snapshot"));
        }
        if npc_resumes {
            let _ = g.notify(&TR.t("root.npc_autoloaded"));
        }
    }
}

/// Carries the settings of Better Outfit Layers and NPC Slot Unequip over into this mod's store,
/// once. A key this mod already has is never overwritten. Outfit Layers starts switched on only
/// for players who had Better Outfit Layers (its folder or settings exist), so Outfit Lock users
/// don't get automatic layering they never asked for.
fn migrate(g: &Game<'_>) {
    let s = g.store();
    if s.get(KEY_MIGRATED).is_some() {
        return;
    }
    let copy = |(package, prefix): (&str, &str)| -> (bool, usize) {
        let mut copied = 0;
        let had_store = match g.read_other_mod_text(package, "store.txt") {
            Ok(text) => {
                for (k, v) in parse_store_text(&text) {
                    if k.starts_with(prefix) && s.get(&k).is_none() {
                        let _ = s.set(&k, v);
                        copied += 1;
                    }
                }
                true
            }
            Err(_) => false,
        };
        let had_folder = g.other_mod_files(package, "").is_ok_and(|f| !f.is_empty());
        (had_store || had_folder, copied)
    };
    let (layers_used, layers_n) = copy(OLD_LAYERS);
    let (npc_used, npc_n) = copy(OLD_NPC);
    if s.get(KEY_LAYERS_ON).is_none() {
        let _ = s.set(KEY_LAYERS_ON, layers_used);
    }
    let _ = s.set(KEY_MIGRATED, 1);
    let _ = s.save();
    viper::log!(
        "outfit-tools: carried over {layers_n} Better Outfit Layers setting(s) (found: {layers_used}) and {npc_n} NPC Slot Unequip setting(s) (found: {npc_used})"
    );
}

/// Where a menu key opens the menu.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Start {
    Root,
    Layers,
    Npc,
}

/// The Outfit Tools menu: a root page with one section per part. Several keys open it, each at
/// its own section (F7: the root; Num 5: NPC Slot Unequip; an unbound key: Outfit Layers).
struct OutfitToolsMenu {
    app: App,
    start: Start,
    /// When the Homes pages were last redrawn (they show live distances).
    live_ms: u64,
}

fn root_rows(app: &App) -> Vec<Row> {
    alloc::vec![
        Row::submenu(TR.t("part.lock"))
            .detail(app.lock.borrow().status())
            .description(TR.t("root.lock_desc")),
        Row::submenu(TR.t("part.layers"))
            .detail(app.layers.borrow().status())
            .description(TR.t("root.layers_desc")),
        Row::submenu(TR.t("part.npc")).detail(app.npc.borrow().status()).description(if app.npc_key.is_empty() {
            TR.t("root.npc_desc")
        } else {
            TR.f("root.npc_desc_key", &[("key", &app.npc_key)])
        }),
    ]
}

impl OutfitToolsMenu {
    fn refresh(&self, g: &Game<'_>, menu: &mut Menu) {
        let app = &self.app;
        match menu.page().map(|p| p.id) {
            Some(ROOT) => {
                let rows = root_rows(app);
                if let Some(p) = menu.page_mut() {
                    p.set_rows(rows);
                }
            }
            Some(lock::MAIN | lock::PRESETS | lock::HOMES | lock::HOME | lock::WARDROBE_FIX) => {
                lock::refresh(g, app, menu)
            }
            Some(layers::MAIN) => layers::refresh(app, menu),
            Some(npc::MAIN) => npc::refresh(app, menu),
            _ => {}
        }
    }
}

impl MenuHandler for OutfitToolsMenu {
    fn open(&mut self, g: &Game<'_>) -> Result<Page> {
        self.app.touch(g);
        Ok(match self.start {
            Start::Root => Page::new(ROOT, TR.f("root.title", &[("version", MOD_VERSION)]), root_rows(&self.app)),
            Start::Layers => layers::page(g, &self.app),
            Start::Npc => npc::page(&self.app),
        })
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        let app = self.app.clone();
        app.touch(g);
        match event {
            Event::Selected { page: ROOT, row: ROW_LOCK } => menu.push(lock::page(g, &app)),
            Event::Selected {
                page: ROOT,
                row: ROW_LAYERS,
            } => menu.push(layers::page(g, &app)),
            Event::Selected { page: ROOT, row: ROW_NPC } => menu.push(npc::page(&app)),
            Event::Toggled {
                page: lock::MAIN,
                row: lock::ROW_ENABLED,
                on,
            } => {
                app.set_enabled(g, ROW_LOCK, on);
                self.refresh(g, menu);
            }
            Event::Toggled {
                page: layers::MAIN,
                row: layers::ROW_ENABLED,
                on,
            } => {
                app.set_enabled(g, ROW_LAYERS, on);
                self.refresh(g, menu);
            }
            Event::Toggled {
                page: npc::MAIN,
                row: npc::ROW_ENABLED,
                on,
            } => {
                app.set_enabled(g, ROW_NPC, on);
                self.refresh(g, menu);
            }
            Event::Selected {
                page: lock::MAIN | lock::PRESETS | lock::HOMES | lock::HOME | lock::WARDROBE_FIX,
                ..
            }
            | Event::Toggled {
                page: lock::MAIN | lock::PRESETS | lock::HOMES | lock::HOME | lock::WARDROBE_FIX,
                ..
            } => lock::event(g, &app, menu, event)?,
            Event::Selected { page, .. } | Event::Toggled { page, .. } if page / 10 == layers::MAIN / 10 => {
                layers::event(g, &app, menu, event)?
            }
            Event::Selected { page: npc::MAIN, .. } | Event::Toggled { page: npc::MAIN, .. } => npc::event(g, &app, menu, event)?,
            _ => {}
        }
        Ok(())
    }

    /// Keeps the Homes pages' distances current (twice a second), and the Presets page's Home count
    /// after coming back from them.
    fn tick(&mut self, g: &Game<'_>, menu: &mut Menu) {
        if !matches!(menu.page().map(|p| p.id), Some(lock::WARDROBE_FIX | lock::PRESETS | lock::HOMES | lock::HOME)) {
            return;
        }
        let now = g.now_ms();
        if now.saturating_sub(self.live_ms) >= 500 {
            self.live_ms = now;
            self.refresh(g, menu);
        }
    }
}

fn register(m: &mut Mod) {
    m.author("VIper").description(
        "Outfit Tools: lock your outfit or single slots against forced clothing changes (with per-character presets), layer clothes freely, and unequip clothing slots on nearby NPCs. One menu on F7; NPC Slot Unequip also on Num 5.",
    );
    let mut app = App::new();
    app.npc_key = Rc::new(key_label(m.key_setting("npc_menu"), NPC_MENU_KEY).unwrap_or_default());
    let peer = app.clone();
    m.on(wardrobe_hold::EVENT, move |g, event| {
        if event.sender == "viper_appearance_menu" {
            let held = peer.core.borrow_mut().holds.receive(g, &event.args, "Appearance Menu");
            if let Some(model) = held {
                peer.lock.borrow_mut().filter_sessions(g, viper::Model::from_hash(model));
            }
        }
        Ok(())
    });
    let start_app = app.clone();
    m.on_start(move |g| {
        start_app.core.borrow_mut().holds.load(g);
        let audit = start_app.clone();
        g.every(250, move |g| {
            lock::recheck(g, &audit);
            Ok(viper::Flow::Continue)
        });
        let app = start_app.clone();
        g.every(1000, move |g| {
            if g.player().is_err() {
                return Ok(viper::Flow::Continue);
            }
            app.start(g);
            Ok(viper::Flow::Stop)
        });
        Ok(())
    });
    let unload_app = app.clone();
    m.on_unload(move |g| {
        shared::deactivate_apply_guard();
        if let Some(id) = unload_app.watcher.take() {
            g.cancel(id);
        }
        npc::stop(g, &unload_app);
        {
            let mut c = unload_app.core.borrow_mut();
            c.release_all_prepared(g);
            c.release_all_sets();
        }
        Ok(())
    });
    // `menu` keeps Outfit Lock's F7 (and any rebinding of it).
    m.menu(
        Key::F7,
        OutfitToolsMenu {
            app: app.clone(),
            start: Start::Root,
            live_ms: 0,
        },
    );
    m.named_menu(
        "npc_menu",
        Chord::new(Key::Numpad5),
        OutfitToolsMenu {
            app: app.clone(),
            start: Start::Npc,
            live_ms: 0,
        },
    );
    m.named_menu(
        "layers_menu",
        Key::None,
        OutfitToolsMenu {
            app,
            start: Start::Layers,
            live_ms: 0,
        },
    );
}
