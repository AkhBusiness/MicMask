"""Turns a voice trained with RVC (the small file from assets/weights) into the ONNX file MicMask reads.

  python export_voice.py <voice.pth> <out.onnx> <folder with the pitch of the training speech>

The last is `logs/<name>/2b-f0nsf` in RVC's folder. From it the script works out the pitch the
voice is at home at, and notes it in the file, so MicMask can move a speaker's pitch there.

The file is made for pieces of 30 frames (0.3 s), which is what the app's live path uses.
"""
import pathlib
import sys

import numpy
import onnx
import torch

# RVC's model code (its version 2.2.231006) is expected in trial/rvc-src.
root = pathlib.Path(__file__).resolve().parents[1] / "trial"
sys.path.insert(0, str(root / "rvc-src"))

# RVC's code marks a few small functions for a compiler that newer PyTorch no longer has.
# They run fine as plain functions.
if not hasattr(torch.jit, "script"):
    torch.jit.script = lambda function: function

from infer.lib.infer_pack import models_onnx  # noqa: E402
from infer.lib.infer_pack.models_onnx import SynthesizerTrnMsNSFsidM  # noqa: E402


def flow_backwards(self, x, x_mask, g=None, reverse=True):
    """In this version of RVC the flow layers hand back (sound, extra), and the ONNX model
    forgets to take the sound out of the pair."""
    for flow in reversed(self.flows):
        result = flow(x, x_mask, g=g, reverse=True)
        x = result[0] if isinstance(result, tuple) else result
    return x


models_onnx.ResidualCouplingBlock.forward = flow_backwards

source, out = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
# weights_only: read numbers only, never run code stored in the file.
saved = torch.load(source, map_location="cpu", weights_only=True)
version = saved.get("version", "v1")
config = list(saved["config"])
config[-3] = saved["weight"]["emb_g.weight"].shape[0]
print("voice:", source.name, "| version", version, "| rate", saved.get("sr"), "| pitch", saved.get("f0"), "|", saved.get("info"))
if version != "v2" or config[-1] != 40000 or saved.get("f0") != 1:
    sys.exit("MicMask's live path expects an RVC v2 voice at 40 kHz with pitch")

net = SynthesizerTrnMsNSFsidM(*config, is_half=False, version=version)
weights = {name: value.float() for name, value in saved["weight"].items()}
missing, unexpected = net.load_state_dict(weights, strict=False)
print("weights the model wanted but the file lacks:", len(missing), missing[:4])
print("weights in the file the model has no place for:", len(unexpected), unexpected[:4])
net.eval()

frames = 30
inputs = (
    torch.rand(1, frames, 768),
    torch.tensor([frames]).long(),
    torch.randint(size=(1, frames), low=5, high=255),
    torch.rand(1, frames),
    torch.LongTensor([0]),
    torch.rand(1, 192, frames),
)
torch.onnx.export(
    net,
    inputs,
    str(out),
    input_names=["phone", "phone_lengths", "pitch", "pitchf", "ds", "rnd"],
    output_names=["audio"],
    opset_version=18,
    external_data=False,
)
# The pitch in the middle of all the moments of the training speech that have a voice.
heard = numpy.concatenate([numpy.load(file) for file in pathlib.Path(sys.argv[3]).glob("*.npy")])
home = float(numpy.median(heard[heard > 0]))
model = onnx.load(str(out))
# PyTorch notes the path of this folder at every step. It does not belong in a file we pass on.
from clean_onnx import forget_folders  # noqa: E402

forget_folders(model)
note = model.metadata_props.add()
note.key, note.value = "micmask.pitch", f"{home:.1f}"
onnx.save(model, str(out))
print("written:", out, round(out.stat().st_size / 1e6, 1), "MB, at home at", round(home), "Hz")
