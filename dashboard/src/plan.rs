//! The decisions behind a running loop, with no I/O so they can be unit-tested:
//! what plays next, what an edit does to a running loop, and which schedules are due.
use crate::model::*;
use crate::util::now_ms;

pub struct Run {
    pub set: LoopSet,
    /// Play order: indexes into `set.items`.
    pub order: Vec<usize>,
    pub pos: usize,
    /// When the loop itself started (the sleep timer counts from here).
    pub began: u64,
    /// When the current song started. Pushed forward while paused, so paused time doesn't count.
    pub started: u64,
    pub base_ms: u64,
    pub extra_ms: i64,
    /// Never switch songs before this (so dragging a time down to nothing doesn't skip instantly).
    pub hold_until: u64,
    pub note: String,
    /// The current song is confirmed playing on repeat.
    pub ok: bool,
    /// Songs in a row that wouldn't play.
    pub fails: usize,
    pub retry_at: u64,
    pub paused: bool,
    pub was_playing: bool,
    pub lost: bool,
    pub reopened_at: u64,
    pub last_tick: u64,
    pub last_check: u64,
}

#[derive(PartialEq, Debug)]
pub enum Edit { Keep, Replay, Over }

impl Run {
    /// `from`: song to start with; None = the first one (or a random one when shuffling).
    pub fn new(set: LoopSet, from: Option<usize>, now: u64) -> Option<Run> {
        let n = set.items.len();
        if n == 0 { return None; }
        let from = from.map(|f| f.min(n - 1));
        let (order, pos) = if set.shuffle_order { (shuffled(n, from), 0) } else { ((0..n).collect(), from.unwrap_or(0)) };
        let mut r = Run {
            set, order, pos, began: now, started: now, base_ms: 0, extra_ms: 0, hold_until: 0, note: String::new(), ok: false, fails: 0,
            retry_at: 0, paused: false, was_playing: true, lost: false, reopened_at: 0, last_tick: now, last_check: now,
        };
        r.reset_clock(now);
        Some(r)
    }

    pub fn index(&self) -> usize { self.order[self.pos] }
    pub fn item(&self) -> &Item { &self.set.items[self.index()] }
    pub fn ends_at(&self) -> u64 { ((self.started + self.base_ms) as i64 + self.extra_ms).max(self.hold_until as i64) as u64 }
    pub fn stop_at(&self) -> Option<u64> { self.set.stop_after_hours.filter(|h| *h > 0.0).map(|h| self.began + (h * 3_600_000.0) as u64) }

    pub fn reset_clock(&mut self, now: u64) {
        self.started = now;
        self.base_ms = (self.set.minutes_of(self.item()) * 60_000.0) as u64;
        self.extra_ms = 0;
        self.hold_until = 0;
        self.last_tick = now;
        self.last_check = now;
    }

    /// Go to the next song. False = the list is over.
    pub fn advance(&mut self) -> bool {
        self.pos += 1;
        if self.pos >= self.order.len() {
            if !self.set.repeat_list { self.pos = self.order.len() - 1; return false; }
            let last = self.order[self.order.len() - 1];
            self.pos = 0;
            if self.set.shuffle_order {
                self.order = shuffled(self.order.len(), None);
                // Don't play the same song twice in a row across the wrap.
                if self.order.len() > 1 && self.order[0] == last { let n = self.order.len(); self.order.swap(0, n - 1); }
            }
        }
        true
    }

    /// The loop was edited in the dashboard while running: carry on with the new version.
    pub fn resync(&mut self, new: LoopSet, now: u64) -> Edit {
        if new == self.set { return Edit::Keep; }
        if new.items.is_empty() { return Edit::Over; }
        let old_order: Vec<String> = self.order.iter().map(|&i| self.set.items[i].uri.clone()).collect();
        let (old_index, uri, was_shuffled) = (self.index(), self.item().uri.clone(), self.set.shuffle_order);
        self.set = new;
        let n = self.set.items.len();
        let find = |u: &str| self.set.items.iter().position(|i| i.uri == u);
        let here = find(&uri);

        if self.set.shuffle_order {
            if was_shuffled {
                // Keep the order already decided; drop removed songs, put new ones at the end.
                let mut order: Vec<usize> = vec![];
                let mut pos = 0;
                for (k, u) in old_order.iter().enumerate() {
                    if k == self.pos { pos = order.len(); }
                    if let Some(i) = find(u) { if !order.contains(&i) { order.push(i); } }
                }
                for i in 0..n { if !order.contains(&i) { order.push(i); } }
                self.order = order;
                self.pos = pos;
            } else {
                self.order = shuffled(n, here);
                self.pos = 0;
            }
        } else {
            self.order = (0..n).collect();
            // If the current song was removed, the one after it has moved into its place.
            self.pos = here.unwrap_or(old_index);
        }
        if self.pos >= n {
            if !self.set.repeat_list { self.pos = n - 1; return Edit::Over; }
            self.pos = 0;
        }
        if here.is_none() { return Edit::Replay; }

        let base = (self.set.minutes_of(self.item()) * 60_000.0) as u64;
        if base != self.base_ms { self.base_ms = base; self.hold_until = now + 5_000; }
        Edit::Keep
    }
}

pub fn shuffled(n: usize, first: Option<usize>) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).collect();
    let mut x = now_ms() | 1; // xorshift, plenty random for song order
    for _ in 0..8 { x ^= x << 13; x ^= x >> 7; x ^= x << 17; }
    for i in (1..n).rev() {
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
    if let Some(f) = first { if let Some(p) = v.iter().position(|&i| i == f) { v.swap(0, p); } }
    v
}

