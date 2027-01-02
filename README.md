<img src="icon.svg" alt="MicMask icon" width="96" height="96">

# MicMask

Changes your voice live on Windows, for Discord and other call apps.

- Free.
- Your voice is changed on your own PC and never sent online.
- No account.

MicMask is the first app of LMS (LiveMask Series).

## What it does

Version 0.3.0, still being built:

- AI voices: your words in a woman's or a man's voice, made on your own graphics card. MicMask moves your pitch into the voice's own range by itself; the slider moves it further. Not for pretending to be a real person.
- The AI voice files are too big for the setup. The first time, MicMask offers to download them (850 MB, not online yet) or asks for the folder they are in. That download is the only time MicMask goes online, and no sound ever leaves your PC.
- Choose your microphone.
- Ready voices: robot, radio, monster and child.
- Your own voice: one slider, deeper or higher.
- On and off. When off, your normal voice passes through.
- Hear myself: listen to the changed voice live. Use headphones, or it echoes.
- Record and Play: record up to 30 seconds of the changed voice and play it back. The recording stays in memory and is never saved.
- Shows the delay in milliseconds.

The next versions are in [ROADMAP.md](ROADMAP.md).

## Install

1. Install **VB-CABLE** from [www.vb-cable.com](https://www.vb-cable.com). It needs admin rights and a restart. VB-CABLE is made by VB-Audio. It is a donationware, all participations are welcome.
2. Check your speakers. Installing VB-CABLE can make "CABLE Input" the default speakers of Windows, and then you hear nothing. Click the speaker icon in the taskbar and choose your own speakers or headphones again.
3. Run the MicMask setup file. Windows shows a warning because we don't buy a certificate: choose **More info**, then **Run anyway**.
4. In Discord, open **Settings**, then **Voice & Video**, and set **Input device** to **CABLE Output**.

A company that installs VB-CABLE for its staff must buy licenses from VB-Audio.

## How it works

```
microphone → MicMask → CABLE Input → CABLE Output → Discord
```

VB-CABLE is a virtual cable: what MicMask plays into "CABLE Input" comes out of "CABLE Output" as a microphone.

## Delay

Measured on the PC it was built on, with a USB microphone:

| Where | Delay |
|---|---|
| To your own ears ("Hear myself") | about 35 ms |
| To Discord (out of "CABLE Output") | about 85 ms |
| To Discord with the AI voice | about 190 ms |

About 35 ms is MicMask and Windows handing over the microphone's sound. The other 50 ms is inside VB-CABLE at its default setting. People in a call start to notice at about 150 ms. The ready voices add no delay of their own.

## Build it yourself

You need Node.js and Rust.

```
npm install
npm start          run the app
npm run dist       build the setup file
```

To measure the delay on your PC: `cargo run --release --example measure -- 0 -4 4` in `src-tauri`.

To check the AI voice on a recording, without a microphone: `cargo run --release --example ai_check -- <models folder> <voice.onnx> <speech.wav> <out.wav>` in `src-tauri`.

## Licenses

The tools inside MicMask and their licenses are in [licenses/README.txt](licenses/README.txt).
