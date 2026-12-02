// Four sidecar jobs in the browser: speech to text, pose, segmentation, OCR.
// Each model loads on first use, from a CDN, and the browser caches it.

const TRANSFORMERS = "https://cdn.jsdelivr.net/npm/@huggingface/transformers@3.5.1";
const MEDIAPIPE = "https://cdn.jsdelivr.net/npm/@mediapipe/tasks-vision@0.10.14";
const POSE_MODEL = "https://storage.googleapis.com/mediapipe-models/pose_landmarker/pose_landmarker_lite/float16/1/pose_landmarker_lite.task";
const TESSERACT = "https://cdn.jsdelivr.net/npm/tesseract.js@5.1.1/dist/tesseract.esm.min.js";
const SAM_MODEL = "Xenova/slimsam-77-uniform";
const SAMPLE_IMAGE = "https://huggingface.co/datasets/Xenova/transformers.js-docs/resolve/main/corgi.jpg";

const $ = (id) => document.getElementById(id);

// --- shared helpers -------------------------------------------------------

let device = "wasm";

async function detectBackend() {
  const el = $("backend");
  try {
    const adapter = navigator.gpu && (await navigator.gpu.requestAdapter());
    if (adapter) device = "webgpu";
  } catch { /* no WebGPU */ }
  el.textContent = device === "webgpu"
    ? "WebGPU found: models run on your GPU."
    : "No WebGPU here: models run on the CPU through WebAssembly, more slowly.";
}

function status(id, text, isError = false) {
  const el = $(id);
  el.textContent = text;
  el.classList.toggle("error", isError);
}

// Tracks download progress across the several files a model has.
function progressBar(id) {
  const bar = $(id);
  const fill = bar.querySelector("span");
  const files = new Map();
  return {
    update(file, loaded, total) {
      if (!total) return;
      files.set(file, [loaded, total]);
      let l = 0, t = 0;
      for (const [a, b] of files.values()) { l += a; t += b; }
      bar.hidden = false;
      fill.style.width = `${Math.round((l / t) * 100)}%`;
    },
    set(fraction) {
      bar.hidden = false;
      fill.style.width = `${Math.round(fraction * 100)}%`;
    },
    done() { bar.hidden = true; files.clear(); fill.style.width = "0"; },
  };
}

const mb = (n) => `${(n / 1e6).toFixed(0)} MB`;

// Fits an image into a canvas no wider than maxSide, keeping its ratio.
function fitCanvas(canvas, w, h, maxSide = 1024) {
  const scale = Math.min(1, maxSide / Math.max(w, h));
  canvas.width = Math.round(w * scale);
  canvas.height = Math.round(h * scale);
  return canvas.getContext("2d");
}

async function loadBitmap(source) {
  if (typeof source === "string") {
    const res = await fetch(source);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    source = await res.blob();
  }
  return createImageBitmap(source);
}

// --- speech to text (parakeet) --------------------------------------------

