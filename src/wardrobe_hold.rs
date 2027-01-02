//! Per-protagonist wardrobe exclusions. Saved looks remain the source of truth.
//! The peer receives deltas only, never a request to dress a ped or change inventory.
use alloc::{collections::BTreeSet, format, string::String, vec::Vec};
use viper::{appearance::Item, Args, Game};

pub const EVENT: &str = "wardrobe:hold_v1";
const LEADS: [u64; 2] = [0xFBF1_DAE4_1545_B75D, 0x6B13_B6B4_3F95_9856];

#[derive(Default)]
pub struct Holds {
    held: BTreeSet<(u64, u32)>,
    warned: BTreeSet<u64>,
    pub checks: [Option<(u64, u64)>; 2],
    released: Vec<(u64, u32, &'static str)>,
}

impl Holds {
    pub fn load(&mut self, g: &Game<'_>) {
        for model in LEADS {
            if let Some(s) = g.store().get(&format!("wardrobe_hold_{model:x}")) {
                for h in s.split(',').filter_map(|v| v.parse::<u32>().ok()) {
                    self.held.insert((model, h));
                }
            }
        }
    }

    pub(crate) fn update(&mut self, model: u64, hash: u32, hold: bool, source: &'static str) -> bool {
        if !LEADS.contains(&model) || hash == 0 {
            return false;
        }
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
            let _ = g.notify("Saved look still contains a wardrobe blocker. Skipping it.");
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
