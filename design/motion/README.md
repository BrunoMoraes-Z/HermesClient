# Feature video

Source of `assets/media/hermes-features.mp4` (1920x1080, 30 fps, H.264) and
`assets/media/hermes-features.gif` (960 px wide, 15 fps, loops; embedded in the README).

| File | What it is |
|---|---|
| `index.html`, `style.css` | 1920x1080 stage, Hermes theme tokens, Inter / JetBrains Mono from `crates/hermes-app/assets/fonts` |
| `motion.js` | Scenes and timeline. Every frame is a pure function of `t` (`window.seek(t)`), so renders are reproducible |
| `render.cjs` | Captures each frame with headless Chrome (puppeteer-core) and encodes MP4 + GIF with ffmpeg |

Images come straight from the repository: `assets/branding`, `assets/screenshots`, `design/impl` and
`design/screens`. Replace a screenshot there and re-render to update the video.

## Preview

Open `index.html` in Chrome (it plays in a loop). Add `?t=12.5` to freeze a frame and `?calm` to preview the GIF
version. If fonts or images do not load from `file://`, start Chrome with `--allow-file-access-from-files` or serve
the repository root with any static server and open `/design/motion/index.html`.

## Render

Requirements: Node 18+, Google Chrome, ffmpeg (with libx264) on `PATH`. Install `puppeteer-core` **outside the
repository** (nothing is installed into the repo):

```bash
npm install --prefix /tmp/hermes-motion-deps puppeteer-core
NODE_PATH=/tmp/hermes-motion-deps/node_modules node design/motion/render.cjs
```

PowerShell:

```powershell
npm install --prefix $env:TEMP\hermes-motion-deps puppeteer-core
$env:NODE_PATH = "$env:TEMP\hermes-motion-deps\node_modules"
node design/motion/render.cjs
```

Options:

| Flag / variable | Default | Meaning |
|---|---|---|
| `--fps` | `30` | MP4 frame rate |
| `--gif-fps` | `15` | GIF frame rate |
| `--gif-width` | `960` | GIF width in pixels |
| `--gif-only` | | Only render the GIF |
| `--work <dir>` | `<tmp>/hermes-motion` | Lossless master and GIF palette |
| `--stills 1,6.5,20` | | Only write PNG stills of these times (seconds) to the work dir |
| `CHROME_PATH` | `C:\Program Files\Google\Chrome\Application\chrome.exe` | Chrome executable |

The render makes two passes:

1. **MP4**: PNG frames at `--fps` are piped into a lossless master (`master.mkv`), then encoded with libx264
   (CRF 18, `yuv420p`, `+faststart`).
2. **GIF**: the page switches to *calm* mode (`window.setCalm(true)`, or `?calm` in the URL): the background stops
   drifting, screenshots do not pan/zoom, and scene changes and large panels use wipes instead of cross-fades and
   slides. GIF frames can only reuse pixels that did not change, so this keeps the GIF around 5–6 MB instead of
   40+ MB. Frames at `--gif-fps` go into `master-calm.mkv`, then `palettegen` (`stats_mode=diff`) +
   `paletteuse` (Bayer dithering).

`--gif-only` skips the MP4 pass. A full render takes about five minutes.

## Editing

Scene order and lengths are the `slot(seconds)` calls in `motion.js`; consecutive scenes cross-fade for
`OVERLAP` seconds. Text is English. Keep text at 22 px or larger at 1920 px so it stays legible in the
960 px GIF.
