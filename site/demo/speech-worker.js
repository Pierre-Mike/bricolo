// Whisper in a module worker, so decoding never blocks the page.
// Messages in:  { type: "transcribe", audio: Float32Array (16 kHz mono), language, device }
// Messages out: { type: "progress", file, loaded, total } | { type: "ready" }
//               | { type: "result", text, secs } | { type: "error", message }

import { pipeline } from "https://cdn.jsdelivr.net/npm/@huggingface/transformers@3.5.1";

const MODEL = "onnx-community/whisper-base";
let asr = null;

async function load(device) {
  if (asr) return asr;
  const dtype = device === "webgpu"
    ? { encoder_model: "fp32", decoder_model_merged: "q4" }
    : "q8";
  asr = await pipeline("automatic-speech-recognition", MODEL, {
    device,
    dtype,
    progress_callback: (p) => {
      if (p.status === "progress") {
        self.postMessage({ type: "progress", file: p.file, loaded: p.loaded, total: p.total });
      }
    },
  });
  self.postMessage({ type: "ready" });
  return asr;
}

self.onmessage = async ({ data }) => {
  if (data.type !== "transcribe") return;
  try {
    const model = await load(data.device);
    const started = performance.now();
    const options = { chunk_length_s: 30, stride_length_s: 5 };
    if (data.language) {
      options.language = data.language;
      options.task = "transcribe";
    }
    const out = await model(data.audio, options);
    self.postMessage({
      type: "result",
      text: (out.text || "").trim(),
      secs: (performance.now() - started) / 1000,
    });
  } catch (err) {
    self.postMessage({ type: "error", message: String(err && err.message || err) });
  }
};
