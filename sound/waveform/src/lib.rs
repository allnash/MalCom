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
