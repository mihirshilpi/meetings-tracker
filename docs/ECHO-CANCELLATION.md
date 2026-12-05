# Echo cancellation on laptop speakers

Roadmap item 5. Branch `echo-cancellation`.

## Problem

On laptop speakers the microphone hears the remote side of the call. The mic stream is transcribed as "Me", so
remote speech appeared twice: once from system audio under the right speaker, once under "Me".

## What happens now

1. **The echo is removed from the mic audio before transcription.** `mt_capture::echo::EchoCanceller` runs WebRTC's
   AEC3 with the system-audio tap as the reference and the microphone as the capture. It lives inside the app (crate
   `sonora`, a pure Rust port of WebRTC audio processing, BSD-3-Clause): no extra helper process, no C++ build.
2. **Text fallback (already in the app since 2026-11-17, unchanged).** After processing, "Me" lines that repeat
   the remote side are moved from `transcript.jsonl` to `transcript.echo.jsonl` (`mt_transcribe::merge::mic_echo_lines`,
   `set_aside_mic_echo` in `recording/processing.rs`). It now only has to catch what the canceller lets through.

## Design

```
tap helper ──► tap pump ──► Pcm(System) ─────────────────────────► pipeline
                   │ copy (reference)
                   ▼
mic ──► mic pump ──► echo stage (EchoCanceller) ──► Pcm(Mic), cleaned ──► pipeline
```

- The session stamps every chunk on the meeting clock. The canceller aligns the two streams by sample position, so
  arrival order and chunk sizes do not matter. Holes in the reference read as silence.
- AEC3 only cancels echo that arrives after its reference, and at zero or negative delay it does nothing (measured:
  3 dB instead of 40 dB). The two capture paths have different latencies, so the mic is held back 150 ms
  (`ECHO_LOOKAHEAD_MS`) and paired with reference audio that far ahead of it. AEC3 then sees "true delay + 150 ms"
  and finds the exact figure itself; it copes with up to roughly 450 ms.
- A mic chunk waits for its reference at most 500 ms. If system audio is not running at all (no permission, tap
  down for over a second) the mic is not held.
- Each mic chunk keeps its meeting offset and length; it is only delivered about 150 ms later. Levels, activity
  detection and `mic.wav` (when audio is kept) get the cleaned microphone.
- Cost: about 0.5 % of one core.

## When it runs

`EchoCancellation::Auto` (the default): on, unless the default output device is known to be headphones. The device
is read from CoreAudio at the start and every 2 s (`mt_capture::output_route`):

| Output device | Route | Cancellation |
|---|---|---|
| Built-in speakers, HDMI / DisplayPort / Thunderbolt display, AirPlay | Speakers | on |
| Built-in headphone jack, Bluetooth | Headphones | off |
| USB, virtual, aggregate, anything else | Unknown | on |

Unknown stays on because AEC3 leaves a mic without echo alone (tested: under 3 dB change), while a missed speaker
brings the duplicate transcript back. There is no setting in the UI. `MT_ECHO_CANCELLATION=off|on|auto` in the
app's environment overrides the mode for troubleshooting. The onboarding mic test always runs without it.

## Verified, and not

Verified in tests on Linux (`cargo test -p mt-capture -p mt-transcribe -p app`):

- Simulated speaker-to-mic echo (direct path plus reflections) at 0, 60 and 250 ms delay: echo reduced by more than
  25 dB (about 40 dB in practice), including when the reference arrives 300 ms after the mic.
- My own voice during double talk stays within 6 dB; a mic with no echo stays within 3 dB.
- The capture session's existing end-to-end tests pass with cancellation on.
- The output-device code type-checks for `aarch64-apple-darwin`.

Not verified: a real call on the Mac. Things to look at on the first one:

- The log line `echo cancellation mode=… route=… enabled=…` at the start of the recording, and
  `echo stage ended stats=…` at the end (`timed_out_samples` should be near zero).
- Whether "Me" still repeats remote speech, and how many lines land in `transcript.echo.jsonl` compared with
  earlier speaker calls.
- Known gap: Teams can be set to play on a device that is not the system default. The route check looks at the
  system default only.

## Done when

A call on speakers yields no "Me" segment whose text matches a remote segment within 2 seconds (roadmap wording).
A useful measure on the Mac: the "mic echo: N microphone segments ..." note in `meeting.json` should drop to near
zero on speaker calls, because the echo no longer reaches the transcriber.
