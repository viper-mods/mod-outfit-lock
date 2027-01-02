//! Per-protagonist wardrobe exclusions. Saved looks remain the source of truth.
//! The peer receives deltas only, never a request to dress a ped or change inventory.
use alloc::{collections::BTreeSet, format, string::String, vec::Vec};
use viper::{appearance::Item, Args, Game};

/// Read the loaded module list only. Presence cannot tell us whether
/// the companion registered its wardrobe entry or caused a failed save.
pub fn body_loaded() -> bool {
    // SAFETY: the DLL targets Windows x64. Other targets use the SDK stub.
    unsafe { viper_rt::win32::find_module("vi_body.dll").is_some() }
}

pub const EVENT: &str = "wardrobe:hold_v1";
const LEADS: [u64; 2] = [0xFBF1_DAE4_1545_B75D, 0x6B13_B6B4_3F95_9856];

#[derive(Default)]
pub struct Holds {
    held: BTreeSet<(u64, u32)>,
    legacy: BTreeSet<(u64, u32)>,
    warned: BTreeSet<u64>,
    pub checks: [Option<(u64, u64)>; 2],
    released: Vec<(u64, u32, &'static str)>,
}

impl Holds {
    pub fn load(&mut self, g: &Game<'_>) {
        let store = g.store();
        let migrated = store.get("wardrobe_hold_v2").is_some();
        for model in LEADS {
            if let Some(csv) = store.get(&format!("wardrobe_hold_{model:x}")) {
                self.read_csv(model, &csv, migrated);
            }
        }
        if !migrated {
            // v1 stored only hashes, even for manual removals. Clear both leads
            // before marking the migration complete. Never apply a look here.
            let result = (|| {
                for model in LEADS {
                    store.set(&format!("wardrobe_hold_{model:x}"), String::new())?;
                }
                store.set("wardrobe_hold_v2", "1")?;
                store.save()
            })();
            if let Err(e) = result {
                viper::log!("wardrobe: hold migration failed: {e:?}");
            }
        }
    }

    fn read_csv(&mut self, model: u64, csv: &str, migrated: bool) {
        let target = if migrated { &mut self.held } else { &mut self.legacy };
        for h in csv.split(',').filter_map(|v| v.parse::<u32>().ok()).filter(|&h| h != 0) {
            target.insert((model, h));
        }
    }

    // Wait until both on_start handlers have read their stores. Older peers
    // consume the first three fields. Updated peers migrate independently.
    pub fn release_legacy(&mut self, g: &Game<'_>) {
        for (model, hash) in core::mem::take(&mut self.legacy) {
            let _ = g.emit(EVENT, Self::legacy_release(model, hash));
        }
    }

    fn legacy_release(model: u64, hash: u32) -> Args {
        Self::message(model, hash, false).with(2_i64)
    }

    pub(crate) fn update(&mut self, model: u64, hash: u32, hold: bool, source: &'static str) -> bool {
        if !LEADS.contains(&model) || hash == 0 {
            return false;
        }
        self.legacy.remove(&(model, hash));
        if hold {
            self.released.retain(|&(m, h, _)| (m, h) != (model, hash));
            self.warned.remove(&model);
            self.held.insert((model, hash))
        } else if self.held.remove(&(model, hash)) {
            self.released.push((model, hash, source));
            true
        } else {
            false
        }
    }

    fn save(&self, g: &Game<'_>, model: u64) {
        let mut s = String::new();
        for &(m, h) in &self.held {
            if m == model {
                s.push_str(&format!("{h},"));
            }
        }
        let store = g.store();
        if let Err(e) = store.set(&format!("wardrobe_hold_{model:x}"), s).and_then(|_| store.save()) {
            viper::log!("wardrobe: hold persistence failed: {e:?}");
        }
    }

    fn message(model: u64, hash: u32, hold: bool) -> Args {
        Args::new().with(model as i64).with(hash as i64).with(hold as i64)
    }

    fn accept(&mut self, args: &Args, source: &'static str) -> Option<(u64, bool)> {
        if args.int(3) == Some(2) { return None; }
        let model = args.int(0)? as u64;
        let hash = u32::try_from(args.int(1)?).ok()?;
        let hold = match args.int(2)? {
            1 => true,
            0 => false,
            _ => return None,
        };
        self.update(model, hash, hold, source).then_some((model, hold))
    }

    pub fn receive(&mut self, g: &Game<'_>, args: &Args, source: &'static str) -> Option<u64> {
        let (model, hold) = self.accept(args, source)?;
        self.save(g, model);
        hold.then_some(model)
    }

    fn send(&mut self, g: &Game<'_>, model: u64, h: u32, hold: bool) -> bool {
        let changed = self.update(model, h, hold, env!("CARGO_PKG_NAME"));
        if changed || hold {
            let _ = g.emit(EVENT, Self::message(model, h, hold));
        }
        changed
    }

    pub fn fix(&mut self, g: &Game<'_>, model: u64, old: &[Item], clean: &[Item]) {
        if !LEADS.contains(&model) {
            return;
        }
        let mut changed = false;
        for i in old {
            if !clean.iter().any(|c| c.hash == i.hash) {
                changed |= self.send(g, model, i.hash, true);
            }
        }
        if changed {
            self.save(g, model)
        }
        self.checks = [Some((model, g.now_ms() + 3000)), Some((model, g.now_ms() + 10000))];
    }

