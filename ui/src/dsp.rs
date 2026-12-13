//! Signal analysis for the received signal-strength trace.
//!
//! Everything here works on the received signal strength alone (one value per
//! packet, evenly spaced at `RATE_HZ`). The payload's "what was sent" is never
//! used to decide the detected shape; it is only shown beside it.

pub const RATE_HZ: f64 = 50.0;
pub const SHAPES: [&str; 5] = ["sine", "square", "triangle", "saw", "heart"];
const BINS: usize = 64;

pub use malcom_waveform::shape_value;

pub fn period_s(name: &str) -> f64 {
    if name == "heart" {
        60.0 / 72.0
    } else {
        2.0
    }
}

fn mean(x: &[f64]) -> f64 {
    x.iter().sum::<f64>() / x.len().max(1) as f64
}

pub fn std_dev(x: &[f64]) -> f64 {
    let m = mean(x);
    (x.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / x.len().max(1) as f64).sqrt()
}

/// Pearson correlation of two equally long series; 0 when either is constant.
pub fn pearson(a: &[f64], b: &[f64]) -> f64 {
    let n = a.len().min(b.len());
    if n < 2 {
        return 0.0;
    }
    let (ma, mb) = (mean(&a[..n]), mean(&b[..n]));
    let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
    for i in 0..n {
        let (da, db) = (a[i] - ma, b[i] - mb);
        sab += da * db;
        saa += da * da;
        sbb += db * db;
    }
    if saa <= 1e-12 || sbb <= 1e-12 {
        0.0
    } else {
        sab / (saa * sbb).sqrt()
    }
}

/// Normalised autocorrelation of `x` (mean removed) at `lag` samples.
fn autocorr(x: &[f64], m: f64, denom: f64, lag: usize) -> f64 {
    if denom <= 1e-12 || lag >= x.len() {
        return 0.0;
    }
    let mut s = 0.0;
    for i in 0..x.len() - lag {
        s += (x[i] - m) * (x[i + lag] - m);
    }
    // Unbiased: scale up for the shorter overlap.
    s / denom * x.len() as f64 / (x.len() - lag) as f64
}

