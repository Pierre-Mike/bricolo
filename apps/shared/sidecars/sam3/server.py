#!/usr/bin/env python3
# /// script
# requires-python = ">=3.12"
# dependencies = [
#   "torch>=2.7",
#   "torchvision>=0.22",
#   "transformers>=5.24,<6",
#   "pillow>=11",
#   "numpy>=2",
# ]
# ///
# SAM 3 server: Meta's Segment Anything 3, on 127.0.0.1:8806. Cuts objects out
# of a picture from a few words, from clicks, or from a box.
#
#   GET  /         -> drop page: send a picture, type what to find or click it
#   GET  /health   -> JSON {ready, device, dtype, loaded, busy, error}
#   POST /segment  -> JSON. Body: {"path": "/abs/image.png", "text": "mug"},
#                     or the image itself (Content-Type image/*) with the
#                     prompt in the query string.
#                     text      what to find: "mug", or "mug, spoon" for two
#                               things. Answers every match.
#                     points    clicks [[x, y, 1], [x, y, 0]]; 1 means "this",
#                               0 means "not this". Answers one object.
#                     box       [x1, y1, x2, y2] around one object; with text,
#                               an example of what to find instead.
#                     threshold the score a match needs (0.4)
#                     cutout    also write the picture with everything else
#                               transparent
#                     out       folder for the files (default: the picture's)
#                     inline    answer the pictures as data URLs too
#                     In the query string: ?text=mug&threshold=0.4&cutout=1,
#                     ?points=120,80,1;300,90,0  ?box=10,10,200,220
#   POST /unload   -> drop the loaded models now
#
# A call by path writes <stem>.masks.png, one byte per pixel: 0 for nothing,
# else the number of the object it belongs to (1 is the first in "objects"),
# and with cutout <stem>.cutout.png. An upload works in a temporary folder that
# is gone before the answer, so it answers the pictures inline instead:
# "preview" (each object tinted) and "cutout_image".
#
# Text runs Sam3Model, which finds every instance of a concept. Clicks and a
# box alone run Sam3TrackerModel, SAM 3's click-to-segment half. Both load from
# facebook/sam3's one model.safetensors (3.4 GB), each on its first use, and
# share the image encoder. The weights are gated: accept the license at
# https://huggingface.co/facebook/sam3 and log in (`hf auth login`) before the
# first start. Until then /health says why it is not ready, and the server
# tries the download again every SAM3_RETRY_SECS (60).
#
# The image encoder is the slow part. The server keeps its output for the last
# few pictures, keyed by their bytes, so a second prompt or click on the same
# picture only runs the small decoders.
#
# Device: SAM3_DEVICE=auto picks cuda, then mps (Apple Silicon), then cpu.
# SAM3_DTYPE=auto runs float16 on a GPU and float32 on the cpu. A model loads
# on its first request and goes away after SAM3_IDLE_SECS without one.
#
# Binds 127.0.0.1 only and refuses a Host header that is not loopback, so a web
# page cannot reach it through DNS rebinding. A POST that carries an Origin
# other than this server's is refused too: a browser adds Origin to every
# cross-site POST, so another site cannot make it write files; scripts, curl
# and plugins send none.
import base64
import hashlib
import io
import json
import os
import shutil
import sys
import tempfile
import threading
import time
from collections import OrderedDict
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

HOST = "127.0.0.1"
PORT = int(os.environ.get("SIDECAR_PORT") or os.environ.get("SAM3_PORT", "8806"))
MODEL = os.environ.get("SAM3_MODEL", "facebook/sam3")
DEVICE = os.environ.get("SAM3_DEVICE", "auto")
DTYPE = os.environ.get("SAM3_DTYPE", "auto")
IDLE_SECS = float(os.environ.get("SAM3_IDLE_SECS", "600"))
THRESHOLD = float(os.environ.get("SAM3_THRESHOLD", "0.4"))
CACHE = int(os.environ.get("SAM3_CACHE", "4"))
RETRY_SECS = float(os.environ.get("SAM3_RETRY_SECS", "60"))
MAX_BODY = 64 * 1024
MAX_UPLOAD = 40 * 1024 * 1024
MAX_OBJECTS = 255  # the masks PNG has one byte per pixel
MAX_PROMPTS = 8

