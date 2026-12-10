#!/usr/bin/env node
// Renders design/motion/index.html frame by frame with headless Chrome and encodes
// assets/media/hermes-features.{mp4,gif} with ffmpeg. See README.md.
//
//   node render.cjs                    full render (MP4 + GIF)
//   node render.cjs --stills 1,4.5,9   only write PNG stills for these times
//   node render.cjs --gif-only          only re-render the GIF
//   node render.cjs --fps 30 --gif-fps 15 --gif-width 960
//
// Needs `puppeteer-core` resolvable (e.g. NODE_PATH=<dir>/node_modules), Chrome
// (CHROME_PATH, defaults to the standard Windows install) and ffmpeg on PATH.
"use strict";

const fs = require("fs");
const os = require("os");
const path = require("path");
const { spawn } = require("child_process");
const { pathToFileURL } = require("url");
const puppeteer = require("puppeteer-core");

const HERE = __dirname;
const REPO = path.resolve(HERE, "..", "..");
const MEDIA = path.join(REPO, "assets", "media");

function arg(name, def) {
  const i = process.argv.indexOf("--" + name);
  return i > 0 ? process.argv[i + 1] : def;
}
const FPS = Number(arg("fps", 30));
const GIF_FPS = Number(arg("gif-fps", 15));
const GIF_WIDTH = Number(arg("gif-width", 960));
const STILLS = arg("stills", null);
const GIF_ONLY = process.argv.includes("--gif-only");
const WORK = arg("work", path.join(os.tmpdir(), "hermes-motion"));
const CHROME =
  process.env.CHROME_PATH || "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe";

function run(cmd, args, input) {
  return new Promise((resolve, reject) => {
    const p = spawn(cmd, args, { stdio: [input ? "pipe" : "ignore", "inherit", "inherit"] });
    p.on("error", reject);
    p.on("exit", (code) => (code === 0 ? resolve() : reject(new Error(`${cmd} exited with ${code}`))));
    if (input) input(p.stdin);
  });
}

async function openPage() {
  const browser = await puppeteer.launch({
    executablePath: CHROME,
    headless: true,
    args: ["--allow-file-access-from-files", "--hide-scrollbars", "--force-color-profile=srgb", "--font-render-hinting=none"],
  });
  const page = await browser.newPage();
  await page.setViewport({ width: 1920, height: 1080, deviceScaleFactor: 1 });
  const url = pathToFileURL(path.join(HERE, "index.html")).href + "?render=1";
  await page.goto(url, { waitUntil: "load" });
  // Make sure fonts and every screenshot (including CSS background crops) are decoded.
  await page.evaluate(async () => {
    await document.fonts.ready;
    await Promise.all(
      window.ASSETS.map((src) => {
        const img = new Image();
        img.src = src;
        return img.decode();
      }),
    );
    await Promise.all(Array.from(document.images).map((i) => i.decode().catch(() => {})));
  });
  const duration = await page.evaluate(() => window.DURATION);
  return { browser, page, duration };
}

async function frame(page, t) {
  await page.evaluate((t) => window.seek(t), t);
  return page.screenshot({ type: "png", optimizeForSpeed: true });
}

// Pipes frames into a lossless master video.
async function capture(page, duration, fps, out) {
  const total = Math.round(duration * fps);
  console.log(`Rendering ${total} frames (${duration.toFixed(2)} s @ ${fps} fps) -> ${out}`);
  await run(
    "ffmpeg",
    ["-y", "-loglevel", "error", "-f", "image2pipe", "-framerate", String(fps), "-c:v", "png", "-i", "-",
      "-c:v", "libx264rgb", "-qp", "0", "-preset", "ultrafast", out],
    async (stdin) => {
      for (let i = 0; i < total; i++) {
        const buf = await frame(page, i / fps);
        if (!stdin.write(buf)) await new Promise((r) => stdin.once("drain", r));
        if (i % fps === 0) process.stdout.write(`\r  frame ${i}/${total}`);
      }
      stdin.end();
      process.stdout.write(`\r  frame ${total}/${total}\n`);
    },
  );
}

async function main() {
  fs.mkdirSync(WORK, { recursive: true });
  const { browser, page, duration } = await openPage();
  try {
    if (STILLS) {
      for (const s of STILLS.split(",")) {
        const t = Number(s);
        const out = path.join(WORK, `still-${t.toFixed(2)}.png`);
        fs.writeFileSync(out, await frame(page, t));
        console.log(out);
      }
      return;
    }

    fs.mkdirSync(MEDIA, { recursive: true });

    // Pass 1: full-motion master for the MP4.
    if (!GIF_ONLY) {
      const master = path.join(WORK, "master.mkv");
      await capture(page, duration, FPS, master);
      const mp4 = path.join(MEDIA, "hermes-features.mp4");
      await run("ffmpeg", ["-y", "-loglevel", "error", "-i", master,
        "-c:v", "libx264", "-preset", "slow", "-crf", "18", "-pix_fmt", "yuv420p", "-movflags", "+faststart", mp4]);
      console.log(mp4);
    }

    // Pass 2: "calm" master for the GIF (no background drift or camera moves), captured
    // at the GIF frame rate. GIF frames can only reuse pixels that did not change, so
    // this keeps the file a fraction of the size.
    await page.evaluate(() => window.setCalm(true));
    const calm = path.join(WORK, "master-calm.mkv");
    await capture(page, duration, GIF_FPS, calm);
    await browser.close();

    const gif = path.join(MEDIA, "hermes-features.gif");
    const palette = path.join(WORK, "palette.png");
    const scale = `scale=${GIF_WIDTH}:-1:flags=lanczos`;
    await run("ffmpeg", ["-y", "-loglevel", "error", "-i", calm,
      "-vf", `${scale},palettegen=max_colors=256:stats_mode=diff`, palette]);
    await run("ffmpeg", ["-y", "-loglevel", "error", "-i", calm, "-i", palette,
      "-lavfi", `${scale}[v];[v][1:v]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle`,
      "-loop", "0", gif]);
    console.log(gif);
  } finally {
    if (browser.connected) await browser.close();
  }
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