function setupSpeech() {
  const recBtn = $("speech-rec");
  const out = $("speech-out");
  const bar = progressBar("speech-bar");
  let worker = null;
  let recorder = null;
  let chunks = [];
  let busy = false;

  function getWorker() {
    if (worker) return worker;
    worker = new Worker(new URL("speech-worker.js", import.meta.url), { type: "module" });
    worker.onmessage = ({ data }) => {
      if (data.type === "progress") {
        bar.update(data.file, data.loaded, data.total);
        status("speech-status", `Downloading Whisper… ${mb(data.loaded)} of ${data.file}`);
      } else if (data.type === "ready") {
        bar.done();
        status("speech-status", "Transcribing…");
      } else if (data.type === "result") {
        busy = false;
        recBtn.disabled = false;
        out.textContent = data.text || "(no speech found)";
        status("speech-status", `Done in ${data.secs.toFixed(1)} s on ${device}.`);
      } else if (data.type === "error") {
        busy = false;
        recBtn.disabled = false;
        bar.done();
        status("speech-status", data.message, true);
      }
    };
    return worker;
  }

  async function transcribe(blob) {
    busy = true;
    recBtn.disabled = true;
    status("speech-status", "Decoding audio…");
    try {
      const ctx = new AudioContext({ sampleRate: 16000 });
      const buf = await ctx.decodeAudioData(await blob.arrayBuffer());
      ctx.close();
      // A copy, because the worker takes ownership of the buffer.
      let audio = new Float32Array(buf.getChannelData(0));
      if (buf.numberOfChannels > 1) {
        const right = buf.getChannelData(1);
        audio = audio.map((v, i) => (v + right[i]) / 2);
      }
      status("speech-status", "Loading Whisper…");
      getWorker().postMessage(
        { type: "transcribe", audio, language: $("speech-lang").value, device },
        [audio.buffer],
      );
    } catch (err) {
      busy = false;
      recBtn.disabled = false;
      status("speech-status", `Couldn't read that audio: ${err.message}`, true);
    }
  }

  recBtn.addEventListener("click", async () => {
    if (busy) return;
    if (recorder && recorder.state === "recording") {
      recorder.stop();
      return;
    }
    try {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
      chunks = [];
      recorder = new MediaRecorder(stream);
      recorder.ondataavailable = (e) => e.data.size && chunks.push(e.data);
      recorder.onstop = () => {
        stream.getTracks().forEach((t) => t.stop());
        recBtn.textContent = "Record";
        recBtn.classList.remove("recording");
        transcribe(new Blob(chunks, { type: recorder.mimeType }));
      };
      recorder.start();
      recBtn.textContent = "Stop";
      recBtn.classList.add("recording");
      status("speech-status", "Recording. Press Stop when you're done.");
    } catch (err) {
      status("speech-status", `No microphone: ${err.message}`, true);
    }
  });

  $("speech-file").addEventListener("change", (e) => {
    const file = e.target.files[0];
    if (file && !busy) transcribe(file);
    e.target.value = "";
  });
}

// --- pose and body mask (sapiens2) ----------------------------------------

