//! The `lock` map action: a combination lock over key actions.
//!
//! Each update the lock triggers its keys (`keys`); a key whose trigger reports success (result
//! bit 2) is on. A key that turns on or off triggers its `acti` or `deac` entry. When the number
//! of keys on changes, the lock runs the list named by that number (`___0`, `___1`, ...): its
//! second entry, when present, inhibits the change if its trigger succeeds; otherwise its first
//! entry runs and the lock remembers the new count.
//!
//! A port of `mandrake-tfl-sim`'s `lock_action` (Myth II 1.8.5 keeps the proc registered;
//! Myth: The Fallen Lords Deluxe uses it in Cave 1 and Cave 2).

use super::*;

const LOCK_KEYS_MAX: usize = 8;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LockState {
    keys: Vec<i32>,
    acti: Vec<i32>,
    deac: Vec<i32>,
    key_states: Vec<bool>,
    last_count: i16,
}

impl MapActions {
    fn lock_initial(&self, i: usize) -> Option<LockState> {
        let list = |name: &[u8; 4]| {
            let mut v = self.combined(i, name, TYPE_ACTIONS, LOCK_KEYS_MAX);
            v.truncate(LOCK_KEYS_MAX);
            v
        };
        let keys = list(b"keys");
        if keys.is_empty() {
            return None;
        }
        let acti = list(b"acti");
        let deac = list(b"deac");
        if (!acti.is_empty() || !deac.is_empty())
            && (acti.len() != keys.len() || deac.len() != keys.len())
        {
            return None;
        }
        Some(LockState {
            key_states: vec![false; keys.len()],
            keys,
            acti,
            deac,
            last_count: -1,
        })
    }

    pub(super) fn lock_action(
        &mut self,
        i: usize,
        ctx: &mut MapActionContext,
    ) -> Result<u32, Unmodelled> {
        let mut s = match self.lock_glo.remove(&i) {
            Some(s) => s,
            None => match self.lock_initial(i) {
                Some(s) => s,
                None => return Ok(0),
            },
        };
        let r = self.run_lock(i, &mut s, ctx);
        self.lock_glo.insert(i, s);
        r
    }

    fn run_lock(
        &mut self,
        i: usize,
        s: &mut LockState,
        ctx: &mut MapActionContext,
    ) -> Result<u32, Unmodelled> {
        let before = s.key_states.clone();
        let mut count: i16 = 0;
        for k in 0..s.keys.len() {
            s.key_states[k] = false;
            if let Some(j) = self.index_of(s.keys[k])
                && self.trigger(j, ctx)? & 2 != 0
            {
                s.key_states[k] = true;
                count += 1;
            }
        }
        for (k, &was) in before.iter().enumerate() {
            let now = s.key_states[k];
            if now == was {
                continue;
            }
            let list = if now { &s.acti } else { &s.deac };
            let Some(&id) = list.get(k) else {
                continue;
            };
            if id as i16 == -1 {
                continue;
            }
            if let Some(j) = self.index_of(id) {
                self.trigger(j, ctx)?;
            }
        }
        if s.last_count != count {
            let digits = count.to_string().into_bytes();
            let n = digits.len().min(4);
            let mut name = *b"____";
            name[4 - n..].copy_from_slice(&digits[..n]);
            let entries = self
                .find(i, 0, &name, Some(TYPE_ACTIONS))
                .map(|p| p.values[..p.count.max(0) as usize].to_vec())
                .unwrap_or_default();
            let (transition, inhibition) = (entries.first().copied(), entries.get(1).copied());
            let mut go = true;
            if let Some(j) = inhibition.and_then(|id| self.index_of(id))
                && self.trigger(j, ctx)? & 2 != 0
            {
                go = false;
            }
            if go && let Some(j) = transition.and_then(|id| self.index_of(id)) {
                self.trigger(j, ctx)?;
                s.last_count = count;
            }
        }
        Ok(0)
    }
}
