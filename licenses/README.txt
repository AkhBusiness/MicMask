MicMask is made with these tools. Each keeps its own license.

Inside the program
  Tauri            https://tauri.app                        MIT or Apache-2.0
  wasapi (Rust)    https://github.com/HEnquist/wasapi-rs    MIT
  ONNX Runtime     https://onnxruntime.ai                   MIT
  ort (Rust)       https://ort.pyke.io                      MIT or Apache-2.0
  DirectML         https://github.com/microsoft/DirectML    Microsoft, free to pass on with an app
  Other Rust crates, each under MIT or Apache-2.0 unless its own page says otherwise

Used from Windows, not included
  WebView2         https://developer.microsoft.com/microsoft-edge/webview2    Microsoft

Needed, not included in this version
  VB-CABLE         https://www.vb-cable.com
  VB-CABLE is made by VB-Audio. It is a donationware, all participations are welcome.
  Install it from their site. MicMask plays into "CABLE Input".

The AI voice, not included in this version
  It needs model files that are not part of the setup yet. Its method is RVC,
  https://github.com/RVC-Project/Retrieval-based-Voice-Conversion-WebUI (MIT).
  Our voices are trained from RVC's base model, which was made from the VCTK
  recordings (CC BY 4.0, University of Edinburgh), on speech from Kokoro,
  https://huggingface.co/hexgrad/Kokoro-82M (Apache-2.0), reading a public-domain book.
  No real person's voice is copied.
  Two helper models listen to the microphone: ContentVec,
  https://github.com/auspicious3000/contentvec (MIT), and RMVPE, both as passed on by RVC,
  https://huggingface.co/lj1995/VoiceConversionWebUI (MIT).
