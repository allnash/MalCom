//! Signal analysis for the received signal-strength trace.
//!
//! Everything here works on the received signal strength alone (one value per
//! packet, evenly spaced at `RATE_HZ`). The payload's "what was sent" is never
//! used to decide the detected shape; it is only shown beside it.

pub const RATE_HZ: f64 = 50.0;
pub const SHAPES: [&str; 5] = ["sine", "square", "triangle", "saw", "heart"];
const BINS: usize = 64;

/// Shape amplitude 0..1 at phase 0..1. Mirrors `shape_value` in firmware/malcom.py.
pub fn shape_value(name: &str, ph: f64) -> f64 {
    use std::f64::consts::PI;
    match name {
        "sine" => 0.5 + 0.5 * (2.0 * PI * ph).sin(),
        "square" => {
            if ph < 0.5 {
                1.0
            } else {
                0.0
            }
        }
        "triangle" => {
            if ph < 0.5 {
                2.0 * ph
            } else {
                2.0 - 2.0 * ph
            }
        }
        "saw" => ph,
        "heart" => {
            let g = |c: f64, w: f64| (-((ph - c) / w).powi(2)).exp();
            (0.18 * g(0.18, 0.045) + 1.0 * g(0.36, 0.022) + 0.32 * g(0.62, 0.07)).min(1.0)
        }
        _ => 0.5,
    }
}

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
