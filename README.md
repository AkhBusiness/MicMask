<img src="icon.svg" alt="MicMask icon" width="96" height="96">

# MicMask

Changes your voice live on Windows, for Discord and other call apps.

- Free.
- Your voice is changed on your own PC and never sent online.
- No account.

MicMask is the first app of LMS (LiveMask Series).

## What it does

Version 0.0.1:

- Choose your microphone.
- One slider: deeper or higher.
- On and off. When off, your normal voice passes through.
- Hear myself: listen to the changed voice. Use headphones, or it echoes.
- Shows the delay in milliseconds.

The next versions are in [ROADMAP.md](ROADMAP.md).

## Install

1. Install **VB-CABLE** from [www.vb-cable.com](https://www.vb-cable.com). It needs admin rights and a restart. VB-CABLE is made by VB-Audio. It is a donationware, all participations are welcome.
2. Run the MicMask setup file. Windows shows a warning because we don't buy a certificate: choose **More info**, then **Run anyway**.
3. In Discord, open **Settings**, then **Voice & Video**, and set **Input device** to **CABLE Output**.

A company that installs VB-CABLE for its staff must buy licenses from VB-Audio.

## How it works

```
microphone → MicMask → CABLE Input → CABLE Output → Discord
```

VB-CABLE is a virtual cable: what MicMask plays into "CABLE Input" comes out of "CABLE Output" as a microphone.

## Delay

On the PC it was built on, with a USB microphone, the changed voice reaches the speakers about 35 ms after it was spoken. Most of that is Windows handing over the microphone's sound.

## Build it yourself

You need Node.js and Rust.

```
npm install
npm start          run the app
npm run dist       build the setup file
```

To measure the delay on your PC: `cargo run --release --example measure -- 0 -4 4` in `src-tauri`.

## Licenses

The tools inside MicMask and their licenses are in [licenses/README.txt](licenses/README.txt).