#[derive(Clone, Debug, Default)]
pub struct Analysis {
    /// Standard deviation of the trace in dB: how much the signal moves at all.
    pub swing_db: f64,
    /// Repeat period found in the trace, seconds. None when nothing repeats.
    pub period_s: Option<f64>,
    /// How strongly the trace repeats at that period, 0..1.
    pub periodicity: f64,
    /// One averaged cycle of the trace, scaled 0..1, aligned to the best template.
    pub cycle: Vec<f64>,
    /// (shape name, match 0..1), best first.
    pub scores: Vec<(&'static str, f64)>,
    /// Strongest repeat rate between 40 and 180 per minute, with its strength 0..1.
    pub pulse_bpm: Option<(f64, f64)>,
}

impl Analysis {
    pub fn detected(&self) -> Option<(&'static str, f64)> {
        self.scores.first().copied().filter(|s| s.1 >= 0.6)
    }
}

/// Parabolic refinement of a peak at integer `lag`.
fn refine(r: &[f64], lag: usize) -> f64 {
    if lag == 0 || lag + 1 >= r.len() {
        return lag as f64;
    }
    let (a, b, c) = (r[lag - 1], r[lag], r[lag + 1]);
    let d = a - 2.0 * b + c;
    if d.abs() < 1e-12 {
        lag as f64
    } else {
        lag as f64 + 0.5 * (a - c) / d
    }
}

pub fn analyse(x: &[f64]) -> Analysis {
    let mut out = Analysis::default();
    let n = x.len();
    if n < 150 {
        return out;
    }
    out.swing_db = std_dev(x);
    let m = mean(x);
    let denom: f64 = x.iter().map(|v| (v - m) * (v - m)).sum();
    let max_lag = (n / 2).min((4.0 * RATE_HZ) as usize);
    let r: Vec<f64> = (0..=max_lag).map(|l| autocorr(x, m, denom, l)).collect();

    // Pulse rate: strongest local peak for periods of 0.33..1.5 s (180..40 per minute).
    let (lo, hi) = ((RATE_HZ / 3.0) as usize, ((1.5 * RATE_HZ) as usize).min(max_lag - 1));
    let mut best = (0usize, 0.0f64);
    for l in lo..=hi {
        if r[l] > r[l - 1] && r[l] >= r[l + 1] && r[l] > best.1 {
            best = (l, r[l]);
        }
    }
    if best.0 > 0 && best.1 > 0.3 && out.swing_db > 0.3 {
        out.pulse_bpm = Some((60.0 * RATE_HZ / refine(&r, best.0), best.1.min(1.0)));
    }

    // Repeat period: the shortest lag whose peak is nearly as strong as the strongest.
    let first = (0.25 * RATE_HZ) as usize;
    let mut peaks: Vec<(usize, f64)> = Vec::new();
    for l in first..max_lag {
        if r[l] > r[l - 1] && r[l] >= r[l + 1] {
            peaks.push((l, r[l]));
        }
    }
    let strongest = peaks.iter().map(|p| p.1).fold(0.0, f64::max);
    if strongest < 0.3 || out.swing_db < 0.5 {
        return out;
    }
    let (lag, strength) = *peaks.iter().find(|p| p.1 >= 0.85 * strongest).unwrap();
    let period = refine(&r, lag);
    out.period_s = Some(period / RATE_HZ);
    out.periodicity = strength.min(1.0);

    // Fold the trace onto one cycle and scale it 0..1.
    let (mut sum, mut cnt) = (vec![0.0; BINS], vec![0usize; BINS]);
    for (i, v) in x.iter().enumerate() {
        let ph = (i as f64 / period).fract();
        let b = ((ph * BINS as f64) as usize).min(BINS - 1);
        sum[b] += v;
        cnt[b] += 1;
    }
    let mut cycle: Vec<f64> = (0..BINS)
        .map(|b| if cnt[b] > 0 { sum[b] / cnt[b] as f64 } else { f64::NAN })
        .collect();
    for b in 0..BINS {
        if cycle[b].is_nan() {
            cycle[b] = cycle[(b + BINS - 1) % BINS];
        }
        if cycle[b].is_nan() {
            cycle[b] = m;
        }
    }
    let (mn, mx) = cycle.iter().fold((f64::MAX, f64::MIN), |a, v| (a.0.min(*v), a.1.max(*v)));
    let span = (mx - mn).max(1e-9);
    for v in cycle.iter_mut() {
        *v = (*v - mn) / span;
    }

    // Compare with each shape at every rotation; keep the best rotation per shape.
    let mut scores: Vec<(&'static str, f64, usize)> = Vec::new();
    for name in SHAPES {
        let tpl: Vec<f64> = (0..BINS).map(|b| shape_value(name, (b as f64 + 0.5) / BINS as f64)).collect();
        let mut top = (f64::MIN, 0usize);
        for shift in 0..BINS {
            let rot: Vec<f64> = (0..BINS).map(|b| cycle[(b + shift) % BINS]).collect();
            let c = pearson(&rot, &tpl);
            if c > top.0 {
                top = (c, shift);
            }
        }
        scores.push((name, top.0.max(0.0), top.1));
    }
    scores.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
    let shift = scores[0].2;
    out.cycle = (0..BINS).map(|b| cycle[(b + shift) % BINS]).collect();
    out.scores = scores.into_iter().map(|s| (s.0, s.1)).collect();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the receiver would see: the shape as whole-dB signal strength with noise.
    fn trace(name: &str, secs: f64, noise: f64) -> Vec<f64> {
        let mut seed = 12345u64;
        let mut rnd = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as f64 / (1u64 << 31) as f64) - 0.5
        };
        (0..(secs * RATE_HZ) as usize)
            .map(|i| {
                let ph = (i as f64 / RATE_HZ / period_s(name) + 0.37).fract();
                (-58.0 + 18.0 * shape_value(name, ph) + noise * 2.0 * rnd()).round()
            })
            .collect()
    }

    #[test]
    fn each_shape_is_recognised() {
        for name in SHAPES {
            let a = analyse(&trace(name, 8.0, 0.8));
            let (got, score) = a.detected().expect(name);
            assert_eq!(got, name, "scores {:?}", a.scores);
            assert!(score > 0.9, "{name} {score}");
            let p = a.period_s.unwrap();
            assert!((p - period_s(name)).abs() < 0.05, "{name} period {p}");
        }
    }

