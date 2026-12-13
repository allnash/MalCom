# Improving one-way sound broadcasts

**Decision.** Measure what a silent listener misses at the intended distance, then choose the smallest change that recovers those misses. One speaker sends a fixed broadcast. Each listener independently verifies the original UTF-8 bytes and displays the message once. The sender needs no microphone, listener count or reply. Start with audible two-tone, backup enabled, and the existing 1–240-byte message limit.

## 1. Establish what fails

Use one sender and two microphone-only laptops listening to the same sends. If only one receiver is available, use it to diagnose reception and reserve the two-listener claim for a simultaneous run. Record the exact builds or binary hashes, devices, sample rates, band, volume, orientation and distances. Pin a baseline that includes the receiver changes actually under test. Use the same receiver build for subsequent schedule comparisons.

1. At the intended positions, let both listeners reach **Ready**, record five seconds of quiet, then send five short greetings and three copies of the 105-byte fixture, as separate sends. Give each send a trial number on the worksheet. Use the same text for both halves of any later comparison. Keep the listener speakers silent. Include one no-send window. A failure gets one close-range control with the same equipment.
2. Record one row per sender trial and listener: exact text entries, unexpected entries, verified parts, damaged frames, input gaps, in-band level during quiet and transmission, and the time reference used. A repeat suppressed by Scope is a good outcome. A second history entry is a duplicate. Preserve each laptop's log separately. The normal log omits the text; compare exact text in history or with the receive-only probe.
3. For the long control below, start the probe on each receiver and broadcast the quoted text once from Scope after both print **Ready**. Allow the entire backup and parity tail to finish. The 65-second window includes roughly 45 seconds of audible playback and time to start the send. The probe's receipt time starts when it arms. For a field latency comparison use a recorded acoustic onset or aligned sender and receiver clocks; otherwise report counts and leave field latency unmeasured.

```sh
cargo run --locked --release --manifest-path sound/Cargo.toml --example receipt_time -- --audible --listen-only 65 "The microphone recovered this longer message in four pieces. Café is open. Meet by the window at midday."
```

| What the receiver records | Next decision |
|---|---|
| Both listeners receive everything | Keep the current schedule for this use. Repeat at a position or time where misses actually occur before investing in a change. |
| A receiver gets no verified packets, including for a greeting | Compare its quiet and send levels, gaps and close-range control. A level rise alone can be noise. Check the selected devices, band and frame detection. Try a second preset at the same position if needed. Seek an exact short receipt before testing packet repair there. |
| A receiver gets some parts and misses the complete text repeatedly | Capture the packet pattern on a repeat of that setup and take it to step 2. Investigate a short-message miss separately from a multipart miss. |

The stock probe reports counts. For the packet-pattern trial, add a local diagnostic trace of validated part or repair indices, message ID and receiver-relative timestamps before duplicate suppression. Save the sender's slot schedule. Match the observations by time, marking ambiguous slots unknown. Keep capture gaps in the trial record. This gives the evidence needed to tell one long fade from several separated losses. [Sound diagnostics and controls](../sound/README.md#investigate-a-missed-sound-message-on-the-receiving-computer)

## 2. Compare three schedules before changing the app