IMAGE_EXT = {".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".tif", ".tiff"}

HERE = Path(__file__).resolve().parent
PAGE_HTML = HERE / "page.html"


def log(msg):
    print(f"[sam3] {msg}", flush=True)


class BadRequest(Exception):
    """The caller's mistake: answered with 400 and the message."""


class UnreadableImage(Exception):
    """Pillow could not open the file: answered with 400."""


# ── requests ────────────────────────────────────────────────────────────────
def _truthy(v):
    return str(v).strip().lower() in ("1", "true", "yes", "on")


def _numbers(text, what):
    try:
        return [float(v) for v in str(text).split(",") if v.strip()]
    except ValueError:
        raise BadRequest(f"{what} takes numbers: {text}") from None


def parse_text(value):
    """The concepts to find: "mug, spoon" or ["mug", "spoon"] -> ["mug", "spoon"]."""
    if value is None:
        return []
    items = value if isinstance(value, list) else str(value).split(",")
    words = [str(w).strip() for w in items if str(w).strip()]
    if len(words) > MAX_PROMPTS:
        raise BadRequest(f"at most {MAX_PROMPTS} things to find at once")
    return words


def parse_points(value):
    """Clicks as [[x, y, label]], from JSON or "x,y,1;x,y,0". Label 1 is "this"."""
    if value in (None, "", []):
        return []
    if isinstance(value, str):
        value = [_numbers(p, "points") for p in value.split(";") if p.strip()]
    points = []
    for p in value:
        if not isinstance(p, (list, tuple)) or len(p) not in (2, 3):
            raise BadRequest(f"a point is [x, y] or [x, y, label]: {p}")
        try:
            x, y = float(p[0]), float(p[1])
            label = int(p[2]) if len(p) == 3 else 1
        except (TypeError, ValueError):
            raise BadRequest(f"a point takes numbers: {p}") from None
        if label not in (0, 1):
            raise BadRequest(f"a point's label is 1 (this) or 0 (not this): {p}")
        points.append([x, y, label])
    if not any(p[2] == 1 for p in points):
        raise BadRequest("click at least once on the object (label 1)")
    return points


def parse_box(value):
    """[x1, y1, x2, y2] from JSON or "x1,y1,x2,y2", corners in either order."""
    if value in (None, "", []):
        return None
    box = _numbers(value, "box") if isinstance(value, str) else value
    try:
        x1, y1, x2, y2 = (float(v) for v in box)
    except (TypeError, ValueError):
        raise BadRequest(f"box is [x1, y1, x2, y2]: {value}") from None
    x1, x2 = sorted((x1, x2))
    y1, y2 = sorted((y1, y2))
    if x2 - x1 < 1 or y2 - y1 < 1:
        raise BadRequest(f"box is empty: {value}")
    return [x1, y1, x2, y2]


def parse_request(body, content_type, query):
    """One job from a POST: the image path, the prompt and the options.

    The body is a JSON object, or the path as plain text with the prompt in the
    query string, which is what a Lua script finds easiest. JSON wins when both
    name an option.
    """
    opts = {k: v[-1] for k, v in query.items()}
    raw = body.decode("utf-8", "replace").strip()
    if (content_type or "").startswith("application/json") or raw.startswith("{"):
        try:
            data = json.loads(raw)
        except json.JSONDecodeError as e:
            raise BadRequest(f"body is not JSON: {e}") from None
        if not isinstance(data, dict):
            raise BadRequest("JSON body must be an object")
        opts.update(data)
        path = data.get("path", "")
    else:
        path = raw
    if not path:
        raise BadRequest("send an absolute image path")
    path = os.path.expanduser(str(path))
    if not os.path.isabs(path):
        raise BadRequest(f"path must be absolute: {path}")
    if not os.path.isfile(path):
        raise BadRequest(f"no such file: {path}")
    out = os.path.expanduser(str(opts.get("out") or os.path.dirname(path)))
    if not os.path.isabs(out):
        raise BadRequest(f"out must be absolute: {out}")
    text = parse_text(opts.get("text"))
    points = parse_points(opts.get("points"))
    box = parse_box(opts.get("box"))
    if not (text or points or box):
        raise BadRequest("say what to cut out: text, points or box")
    if text and points:
        raise BadRequest("send text or points, not both; a box can go with either")
    try:
        threshold = float(opts.get("threshold", THRESHOLD))
    except (TypeError, ValueError):
        raise BadRequest(f"threshold is not a number: {opts.get('threshold')}") from None
    if not 0.0 <= threshold <= 1.0:
        raise BadRequest(f"threshold is between 0 and 1: {threshold}")
    return {
        "path": path,
        "out": out,
        "stem": Path(path).stem,
        "mode": "find" if text else "click",
        "text": text,
        "points": points,
        "box": box,
        "threshold": threshold,
        "cutout": _truthy(opts.get("cutout", False)),
        "inline": _truthy(opts.get("inline", False)),
    }


def upload_name(header):
    """A safe file name from X-Filename: no folders, an image extension."""
    from urllib.parse import unquote

    name = os.path.basename(unquote(header or "").replace("\\", "/")).strip() or "upload"
    name = "".join(c if c.isalnum() or c in "-_. " else "_" for c in name).lstrip(".") or "upload"
    stem, ext = os.path.splitext(name)
    if ext.lower() not in IMAGE_EXT:
        ext = ".png"
    return (stem or "upload")[:80] + ext


# ── results ─────────────────────────────────────────────────────────────────
def mask_box(mask):
    """[x1, y1, x2, y2] around a boolean mask, or None when it is empty."""
    import numpy as np

    ys, xs = np.nonzero(mask)
    if not len(xs):
        return None
    return [int(xs.min()), int(ys.min()), int(xs.max()) + 1, int(ys.max()) + 1]


def label_map(masks, scores):
    """One byte per pixel: 0 for nothing, i + 1 for masks[i].

    Where masks overlap, the higher score wins: masks are painted lowest score
    first.
    """
    import numpy as np

    if not masks:
        return None
    labels = np.zeros(masks[0].shape, dtype=np.uint8)
    for i in sorted(range(len(masks)), key=lambda i: scores[i]):
        labels[masks[i]] = i + 1
    return labels


def objects_json(found):
    """The answer's "objects": prompt, score, box and share of the picture."""
    out = []
    for f in found:
        mask = f["mask"]
        out.append({
            "prompt": f["prompt"],
            "score": round(float(f["score"]), 3),
            "box": mask_box(mask),
            "area": round(float(mask.mean()), 4),
        })
    return out


def colours(n):
    """n distinct colours, spread round the hue circle."""
    import colorsys

    result = []
    for i in range(n):
        r, g, b = colorsys.hsv_to_rgb((i * 0.618034 + 0.08) % 1.0, 0.75, 0.95)
        result.append((round(r * 255), round(g * 255), round(b * 255)))
    return result


def tint(image, labels):
    """The picture dimmed, with each object tinted its colour."""
    import numpy as np
    from PIL import Image

    photo = np.asarray(image.convert("RGB"), dtype=np.float32)
    if labels is None or not labels.any():
        return Image.fromarray((photo * 0.55).astype(np.uint8))
    table = np.array([(0, 0, 0)] + colours(int(labels.max())), dtype=np.float32)
    colour = table[labels]
    inside = (labels > 0)[..., None]
    mixed = np.where(inside, photo * 0.45 + colour * 0.55, photo * 0.55)
    return Image.fromarray(mixed.astype(np.uint8))


def cutout(image, labels):
    """The picture with everything outside the objects transparent."""
    import numpy as np
    from PIL import Image

    rgba = image.convert("RGBA")
    alpha = np.zeros((image.height, image.width), dtype=np.uint8) if labels is None else (labels > 0).astype(np.uint8) * 255
    rgba.putalpha(Image.fromarray(alpha))
    return rgba


def data_url(img, max_side=1600):
    """A PNG data URL, scaled down so a big picture stays a few MB."""
    img = img.copy()
    img.thumbnail((max_side, max_side))
    buf = io.BytesIO()
    img.save(buf, "PNG", optimize=False)
    return "data:image/png;base64," + base64.b64encode(buf.getvalue()).decode()


# ── models ──────────────────────────────────────────────────────────────────
class Engine:
    """The real models, behind the two calls the server makes.

    find(image, key, prompts, box, threshold) and click(image, key, points,
    box) each return a list of {"prompt", "score", "mask"}, mask a boolean
    numpy array at the image's size. key names the picture's bytes, for the
    encoder cache. Tests pass a fake with the same methods.
    """

    def __init__(self, device="auto", dtype="auto"):
        self.want = device
        self.want_dtype = dtype
        self.device = None
        self.dtype = None
        self.models = {}
        self.cache = OrderedDict()  # (model, key) -> encoder output

    def pick_device(self):
        import torch

        if self.want != "auto":
            return self.want
        if torch.cuda.is_available():
            return "cuda"
        if torch.backends.mps.is_available():
            return "mps"
        return "cpu"

    def download(self):
        import torch
        from huggingface_hub import snapshot_download

        log(f"fetching {MODEL}")
        # model.safetensors only: the repo also carries sam3.pt, the same
        # weights for Meta's own code, another 3.4 GB.
        snapshot_download(MODEL, allow_patterns=["*.json", "*.txt", "model.safetensors"])
        self.device = self.pick_device()
        names = {"float16": torch.float16, "bfloat16": torch.bfloat16, "float32": torch.float32}
        if self.want_dtype == "auto":
            self.dtype = torch.float32 if self.device == "cpu" else torch.float16
        else:
            self.dtype = names[self.want_dtype]

    def loaded(self):
        return sorted(self.models)

    def _load(self, key):
        if key in self.models:
            return self.models[key]
        import torch
        from transformers import Sam3Model, Sam3Processor, Sam3TrackerModel, Sam3TrackerProcessor

        t0 = time.time()
        if key == "find":
            proc = Sam3Processor.from_pretrained(MODEL)
            model = Sam3Model.from_pretrained(MODEL)
        else:
            proc = Sam3TrackerProcessor.from_pretrained(MODEL)
            model = Sam3TrackerModel.from_pretrained(MODEL)
        model = model.to(self.device, self.dtype).eval()
        self.models[key] = (proc, model)
        self._share_backbone()
        log(f"loaded {key} on {self.device} in {time.time() - t0:.1f}s")
        return self.models[key]

    def _share_backbone(self):
        """Point both models at one copy of the image encoder's ViT.

        Both load it from the same weights (the tracker maps
        detector_model.vision_encoder.backbone onto its own), so one copy is
        enough and saves about a gigabyte.
        """
        if "find" not in self.models or "click" not in self.models:
            return
        mine = self.models["find"][1].vision_encoder.backbone
        theirs = self.models["click"][1].vision_encoder
        if type(theirs.backbone) is type(mine) and theirs.backbone is not mine:
            theirs.backbone = mine

    def unload(self):
        self.cache.clear()
        if not self.models:
            return
        self.models.clear()
        import gc

        import torch

        gc.collect()
        if self.device == "mps":
            torch.mps.empty_cache()
        elif self.device == "cuda":
            torch.cuda.empty_cache()

    def _encoded(self, which, key, compute):
        """The encoder's output for this picture, from the cache when there."""
        k = (which, key)
        if k in self.cache:
            self.cache.move_to_end(k)
            return self.cache[k]
        value = compute()
        self.cache[k] = value
        while len(self.cache) > CACHE:
            self.cache.popitem(last=False)
        return value

    def find(self, image, key, prompts, box, threshold):
        """Every instance of each prompt, with box as an extra example."""
        import torch

        # inference_mode for the whole call, the encoder included: the server
        # answers each request on its own thread, and set_grad_enabled(False)
        # holds only for the thread that called it. With autograd on, each
        # cached encoder output kept its whole graph, gigabytes per picture.
        with torch.inference_mode():
            return self._find(image, key, prompts, box, threshold)

    def _find(self, image, key, prompts, box, threshold):
        import torch

        proc, model = self._load("find")
        pixels = proc(images=image, return_tensors="pt")
        vision = self._encoded("find", key, lambda: model.get_vision_features(
            pixel_values=pixels["pixel_values"].to(self.device, self.dtype)))
        size = [(image.height, image.width)]
        found = []
        for prompt in prompts:
            args = {"text": prompt, "return_tensors": "pt"}
            if box:
                args.update(images=image, input_boxes=[[box]], input_boxes_labels=[[1]])
            inputs = proc(**args)
            extra = {}
            if box:
                extra = {"input_boxes": inputs["input_boxes"].to(self.device, self.dtype),
                         "input_boxes_labels": inputs["input_boxes_labels"].to(self.device)}
            with torch.inference_mode():
                out = model(vision_embeds=vision, input_ids=inputs["input_ids"].to(self.device),
                            attention_mask=inputs["attention_mask"].to(self.device), **extra)
            for name in ("pred_masks", "pred_boxes", "pred_logits", "presence_logits"):
                if getattr(out, name, None) is not None:
                    setattr(out, name, getattr(out, name).float())
            r = proc.post_process_instance_segmentation(out, threshold=threshold, mask_threshold=0.5,
                                                        target_sizes=size)[0]
            for mask, score in zip(r["masks"].cpu().numpy(), r["scores"].cpu().tolist()):
                if mask.any():
                    found.append({"prompt": prompt, "score": score, "mask": mask.astype(bool)})
        found.sort(key=lambda f: -f["score"])
        return found[:MAX_OBJECTS]

    def click(self, image, key, points, box):
        """The one object the clicks and the box point at."""
        import torch

        with torch.inference_mode():
            return self._click(image, key, points, box)

    def _click(self, image, key, points, box):
        import torch

        proc, model = self._load("click")
        args = {"images": image, "return_tensors": "pt"}
        if points:
            args["input_points"] = [[[[p[0], p[1]] for p in points]]]
            args["input_labels"] = [[[p[2] for p in points]]]
        if box:
            args["input_boxes"] = [[box]]
        inputs = proc(**args)
        embeddings = self._encoded("click", key, lambda: model.get_image_embeddings(
            pixel_values=inputs["pixel_values"].to(self.device, self.dtype)))
        prompt = {k: inputs[k].to(self.device, self.dtype) for k in ("input_points", "input_boxes") if k in inputs}
        if "input_labels" in inputs:
            prompt["input_labels"] = inputs["input_labels"].to(self.device)
        # One click is ambiguous (the handle, the mug, the table?): ask for
        # three masks and keep the one the model rates best.
        multimask = len(points) == 1 and not box
        with torch.inference_mode():
            out = model(image_embeddings=embeddings, multimask_output=multimask, **prompt)
        masks = proc.post_process_masks(out.pred_masks.float().cpu(), inputs["original_sizes"])[0][0]
        scores = out.iou_scores.float().cpu()[0, 0]
        best = int(scores.argmax())
        label = "click" if points else "box"
        return [{"prompt": label, "score": float(scores[best]), "mask": masks[best].numpy().astype(bool)}]


# ── server ──────────────────────────────────────────────────────────────────
class State:
    def __init__(self, engine):
        self.engine = engine
        self.lock = threading.Lock()  # one job at a time: one GPU, one copy of each model
        self.ready = False
        self.error = None
        self.busy = False
        self.last = time.time()
        self.jobs = 0

    def health(self):
        return {
            "ready": self.ready,
            "error": self.error,
            "model": MODEL,
            "device": self.engine.device,
            "dtype": str(getattr(self.engine, "dtype", None) or "").replace("torch.", "") or None,
            "loaded": self.engine.loaded(),
            "busy": self.busy,
            "jobs": self.jobs,
        }

    def prepare(self, retry=None):
        """Download the weights; on failure, try again every `retry` seconds.

        The retry is for the gated repo: once the license is accepted and
        `hf auth login` has run, the server comes up without a restart.
        """
        retry = RETRY_SECS if retry is None else retry
        while True:
            try:
                self.engine.download()
                self.error = None
                self.ready = True
                log(f"ready on {self.engine.device}")
                return
            except Exception as e:  # noqa: BLE001 - reported on /health and every request
                self.error = gated_hint(f"{type(e).__name__}: {e}")
                log(f"download failed: {self.error}")
            if retry <= 0:
                return
            time.sleep(retry)

    def reap(self):
        while True:
            time.sleep(15)
            if IDLE_SECS <= 0:
                continue
            with self.lock:
                if self.engine.loaded() and time.time() - self.last > IDLE_SECS:
                    self.engine.unload()
                    log(f"unloaded after {int(IDLE_SECS)}s idle")

    def run(self, job):
        from PIL import Image, ImageOps

        try:
            data = Path(job["path"]).read_bytes()
            image = ImageOps.exif_transpose(Image.open(io.BytesIO(data))).convert("RGB")
        except (OSError, Image.DecompressionBombError) as e:
            raise UnreadableImage(str(e)) from None
        key = hashlib.sha256(data).hexdigest()
        for x, y, _ in job["points"]:
            if not (0 <= x < image.width and 0 <= y < image.height):
                raise BadRequest(f"point {x:g},{y:g} is outside the {image.width}x{image.height} picture")
        with self.lock:
            self.busy = True
            t0 = time.time()
            try:
                if job["mode"] == "find":
                    found = self.engine.find(image, key, job["text"], job["box"], job["threshold"])
                else:
                    found = self.engine.click(image, key, job["points"], job["box"])
            finally:
                self.busy = False
                self.last = time.time()
                self.jobs += 1
        seconds = round(time.time() - t0, 2)
        labels = label_map([f["mask"] for f in found], [f["score"] for f in found])
        result = {"mode": job["mode"], "objects": objects_json(found), "masks": None, "cutout": None,
                  "image": job["path"], "width": image.width, "height": image.height, "seconds": seconds}
        if labels is not None:
            os.makedirs(job["out"], exist_ok=True)
            base = os.path.join(job["out"], job["stem"])
            result["masks"] = f"{base}.masks.png"
            Image.fromarray(labels).save(result["masks"])
            if job["cutout"]:
                result["cutout"] = f"{base}.cutout.png"
                cutout(image, labels).save(result["cutout"])
        if job["inline"]:
            result["preview"] = data_url(tint(image, labels))
            if job["cutout"]:
                result["cutout_image"] = data_url(cutout(image, labels))
        return result


def gated_hint(error):
    """The download error, with what to do when the repo is gated."""
    if any(s in error for s in ("GatedRepo", "401", "403", "gated", "restricted")):
        return (f"{error} -- {MODEL} is gated: accept its license at https://huggingface.co/{MODEL}, "
                f"and run `hf auth login`; the server tries again every {RETRY_SECS:g}s")
    return error


def make_handler(state):
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt, *args):
            pass

        def _send(self, code, body, ctype="application/json"):
            data = body if isinstance(body, bytes) else body.encode()
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)

        def _json(self, code, obj):
            self._send(code, json.dumps(obj))

        def _text(self, code, msg):
            self._send(code, msg + "\n", "text/plain; charset=utf-8")

        def _loopback(self):
            host = (self.headers.get("Host") or "").rsplit(":", 1)[0].strip("[]")
            if host in ("127.0.0.1", "localhost", "::1"):
                return True
            self._text(403, "loopback only")
            return False

        def _same_origin(self):
            origin = self.headers.get("Origin")
            if origin is None:
                return True
            port = self.server.server_address[1]
            if origin in (f"http://127.0.0.1:{port}", f"http://localhost:{port}", f"http://[::1]:{port}"):
                return True
            self._text(403, f"cross-site request refused: {origin}")
            return False

        def do_GET(self):
            if not self._loopback():
                return
            path = urlparse(self.path).path
            if path == "/health":
                self._json(200, state.health())
            elif path in ("/", "/index.html"):
                self._send(200, PAGE_HTML.read_bytes(), "text/html; charset=utf-8")
            else:
                self._text(404, "not found")

        def do_POST(self):
            if not self._loopback() or not self._same_origin():
                return
            url = urlparse(self.path)
            ctype = (self.headers.get("Content-Type") or "").split(";")[0].strip().lower()
            upload = ctype.startswith("image/") or ctype == "application/octet-stream"
            length = int(self.headers.get("Content-Length") or 0)
            if length > (MAX_UPLOAD if upload else MAX_BODY):
                self._text(413, "image too large" if upload else "body too large: send a path, or the image as image/*")
                return
            body = self.rfile.read(length)
            if url.path == "/unload":
                with state.lock:
                    state.engine.unload()
                self._json(200, state.health())
                return
            if url.path != "/segment":
                self._text(404, "not found")
                return
            if state.error:
                self._text(503, f"weights failed to download: {state.error}")
                return
            if not state.ready:
                self._text(503, "still downloading the weights; see /health")
                return
            tmp = None
            try:
                query = parse_qs(url.query)
                if upload:
                    if not body:
                        raise BadRequest("empty image")
                    tmp = tempfile.mkdtemp(prefix="sam3-")
                    path = os.path.join(tmp, upload_name(self.headers.get("X-Filename")))
                    with open(path, "wb") as f:
                        f.write(body)
                    query.pop("out", None)
                    job = parse_request(path.encode(), "text/plain", query)
                    job["inline"] = True
                    result = state.run(job)
                    # The folder goes away below: answer the pictures, not paths into it.
                    for k in ("image", "masks", "cutout"):
                        result[k] = None
                    shutil.rmtree(tmp, ignore_errors=True)
                    tmp = None
                else:
                    job = parse_request(body, self.headers.get("Content-Type"), query)
                    result = state.run(job)
                self._json(200, result)
            except UnreadableImage as e:
                self._text(400, f"not an image this server can read: {e}")
            except BadRequest as e:
                self._text(400, str(e))
            except Exception as e:  # noqa: BLE001
                log(f"segment failed: {type(e).__name__}: {e}")
                self._text(500, f"{type(e).__name__}: {e}")
            finally:
                if tmp:
                    shutil.rmtree(tmp, ignore_errors=True)

    return Handler


def serve(state, port=PORT):
    return ThreadingHTTPServer((HOST, port), make_handler(state))


def main():
    if DTYPE not in ("auto", "float16", "bfloat16", "float32"):
        sys.exit(f"SAM3_DTYPE takes auto, float16, bfloat16 or float32, not {DTYPE}")
    os.environ.setdefault("PYTORCH_ENABLE_MPS_FALLBACK", "1")
    state = State(Engine(DEVICE, DTYPE))
    httpd = serve(state)
    threading.Thread(target=state.prepare, daemon=True).start()
    threading.Thread(target=state.reap, daemon=True).start()
    log(f"listening on {HOST}:{PORT}")
    import signal

    signal.signal(signal.SIGTERM, lambda *_: threading.Thread(target=httpd.shutdown).start())
    httpd.serve_forever()


if __name__ == "__main__":
    main()
