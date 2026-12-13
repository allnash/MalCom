//! A/B replay through Scope's normal microphone decoder. The variants get
//! identical part IDs, payload bytes, noise seed, gain and echo.
use super::*;
use std::sync::mpsc;
const ULTRASONIC: two_tone::Band = two_tone::Band::ULTRASONIC;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Channel {
    Clean,
    EchoNoise,
    Gap240,
    Late,
    OriginalBackupStart,
    SplitLoss,
    SplitFixed(usize),
    MissingBoth,
}

struct Schedule {
    part: usize,
    backup_start: usize,
    backup_part: usize,
    original_pass: usize,
    original_part: usize,
}

fn time_receipt(
    samples: &[f32],
    rate: u32,
    channel: Channel,
    timing: &Schedule,
    seed: u32,
) -> (Vec<(String, f64)>, usize) {
    let Schedule {
        part,
        backup_start: pass,
        backup_part,
        original_pass,
        original_part,
    } = *timing;
    let (events, reports) = mpsc::channel();
    let mut rx = Decoder::in_mode(
        rate,
        Listener::default(),
        events,
        Trace::default(),
        SoundMode::TwoTone,
    )
    .unwrap();
    let mut state = seed;
    let start = match channel {
        Channel::OriginalBackupStart => original_pass + rate as usize / 8,
        Channel::Late => pass, // receiver joins just as the backup starts
        _ => 0,
    };
    let mut messages = Vec::new();
    let mut duplicates = 0;
    // Offset the signal from the detector's FFT boundary; flush the receiver after playback.
    let lead = rate as usize / 10 + (seed as usize % 1024);
    let end = lead + samples.len() + rate as usize / 2;
    for offset in (0..end).step_by(BLOCK) {
        let t = offset.saturating_sub(lead);
        if offset >= lead {
            let absent = match channel {
                Channel::Late | Channel::OriginalBackupStart => t < start,
                Channel::Gap240 => {
                    (rate as usize..rate as usize + rate as usize * 240 / 1000).contains(&t)
                }
                Channel::SplitFixed(i) => {
                    let lost_primary = i * original_part;
                    let lost_backup = original_pass + (i + 1) * original_part;
                    (lost_primary..lost_primary + original_part).contains(&t)
                        || (lost_backup..lost_backup + original_part).contains(&t)
                }
                Channel::SplitLoss => {
                    (part..2 * part).contains(&t)
                        || (pass + 2 * backup_part..pass + 3 * backup_part).contains(&t)
                }
                Channel::MissingBoth => t < part || (pass..pass + backup_part).contains(&t),
                _ => false,
            };
            if absent {
                continue;
            }
        }
        let mut block = Block::at(offset as u64);
        block.len = BLOCK.min(end - offset);
        for (i, v) in block.samples[..block.len].iter_mut().enumerate() {
            let at = offset + i;
            let sample = |delay| {
                at.checked_sub(lead + delay)
                    .and_then(|n| samples.get(n))
                    .copied()
                    .unwrap_or(0.0)
            };
            *v = sample(0);
            if matches!(channel, Channel::EchoNoise) {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (state as f32 / u32::MAX as f32 - 0.5) * 0.008;
                *v = 0.35 * (*v + 0.5 * sample(rate as usize / 192)) + noise;
            }
        }
        rx.block(block);
        for event in reports.try_iter() {
            match event {
                Event::Heard(Report::Message(s) | Report::Backup(s)) => messages.push((
                    s,
                    (offset + BLOCK).saturating_sub(lead) as f64 / f64::from(rate),
                )),
                Event::Heard(Report::DuplicateBackup) => duplicates += 1,
                Event::Error(e) => panic!("{e}"),
                _ => (),
            }
        }
    }
    (messages, duplicates)
}

