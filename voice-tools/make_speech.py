"""Reads a public-domain book aloud in a blended Kokoro voice.

  python make_speech.py <name> <kokoro voice>=<share>,<kokoro voice>=<share>
  python make_speech.py woman af_heart=0.5,af_bella=0.5
  python make_speech.py man am_michael=0.5,am_fenrir=0.5

This is the sound a voice is trained from. No real person's recording is used: the voice is a
blend of Kokoro voices, so it is none of them.
"""
import pathlib
import re
import sys
import time

import soundfile as sf
from kokoro_onnx import Kokoro

NAME = sys.argv[1]
MINUTES = 25
BLEND = {voice: float(share) for voice, share in (part.split("=") for part in sys.argv[2].split(","))}

# Everything downloaded or made lives in trial/, which is not in git: Kokoro in trial/kokoro,
# the book in trial/voice-<name>/text, and the speech goes to trial/voice-<name>/speech.
trial = pathlib.Path(__file__).resolve().parents[1] / "trial"
here = trial / f"voice-{NAME}"

book = (here / "text/pg11.txt").read_text(encoding="utf-8")
# Only the story: not Project Gutenberg's own pages, the contents list or the chapter titles.
story = book.split("*** START OF", 1)[1].split("*** END OF", 1)[0]
story = story[story.find("Alice was beginning to get very tired") :]
story = re.sub(r"\[.*?\]", " ", story, flags=re.S).replace("_", "")
paragraphs = [re.sub(r"\s+", " ", p).strip() for p in re.split(r"\n\s*\n", story)]
paragraphs = [p for p in paragraphs if len(p) > 30 and not p.startswith("CHAPTER") and "*" not in p]

# Pieces of a few sentences, short enough for Kokoro to say in one breath.
pieces, piece = [], ""
for paragraph in paragraphs:
    for sentence in re.split(r"(?<=[.!?;:])[\"”’)]*\s+", paragraph):
        if piece and len(piece) + len(sentence) > 280:
            pieces.append(piece)
            piece = ""
        piece = (piece + " " + sentence).strip()
if piece:
    pieces.append(piece)

kokoro = Kokoro(str(trial / "kokoro/kokoro-v1.0.onnx"), str(trial / "kokoro/voices-v1.0.bin"))
voice = sum(kokoro.get_voice_style(name) * share for name, share in BLEND.items())

out = here / "speech"
out.mkdir(exist_ok=True)
seconds, started = 0.0, time.time()
for number, piece in enumerate(pieces):
    file = out / f"{number:04d}.wav"
    if file.exists():
        # Already read in an earlier run.
        info = sf.info(file)
        seconds, rate = seconds + info.duration, info.samplerate
    else:
        sound, rate = kokoro.create(piece, voice=voice, speed=1.0, lang="en-us")
        sf.write(file, sound, rate)
        seconds += len(sound) / rate
    if number % 25 == 0:
        print(f"{number} pieces, {seconds / 60:.1f} minutes of speech, {time.time() - started:.0f} s of work", flush=True)
    if seconds >= MINUTES * 60:
        break
print(f"done: {number + 1} files, {seconds / 60:.1f} minutes at {rate} Hz, in {time.time() - started:.0f} s")
