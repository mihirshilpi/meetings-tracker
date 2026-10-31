# sherpa-onnx for Meetings Tracker: research note

Researched 2026-10-31 against primary sources (sherpa-onnx `master` C++ sources, the `sherpa-onnx` 2.0.1 crate tarball from crates.io, the Oruk-AI/orukeet repo, and OpenWhispr `main`). Anything not confirmed from a primary source is marked **UNVERIFIED**.

## 0. Headline findings that change DESIGN.md

1. **Orukeet is not a streaming model.** It is an offline (full-context) Parakeet TDT 0.6B v3 derivative. The exporter docs say: "The graph does not convert this full-context model into a causal streaming encoder." It must be run through the **offline** transducer path with `model_type = "nemo_transducer"`, not `OnlineRecognizer`. Live transcript therefore means: Silero VAD (or a fixed chunker) in front of an `OfflineRecognizer`, which is exactly what sherpa-onnx's own Rust example `parakeet_tdt_simulate_streaming_microphone.rs` does, and what OpenWhispr does (15 s segmentation for files, about 1.5 s preview chunks for dictation). Section 3.3 of DESIGN.md ("Orukeet int8 transducer as an online (streaming) recognizer ... Endpointing from sherpa gives natural segment boundaries") needs rewording.
2. **`sherpa-rs` is deprecated.** Its README says "This crate is deprecated. The upstream project sherpa-onnx now provides an official Rust API." Last release 0.6.8 (2025-10-05). Use the official **`sherpa-onnx` crate, 2.0.1 (published 2026-10-27)** instead. It has `OnlineRecognizer` with endpointing, `OfflineRecognizer`, `OfflineSpeakerDiarization`, and `VoiceActivityDetector`, and downloads prebuilt static libs for `osx-arm64` by default (no cmake).
3. If true streaming is wanted later, sherpa-onnx ships **NVIDIA Nemotron streaming transducers** (`nemotron-speech-streaming-en-0.6b`, `nemotron-3.5-asr-streaming-0.6b`, 80/160/560/1120 ms variants, int8) that run through `OnlineRecognizer` with endpointing. OpenWhispr uses these with the online WebSocket server.
4. Current sherpa-onnx is **v2.0.1** (CMakeLists `SHERPA_ONNX_VERSION "2.0.1"`, release 26 Oct 2026). OpenWhispr pins 1.13.8 and the CLI flags below are unchanged between 1.13.x and 2.0.1 as far as the sources show.

---

## 1. `sherpa-onnx-online-websocket-server`

Source: `sherpa-onnx/csrc/online-websocket-server.cc`, `online-websocket-server-impl.{h,cc}`.
https://github.com/k2-fsa/sherpa-onnx/blob/master/sherpa-onnx/csrc/online-websocket-server.cc
https://github.com/k2-fsa/sherpa-onnx/blob/master/sherpa-onnx/csrc/online-websocket-server-impl.cc

### 1.1 Flags

All flags use `--key=value` (the `--key value` form is not supported by `ParseOptions`). Running with no arguments prints usage and exits.

Server-level (`online-websocket-server.cc` and `OnlineWebsocketDecoderConfig::Register`):

| Flag | Default | Meaning |
| --- | --- | --- |
| `--port` | 6006 | listen port (IPv4, `set_reuse_addr(true)`) |
| `--num-io-threads` | 1 | asio thread pool for network I/O |
| `--num-work-threads` | 3 | thread pool for NN compute + decoding |
| `--max-batch-size` | 5 | streams decoded per `DecodeStreams` call |
| `--loop-interval-ms` | 10 | decoder loop tick |
| `--end-tail-padding` | 0.8 | seconds of zeros appended after client sends `Done` |
| `--input-sample-rate` | 16000 | sample rate of client audio; server resamples if it differs from the model |
| `--log-file` | `./log.txt` | appended |

Recognizer-level (pulled in via `OnlineRecognizerConfig::Register`, `OnlineModelConfig::Register`, `OnlineTransducerModelConfig::Register`, `FeatureExtractorConfig::Register`, `EndpointConfig::Register`, `ProviderConfig::Register`):

