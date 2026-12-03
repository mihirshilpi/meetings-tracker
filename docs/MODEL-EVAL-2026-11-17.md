# Parakeet TDT 0.6b v3 against the current model (2026-11-17)

Question: can the app use https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3 and will it run well on this Mac?

## Short answer

It runs well, and the app already uses it in all but name. The current model, Orukeet v0.1.0, is by its own
NOTICE an adaptation of NVIDIA Parakeet TDT 0.6B v3 (same size, same token file, same sherpa-onnx offline
transducer path). Stock v3 measured slightly slower and no more accurate here, so the default stays Orukeet.

## Machine

Apple M4 Pro, 14 cores (10 performance, 4 efficiency), 24 GB memory.

## What was run

`sherpa-onnx-ws` (the offline server the app ships) with the app's own flags (`--model-type=nemo_transducer
--num-threads=3 --num-work-threads=3 --max-batch-size=2`), int8 models, audio sent in chunks of at most 14 s as
the app does. Audio: two clips made with the macOS `say` voices (97 s, one US and one British voice) scripted
with names, numbers, money, dates and product words, plus the 4 s real-voice English sample from the model
package. No meeting audio exists to test on (Keep audio is off). Synthetic speech is easier than a real call,
so treat quality as a comparison between the two models, not as an accuracy figure.

| | Orukeet v0.1.0 (current) | Parakeet TDT 0.6b v3 (sherpa-onnx int8) |
|---|---|---|
| Speed (compute time / audio time) | 0.021 (about 47x real time) | 0.026 (about 38x real time) |
| Slowest chunk | 0.022 | 0.028 |
| Server memory after the run | 1.61 GB | 1.79 GB |
| On disk | 671 MB | 670 MB (487 MB download) |
| Licence | CC BY-SA 4.0 (derived from v3) | CC BY 4.0 |

Both are far inside real time; two streams (mic and others) need under 6% of one stream's budget.

Quality, same script, errors only:

- Both: "Mihir Shilpi" wrong ("Midheir Shilpi" / "Midir Shilke"), "Suhrud" as "Seward", "riskspan" as
  "riskspin", "Kubernetes" and "PostgreSQL" misspelled, "Siobhan" and "Xavier" misspelled, "Rajesh Venkataraman"
  run together.
- Orukeet only: "Priya" as "Kriya", "OAuth" as "Ooth", dropped "Mac" in "Freddie Mac", wrote "twelve point seven
  billion dollars" in words.
- v3 only: "$18,450.75" came out as "$1,450.75" (a wrong amount), "1,284" without the comma, "2:45 PM" as
  "2.45 pm", several sentences joined with commas and stray capitals ("Ships", "Upgrades").

Neither is clearly better: Orukeet punctuates and formats numbers better and is about 20% faster; v3 got two
more proper nouns right and lost a digit in an amount. Unusual names are wrong in both, which no swap between
these two fixes.

## Decision

Default unchanged (Orukeet). No model setting was added, since the two are the same network family with no
measurable gain to choose between. The unpacked v3 model is left in
`~/Library/Application Support/MeetingsTracker/models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/` for later
tests; the app does not load it.

Also seen: at every launch the app first tries the streaming server with this model, which fails ("'window_size'
does not exist in the metadata", it is not a streaming model) and then falls back to the offline server. That
works but costs a failed start and a warning in the log each time.
