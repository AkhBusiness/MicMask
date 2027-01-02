# MicMask roadmap

Everything here is planned before 1.0.0. Fixes in between raise the last number (0.0.2, 0.1.1).

| Version | What | Status |
|---|---|---|
| 0.0.1 | Choose the microphone, one deeper/higher slider, on/off, hear myself, the voice reaches Discord through VB-CABLE, the delay is measured. VB-CABLE is installed by hand. | Testing |
| 0.1.0 | Ready voices: robot, radio, monster, child. Record and Play, to hear the voice after speaking. | Testing |
| 0.2.0 | Real voices (AI): open source, on the PC, nothing sent online. Starts with a check of the delay and of each voice's license. | Done. Two voices of our own (woman, man), the pitch is fitted by itself. Their files are not in the setup: MicMask asks once for their folder. |
| 0.3.0 | The setup installs VB-CABLE, with its origin and donation note. The AI voice files are fetched on first use. | Building: the fetching works against a test server; the files are not online yet. The VB-CABLE part is not started. |
| 0.4.0 | Saved voices | Planned |
| 0.5.0 | Shortcut keys | Planned |
| 0.6.0 | Tray icon | Planned |
| 0.7.0 | Type to speak: what you type is spoken into the call in the chosen voice (was the planned app MicSpeak) | Planned |
| 0.8.0 | Arabic and English | Planned |
| 1.0.0 | First public release, once all of the above work | Planned |

Left out: voices from paid or online services, and what belongs to the other LMS apps (noise removal, soundboard, subtitles and translation).

## 0.2.0: what the first check found (1 January 2027)

Nothing is built yet. This is only what was read.

**The model.** RVC v2 is the best fit: its code is MIT, it already runs from Rust without Python (through ONNX Runtime, on an NVIDIA card or any DirectX 12 card), and it sounds good. Its own page gives 170 ms of delay from mouth to output. With the cable on top that is about 200 ms to Discord, which listeners notice. The simple voices stay as fast as they are.

**Other models looked at.**

| Model | Why not now |
|---|---|
| Beatrice v2 | About 50 ms on a normal processor, but the part that runs it is closed and needs its makers' permission. Worth asking them later. |
| LLVC | Under 20 ms, but low sound quality (16 kHz), one fixed voice, and its home page is gone. |
| Seed-VC | GPL license, no longer maintained, about 400 ms. |
| MeanVC2 | New and promising, but trained on sound that is not free for every use. |

**The voices.** No voices from community sites: most copy real people or characters without permission. Make our own instead:

1. Generate 20 to 30 minutes of speech per voice with Kokoro, a free text-to-speech (Apache-2.0), so no real person's voice is copied.
2. Train one RVC voice from each on the owner's graphics card, on top of RVC's MIT base model. A few hours per voice.
3. Give them plain names (man, woman, and so on), and list Kokoro, RVC and VCTK in the licenses file.

**The trial on the owner's PC (RTX 3060 Ti, through DirectML).** RVC's three models were timed from Rust, with RVC's own base voice model, which has the size and shape of any RVC voice.

| Sound looked at | All three models |
|---|---|
| 0.2 s | 19 ms |
| 0.6 s | 33 ms |
| 1.1 s | 51 ms |

Run at live pace for 20 seconds each, with 1.1 s of sound for the two helper models and 0.3 s for the voice model:

| A new piece of sound every | Ready after | Too late |
|---|---|---|
| 40 ms | 28 ms, at worst 32 | never |
| 60 ms | 28 ms, at worst 36 | never |

What that means for the delay, with a piece every 60 ms: about 105 ms for RVC, about 130 ms to the owner's ears, and about 175 ms to Discord because VB-CABLE adds its 50 ms. On the processor alone the models take about 100 ms, which is too slow for a call, so a graphics card is needed.

Not yet known: how it sounds with so little sound to look at, how much a game on the same graphics card slows it, and the few ms the finished live path may add. The trial lives in the folder `trial`, which is not in git (about 2.7 GB).

Three things the trial taught:

- The graphics card is only fast when every length is fixed beforehand. With open lengths one model took 100 ms instead of 5.
- The newest PyTorch cannot convert RVC's model for any length at once, and RVC's current code no longer has its converter. Version 2.2.231006 of RVC has it, with one small mistake that the trial's script works around.
- The sample voices of the VCClient project may only be used inside VCClient, so they are no use to us, not even for testing.

**The live path, built into the app.** The "AI voice" choice runs RVC live on RVC's base model. The slider sets its pitch.