| Flag | Default | Source |
| --- | --- | --- |
| `--encoder`, `--decoder`, `--joiner` | "" | `online-transducer-model-config.cc` |
| `--tokens` | "" | `online-model-config.cc` |
| `--num-threads` | 1 in C++ (docs page says 2 for the server) | ONNX intra-op threads |
| `--provider` | cpu | "cpu, cuda, coreml, openvino, trt, rknn, qnn" (`provider-config.cc`) |
| `--model-type` | "" | "Valid values are: conformer, lstm, zipformer, zipformer2, wenet_ctc, nemo_ctc. All other values lead to loading the model twice." For the online transducer path the impl is chosen by inspecting the decoder ONNX, not by this flag (see 1.3) |
| `--modeling-unit`, `--bpe-vocab` | "" | only used when hotwords are given |
| `--sample-rate` | 16000 | feature extractor; resampling done internally |
| `--feat-dim` | 80 | must match model |
| `--decoding-method` | greedy_search | `greedy_search` or `modified_beam_search` |
| `--max-active-paths` | 4 | beam for modified_beam_search |
| `--blank-penalty` | 0 | transducer only |
| `--hotwords-file`, `--hotwords-score` | | requires modified_beam_search |
| `--enable-endpoint` | true | "True to enable endpoint detection." |
| `--rule1-min-trailing-silence` | 2.4 | fires on 2.4 s silence, utterance may be empty |
| `--rule1-min-utterance-length` | 0 | |
| `--rule1-must-contain-nonsilence` | false | |
| `--rule2-min-trailing-silence` | 1.2 | fires on 1.2 s silence after speech |
| `--rule2-min-utterance-length` | 0 | |
| `--rule2-must-contain-nonsilence` | true | |
| `--rule3-min-trailing-silence` | 0 | |
| `--rule3-min-utterance-length` | 20 | hard cut at 20 s |
| `--rule3-must-contain-nonsilence` | false | |
| `--reset-encoder` | false | reset encoder state on endpoint after empty segment |
| `--warm-up` | 0 | only `zipformer2` supports warmup; a nonzero value with any other model type **exits the server** (`OnlineWebsocketServer::Run`). OpenWhispr passes `--warm-up=0` explicitly |
| `--debug` | false | |

Rule defaults are from `endpoint.h` (`EndpointConfig() : rule1{false, 2.4, 0}, rule2{true, 1.2, 0}, rule3{false, 0, 20}`); the rule semantics are from `endpoint.cc`:

```cpp
bool ans = (contain_nonsilence || !rule.must_contain_nonsilence) &&
           trailing_silence >= rule.min_trailing_silence &&
           utterance_length >= rule.min_utterance_length;
```
Any of rule1/rule2/rule3 firing is an endpoint.

Example (from the usage string):

```sh
sherpa-onnx-online-websocket-server \
  --port=6006 --num-work-threads=5 \
  --tokens=/path/to/tokens.txt \
  --encoder=/path/to/encoder.onnx --decoder=/path/to/decoder.onnx --joiner=/path/to/joiner.onnx \
  --log-file=./log.txt --max-batch-size=5 --loop-interval-ms=10
```

OpenWhispr's actual invocation for a Nemotron streaming model (`src/helpers/parakeetWsServer.js`):

```
--tokens=<dir>/tokens.txt --encoder=<dir>/encoder.int8.onnx --decoder=<dir>/decoder.int8.onnx --joiner=<dir>/joiner.int8.onnx
--port=<6006..6029> --num-threads=<min(4, 0.75*cpus)> --num-work-threads=2 --loop-interval-ms=2 --end-tail-padding=0.6 --warm-up=0
```
(`--end-tail-padding=0.6` "must cover the model's 560ms chunk".)

### 1.2 Wire protocol (from `OnlineWebsocketServer::OnMessage` and `OnlineWebsocketDecoder::Decode`)

- No TLS (`websocketpp::config::asio_no_tls`), no handshake message; one `OnlineStream` is created per connection on first message.
- **Client -> server, binary frame**: raw **float32 little-endian PCM**, interpreted as `payload.size()/sizeof(float)` samples at `--input-sample-rate` (default 16000). No header. Any frame size; the Python client sends 8000 samples (0.5 s) per frame.
- **Client -> server, text frame**: exactly `Done` means input finished. The server appends `end_tail_padding` seconds of zeros, calls `InputFinished()`. Any other text is ignored.
- **Server -> client, text frames**: a JSON object every time the decode loop produces a result for that stream (every `loop-interval-ms` while `IsReady`), then the literal text **`Done!`** once all samples have been consumed after `Done`.
- JSON produced by `OnlineRecognizerResult::AsJsonString()` (`online-recognizer.cc`), exact field order and names:

```json
{ "text": "hello world", "tokens": ["▁hello", "▁world"], "timestamps": [0.32, 0.80],
  "ys_probs": [...], "lm_probs": [...], "context_scores": [...],
  "segment": 0, "words": [], "num_trailing_blanks": 12, "start_time": 0.00,
  "is_final": false, "is_eof": false}
```
  - `text` string; `tokens` string array; `timestamps` seconds relative to segment start (2 decimals); `segment` int, incremented on each endpoint; `start_time` seconds (2 decimals); `is_final` true when the server detected an endpoint on this result (it then calls `Reset()` on the stream) or when EOF; `is_eof` true only on the last result after `Done`. `words`, `ys_probs`, `lm_probs`, `context_scores`, `num_trailing_blanks` are present but may be empty/zero.
  - Partial results for a segment keep arriving with the same `segment` and growing `text`; a result with `is_final: true` closes that segment.
- A client that just closes the socket without `Done` is dropped from the decoder loop (no final message).

Minimal client logic (mirrors `python-api-examples/online-websocket-client-decode-file.py`):

```python
async with websockets.connect("ws://127.0.0.1:6006") as ws:
    for chunk in float32_chunks:         # np.float32 in [-1,1], 16 kHz mono
        await ws.send(chunk.tobytes())   # binary frame
    await ws.send("Done")                # text frame
    async for msg in ws:
        if msg == "Done!": break
        r = json.loads(msg)              # r["text"], r["segment"], r["is_final"]
```

### 1.3 Which online model types work

`OnlineRecognizerImpl::Create` (`online-recognizer-impl.cc`): when `--encoder` is set it opens the decoder ONNX; if decoder metadata `streaming_model_type == "nemo_parakeet_unified_streaming"` it uses `OnlineRecognizerTransducerNeMoParakeetUnifiedImpl`; else if the decoder has exactly 1 output it uses the Zipformer/k2 `OnlineRecognizerTransducerImpl`; otherwise `OnlineRecognizerTransducerNeMoImpl`. So NeMo streaming (Nemotron, streaming FastConformer) models need no `--model-type`; `--model-type=nemo_transducer` only matters on the online path for the QNN provider.

