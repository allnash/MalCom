//! Port of the bench's 20 ms Hann-windowed ultrasonic detector.
use crate::protocol::{CARRIER, Reader, Report};

pub struct Meter {
    weights: Vec<[f64; 6]>,
    sums: [f64; 6],
    position: usize,
    frames: usize,
    baseline: Vec<[f64; 2]>,
    center: [f64; 2],
    noise: f64,
    levels: [f64; 50],
    quiet_level: f64,
    last_db: f32,
    reader: Reader,
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_unstable_by(f64::total_cmp);
    v[v.len() / 2]
}

impl Meter {
    pub fn new(rate: u32, parts: crate::parts::Assemblies) -> Self {
        let size = (rate as f64 * 0.02).round() as usize;
        let weights = (0..size)
            .map(|i| {
                let angle = std::f64::consts::TAU * i as f64;
                let window = (2.0 - 2.0 * (angle / size as f64).cos()) / size as f64;
                let mut row = [0.0; 6];
                for (pair, hz) in row.as_chunks_mut::<2>().0.iter_mut().zip([
                    CARRIER,
                    CARRIER - 200.0,
                    CARRIER + 200.0,
                ]) {
                    let (s, c) = (angle * hz / rate as f64).sin_cos();
                    pair.copy_from_slice(&[window * c, window * s]);
                }
                row
            })
            .collect();
        Self {
            weights,
            sums: [0.0; 6],
            position: 0,
            frames: 0,
            baseline: Vec::with_capacity(50),
            center: [0.0; 2],
            noise: 0.0,
            levels: [0.0; 50],
            quiet_level: 0.0,
            last_db: -140.0,
            reader: Reader::with_parts(parts),
        }
    }

    pub fn discontinuity(&mut self) {
        self.position = 0;
        self.sums.fill(0.0);
        self.reader.discontinuity();
        if self.frames < 60 {
            self.frames = 0;
            self.baseline.clear();
        }
    }

    pub fn completed_level(&self) -> Option<f32> {
        (self.position == 0 && self.frames > 60).then_some(self.last_db)
    }

    pub fn sample(&mut self, x: f32) -> Option<Report> {
        for (sum, w) in self.sums.iter_mut().zip(self.weights[self.position]) {
            *sum += f64::from(x) * w;
        }
        self.position += 1;
        if self.position < self.weights.len() {
            return None;
        }
        self.position = 0;
        let [r, i, lr, li, hr, hi] = std::mem::take(&mut self.sums);
        let carrier = r.hypot(i);
        // The lower fifth of the last second tracks quiet chips even when the
        // microphone opens during playback. Refresh within each frame guard.
        self.levels[self.frames % self.levels.len()] = carrier;
        if self.frames >= 49 && (self.frames + 1).is_multiple_of(5) {
            let mut levels = self.levels;
            self.quiet_level = *levels.select_nth_unstable_by(9, f64::total_cmp).1;
        }
        self.frames += 1;
        if self.frames <= 10 {
            return None;
        }
        if self.frames <= 60 {
            self.baseline.push([r, i]);
            if self.frames == 60 {
                self.center = [0, 1].map(|k| median(self.baseline.iter().map(|v| v[k]).collect()));
                self.noise = median(
                    self.baseline
                        .iter()
                        .map(|v| (v[0] - self.center[0]).hypot(v[1] - self.center[1]))
                        .collect(),
                );
                return Some(Report::Ready);
            }
            return None;
        }
        let signal = (r - self.center[0]).hypot(i - self.center[1]);
        let neighbors = lr.hypot(li).max(hr.hypot(hi)).max(1e-12);
        self.last_db = (20.0 * signal.max(1e-12).log10()) as f32;
        self.reader.window([
            signal / self.noise.max(neighbors),
            carrier / self.quiet_level.max(neighbors),
        ])
    }
}
