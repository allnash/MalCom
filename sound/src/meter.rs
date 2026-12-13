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
    chip: ChipLevel,
    levels: [f64; 50],
    quiet_level: f64,
    last_db: f32,
    reader: Reader,
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_unstable_by(f64::total_cmp);
    v[v.len() / 2]
}

/// A sliding 60 ms measurement at the carrier. Combining the complex
/// measurements adds a steady tone in phase across all three 20 ms windows.
struct ChipLevel {
    previous: [[f64; 2]; 2],
    rotations: [[f64; 2]; 2],
    background: f64,
}

impl ChipLevel {
    fn new(window: usize, rate: u32) -> Self {
        let step = -std::f64::consts::TAU * CARRIER * window as f64 / f64::from(rate);
        Self {
            previous: [[0.0; 2]; 2],
            rotations: [step, 2.0 * step].map(|angle| {
                let (sin, cos) = angle.sin_cos();
                [cos, sin]
            }),
            background: 0.0,
        }
    }

    fn score(&mut self, current: [f64; 2], sidebands: f64) -> f64 {
        let [mut re, mut im] = current;
        for ([r, i], [c, s]) in self.previous.into_iter().zip(self.rotations) {
            re += c * r - s * i;
            im += s * r + c * i;
        }
        self.previous = [current, self.previous[0]];
        // Estimate typical in-band noise from adjacent bins over about 0.3 s.
        self.background += (sidebands - self.background) / 15.0;
        re.hypot(im) / (3.0_f64.sqrt() * self.background).max(1e-12)
    }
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
            chip: ChipLevel::new(size, rate),
            levels: [0.0; 50],
            quiet_level: 0.0,
            last_db: -140.0,
            reader: Reader::with_parts(parts),
        }
    }

    pub fn discontinuity(&mut self) {
        self.position = 0;
        self.sums.fill(0.0);
        self.chip.previous.fill([0.0; 2]);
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
        let (low, high) = (lr.hypot(li), hr.hypot(hi));
        let integrated = self.chip.score([r, i], (low + high) / 2.0);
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
        let neighbors = low.max(high).max(1e-12);
        self.last_db = (20.0 * signal.max(1e-12).log10()) as f32;
        self.reader.window([
            signal / self.noise.max(neighbors),
            carrier / self.quiet_level.max(neighbors),
            integrated,
        ])
    }
}

/// Peak broadband amplitude and RMS energy within the selected two-tone band,
/// measured from the same 20 ms microphone window on the decoder worker.
pub(crate) struct BandMeter {
    window: Vec<f32>,
    samples: Vec<f32>,
    coefficients: Vec<f64>,
    power_scale: f64,
}

impl BandMeter {
    pub fn new(rate: u32, band: crate::TwoToneBand) -> Self {
        let size = (rate / 50) as usize;
        let window: Vec<_> = (0..size)
            .map(|i| (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / size as f64).cos()) as f32)
            .collect();
        let bin_hz = f64::from(rate) / size as f64;
        let first = (band.start_hz() / bin_hz).round() as usize;
        let last = (band.end_hz() / bin_hz).round() as usize;
        let coefficients = (first..=last)
            .map(|k| 2.0 * (std::f64::consts::TAU * k as f64 / size as f64).cos())
            .collect();
        let window_energy: f64 = window.iter().map(|&w| f64::from(w).powi(2)).sum();
        Self {
            window,
            samples: Vec::with_capacity(size),
            coefficients,
            power_scale: 2.0 / (size as f64 * window_energy),
        }
    }

    pub fn sample(&mut self, x: f32) -> Option<(f32, f32)> {
        self.samples.push(x);
        if self.samples.len() < self.window.len() {
            return None;
        }
        let mut peak = 0.0_f32;
        for (x, w) in self.samples.iter_mut().zip(&self.window) {
            peak = peak.max(x.abs());
            *x *= w;
        }
        // Goertzel gives the same bin powers as a DFT. Parseval's identity
        // converts their one-sided sum into window-normalized mean square.
        let mut power = 0.0;
        for &c in &self.coefficients {
            let (mut a, mut b) = (0.0, 0.0);
            for &x in &self.samples {
                (a, b) = (f64::from(x) + c * a - b, a);
            }
            power += a * a + b * b - c * a * b;
        }
        self.samples.clear();
        Some((
            20.0 * peak.max(1e-7).log10(),
            (10.0 * (power * self.power_scale).max(1e-14).log10()) as f32,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_band_meter_measures_rms_at_the_microphones_own_rate() {
        let band = crate::TwoToneBand::from_start_hz(12_000.0);
        for rate in [44_100, 48_000, 96_000] {
            let mut meter = BandMeter::new(rate, band);
            let measure = |meter: &mut BandMeter, hz: f64| {
                (0..rate / 50)
                    .filter_map(|i| {
                        let phase = std::f64::consts::TAU * f64::from(i) * hz / f64::from(rate);
                        meter.sample((0.1 * phase.sin()) as f32)
                    })
                    .last()
                    .unwrap()
            };
            let (broadband, in_band) = measure(&mut meter, 12_500.0);
            assert!((broadband + 20.0).abs() < 0.5);
            assert!((in_band + 23.01).abs() < 0.1);
            let (broadband, out_of_band) = measure(&mut meter, 1_000.0);
            assert!((broadband + 20.0).abs() < 0.5);
            assert!(out_of_band < -85.0);
        }
    }
}