pub(super) fn fixed_frames(text: &str) -> Vec<Vec<u8>> {
    let mut frames = crate::protocol::part_frames(text, false).unwrap();
    for f in &mut frames {
        // Reproducible trial ID. Recompute the ordinary per-frame CRC.
        f[3..7].copy_from_slice(&0x42a51bc7u32.to_be_bytes());
        let end = f.len() - 4;
        let crc = crc32fast::hash(&f[2..end]);
        f[end..].copy_from_slice(&crc.to_be_bytes());
    }
    frames
}

#[test]
#[ignore = "matched two-tone guard timing sweep, run with --ignored --nocapture"]
fn compare_guard_times() {
    let _replay = TWO_TONE_REPLAY.lock().unwrap();
    let texts = [
        "HELLO".to_owned(),
        "  Café ☕  ".to_owned(),
        "a".repeat(32),
        format!("{}é", "a".repeat(31)),
        "The microphone recovered this longer message in four pieces. Café is open. Meet by the window at midday.".to_owned(),
        "☕".repeat(80),
    ];
    println!("rate\tbytes\tseed\tchannel\tguard_ms\tbackup_guard_ms\tfirst_exact_s\tduplicates");
    for rate in [48_000, 96_000] {
        for text in &texts {
            let frames = fixed_frames(text);
            let baseline = two_tone::render(ULTRASONIC, &frames, rate, false, 250, 250).unwrap();
            let original_part = two_tone::render(ULTRASONIC, &frames[..1], rate, false, 250, 250)
                .unwrap()
                .len();
            let mut baseline_times = std::collections::HashMap::new();
            for (guard, backup_guard) in [
                (250, 250),
                (200, 200),
                (150, 150),
                (80, 80),
                (40, 40),
                (0, 0),
                (200, 250),
                (150, 250),
                (80, 250),
                (40, 250),
                (0, 250),
            ] {
                let wave =
                    two_tone::render(ULTRASONIC, &frames, rate, true, guard, backup_guard).unwrap();
                let part =
                    two_tone::render(ULTRASONIC, &frames[..1], rate, false, guard, backup_guard)
                        .unwrap()
                        .len();
                let backup_part = two_tone::render(
                    ULTRASONIC,
                    &frames[..1],
                    rate,
                    false,
                    backup_guard,
                    backup_guard,
                )
                .unwrap()
                .len();
                if backup_guard == 250 {
                    assert_eq!(&wave[wave.len() / 2..], &baseline);
                }
                let timing = Schedule {
                    part,
                    backup_start: wave.len() / 2,
                    backup_part,
                    original_pass: baseline.len(),
                    original_part,
                };
                for seed in [17, 949] {
                    for channel in [
                        Channel::Clean,
                        Channel::EchoNoise,
                        Channel::Gap240,
                        Channel::Late,
                        Channel::OriginalBackupStart,
                        Channel::SplitLoss,
                        Channel::SplitFixed(1),
                        Channel::MissingBoth,
                    ] {
                        if matches!(channel, Channel::SplitLoss | Channel::SplitFixed(_))
                            && frames.len() < 3
                        {
                            continue;
                        }
                        let (receipts, duplicates) =
                            time_receipt(&wave, rate, channel, &timing, seed);
                        assert!(receipts.len() <= 1 && receipts.iter().all(|(s, _)| s == text));
                        if matches!(channel, Channel::MissingBoth) {
                            assert!(receipts.is_empty());
                        }
                        let first = receipts.first().map(|(_, t)| *t);
                        if (guard, backup_guard) == (250, 250) {
                            baseline_times.insert((seed, channel), first);
                        }
                        if (guard, backup_guard) == (two_tone::primary_guard(text.len()), 250) {
                            let expected = baseline_times[&(seed, channel)];
                            assert_eq!(
                                first.is_some(),
                                expected.is_some(),
                                "{rate} Hz, {channel:?}"
                            );
                            if let (Some(now), Some(before)) = (first, expected) {
                                // Allow for FFT alignment. A new wait for a backup takes seconds.
                                assert!(now <= before + 0.08, "{channel:?}: {before} -> {now}");
                            }
                        }
                        let time = receipts
                            .first()
                            .map_or_else(|| "MISS".into(), |(_, t)| format!("{t:.3}"));
                        println!(
                            "{rate}\t{}\t{seed}\t{channel:?}\t{guard}\t{backup_guard}\t{time}\t{duplicates}",
                            text.len()
                        );
                    }
                }
            }
        }
    }
}

