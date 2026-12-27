use crate::ring::{SECOND, Take};
use serde_json::Value;

#[derive(Debug, PartialEq, Clone, Default)]
pub struct Moment {
    pub takes: Vec<Take>,
    pub from: i64,
    pub to: i64,
    pub label: String,
}

const BEFORE: i64 = 6 * SECOND;
const AFTER: i64 = 4 * SECOND;
const LAG: i64 = 3 * SECOND / 2;
const END: i64 = 8 * SECOND;
const MOST: i64 = 60 * SECOND;

#[derive(Default)]
pub struct Kills {
    pub round: u32,
    pub heads: u32,
    open: Vec<i64>,
    held: u32,
    takes: Vec<Take>,
    ended: Option<i64>,
    times: Vec<i64>,
}

impl Kills {
    pub fn update(&mut self, v: &Value, now: i64, min: u32) -> Option<Moment> {
        let own = v["provider"]["steamid"].is_string() && v["provider"]["steamid"] == v["player"]["steamid"];
        let mut over = matches!(v["round"]["phase"].as_str(), Some("over" | "freezetime"));
        let mut done = None;
        if own {
            let state = &v["player"]["state"];
            let kills = state["round_kills"].as_u64().unwrap_or(0) as u32;
            if kills < self.round {
                done = self.close(min);
                self.round = 0;
            }
            for _ in self.round..kills {
                self.open.push(now);
                self.times.push(now);
            }
            self.times.drain(..self.times.len().saturating_sub(200));
            self.round = kills;
            self.heads = state["round_killhs"].as_u64().unwrap_or(0) as u32;
            over |= state["health"].as_u64() == Some(0);
        } else {
            over = true;
        }
        self.ended = over.then(|| self.ended.unwrap_or(now));
        done
    }

    pub fn tick(&mut self, now: i64, min: u32, take: impl FnOnce(i64, i64, &mut Vec<Take>) -> bool) -> Option<Moment> {
        let due = self.open.partition_point(|k| now - k > AFTER + LAG);
        if due > 0 {
            if take(self.open[0] - BEFORE, self.open[due - 1] + AFTER, &mut self.takes) {
                self.held += due as u32;
            }
            self.open.drain(..due);
        }
        let full = self.takes.iter().map(|t| t.to - t.from).sum::<i64>() > MOST;
        if full || self.ended.is_some_and(|e| now - e > END) { self.close(min) } else { None }
    }

    pub fn marks(&self, from: i64, to: i64) -> Vec<f32> {
        self.times.iter().filter(|t| (from..=to).contains(*t)).map(|t| (t - from) as f32 / (to - from).max(1) as f32).collect()
    }

    pub fn close(&mut self, min: u32) -> Option<Moment> {
        let open = std::mem::take(&mut self.open);
        let takes = std::mem::take(&mut self.takes);
        let count = std::mem::take(&mut self.held) + open.len() as u32;
        if count < min {
            return None;
        }
        let label = match count {
            1 => "Kill".into(),
            5 => "Ace".into(),
            n => format!("{n} Kills"),
        };
        let (from, to) = open.first().zip(open.last()).map_or((0, 0), |(first, last)| (first - BEFORE, last + AFTER));
        Some(Moment { takes, from, to, label })
    }
}

#[derive(Default)]
pub struct Loud {
    usual: f32,
    since: i64,
    rest: i64,
    start: i64,
}

