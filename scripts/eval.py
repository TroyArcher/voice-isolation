"""Measures voice preservation and noise removal with real recordings.

pip install numpy scipy soundfile
python scripts/eval.py target/release/voice-isolation.exe
"""

import subprocess
import sys
import tempfile
import urllib.request
from math import gcd
from pathlib import Path

import numpy as np
import soundfile as sf
from scipy.signal import resample_poly

SR = 48000
CACHE = Path(__file__).parent / ".eval-cache"
SPEECH = {
    "speaker A": "https://github.com/Rikorose/DeepFilterNet/raw/main/assets/clean_freesound_33711.wav",
    "speaker B": "https://download.pytorch.org/torchaudio/tutorial-assets/Lab41-SRI-VOiCES-src-sp0307-ch127535-sg0042.wav",
}
ESC50 = "https://github.com/karolpiczak/ESC-50/raw/master/audio/"
NOISE = {
    "keyboard": "1-137-A-32.wav",
    "mouse clicks": "1-118206-A-31.wav",
    "crying baby": "1-187207-A-20.wav",
    "laughing": "1-1791-A-26.wav",
    "birds": "1-100038-A-14.wav",
    "dog": "1-100032-A-0.wav",
    "door knock": "1-101336-A-30.wav",
    "vacuum": "1-100210-A-36.wav",
}
SNRS = [0, 10]


def load(url):
    CACHE.mkdir(exist_ok=True)
    path = CACHE / url.rsplit("/", 1)[1]
    if not path.exists():
        req = urllib.request.Request(url, headers={"User-Agent": "voice-isolation-eval"})
        path.write_bytes(urllib.request.urlopen(req).read())
    x, sr = sf.read(path, dtype="float32", always_2d=True)
    x = x.mean(1)
    g = gcd(sr, SR)
    return resample_poly(x, SR // g, sr // g).astype(np.float32) if sr != SR else x


def run(exe, x):
    with tempfile.TemporaryDirectory() as d:
        i, o = Path(d) / "in.wav", Path(d) / "out.wav"
        sf.write(i, x, SR, subtype="FLOAT")
        subprocess.run([exe, "--process", str(i), str(o)], check=True)
        return sf.read(o, dtype="float32")[0]


def align(ref, y):
    n = len(ref)
    c = np.fft.irfft(np.fft.rfft(y, 2 * n) * np.conj(np.fft.rfft(ref, 2 * n)))
    lag = int(np.argmax(c[:4800]))
    return y[lag:], ref[: n - lag]


def si_sdr(ref, est):
    a = np.dot(est, ref) / np.dot(ref, ref)
    t = a * ref
    return 10 * np.log10(np.sum(t**2) / np.sum((est - t) ** 2))


def db(x):
    return 10 * np.log10(np.mean(x**2) + 1e-12)


def main(exe):
    for name, url in SPEECH.items():
        s = load(url)
        s = 0.1 * s / np.sqrt(np.mean(s**2))
        y, r = align(s, run(exe, s))
        print(f"\n{name}: clean speech passthrough SI-SDR {si_sdr(r, y):.1f} dB  (higher = less modified)")
        print(f"  {'noise':<14}{'SNR':>5}{'in SI-SDR':>11}{'out SI-SDR':>12}{'noise removed':>15}")
        for nname, file in NOISE.items():
            n = load(ESC50 + file)
            n = np.resize(n, len(s))
            for snr in SNRS:
                k = np.sqrt(np.mean(s**2) / np.mean(n**2) / 10 ** (snr / 10))
                mix = s + k * n
                y, r = align(s, run(exe, mix))
                ny = run(exe, (k * n).astype(np.float32))
                print(f"  {nname:<14}{snr:>5}{si_sdr(s, mix):>11.1f}{si_sdr(r, y):>12.1f}"
                      f"{db(k * n) - db(ny):>13.1f} dB")


if __name__ == "__main__":
    main(str(Path(sys.argv[1]).resolve()))