- One worker runs the models for the cable, "hear myself" and the test recording together, so the graphics card works once.
- A piece of 60 ms takes 24 to 25 ms on the owner's card. The app shows a delay of about 138 ms to the cable, so about 190 ms to Discord with VB-CABLE's 50 ms.
- Checked without ears: a spoken recording (Windows' own text-to-speech) went through the same converter. The pitch came out right at 0, +5 and -5 semitones, and the model that hears what is said found the same words in the result (0.82, against 0.15 for different words).
- While the models load (about 9 seconds), and when they cannot run, the AI voice is silent rather than letting the real voice through.
- The model files are not in the setup. The program looks for them in the folder named by `MICMASK_MODELS`, in a folder `models` beside itself, or in `trial/models` when run from the source folder.

**The first voice of our own: "woman".** How it was made is in [voice-tools/README.md](voice-tools/README.md).

- The speech: 25 minutes of a public-domain book, read by Kokoro in a blend of two of its voices (half `af_heart`, half `af_bella`). No real person's recording.
- The training: RVC's bundle of October 2023, 527 pieces, 100 rounds, 56 minutes on the owner's card.
- The file MicMask reads is 107 MB. In the app it takes 24 to 27 ms per piece and shows about 136 ms of delay to the cable, the same as the base model.
- Checked without ears, on the spoken test: the words come through better than with the base model (0.88 against 0.82), the pitch is exact, and the colour of the result is nearer to the trained voice than to the speaker (2.2 dB against 4.8 dB).
- The voice's own pitch is around 197 Hz.

**The pitch fits itself.** Each voice file carries its own pitch (the middle of its training speech). MicMask listens for the speaker's usual pitch, from the first 0.2 seconds of voice (about one word) and then over the last 20 seconds, and moves it to the voice's pitch. The slider starts at 0 for AI voices and moves the pitch from there.

It only learns from what is surely the speaker, because a microphone also hears the room:

- The pitch model must be sure of the pitch (0.5 or more; speech gets 0.8 to 0.9).
- The sound must last 0.1 seconds at one steady pitch, so clicks and beeps don't count.
- Louder counts more. Sound more than 15 dB under the speaker's loud moments counts a hundred times less for every further 10 dB, so a film in the room gives way once the speaker talks.

Checked on made-up room recordings, into the man's voice:

| Recording | Before | Now |
|---|---|---|
| No voice: hiss, a hum at 300 Hz, key clicks | settled on 299 Hz, moved the pitch by -15.9 | learns nothing, pitch left alone |
| Beeps of 60 ms, then a man speaks | 96 Hz | 91 Hz (the man's own is 90), found 0.4 s after he starts |
| A film 30 dB quieter for 15 s, then a man speaks over it | 133 Hz, between the two | 91 Hz, found 0.45 s after he starts |
| The same with the film only 15 dB quieter | 134 Hz | 94 Hz, but only after 5 s |

**The second voice: "man".** Made the same way, from a blend of Kokoro's `am_michael` and `am_fenrir`: 512 pieces, 100 rounds, 65 minutes with a batch of 6, because other programs were using the card. Its own pitch is 119 Hz.

Checked without ears, on two spoken tests (Windows' own man's and woman's voices):

| Into | From | Pitch moved by itself | Came out at | Same words | Colour: from the trained voice / from the speaker |
|---|---|---|---|---|---|
| man (119 Hz) | man, 90 Hz | +4.8 | 117 Hz | 0.88 | 2.2 dB / 2.7 dB |
| man (119 Hz) | woman, 178 Hz | -7.0 | 117 Hz | 0.90 | 2.0 dB / 4.2 dB |
| woman (197 Hz) | man, 90 Hz | +13.5 | 194 Hz | 0.88 | not measured |
| woman (197 Hz) | woman, 178 Hz | +1.8 | 195 Hz | 0.89 | 1.9 dB / 4.0 dB |

In the app: changing between the two voices takes about 1.5 seconds, a piece takes 24 to 27 ms, and the delay to the cable is 130 to 144 ms for both.

**Still open.**

- The pitch fitting can still be led astray by another voice that is nearly as loud as the speaker's, such as loud speakers beside the microphone. It then takes about 5 seconds of speech to find the speaker. It has not been tried with a real voice at the microphone yet.
- Kokoro speaks at 24 kHz, so the voice has no tones above 12 kHz. It may sound a little dull next to a real recording.
- 100 rounds was a first guess. The voices saved after 25, 50 and 75 rounds have not been compared by ear.
- The voice file could be half its size with half-precision numbers.
- The folder `trial` is now about 20 GB, most of it RVC's training bundle.
- The setup grew from 1.3 to 14.6 MB, because ONNX Runtime and DirectML are now inside it. Decide whether they should be fetched with the model files on first use instead, to keep the setup small for those who don't use the AI voice.
- Shorter pieces (40 ms) would take about 20 ms off the delay, but leave little room when the graphics card is busy.
- The licenses of the two helper files are settled as far as their pages tell. Both now come from RVC's own page (Hugging Face, `lj1995/VoiceConversionWebUI`), which is marked MIT: RMVPE ready to use, and ContentVec converted by us with `voice-tools/export_contentvec.py` from the `hubert_base.pt` there. ContentVec's own page (GitHub, `auspicious3000/contentvec`) is MIT too, but names no license for the model file separately. Our file gives the same numbers as the original (alike 1.000000 on 40 windows of speech) and the same results in MicMask as the ready-made file from a GPL-marked page, which is no longer used.
- The files are large: about 740 MB for the two helper files plus about 110 MB per voice. In 0.2.0 the installed app looks for them in a folder `models` beside itself, and otherwise shows "The AI voice files were not found" with a button to choose their folder, which it remembers. Fetching them on first use is moved to 0.3.0. It needs a free place to host them, such as a GitHub release, which makes them public.
- The folder button was tested without its Windows dialog: the test gave the folder directly, so as not to open a dialog in front of the owner.

## 0.3.0: what is built so far (2 January 2027)

**Fetching the AI voice files.** When they are not found, the window shows "Download them (850 MB)" beside "Choose their folder…".

- Nothing is fetched before that click. It is the only time MicMask goes online. No sound leaves the PC.
- A voice needs the two helper files (740 MB) and its own (111 MB). The second voice then only fetches its own file.
- They go into MicMask's own data folder (`%LOCALAPPDATA%\app.micmask.desktop\models`).
- Every file is checked against its SHA-256 fingerprint before it is used. A damaged file is thrown away and the window says the download did not work.
- Cancel keeps what has arrived, and the next try goes on from there.
- The address is `https://github.com/AkhBusiness/MicMask/releases/download/models-1/`. That release does not exist yet: making it puts the four files online for everyone, so the owner decides.
- Before publishing, the two voice files were found to carry the full path of the work folder in notes PyTorch leaves at every step (6628 of them each). `voice-tools/clean_onnx.py` removes them, and `export_voice.py` now does so by itself. The cleaned files give the same results.

Tested in a copy of the program outside the source folder, against a server on the same PC:

| Case | Result |
|---|---|
| A damaged file | "The download did not work. Try again." and nothing is left behind |
| Cancel at 200 MB, then again | went on from byte 201,457,664, then the voice loaded |
| The second voice | fetched its own file only |
| Started again without a server | the voice loads from the fetched files |

**VB-CABLE in the setup: what VB-Audio's licensing page says (read again on 2 January 2027).**

- The basic VB-CABLE package may be distributed "AS IS" together with an application, free or commercial, and may be put inside its installer and installed silently, as long as the donationware model still applies.
- So the setup, the app or the site must name its origin, www.vb-cable.com, and say: "VB-CABLE is a donationware, all participations are welcome."
- The page does not ask us to get permission first. But the `readme.txt` inside driver pack 46 still says it may not be put in another setup "without Author agreement". The two disagree.
- A+B and C+D may not be bundled.
- The current pack is `VBCABLE_Driver_Pack46.zip` (1.29 MB) from `download.vb-audio.com`.

## Notes for later versions

- **Before 0.3.0, ask VB-Audio.** Their licensing page says the basic VB-CABLE may be put inside another app's setup, unchanged, if we name its origin (www.vb-cable.com) and say it is donationware. But the `readme.txt` inside driver pack 46 says it may not be put in another setup "without Author agreement". Ask them through their contact page, and read section 3.4 of their general terms. The extra cables (A+B, C+D) may not be bundled at all.
- **VB-CABLE's own delay.** About 50 ms of the delay to Discord is inside VB-CABLE at its default setting. Its control panel has a "Max Latency" option that may lower it. Not tried yet.
- **Default speakers.** Installing VB-CABLE made "CABLE Input" the default speakers on the test PC. The setup of 0.3.0 must put the user's own speakers back.
- The icon is a placeholder.
- Very high voices can sound slightly harsh, because nothing yet removes the highest tones before raising the pitch.
- The ready voices were checked with test tones, not by ear. Their settings (the robot's hum, the radio's crackle, the monster's growl) may need tuning after listening.