function setupPose() {
  const btn = $("pose-start");
  const video = $("pose-video");
  const canvas = $("pose-canvas");
  const ctx = canvas.getContext("2d");
  let landmarker = null;
  let lib = null;
  let stream = null;
  let raf = 0;
  let lastTime = -1;
  let frames = 0;
  let fpsAt = performance.now();
  const maskCanvas = document.createElement("canvas");
  const maskCtx = maskCanvas.getContext("2d");

  async function load() {
    if (landmarker) return landmarker;
    status("pose-status", "Loading MediaPipe…");
    lib = await import(MEDIAPIPE);
    const vision = await lib.FilesetResolver.forVisionTasks(`${MEDIAPIPE}/wasm`);
    // CPU, because with the GPU delegate the mask reads back as all zeros
    // without a shared WebGL canvas. The lite model keeps up on a CPU.
    landmarker = await lib.PoseLandmarker.createFromOptions(vision, {
      baseOptions: { modelAssetPath: POSE_MODEL, delegate: "CPU" },
      runningMode: "VIDEO",
      numPoses: 2,
      outputSegmentationMasks: true,
    });
    return landmarker;
  }

  function drawMask(mask) {
    const w = mask.width, h = mask.height;
    const values = mask.getAsFloat32Array();
    if (maskCanvas.width !== w) { maskCanvas.width = w; maskCanvas.height = h; }
    const img = maskCtx.createImageData(w, h);
    for (let i = 0; i < values.length; i++) {
      const a = values[i];
      if (a > 0.5) {
        img.data[i * 4] = 242; img.data[i * 4 + 1] = 104; img.data[i * 4 + 2] = 34;
        img.data[i * 4 + 3] = 110;
      }
    }
    maskCtx.putImageData(img, 0, 0);
    ctx.drawImage(maskCanvas, 0, 0, canvas.width, canvas.height);
  }

  function loop() {
    raf = requestAnimationFrame(loop);
    if (video.readyState < 2 || video.currentTime === lastTime) return;
    lastTime = video.currentTime;
    ctx.save();
    ctx.translate(canvas.width, 0);
    ctx.scale(-1, 1); // mirror, like a selfie view
    ctx.drawImage(video, 0, 0, canvas.width, canvas.height);
    landmarker.detectForVideo(video, performance.now(), (result) => {
      if ($("pose-mask").checked && result.segmentationMasks) {
        for (const m of result.segmentationMasks) drawMask(m);
      }
      if ($("pose-points").checked) {
        const draw = new lib.DrawingUtils(ctx);
        for (const lm of result.landmarks) {
          draw.drawConnectors(lm, lib.PoseLandmarker.POSE_CONNECTIONS, { color: "#ffffff", lineWidth: 3 });
          draw.drawLandmarks(lm, { color: "#f26822", fillColor: "#1b2761", radius: 4, lineWidth: 2 });
        }
      }
      frames++;
      const now = performance.now();
      if (now - fpsAt > 1000) {
        status("pose-status", `${result.landmarks.length} ${result.landmarks.length === 1 ? "person" : "people"} · ${Math.round(frames * 1000 / (now - fpsAt))} frames a second`);
        frames = 0;
        fpsAt = now;
      }
    });
    ctx.restore();
  }

  function stop() {
    cancelAnimationFrame(raf);
    if (stream) stream.getTracks().forEach((t) => t.stop());
    stream = null;
    btn.textContent = "Start camera";
    status("pose-status", "Camera off.");
  }

  btn.addEventListener("click", async () => {
    if (stream) { stop(); return; }
    btn.disabled = true;
    try {
      await load();
      stream = await navigator.mediaDevices.getUserMedia({ video: { width: 640, height: 480 } });
      video.srcObject = stream;
      await video.play();
      canvas.width = video.videoWidth;
      canvas.height = video.videoHeight;
      btn.textContent = "Stop camera";
      status("pose-status", "Looking for people…");
      loop();
    } catch (err) {
      stop();
      status("pose-status", `Couldn't start: ${err.message}`, true);
    } finally {
      btn.disabled = false;
    }
  });
}

// --- segment by click (sam3) ----------------------------------------------

