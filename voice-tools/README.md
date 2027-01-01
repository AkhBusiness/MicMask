# How an AI voice is made

These scripts made the two voices, "woman" and "man". Everything they download or produce goes into the folder `trial`, which is not in git.

No real person's voice is used. The speech comes from Kokoro, a free text-to-speech, in a blend of two of its voices, reading a public-domain book.

## What must be in `trial` first

| Folder | What | From |
|---|---|---|
| `venv` | Python with `torch`, `onnx`, `onnxscript`, `scipy`, `kokoro-onnx`, `soundfile` | PyPI and pytorch.org |
| `kokoro` | `kokoro-v1.0.onnx`, `voices-v1.0.bin` | GitHub, `thewh1teagle/kokoro-onnx`, release `model-files-v1.0` (Kokoro is Apache-2.0) |
| `voice-<name>/text` | `pg11.txt`, "Alice's Adventures in Wonderland" | gutenberg.org (public domain) |
| `rvc-bundle/RVC1006Nvidia` | RVC's training bundle, unpacked | Hugging Face, `lj1995/VoiceConversionWebUI`, `RVC1006Nvidia.7z` |
| `rvc-src` | RVC's model code, version 2.2.231006: `infer/lib/infer_pack/*.py` | GitHub, `RVC-Project/Retrieval-based-Voice-Conversion-WebUI` (MIT) |
| `models` | `rmvpe.onnx` | Hugging Face, `lj1995/VoiceConversionWebUI` (marked MIT) |
| `models` | `contentvec.onnx` | made here, see below |

## The helper file ContentVec, made once

In the bundle's folder, with its own Python:

```
runtime\python.exe <path>\voice-tools\export_contentvec.py assets\hubert\hubert_base.pt <path>\trial\models\contentvec.onnx <speech at 16 kHz.wav>
```

It turns RVC's `hubert_base.pt` (ContentVec, MIT) into the file MicMask reads, 378 MB, and checks it against the original on the speech file.

## The steps

1. **Speech.** `trial\venv\Scripts\python.exe voice-tools\make_speech.py <name> <kokoro voice>=<share>,...` reads 25 minutes of the book aloud into `trial\voice-<name>\speech`. The woman is `af_heart=0.5,af_bella=0.5`, the man `am_michael=0.5,am_fenrir=0.5`. About 9 minutes of work.

2. **Prepare.** In the bundle's folder, with its own Python (`runtime\python.exe`), and `<voice>` standing for the full path of `logs\<name>` there:

   ```
   runtime\python.exe infer/modules/train/preprocess.py <speech folder> 40000 8 <voice> False 3.0
   runtime\python.exe infer/modules/train/extract/extract_f0_rmvpe.py 1 0 0 <voice> True
   runtime\python.exe infer/modules/train/extract_feature_print.py cuda:0 1 0 0 <voice> v2
   runtime\python.exe <path>\voice-tools\make_filelist.py <name>
   ```

   About one minute in all.

3. **Train.** Also in the bundle's folder:

   ```
   runtime\python.exe infer/modules/train/train.py -e <name> -sr 40k -f0 1 -bs 8 -g 0 -te 100 -se 25 -pg assets/pretrained_v2/f0G40k.pth -pd assets/pretrained_v2/f0D40k.pth -l 1 -c 0 -sw 1 -v v2
   ```

   100 rounds took 56 minutes on an RTX 3060 Ti. Keep `-c 0`: with `-c 1` the sound is kept in the card's memory, and on an 8 GB card that made each round four times slower. If it stops with "CUDA out of memory", other programs are using the card: use `-bs 6` (the man's voice was trained that way, in 65 minutes). The voice ends up in `assets\weights\<name>.pth`.

4. **Convert.** `trial\venv\Scripts\python.exe voice-tools\export_voice.py <name>.pth trial\models\<name>.onnx <voice>\2b-f0nsf` makes the file MicMask reads. The last folder holds the pitch of the training speech; its middle is written into the file as the voice's own pitch, which MicMask fits the speaker to.

5. **Check.** In `src-tauri`: `cargo run --release --example ai_check -- ..\trial\models <name>.onnx <speech.wav> <out.wav>`. Then `voice-tools\whose_voice.py` compares the colour of the result with the speaker and with the trained voice.

## What to say about a voice made this way

Kokoro (Apache-2.0), RVC (MIT), RVC's base model, which was trained on the VCTK recordings (CC BY 4.0), and the book (public domain).