impl Loud {
    pub fn hear(&mut self, now: i64, rms: f32) -> bool {
        if self.start == 0 {
            self.start = now;
        }
        if rms > 0.004 {
            let speed = if rms > self.usual { 0.002 } else { 0.004 };
            self.usual += (rms - self.usual) * speed;
        }
        let loud = rms > 0.12 && rms > self.usual * 3.5;
        if !loud {
            if now - self.since > SECOND / 5 {
                self.since = 0;
            }
            return false;
        }
        if self.since == 0 {
            self.since = now;
        }
        let hit = now - self.since > SECOND * 3 / 10 && now > self.rest && now - self.start > 20 * SECOND;
        if hit {
            self.rest = now + 45 * SECOND;
        }
        hit
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn state(id: &str, kills: u32, health: u32, phase: &str) -> Value {
        json!({"provider": {"steamid": "1"}, "round": {"phase": phase}, "player": {"steamid": id, "activity": "playing", "state": {"round_kills": kills, "health": health}}})
    }

    fn grab(from: i64, to: i64, takes: &mut Vec<Take>) -> bool {
        takes.push(Take { from, to, packets: Vec::new(), tracks: [None, None, None] });
        true
    }

    fn scenes(m: &Moment) -> Vec<(i64, i64)> {
        m.takes.iter().map(|t| (t.from / SECOND, t.to / SECOND)).collect()
    }

    #[test]
    fn far_apart_kills_share_one_clip() {
        let mut k = Kills::default();
        for (i, at) in [20, 45, 70, 95, 120].into_iter().enumerate() {
            assert_eq!(k.update(&state("1", i as u32 + 1, 100, "live"), at * SECOND, 4), None);
            assert_eq!(k.tick((at + 5) * SECOND, 4, |_, _, _| panic!("Ton fehlt noch")), None);
            assert_eq!(k.tick((at + 6) * SECOND, 4, grab), None);
            assert_eq!(k.tick((at + 20) * SECOND, 4, grab), None);
        }
        let m = k.update(&state("1", 0, 100, "freezetime"), 150 * SECOND, 4).unwrap();
        assert_eq!((scenes(&m), m.from, m.to, m.label.as_str()), (vec![(14, 24), (39, 49), (64, 74), (89, 99), (114, 124)], 0, 0, "Ace"));
        assert_eq!(k.tick(200 * SECOND, 4, grab), None);
    }

    #[test]
    fn exit_kill_joins_and_the_last_round_still_closes() {
        let mut k = Kills::default();
        k.update(&state("1", 2, 100, "live"), 20 * SECOND, 3);
        assert_eq!(k.tick(30 * SECOND, 3, grab), None);
        assert_eq!(k.update(&state("1", 2, 100, "over"), 40 * SECOND, 3), None);
        assert_eq!(k.update(&state("1", 3, 100, "over"), 45 * SECOND, 3), None);
        assert_eq!(k.tick(47 * SECOND, 3, grab), None);
        let m = k.tick(49 * SECOND, 3, grab).unwrap();
        assert_eq!((scenes(&m), m.from, m.to, m.label.as_str()), (vec![(14, 24)], 39 * SECOND, 49 * SECOND, "3 Kills"));
        assert_eq!(k.update(&state("1", 3, 100, "over"), 50 * SECOND, 3), None);
        assert_eq!(k.update(&state("1", 0, 100, "freezetime"), 52 * SECOND, 3), None);
    }

    #[test]
    fn name_counts_only_what_is_inside() {
        let mut k = Kills::default();
        k.update(&state("1", 2, 100, "live"), 20 * SECOND, 1);
        assert_eq!(k.tick(30 * SECOND, 1, |_, _, _| false), None);
        k.update(&state("1", 3, 100, "live"), 40 * SECOND, 1);
        assert_eq!(k.close(1).unwrap().label, "Kill");
        let done: Vec<_> = (1..=9).filter_map(|i| {
            k.update(&state("1", 3 + i, 100, "live"), (i as i64 * 20 + 40) * SECOND, 3);
            k.tick((i as i64 * 20 + 50) * SECOND, 3, grab)
        }).collect();
        assert_eq!(done.iter().map(|m| (m.takes.len(), m.label.as_str())).collect::<Vec<_>>(), [(7, "7 Kills")]);
    }

    #[test]
    fn triple_becomes_one_clip() {
        let mut k = Kills::default();
        assert_eq!(k.update(&state("1", 1, 100, "live"), 100 * SECOND, 3), None);
        assert_eq!(k.update(&state("1", 2, 90, "live"), 104 * SECOND, 3), None);
        assert_eq!(k.update(&state("1", 3, 90, "live"), 107 * SECOND, 3), None);
        assert_eq!(k.update(&state("1", 3, 90, "over"), 108 * SECOND, 3), None);
        assert_eq!(k.tick(113 * SECOND, 3, grab), None);
        let m = k.tick(118 * SECOND, 3, grab).unwrap();
        assert_eq!((scenes(&m), m.label.as_str()), (vec![(94, 111)], "3 Kills"));
        assert_eq!(k.tick(140 * SECOND, 3, grab), None);
        assert_eq!(k.marks(100 * SECOND, 108 * SECOND), [0.0, 0.5, 0.875]);
        assert!(k.marks(120 * SECOND, 130 * SECOND).is_empty());
    }

    #[test]
    fn others_and_small_rounds_do_not_count() {
        let mut k = Kills::default();
        assert_eq!(k.update(&state("2", 4, 100, "live"), SECOND, 3), None);
        assert_eq!(k.round, 0);
        k.update(&state("1", 2, 100, "live"), 2 * SECOND, 3);
        assert_eq!(k.tick(60 * SECOND, 3, grab), None);
        assert_eq!(k.update(&state("1", 0, 100, "freezetime"), 70 * SECOND, 3), None);
        assert_eq!(k.round, 0);
    }

    #[test]
    fn next_round_closes_the_ace() {
        let mut k = Kills::default();
        for i in 1..=5 {
            k.update(&state("1", i, 100, "live"), i as i64 * SECOND, 3);
        }
        let m = k.update(&state("1", 0, 100, "freezetime"), 8 * SECOND, 3).unwrap();
        assert_eq!(m.label, "Ace");
        assert_eq!(k.round, 0);
    }

    #[test]
    fn leaving_and_typing_keep_the_kills() {
        let mut k = Kills::default();
        k.update(&state("1", 3, 100, "live"), SECOND, 3);
        let mut chat = state("1", 3, 100, "live");
        chat["player"]["activity"] = "textinput".into();
        assert_eq!(k.update(&chat, 2 * SECOND, 3), None);
        let menu = json!({"provider": {"steamid": "1"}, "player": {"steamid": "1", "activity": "menu"}});
        assert_eq!(k.update(&menu, 3 * SECOND, 3).unwrap().label, "3 Kills");
        assert_eq!((k.round, k.update(&menu, 4 * SECOND, 3)), (0, None));
        k.update(&state("1", 3, 100, "live"), 5 * SECOND, 3);
        let mut pause = state("1", 3, 100, "live");
        pause["player"]["activity"] = "menu".into();
        assert_eq!((k.update(&pause, 6 * SECOND, 3), k.round), (None, 3));
        assert_eq!(k.close(3).unwrap().label, "3 Kills");
    }

    #[test]
    fn dying_after_kills_still_saves() {
        let mut k = Kills::default();
        k.update(&state("1", 3, 40, "live"), SECOND, 3);
        assert_eq!(k.update(&state("1", 3, 0, "live"), 2 * SECOND, 3), None);
        assert_eq!(k.update(&state("2", 1, 100, "live"), 6 * SECOND, 3), None);
        assert_eq!(k.tick(11 * SECOND, 3, grab).unwrap().label, "3 Kills");
        assert_eq!(k.update(&state("1", 0, 100, "freezetime"), 30 * SECOND, 3), None);
    }

    #[test]
    fn shouting_triggers_once() {
        let mut l = Loud::default();
        let step = SECOND / 100;
        let mut hits = 0;
        for i in 0..6000i64 {
            let rms = if (4000..4100).contains(&i) || (4500..4600).contains(&i) { 0.4 } else { 0.03 };
            hits += l.hear(1 + i * step, rms) as i32;
        }
        assert_eq!(hits, 1);
    }
}
