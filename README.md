# Voice Isolation

Real-time AI noise removal for your microphone on Windows. A lightweight, open replacement for
NVIDIA RTX Voice and Krisp that shows up as a normal microphone in any app.

- **Studio-grade suppression:** [DeepFilterNet3](https://github.com/Rikorose/DeepFilterNet), full-band 48 kHz
- **Light:** ~12% of one CPU core, ~26 MB of memory in the tray, or GPU via DirectML (auto-selected)
- **No side effects:** never lowers your game or music volume, and never touches your speakers
- **Minimal:** one small window, lives in the tray

## Install

1. Download **`VoiceIsolation-win-Setup.exe`** from the [latest release](../../releases/latest) and run it.
   (Until releases are code-signed, Windows may say "Windows protected your PC": click
   **More info → Run anyway**.)
2. On first launch the app installs [VB-CABLE](https://vb-audio.com/Cable/), the free virtual
   audio driver it outputs through, and renames its microphone to "Voice Isolation". Approve the
   admin prompt and click **Install Driver**. Restart if Windows asks.
3. In Discord, Zoom, Teams, OBS etc., set the microphone to **Voice Isolation (VB-Audio Virtual Cable)**.

It starts with Windows and updates itself: new versions download in the background, install
the next time it starts, or right away via the "Update" button. Uninstall it from Windows
Settings → Apps.

Closing the window keeps it running in the tray. Right-click the tray icon to toggle or quit.

The **Strength** slider trades a little background noise for more natural word endings, and
speech is automatically leveled to a consistent volume. VB-CABLE's playback side is renamed
"Voice Isolation Feed - do not select". If it ever becomes your default speakers, the app switches
back automatically.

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

## Release

`scripts/release.ps1` builds, packages with [Velopack](https://velopack.io) (installer, delta
updates, VC++ runtime bootstrap) and publishes the version in `Cargo.toml` to GitHub Releases.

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
