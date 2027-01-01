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

## Notes for later versions

- **Before 0.3.0, ask VB-Audio.** Their licensing page says the basic VB-CABLE may be put inside another app's setup, unchanged, if we name its origin (www.vb-cable.com) and say it is donationware. But the `readme.txt` inside driver pack 46 says it may not be put in another setup "without Author agreement". Ask them through their contact page, and read section 3.4 of their general terms. The extra cables (A+B, C+D) may not be bundled at all.
- **VB-CABLE's own delay.** About 50 ms of the delay to Discord is inside VB-CABLE at its default setting. Its control panel has a "Max Latency" option that may lower it. Not tried yet.
- **Default speakers.** Installing VB-CABLE made "CABLE Input" the default speakers on the test PC. The setup of 0.3.0 must put the user's own speakers back.
- The icon is a placeholder.
- Very high voices can sound slightly harsh, because nothing yet removes the highest tones before raising the pitch.
- The ready voices were checked with test tones, not by ear. Their settings (the robot's hum, the radio's crackle, the monster's growl) may need tuning after listening.
