# Voice Isolation

**A free, open-source alternative to NVIDIA RTX Voice for Windows.** Voice Isolation removes
background noise from your microphone in real time (keyboard clatter, fans, dogs, birds, vacuum
cleaners) and shows up as a normal microphone in Discord, Zoom, Teams, OBS and any other app.
It works on any PC: no NVIDIA card, RTX card or GPU required.

Created by [Troy Archer](https://github.com/TroyArcher).

![Voice Isolation window](assets/screenshot.png)

## Why this exists

NVIDIA RTX Voice was a 2020 beta. NVIDIA has since moved its noise removal into
[NVIDIA Broadcast](https://www.nvidia.com/en-us/geforce/broadcasting/broadcast-app/), which only
runs on RTX graphics cards, and RTX Voice no longer receives updates. Its known problems, such as
other apps getting quieter during calls and heavy GPU use on GTX cards, will not be fixed.

Voice Isolation is an open-source replacement. Anyone can fix bugs, add features and publish
updates, and installed copies update themselves automatically.

## Features

- **High-quality noise removal.** Built on [DeepFilterNet3](https://github.com/Rikorose/DeepFilterNet),
  a full-band 48 kHz speech enhancement model. Your voice passes through essentially unchanged.
- **Runs on anything.** Uses about 12% of one CPU core, or the GPU through DirectML (NVIDIA, AMD
  or Intel). It picks the faster option automatically.
- **No side effects.** It never lowers the volume of your games or music, and never touches your
  speakers.
- **Consistent volume.** Speech is leveled automatically, so you don't sound quieter than you
  did before.
- **Adjustable.** A Strength slider trades a little background noise for more natural word
  endings.
- **Out of the way.** It starts with Windows, lives in the system tray, uses about 26 MB of memory
  and updates itself.
- **Private.** All processing happens on your PC. Audio never leaves your machine.

## Install

1. Download **`VoiceIsolation-win-Setup.exe`** from the [latest release](../../releases/latest)
   and run it. Releases are not code-signed yet, so Windows may show "Windows protected your PC".
   Click **More info → Run anyway**.
2. On first launch, Voice Isolation sets up [VB-CABLE](https://vb-audio.com/Cable/), the free
   virtual audio driver it uses to create its microphone. Approve the administrator prompt and
   click **Install Driver**. Restart if Windows asks you to.
3. In Discord, Zoom, Teams or OBS, select **Voice Isolation (VB-Audio Virtual Cable)** as your
   microphone.

Then open Voice Isolation from the tray and pick the microphone you actually talk into.

**Tips**
- In Discord, set Noise Suppression to *None* to avoid processing your voice twice. Keep Echo
  Cancellation on if you use speakers instead of headphones.
- Lower the Strength slider to about 80% if the ends of your sentences sound clipped.
- VB-CABLE also adds an output device named "Voice Isolation Feed - do not select". The app writes
  to it internally. If it is ever set as your speakers, Voice Isolation switches them back.

To uninstall, use Windows Settings → Apps → Voice Isolation.

## What it removes

Measured with [`scripts/eval.py`](scripts/eval.py) on real recordings, mixing speech with noise
at 0 and 10 dB signal-to-noise ratio:

| Sound                                   | Reduction |
|-----------------------------------------|-----------|
| Keyboard, mouse clicks, door knocks     | 19–47 dB  |
| Birds, dogs, vacuum cleaners, fans      | 24–71 dB  |
| Crying baby, laughter                   | 3–8 dB    |

Like every general-purpose voice model, including RTX Voice and Krisp, it keeps sounds made by
human voices, such as a crying child or a TV in the background. Speaker-specific voice profiles
are planned to address this.

## FAQ

**What can I use instead of NVIDIA RTX Voice?**
Voice Isolation. It is free, open source, and works on any Windows PC, including those with GTX,
AMD or Intel graphics or no dedicated GPU at all.

**Is this an alternative to NVIDIA Broadcast or Krisp?**
For microphone noise removal, yes. NVIDIA Broadcast requires an RTX graphics card, and Krisp is a
commercial service that needs an account. Voice Isolation is free, needs no account and runs
entirely on your PC.

**Does it work with Discord, Zoom, Teams, OBS and games?**
Yes. It appears as a regular microphone, so any app that lets you choose a microphone can use it.

**Does it need an NVIDIA or RTX graphics card?**
No. It runs on the CPU by default and can use any DirectX 12 GPU.

**Why do my other sounds get quieter during calls?**
That is a Windows setting that RTX Voice and some call apps trigger. Voice Isolation never
triggers it, and its "Never lower other apps' volume during calls" option turns it off entirely.

## How it works

Audio from your microphone is processed in 10.7 ms frames by DeepFilterNet3 (running on ONNX
Runtime), leveled, and written to VB-CABLE, whose output appears to other apps as the
"Voice Isolation" microphone. The full design, measurements and optimization log are in
[docs/DESIGN.md](docs/DESIGN.md).

## Building from source

Requires Rust and the MSVC toolchain.

```
cargo build --release
```

`DirectML.dll` is copied next to the executable and must ship with it. To denoise a 48 kHz mono
WAV file, run `voice-isolation.exe --process in.wav out.wav`. To package and publish a release,
see [`scripts/release.ps1`](scripts/release.ps1). It uses [Velopack](https://velopack.io) for the
installer and automatic updates.

Contributions are welcome. Open an issue or a pull request.

## Credits

- **Voice Isolation** by [Troy Archer](https://github.com/TroyArcher).
- **DeepFilterNet** by Hendrik Schröter et al. (MIT / Apache-2.0). The streaming ONNX export is
  from [torchDF](https://github.com/grazder/DeepFilterNet/tree/torchDF_main/torchDF). See
  [models/README.md](models/README.md).
- **VB-CABLE** by [VB-Audio Software](https://vb-audio.com/Cable/), downloaded from VB-Audio at
  install time. It is donationware, so please consider supporting them.
- **Velopack** for installation and updates.

## License

[MIT](LICENSE) © 2026 Troy Archer
