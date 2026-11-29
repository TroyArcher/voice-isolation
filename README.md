# Voice Isolation

Real-time AI noise removal for your microphone on Windows. A lightweight, open replacement for
NVIDIA RTX Voice and Krisp that shows up as a normal microphone in any app.

- **Studio-grade suppression:** [DeepFilterNet3](https://github.com/Rikorose/DeepFilterNet), full-band 48 kHz
- **Light:** ~1.5 ms of one CPU core per 10.7 ms of audio, or GPU via DirectML (auto-selected)
- **No side effects:** never lowers your game or music volume, and never touches your speakers
- **Minimal:** one small window, lives in the tray

## Setup

1. Install [VB-CABLE](https://vb-audio.com/Cable/) (free) and reboot if asked.
2. Download `voice-isolation.zip` from [Releases](../../releases), unzip and run `voice-isolation.exe`.
3. Pick your microphone in the app.
4. In Discord, Zoom, Teams, OBS etc., set the microphone to **CABLE Output (VB-Audio Virtual Cable)**.

Closing the window keeps it running in the tray. Right-click the tray icon to toggle or quit.

## Build

```
cargo build --release
```

This needs Rust and the MSVC toolchain. ONNX Runtime is linked statically, and `DirectML.dll` is
copied next to the exe and must be shipped with it.

## How it works

See [docs/DESIGN.md](docs/DESIGN.md).

## License

MIT. The bundled model is DeepFilterNet3 (MIT/Apache-2.0, © Hendrik Schröter), see
[models/README.md](models/README.md).
