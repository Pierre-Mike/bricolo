# sam3

Meta's [Segment Anything 3](https://huggingface.co/facebook/sam3) on `127.0.0.1:8806`, through `transformers`. It cuts objects out of a picture from a few words ("mug", "every car"), from clicks, or from a box. The header of `server.py` lists the endpoints.

`server.py` names its packages (torch, transformers, pillow, numpy) in an inline script block, so node.toml runs it with `uv run --script server.py`. At start it downloads `facebook/sam3`'s `model.safetensors` (3.4 GB) into the Hugging Face cache and answers `{"ready": false}` until it is on disk. A model loads on its first request and unloads after `SAM3_IDLE_SECS` (600) without one. On an M2 Max in float16, that first call takes about 40 seconds (loading, then warming up the GPU). After that, a new picture takes about 1 second for text and 0.8 for a click, and more prompts or clicks on the same picture take 0.01 to 0.5 seconds.

The weights are gated. Before the first start:

1. Accept the license at https://huggingface.co/facebook/sam3. Meta approves requests by hand.
2. Log in on this machine: `uvx hf auth login`, with a read token from https://huggingface.co/settings/tokens.

Until then `/health` and the log show the 401 and what to do. The server tries the download again every `SAM3_RETRY_SECS` (60), so it comes up on its own after you log in.

```bash
bricolo sidecar add sam3 --command /Users/me/.local/bin/uv --port 8806 \
  --startup-secs 1800 --env PYTHONUNBUFFERED=1 \
  -- run --script /path/to/bricolo/apps/shared/sidecars/sam3/server.py
```

| Variable | Default | |
|---|---|---|
| `SAM3_DEVICE` | `auto` | `cuda`, then `mps`, then `cpu`; or name one |
| `SAM3_DTYPE` | `auto` | `float16` on a GPU, `float32` on the cpu; or name one |
| `SAM3_THRESHOLD` | `0.4` | The score a text match needs, when a call doesn't say |
| `SAM3_IDLE_SECS` | `600` | Unload after this long without a request; `0` keeps the models loaded |
| `SAM3_CACHE` | `4` | How many pictures' encoder output to keep, so more prompts on them are quick |
| `SAM3_RETRY_SECS` | `60` | How often to retry a failed download; `0` tries once |

## Try it

Open http://127.0.0.1:8806/ and drop or paste a picture.

- **Find by text**: type what to cut out, several things separated by commas, and press Find. Every match comes back, each tinted its own colour, with a cut-out you can save. Drag a box around one example to show it what you mean.
- **Click**: click the object. Shift-click (or right-click) a spot to leave it out, and click again to refine. Or drag a box around it.

The page sends the picture itself, so the server works in a temporary folder it deletes after each call. The image encoder is the slow part, and the server keeps its output for the last few pictures, so more clicks and prompts on the same picture only run the small decoders.

## Calls

`POST /segment` takes a JSON body with an absolute `path`, or the path as plain text with the prompt in the query string. Files are written next to the picture, or into `out`.

```bash
curl -s --data '{"path": "/Users/me/Pictures/desk.jpg", "text": "mug, spoon", "cutout": true}' 127.0.0.1:8806/segment
curl -s --data /Users/me/Pictures/desk.jpg '127.0.0.1:8806/segment?points=420,310,1;600,200,0&cutout=1'
curl -s --data /Users/me/Pictures/desk.jpg '127.0.0.1:8806/segment?box=380,250,520,420'
```

| Option | |
|---|---|
| `text` | What to find, `"mug"` or `"mug, spoon"` (up to 8). Answers every match, best first |
| `points` | Clicks, `[[x, y, 1], [x, y, 0]]` or `x,y,1;x,y,0`: 1 is "this", 0 is "not this". Answers one object |
| `box` | `[x1, y1, x2, y2]`. Alone, it picks one object; with `text`, it is an example of what to find |
| `threshold` | The score a text match needs (0.4). Lower it when nothing comes back |
| `cutout` | Also write `<stem>.cutout.png`, the picture with everything else transparent |
| `out` | The folder for the files |
| `inline` | Also answer `preview` (each object tinted) and `cutout_image` as PNG data URLs |

The answer lists `objects`, each with its `prompt`, `score`, `box` (`x1, y1, x2, y2`) and `area` (the share of the picture). `<stem>.masks.png` holds one byte per pixel: 0 for nothing, otherwise the object's number, 1 for the first in `objects`. Where two objects overlap, the higher score wins.

Text runs `Sam3Model`, which finds every instance of a concept. Clicks and a box alone run `Sam3TrackerModel`, SAM 3's click-to-segment half. Both load from the same weights and share one copy of the image encoder.

From a script:

```lua
local r = bricolo.http.request({ method = "POST", url = "http://127.0.0.1:8806/segment",
  headers = { ["Content-Type"] = "application/json" },
  body = '{"path": "/Users/me/Pictures/desk.jpg", "text": "mug", "cutout": true}', timeout_ms = 120000 })
```

## License

The weights are under Meta's SAM License, which you accept on the model page before the download works. Read it there, and keep any app you build on this sidecar within it.

## Tests

```bash
uv run --no-project --python 3.12 --with numpy --with pillow python -m unittest -v
curl -s 127.0.0.1:8806/health
bricolo sidecar logs sam3
```

The tests use a fake engine, so they need neither torch nor the weights.