/// Longest gap (PC asleep, engine busy) after which a missed schedule still starts.
pub const CATCH_UP_MIN: i64 = 15;

/// Is `s` due at any minute in (`last`, `now`]? Both are local minutes since 1970.
pub fn due(s: &Schedule, last: i64, now: i64) -> bool {
    let Some((h, m)) = crate::util::parse_hhmm(&s.time) else { return false };
    if !s.enabled { return false; }
    let at = h as i64 * 60 + m as i64;
    (last.max(now - CATCH_UP_MIN) + 1..=now).any(|t| t.rem_euclid(1440) == at && s.days[(t.div_euclid(1440) + 3).rem_euclid(7) as usize]) // 1970-01-01 was a Thursday
}

#[cfg(test)]
mod tests {
    use super::*;
    fn set(uris: &[&str]) -> LoopSet {
        LoopSet { id: 1, items: uris.iter().map(|u| Item { uri: u.to_string(), ..Default::default() }).collect(), ..Default::default() }
    }
    fn uri(r: &Run) -> &str { &r.item().uri }

    #[test]
    fn order_and_wrap() {
        let mut r = Run::new(set(&["a", "b"]), None, 0).unwrap();
        assert_eq!(uri(&r), "a");
        assert!(r.advance()); assert_eq!(uri(&r), "b");
        assert!(r.advance()); assert_eq!(uri(&r), "a");
        r.set.repeat_list = false;
        assert!(r.advance()); assert!(!r.advance());
        assert_eq!(uri(&r), "b"); // still valid after the end
        assert!(Run::new(set(&[]), None, 0).is_none());
    }

    #[test]
    fn edits_keep_the_current_song() {
        let mut r = Run::new(set(&["a", "b", "c"]), Some(1), 0).unwrap();
        assert_eq!(r.resync(set(&["b", "c", "a", "d"]), 10), Edit::Keep);
        assert_eq!((uri(&r), r.pos), ("b", 0));
        r.advance(); assert_eq!(uri(&r), "c");
    }

    #[test]
    fn removing_the_current_song_plays_the_one_after_it() {
        let mut r = Run::new(set(&["a", "b", "c"]), Some(1), 0).unwrap();
        assert_eq!(r.resync(set(&["a", "c"]), 10), Edit::Replay);
        assert_eq!(uri(&r), "c");
        assert_eq!(r.resync(set(&["a"]), 10), Edit::Replay); // last one removed: wraps
        assert_eq!(uri(&r), "a");
        let mut r = Run::new(LoopSet { repeat_list: false, ..set(&["a", "b"]) }, Some(1), 0).unwrap();
        assert_eq!(r.resync(LoopSet { repeat_list: false, ..set(&["a"]) }, 10), Edit::Over);
        assert_eq!(r.resync(set(&[]), 10), Edit::Over);
    }

    #[test]
    fn changing_minutes_moves_the_end() {
        let mut r = Run::new(set(&["a"]), None, 1000).unwrap();
        assert_eq!(r.ends_at(), 1000 + 3_600_000);
        r.extra_ms = 600_000;
        assert_eq!(r.resync(LoopSet { default_minutes: 30.0, ..set(&["a"]) }, 2000), Edit::Keep);
        assert_eq!(r.ends_at(), 1000 + 2_400_000);
        let late = 1000 + 3_000_000; // already past the new end: short grace instead of an instant skip
        assert_eq!(r.resync(LoopSet { default_minutes: 1.0, ..set(&["a"]) }, late), Edit::Keep);
        assert_eq!(r.ends_at(), late + 5000);
    }

    #[test]
    fn shuffle_edits() {
        let s = |u: &[&str]| LoopSet { shuffle_order: true, ..set(u) };
        let mut r = Run::new(s(&["a", "b", "c", "d"]), Some(2), 0).unwrap();
        assert_eq!(uri(&r), "c");
        r.advance();
        let (cur, next) = (uri(&r).to_string(), r.set.items[r.order[2]].uri.clone());
        assert_eq!(r.resync(s(&["d", "c", "b", "a", "e"]), 1), Edit::Keep);
        assert_eq!(uri(&r), cur);
        r.advance(); assert_eq!(uri(&r), next);
        for _ in 0..50 { let before = uri(&r).to_string(); r.advance(); assert_ne!(uri(&r), before); }
        assert_eq!({ let mut o = r.order.clone(); o.sort(); o }, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn schedules() {
        // 2026-12-25 is a Friday, day 20812.
        let at = |h: i64, m: i64| 20812 * 1440 + h * 60 + m;
        let mut s = Schedule { enabled: true, time: "23:00".into(), days: [false, false, false, false, true, false, false] };
        assert!(due(&s, at(22, 59), at(23, 0)));
        assert!(!due(&s, at(23, 0), at(23, 0)), "fires once");
        assert!(!due(&s, at(23, 0), at(23, 1)));
        assert!(due(&s, at(20, 0), at(23, 10)), "woke up a bit late");
        assert!(!due(&s, at(20, 0), at(23, 40)), "too late");
        assert!(!due(&s, at(22, 59) + 1440, at(23, 0) + 1440), "Saturday is off");
        s.time = "00:00".into(); // midnight belongs to the new day
        assert!(!due(&s, at(23, 59), at(24, 0)));
        assert!(due(&s, at(-1, 59), at(0, 0)));
        s.enabled = false;
        assert!(!due(&s, at(-1, 59), at(0, 0)));
    }
}
