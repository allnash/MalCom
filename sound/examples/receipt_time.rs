//! Measure Fast two-tone Send-to-receipt latency on the default physical devices.
use malcom_sound::{Event, Listener, Report, SoundMode, send_in_mode};
use std::time::{Duration, Instant};

fn main() -> Result<(), String> {
    let mut messages = std::env::args().skip(1).peekable();
    let mode = if messages.next_if(|arg| arg == "--audible").is_some() {
        SoundMode::Audible
    } else {
        SoundMode::TwoTone
    };
    let backup = messages.next_if(|arg| arg == "--no-backup").is_none();
    messages.next_if(|arg| arg == "--");
    if messages.peek().is_none() {
        return Err("Usage: receipt_time [--audible] [--no-backup] [--] <message>...".into());
    }
    let rx = Listener::default().start_in_mode(None, mode)?;
    let ready_by = Instant::now() + Duration::from_secs(8);
    loop {
        match rx
            .events
            .recv_timeout(ready_by.saturating_duration_since(Instant::now()))
        {
            Ok(Event::Heard(Report::Ready)) => break,
            Ok(Event::Error(e) | Event::RestartInput(e)) => return Err(e),
            Ok(_) => (),
            Err(e) => return Err(format!("Waiting for microphone: {e}")),
        }
    }
    eprintln!(
        "Listening on {} at {} Hz; mode={mode:?}, backup={backup}",
        rx.device, rx.rate
    );
    println!(
        "bytes\tfirst_exact_s\texact_entries\twrong_entries\tduplicate_frames\tinput_gaps\tplayback_s"
    );
    let mut passed = true;
    for text in messages {
        let started = Instant::now();
        let unix_start = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64();
        eprintln!("Send start {unix_start:.3} (PID {})", std::process::id());
        let tx = send_in_mode(None, &text, backup, mode)?;
        eprintln!("Sending on {} at {} Hz", tx.device, tx.rate);
        let playback = mode.send_seconds(text.len(), backup);
        // Keep listening through playback and device buffering, even after a receipt.
        let deadline = started + Duration::from_secs_f32(playback + 1.5);
        let mut first_exact = None;
        let (mut exact, mut wrong, mut duplicates, mut gaps) = (0, 0, 0, 0);
        while let Ok(event) = rx
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            match event {
                Event::Heard(Report::Message(s) | Report::Backup(s)) if s == text => {
                    first_exact.get_or_insert_with(|| started.elapsed().as_secs_f64());
                    exact += 1;
                }
                Event::Heard(Report::Message(s) | Report::Backup(s)) => {
                    eprintln!(
                        "Unexpected receiver entry at {:.3} s: {s:?}",
                        started.elapsed().as_secs_f64()
                    );
                    wrong += 1;
                }
                Event::Heard(Report::DuplicateBackup) => duplicates += 1,
                Event::InputGap => gaps += 1,
                Event::Error(e) | Event::RestartInput(e) => return Err(e),
                _ => (),
            }
        }
        for event in tx.events.try_iter() {
            if let Event::Error(e) = event {
                return Err(e);
            }
        }
        if let Some(peak) = rx.trace.points().into_iter().map(|p| p[1]).reduce(f64::max) {
            eprintln!("Recent microphone peak {peak:.1} dBFS");
        }
        let first = first_exact.map_or_else(|| "MISS".into(), |s| format!("{s:.3}"));
        println!(
            "{}\t{first}\t{exact}\t{wrong}\t{duplicates}\t{gaps}\t{playback:.3}",
            text.len()
        );
        passed &= exact == 1 && wrong == 0;
    }
    if passed {
        Ok(())
    } else {
        Err("Some sends did not yield one exact receipt.".into())
    }
}
