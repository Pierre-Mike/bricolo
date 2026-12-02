#!/usr/bin/env python3
# /// script
# requires-python = ">=3.12"
# dependencies = [
#   "torch>=2.7",
#   "torchvision>=0.22",
#   "transformers>=5.24,<6",
#   "timm>=1.0",
#   "pillow>=11",
#   "numpy>=2",
# ]
# ///
# Sapiens2 server: Meta's human-centric vision models, body-part segmentation
# and 308-point pose, on 127.0.0.1:8805.
#
#   GET  /        -> drop page: send a photo, see the parts and the joints
#   GET  /health  -> JSON {ready, device, size, tasks, loaded, busy, error}
#   POST /seg     -> JSON. Body: an absolute image path (plain text), or
#                    {"path": ..., "out": ..., "cutout": true, "keep": [...]}.
#                    Writes <stem>.seg.png (one byte per pixel, the class id)
#                    and, with cutout, <stem>.mask.png and <stem>.cutout.png
#                    (the image with every other class transparent).
#                    ?cutout=1  ?keep=hair,face_neck  ?out=/abs/dir
#   POST /pose    -> JSON: each person found, with a box and named keypoints
#                    {"name": [x, y, score]}. ?set=body (24 points; default
#                    all 308)  ?min_score=0.3  ?draw=1 writes <stem>.pose.png
#   POST /live/seg   body: a camera frame (image/jpeg) -> the class of each
#                    pixel at SAPIENS2_LIVE_SIZE, one byte each, row by row;
#                    X-Width and X-Height give the size. For the page's live view.
#   POST /live/pose  body: a camera frame -> JSON, one person filling the frame
#                    ?set=body  ?min_score=0.3
#   POST /unload  -> drop the loaded models now
#
# /seg and /pose also take the image itself as the body (Content-Type image/*,
# X-Filename to name it), which is what the page sends. The server then works
# in a temporary folder, deletes it after, and answers the pictures inline as
# data URLs: "preview" (parts in colour, or the joints drawn) and, with cutout,
# "cutout_image". ?inline=1 adds the same to a call by path.
#
# The weights come from Hugging Face (facebook/sapiens2-<task>-<size>, and
# facebook/detr-resnet-101-dc5 to find people for pose). The server downloads
# them at start and answers {"ready": false} until they are on disk: 1.6 GB per
# task at 0.4b. A model loads on its first request and goes away after
# SAPIENS2_IDLE_SECS without one, so the server costs little while idle.
#
# Live calls trade a little accuracy for speed: the model reads the frame at
# 512x384 instead of 1024x768 (98% of pixels get the same class), pose skips
# the person detector and the sub-pixel refinement, and the browser colours the
# class map itself. On an M2 Max that is about 5 frames a second for parts and
# 3 for pose.
#
# Device: SAPIENS2_DEVICE=auto picks cuda, then mps (Apple Silicon), then cpu.
# SAPIENS2_DTYPE=auto runs float16 on a GPU, a third faster than float32 on mps,
# and float32 on the cpu.
# Sapiens2 is written for CUDA; on mps, PYTORCH_ENABLE_MPS_FALLBACK runs any op
# Metal lacks on the CPU instead of failing.
#
# The models are under Meta's Sapiens2 License, which forbids surveillance,
# biometric identification and inferring sensitive traits. This server only
# reports body parts and joint positions, never who someone is.
#
# Binds 127.0.0.1 only and refuses a Host header that is not loopback, so a web
# page cannot reach it through DNS rebinding. A POST that carries an Origin
# other than this server's is refused too: a browser adds Origin to every
# cross-site POST, so another site cannot make it write files; scripts, curl
# and plugins send none.
import base64
import io
import json
import os
import shutil
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

