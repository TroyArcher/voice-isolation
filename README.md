# Voice Isolation

Real-time AI noise removal for your microphone on Windows. A lightweight, open replacement for
NVIDIA RTX Voice and Krisp that shows up as a normal microphone in any app.

- **Studio-grade suppression:** [DeepFilterNet3](https://github.com/Rikorose/DeepFilterNet), full-band 48 kHz
- **Light:** ~12% of one CPU core, ~26 MB of memory in the tray, or GPU via DirectML (auto-selected)
- **No side effects:** never lowers your game or music volume, and never touches your speakers
- **Minimal:** one small window, lives in the tray

## Setup

1. Install [VB-CABLE](https://vb-audio.com/Cable/) (free) and reboot if asked.
2. Download `voice-isolation.zip` from [Releases](../../releases), unzip and run `voice-isolation.exe`.
3. Pick your microphone in the app.
4. In Discord, Zoom, Teams, OBS etc., set the microphone to **CABLE Output (VB-Audio Virtual Cable)**.

Closing the window keeps it running in the tray. Right-click the tray icon to toggle or quit.

In Discord, turn off its own noise suppression (Krisp) to avoid double processing, and keep Echo
Cancellation on if you use speakers.

## What it removes

Measured with `scripts/eval.py` (real recordings, speech + noise at 0 and 10 dB SNR):

| Sound                                   | Removed      |
|-----------------------------------------|--------------|
| Keyboard, mouse clicks, door knocks     | 19–47 dB     |
| Birds, dogs, vacuum / fans              | 24–71 dB     |
| Crying baby, laughing                   | 3–8 dB       |

Clean speech passes through essentially unchanged (40 dB SI-SDR). Like every general-purpose
voice model, it keeps *human* sounds such as screaming kids or a TV voice, because those are
voices too. Speaker-specific profiles are the planned fix for that (see the design doc).

## Build

```
cargo build --release
```

This needs Rust and the MSVC toolchain. ONNX Runtime is linked statically, and `DirectML.dll` is
copied next to the exe and must be shipped with it.

Evaluate with `python scripts/eval.py target/release/voice-isolation.exe`, or denoise a
48 kHz mono file with `voice-isolation.exe --process in.wav out.wav`.

## How it works

See [docs/DESIGN.md](docs/DESIGN.md).

## License

MIT. The bundled model is DeepFilterNet3 (MIT/Apache-2.0, © Hendrik Schröter), see
[models/README.md](models/README.md).
