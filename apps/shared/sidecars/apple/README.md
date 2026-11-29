# apple

Apple's own on-device models on `127.0.0.1:8807`, from a small Swift server with no dependencies. Vision and NaturalLanguage ship with macOS, and the language model is the one Apple Intelligence uses, so there is nothing to download and the work runs on the Neural Engine. The header of `Sources/apple-sidecar/main.swift` lists the endpoints.

| Endpoint | What it does | On an M2 Max |
|---|---|---|
| `POST /ocr` | The text in a picture, line by line with boxes, in 30 languages | 0.03–0.6 s |
| `POST /subject` | Lifts the foreground subjects out, as Photos does, into a transparent PNG | 0.1–0.4 s |
| `POST /classify` | Labels for the picture ("cat", "receipt", "beach") | 0.01–0.2 s |
| `POST /barcodes` | QR codes and barcodes, with their payloads | under 0.1 s |
| `POST /faces` | Face boxes, with roll and yaw | under 0.1 s |
| `POST /text` | Language, names of people, places and organizations, sentiment from -1 to 1 | under 0.1 s |
| `POST /generate` | The Apple Intelligence model's answer to a prompt | 0.6–1.5 s for a short answer |

The first call to each Vision model takes a few seconds while macOS loads it. `/generate` needs macOS 26 with Apple Intelligence turned on; `/health` says `"llm": "available"`, or why not, as in `appleIntelligenceNotEnabled`. Everything else works from macOS 14.

## Build and run

```bash
swift build -c release
bricolo sidecar add apple --command /path/to/bricolo/apps/shared/sidecars/apple/.build/release/apple-sidecar --port 8807
bricolo sidecar list          # "ready"
```

After a rebuild, run `bricolo sidecar restart apple`. `SIDECAR_PORT` (or `APPLE_PORT`) sets the port. It asks for no permission: it reads only the files you name.

## Try it

Open http://127.0.0.1:8807/. Drop or paste a picture and pick Text, Subject, Labels, Codes or Faces; the boxes are drawn on the picture. Below it, type a prompt and press Ask the model (or cmd-return), or paste some text and press Analyze text.

## Calls

The image endpoints take a JSON body with an absolute `path`, the path as plain text with the options in the query string, or the picture itself (`Content-Type: image/*`). Every box is `[x1, y1, x2, y2]` in pixels from the top-left corner of the picture as you see it (the EXIF rotation is applied). Answers carry `width`, `height` and `seconds`.

```bash
curl -s --data /Users/me/Pictures/receipt.jpg 127.0.0.1:8807/ocr
curl -s --data /Users/me/Pictures/menu.jpg '127.0.0.1:8807/ocr?languages=fr-FR,en-US'
curl -s --data /Users/me/Pictures/dog.jpg '127.0.0.1:8807/subject?crop=1&mask=1'
curl -s -H 'Content-Type: image/png' --data-binary @/Users/me/Desktop/shot.png 127.0.0.1:8807/barcodes
curl -s --data "Tim Cook a présenté l'iPhone à Cupertino." 127.0.0.1:8807/text
curl -s --data 'Write a haiku about a cat on a pink blanket' 127.0.0.1:8807/generate
curl -s -H 'Content-Type: application/json' \
  --data '{"prompt": "Summarize: ...", "instructions": "Answer in one sentence.", "temperature": 0.3}' 127.0.0.1:8807/generate
```

| Option | Endpoint | |
|---|---|---|
| `languages` | `/ocr` | The languages to read, best first, as `fr-FR,en-US`. Without it Vision picks. `/health` lists them |
| `fast` | `/ocr` | The fast recognizer: quicker, worse on small or messy text |
| `correct=0` | `/ocr` | Turn off language correction, for codes, serial numbers and the like |
| `crop` | `/subject` | Crop the cut-out to the subjects |
| `mask` | `/subject` | Also write `<stem>.mask.png`: white where the subjects are |
| `top`, `min` | `/classify` | How many labels (5) and the score each needs (0.1) |
| `out` | image endpoints | The folder for the files; by default the picture's |
| `inline` | image endpoints | Also answer the pictures as PNG data URLs. Always on for an upload, which writes no file |
| `instructions` | `/generate` | What the model should be and do, as in "Answer in one sentence" |
| `temperature` | `/generate` | 0 for the same answer each time, up to 2 |
| `max_tokens` | `/generate` | The longest answer, in tokens |

`/ocr` answers `text` (the lines joined with newlines) and `lines`, each with `text`, `confidence` and `box`. `/subject` writes `<stem>.subject.png` next to the picture and answers `instances`, `box` (around every subject together), `area` (the share of the picture) and `subject`, the file's path; with no subject, `instances` is 0 and `subject` is null. `/classify` answers `labels` with `label` and `confidence`; Vision's labels nest, so a cat scores the same for "cat", "feline" and "animal". `/barcodes` answers `codes` with `kind` (`qr`, `ean13`, `code128`...), `payload` and `box`. `/faces` answers `faces` with `box`, `confidence`, `roll` and `yaw` in degrees. `/text` answers `language`, `languages` (the top 3 guesses), `entities` with `text` and `kind`, `sentiment` (null for a language it doesn't score) and `sentences`. `/generate` answers `text`.

The language model is small (about 3 billion parameters) and its context holds 4096 tokens, prompt and answer together. It summarizes, rewrites, extracts and classifies well; it is weak on facts and arithmetic, and it doesn't always follow an instruction to answer in another language. A prompt that is too long answers 422, as does one that Apple's guardrails refuse.

From a script:

```lua
local r = bricolo.http.request({ method = "POST", url = "http://127.0.0.1:8807/ocr",
  body = "/Users/me/Pictures/receipt.jpg", timeout_ms = 30000 })
-- r.body is the JSON answer: {"text": "...", "lines": [...], ...}
```

## Tests

```bash
swift test                       # the server with a fake engine, and Vision and NaturalLanguage for real
APPLE_LLM_TESTS=1 swift test     # also asks the language model one question
curl -s 127.0.0.1:8807/health
bricolo sidecar logs apple
```

The tests draw their own pictures (text and a QR code), so they need no files, permission or window.