HOST = "127.0.0.1"
PORT = int(os.environ.get("SIDECAR_PORT") or os.environ.get("SAPIENS2_PORT", "8805"))
SIZE = os.environ.get("SAPIENS2_SIZE", "0.4b")
TASKS = [t.strip() for t in os.environ.get("SAPIENS2_TASKS", "seg,pose").split(",") if t.strip()]
DEVICE = os.environ.get("SAPIENS2_DEVICE", "auto")
IDLE_SECS = float(os.environ.get("SAPIENS2_IDLE_SECS", "600"))
DETECTOR = os.environ.get("SAPIENS2_DETECTOR", "facebook/detr-resnet-101-dc5")
PERSON_THRESHOLD = float(os.environ.get("SAPIENS2_PERSON_THRESHOLD", "0.5"))
DTYPE = os.environ.get("SAPIENS2_DTYPE", "auto")
LIVE_SIZE = tuple(int(v) for v in os.environ.get("SAPIENS2_LIVE_SIZE", "512x384").split("x"))  # height x width
MAX_BODY = 64 * 1024
MAX_UPLOAD = 40 * 1024 * 1024
DRAW_MIN_SCORE = 0.3

SIZES = ("0.4b", "0.8b", "1b", "5b")
IMAGE_EXT = {".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".tif", ".tiff"}
KNOWN_TASKS = ("seg", "pose")

HERE = Path(__file__).resolve().parent
PAGE_HTML = HERE / "page.html"

# docs/SEG.md in the Sapiens2 repository, lower-cased.
SEG_CLASSES = [
    "background", "apparel", "eyeglass", "face_neck", "hair", "left_foot",
    "left_hand", "left_lower_arm", "left_lower_leg", "left_shoe", "left_sock",
    "left_upper_arm", "left_upper_leg", "lower_clothing", "right_foot",
    "right_hand", "right_lower_arm", "right_lower_leg", "right_shoe",
    "right_sock", "right_upper_arm", "right_upper_leg", "torso",
    "upper_clothing", "lower_lip", "upper_lip", "lower_teeth", "upper_teeth",
    "tongue",
]

# sapiens/pose/configs/_base_/keypoints308.py in the Sapiens2 repository.
KEYPOINTS = json.loads((HERE / "keypoints308.json").read_text())
# The joints most callers want: face, shoulders to toes, wrists and neck.
BODY = list(range(21)) + [KEYPOINTS.index(n) for n in ("right_wrist", "left_wrist", "neck")]


def log(msg):
    print(f"[sapiens2] {msg}", flush=True)


class BadRequest(Exception):
    """The caller's mistake: answered with 400 and the message."""


class UnreadableImage(Exception):
    """Pillow could not open the file: answered with 400."""


# ── requests ────────────────────────────────────────────────────────────────
def _truthy(v):
    return str(v).strip().lower() in ("1", "true", "yes", "on")


def parse_request(body, content_type, query):
    """One job from a POST: the image path and its options.

    The body is the path as plain text, which is what a Lua script can send, or
    a JSON object. Options come from the query string or the JSON keys; JSON
    wins when both name one.
    """
    opts = {k: v[-1] for k, v in query.items()}
    text = body.decode("utf-8", "replace").strip()
    if (content_type or "").startswith("application/json") or text.startswith("{"):
        try:
            data = json.loads(text)
        except json.JSONDecodeError as e:
            raise BadRequest(f"body is not JSON: {e}") from None
        if not isinstance(data, dict):
            raise BadRequest("JSON body must be an object")
        opts.update(data)
        path = data.get("path", "")
    else:
        path = text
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
    keep = opts.get("keep") or []
    if isinstance(keep, str):
        keep = [k for k in keep.split(",") if k.strip()]
    try:
        min_score = float(opts.get("min_score", 0.0))
    except ValueError:
        raise BadRequest(f"min_score is not a number: {opts.get('min_score')}") from None
    point_set = str(opts.get("set", "all"))
    if point_set not in ("all", "body"):
        raise BadRequest(f"set must be all or body, not {point_set}")
    return {
        "path": path,
        "out": out,
        "stem": Path(path).stem,
        "cutout": _truthy(opts.get("cutout", False)),
        "keep": class_ids(keep),
        "min_score": min_score,
        "set": point_set,
        "draw": _truthy(opts.get("draw", False)),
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


def class_ids(names):
    """Class ids for names from SEG_CLASSES; every class but background if none."""
    if not names:
        return list(range(1, len(SEG_CLASSES)))
    ids = []
    for n in names:
        n = str(n).strip().lower()
        if n not in SEG_CLASSES:
            raise BadRequest(f"unknown class {n}; one of: {', '.join(SEG_CLASSES)}")
        ids.append(SEG_CLASSES.index(n))
    return ids


# ── results ─────────────────────────────────────────────────────────────────
def seg_summary(labels):
    """The classes present, largest first, as {id, name, fraction}."""
    import numpy as np

    counts = np.bincount(labels.reshape(-1), minlength=len(SEG_CLASSES))
    total = int(counts.sum()) or 1
    found = [
        {"id": i, "name": SEG_CLASSES[i], "fraction": round(int(c) / total, 4)}
        for i, c in enumerate(counts) if c and i < len(SEG_CLASSES)
    ]
    return sorted(found, key=lambda c: -c["fraction"])


def write_seg(image, labels, job):
    """Write the label map, and the mask and cutout when asked. Returns paths."""
    import numpy as np
    from PIL import Image

    os.makedirs(job["out"], exist_ok=True)
    base = os.path.join(job["out"], job["stem"])
    paths = {"labels": f"{base}.seg.png", "mask": None, "cutout": None}
    Image.fromarray(labels.astype(np.uint8)).save(paths["labels"])
    if job["cutout"]:
        mask = np.isin(labels, job["keep"]).astype(np.uint8) * 255
        paths["mask"] = f"{base}.mask.png"
        paths["cutout"] = f"{base}.cutout.png"
        Image.fromarray(mask).save(paths["mask"])
        cutout_image(image, labels, job["keep"]).save(paths["cutout"])
    return paths


def palette():
    """One colour per class, spread round the hue circle; background is black."""
    import colorsys

    colours = [(0, 0, 0)]
    for i in range(1, len(SEG_CLASSES)):
        r, g, b = colorsys.hsv_to_rgb((i * 0.618034) % 1.0, 0.75, 0.95)
        colours.append((round(r * 255), round(g * 255), round(b * 255)))
    return colours


def color_overlay(image, labels):
    """The photo with each body part tinted its class colour."""
    import numpy as np
    from PIL import Image

    colours = np.array(palette(), dtype=np.uint8)[labels.clip(0, len(SEG_CLASSES) - 1)]
    photo = np.asarray(image.convert("RGB"), dtype=np.float32)
    part = (labels > 0)[..., None]
    mixed = np.where(part, photo * 0.4 + colours * 0.6, photo * 0.55)
    return Image.fromarray(mixed.astype(np.uint8))


def cutout_image(image, labels, keep):
    import numpy as np
    from PIL import Image

    mask = np.isin(labels, keep).astype(np.uint8) * 255
    rgba = image.convert("RGBA")
    rgba.putalpha(Image.fromarray(mask))
    return rgba


def data_url(img, max_side=1600):
    """A PNG data URL, scaled down so a big photo stays a few MB."""
    img = img.copy()
    img.thumbnail((max_side, max_side))
    buf = io.BytesIO()
    img.save(buf, "PNG", optimize=False)
    return "data:image/png;base64," + base64.b64encode(buf.getvalue()).decode()


def nms(boxes, scores, iou=0.3):
    """Indices of the boxes to keep, best first: greedy non-maximum suppression."""
    order = sorted(range(len(boxes)), key=lambda i: -scores[i])
    keep = []
    for i in order:
        if all(_iou(boxes[i], boxes[j]) <= iou for j in keep):
            keep.append(i)
    return keep


def _iou(a, b):
    x1, y1 = max(a[0], b[0]), max(a[1], b[1])
    x2, y2 = min(a[2], b[2]), min(a[3], b[3])
    inter = max(0.0, x2 - x1) * max(0.0, y2 - y1)
    union = (a[2] - a[0]) * (a[3] - a[1]) + (b[2] - b[0]) * (b[3] - b[1]) - inter
    return inter / union if union > 0 else 0.0


def person_json(bbox, score, points, scores, job):
    """One person: box, detector score and the named keypoints kept."""
    indices = BODY if job["set"] == "body" else range(len(KEYPOINTS))
    keypoints = {}
    for i in indices:
        s = float(scores[i])
        if s >= job["min_score"]:
            keypoints[KEYPOINTS[i]] = [round(float(points[i][0]), 1), round(float(points[i][1]), 1), round(s, 3)]
    return {
        "bbox": [round(float(v), 1) for v in bbox],
        "score": None if score is None else round(float(score), 3),
        "keypoints": keypoints,
    }


def draw_pose(image, people):
    from PIL import ImageDraw

    canvas = image.convert("RGB")
    d = ImageDraw.Draw(canvas)
    r = max(2, round(max(canvas.size) / 300))
    for p in people:
        d.rectangle(p["bbox"], outline=(242, 104, 34), width=r)
        for x, y, score in p["keypoints"].values():
            if score < DRAW_MIN_SCORE:  # a joint out of frame gets a guess with a low score
                continue
            d.ellipse([x - r, y - r, x + r, y + r], fill=(27, 39, 97), outline=(255, 255, 255))
    return canvas


# ── models ──────────────────────────────────────────────────────────────────
def repo(task):
    return f"facebook/sapiens2-{task}-{SIZE}"


class Engine:
    """The real models, behind the three calls the handler makes.

    Tests pass a fake with the same methods, so nothing here runs in them.
    """

    def __init__(self, device="auto", dtype="auto"):
        self.want = device
        self.want_dtype = dtype
        self.device = None
        self.dtype = None
        self.models = {}
        self.live_procs = {}

    def pick_device(self):
        import torch

        if self.want != "auto":
            return self.want
        if torch.cuda.is_available():
            return "cuda"
        if torch.backends.mps.is_available():
            return "mps"
        return "cpu"

    def download(self, tasks):
        from huggingface_hub import snapshot_download

        files = ["*.json", "model.safetensors"]
        for t in tasks:
            log(f"fetching {repo(t)}")
            snapshot_download(repo(t), allow_patterns=files)
        if "pose" in tasks:
            log(f"fetching {DETECTOR}")
            snapshot_download(DETECTOR, allow_patterns=files)
        self.device = self.pick_device()
        import torch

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
        from transformers import (
            AutoImageProcessor,
            DetrForObjectDetection,
            DetrImageProcessor,
            Sapiens2ForPoseEstimation,
            Sapiens2ForSemanticSegmentation,
        )

        t0 = time.time()
        if key == "detector":
            proc = DetrImageProcessor.from_pretrained(DETECTOR)
            model = DetrForObjectDetection.from_pretrained(DETECTOR)
        else:
            # AutoModel gives the bare backbone, without the task's head.
            head = {"seg": Sapiens2ForSemanticSegmentation, "pose": Sapiens2ForPoseEstimation}[key]
            proc = AutoImageProcessor.from_pretrained(repo(key))
            model = head.from_pretrained(repo(key)).to(dtype=self.dtype)
        model = model.to(self.device).eval()
        torch.set_grad_enabled(False)
        self.models[key] = (proc, model)
        log(f"loaded {key} on {self.device} in {time.time() - t0:.1f}s")
        return self.models[key]

    def unload(self):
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

    def segment(self, image):
        """Class id per pixel, at the image's size, as a numpy array."""
        import torch

        proc, model = self._load("seg")
        inputs = proc(image, return_tensors="pt").to(self.device, self.dtype)
        with torch.inference_mode():
            out = model(**inputs)
        out.logits = out.logits.float()
        size = [(image.height, image.width)]
        return proc.post_process_semantic_segmentation(out, target_sizes=size)[0].cpu().numpy()

    def people(self, image):
        """Boxes (x1, y1, x2, y2) and scores of the people DETR finds."""
        import torch

        proc, model = self._load("detector")
        inputs = proc(images=image, return_tensors="pt").to(self.device)
        with torch.inference_mode():
            out = model(**inputs)
        size = torch.tensor([[image.height, image.width]], device=self.device)
        r = proc.post_process_object_detection(out, target_sizes=size, threshold=PERSON_THRESHOLD)[0]
        person = r["labels"] == 1  # COCO label 1 is "person"
        return r["boxes"][person].cpu().tolist(), r["scores"][person].cpu().tolist()

    def pose(self, image, boxes):
        """Keypoints (308 x 2) and scores (308) for each box (x1, y1, x2, y2)."""
        import torch

        proc, model = self._load("pose")
        xywh = [[b[0], b[1], b[2] - b[0], b[3] - b[1]] for b in boxes]
        inputs = proc(image, boxes=[xywh], return_tensors="pt").to(self.device, self.dtype)
        with torch.inference_mode():
            out = model(**inputs)
        out.heatmaps = out.heatmaps.float()
        found = proc.post_process_pose_estimation(out, boxes=[xywh])[0]
        return [(p["keypoints"].cpu().numpy(), p["scores"].cpu().numpy()) for p in found]


    def _live_proc(self, key):
        """The task's processor, sized for live frames."""
        if key not in self.live_procs:
            from transformers import AutoImageProcessor

            proc = AutoImageProcessor.from_pretrained(repo(key))
            proc.size = {"height": LIVE_SIZE[0], "width": LIVE_SIZE[1]}
            self.live_procs[key] = proc
        return self.live_procs[key]

    def live_seg(self, image):
        """Class per pixel at LIVE_SIZE, as a uint8 numpy array (height x width)."""
        import torch

        _, model = self._load("seg")
        x = self._live_proc("seg")(image, return_tensors="pt")["pixel_values"].to(self.device, self.dtype)
        with torch.inference_mode():
            labels = model(pixel_values=x).logits[0].argmax(0)
        return labels.to(torch.uint8).cpu().numpy()

    def live_pose(self, image):
        """Keypoints and scores for one person filling the frame.

        The peak of each heatmap, without the sub-pixel refinement, which costs
        more than the model itself on 308 heatmaps.
        """
        import torch
        from transformers.models.sapiens2.image_processing_sapiens2 import (
            box_xywh_to_cxcywh,
            boxes_to_crop_params,
        )

        _, model = self._load("pose")
        box = [0.0, 0.0, float(image.width), float(image.height)]
        x = self._live_proc("pose")(image, boxes=[[box]], return_tensors="pt")["pixel_values"]
        with torch.inference_mode():
            heatmaps = model(pixel_values=x.to(self.device, self.dtype)).heatmaps[0].float()
            k, h, w = heatmaps.shape
            scores, idx = heatmaps.reshape(k, -1).max(1)
            peaks = torch.stack([idx % w, idx // w], 1).float().cpu()
        center, scale = boxes_to_crop_params(box_xywh_to_cxcywh(torch.tensor([box])), output_size=LIVE_SIZE)
        points = peaks / torch.tensor([w - 1.0, h - 1.0]) * scale + center - 0.5 * scale
        return points.numpy(), scores.cpu().numpy()


# ── server ──────────────────────────────────────────────────────────────────
class State:
    def __init__(self, engine, tasks):
        self.engine = engine
        self.tasks = tasks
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
            "device": self.engine.device,
            "dtype": str(getattr(self.engine, "dtype", None) or "").replace("torch.", "") or None,
            "live_size": list(LIVE_SIZE),
            "size": SIZE,
            "tasks": self.tasks,
            "loaded": self.engine.loaded(),
            "busy": self.busy,
            "jobs": self.jobs,
        }

    def prepare(self):
        try:
            self.engine.download(self.tasks)
            self.ready = True
            log(f"ready: {', '.join(self.tasks)} at {SIZE} on {self.engine.device}")
        except Exception as e:  # noqa: BLE001 - reported on /health and every request
            self.error = f"{type(e).__name__}: {e}"
            log(f"download failed: {self.error}")

    def reap(self):
        while True:
            time.sleep(15)
            if IDLE_SECS <= 0:
                continue
            with self.lock:
                if self.engine.loaded() and time.time() - self.last > IDLE_SECS:
                    self.engine.unload()
                    log(f"unloaded after {int(IDLE_SECS)}s idle")

    def run(self, task, job):
        from PIL import Image, ImageOps

        with self.lock:
            self.busy = True
            t0 = time.time()
            try:
                try:
                    image = ImageOps.exif_transpose(Image.open(job["path"])).convert("RGB")
                except (OSError, Image.DecompressionBombError) as e:
                    raise UnreadableImage(str(e)) from None
                result = self.seg(image, job) if task == "seg" else self.pose(image, job)
            finally:
                self.busy = False
                self.last = time.time()
                self.jobs += 1
        result.update({"image": job["path"], "width": image.width, "height": image.height,
                       "seconds": round(time.time() - t0, 2)})
        return result

    def live(self, task, data, opts):
        """One camera frame: (body, content type, extra headers)."""
        from PIL import Image

        try:
            image = Image.open(io.BytesIO(data)).convert("RGB")
        except (OSError, Image.DecompressionBombError) as e:
            raise UnreadableImage(str(e)) from None
        with self.lock:
            self.busy = True
            t0 = time.time()
            try:
                if task == "seg":
                    labels = self.engine.live_seg(image)
                else:
                    points, scores = self.engine.live_pose(image)
            finally:
                self.busy = False
                self.last = time.time()
                self.jobs += 1
        ms = str(round((time.time() - t0) * 1000))
        if task == "seg":
            h, w = labels.shape
            return labels.tobytes(), "application/octet-stream", {"X-Width": str(w), "X-Height": str(h), "X-Ms": ms}
        bbox = [0.0, 0.0, image.width - 1.0, image.height - 1.0]
        body = {"people": [person_json(bbox, None, points, scores, opts)], "width": image.width,
                "height": image.height, "ms": int(ms)}
        return json.dumps(body).encode(), "application/json", {"X-Ms": ms}

    def seg(self, image, job):
        labels = self.engine.segment(image)
        result = {**write_seg(image, labels, job), "classes": seg_summary(labels)}
        if job["inline"]:
            result["preview"] = data_url(color_overlay(image, labels))
            if job["cutout"]:
                result["cutout_image"] = data_url(cutout_image(image, labels, job["keep"]))
        return result

    def pose(self, image, job):
        boxes, scores = self.engine.people(image)
        keep = nms(boxes, scores)
        boxes, scores = [boxes[i] for i in keep], [scores[i] for i in keep]
        if not boxes:
            # No one found: let the pose model look at the whole frame, as the
            # Sapiens2 demo does. score None says no detector backed it.
            boxes, scores = [[0.0, 0.0, image.width - 1.0, image.height - 1.0]], [None]
        found = self.engine.pose(image, boxes)
        people = [person_json(b, s, pts, sc, job) for b, s, (pts, sc) in zip(boxes, scores, found)]
        result = {"people": people, "drawn": None}
        if job["draw"] or job["inline"]:
            drawn = draw_pose(image, people)
            if job["draw"]:
                os.makedirs(job["out"], exist_ok=True)
                result["drawn"] = os.path.join(job["out"], f"{job['stem']}.pose.png")
                drawn.save(result["drawn"])
            if job["inline"]:
                result["preview"] = data_url(drawn)
        return result


def make_handler(state):
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, fmt, *args):
            pass

        def _send(self, code, body, ctype="application/json", headers=None):
            data = body if isinstance(body, bytes) else body.encode()
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(data)))
            for k, v in (headers or {}).items():
                self.send_header(k, v)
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

        def _same_origin(self):
            origin = self.headers.get("Origin")
            if origin is None:
                return True
            port = self.server.server_address[1]
            if origin in (f"http://127.0.0.1:{port}", f"http://localhost:{port}", f"http://[::1]:{port}"):
                return True
            self._text(403, f"cross-site request refused: {origin}")
            return False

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
            task = url.path.strip("/")
            live = task.startswith("live/")
            if live:
                task = task[len("live/"):]
            if task not in KNOWN_TASKS:
                self._text(404, "not found")
                return
            if task not in state.tasks:
                self._text(404, f"{task} is off; add it to SAPIENS2_TASKS")
                return
            if state.error:
                self._text(503, f"weights failed to download: {state.error}")
                return
            if not state.ready:
                self._text(503, "still downloading the weights; see /health")
                return
            if live:
                self._live(task, body, parse_qs(url.query))
                return
            tmp = None
            try:
                query = parse_qs(url.query)
                if upload:
                    if not body:
                        raise BadRequest("empty image")
                    tmp = tempfile.mkdtemp(prefix="sapiens2-")
                    path = os.path.join(tmp, upload_name(self.headers.get("X-Filename")))
                    with open(path, "wb") as f:
                        f.write(body)
                    query.pop("out", None)
                    job = parse_request(path.encode(), "text/plain", query)
                    job["inline"] = True
                    result = state.run(task, job)
                    # The folder goes away below: answer the pictures, not paths into it.
                    for key in ("image", "labels", "mask", "cutout", "drawn"):
                        if key in result:
                            result[key] = None
                    shutil.rmtree(tmp, ignore_errors=True)
                    tmp = None
                else:
                    job = parse_request(body, self.headers.get("Content-Type"), query)
                    result = state.run(task, job)
                self._json(200, result)
            except UnreadableImage as e:
                self._text(400, f"not an image this server can read: {e}")
            except BadRequest as e:
                self._text(400, str(e))
            except Exception as e:  # noqa: BLE001
                log(f"{task} failed: {type(e).__name__}: {e}")
                self._text(500, f"{type(e).__name__}: {e}")
            finally:
                if tmp:
                    shutil.rmtree(tmp, ignore_errors=True)

        def _live(self, task, body, query):
            opts = {k: v[-1] for k, v in query.items()}
            try:
                min_score = float(opts.get("min_score", 0.0))
            except ValueError:
                self._text(400, "min_score is not a number")
                return
            job = {"set": "body" if opts.get("set") == "body" else "all", "min_score": min_score}
            if not body:
                self._text(400, "send a camera frame as the body")
                return
            try:
                data, ctype, headers = state.live(task, body, job)
                self._send(200, data, ctype, headers)
            except UnreadableImage as e:
                self._text(400, f"not an image this server can read: {e}")
            except Exception as e:  # noqa: BLE001
                log(f"live {task} failed: {type(e).__name__}: {e}")
                self._text(500, f"{type(e).__name__}: {e}")

    return Handler