Nemotron streaming archives (docs: https://k2-fsa.github.io/sherpa/onnx/nemo/nemotron-streaming.html), from `https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/`:
`sherpa-onnx-nemotron-speech-streaming-en-0.6b-{80,160,560,1120}ms-int8-2026-04-25.tar.bz2`, `sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-{80,160,560,1120}ms-int8-2026-06-11.tar.bz2`; each contains `encoder.int8.onnx`, `decoder.int8.onnx`, `joiner.int8.onnx`, `tokens.txt`, `test_wavs/`. About 632 MB (EN) / 650 MB (multilingual) per OpenWhispr's docs. Multilingual takes `--language=auto`.

### 1.4 Offline WebSocket server (used by OpenWhispr for Parakeet/Orukeet)

`sherpa-onnx-offline-websocket-server` (`offline-websocket-server-impl.cc`): extra flags `--max-batch-size`, `--max-utterance-length` (seconds; longer utterances are rejected), `--log-file`, plus the whole `OfflineRecognizerConfig` (`--model-type=nemo_transducer`, `--encoder/--decoder/--joiner/--tokens`, `--num-threads`, `--feat-dim`, ...). Protocol: one binary message `[int32 LE sample_rate][int32 LE num_audio_bytes][float32 LE samples...]` (may be split across frames), server replies with one `AsJsonString()` text frame (`{"text", "timestamps", "tokens", "words", "lang", "emotion", "event", ...}` **UNVERIFIED exact offline field list**), client sends `Done` to close. OpenWhispr sends `Done` after receiving the result.

---

## 2. Offline speaker diarization CLI

Source: `sherpa-onnx/csrc/sherpa-onnx-offline-speaker-diarization.cc`, `offline-speaker-diarization.cc`, `offline-speaker-segmentation-pyannote-model-config.cc`, `speaker-embedding-extractor.cc`, `fast-clustering-config.cc`, `offline-speaker-diarization-result.cc`.
https://github.com/k2-fsa/sherpa-onnx/blob/master/sherpa-onnx/csrc/sherpa-onnx-offline-speaker-diarization.cc

Flags are namespaced with `ParseOptions("segmentation"|"embedding"|"clustering", po)`, so they are dotted:

| Flag | Default | Notes |
| --- | --- | --- |
| `--segmentation.pyannote-model` | "" | path to pyannote `model.onnx` |
| `--segmentation.pyannote-window-shift-ratio` | 0.1 | (0,1]; smaller = more overlap, slower |
| `--segmentation.num-threads`, `--segmentation.debug`, `--segmentation.provider` | 1 / false / cpu | |
| `--embedding.model` | "" | speaker embedding ONNX |
| `--embedding.num-threads`, `--embedding.debug`, `--embedding.provider` | 1 / false / cpu | |
| `--clustering.num-clusters` | -1 | "If greater than 0, then cluster threshold is ignored" |
| `--clustering.cluster-threshold` | 0.5 | "smaller value -> more clusters. larger value -> fewer clusters". Validate fails if `num_clusters < 1 && threshold < 0` |
| `--clustering.compute-confidence` | false | adds `confidence=` to output |
| `--min-duration-on` | 0.3 | segments shorter than this are discarded |
| `--min-duration-off` | 0.5 | gaps between same-speaker segments shorter than this are merged |

There is **no `--wav` flag**: the wave file is the single positional argument (`po.NumArgs() != 1` is an error). Input must be 16 kHz (`sample_rate != sd.SampleRate()` is an error), 16-bit mono WAV.

```sh
sherpa-onnx-offline-speaker-diarization \
  --clustering.cluster-threshold=0.90 \
  --segmentation.pyannote-model=./sherpa-onnx-pyannote-segmentation-3-0/model.onnx \
  --embedding.model=./3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx \
  ./meeting-system.wav
```

Output: config dump + `Started` on stdout, `progress NN.NN%` lines on stderr, then one line per segment on stdout, sorted by start time, formatted by `OfflineSpeakerDiarizationSegment::ToString`:

```
%.3f -- %.3f speaker_%02d                      e.g. "0.000 -- 3.172 speaker_00"
%.3f -- %.3f speaker_%02d confidence=%.3f      (with --clustering.compute-confidence=true)
```
followed on stderr by `Duration : ... s`, `Elapsed seconds: ...`, `Real time factor (RTF): ...`. OpenWhispr parses stdout with `/^(\d+\.?\d*)\s+--\s+(\d+\.?\d*)\s+(speaker_\d+)$/` and calls it with `--clustering.num-clusters=-1 --clustering.cluster-threshold=0.55 --min-duration-on=0.2 --min-duration-off=0.5`.

Models (GitHub release assets, verified from the expanded asset lists):
- Segmentation: `https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-segmentation-models/sherpa-onnx-pyannote-segmentation-3-0.tar.bz2` (6.64 MB; contains `model.onnx` and `model.int8.onnx`). Also `sherpa-onnx-reverb-diarization-v1.tar.bz2` (10.4 MB), `-v2` (242 MB). Test wavs `0-four-speakers-zh.wav`, `1-two-speakers-en.wav`, ...
- Embedding (release tag is misspelled `speaker-recongition-models`): `3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx` (27 MB), `3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx` (28.2 MB, the one OpenWhispr bundles), `3dspeaker_speech_eres2net_base_sv_zh-cn_3dspeaker_16k.onnx` (37.8 MB), `wespeaker_en_voxceleb_CAM++.onnx` (27.9 MB), `nemo_en_titanet_small.onnx` (38.4 MB), etc.

---

## 3. Silero VAD

Flags (`silero-vad-model-config.cc`, `vad-model-config.cc`), used by `sherpa-onnx-vad`, `sherpa-onnx-vad-microphone`, and the `*-with-vad` offline tools:

| Flag | Default | Notes |
| --- | --- | --- |
| `--silero-vad-model` | "" | `silero_vad.onnx` from `.../releases/download/asr-models/silero_vad.onnx` (v4; a `silero_vad_v5.onnx` also exists **UNVERIFIED**) |
| `--silero-vad-threshold` | 0.5 | speech probability threshold |
| `--silero-vad-min-silence-duration` | 0.5 | seconds of silence that ends a segment |
| `--silero-vad-min-speech-duration` | 0.25 | |
| `--silero-vad-max-speech-duration` | 20 (Rust examples set 5.0) | above this the threshold is raised to 0.9 to force a split |
| `--silero-vad-window-size` | 512 | samples per model call; "trained using 512, 1024, 1536 samples for 16000" |
| `--silero-vad-neg-threshold` | -1 | <0 means `threshold - 0.15` (min 0.01) |
| `--vad-sample-rate` | 16000 | |
| `--vad-num-threads`, `--vad-provider`, `--vad-debug` | 1 / cpu / false | |

`sherpa-onnx-vad` takes two positional args: input wav and output wav (speech-only). In the Rust crate, VAD is `VoiceActivityDetector::create(&VadModelConfig, buffer_size_in_seconds)`, then `accept_waveform(&[f32])` in `window_size` chunks, `while !vad.is_empty() { let seg = vad.front(); /* seg.start() sample index, seg.samples() */ vad.pop(); }`, `flush()` at the end. `SpeechSegment.start()` is the sample offset into the stream, which gives `offset_ms = start * 1000 / 16000`.

---

## 4. Rust bindings

### 4.1 `sherpa-rs` (thewh1teagle) — do not use

crates.io: latest **0.6.8**, 2025-10-05 (0.6.7 same day; 0.6.6 was 2025-02-25). README on `main` (https://github.com/thewh1teagle/sherpa-rs): "⚠️ Deprecated. This crate is deprecated. The upstream project sherpa-onnx now provides an official Rust API."
- Features (`crates/sherpa-rs/Cargo.toml`): `default = ["download-binaries", "tts"]`, `download-binaries`, `static`, `sys`, `tts`, `cuda`, `directml`. `sherpa-rs-sys` either downloads a prebuilt sherpa-onnx or builds the vendored C++ with cmake.
- Modules: `audio_tag, diarize, dolphin, embedding_manager, keyword_spot, language_id, moonshine, paraformer, punctuate, sense_voice, silero_vad, speaker_id, ten_vad, transducer, whisper, zipformer`.
- **No online/streaming recognizer with endpointing.** `transducer::TransducerRecognizer` is offline (`transcribe(sample_rate, samples) -> String`), though its `TransducerConfig` has `model_type`, `bpe_vocab`, `modeling_unit`, `blank_penalty`. `zipformer` is also offline. `diarize::Diarize` wraps `OfflineSpeakerDiarization` (`DiarizeConfig { num_clusters, threshold, min_duration_on, min_duration_off, provider, debug }`, `compute(samples, progress) -> Vec<Segment{start,end,speaker}>`). `silero_vad` exists.
- Pinned to a 2025 sherpa-onnx; DESIGN.md's claim that it "builds the C++ lib with cmake" is only true without `download-binaries`.

### 4.2 Official `sherpa-onnx` crate — use this

- crates.io `sherpa-onnx` **2.0.1** (2026-10-27), `sherpa-onnx-sys = "=2.0.1"`, Apache-2.0, repo path `sherpa-onnx/rust/`, docs https://docs.rs/sherpa-onnx, examples in `rust-api-examples/` (https://github.com/k2-fsa/sherpa-onnx/tree/master/rust-api-examples). Version history: 1.13.1 (2026-05-09) ... 1.13.8 (2026-09-11), 2.0.0 (2026-10-23), 2.0.1.
- Features (`Cargo.toml`): `default = ["static"]`, `shared`, `static`. Mutually exclusive. There is **no `download-binaries` feature**: `sherpa-onnx-sys/build.rs` always downloads the matching prebuilt archive from `https://github.com/k2-fsa/sherpa-onnx/releases/download/v{version}/` unless `SHERPA_ONNX_LIB_DIR` (dir with libs) or `SHERPA_ONNX_ARCHIVE_DIR` (dir with the exact archive filename) is set. No cmake, no C++ toolchain beyond the system linker.
  - macOS arm64 static: `sherpa-onnx-v2.0.1-osx-arm64-static-lib.tar.bz2` (19.9 MB); shared: `sherpa-onnx-v2.0.1-osx-arm64-shared-lib.tar.bz2` (8.33 MB). Static link list: `sherpa-onnx-c-api, sherpa-onnx-core, kaldi-decoder-core, sherpa-onnx-kaldifst-core, sherpa-onnx-fstfar, sherpa-onnx-fst, kaldi-native-fbank-core, kissfft-float, onnxruntime, ssentencepiece_core, utf8proc`. For shared builds it adds `-Wl,-rpath,@loader_path` and copies dylibs next to the binary. iOS uses an xcframework. Static linking on macOS means a Tauri sidecar is unnecessary: the Rust app links the recognizer directly.
  - Upstream CMake sets `CMAKE_OSX_DEPLOYMENT_TARGET "10.14"` by default; the actual minimum of the prebuilt 2.0.1 osx-arm64 archive is **UNVERIFIED** (OpenWhispr gates its bundled 1.13.8 runtime at macOS 15.5+ because of onnxruntime signing issues, see `download-sherpa-onnx.js`).
- Public API (from the crate's `src/`): `OnlineRecognizer`, `OnlineRecognizerConfig`, `OnlineModelConfig`, `OnlineTransducerModelConfig`, `OnlineStream`, `RecognizerResult`; `OfflineRecognizer`, `OfflineRecognizerConfig`, `OfflineModelConfig`, `OfflineTransducerModelConfig`, `OfflineStream`, `OfflineRecognizerResult`; `OfflineSpeakerDiarization{,Config,Result,Segment}`, `OfflineSpeakerSegmentationModelConfig`, `OfflineSpeakerSegmentationPyannoteModelConfig`, `SpeakerEmbeddingExtractorConfig`, `FastClusteringConfig`; `VoiceActivityDetector`, `VadModelConfig`, `SileroVadModelConfig`, `SpeechSegment`, `CircularBuffer`; `SpeakerEmbeddingExtractor`, `SpeakerEmbeddingManager`; `Wave`, `LinearResampler`, `OfflinePunctuation`, `OnlinePunctuation`, plus TTS/KWS/denoiser types. Functions `version()`, `onnxruntime_version()`.

`OnlineRecognizerConfig` (safe layer) fields: `feat_config: sys::FeatureConfig { sample_rate: 16000, feature_dim: 80 }`, `model_config: OnlineModelConfig { transducer, paraformer, zipformer2_ctc, nemo_ctc, t_one_ctc, tokens, num_threads, provider, debug, model_type, modeling_unit, bpe_vocab, tokens_buf }`, `decoding_method: Option<String>`, `max_active_paths`, `enable_endpoint: bool` (default **false**), `rule1_min_trailing_silence`, `rule2_min_trailing_silence`, `rule3_min_utterance_length` (Rust defaults are 0.0, which the C API maps to the C++ defaults 2.4 / 1.2 / 20 via `SHERPA_ONNX_OR(x, default)` in `c-api.cc`; set them explicitly anyway), `hotwords_file/score`, `ctc_fst_decoder_config`, `rule_fsts`, `rule_fars`, `blank_penalty`, `hr`. Note: `must_contain_nonsilence` and `min_utterance_length` for rules 1/2 are **not exposed** through the C API/Rust crate; only the three values above are.

```rust
use sherpa_onnx::{OnlineRecognizer, OnlineRecognizerConfig};

let mut cfg = OnlineRecognizerConfig::default();
cfg.model_config.transducer.encoder = Some(dir.join("encoder.int8.onnx").display().to_string());
cfg.model_config.transducer.decoder = Some(dir.join("decoder.int8.onnx").display().to_string());
cfg.model_config.transducer.joiner  = Some(dir.join("joiner.int8.onnx").display().to_string());
cfg.model_config.tokens = Some(dir.join("tokens.txt").display().to_string());
cfg.model_config.num_threads = 2;
cfg.model_config.provider = Some("cpu".into());
cfg.decoding_method = Some("greedy_search".into());
cfg.enable_endpoint = true;
cfg.rule1_min_trailing_silence = 2.4;
cfg.rule2_min_trailing_silence = 1.2;
cfg.rule3_min_utterance_length = 20.0;

let rec = OnlineRecognizer::create(&cfg).expect("create");
let stream = rec.create_stream();                  // one per audio source
stream.accept_waveform(16000, &chunk_f32);          // any chunk size
while rec.is_ready(&stream) {
    rec.decode(&stream);
    if let Some(r) = rec.get_result(&stream) {      // RecognizerResult { text, tokens, timestamps, segment, start_time, is_final }
        // partial for current segment
    }
    if rec.is_endpoint(&stream) { /* commit segment */ rec.reset(&stream); }
}
// at end: stream.accept_waveform(16000, &vec![0.0; 16000*3/10]); stream.input_finished(); drain with is_ready/decode
```
(`get_result` parses the same `AsJsonString()` JSON as the WebSocket server; `RecognizerResult` only deserialises `text, tokens, timestamps, segment, start_time, is_final`.)

Offline (Orukeet / Parakeet TDT), from `rust-api-examples/examples/parakeet_tdt_simulate_streaming_microphone.rs`:

```rust
let mut cfg = OfflineRecognizerConfig::default();      // feat 16000/80, max_active_paths 4
cfg.model_config.transducer.encoder = Some(enc); cfg.model_config.transducer.decoder = Some(dec);
cfg.model_config.transducer.joiner = Some(joi); cfg.model_config.tokens = Some(tok);
cfg.model_config.model_type = Some("nemo_transducer".into());   // skips the double-load probe
cfg.model_config.num_threads = 4;
let rec = OfflineRecognizer::create(&cfg).unwrap();
// per VAD segment:
let s = rec.create_stream(); s.accept_waveform(16000, seg.samples()); rec.decode(&s);
let r = s.get_result();   // OfflineRecognizerResult { text, tokens, timestamps, lang, ... }
```
`feature_dim` does not need to be set for NeMo models: `OfflineRecognizerTransducerNeMoImpl::PostInit()` overwrites `feat_config.feature_dim` with the encoder's metadata (`model_->FeatureDim()`) and sets `nemo_normalize_type` from `normalize_type`.

Diarization (from `rust-api-examples/examples/offline_speaker_diarization.rs`):

```rust
let config = OfflineSpeakerDiarizationConfig {
    segmentation: OfflineSpeakerSegmentationModelConfig {
        pyannote: OfflineSpeakerSegmentationPyannoteModelConfig { model: Some(pyannote_onnx), window_shift_ratio: 0.1 },
        ..Default::default() },
    embedding: SpeakerEmbeddingExtractorConfig { model: Some(campplus_onnx), ..Default::default() },
    clustering: FastClusteringConfig { num_clusters: -1, threshold: 0.6, compute_confidence: false },
    min_duration_on: 0.3, min_duration_off: 0.5,
};
let sd = OfflineSpeakerDiarization::create(&config).unwrap();
assert_eq!(sd.sample_rate(), 16000);
let result = sd.process(&samples_f32).unwrap();         // blocking; no progress callback in the safe API
for s in result.sort_by_start_time() { /* s.start, s.end (seconds), s.speaker (i32), s.confidence */ }
```

---

## 5. Orukeet model

Sources: https://github.com/Oruk-AI/orukeet (README, `export/onnx/README.md`, `integrations/openwhispr/README.md`, `NOTICE.md`, `evidence/speed20260910/package-manifest.json`), https://huggingface.co/oruk/orukeet, OpenWhispr `src/models/modelRegistryData.json` and `src/helpers/parakeetModelInfo.js`.

- **What it is**: Parakeet TDT 0.6B v3 (24-layer FastConformer encoder, token-and-duration transducer with durations `[0,1,2,3,4]`, 8,192 BPE tokens + blank, 128-bin mel features, 8x subsampling) retrained with 12,288 frozen Gabor depthwise kernels. 25 European languages. Weights CC BY-SA 4.0 (NOTICE.md), base NVIDIA weights CC BY 4.0. **Offline / full-context**: "Real-time applications continue to use their existing VAD and chunking path. The graph does not convert this full-context model into a causal streaming encoder."
- **Archive**: `https://huggingface.co/oruk/orukeet/resolve/55a984d46f68323301837194ce647c702f55facc/onnx/sherpa-onnx-orukeet-v0.1.0-int8.tar.bz2`, 486,807,585 bytes, SHA-256 `f9191f30178cc9122ce2f023bf9fefafc822028307b0efa4caff645ba3fe8d0a`, extracts to `sherpa-onnx-orukeet-v0.1.0-int8/` (671,619,800 bytes):

| File | Bytes | SHA-256 |
| --- | --- | --- |
| `encoder.int8.onnx` | 653,182,378 | `7b55f2a5...9405487` |
| `decoder.int8.onnx` | 11,845,332 | `c185c2af...9bf4cfca` |
| `joiner.int8.onnx` | 6,355,335 | `1a7e90ab...a5f63cdd3` |
| `tokens.txt` | 93,939 | |
| `bpe.vocab` | 117,408 | |
| `LICENSE-WEIGHTS`, `NOTICE.md` | | |

  The local copy in `~/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/` should match these sizes; verify with `shasum -a 256`. (DESIGN.md says "~670 MB" which matches the extracted size.)
- **sherpa-onnx settings** (`export/onnx/README.md`): "Use the ordinary sherpa offline transducer loader with `model_type="nemo_transducer"`, `sample_rate=16000`, and `feature_dim=128`. The encoder metadata supplies `normalize_type=per_feature`. sherpa-onnx 1.13.4 selects TDT decoding when the encoder metadata URL contains `tdt`". OpenWhispr's registry entry: `"runtime": "offline", "sherpaModelType": "nemo_transducer"`, and its server launch adds `--model-type=nemo_transducer` only for offline transducer models. The decoder is an LSTM using ORT's `DynamicQuantizeLSTM` contrib op; the encoder int8 uses `com.microsoft.DynamicQuantizeMatMul`. Both are CPU ops; `--provider=coreml` is **UNVERIFIED** to work and OpenWhispr runs `cpu` with 4 intra-op threads.
- `bpe.vocab` is only consumed by sherpa-onnx when hotwords are used (`--bpe-vocab` + `--modeling-unit=bpe`), per `online-model-config.cc` / `offline-model-config.cc` help text. Not needed for plain decoding.
- CLI equivalent:

```sh
sherpa-onnx-offline --model-type=nemo_transducer --num-threads=4 \
  --encoder=$M/encoder.int8.onnx --decoder=$M/decoder.int8.onnx --joiner=$M/joiner.int8.onnx \
  --tokens=$M/tokens.txt segment.wav
```
- Minimum sherpa-onnx: Oruk pins 1.13.4 (reproduced with 1.13.8); the 2.0.1 Rust example for Parakeet TDT uses the same config, so 2.0.1 should load it (**UNVERIFIED by running**).

---

## 6. Recommended `mt-transcribe` shape

1. `sherpa-onnx = "2.0.1"` (default `static`). First `cargo build` downloads `sherpa-onnx-v2.0.1-osx-arm64-static-lib.tar.bz2`; for offline/CI builds pre-place it and set `SHERPA_ONNX_ARCHIVE_DIR`.
2. Per audio source: `VoiceActivityDetector` (silero, `window_size 512`, `min_silence_duration 0.5`, `max_speech_duration 15`) -> each `SpeechSegment` -> `OfflineRecognizer` (Orukeet, `model_type nemo_transducer`). Segment `offset_ms = seg.start() / 16`. For a live partial preview, decode the VAD's in-progress buffer every ~1.5 s like OpenWhispr does, then replace with the final segment result.
3. Optional streaming engine behind the `Engine` trait: `OnlineRecognizer` with a Nemotron 560 ms int8 model, `enable_endpoint = true`, rules 2.4/1.2/20; `is_endpoint` -> commit segment -> `reset`.
4. End of meeting: `OfflineSpeakerDiarization` over the kept 16 kHz system-audio buffer (pyannote 3.0 + `3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx`, `threshold` about 0.5–0.9, or `num_clusters` from the AX participant count), then assign each transcript segment the speaker with the largest overlap.
5. A WebSocket sidecar (`sherpa-onnx-online-websocket-server`) is only needed if the recognizer must live out of process; the protocol in section 1.2 is simple enough to implement in a few dozen lines if that path is chosen.

## Sources

- sherpa-onnx sources (master): `online-websocket-server.cc`, `online-websocket-server-impl.{h,cc}`, `offline-websocket-server-impl.cc`, `online-recognizer.{h,cc}`, `online-recognizer-impl.cc`, `online-model-config.cc`, `online-transducer-model-config.cc`, `offline-model-config.cc`, `offline-recognizer-impl.cc`, `offline-recognizer-transducer-nemo-impl.h`, `endpoint.cc`, `features.cc`, `provider-config.cc`, `sherpa-onnx-offline-speaker-diarization.cc`, `offline-speaker-diarization.cc`, `offline-speaker-segmentation-pyannote-model-config.cc`, `fast-clustering-config.cc`, `offline-speaker-diarization-result.cc`, `silero-vad-model-config.cc`, `vad-model-config.cc`, `CMakeLists.txt` — https://github.com/k2-fsa/sherpa-onnx/tree/master/sherpa-onnx/csrc
- Python client: https://github.com/k2-fsa/sherpa-onnx/blob/master/python-api-examples/online-websocket-client-decode-file.py
- WebSocket docs: https://k2-fsa.github.io/sherpa/onnx/websocket/online-websocket.html
- Nemotron streaming docs: https://k2-fsa.github.io/sherpa/onnx/nemo/nemotron-streaming.html
- Rust API docs: https://k2-fsa.github.io/sherpa/onnx/rust-api/index.html, https://docs.rs/sherpa-onnx, crate tarballs `sherpa-onnx-2.0.1.crate` and `sherpa-onnx-sys-2.0.1.crate` from static.crates.io
- Rust examples: https://github.com/k2-fsa/sherpa-onnx/tree/master/rust-api-examples (`streaming_zipformer.rs`, `nemo_parakeet.rs`, `parakeet_tdt_simulate_streaming_microphone.rs`, `offline_speaker_diarization.rs`, `silero_vad_remove_silence.rs`)
- Releases: https://github.com/k2-fsa/sherpa-onnx/releases/tag/v2.0.1, .../tag/speaker-segmentation-models, .../tag/speaker-recongition-models, .../tag/asr-models
- sherpa-rs: https://github.com/thewh1teagle/sherpa-rs (README, `crates/sherpa-rs/Cargo.toml`, `src/lib.rs`, `src/transducer.rs`, `src/diarize.rs`), https://crates.io/crates/sherpa-rs
- Orukeet: https://github.com/Oruk-AI/orukeet (README.md, NOTICE.md, export/onnx/README.md, integrations/openwhispr/README.md, integrations/openwhispr/MODEL_CARD.md, evidence/speed20260910/package-manifest.json), https://huggingface.co/oruk/orukeet, https://oruk.ai/guides/orukeet-local-transcription
- OpenWhispr (main, package.json version 1.11.0): https://github.com/OpenWhispr/openwhispr — `src/helpers/parakeetWsServer.js`, `src/helpers/parakeetModelInfo.js`, `src/helpers/diarization.js`, `src/models/modelRegistryData.json`, `scripts/download-sherpa-onnx.js`; PR https://github.com/OpenWhispr/openwhispr/pull/2085; blog https://openwhispr.com/blog/local-streaming-speech-to-text; docs https://docs.openwhispr.com/guides/local-models