    #[test]
    fn heart_shape_reads_72_per_minute() {
        let a = analyse(&trace("heart", 8.0, 0.8));
        let (bpm, _) = a.pulse_bpm.unwrap();
        assert!((bpm - 72.0).abs() < 2.0, "bpm {bpm}");
    }

    #[test]
    fn flat_noise_is_not_a_shape() {
        let a = analyse(&trace("flat", 8.0, 0.8));
        assert!(a.detected().is_none(), "{:?}", a.scores);
        assert!(a.period_s.is_none());
    }
}

// ------------------------------------------------------------------------
// Body sensing from Wi-Fi channel measurements (CSI).
//
// Each measurement is 64 subcarriers of raw I/Q. A person near the link
// changes the strength of each subcarrier slightly as the chest moves:
// breathing at 6..30 per minute, heartbeat at 48..130 per minute (the bands
// Pulse-Fi uses, arXiv 2510.24744). What is shown is the strongest repeat in
// each band on the subcarrier where it repeats most cleanly.

/// Strength of each subcarrier from raw bytes (imaginary, real pairs, signed).
pub fn amplitudes(iq: &[u8]) -> Vec<f64> {
    iq.chunks_exact(2)
        .map(|p| {
            let (im, re) = (p[0] as i8 as f64, p[1] as i8 as f64);
            (im * im + re * re).sqrt()
        })
        .collect()
}

/// One second-order filter section (RBJ cookbook, Butterworth Q).
fn biquad(x: &[f64], rate_hz: f64, cutoff_hz: f64, high_pass: bool) -> Vec<f64> {
    let w0 = 2.0 * std::f64::consts::PI * cutoff_hz / rate_hz;
    let (cw, alpha) = (w0.cos(), w0.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2));
    let (b0, b1, b2) = if high_pass {
        ((1.0 + cw) / 2.0, -(1.0 + cw), (1.0 + cw) / 2.0)
    } else {
        ((1.0 - cw) / 2.0, 1.0 - cw, (1.0 - cw) / 2.0)
    };
    let (a0, a1, a2) = (1.0 + alpha, -2.0 * cw, 1.0 - alpha);
    let start = x.first().copied().unwrap_or(0.0);
    // Start as if the input had always been at its first value.
    let (mut x1, mut x2) = (start, start);
    let (mut y1, mut y2) = if high_pass { (0.0, 0.0) } else { (start, start) };
    x.iter()
        .map(|&v| {
            let y = (b0 * v + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2) / a0;
            x2 = x1;
            x1 = v;
            y2 = y1;
            y1 = y;
            y
        })
        .collect()
}

/// Keeps what repeats between `lo_hz` and `hi_hz`: three high-pass sections
/// (a breathing ripple is far stronger than a heartbeat one and must not leak
/// into the heartbeat band) and two low-pass sections.
fn band(x: &[f64], rate_hz: f64, lo_hz: f64, hi_hz: f64) -> Vec<f64> {
    let mut y = x.to_vec();
    for _ in 0..3 {
        y = biquad(&y, rate_hz, lo_hz, true);
    }
    for _ in 0..2 {
        y = biquad(&y, rate_hz, hi_hz.min(rate_hz * 0.45), false);
    }
    y
}

