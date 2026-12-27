use std::collections::VecDeque;
use std::sync::Arc;

pub const SECOND: i64 = 10_000_000;
pub const RATE: i64 = 48_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Packet {
    pub time: i64,
    pub key: bool,
    pub data: Arc<[u8]>,
}

#[derive(Default)]
pub struct VideoRing {
    pub packets: VecDeque<Packet>,
    pub keep: i64,
    pub bytes: usize,
}

impl VideoRing {
    pub fn push(&mut self, p: Packet) {
        let oldest = p.time - self.keep;
        self.bytes += p.data.len();
        self.packets.push_back(p);
        while let Some(next) = self.packets.iter().skip(1).position(|q| q.key) {
            if self.packets[next + 1].time > oldest {
                break;
            }
            for old in self.packets.drain(..=next) {
                self.bytes -= old.data.len();
            }
        }
    }

    pub fn between(&self, from: i64, to: i64) -> Vec<Packet> {
        let start = self.packets.partition_point(|p| p.time <= from);
        self.packets.range(start..).take_while(|p| p.time <= to).cloned().collect()
    }

    pub fn clear(&mut self) {
        self.packets = VecDeque::new();
        self.bytes = 0;
    }

    pub fn cut(&self, from: i64, to: i64) -> Vec<Packet> {
        let near = |p: &Packet| p.key && p.time <= from && p.time > from - 3 * SECOND;
        let start = self.packets.iter().rposition(near).or_else(|| self.packets.iter().position(|p| p.key && p.time > from));
        start.map_or(Vec::new(), |s| self.packets.iter().skip(s).take_while(|p| p.time <= to).cloned().collect())
    }
}

#[derive(Default)]
pub struct AudioRing {
    pub samples: VecDeque<[i16; 2]>,
    pub start: i64,
    pub keep: i64,
}

fn index(time: i64) -> i64 {
    (time as i128 * RATE as i128 / SECOND as i128) as i64
}

impl AudioRing {
    pub fn push(&mut self, time: i64, frames: &[[i16; 2]]) {
        let at = index(time);
        let end = self.start + self.samples.len() as i64;
        let mut skip = 0;
        if self.samples.is_empty() {
            self.start = at;
        } else if at > end + RATE / 25 {
            let gap = at - end;
            if gap > self.keep {
                self.samples.clear();
                self.start = at;
            } else {
                self.samples.extend(std::iter::repeat_n([0, 0], gap as usize));
            }
        } else if at < end - RATE / 25 {
            skip = (end - at) as usize;
        }
        self.samples.extend(frames.iter().skip(skip));
        let extra = self.samples.len() as i64 - self.keep;
        if extra > 0 {
            self.samples.drain(..extra as usize);
            self.start += extra;
        }
    }

    pub fn clear(&mut self) {
        self.samples = VecDeque::new();
    }

    pub fn cut(&self, from: i64, to: i64) -> Vec<[i16; 2]> {
        let (a, b) = (index(from), index(to));
        let mut out = vec![[0, 0]; (b - a).max(0) as usize];
        let (front, back) = self.samples.as_slices();
        for (part, at) in [(front, self.start), (back, self.start + front.len() as i64)] {
            let (lo, hi) = (a.max(at), b.min(at + part.len() as i64));
            if lo < hi {
                out[(lo - a) as usize..(hi - a) as usize].copy_from_slice(&part[(lo - at) as usize..(hi - at) as usize]);
            }
        }
        out
    }

