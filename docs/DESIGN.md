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
**Engine** setting. **Auto** builds both and benchmarks 200 hops at startup, then keeps the one with
the lower p99 latency.

This matters because the model is tiny and strictly sequential (each hop depends on the previous
hop's state), so no batching is possible. Measured on a GTX 1080 / desktop CPU:

| Backend         | mean    | p99     |
|-----------------|---------|---------|
| CPU, 1 thread   | 1.4 ms  | 1.9 ms  |
| DirectML        | 4.5 ms  | 7.2 ms  |
| DirectML, state kept on GPU (IO binding) | 6.2 ms | 9.4 ms |

Per-dispatch overhead dominates on the GPU. It doesn't even save CPU: total process CPU was 13.4% of
one core on the CPU backend and 19.7% on DirectML, since the driver work outweighs the inference it
offloads. So on most machines Auto picks the CPU. GPU stays available for systems where it wins.

### Quality check

On the DeepFilterNet street-noise sample, non-speech segments drop from -27.9 dB to -50.7 dB
(23 dB removed), while speech segments go from -16.1 to -18.4 dB (mostly the removed noise). The
Rust pipeline matches the Python reference implementation to within 3e-5.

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

The mic and the cable run on independent clocks. The render queue (device padding + pending
samples) is held between ~1 and ~3 hops: excess is dropped, and a short silence pad is inserted if
the cable is about to underrun. End-to-end added latency is roughly model lookahead + 1–2 hops.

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
- Suppression strength (mix in attenuated original audio).
- macOS (CoreAudio + an AudioServerPlugIn virtual device) and Linux (PipeWire virtual source).