On the recorded 105-byte fixture the current audible backup and the coded candidate each recovered **35/35** possible single runs of one through five erased slots, and **0/10** single runs of six through nine. When exactly four slots were erased in arbitrary positions, the current backup recovered **96/126** patterns and the candidate **126/126**. The thirty additional recoveries all involved separated losses. These are packet-model results. The distribution of losses at the intended listeners remains open. [Fixture and coding calculation](SOUND-SPEED.md#one-way-broadcast-recovery)

Compare the existing repeats plus XOR, a reordered repeat pass using those same frames, and the coded backup. For the 105-byte case reorder only the three full-size backup frames so even the short slot stays fixed. Choose the repeat order using the first set of traces, then freeze it. Keep the original first pass, the nine slot lengths, playback level, guard times and total generated sample count equal. The candidate uses three independent repair packets in the full-size backup slots and keeps the short repeat and XOR tail. Short messages retain their spaced repeat.

Start with the four-part fixture in a test renderer. Generate its original frames once and reuse them, including their message ID, for all three schedules. Start each replay with fresh receiver state. Live broadcasts retain a fresh ID per send. Replay the same timed losses through Scope's actual generated audio and microphone decoder. Include clean sends, late starts at each slot boundary, a single blackout, separated losses, measured microphone gaps and silence. Exact bytes, one display per send and independent delivery of a second intentional send are required. Check rendered sample counts and first-pass samples directly. Pick the simplest schedule that recovers the observed misses on independent traces with no clean or late-listener regression. If none does, return to the receiver evidence.

## 3. Test the winner in the room

Compare the winning schedule with today's backup in the normal Send and Listen workflow. Use the same binaries and devices, and vary only the schedule. Run six paired 105-byte sends, three pairs in each order, in a shuffled order prepared beforehand. Repeat six fresh pairs in a second session at a representative placement set aside before tuning. Both silent receivers hear every send. These 24 broadcasts take about 18 minutes of playback, plus setup and scoring. Keep naturally occurring results separate from deliberately muted packets.

The primary outcome is **both listeners displaying the exact text once by the end of playback plus two seconds**, with listeners observed through the full trial for duplicates. Use aligned timing for this deadline. If that is unavailable, use the same fixed receiver window and report that endpoint explicitly for every pair. Record each receiver's result, pairs won only by each schedule, ties and first-receipt times where measurable. Count one outcome per broadcast; a shared fade can affect both receivers.

**Proposed pilot decision.** Continue with an opt-in candidate if it gains at least one joint success over baseline in each six-pair session, neither listener's overall success count falls, and there are zero wrong or duplicate entries. The clean control must still deliver on the first pass and the candidate must fit the measured baseline airtime. Ties, inconsistent gains or gains confined to induced damage leave the current default in place. This is a small engineering pilot. A wider rollout needs replication on another device pair at an intended placement.

## 4. Preserve compatibility when expanding

Before offering a new coded format, reserve distinct repair indices and specify how each part count maps to its repair rows. The four-part coefficients in the experiment apply to four parts. For `k = 2..8`, use disjoint data columns `0..k-1` and repair rows `k..2k-1`; the normalized row `k` yields the existing XOR packet. Verify matrix rank for each supported count and actually reconstruct representative UTF-8 messages at each part boundary through 240 bytes. Test short final parts, out-of-order and repeated rows, bad frame and whole-message checksums, reconnects, and two successive sends of identical text.

Replay current senders into new receivers and candidate senders into older receivers, including a cold start at the backup. Older receivers can read the original first pass but lose some backup coverage when repeats become new repair packets. Keep the current backup selectable and the default for mixed or unknown listeners. Record each hardware outcome in the project status with the actual band, builds and placement. [Receiver assembly](../sound/src/parts.rs) · [Hardware status](STATUS.md)

**Field handoff for the weak-signal build.** Use the `e929134` Mac or Windows ZIP from `ui/target/apps/e929134/` on each machine. For the distance complaint, first replay five short `Río` sends in the mode and at the position that previously missed, keeping the original backup setting. If this was Classic, that run checks the updated Classic receiver. For the multipart baseline, select Audible two-tone, enable backup, and follow step 1. If the original test already used Audible with backup, count its five greetings toward that step. Save **Copy sound diagnostics** on the affected receiver immediately after a miss. Record mode, distance, short messages received out of five, long messages received out of three, and any partial counts. [Weak-signal measurements and build checks](STATUS.md#verified-on-one-macbook-pro)

**Checkpoint.** The packet comparison and an independent plan audit are complete. The weak-signal build is packaged for field testing. The immediate next evidence is a simultaneous baseline at the actual listening positions. Field performance of the coded schedule is unmeasured.
