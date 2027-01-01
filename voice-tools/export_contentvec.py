"""Makes contentvec.onnx, the model that hears what is said, from RVC's own hubert_base.pt.

  runtime\\python.exe export_contentvec.py <hubert_base.pt> <contentvec.onnx> [speech.wav]

Run it with the Python of RVC's training bundle, which has fairseq. hubert_base.pt is in the
bundle under assets\\hubert. It is ContentVec (MIT), passed on by RVC (MIT).

The result takes exactly 1.105 s of sound at 16 kHz (17680 samples, MicMask's window) and gives
55 steps of 768 numbers: the 12th layer, which RVC's version 2 voices are trained on. A fixed
length is what makes it fast on the graphics card.

With a speech file at 16 kHz it also checks the result against the original, window by window.
"""
import sys

import fairseq
import numpy as np
import torch

WINDOW = 17680


class Hears(torch.nn.Module):
    def __init__(self, model, normalize):
        super().__init__()
        self.model = model
        self.normalize = normalize

    def forward(self, audio):
        if self.normalize:
            audio = torch.nn.functional.layer_norm(audio, audio.shape)
        # RVC passes a mask that hides nothing. None does the same with less to compute.
        return self.model.extract_features(source=audio, padding_mask=None, output_layer=12)[0]


def pad_to_multiple(x, multiple, dim=-1, value=0):
    """fairseq's own, with the length as a plain number: while the model is being written
    down, fairseq gets it as a tensor and stumbles. The length is fixed here anyway."""
    if x is None:
        return None, 0
    size = int(x.size(dim))
    remainder = -size % multiple
    if remainder == 0:
        return x, 0
    offset = (0,) * (-1 - dim) * 2
    return torch.nn.functional.pad(x, (*offset, 0, remainder), value=value), remainder


def attention(query, key, value, attn_mask=None, dropout_p=0.0, is_causal=False):
    """PyTorch's attention in plain steps. PyTorch 2.0 cannot write its own one down."""
    scores = query @ key.transpose(-2, -1) / query.size(-1) ** 0.5
    if attn_mask is not None:
        scores = scores.masked_fill(~attn_mask, float("-inf")) if attn_mask.dtype == torch.bool else scores + attn_mask
    return torch.softmax(scores, dim=-1) @ value


def main():
    import fairseq.models.wav2vec.wav2vec2 as wav2vec2

    wav2vec2.pad_to_multiple = pad_to_multiple
    plain = torch.nn.functional.scaled_dot_product_attention
    source, out = sys.argv[1], sys.argv[2]
    models, cfg, _ = fairseq.checkpoint_utils.load_model_ensemble_and_task([source], suffix="")
    model = models[0].eval()
    hears = Hears(model, bool(cfg.task.normalize)).eval()
    print("normalize:", bool(cfg.task.normalize))

    sound = torch.randn(1, WINDOW) * 0.05
    with torch.no_grad():
        steps = hears(sound)
        masked = model.extract_features(
            source=sound, padding_mask=torch.zeros(1, WINDOW, dtype=torch.bool), output_layer=12
        )[0]
    print("answer:", tuple(steps.shape), "| without and with RVC's mask differ by", float((steps - masked).abs().max()))

    torch.nn.functional.scaled_dot_product_attention = attention
    with torch.no_grad():
        print("plain attention differs by", float((hears(sound) - steps).abs().max()))
    torch.onnx.export(
        hears, sound, out, input_names=["audio"], output_names=["unit12"], opset_version=17, do_constant_folding=True
    )
    torch.nn.functional.scaled_dot_product_attention = plain
    import onnx

    made = onnx.load(out)
    made.producer_name = "MicMask voice-tools"
    made.doc_string = "ContentVec (MIT), from RVC's hubert_base.pt, layer 12, for 17680 samples at 16 kHz"
    onnx.save(made, out)
    import os

    print("written:", out, round(os.path.getsize(out) / 1e6, 1), "MB")

    if len(sys.argv) > 3:
        import onnxruntime
        import soundfile

        speech, rate = soundfile.read(sys.argv[3], dtype="float32")
        assert rate == 16000 and speech.ndim == 1
        session = onnxruntime.InferenceSession(out, providers=["CPUExecutionProvider"])
        worst, alike = 0.0, []
        for start in range(0, len(speech) - WINDOW, 8000):
            window = speech[start:start + WINDOW][None]
            ours = session.run(None, {"audio": window})[0]
            with torch.no_grad():
                theirs = hears(torch.from_numpy(window)).numpy()
            worst = max(worst, float(np.abs(ours - theirs).max()))
            alike.append(float((ours * theirs).sum() / np.sqrt((ours**2).sum() * (theirs**2).sum())))
        print(f"against the original on {len(alike)} windows: alike {min(alike):.6f} at worst, largest gap {worst:.5f}")


main()
