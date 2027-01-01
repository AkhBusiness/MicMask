"""Asks a simple question of a converted recording: whose voice colour does it have, the
speaker's or the trained voice's?

  python whose_voice.py <converted.wav> <speaker.wav> <folder of the trained voice's speech>

The colour of a voice is how its loudness is spread from deep to bright tones, averaged over
many seconds. It does not depend on the words or much on the pitch. 0 means identical.
"""
import pathlib
import sys

import numpy as np
import soundfile as sf
from scipy.signal import resample_poly, stft


def colour(sound, rate):
    if sound.ndim > 1:
        sound = sound.mean(axis=1)
    sound = resample_poly(sound, 16000, rate)
    _, _, tones = stft(sound, fs=16000, nperseg=1024, noverlap=768)
    power = np.abs(tones) ** 2
    loud = power.sum(axis=0)
    power = power[:, loud > 0.05 * loud.max()]  # only where someone speaks
    # 24 bands, narrow for deep tones and wide for bright ones, from 150 Hz to 7 kHz.
    edges = np.geomspace(150, 7000, 25) / 8000 * 512
    bands = np.array([power[int(a) : int(b) + 1].mean() for a, b in zip(edges[:-1], edges[1:])])
    decibels = 10 * np.log10(bands + 1e-12)
    return decibels - decibels.mean()


def read(path):
    sound, rate = sf.read(path)
    return colour(sound, rate)


converted, speaker = read(sys.argv[1]), read(sys.argv[2])
files = sorted(pathlib.Path(sys.argv[3]).glob("*.wav"))[:20]
trained = np.mean([read(f) for f in files], axis=0)

to_trained = float(np.sqrt(np.mean((converted - trained) ** 2)))
to_speaker = float(np.sqrt(np.mean((converted - speaker) ** 2)))
between = float(np.sqrt(np.mean((speaker - trained) ** 2)))
print(f"{pathlib.Path(sys.argv[1]).name}: {to_trained:.1f} dB from the trained voice, {to_speaker:.1f} dB from the speaker")
print(f"  (the speaker and the trained voice are {between:.1f} dB apart)")