def serve(state, port=PORT):
    return ThreadingHTTPServer((HOST, port), make_handler(state))


def main():
    if DTYPE not in ("auto", "float16", "bfloat16", "float32"):
        sys.exit(f"SAPIENS2_DTYPE takes auto, float16, bfloat16 or float32, not {DTYPE}")
    if SIZE not in SIZES:
        sys.exit(f"SAPIENS2_SIZE must be one of {', '.join(SIZES)}, not {SIZE}")
    unknown = [t for t in TASKS if t not in KNOWN_TASKS]
    if unknown or not TASKS:
        sys.exit(f"SAPIENS2_TASKS takes {', '.join(KNOWN_TASKS)}, not {', '.join(unknown) or 'nothing'}")
    os.environ.setdefault("PYTORCH_ENABLE_MPS_FALLBACK", "1")
    state = State(Engine(DEVICE, DTYPE), TASKS)
    httpd = serve(state)
    threading.Thread(target=state.prepare, daemon=True).start()
    threading.Thread(target=state.reap, daemon=True).start()
    log(f"listening on {HOST}:{PORT}")
    import signal

    signal.signal(signal.SIGTERM, lambda *_: threading.Thread(target=httpd.shutdown).start())
    httpd.serve_forever()


if __name__ == "__main__":
    main()