    pub fn has_data(&self, from: i64) -> bool {
        self.start + self.samples.len() as i64 > index(from)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Take {
    pub from: i64,
    pub to: i64,
    pub packets: Vec<Packet>,
    pub tracks: [Option<Vec<[i16; 2]>>; 3],
}

pub fn join(takes: &[Take]) -> (Vec<Packet>, Vec<Vec<[i16; 2]>>) {
    let (mut packets, mut at) = (Vec::new(), 0);
    for t in takes {
        packets.extend(t.packets.iter().map(|p| Packet { time: p.time - t.from + at, ..p.clone() }));
        at += t.to - t.from;
    }
    let tracks = (0..3).filter(|i| *i == 0 || takes.iter().any(|t| t.tracks[*i].is_some())).map(|i| {
        let mut all = Vec::new();
        for t in takes {
            match &t.tracks[i] {
                Some(s) => all.extend_from_slice(s),
                None => all.resize(all.len() + (index(t.to) - index(t.from)) as usize, [0, 0]),
            }
        }
        all
    });
    (packets, tracks.collect())
}

pub fn mix(tracks: &[Vec<[i16; 2]>]) -> Vec<[i16; 2]> {
    let len = tracks.iter().map(Vec::len).max().unwrap_or(0);
    (0..len)
        .map(|i| {
            let mut sum = [0i32; 2];
            for t in tracks {
                if let Some(s) = t.get(i) {
                    sum[0] += s[0] as i32;
                    sum[1] += s[1] as i32;
                }
            }
            sum.map(soft)
        })
        .collect()
}

fn soft(v: i32) -> i16 {
    const KNEE: f32 = 26_000.0;
    const ROOM: f32 = 32_767.0 - KNEE;
    let a = v.abs() as f32;
    if a <= KNEE {
        return v as i16;
    }
    let over = (a - KNEE) / ROOM;
    ((KNEE + ROOM * over / (1.0 + over)) as i16) * v.signum() as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(t: i64, key: bool) -> Packet {
        Packet { time: t * SECOND / 10, key, data: vec![0u8; 10].into() }
    }

    #[test]
    fn video_ring_keeps_whole_groups() {
        let mut r = VideoRing { keep: 3 * SECOND, ..Default::default() };
        for i in 0..100 {
            r.push(p(i, i % 10 == 0));
        }
        assert!(r.packets[0].key);
        let span = r.packets.back().unwrap().time - r.packets[0].time;
        assert!((3 * SECOND..4 * SECOND + 1).contains(&span), "{span}");
        assert_eq!(r.bytes, r.packets.len() * 10);
        let c = r.cut(85 * SECOND / 10, 95 * SECOND / 10);
        assert!(c[0].key && c[0].time == 8 * SECOND && c.last().unwrap().time == 95 * SECOND / 10);
        assert!(r.cut(0, 99 * SECOND)[0].key);
        let c = r.between(90 * SECOND / 10, 95 * SECOND / 10);
        assert_eq!((c.len(), c[0].time), (5, 91 * SECOND / 10));
    }

    #[test]
    fn cut_skips_a_pause() {
        let mut r = VideoRing { keep: 100 * SECOND, ..Default::default() };
        for i in (0..100).chain(400..500) {
            r.push(p(i, i % 10 == 0));
        }
        assert_eq!(r.cut(20 * SECOND, 50 * SECOND)[0].time, 40 * SECOND);
        assert_eq!(r.cut(45 * SECOND, 50 * SECOND)[0].time, 45 * SECOND);
    }

    #[test]
    fn audio_ring_fills_gaps_and_drops_overlap() {
        let mut r = AudioRing { keep: 2 * RATE, ..Default::default() };
        r.push(0, &vec![[1, 1]; RATE as usize / 2]);
        r.push(SECOND, &vec![[2, 2]; RATE as usize / 2]);
        let c = r.cut(0, SECOND * 3 / 2);
        assert_eq!(c.len() as i64, RATE * 3 / 2);
        assert_eq!((c[0], c[30_000], c[50_000]), ([1, 1], [0, 0], [2, 2]));
        r.push(SECOND, &vec![[9, 9]; RATE as usize / 2]);
        assert_eq!(r.cut(SECOND, SECOND + 10_000)[0], [2, 2]);
        r.push(SECOND * 3 / 2, &vec![[3, 3]; RATE as usize * 2]);
        assert_eq!(r.samples.len() as i64, 2 * RATE);
        assert_eq!(r.cut(0, 1_000)[0], [0, 0]);
        let (from, to) = (r.start * SECOND / RATE - SECOND / 10, r.start * SECOND / RATE + 3 * SECOND);
        let slow: Vec<_> = (index(from)..index(to)).map(|i| if i < r.start { [0, 0] } else { r.samples.get((i - r.start) as usize).copied().unwrap_or([0, 0]) }).collect();
        assert_eq!(r.cut(from, to), slow);
    }

    #[test]
    fn mix_never_wraps() {
        let m = mix(&[vec![[30_000, -30_000]; 2], vec![[30_000, -30_000]; 1]]);
        assert!(m[0][0] > 26_000 && m[0][1] < -26_000);
        assert_eq!(m.len(), 2);
    }
}