/// Measurements arrive unevenly (packets are lost, Wi-Fi sends in bursts).
/// Puts them on an even grid of `rate_hz` by straight lines between
/// neighbours, using only the first `width` subcarriers, which every
/// measurement has. `frames` are (timestamp in microseconds, strengths).
pub fn resample(frames: &[(u64, Vec<f64>)], rate_hz: f64, width: usize) -> Vec<Vec<f64>> {
    let mut out = Vec::new();
    if frames.len() < 2 {
        return out;
    }
    let step = 1e6 / rate_hz;
    let (start, end) = (frames[0].0 as f64, frames[frames.len() - 1].0 as f64);
    let mut j = 0;
    let mut t = start;
    while t <= end {
        while j + 2 < frames.len() && (frames[j + 1].0 as f64) < t {
            j += 1;
        }
        let (a, b) = (&frames[j], &frames[j + 1]);
        let span = (b.0 as f64 - a.0 as f64).max(1.0);
        let f = ((t - a.0 as f64) / span).clamp(0.0, 1.0);
        out.push((0..width).map(|k| a.1[k] + (b.1[k] - a.1[k]) * f).collect());
        t += step;
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct BandResult {
    /// Repeats per minute, and how cleanly it repeats (0..1). None when nothing repeats.
    pub rate: Option<(f64, f64)>,
    /// The filtered trace of the chosen subcarrier, for display.
    pub trace: Vec<f64>,
    pub subcarrier: usize,
}

/// `frames`: one strength vector per measurement, evenly spaced at `rate_hz`.
/// Looks for a repeat between `lo_per_min` and `hi_per_min`.
pub fn body_band(frames: &[Vec<f64>], rate_hz: f64, lo_per_min: f64, hi_per_min: f64) -> BandResult {
    let mut best = BandResult::default();
    let n = frames.len();
    if n < (4.0 * rate_hz) as usize || rate_hz < 5.0 {
        return best;
    }
    let width = frames.iter().map(|f| f.len()).min().unwrap_or(0);
    // Divide out the overall level of each measurement, so a change in receiver
    // gain or transmit power does not look like movement.
    let level: Vec<f64> = frames.iter().map(|f| mean(&f[..width]).max(1e-9)).collect();
    let (min_lag, max_lag) = ((60.0 / hi_per_min * rate_hz) as usize, (60.0 / lo_per_min * rate_hz) as usize);
    let max_lag = max_lag.min(n / 2);
    if min_lag < 2 || max_lag <= min_lag + 2 {
        return best;
    }
    let mut best_strength = 0.0;
    for k in 0..width {
        let raw: Vec<f64> = (0..n).map(|i| frames[i][k] / level[i]).collect();
        if mean(&raw) < 0.05 {
            continue; // unused subcarrier
        }
        let y = band(&raw, rate_hz, lo_per_min / 60.0, hi_per_min / 60.0);
        let y = &y[(n / 4)..]; // drop the filter's settling time
        let m = mean(y);
        let denom: f64 = y.iter().map(|v| (v - m) * (v - m)).sum();
        let r: Vec<f64> = (0..=max_lag + 1).map(|l| autocorr(y, m, denom, l)).collect();
        for l in min_lag..=max_lag {
            if r[l] > r[l - 1] && r[l] >= r[l + 1] && r[l] > best_strength {
                best_strength = r[l];
                best = BandResult {
                    rate: Some((60.0 * rate_hz / refine(&r, l), r[l].min(1.0))),
                    trace: y.to_vec(),
                    subcarrier: k,
                };
            }
        }
    }
    best
}

#[cfg(test)]
mod body_tests {
    use super::*;

    /// 20 s of 64-subcarrier measurements at 50 per second with a 15/min
    /// breathing ripple, a 30x weaker 66/min heartbeat ripple, and noise.
    fn frames() -> Vec<Vec<f64>> {
        use std::f64::consts::PI;
        let mut seed = 99u64;
        let mut rnd = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as f64 / (1u64 << 31) as f64) - 0.5
        };
        (0..1000)
            .map(|i| {
                let t = i as f64 / 50.0;
                let gain = 1.0 + 0.2 * (t * 0.7).sin(); // receiver gain wandering
                (0..64)
                    .map(|k| {
                        let depth = (k as f64 * 0.37).sin();
                        let breath = 0.6 * depth * (2.0 * PI * 15.0 / 60.0 * t).sin();
                        let heart = 0.02 * depth * (2.0 * PI * 66.0 / 60.0 * t).sin();
                        gain * (20.0 + breath + heart + 0.02 * rnd())
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn finds_breathing_and_heart_rates() {
        let f = frames();
        let (breath, _) = body_band(&f, 50.0, 6.0, 30.0).rate.unwrap();
        assert!((breath - 15.0).abs() < 1.5, "breathing {breath}");
        let (heart, _) = body_band(&f, 50.0, 48.0, 130.0).rate.unwrap();
        assert!((heart - 66.0).abs() < 3.0, "heart {heart}");
    }
}
