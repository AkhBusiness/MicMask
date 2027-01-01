# MicMask roadmap

Everything here is planned before 1.0.0. Fixes in between raise the last number (0.0.2, 0.1.1).

| Version | What | Status |
|---|---|---|
| 0.0.1 | Choose the microphone, one deeper/higher slider, on/off, hear myself, the voice reaches Discord through VB-CABLE, the delay is measured. VB-CABLE is installed by hand. | Testing |
| 0.1.0 | Ready voices: robot, radio, monster, child. Record and Play, to hear the voice after speaking. | Testing |
| 0.2.0 | Real voices (AI): open source, on the PC, nothing sent online. Starts with a check of the delay and of each voice's license. | Planned |
| 0.3.0 | The setup installs VB-CABLE, with its origin and donation note | Planned |
| 0.4.0 | Saved voices | Planned |
| 0.5.0 | Shortcut keys | Planned |
| 0.6.0 | Tray icon | Planned |
| 0.7.0 | Arabic and English | Planned |
| 1.0.0 | First public release, once all of the above work | Planned |

Left out: voices from paid or online services, and what belongs to the other LMS apps (noise removal, soundboard, subtitles, typing to speak).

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

**Still open.**

- The two helper files RVC needs (ContentVec, RMVPE) come from MIT and Apache repos, but their license as files is not written down, and one project calls them GPL. Settle this before shipping them.
- The files are large: 250 to 750 MB. They would be fetched on first use, not put in the setup.
- The real delay on the owner's PC. Measure it with a small trial before building the feature.
- A line in the app: not for pretending to be a real person.

## Notes for later versions

- **Before 0.3.0, ask VB-Audio.** Their licensing page says the basic VB-CABLE may be put inside another app's setup, unchanged, if we name its origin (www.vb-cable.com) and say it is donationware. But the `readme.txt` inside driver pack 46 says it may not be put in another setup "without Author agreement". Ask them through their contact page, and read section 3.4 of their general terms. The extra cables (A+B, C+D) may not be bundled at all.
- **VB-CABLE's own delay.** About 50 ms of the delay to Discord is inside VB-CABLE at its default setting. Its control panel has a "Max Latency" option that may lower it. Not tried yet.
- **Default speakers.** Installing VB-CABLE made "CABLE Input" the default speakers on the test PC. The setup of 0.3.0 must put the user's own speakers back.
- The icon is a placeholder.
- Very high voices can sound slightly harsh, because nothing yet removes the highest tones before raising the pitch.
- The ready voices were checked with test tones, not by ear. Their settings (the robot's hum, the radio's crackle, the monster's growl) may need tuning after listening.