#[test]
#[ignore = "held-out multipart erasures at every boundary"]
fn compare_fixed_erasures() {
    let _replay = TWO_TONE_REPLAY.lock().unwrap();
    for rate in [48_000, 96_000] {
        for text in [
            "a".repeat(33),
            "a".repeat(65),
            "1234567890".repeat(10),
            "é".repeat(65),
            "a".repeat(161),
            "a".repeat(193),
            "☕".repeat(80),
        ] {
            let frames = fixed_frames(&text);
            let base = two_tone::render(ULTRASONIC, &frames, rate, true, 250, 250).unwrap();
            let original_part = two_tone::render(ULTRASONIC, &frames[..1], rate, false, 250, 250)
                .unwrap()
                .len();
            let timing = Schedule {
                part: original_part,
                backup_part: original_part,
                backup_start: base.len() / 2,
                original_part,
                original_pass: base.len() / 2,
            };
            let selected = two_tone::primary_guard(text.len());
            let mut guards = vec![250, selected];
            if text.len() == 100 || text.len() == 240 {
                guards.extend([225, 200, 180, 150]);
                guards.sort_unstable();
                guards.dedup();
            }
            for guard in guards {
                let wave = two_tone::render(ULTRASONIC, &frames, rate, true, guard, 250).unwrap();
                for i in 0..frames.len() - 1 {
                    let (receipts, _) =
                        time_receipt(&wave, rate, Channel::SplitFixed(i), &timing, 637);
                    assert!(receipts.len() <= 1 && receipts.iter().all(|(s, _)| s == &text));
                    if guard == 250 || guard == two_tone::primary_guard(text.len()) {
                        assert_eq!(
                            receipts.len(),
                            1,
                            "{rate} Hz, {} bytes, boundary {i}",
                            text.len()
                        );
                    }
                    println!(
                        "{rate}\t{}\t{i}\t{guard}\t{}",
                        text.len(),
                        receipts
                            .first()
                            .map_or("MISS".into(), |(_, t)| format!("{t:.3}"))
                    );
                }
            }
        }
    }
}

// Keep the two regressions that ruled out uniformly short gaps in the normal suite.
#[test]
fn early_primary_keeps_late_listeners_and_adjacent_part_recovery() {
    let _replay = TWO_TONE_REPLAY.lock().unwrap();
    let rate = 48_000;
    for (text, channel) in [
        ("  Café ☕  ".to_owned(), Channel::OriginalBackupStart),
        ("☕".repeat(80), Channel::SplitFixed(6)),
    ] {
        let frames = fixed_frames(&text);
        let old = two_tone::render(ULTRASONIC, &frames, rate, false, 250, 250).unwrap();
        let old_part = two_tone::render(ULTRASONIC, &frames[..1], rate, false, 250, 250)
            .unwrap()
            .len();
        let wave = two_tone::render(
            ULTRASONIC,
            &frames,
            rate,
            true,
            two_tone::primary_guard(text.len()),
            250,
        )
        .unwrap();
        assert_eq!(&wave[wave.len() / 2..], &old);
        let schedule = Schedule {
            part: old_part,
            backup_part: old_part,
            backup_start: old.len(),
            original_pass: old.len(),
            original_part: old_part,
        };
        let (receipts, _) = time_receipt(&wave, rate, channel, &schedule, 637);
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].0, text);
    }
}
