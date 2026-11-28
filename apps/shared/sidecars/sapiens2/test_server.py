"""Tests for server.py, with a fake engine: no torch, no download, no model.

    uv run --no-project --with numpy --with pillow python -m unittest -v
"""

import json
import os
import tempfile
import threading
import unittest
import urllib.error
import urllib.request

import numpy as np
from PIL import Image

import server


class FakeEngine:
    """Answers like Engine: a fixed label map and one or two people."""

    def __init__(self, people=None, fail=None):
        self.device = "fake"
        self.people_found = people if people is not None else ([[10, 10, 50, 90]], [0.9])
        self.fail = fail
        self.unloads = 0
        self.pose_boxes = None

    def download(self, tasks):
        if self.fail:
            raise RuntimeError(self.fail)

    def loaded(self):
        return []

    def unload(self):
        self.unloads += 1

    def segment(self, image):
        labels = np.zeros((image.height, image.width), dtype=np.int64)
        labels[:, : image.width * 3 // 5] = server.SEG_CLASSES.index("hair")
        labels[: image.height // 4, :] = server.SEG_CLASSES.index("torso")
        return labels

    def people(self, image):
        return self.people_found

    def live_seg(self, image):
        labels = np.zeros((6, 4), dtype=np.uint8)
        labels[2:, 1:3] = server.SEG_CLASSES.index("torso")
        return labels

    def live_pose(self, image):
        n = len(server.KEYPOINTS)
        return np.full((n, 2), 7.0), np.linspace(0, 1, n)

    def pose(self, image, boxes):
        self.pose_boxes = boxes
        n = len(server.KEYPOINTS)
        points = np.stack([np.arange(n), np.arange(n) * 2.0], axis=1)
        scores = np.linspace(0, 1, n)
        return [(points, scores) for _ in boxes]


class Running:
    """A server on a free port around a State, for one test."""

    def __init__(self, state):
        self.httpd = server.serve(state, port=0)
        self.port = self.httpd.server_address[1]
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def raw(self, path, body, ctype="image/jpeg"):
        req = urllib.request.Request(f"http://127.0.0.1:{self.port}{path}", data=body)
        req.add_header("Content-Type", ctype)
        try:
            with urllib.request.urlopen(req) as r:
                return r.status, dict(r.headers), r.read()
        except urllib.error.HTTPError as e:
            return e.code, dict(e.headers), e.read()

    def call(self, path, body=None, ctype="text/plain", host=None, headers=None):
        req = urllib.request.Request(f"http://127.0.0.1:{self.port}{path}", data=body)
        if body is not None:
            req.add_header("Content-Type", ctype)
        if host:
            req.add_header("Host", host)
        for k, v in (headers or {}).items():
            req.add_header(k, v)
        try:
            with urllib.request.urlopen(req) as r:
                return r.status, r.read().decode()
        except urllib.error.HTTPError as e:
            return e.code, e.read().decode()

    def close(self):
        self.httpd.shutdown()
        self.httpd.server_close()


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = self.tmp.name
        self.image = os.path.join(self.dir, "me.jpg")
        Image.new("RGB", (80, 100), (200, 150, 120)).save(self.image)

    def tearDown(self):
        self.tmp.cleanup()

    def start(self, engine=None, tasks=("seg", "pose"), ready=True):
        state = server.State(engine or FakeEngine(), list(tasks))
        if ready:
            state.prepare()
        srv = Running(state)
        self.addCleanup(srv.close)
        return state, srv


class ParseRequest(Base):
    def test_plain_path(self):
        job = server.parse_request(self.image.encode(), "text/plain", {})
        self.assertEqual(job["path"], self.image)
        self.assertEqual(job["out"], self.dir)
        self.assertEqual(job["stem"], "me")
        self.assertFalse(job["cutout"])
        self.assertEqual(job["keep"], list(range(1, 29)))

    def test_json_overrides_query(self):
        body = json.dumps({"path": self.image, "keep": ["hair"], "cutout": True}).encode()
        job = server.parse_request(body, "application/json", {"keep": ["torso"], "set": ["body"]})
        self.assertEqual(job["keep"], [server.SEG_CLASSES.index("hair")])
        self.assertTrue(job["cutout"])
        self.assertEqual(job["set"], "body")

    def test_query_keep_list(self):
        job = server.parse_request(self.image.encode(), "", {"keep": ["Hair,face_neck"], "cutout": ["1"]})
        self.assertEqual(job["keep"], [4, 3])
        self.assertTrue(job["cutout"])

    def test_rejects(self):
        cases = [
            (b"", "absolute image path"),
            (b"me.jpg", "must be absolute"),
            (b"/nope/missing.jpg", "no such file"),
            (b"{not json", "not JSON"),
        ]
        for body, msg in cases:
            with self.subTest(body=body), self.assertRaisesRegex(server.BadRequest, msg):
                server.parse_request(body, "", {})
        with self.assertRaisesRegex(server.BadRequest, "must be an object"):
            server.parse_request(b"[1]", "application/json", {})
        with self.assertRaisesRegex(server.BadRequest, "unknown class"):
            server.parse_request(self.image.encode(), "", {"keep": ["wings"]})
        with self.assertRaisesRegex(server.BadRequest, "set must be"):
            server.parse_request(self.image.encode(), "", {"set": ["face"]})
        with self.assertRaisesRegex(server.BadRequest, "min_score"):
            server.parse_request(self.image.encode(), "", {"min_score": ["high"]})


class Pure(unittest.TestCase):
    def test_seg_summary_largest_first(self):
        labels = np.array([[0, 0, 0, 4], [4, 4, 22, 0]])
        self.assertEqual(server.seg_summary(labels), [
            {"id": 0, "name": "background", "fraction": 0.5},
            {"id": 4, "name": "hair", "fraction": 0.375},
            {"id": 22, "name": "torso", "fraction": 0.125},
        ])

    def test_nms_drops_overlaps(self):
        boxes = [[0, 0, 10, 10], [1, 1, 10, 10], [20, 20, 30, 30]]
        self.assertEqual(server.nms(boxes, [0.5, 0.9, 0.7]), [1, 2])

    def test_body_set(self):
        self.assertEqual(len(server.KEYPOINTS), 308)
        names = [server.KEYPOINTS[i] for i in server.BODY]
        self.assertEqual(len(names), 24)
        for n in ("nose", "left_shoulder", "right_heel", "left_wrist", "right_wrist", "neck"):
            self.assertIn(n, names)

    def test_upload_name(self):
        self.assertEqual(server.upload_name("me.jpg"), "me.jpg")
        self.assertEqual(server.upload_name("..%2F..%2Fetc%2Fpasswd"), "passwd.png")
        self.assertEqual(server.upload_name("../../x y.exe"), "x y.png")
        self.assertEqual(server.upload_name(None), "upload.png")
        self.assertEqual(server.upload_name(".hidden.png"), "hidden.png")

    def test_palette(self):
        p = server.palette()
        self.assertEqual(len(p), 29)
        self.assertEqual(p[0], (0, 0, 0))
        self.assertEqual(len(set(p)), 29)

    def test_seg_classes(self):
        self.assertEqual(len(server.SEG_CLASSES), 29)


class Http(Base):
    def test_health_before_and_after_download(self):
        state, srv = self.start(ready=False)
        code, body = srv.call("/health")
        self.assertEqual((code, json.loads(body)["ready"]), (200, False))
        code, body = srv.call("/seg", self.image.encode())
        self.assertEqual(code, 503)
        self.assertIn("downloading", body)
        state.prepare()
        h = json.loads(srv.call("/health")[1])
        self.assertTrue(h["ready"])
        self.assertEqual(h["tasks"], ["seg", "pose"])

    def test_download_failure_is_reported(self):
        _, srv = self.start(FakeEngine(fail="offline"))
        h = json.loads(srv.call("/health")[1])
        self.assertFalse(h["ready"])
        self.assertIn("offline", h["error"])
        code, body = srv.call("/pose", self.image.encode())
        self.assertEqual(code, 503)
        self.assertIn("offline", body)

    def test_seg_writes_labels(self):
        _, srv = self.start()
        code, body = srv.call("/seg", self.image.encode())
        self.assertEqual(code, 200, body)
        r = json.loads(body)
        self.assertEqual(r["labels"], os.path.join(self.dir, "me.seg.png"))
        self.assertIsNone(r["cutout"])
        self.assertEqual((r["width"], r["height"]), (80, 100))
        self.assertEqual([c["name"] for c in r["classes"]], ["hair", "background", "torso"])
        labels = np.array(Image.open(r["labels"]))
        self.assertEqual(labels.shape, (100, 80))
        self.assertEqual(labels[50, 10], server.SEG_CLASSES.index("hair"))

    def test_seg_cutout_keeps_chosen_classes(self):
        _, srv = self.start()
        out = os.path.join(self.dir, "out")
        code, body = srv.call(f"/seg?cutout=1&keep=hair&out={out}", self.image.encode())
        self.assertEqual(code, 200, body)
        r = json.loads(body)
        self.assertEqual(r["cutout"], os.path.join(out, "me.cutout.png"))
        cut = Image.open(r["cutout"])
        self.assertEqual(cut.mode, "RGBA")
        self.assertEqual(cut.getpixel((10, 50))[3], 255)  # hair
        self.assertEqual(cut.getpixel((70, 50))[3], 0)  # background
        self.assertEqual(cut.getpixel((10, 5))[3], 0)  # torso, not kept

    def test_pose_names_points(self):
        engine = FakeEngine()
        _, srv = self.start(engine)
        code, body = srv.call("/pose?set=body&draw=1", self.image.encode())
        self.assertEqual(code, 200, body)
        r = json.loads(body)
        self.assertEqual(len(r["people"]), 1)
        p = r["people"][0]
        self.assertEqual(p["bbox"], [10, 10, 50, 90])
        self.assertEqual(p["score"], 0.9)
        self.assertEqual(len(p["keypoints"]), 24)
        self.assertEqual(p["keypoints"]["nose"], [0, 0, 0])
        self.assertEqual(p["keypoints"]["left_eye"][:2], [1, 2])
        self.assertTrue(os.path.isfile(r["drawn"]))

    def test_pose_min_score(self):
        _, srv = self.start()
        r = json.loads(srv.call("/pose?min_score=0.5", self.image.encode())[1])
        kps = r["people"][0]["keypoints"]
        self.assertTrue(all(s >= 0.5 for _, _, s in kps.values()))
        self.assertNotIn("nose", kps)
        self.assertIn(server.KEYPOINTS[-1], kps)

    def test_pose_without_people_uses_the_whole_frame(self):
        engine = FakeEngine(people=([], []))
        _, srv = self.start(engine)
        r = json.loads(srv.call("/pose", self.image.encode())[1])
        self.assertEqual(engine.pose_boxes, [[0.0, 0.0, 79.0, 99.0]])
        self.assertIsNone(r["people"][0]["score"])

    def test_task_turned_off(self):
        _, srv = self.start(tasks=("seg",))
        code, body = srv.call("/pose", self.image.encode())
        self.assertEqual(code, 404)
        self.assertIn("SAPIENS2_TASKS", body)

    def test_bad_request_and_unknown_path(self):
        _, srv = self.start()
        self.assertEqual(srv.call("/seg", b"relative.jpg")[0], 400)
        self.assertEqual(srv.call("/matte", self.image.encode())[0], 404)
        self.assertEqual(srv.call("/nope")[0], 404)

    def test_refuses_foreign_host(self):
        _, srv = self.start()
        code, _ = srv.call("/health", host="evil.example:8805")
        self.assertEqual(code, 403)

    def test_page(self):
        _, srv = self.start()
        code, body = srv.call("/")
        self.assertEqual(code, 200)
        self.assertIn("<title>Sapiens2</title>", body)
        # The page keeps its own copy of the class list, for the legend.
        for name in server.SEG_CLASSES:
            self.assertIn(f'"{name}"', body)

    def upload(self, srv, path, name="photo.png", headers=None):
        with open(self.image, "rb") as f:
            data = f.read()
        return srv.call(path, data, "image/jpeg", headers={"X-Filename": name, **(headers or {})})

    def test_upload_seg_answers_pictures_and_cleans_up(self):
        _, srv = self.start()
        before = set(os.listdir(tempfile.gettempdir()))
        code, body = self.upload(srv, "/seg?cutout=1&keep=hair&out=/etc")
        self.assertEqual(code, 200, body)
        r = json.loads(body)
        self.assertTrue(r["preview"].startswith("data:image/png;base64,"))
        self.assertTrue(r["cutout_image"].startswith("data:image/png;base64,"))
        for key in ("image", "labels", "mask", "cutout"):
            self.assertIsNone(r[key])
        self.assertEqual(r["classes"][0]["name"], "hair")
        after = set(os.listdir(tempfile.gettempdir()))
        self.assertFalse([n for n in after - before if n.startswith("sapiens2-")])

    def test_upload_pose(self):
        _, srv = self.start()
        code, body = self.upload(srv, "/pose?set=body", name="../../evil name.exe")
        self.assertEqual(code, 200, body)
        r = json.loads(body)
        self.assertTrue(r["preview"].startswith("data:image/png;base64,"))
        self.assertIsNone(r["drawn"])
        self.assertEqual(len(r["people"]), 1)

    def test_upload_that_is_not_an_image(self):
        _, srv = self.start()
        code, body = srv.call("/seg", b"not a picture", "image/png")
        self.assertEqual(code, 400)
        self.assertIn("not an image", body)

    def test_inline_by_path(self):
        _, srv = self.start()
        r = json.loads(srv.call("/seg?inline=1", self.image.encode())[1])
        self.assertTrue(r["preview"].startswith("data:image/png"))
        self.assertEqual(r["labels"], os.path.join(self.dir, "me.seg.png"))

    def test_origin(self):
        _, srv = self.start()
        code, body = srv.call("/seg", self.image.encode(), headers={"Origin": "https://evil.example"})
        self.assertEqual(code, 403)
        self.assertIn("cross-site", body)
        self.assertFalse(os.path.exists(os.path.join(self.dir, "me.seg.png")))
        same = f"http://127.0.0.1:{srv.port}"
        self.assertEqual(srv.call("/seg", self.image.encode(), headers={"Origin": same})[0], 200)

    def frame(self):
        with open(self.image, "rb") as f:
            return f.read()

    def test_live_seg_answers_raw_classes(self):
        _, srv = self.start()
        code, headers, body = srv.raw("/live/seg", self.frame())
        self.assertEqual(code, 200, body)
        self.assertEqual((headers["X-Width"], headers["X-Height"]), ("4", "6"))
        self.assertEqual(len(body), 24)
        self.assertEqual(body[2 * 4 + 1], server.SEG_CLASSES.index("torso"))
        self.assertEqual(body[0], 0)
        self.assertIn("X-Ms", headers)

    def test_live_pose(self):
        _, srv = self.start()
        code, _, body = srv.raw("/live/pose?set=body&min_score=0.5", self.frame())
        self.assertEqual(code, 200, body)
        r = json.loads(body)
        self.assertEqual((r["width"], r["height"]), (80, 100))
        person = r["people"][0]
        self.assertIsNone(person["score"])
        self.assertEqual(person["bbox"], [0, 0, 79, 99])
        self.assertTrue(all(p[2] >= 0.5 for p in person["keypoints"].values()))
        self.assertTrue(set(person["keypoints"]) <= {server.KEYPOINTS[i] for i in server.BODY})

    def test_live_rejects(self):
        _, srv = self.start()
        self.assertEqual(srv.raw("/live/seg", b"nope")[0], 400)
        self.assertEqual(srv.raw("/live/pose?min_score=x", self.frame())[0], 400)
        self.assertEqual(srv.raw("/live/matte", self.frame())[0], 404)
        _, srv2 = self.start(tasks=("seg",))
        self.assertEqual(srv2.raw("/live/pose", self.frame())[0], 404)

    def test_unload(self):
        engine = FakeEngine()
        _, srv = self.start(engine)
        code, _ = srv.call("/unload", b"")
        self.assertEqual((code, engine.unloads), (200, 1))


if __name__ == "__main__":
    unittest.main()