    pub fn wear(&mut self, g: &Game<'_>, model: u64, h: u32) {
        if self.send(g, model, h, false) {
            self.save(g, model);
        }
    }

    pub fn blocks(&self, model: u64, items: &[Item]) -> bool {
        !self.held.is_empty() && items.iter().any(|i| self.held.contains(&(model, i.hash)))
    }

    pub fn filter(&self, model: u64, items: &mut Vec<Item>) {
        if !self.held.is_empty() {
            items.retain(|i| !self.held.contains(&(model, i.hash)));
        }
    }

    pub fn warn(&mut self, g: &Game<'_>, model: u64, items: &[Item]) {
        if self.blocks(model, items) && self.warned.insert(model) {
            let _ = g.notify(&crate::TR.t("lock.wardrobe_skipped"));
        }
    }

    pub fn saved(&mut self, g: &Game<'_>, model: u64, items: &mut Vec<Item>) {
        self.warn(g, model, items);
        self.filter(model, items);
    }

    pub fn due(&mut self, model: u64, now: u64) -> Option<u8> {
        for (idx, slot) in self.checks.iter_mut().enumerate() {
            if slot.is_some_and(|(m, t)| m == model && now >= t) {
                *slot = None;
                return Some([3, 10][idx]);
            }
        }
        None
    }

    pub fn label(&self, model: u64, h: u32, name: &str) -> String {
        let short = match h {
            0x01C26B79 => "nose hoop",
            0x1CFB2342 => "right brow bar",
            _ => name,
        };
        let mut s = if short.is_empty() {
            format!("{h:08X}")
        } else {
            String::from(short)
        };
        if self.held.contains(&(model, h)) {
            s.push_str(" back");
        }
        if let Some((_, _, source)) = self.released.iter().find(|&&(m, k, _)| (m, k) == (model, h)) {
            s.push_str(&format!(" ({source} selection)"));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migrate_once_and_release_v1_peer_without_overriding_new_choices() {
        let [j, l] = LEADS;
        let h = 0x01C26B79;
        let csv = format!("{h},bad,0,");
        let mut new = Holds::default();
        new.read_csv(j, &csv, false);
        new.read_csv(l, &csv, false);
        assert!(new.held.is_empty());
        assert_eq!(new.legacy.len(), 2);
        let wire = Holds::legacy_release(j, h).encode();
        let args = Args::decode(&wire).unwrap();
        // beta.10 / beta.4-5 decode three integers and ignore further fields.
        let mut old = Holds::default();
        old.update(j, h, true, "peer");
        assert!(old.update(args.int(0).unwrap() as u64, args.int(1).unwrap() as u32,
                           args.int(2) == Some(1), "peer"));
        assert!(old.held.is_empty());
        assert_eq!(new.accept(&Holds::message(j, h, true), "peer"), Some((j, true)));
        assert!(!new.legacy.contains(&(j, h)));
        assert_eq!(new.accept(&args, "peer"), None);
        assert!(new.held.contains(&(j, h)));
        let mut reload = Holds::default();
        reload.read_csv(j, &csv, true);
        assert_eq!(reload.held, new.held);
        assert!(reload.legacy.is_empty());
    }

    #[test]
    fn two_restorers_and_a_queued_look_across_a_fix() {
        let [j, l] = LEADS;
        let saved = [0x01C26B79, 0x1CFB2342, 7, 8, 9, 10].map(|hash| Item { hash, variant: 3 });
        let mut a = Holds::default();
        let mut b = Holds::default();
        let queued = saved.to_vec();
        for i in &saved[..2] {
            a.update(j, i.hash, true, "local");
            let wire = Holds::message(j, i.hash, true).encode();
            assert_eq!(b.accept(&Args::decode(&wire).unwrap(), "peer"), Some((j, true)));
        }
        for h in [&mut a, &mut b] {
            assert!(h.blocks(j, &queued));
            assert!(!h.blocks(l, &queued));
            let mut target = saved.to_vec();
            h.filter(j, &mut target);
            assert_eq!(target, saved[2..]);
            let wire = Holds::message(j, saved[0].hash, false).encode();
            assert_eq!(h.accept(&Args::decode(&wire).unwrap(), "peer"), Some((j, false)));
            assert!(!h.blocks(j, &saved[..1]));
            assert!(h.blocks(j, &saved[1..]));
        }
        assert_eq!(saved.len(), 6);
    }
    #[test]
    fn checks_are_once_and_model_scoped() {
        let [j, l] = LEADS;
        let mut h = Holds {
            checks: [Some((j, 3000)), Some((j, 10000))],
            ..Default::default()
        };
        assert_eq!(h.due(l, 3000), None);
        assert_eq!(h.due(j, 2999), None);
        assert_eq!(h.due(j, 3000), Some(3));
        assert_eq!(h.due(j, 9999), None);
        assert_eq!(h.due(j, 10000), Some(10));
        assert_eq!(h.due(j, 11000), None);
    }
}