function setupSegment() {
  const canvas = $("seg-canvas");
  const ctx = canvas.getContext("2d");
  const bar = progressBar("seg-bar");
  const cutBtn = $("seg-cut");
  let tf = null, model = null, processor = null;
  let bitmap = null, inputs = null, embeddings = null;
  let points = [];
  let mask = null; // Uint8Array, canvas size, 1 inside
  let mode = 1;
  let decoding = false;

  async function load() {
    if (model) return;
    status("seg-status", "Loading SlimSAM…");
    tf = await import(TRANSFORMERS);
    const progress_callback = (p) => {
      if (p.status === "progress") {
        bar.update(p.file, p.loaded, p.total);
        status("seg-status", `Downloading SlimSAM… ${mb(p.loaded)} of ${p.file}`);
      }
    };
    [model, processor] = await Promise.all([
      tf.SamModel.from_pretrained(SAM_MODEL, {
        device,
        dtype: device === "webgpu" ? "fp32" : "q8",
        progress_callback,
      }),
      tf.AutoProcessor.from_pretrained(SAM_MODEL, { progress_callback }),
    ]);
    bar.done();
  }

  function draw() {
    if (!bitmap) return;
    ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    if (mask) {
      const img = ctx.createImageData(canvas.width, canvas.height);
      for (let i = 0; i < mask.length; i++) {
        if (mask[i]) {
          img.data[i * 4] = 59; img.data[i * 4 + 1] = 85; img.data[i * 4 + 2] = 212; img.data[i * 4 + 3] = 120;
        }
      }
      const layer = document.createElement("canvas");
      layer.width = canvas.width; layer.height = canvas.height;
      layer.getContext("2d").putImageData(img, 0, 0);
      ctx.drawImage(layer, 0, 0);
    }
    for (const p of points) {
      ctx.beginPath();
      ctx.arc(p.x * canvas.width, p.y * canvas.height, 7, 0, Math.PI * 2);
      ctx.fillStyle = p.label ? "#f26822" : "#1b2761";
      ctx.fill();
      ctx.lineWidth = 2;
      ctx.strokeStyle = "#ffffff";
      ctx.stroke();
    }
  }

  async function setImage(source) {
    try {
      cutBtn.disabled = true;
      points = []; mask = null; embeddings = null;
      bitmap = await loadBitmap(source);
      fitCanvas(canvas, bitmap.width, bitmap.height);
      draw();
      await load();
      status("seg-status", "Reading the picture…");
      const started = performance.now();
      const blob = await new Promise((r) => {
        const c = document.createElement("canvas");
        c.width = canvas.width; c.height = canvas.height;
        c.getContext("2d").drawImage(bitmap, 0, 0, c.width, c.height);
        c.toBlob(r, "image/png");
      });
      const image = await tf.RawImage.fromBlob(blob);
      inputs = await processor(image);
      embeddings = await model.get_image_embeddings(inputs);
      status("seg-status", `Ready in ${((performance.now() - started) / 1000).toFixed(1)} s. Click an object.`);
    } catch (err) {
      bar.done();
      status("seg-status", `Couldn't load: ${err.message}`, true);
    }
  }

  async function decode() {
    if (!embeddings || decoding || !points.length) return;
    decoding = true;
    try {
      const started = performance.now();
      const [rh, rw] = inputs.reshaped_input_sizes[0];
      const coords = points.flatMap((p) => [p.x * rw, p.y * rh]);
      const input_points = new tf.Tensor("float32", Float32Array.from(coords), [1, 1, points.length, 2]);
      const input_labels = new tf.Tensor("int64", BigInt64Array.from(points.map((p) => BigInt(p.label))), [1, 1, points.length]);
      const outputs = await model({ ...embeddings, input_points, input_labels });
      const masks = await processor.post_process_masks(outputs.pred_masks, inputs.original_sizes, inputs.reshaped_input_sizes);
      const scores = outputs.iou_scores.data;
      let best = 0;
      for (let i = 1; i < scores.length; i++) if (scores[i] > scores[best]) best = i;
      const [, , h, w] = masks[0].dims;
      const size = h * w;
      mask = masks[0].data.slice(best * size, (best + 1) * size);
      cutBtn.disabled = false;
      draw();
      status("seg-status", `Mask in ${Math.round(performance.now() - started)} ms · score ${scores[best].toFixed(2)} · ${points.length} ${points.length === 1 ? "click" : "clicks"}`);
    } catch (err) {
      status("seg-status", `Couldn't segment: ${err.message}`, true);
    } finally {
      decoding = false;
    }
  }

  canvas.addEventListener("click", (e) => {
    if (!embeddings) return;
    const r = canvas.getBoundingClientRect();
    points.push({
      x: (e.clientX - r.left) / r.width,
      y: (e.clientY - r.top) / r.height,
      label: e.shiftKey ? 0 : mode,
    });
    draw();
    decode();
  });

  document.querySelectorAll("#segment .toggle button").forEach((b) => {
    b.addEventListener("click", () => {
      mode = Number(b.dataset.mode);
      document.querySelectorAll("#segment .toggle button").forEach((o) => o.classList.toggle("on", o === b));
    });
  });

  $("seg-clear").addEventListener("click", () => {
    points = []; mask = null; cutBtn.disabled = true; draw();
  });

  cutBtn.addEventListener("click", () => {
    if (!mask) return;
    const c = document.createElement("canvas");
    c.width = canvas.width; c.height = canvas.height;
    const cc = c.getContext("2d");
    cc.drawImage(bitmap, 0, 0, c.width, c.height);
    const img = cc.getImageData(0, 0, c.width, c.height);
    for (let i = 0; i < mask.length; i++) if (!mask[i]) img.data[i * 4 + 3] = 0;
    cc.putImageData(img, 0, 0);
    c.toBlob((blob) => {
      const a = document.createElement("a");
      a.href = URL.createObjectURL(blob);
      a.download = "cutout.png";
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 1000);
    }, "image/png");
  });

  $("seg-file").addEventListener("change", (e) => {
    const f = e.target.files[0];
    if (f) setImage(f);
    e.target.value = "";
  });
  $("seg-sample").addEventListener("click", () => setImage(SAMPLE_IMAGE));

  // An empty stage with a hint until a picture arrives.
  ctx.fillStyle = "#aeb6e6";
  ctx.font = "16px Segoe UI, Calibri, Arial, sans-serif";
  ctx.textAlign = "center";
  ctx.fillText("Pick a picture or use the sample", canvas.width / 2, canvas.height / 2);
}

