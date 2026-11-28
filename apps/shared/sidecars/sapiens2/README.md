# sapiens2

Body-part segmentation and 308-point pose on `127.0.0.1:8805`, from Meta's [Sapiens2](https://github.com/facebookresearch/sapiens2) models through `transformers`. The header of `server.py` lists the endpoints.

`server.py` names its packages (torch, transformers, timm, pillow, numpy) in an inline script block, so node.toml runs it with `uv run --script server.py`. At start it downloads the weights for the tasks in `SAPIENS2_TASKS` into the Hugging Face cache and answers `{"ready": false}` until they are on disk. At the default `0.4b` that is about 1.6 GB per task, plus 240 MB for the person detector that pose uses. A model loads on its first request (a few seconds) and unloads after `SAPIENS2_IDLE_SECS` (600) without one.

```bash
bricolo sidecar add sapiens2 --command /Users/me/.local/bin/uv --port 8805 \
  --startup-secs 1800 --env PYTHONUNBUFFERED=1 \
  -- run --script /path/to/bricolo/apps/shared/sidecars/sapiens2/server.py
```

| Variable | Default | |
|---|---|---|
| `SAPIENS2_TASKS` | `seg,pose` | The endpoints to serve; each costs one download |
| `SAPIENS2_SIZE` | `0.4b` | `0.4b`, `0.8b`, `1b` or `5b`. On Apple Silicon, stay at `0.4b` or `0.8b` |
| `SAPIENS2_DEVICE` | `auto` | `cuda`, then `mps`, then `cpu`; or name one |
| `SAPIENS2_IDLE_SECS` | `600` | Unload after this long without a request; `0` keeps the models loaded |
| `SAPIENS2_PERSON_THRESHOLD` | `0.5` | The detector score a person needs before pose looks at it |

## Try it

Open http://127.0.0.1:8805/ and drop a photo (or paste one). The page shows the body parts in colour, the cut-out and the joints, with a legend and the keypoint JSON. It sends the image itself, so the server works in a temporary folder it deletes after each photo.

### Live camera

**Start camera** on the same page streams your webcam through the server: body parts in colour, a cut-out on a plain background, the pose skeleton, or parts and pose together. On an M2 Max that runs at about 4 frames a second for parts or pose, and 2 for both. The first frame takes up to a minute while the model loads. Browsers allow the camera on `127.0.0.1`, so open the page in Safari or Chrome (the Claude app's browser pane blocks cameras).

Live frames go to `POST /live/seg` and `POST /live/pose`, which buy speed with a little accuracy: the model reads 512×384 instead of 1024×768 (98% of pixels get the same class), pose treats the whole frame as one person and skips the detector and the sub-pixel refinement, and `/live/seg` answers the raw class bytes for the browser to colour. `SAPIENS2_LIVE_SIZE` changes the size (`640x480` is sharper and slower). Models run in float16 on a GPU (`SAPIENS2_DTYPE`), a third faster than float32 on Apple Silicon.

## Calls

Send an absolute image path as the body. Results are written next to the image, or into `?out=/abs/dir`.

```bash
curl -s --data /Users/me/Pictures/me.jpg '127.0.0.1:8805/seg?cutout=1'
curl -s --data /Users/me/Pictures/me.jpg '127.0.0.1:8805/seg?cutout=1&keep=hair,face_neck'
curl -s --data /Users/me/Pictures/me.jpg '127.0.0.1:8805/pose?set=body&min_score=0.3&draw=1'
```

`/seg` writes `me.seg.png` (each pixel is a class id, 0 to 28) and answers the classes found, largest first. With `cutout`, it also writes `me.mask.png` and `me.cutout.png`, the photo with every class outside `keep` transparent. `keep` defaults to every class but background, which cuts the people out of the photo. The class names are in `SEG_CLASSES` in `server.py`.

`/pose` answers each person found, with a box (`x1, y1, x2, y2`), the detector's score and `keypoints`, a map from name to `[x, y, score]`. `set=body` keeps 24 points: face, shoulders, elbows, wrists, neck, hips, knees, ankles and feet. Without it you get all 308, including each finger joint and the face outline. A joint outside the frame still gets a guess, with a low score, so filter with `min_score` (0.3 works well); `draw` leaves out points under 0.3. When the detector finds no one, the pose model reads the whole frame and `score` is `null`. `keypoints308.json` holds the names, in the order of [Sapiens2's keypoint config](https://github.com/facebookresearch/sapiens2/blob/main/sapiens/pose/configs/_base_/keypoints308.py).

From a script:

```lua
local r = bricolo.http.request({ method = "POST", url = "http://127.0.0.1:8805/seg?cutout=1",
  body = "/Users/me/Pictures/me.jpg", timeout_ms = 120000 })
```

## License

The weights are under Meta's [Sapiens2 License](https://github.com/facebookresearch/sapiens2/blob/main/LICENSE.md), not an open-source license. It forbids surveillance, biometric identification and inferring sensitive traits. Don't build an app on this sidecar that recognizes or tracks who is in a picture.

## Tests

```bash
uv run --no-project --with numpy --with pillow python -m unittest -v
curl -s 127.0.0.1:8805/health
bricolo sidecar logs sapiens2
```

The tests use a fake engine, so they need neither torch nor the weights.
