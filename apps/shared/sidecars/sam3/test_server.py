"""Tests for server.py, with a fake engine: no torch, no download, no model.

    uv run --no-project --python 3.12 --with numpy --with pillow python -m unittest -v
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
    """Answers like Engine: a left and a right half for text, a square for clicks."""

    def __init__(self, fail=None, nothing=False):
        self.device = "fake"
        self.fail = fail
        self.nothing = nothing
        self.unloads = 0
        self.calls = []

    def download(self):
        if self.fail:
            raise RuntimeError(self.fail)

    def loaded(self):
        return []

    def unload(self):
        self.unloads += 1

    def find(self, image, key, prompts, box, threshold):
        self.calls.append(("find", key, prompts, box, threshold))
        if self.nothing:
            return []
        h, w = image.height, image.width
        left = np.zeros((h, w), dtype=bool)
        left[:, : w // 2] = True
        right = np.zeros((h, w), dtype=bool)
        right[:, w // 2 :] = True
        return [{"prompt": prompts[0], "score": 0.9, "mask": left},
                {"prompt": prompts[-1], "score": 0.6, "mask": right}]

    def click(self, image, key, points, box):
        self.calls.append(("click", key, points, box))
        mask = np.zeros((image.height, image.width), dtype=bool)
        mask[2:6, 3:7] = True
        return [{"prompt": "click" if points else "box", "score": 0.95, "mask": mask}]


class Running:
    """A server on a free port around a State, for one test."""

    def __init__(self, state):
        self.httpd = server.serve(state, port=0)
        self.port = self.httpd.server_address[1]
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def call(self, path, body=None, ctype="application/json", host=None, headers=None):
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
        self.image = os.path.join(self.dir, "desk.png")
        Image.new("RGB", (10, 8), (200, 120, 40)).save(self.image)
        self.engine = FakeEngine()
        self.state = server.State(self.engine)
        self.state.ready = True
        self.srv = Running(self.state)

    def tearDown(self):
        self.srv.close()
        self.tmp.cleanup()

    def post(self, obj, path="/segment"):
        code, body = self.srv.call(path, json.dumps(obj).encode())
        return code, json.loads(body) if code == 200 else body


class ParseTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.image = os.path.join(self.tmp.name, "a.png")
        Image.new("RGB", (4, 4)).save(self.image)

    def tearDown(self):
        self.tmp.cleanup()

    def parse(self, obj, query=None):
        return server.parse_request(json.dumps({"path": self.image, **obj}).encode(), "application/json", query or {})

    def test_text_splits_on_commas(self):
        job = self.parse({"text": "mug, spoon ,"})
        self.assertEqual(job["text"], ["mug", "spoon"])
        self.assertEqual(job["mode"], "find")

    def test_text_as_list(self):
        self.assertEqual(self.parse({"text": ["red car"]})["text"], ["red car"])

    def test_points_from_query_string(self):
        job = server.parse_request(self.image.encode(), "text/plain", {"points": ["1,2,1;3,4,0"]})
        self.assertEqual(job["points"], [[1.0, 2.0, 1], [3.0, 4.0, 0]])
        self.assertEqual(job["mode"], "click")

    def test_point_label_defaults_to_this(self):
        self.assertEqual(self.parse({"points": [[5, 6]]})["points"], [[5.0, 6.0, 1]])

    def test_points_need_one_positive(self):
        with self.assertRaisesRegex(server.BadRequest, "at least once"):
            self.parse({"points": [[5, 6, 0]]})

    def test_bad_point_label(self):
        with self.assertRaises(server.BadRequest):
            self.parse({"points": [[5, 6, 2]]})

    def test_box_corners_in_any_order(self):
        self.assertEqual(self.parse({"box": "30,40,10,20"})["box"], [10.0, 20.0, 30.0, 40.0])

    def test_empty_box(self):
        with self.assertRaisesRegex(server.BadRequest, "empty"):
            self.parse({"box": [5, 5, 5, 9]})

    def test_box_alone_is_a_click(self):
        self.assertEqual(self.parse({"box": [0, 0, 2, 2]})["mode"], "click")

    def test_text_and_box_is_find(self):
        job = self.parse({"text": "mug", "box": [0, 0, 2, 2]})
        self.assertEqual((job["mode"], job["box"]), ("find", [0.0, 0.0, 2.0, 2.0]))

    def test_needs_a_prompt(self):
        with self.assertRaisesRegex(server.BadRequest, "what to cut out"):
            self.parse({})

    def test_text_and_points_refused(self):
        with self.assertRaisesRegex(server.BadRequest, "not both"):
            self.parse({"text": "mug", "points": [[1, 1]]})

    def test_threshold_range(self):
        with self.assertRaises(server.BadRequest):
            self.parse({"text": "mug", "threshold": 2})
        self.assertEqual(self.parse({"text": "mug", "threshold": "0.7"})["threshold"], 0.7)

    def test_too_many_prompts(self):
        with self.assertRaisesRegex(server.BadRequest, "at most"):
            self.parse({"text": ",".join(f"t{i}" for i in range(server.MAX_PROMPTS + 1))})

    def test_relative_path(self):
        with self.assertRaisesRegex(server.BadRequest, "absolute"):
            server.parse_request(b"a.png", "text/plain", {"text": ["mug"]})

    def test_json_wins_over_query(self):
        job = self.parse({"text": "mug"}, {"text": ["cat"], "cutout": ["1"]})
        self.assertEqual((job["text"], job["cutout"]), (["mug"], True))


class HelperTests(unittest.TestCase):
    def test_label_map_higher_score_on_top(self):
        a = np.array([[True, True], [False, False]])
        b = np.array([[False, True], [False, True]])
        labels = server.label_map([a, b], [0.9, 0.5])
        self.assertEqual(labels.tolist(), [[1, 1], [0, 2]])

    def test_label_map_empty(self):
        self.assertIsNone(server.label_map([], []))

    def test_mask_box(self):
        mask = np.zeros((5, 6), dtype=bool)
        mask[1:3, 2:5] = True
        self.assertEqual(server.mask_box(mask), [2, 1, 5, 3])
        self.assertIsNone(server.mask_box(np.zeros((2, 2), dtype=bool)))

    def test_colours_distinct(self):
        self.assertEqual(len(set(server.colours(12))), 12)

    def test_upload_name(self):
        self.assertEqual(server.upload_name("../../etc/passwd"), "passwd.png")
        self.assertEqual(server.upload_name("my%20photo.JPG"), "my photo.JPG")

    def test_gated_hint(self):
        self.assertIn("hf auth login", server.gated_hint("GatedRepoError: 401 Client Error"))
        self.assertEqual(server.gated_hint("disk full"), "disk full")


class HttpTests(Base):
    def test_health(self):
        code, body = self.srv.call("/health")
        self.assertEqual(code, 200)
        self.assertTrue(json.loads(body)["ready"])

    def test_page(self):
        code, body = self.srv.call("/")
        self.assertEqual(code, 200)
        self.assertIn("<html", body)

    def test_find_writes_masks(self):
        code, r = self.post({"path": self.image, "text": "mug, spoon", "cutout": True})
        self.assertEqual(code, 200, r)
        self.assertEqual(r["mode"], "find")
        self.assertEqual([o["prompt"] for o in r["objects"]], ["mug", "spoon"])
        self.assertEqual(r["objects"][0]["box"], [0, 0, 5, 8])
        self.assertEqual(r["objects"][0]["area"], 0.5)
        labels = np.asarray(Image.open(r["masks"]))
        self.assertEqual(labels[0, 0], 1)
        self.assertEqual(labels[0, 9], 2)
        alpha = np.asarray(Image.open(r["cutout"]))[..., 3]
        self.assertTrue((alpha == 255).all())
        self.assertEqual(self.engine.calls[0][2], ["mug", "spoon"])
        self.assertNotIn("preview", r)

    def test_find_nothing(self):
        self.engine.nothing = True
        code, r = self.post({"path": self.image, "text": "giraffe", "inline": True})
        self.assertEqual(code, 200)
        self.assertEqual((r["objects"], r["masks"]), ([], None))
        self.assertTrue(r["preview"].startswith("data:image/png;base64,"))

    def test_click(self):
        code, r = self.post({"path": self.image, "points": [[4, 3, 1], [9, 7, 0]]})
        self.assertEqual(code, 200, r)
        self.assertEqual(r["mode"], "click")
        self.assertEqual(r["objects"][0]["box"], [3, 2, 7, 6])
        self.assertEqual(self.engine.calls[0][2], [[4.0, 3.0, 1], [9.0, 7.0, 0]])

    def test_point_outside_picture(self):
        code, body = self.post({"path": self.image, "points": [[40, 3]]})
        self.assertEqual(code, 400)
        self.assertIn("outside", body)

    def test_same_picture_same_key(self):
        self.post({"path": self.image, "points": [[1, 1]]})
        other = os.path.join(self.dir, "copy.png")
        with open(self.image, "rb") as a, open(other, "wb") as b:
            b.write(a.read())
        self.post({"path": other, "points": [[2, 2]]})
        self.assertEqual(self.engine.calls[0][1], self.engine.calls[1][1])

    def test_out_folder(self):
        out = os.path.join(self.dir, "out")
        code, r = self.post({"path": self.image, "text": "mug", "out": out})
        self.assertEqual(code, 200)
        self.assertEqual(r["masks"], os.path.join(out, "desk.masks.png"))

    def test_upload(self):
        with open(self.image, "rb") as f:
            data = f.read()
        code, body = self.srv.call("/segment?text=mug&cutout=1", data, "image/png", headers={"X-Filename": "desk.png"})
        self.assertEqual(code, 200, body)
        r = json.loads(body)
        self.assertEqual((r["image"], r["masks"], r["cutout"]), (None, None, None))
        self.assertTrue(r["preview"].startswith("data:image/png"))
        self.assertTrue(r["cutout_image"].startswith("data:image/png"))
        left = [d for d in os.listdir(tempfile.gettempdir()) if d.startswith("sam3-")]
        self.assertEqual(left, [])

    def test_upload_not_an_image(self):
        code, body = self.srv.call("/segment?text=mug", b"not a picture", "image/png")
        self.assertEqual(code, 400)
        self.assertIn("not an image", body)

    def test_bad_request(self):
        code, body = self.post({"path": self.image})
        self.assertEqual(code, 400)

    def test_foreign_host(self):
        code, _ = self.srv.call("/health", host="evil.example")
        self.assertEqual(code, 403)

    def test_foreign_origin(self):
        code, _ = self.srv.call("/segment", json.dumps({"path": self.image, "text": "mug"}).encode(),
                                headers={"Origin": "https://evil.example"})
        self.assertEqual(code, 403)

    def test_own_origin(self):
        code, _ = self.srv.call("/segment", json.dumps({"path": self.image, "text": "mug"}).encode(),
                                headers={"Origin": f"http://127.0.0.1:{self.srv.port}"})
        self.assertEqual(code, 200)

    def test_not_ready(self):
        self.state.ready = False
        code, body = self.post({"path": self.image, "text": "mug"})
        self.assertEqual(code, 503)
        self.assertIn("downloading", body)

    def test_unknown_path(self):
        code, _ = self.post({"path": self.image, "text": "mug"}, path="/seg")
        self.assertEqual(code, 404)

    def test_unload(self):
        code, _ = self.srv.call("/unload", b"")
        self.assertEqual((code, self.engine.unloads), (200, 1))


class DownloadTests(unittest.TestCase):
    def test_retries_until_the_download_works(self):
        engine = FakeEngine(fail="GatedRepoError: 401")
        tries = []

        def download():
            tries.append(1)
            if len(tries) < 3:
                raise RuntimeError("GatedRepoError: 401")

        engine.download = download
        state = server.State(engine)
        state.prepare(retry=0.01)
        self.assertEqual(len(tries), 3)
        self.assertTrue(state.ready)
        self.assertIsNone(state.error)

    def test_gated_failure_on_health(self):
        state = server.State(FakeEngine(fail="GatedRepoError: 401 Client Error"))
        state.prepare(retry=0)
        self.assertFalse(state.ready)
        self.assertIn("huggingface.co/facebook/sam3", state.health()["error"])
        srv = Running(state)
        try:
            code, body = srv.call("/segment", b"{}")
            self.assertEqual(code, 503)
            self.assertIn("gated", body)
        finally:
            srv.close()


if __name__ == "__main__":
    unittest.main()
