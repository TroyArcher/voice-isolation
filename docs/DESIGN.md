# Design

## Goal

A local, low-overhead replacement for NVIDIA RTX Voice / Krisp: a virtual microphone that carries
only your voice, with a minimal UI and none of the side effects on the rest of the system's audio.

## Architecture

```
 physical mic ──WASAPI capture (event-driven, 48 kHz mono f32, autoconvert)──┐
                                                                              │  audio thread
                                       DeepFilterNet3 streaming, 512-sample hops (10.7 ms)
                                                                              │  (MMCSS "Pro Audio")
 VB-CABLE "Speakers" ◄──WASAPI render (polled, drift-controlled queue)─────────┘
        │
        └──► "CABLE Output" shows up as a microphone in Discord / Zoom / Teams / OBS
```

One real-time thread does everything, clocked by the capture device's event: drain the capture
buffer, denoise each complete hop, and top up the cable's render buffer. There are no cross-thread
queues on the audio path; the UI only reads atomics (levels, inference time) and a status mutex.

### Virtual microphone

Windows only exposes new microphones through kernel-mode audio drivers, which must be
attestation-signed with an EV certificate to load without test-signing mode. v1 therefore writes into
[VB-CABLE](https://vb-audio.com/Cable/) (free, signed). The app finds it by name and refuses to use
it as an input, so there is no feedback loop. A first-party driver (based on Microsoft's SysVAD
sample) is the natural follow-up once there's a signing certificate.

### Model

[DeepFilterNet3](https://github.com/Rikorose/DeepFilterNet) via a fully streaming ONNX export
([torchDF](https://github.com/grazder/DeepFilterNet/tree/torchDF_main/torchDF)): the STFT, ERB
features, encoder/decoders and deep-filter stages are in one graph, and all recurrent state is passed
in and out explicitly. Full-band 48 kHz, ~2M parameters, embedded in the binary.

### GPU vs CPU

Inference runs through ONNX Runtime with DirectML (any DX12 GPU) or the CPU, chosen with the
**Engine** setting. **Auto** benchmarks the CPU first and keeps it if its p99 is under 40% of the
10.7 ms budget. Only otherwise does it load DirectML, benchmark it too, and keep the faster one.
Most machines never load the GPU runtime.

This matters because the model is tiny and strictly sequential (each hop depends on the previous
hop's state), so no batching is possible. Measured on a GTX 1080 / desktop CPU:

| Backend         | mean    | p99     |
|-----------------|---------|---------|
| CPU, 1 thread   | 1.4 ms  | 1.9 ms  |
| DirectML        | 4.5 ms  | 7.2 ms  |
| DirectML, state kept on GPU (IO binding) | 6.2 ms | 9.4 ms |

Per-dispatch overhead dominates on the GPU. It doesn't even save CPU: total process CPU was 13.4% of
one core on the CPU backend and 19.7% on DirectML, since the driver work outweighs the inference it
offloads. RTX Voice can use the GPU profitably because it runs a larger model on TensorRT with tensor
cores. Parallelism doesn't help a causal stream, since each frame needs the previous frame's state
and the audio arrives in real time. TensorRT/CUDA graphs were considered and rejected: they're
NVIDIA-only, need a runtime of over 1 GB, are dropping Pascal support, and can't win much on a graph
this small.

Denormal floats are flushed to zero (ORT option plus FTZ/DAZ on the audio thread) so that decaying
recurrent state during long silences can't cause CPU spikes.

### Model graph changes

`models/deepfilternet3_streaming.onnx` is the torchDF export with two edits, both verified with
`scripts/eval.py`:

1. Its inverse real FFT was a dense 513×2×1024 `Einsum`: 1M multiply-adds and 4 MB of weights
   streamed from RAM on every hop. It was replaced with an ONNX `DFT` on the conjugate-symmetric
   spectrum. The output is identical (within 3e-5), inference is 1.22x faster, and the model shrank
   from 12.9 MB to 8.7 MB.
2. DeepFilterNet's post-filter (β = 0.02, as in libDF) was spliced in before synthesis. It removes
   2.8 dB more noise on average (1.9x less residual energy), with SI-SDR and clean-speech passthrough
   unchanged. It costs about 0.1 ms per hop.

### Optimization log

| Metric                                  | v0.1.0   | now      |
|-----------------------------------------|----------|----------|
| Inference RTF (120 s file, 1 thread)    | 0.104    | 0.095    |
| Live CPU (one core)                     | 13.4%    | 12.6%    |
| Private memory, started in tray         | 108 MB   | 26 MB    |
| Mean noise removed (eval suite)         | 28.6 dB  | 31.4 dB  |
| Clean-speech SI-SDR (speaker A)         | 40.5 dB  | 40.5 dB  |
| Drift corrections                       | 512-sample cuts | 1-sample stretches, no gaps in 60 s |
| Release zip                             | 27.7 MB  | 26.4 MB  |

Tried and rejected: libDF/tract (RTF 0.113, slower), graph optimization levels and onnxsim (no
change), `MatMul` in place of the `Einsum` (no change, still memory-bound), post-filter β = 0.05
(slightly hurts speech), and a direct-to-float capture path (no measurable CPU change).

The UI is created only while its window is open. When started in the tray (autostart), no GL context
exists. After the window has been opened once, the NVIDIA GL driver keeps about 70 MB cached.

### Quality check

`scripts/eval.py` mixes clean speech (2 speakers) with ESC-50 noise clips at 0 and 10 dB SNR. It runs
them through the real engine (`--process`) and reports SI-SDR plus the noise removed on
noise-only input:

| Noise                          | Removed  | SI-SDR at 0 dB SNR, in → out |
|--------------------------------|----------|-----------------------------|
| keyboard / mouse / door knock  | 19–47 dB | 0 → 10–15 dB                |
| birds / dog / vacuum           | 24–71 dB | 0 → 7–20 dB                 |
| crying baby / laughing         | 3–8 dB   | 0 → 4–8 dB                  |
| (clean speech, no noise)       |          | 40.5 dB (essentially unmodified) |

Human vocal sounds largely pass, because the model is trained to keep voices. Only speaker-specific
conditioning can fix that (see Future). The Rust pipeline matches the Python reference
implementation to within 3e-5.

### Not ducking other audio

RTX Voice and Krisp are frequently blamed for "my game/music suddenly got quiet". That's Windows'
communications ducking: when it detects a communications stream it lowers everything else by
80% by default. This app:

- opens both streams with `AudioCategory_Other`, never `Communications`;
- opts both sessions out of ducking (`IAudioSessionControl2::SetDuckingPreference`);
- never touches any output device other than the cable;
- offers a checkbox that sets Windows' *Communications → Do nothing* (`UserDuckingPreference=3`),
  which also stops ducking triggered by call apps themselves.

### Clock drift

The mic and the cable run on independent clocks. A smoothed measure of the render queue (device
padding + pending samples) is held between 1.75 and 2.75 hops. The floor is set by capture delivering
480-sample packets while the model needs 512-sample hops, so consecutive hops can arrive 20 ms apart.
Drift is corrected one sample per callback by resampling a 2 ms window (96 → 95 or 97 samples), an
inaudible micro time-stretch that can track up to ~2000 ppm. Hard drops and silence pads remain only
as emergency fallbacks. In a 60 s bypass recording with no noise processing, nothing was dropped or
padded.

### Strength and leveling

A `mix` input was added to the graph. It blends the time-aligned noisy spectrum back into the
enhanced one before synthesis, which caps the maximum reduction (6–40 dB, unlimited at 100%) without
comb filtering. mix = 0 is bit-identical to the original graph, and mix = 1 reproduces the input
exactly (32 ms delay). After the model, an AGC levels speech to about -20 dBFS RMS (+18 dB max,
-6 dB min). It only adapts while speech is present and holds its gain in silence, with a soft
limiter above -1 dBFS.

### Device handling

- Only one instance runs (named mutex). A second launch shows the existing window.
- With "System default" selected, the default mic is polled every 2 s and the stream follows changes.
- One elevated step at setup renames the cable's mic to "Voice Isolation" and its playback side to
  "Voice Isolation Feed - do not select", and disables VB-CABLE's unused 16-channel output
  (`IPolicyConfig`). Endpoint descriptions must be written as `VT_LPWSTR`; `VT_BSTR` corrupts the
  endpoint.
- If the cable's feed becomes the default playback device, the previous speakers are restored.
- If the default is itself a virtual mic (VB-CABLE, RTX Voice, NVIDIA Broadcast, Krisp), the first
  physical non-webcam mic is used instead, which prevents silence and feedback loops through the cable.

### UI

egui (glow backend) window plus a tray icon. Closing the window hides it to the tray, where it
uses no rendering resources. Controls: on/off, microphone, engine, start with Windows, the ducking
fix, and in/out level meters. The on/off toggle bypasses the model without restarting streams.
Settings live in `%APPDATA%\VoiceIsolation\config.json`.

## Layout

| File            | Purpose                                             |
|-----------------|-----------------------------------------------------|
| `src/engine.rs` | ONNX Runtime session, state handling, backend choice |
| `src/audio.rs`  | WASAPI devices and the real-time loop               |
| `src/config.rs` | Settings file, autostart and ducking registry keys  |
| `src/ui.rs`     | Window, tray icon                                   |

## Future

- First-party signed virtual mic driver (removes the VB-CABLE dependency).
- Optional denoising of incoming audio (speakers).
- **Voice profiles**: enroll a short recording and condition on a speaker embedding (target-speaker
  extraction) to drop other voices, kids and TV. Opt-in only, because it conflicts with several
  people sharing one mic.
- **Echo cancellation** before the model, using a speaker loopback as reference. Deferred because call
  apps already run AEC on the virtual mic, and Windows' built-in AEC requires the Communications
  category, which triggers ducking.
- macOS (CoreAudio + an AudioServerPlugIn virtual device) and Linux (PipeWire virtual source).