// --- OCR (ovis-ocr, apple) ------------------------------------------------

function setupOcr() {
  const canvas = $("ocr-canvas");
  const ctx = canvas.getContext("2d");
  const out = $("ocr-out");
  const copyBtn = $("ocr-copy");
  const bar = progressBar("ocr-bar");
  let T = null;
  let worker = null;
  let workerLang = "";
  let busy = false;

  async function getWorker(lang) {
    if (!T) {
      const mod = await import(TESSERACT);
      T = mod.default || mod;
    }
    if (worker && workerLang === lang) return worker;
    if (worker) await worker.terminate();
    worker = await T.createWorker(lang, 1, {
      logger: (m) => {
        if (typeof m.progress !== "number") return;
        bar.set(m.progress);
        status("ocr-status", `${m.status}… ${Math.round(m.progress * 100)}%`);
      },
    });
    workerLang = lang;
    return worker;
  }

  async function run(source) {
    if (busy) return;
    busy = true;
    copyBtn.disabled = true;
    try {
      const bitmap = await loadBitmap(source);
      fitCanvas(canvas, bitmap.width, bitmap.height, 1600);
      const scale = canvas.width / bitmap.width;
      ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
      status("ocr-status", "Loading Tesseract…");
      const w = await getWorker($("ocr-lang").value);
      const started = performance.now();
      const { data } = await w.recognize(canvas);
      bar.done();
      out.textContent = data.text.trim() || "(no text found)";
      copyBtn.disabled = !data.text.trim();
      ctx.lineWidth = Math.max(1, canvas.width / 600);
      ctx.strokeStyle = "rgba(242, 104, 34, 0.9)";
      for (const word of data.words || []) {
        const b = word.bbox;
        ctx.strokeRect(b.x0, b.y0, b.x1 - b.x0, b.y1 - b.y0);
      }
      const words = (data.words || []).length;
      status("ocr-status", `${words} words in ${((performance.now() - started) / 1000).toFixed(1)} s · confidence ${Math.round(data.confidence)}%${scale < 1 ? " · picture scaled down" : ""}`);
    } catch (err) {
      bar.done();
      status("ocr-status", `Couldn't read it: ${err.message}`, true);
    } finally {
      busy = false;
    }
  }

  $("ocr-file").addEventListener("change", (e) => {
    const f = e.target.files[0];
    if (f) run(f);
    e.target.value = "";
  });

  document.addEventListener("paste", (e) => {
    const item = [...(e.clipboardData?.items || [])].find((i) => i.type.startsWith("image/"));
    if (!item) return;
    e.preventDefault();
    $("ocr").scrollIntoView({ behavior: "smooth", block: "start" });
    run(item.getAsFile());
  });

  copyBtn.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(out.textContent);
      status("ocr-status", "Copied.");
    } catch (err) {
      status("ocr-status", `Couldn't copy: ${err.message}`, true);
    }
  });

  ctx.fillStyle = "#aeb6e6";
  ctx.font = "16px Segoe UI, Calibri, Arial, sans-serif";
  ctx.textAlign = "center";
  ctx.fillText("Paste or pick a picture", canvas.width / 2, canvas.height / 2);
}

detectBackend();
setupSpeech();
setupPose();
setupSegment();
setupOcr();
