"""Writes the list of training pieces and the settings file for RVC, the way its web page does
when Train is pressed. Run from the RVC bundle's folder, with its own Python.

  runtime\\python.exe <this file> <name of the voice>
"""
import os
import random
import shutil
import sys

name = sys.argv[1]
here = os.getcwd().replace("\\", "/")
voice = f"{here}/logs/{name}"

def stems(folder):
    return {file.split(".")[0] for file in os.listdir(f"{voice}/{folder}")}

# Only the pieces that made it through every preparation step.
pieces = stems("0_gt_wavs") & stems("3_feature768") & stems("2a_f0") & stems("2b-f0nsf")
lines = [
    f"{voice}/0_gt_wavs/{p}.wav|{voice}/3_feature768/{p}.npy|{voice}/2a_f0/{p}.wav.npy|{voice}/2b-f0nsf/{p}.wav.npy|0"
    for p in pieces
]
# RVC adds two pieces of silence, so the voice also learns to be quiet.
mute = f"{here}/logs/mute"
lines += [
    f"{mute}/0_gt_wavs/mute40k.wav|{mute}/3_feature768/mute.npy|{mute}/2a_f0/mute.wav.npy|{mute}/2b-f0nsf/mute.wav.npy|0"
] * 2
random.shuffle(lines)
with open(f"{voice}/filelist.txt", "w") as file:
    file.write("\n".join(lines))
shutil.copyfile(f"{here}/configs/v1/40k.json", f"{voice}/config.json")
print(len(pieces), "pieces listed for", name)
