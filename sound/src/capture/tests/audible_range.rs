use super::*;

fn audible_samples(text: &str, backup: bool) -> Vec<f32> {
    let frames = crate::capture::speed_trials::fixed_frames(text);
    two_tone::render(
        Band::AUDIBLE,
        &frames,
        48_000,
        backup,
        two_tone::primary_guard(text.len()),
        two_tone::BACKUP_GUARD_MS,
    )
    .unwrap()
}

#[test]
fn weak_audible_receipts_survive_a_loud_out_of_band_tone() {
    let _replay = TWO_TONE_REPLAY.lock().unwrap();
    let text = "Café 22";
    let sent = audible_samples(text, true);
    for (rate, bass_hz) in [(44_100, 287.0), (48_000, 311.0), (96_000, 263.0)] {
        let wave = resample_for_mic(&sent, 48_000, rate);
        let delay = (f64::from(rate) * 0.00585).round() as usize;
        let lead = rate as usize + 377;
        let (tx, rx) = mpsc::channel();
        let mut decoder = Decoder::hearing_every_preset(
            rate,
            Listener::default(),
            tx,
            Trace::default(),
            SoundMode::Audible,
        )
        .unwrap();
        let mut offset = 0;
        let mut random = 317u32;
        for has_sender in [false, true] {
            let mic: Vec<_> = (0..lead + wave.len() + rate as usize / 2)
                .map(|i| {
                    let t = i as f64 / f64::from(rate);
                    let bass = 0.08 * (std::f64::consts::TAU * bass_hz * t + 0.3).sin();
                    random = random.wrapping_mul(1664525).wrapping_add(1013904223);
                    let noise = (f64::from(random) / f64::from(u32::MAX) - 0.5) * 0.0008;
                    let tap = |lag| {
                        i.checked_sub(lead + lag)
                            .and_then(|j| wave.get(j))
                            .copied()
                            .unwrap_or(0.0)
                    };
                    let gain = if has_sender {
                        0.008 + 0.002 * (3.7 * t).sin()
                    } else {
                        0.0
                    };
                    (bass + noise) as f32 + gain as f32 * (tap(0) + 0.35 * tap(delay))
                })
                .collect();
            fast_replay(&mic, &mut decoder, &mut offset, &[]);
            let events: Vec<_> = rx.try_iter().collect();
            if has_sender {
                assert_eq!(
                    receipts(&events),
                    [&Report::Message(text.into()), &Report::DuplicateBackup],
                    "{rate} Hz"
                );
            } else {
                assert!(receipts(&events).is_empty(), "noise only at {rate} Hz");
            }
        }
    }
}

#[test]
fn broadband_noise_keeps_a_marginal_audible_packet_on_its_original_path() {
    let _replay = TWO_TONE_REPLAY.lock().unwrap();
    let text = "Café 22";
    let wave = audible_samples(text, false);
    // A replay that misses when the bandpass stays on throughout the packet.
    let lead = 27_934;
    let mut random = 151u32;
    let mic: Vec<_> = (0usize..lead + wave.len() + 16_384)
        .map(|i| {
            random = random.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = (f64::from(random) / f64::from(u32::MAX) - 0.5) * 0.34;
            let tap = |lag| {
                i.checked_sub(lead + lag)
                    .and_then(|j| wave.get(j))
                    .copied()
                    .unwrap_or(0.0)
            };
            let gain = 0.8 + 0.2 * (i as f64 / 12_000.0).cos();
            noise as f32 + gain as f32 * (tap(0) + 0.45 * tap(282))
        })
        .collect();
    let parts = crate::parts::Assemblies::default();
    let mut rx = two_tone::Receiver::new(48_000, Band::AUDIBLE).unwrap();
    let heard: Vec<_> = mic
        .chunks(BLOCK)
        .filter_map(|block| rx.decode(block, &parts))
        .collect();
    assert_eq!(heard, [Report::Message(text.into())]);
}
