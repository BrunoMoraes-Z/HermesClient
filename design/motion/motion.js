// Hermes Client feature video.
//
// Deterministic: every frame is a pure function of `t` (seconds). `window.seek(t)`
// applies the frame; `window.DURATION` and `window.ASSETS` are read by render.cjs.
// Without a `?t=` query the page plays itself in real time for previewing.
"use strict";

const ROOT = "../../";
const IMG = {
  logo: ROOT + "assets/branding/logo.svg",
  library: ROOT + "assets/screenshots/library.png",
  palette: ROOT + "assets/screenshots/command-palette.png",
  appearance: ROOT + "assets/screenshots/appearance.png",
  sandbox: ROOT + "design/impl/sandbox-permissions-header-chip.png",
  logs: ROOT + "design/impl/logs-console-follow.png",
  worlds: ROOT + "design/impl/instance-worlds-real.png",
  discover: ROOT + "design/impl/discover.png",
  curseforge: ROOT + "design/impl/discover-curseforge-real.png",
  importPack: ROOT + "design/impl/import-preview-mock.png",
  skins: ROOT + "design/impl/skins-3d-front.png",
  skinFront: ROOT + "design/impl/skins-3d-front.png",
  skinSide: ROOT + "design/impl/skins-3d-side.png",
  skinBack: ROOT + "design/impl/skins-3d-back.png",
  hub: ROOT + "design/impl/server-hub-16-home-en.png",
  hubConsole: ROOT + "design/impl/server-hub-22-console-en.png",
  wizard: ROOT + "design/screens/39-local-wizard-1-type.png",
  plugins: ROOT + "design/screens/51-local-plugins.png",
  localWorlds: ROOT + "design/screens/48-local-worlds.png",
  dracula: ROOT + "design/impl/library-dracula-ptbr.png",
};
window.ASSETS = Object.values(IMG);

// "Calm" mode (used for the GIF): no background drift and no slow camera moves, so
// frames between animations are identical and the GIF stays small.
let CALM = new URLSearchParams(location.search).has("calm");
window.setCalm = (on) => { CALM = !!on; };

// ---------------------------------------------------------------- math
const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x));
const lerp = (a, b, k) => a + (b - a) * k;
const E = {
  outCubic: (t) => 1 - Math.pow(1 - t, 3),
  inCubic: (t) => t * t * t,
  inOutCubic: (t) => (t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2),
  outQuint: (t) => 1 - Math.pow(1 - t, 5),
  inOutSine: (t) => -(Math.cos(Math.PI * t) - 1) / 2,
  outBack: (t) => { const c1 = 1.4, c3 = c1 + 1; return 1 + c3 * Math.pow(t - 1, 3) + c1 * Math.pow(t - 1, 2); },
};
const prog = (t, start, dur) => clamp((t - start) / dur);

// Deterministic PRNG for background decoration.
function rng(seed) {
  let s = seed >>> 0;
  return () => { s = (s * 1664525 + 1013904223) >>> 0; return s / 4294967296; };
}

// ---------------------------------------------------------------- dom helpers
const stage = document.getElementById("stage");
function h(html) {
  const tpl = document.createElement("template");
  tpl.innerHTML = html.trim();
  return tpl.content.firstElementChild;
}
const $ = (root, sel) => root.querySelector(sel);
const $$ = (root, sel) => Array.from(root.querySelectorAll(sel));

function setT(el, { o = 1, x = 0, y = 0, s = 1, r = 0, blur = 0 } = {}) {
  el.style.opacity = o;
  el.style.transform = `translate(${x}px, ${y}px) scale(${s}) rotate(${r}deg)`;
  el.style.filter = blur > 0.05 ? `blur(${blur}px)` : "none";
}

// Generic entrance: fades and slides in from (dx, dy) with optional scale.
function enter(el, t, delay, { dur = 0.75, dx = 0, dy = 40, s0 = 1, ease = E.outCubic, blur = 0 } = {}) {
  if (CALM && el.matches(".win, .thumb, .ucard")) {
    // GIF: reveal large panels with a wipe instead of moving them, so each frame
    // only changes a strip of pixels.
    const k = E.inOutCubic(prog(t, delay, dur * 0.8));
    const r = (1 - k) * 100;
    el.style.opacity = k > 0 ? 1 : 0;
    el.style.transform = "none";
    el.style.clipPath = Math.abs(dx) >= Math.abs(dy) ? `inset(0 0 0 ${r}%)` : `inset(${r}% 0 0 0)`;
    return;
  }
  const k = ease(prog(t, delay, dur));
  const kb = E.outCubic(prog(t, delay, dur));
  setT(el, { o: clamp(kb * 1.4), x: dx * (1 - k), y: dy * (1 - k), s: lerp(s0, 1, k), blur: blur * (1 - kb) });
}

const ICONS = {
  folderX: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/><path d="M10 11l4 4M14 11l-4 4"/>',
  ban: '<circle cx="12" cy="12" r="9"/><path d="M5.6 5.6l12.8 12.8"/>',
  globe: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c3 3.2 3 14.8 0 18M12 3c-3 3.2-3 14.8 0 18"/>',
  link: '<path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1"/><path d="M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1"/>',
  scan: '<path d="M4 8V5a1 1 0 0 1 1-1h3M16 4h3a1 1 0 0 1 1 1v3M20 16v3a1 1 0 0 1-1 1h-3M8 20H5a1 1 0 0 1-1-1v-3"/><path d="M7 12h10"/>',
  shield: '<path d="M12 3l8 3v6c0 5-3.5 8-8 9-4.5-1-8-4-8-9V6z"/><path d="M8.5 12l2.5 2.5 4.5-5"/>',
  layers: '<path d="M12 3l9 5-9 5-9-5z"/><path d="M3 13l9 5 9-5"/>',
  clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
  play: '<path d="M7 4.5v15l12-7.5z"/>',
  search: '<circle cx="11" cy="11" r="7"/><path d="M20 20l-4-4"/>',
  download: '<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>',
  box: '<path d="M12 3l8 4.5v9L12 21l-8-4.5v-9z"/><path d="M4 7.5l8 4.5 8-4.5M12 12v9"/>',
  user: '<circle cx="12" cy="8" r="4"/><path d="M4 21c0-4 3.6-7 8-7s8 3 8 7"/>',
  wifiOff: '<path d="M2 2l20 20M8.5 16.4a5 5 0 0 1 7 0M5 12.9a10 10 0 0 1 5.2-2.7M19 12.9a10 10 0 0 0-2-1.5M2 8.8a15 15 0 0 1 4.2-2.6M22 8.8A15 15 0 0 0 11 5"/><circle cx="12" cy="20" r="0.6"/>',
  shirt: '<path d="M8 3l-5 3 2 5 3-1v11h8V10l3 1 2-5-5-3c-.5 1.8-2 3-4 3s-3.5-1.2-4-3z"/>',
  terminal: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M7 9l3 3-3 3M13 15h4"/>',
  server: '<rect x="3" y="4" width="18" height="7" rx="2"/><rect x="3" y="13" width="18" height="7" rx="2"/><path d="M7 7.5h.01M7 16.5h.01"/>',
  puzzle: '<path d="M10 3h4v3a2 2 0 1 0 4 0h3v5h-3a2 2 0 1 0 0 4h3v6h-6v-3a2 2 0 1 0-4 0v3H3v-6h3a2 2 0 1 0 0-4H3V6h7z"/>',
  palette: '<path d="M12 3a9 9 0 1 0 0 18c1.5 0 2-1 2-2s-1-1.5-1-2.5S14 15 15 15h2a4 4 0 0 0 4-4c0-4.4-4-8-9-8z"/><circle cx="7.5" cy="11" r="1"/><circle cx="10" cy="7" r="1"/><circle cx="15" cy="7.5" r="1"/>',
  languages: '<path d="M4 5h8M8 3v2M5.5 5c.8 3 3 5.5 6 7M10.5 5c-.8 3.5-3.4 6.5-6.5 8"/><path d="M13 21l4-9 4 9M14.5 18h5"/>',
  command: '<path d="M9 6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3z"/>',
  check: '<path d="M5 12.5l4.5 4.5L19 7.5"/>',
  refresh: '<path d="M20 11a8 8 0 0 0-14.7-4.4L4 8M4 4v4h4M4 13a8 8 0 0 0 14.7 4.4L20 16M20 20v-4h-4"/>',
};
const icon = (name, tone = "accent") =>
  `<div class="ico tone-${tone}"><svg viewBox="0 0 24 24">${ICONS[name]}</svg></div>`;

// ---------------------------------------------------------------- background
const bg = h(`<div style="position:absolute;inset:0"></div>`);
stage.appendChild(bg);
const glowA = h(`<div class="bg-glow"></div>`);
const glowB = h(`<div class="bg-glow b"></div>`);
const grid = h(`<div class="bg-grid"></div>`);
bg.append(glowA, glowB, grid);
const blocks = [];
{
  const r = rng(7);
  for (let i = 0; i < 14; i++) {
    const size = 24 + Math.floor(r() * 46);
    const el = h(`<div class="block"></div>`);
    el.style.width = el.style.height = size + "px";
    bg.appendChild(el);
    blocks.push({ el, x: r() * 1920, y: r() * 1080, speed: 6 + r() * 14, rot: r() * 40 - 20, phase: r() * 6.28 });
  }
}
function updateBackground(t) {
  if (CALM) t = 0;
  glowA.style.transform = `translate(${-200 + Math.sin(t * 0.25) * 180 + 900}px, ${-300 + Math.cos(t * 0.2) * 120}px)`;
  glowB.style.transform = `translate(${-300 + Math.cos(t * 0.18) * 160}px, ${400 + Math.sin(t * 0.22) * 140}px)`;
  grid.style.transform = `translate(${(t * 8) % 80}px, ${(t * 5) % 80}px)`;
  for (const b of blocks) {
    const y = ((b.y - t * b.speed) % 1180 + 1180) % 1180 - 50;
    b.el.style.transform = `translate(${b.x + Math.sin(t * 0.5 + b.phase) * 20}px, ${y}px) rotate(${b.rot + t * 4}deg)`;
    b.el.style.opacity = 0.45 + 0.3 * Math.sin(t * 0.7 + b.phase);
  }
}

// ---------------------------------------------------------------- persistent chrome
const brand = h(`<div class="brand"><img src="${IMG.logo}"><span>Hermes Client</span></div>`);
const progress = h(`<div class="progress"></div>`);
const calmWipe = h(`<div class="wipe-line calm"></div>`);
stage.append(brand, progress, calmWipe);

// ---------------------------------------------------------------- scene building blocks
function titleHTML(lines) {
  // lines: array of strings; words wrapped in *stars* are accent-coloured.
  return lines
    .map((line) => `<span class="line">${line
      .split(" ")
      .map((w) => (w.startsWith("*") ? `<span class="w accent">${w.replace(/\*/g, "")}</span>` : `<span class="w">${w}</span>`))
      .join(" ")}</span>`)
    .join("");
}

function copyBlock({ num, kicker, title, subtitle, pills = "", bullets = [] }) {
  return `<div class="copy">
    <div class="kicker"><span class="bar"></span><span><b>${num}</b>&nbsp;&nbsp;${kicker}</span></div>
    <div class="title">${titleHTML(title)}</div>
    <div class="subtitle">${subtitle}</div>
    ${pills}
    <div class="bullets">${bullets.map((b) => `<div class="bullet">${icon(b.icon, b.tone)}<span>${b.text}</span></div>`).join("")}</div>
  </div>`;
}

// Animates the left text column; returns nothing. Delays in scene-local seconds.
function animateCopy(root, t, { bulletStart = 0.85, bulletGap = 0.16 } = {}) {
  const bar = $(root, ".kicker .bar");
  const kick = $(root, ".kicker span:last-child");
  bar.style.transform = `scaleX(${E.outQuint(prog(t, 0.05, 0.6))})`;
  enter(kick, t, 0.12, { dx: -30, dy: 0, dur: 0.6 });
  $$(root, ".title .w").forEach((w, i) => {
    const k = E.outQuint(prog(t, 0.18 + i * 0.06, 0.8));
    w.style.transform = `translateY(${(1 - k) * 105}%)`;
  });
  enter($(root, ".subtitle"), t, 0.5, { dy: 24, dur: 0.7 });
  $$(root, ".pills .pill, .swatches .swatch").forEach((p, i) => enter(p, t, 0.65 + i * 0.07, { dy: 18, s0: 0.85, dur: 0.55, ease: E.outBack }));
  $$(root, ".bullet").forEach((b, i) => enter(b, t, bulletStart + i * bulletGap, { dx: -40, dy: 0, dur: 0.6 }));
}

// App window built from a screenshot, with a slow camera move ("Ken Burns").
function windowEl({ src, x, y, w, natW, natH, label = "" }) {
  const hgt = Math.round((w * natH) / natW);
  const el = h(`<div class="win" style="left:${x}px;top:${y}px;width:${w}px;height:${hgt}px">
    <div class="cam"><img src="${src}"></div>${label ? `<div class="label">${label}</div>` : ""}</div>`);
  el._h = hgt;
  el._w = w;
  return el;
}
function camera(win, t, dur, { ox = 0.5, oy = 0.5, s0 = 1, s1 = 1.08, dx = 0, dy = 0 }) {
  const k = CALM ? 0 : E.inOutSine(clamp(t / dur));
  const cam = $(win, ".cam");
  cam.style.transformOrigin = `${ox * 100}% ${oy * 100}%`;
  cam.style.transform = `translate(${dx * k}px, ${dy * k}px) scale(${lerp(s0, s1, k)})`;
}

// Cropped view of a screenshot (natural-pixel crop rectangle), used for callout cards.
function cropStyle(src, natW, natH, cx, cy, cw, outW) {
  const z = outW / cw;
  return `background-image:url('${src}');background-size:${natW * z}px ${natH * z}px;background-position:${-cx * z}px ${-cy * z}px;`;
}

// ---------------------------------------------------------------- scenes
const scenes = [];
function addScene(def) {
  def.root = h(`<div class="scene"></div>`);
  stage.insertBefore(def.root, brand);
  def.build(def.root);
  scenes.push(def);
}

const OVERLAP = 0.45; // cross-fade between scenes
let cursor = 0;
function slot(dur) { const s = cursor; cursor += dur - OVERLAP; return { start: s, dur }; }

// 0 — intro ------------------------------------------------------------
addScene({
  ...slot(2.9),
  chrome: false,
  build(root) {
    root.appendChild(h(`<div class="center">
      <div class="logo-wrap"><div class="ring"></div><img src="${IMG.logo}"></div>
      <div class="big-title">${"Hermes Client".split("").map((c) => `<span class="ch">${c === " " ? "&nbsp;" : c}</span>`).join("")}</div>
      <div class="big-sub">A <em>fast</em>, <em>secure</em> Minecraft launcher</div>
    </div>`));
  },
  update(root, t) {
    const logo = $(root, ".logo-wrap img");
    const k = prog(t, 0.05, 0.9);
    setT(logo, { o: clamp(k * 3), s: lerp(0.4, 1, E.outBack(k)), r: lerp(-14, 0, E.outCubic(k)) });
    const ring = $(root, ".ring");
    const rk = prog(t, 0.35, 1.1);
    setT(ring, { o: (1 - rk) * (rk > 0 ? 1 : 0), s: lerp(0.7, 1.35, E.outCubic(rk)) });
    $$(root, ".big-title .ch").forEach((c, i) => {
      const ck = E.outQuint(prog(t, 0.45 + i * 0.035, 0.7));
      setT(c, { o: ck, y: (1 - ck) * 60, blur: (1 - ck) * 8 });
    });
    enter($(root, ".big-sub"), t, 1.05, { dy: 26, dur: 0.8 });
  },
});

// 1 — sandbox -----------------------------------------------------------
addScene({
  ...slot(4.8),
  build(root) {
    root.innerHTML = copyBlock({
      num: "01", kicker: "Sandbox",
      title: ["Every instance", "runs *isolated*"],
      subtitle: "An operating-system sandbox around each game, so a bad mod stays in its box.",
      bullets: [
        { icon: "folderX", tone: "danger", text: "No access to your files" },
        { icon: "ban", tone: "danger", text: "No child processes" },
        { icon: "globe", tone: "accent", text: "Controlled network" },
        { icon: "link", tone: "warning", text: "Links and clipboard ask first" },
        { icon: "scan", tone: "success", text: "Malware scan before launch" },
      ],
    });
    root.append(
      windowEl({ src: IMG.sandbox, natW: 1296, natH: 808, x: 880, y: 150, w: 960 }),
      windowEl({ src: IMG.logs, natW: 1266, natH: 794, x: 1080, y: 560, w: 760 }),
      h(`<div class="toast" style="left:900px;top:640px">
          ${icon("shield", "danger")}
          <div><div class="t1"><span class="tag sandbox">SANDBOX</span>&nbsp; Blocked: read of Chrome cookies</div>
          <div class="t2">by coolmod-1.0.jar</div></div></div>`),
    );
  },
  update(root, t, dur) {
    animateCopy(root, t);
    const [w1, w2] = $$(root, ".win");
    enter(w1, t, 0.2, { dx: 160, dy: 0, s0: 0.94, dur: 1.0, ease: E.outQuint });
    camera(w1, t, dur, { ox: 0.6, oy: 0, s1: 1.1 });
    enter(w2, t, 1.2, { dx: 0, dy: 160, s0: 0.92, dur: 0.95, ease: E.outQuint });
    camera(w2, t - 1.2, dur - 1.2, { ox: 0.6, oy: 0.5, s0: 1.0, s1: 1.12 });
    enter($(root, ".toast"), t, 2.1, { dx: 0, dy: 30, s0: 0.85, dur: 0.6, ease: E.outBack });
  },
});

// 2 — library ------------------------------------------------------------
const LOADERS = [
  ["Vanilla", "#3dbe7e"], ["Fabric", "#dbb68a"], ["Quilt", "#bd93f9"], ["Forge", "#e8a93a"], ["NeoForge", "#f0605d"],
];
addScene({
  ...slot(4.0),
  build(root) {
    root.innerHTML = copyBlock({
      num: "02", kicker: "Library",
      title: ["Every version,", "every *loader*"],
      subtitle: "From beta 1.7.3 to the latest release, organized your way.",
      pills: `<div class="pills">${LOADERS.map(([n, c]) => `<span class="pill"><span class="dot" style="background:${c}"></span>${n}</span>`).join("")}</div>`,
      bullets: [
        { icon: "layers", tone: "accent", text: "Groups, filters and sorting" },
        { icon: "clock", tone: "accent", text: "Play time per instance and in total" },
        { icon: "play", tone: "success", text: "Quick join a world or server" },
      ],
    });
    root.append(
      windowEl({ src: IMG.library, natW: 1282, natH: 801, x: 880, y: 150, w: 960 }),
      windowEl({ src: IMG.worlds, natW: 1618, natH: 1009, x: 1100, y: 560, w: 740 }),
      h(`<div class="toast" style="left:960px;top:470px">
          ${icon("play", "success")}
          <div><div class="t1">Joining “Survival Island”</div>
          <div class="t2">Tekkit Classic · straight into the world</div></div></div>`),
    );
  },
  update(root, t, dur) {
    animateCopy(root, t, { bulletStart: 1.1 });
    const [w1, w2] = $$(root, ".win");
    enter(w1, t, 0.2, { dx: 160, dy: 0, s0: 0.94, dur: 1.0, ease: E.outQuint });
    camera(w1, t, dur, { ox: 0, oy: 0, s1: 1.16 });
    enter(w2, t, 1.25, { dx: 0, dy: 160, s0: 0.92, dur: 0.95, ease: E.outQuint });
    camera(w2, t - 1.25, dur - 1.25, { ox: 0.3, oy: 0.3, s1: 1.1 });
    enter($(root, ".toast"), t, 2.1, { dy: 30, s0: 0.85, dur: 0.6, ease: E.outBack });
  },
});

// 3 — discover -----------------------------------------------------------
const PLATFORMS = [["Modrinth", "#1bd96a"], ["CurseForge", "#f16436"], ["Technic", "#4f8cff"], ["FTB", "#e5e9ef"]];
addScene({
  ...slot(3.8),
  build(root) {
    root.innerHTML = copyBlock({
      num: "03", kicker: "Discover",
      title: ["Mods & *modpacks*", "from everywhere"],
      subtitle: "Search, install and update, with dependencies resolved for you.",
      pills: `<div class="pills">${PLATFORMS.map(([n, c]) => `<span class="pill"><span class="dot" style="background:${c}"></span>${n}</span>`).join("")}</div>`,
      bullets: [
        { icon: "search", tone: "accent", text: "Mods, shaders, resource & data packs" },
        { icon: "box", tone: "accent", text: "Import .mrpack, CurseForge, Prism" },
        { icon: "shield", tone: "success", text: "Hash-verified, zip-slip-safe" },
      ],
    });
    root.append(
      windowEl({ src: IMG.discover, natW: 1618, natH: 1009, x: 880, y: 150, w: 960 }),
      windowEl({ src: IMG.curseforge, natW: 1618, natH: 1009, x: 1100, y: 560, w: 740 }),
    );
  },
  update(root, t, dur) {
    animateCopy(root, t, { bulletStart: 1.1 });
    const [w1, w2] = $$(root, ".win");
    enter(w1, t, 0.2, { dx: 160, dy: 0, s0: 0.94, dur: 1.0, ease: E.outQuint });
    camera(w1, t, dur, { ox: 0.45, oy: 0, s1: 1.14 });
    enter(w2, t, 1.1, { dx: 0, dy: 160, s0: 0.92, dur: 0.95, ease: E.outQuint });
    camera(w2, t - 1.1, dur - 1.1, { ox: 0.5, oy: 0.35, s1: 1.1 });
  },
});

// 4 — accounts & skins ---------------------------------------------------
const SKIN_CROP = { cx: 388, cy: 128, cw: 410, ch: 575 };
addScene({
  ...slot(3.8),
  build(root) {
    root.innerHTML = copyBlock({
      num: "04", kicker: "Accounts & skins",
      title: ["All your *accounts*,", "one click away"],
      subtitle: "Microsoft sign-in, offline profiles and a skin library.",
      bullets: [
        { icon: "user", tone: "accent", text: "Multiple Microsoft accounts" },
        { icon: "wifiOff", tone: "accent", text: "Offline profiles for LAN play" },
        { icon: "shirt", tone: "success", text: "Skin library, capes, 3D preview" },
      ],
    });
    const cw = 330, ch = Math.round((SKIN_CROP.ch * cw) / SKIN_CROP.cw);
    const card = h(`<div class="thumb" style="left:1490px;top:330px;width:${cw}px;height:${ch + 58}px"></div>`);
    for (const src of [IMG.skinFront, IMG.skinSide, IMG.skinBack]) {
      card.appendChild(h(`<div class="crop" style="${cropStyle(src, 1296, 808, SKIN_CROP.cx, SKIN_CROP.cy, SKIN_CROP.cw, cw)}"></div>`));
    }
    card.appendChild(h(`<div class="cap">${ICONS.refresh ? `<svg viewBox="0 0 24 24" style="width:26px;height:26px;fill:none;stroke:#6a9eff;stroke-width:2.2;stroke-linecap:round;stroke-linejoin:round">${ICONS.refresh}</svg>` : ""}3D preview</div>`));
    root.append(
      windowEl({ src: IMG.skins, natW: 1296, natH: 808, x: 880, y: 210, w: 960 }),
      card,
      h(`<div class="toast" style="left:930px;top:800px">
          ${icon("check", "success")}
          <div><div class="t1">Now playing as brunoAlt</div>
          <div class="t2">Microsoft account · game verified</div></div></div>`),
    );
  },
  update(root, t, dur) {
    animateCopy(root, t, { bulletStart: 0.95 });
    const w1 = $(root, ".win");
    enter(w1, t, 0.2, { dx: 160, dy: 0, s0: 0.94, dur: 1.0, ease: E.outQuint });
    camera(w1, t, dur, { ox: 0, oy: 0, s1: 1.12 });
    const card = $(root, ".thumb");
    enter(card, t, 0.9, { dx: 120, dy: 0, s0: 0.9, dur: 0.9, ease: E.outQuint });
    // Turntable: front -> side -> back -> side -> front, cross-faded.
    const crops = $$(card, ".crop");
    const seq = [0, 1, 2, 1, 0, 1, 2];
    const ph = Math.max(0, t - 1.4) / 0.42;
    const i = Math.min(seq.length - 1, Math.floor(ph));
    const f = clamp((ph - i) * 3 - 2); // hold, then a quick cross-fade
    crops.forEach((c, j) => {
      const a = (seq[i] === j ? 1 - f : 0) + (seq[Math.min(seq.length - 1, i + 1)] === j ? f : 0);
      c.style.opacity = i === seq.length - 1 ? (seq[i] === j ? 1 : 0) : a;
    });
    enter($(root, ".toast"), t, 2.0, { dy: 30, s0: 0.85, dur: 0.6, ease: E.outBack });
  },
});

// 5 — server hub ---------------------------------------------------------
addScene({
  ...slot(4.2),
  build(root) {
    root.innerHTML = copyBlock({
      num: "05", kicker: "Server Hub",
      title: ["Run your *servers*", "from the launcher"],
      subtitle: "Remote panels and local servers, side by side.",
      bullets: [
        { icon: "terminal", tone: "accent", text: "RCON console with history" },
        { icon: "server", tone: "accent", text: "Pterodactyl and Pelican panels" },
        { icon: "puzzle", tone: "success", text: "Local servers: wizard, plugins, worlds" },
      ],
    });
    root.append(windowEl({ src: IMG.hub, natW: 1296, natH: 808, x: 880, y: 96, w: 960 }));
    // Close-ups: [source, natural size, crop x/y/width, caption]
    const cards = [
      [IMG.hubConsole, 1296, 808, 105, 255, 560, "Live console", "terminal"],
      [IMG.wizard, 1280, 800, 165, 240, 620, "Server wizard", "server"],
      [IMG.plugins, 1280, 800, 95, 315, 620, "Plugins", "puzzle"],
    ];
    cards.forEach(([src, nw, nh, cx, cy, cw, cap, ic], i) => {
      const w = 300, hh = 170;
      root.appendChild(h(`<div class="thumb" style="left:${880 + i * 330}px;top:700px;width:${w}px;height:${hh + 58}px">
        <div class="crop" style="${cropStyle(src, nw, nh, cx, cy, cw, w)}"></div>
        <div class="cap"><svg viewBox="0 0 24 24" style="width:24px;height:24px;fill:none;stroke:#6a9eff;stroke-width:2.2;stroke-linecap:round;stroke-linejoin:round">${ICONS[ic]}</svg>${cap}</div></div>`));
    });
  },
  update(root, t, dur) {
    animateCopy(root, t, { bulletStart: 0.95 });
    const w1 = $(root, ".win");
    enter(w1, t, 0.2, { dx: 160, dy: 0, s0: 0.94, dur: 1.0, ease: E.outQuint });
    camera(w1, t, dur, { ox: 0.3, oy: 0, s1: 1.1 });
    $$(root, ".thumb").forEach((el, i) => {
      enter(el, t, 1.0 + i * 0.22, { dx: 0, dy: 110, s0: 0.9, dur: 0.8, ease: E.outQuint });
      const crop = $(el, ".crop");
      const k = CALM ? 0 : E.inOutSine(clamp((t - 1.0) / (dur - 1.0)));
      crop.style.transform = `scale(${1 + 0.08 * k})`;
      crop.style.transformOrigin = "30% 30%";
    });
  },
});

// 6 — themes, languages, command palette ---------------------------------
const SWATCHES = ["#4f8cff", "#bd93f9", "#3dbe7e", "#e8a93a", "#f0605d", "#ff79c6", "#22c1c3"];
addScene({
  ...slot(4.2),
  build(root) {
    root.innerHTML = copyBlock({
      num: "06", kicker: "Make it yours",
      title: ["Themes &", "*languages*"],
      subtitle: "Six built-in themes, custom TOML themes and any accent color.",
      pills: `<div class="swatches">${SWATCHES.map((c) => `<span class="swatch" style="background:${c}"></span>`).join("")}</div>`,
      bullets: [
        { icon: "languages", tone: "accent", text: "English and Português, live switch" },
        { icon: "command", tone: "accent", text: "Command palette: Ctrl K for everything" },
      ],
    });
    const w = windowEl({ src: IMG.library, natW: 1282, natH: 801, x: 880, y: 150, w: 960 });
    // The Dracula capture includes a 31 px native title bar (1282x832): shift it up to line up with the Hermes capture.
    const over = h(`<img class="over" src="${IMG.dracula}" style="position:absolute;left:0;top:${(-31 / 801) * 100}%;width:100%;height:${(832 / 801) * 100}%">`);
    $(w, ".cam").appendChild(over);
    w.appendChild(h(`<div class="wipe-line"></div>`));
    root.append(
      w,
      h(`<div class="lang" style="left:1450px;top:110px"><div class="knob"></div><span>English</span><span>Português</span></div>`),
      windowEl({ src: IMG.palette, natW: 1282, natH: 801, x: 1150, y: 540, w: 690 }),
    );
  },
  update(root, t, dur) {
    animateCopy(root, t, { bulletStart: 1.05, bulletGap: 0.2 });
    const [w1, w2] = $$(root, ".win");
    enter(w1, t, 0.2, { dx: 160, dy: 0, s0: 0.94, dur: 1.0, ease: E.outQuint });
    camera(w1, t, dur, { ox: 0, oy: 0, s1: 1.08 });
    // Theme + language wipe from Hermes/English to Dracula/Português.
    const wk = E.inOutCubic(prog(t, 1.25, 0.9));
    const pct = (1 - wk) * 100;
    $(w1, ".over").style.clipPath = `inset(0 0 0 ${pct}%)`;
    const line = $(w1, ".wipe-line");
    line.style.left = `${(pct / 100) * w1._w - 2}px`;
    line.style.opacity = wk > 0 && wk < 1 ? 1 : 0;
    const lang = $(root, ".lang");
    enter(lang, t, 0.7, { dy: -30, s0: 0.9, dur: 0.6, ease: E.outBack });
    const spans = $$(lang, "span");
    const knob = $(lang, ".knob");
    const a = spans[0], b = spans[1];
    const kx = lerp(a.offsetLeft, b.offsetLeft, wk) + 6;
    const kw = lerp(a.offsetWidth, b.offsetWidth, wk) - 12;
    knob.style.left = kx + "px";
    knob.style.width = kw + "px";
    a.style.color = wk < 0.5 ? "#fff" : "var(--muted)";
    b.style.color = wk >= 0.5 ? "#fff" : "var(--muted)";
    enter(w2, t, 2.35, { dx: 0, dy: 140, s0: 0.9, dur: 0.85, ease: E.outQuint });
    camera(w2, t - 2.35, dur - 2.35, { ox: 0.5, oy: 0.2, s1: 1.1 });
  },
});

// 7 — signed updates -----------------------------------------------------
addScene({
  ...slot(3.2),
  build(root) {
    root.innerHTML = copyBlock({
      num: "07", kicker: "Updates",
      title: ["Signed", "*auto-updates*"],
      subtitle: "Delivered through GitHub Releases and verified before anything is installed.",
      bullets: [
        { icon: "refresh", tone: "accent", text: "Stable and pre-release channels" },
      ],
    });
    root.appendChild(h(`<div class="ucard" style="left:900px;top:250px">
      <div class="head"><img src="${IMG.logo}"><div><div class="h1">Hermes Client 1.0.0</div><div class="h2">Update available · Stable channel</div></div><span class="chip">Ready</span></div>
      <div class="track"><i></i></div>
      <div class="prog-label"><span class="pl">Downloading…</span><span class="pc">0%</span></div>
      <div class="check">${icon("check", "success")}<span>Ed25519 signature verified</span></div>
      <div class="check">${icon("check", "success")}<span>SHA-256 checked for every package</span></div>
      <div class="check">${icon("check", "success")}<span>Never installs an older version</span></div>
      <div class="btn"><svg viewBox="0 0 24 24" style="width:28px;height:28px;fill:none;stroke:#fff;stroke-width:2.4;stroke-linecap:round;stroke-linejoin:round">${ICONS.refresh}</svg>Restart to update</div>
    </div>`));
  },
  update(root, t) {
    animateCopy(root, t);
    const card = $(root, ".ucard");
    enter(card, t, 0.25, { dx: 160, dy: 0, s0: 0.94, dur: 1.0, ease: E.outQuint });
    const dk = E.inOutCubic(prog(t, 0.7, 1.1));
    $(card, ".track i").style.width = dk * 100 + "%";
    $(card, ".pc").textContent = Math.round(dk * 100) + "%";
    $(card, ".pl").textContent = dk < 1 ? "Downloading…" : "Downloaded and verified";
    $(card, ".chip").style.opacity = E.outCubic(prog(t, 2.45, 0.4));
    $$(card, ".check").forEach((c, i) => enter(c, t, 1.0 + i * 0.35, { dx: -30, dy: 0, dur: 0.5 }));
    const btn = $(card, ".btn");
    const bk = prog(t, 2.35, 0.5);
    setT(btn, { o: 0.35 + 0.65 * E.outCubic(bk), s: 1 + 0.06 * Math.sin(Math.PI * bk) });
    btn.style.boxShadow = `0 0 ${40 * Math.sin(Math.PI * bk)}px rgba(79,140,255,0.8)`;
  },
});

// 8 — outro ----------------------------------------------------------------
addScene({
  ...slot(3.2),
  chrome: false,
  build(root) {
    root.appendChild(h(`<div class="center">
      <div class="logo-wrap" style="width:200px;height:200px;margin-bottom:44px"><img src="${IMG.logo}"></div>
      <div class="big-title" style="font-size:112px">Hermes Client</div>
      <div class="big-sub">Fast. Secure. Sandboxed.</div>
      <div class="meta-row"><span class="meta mono">github.com/BrunoMoraes-Z/HermesClient</span><span class="meta ver">v1.0.0</span></div>
    </div>`));
  },
  update(root, t) {
    enter($(root, ".logo-wrap"), t, 0.15, { dy: 0, s0: 0.6, dur: 0.9, ease: E.outBack });
    enter($(root, ".big-title"), t, 0.35, { dy: 40, dur: 0.8, ease: E.outQuint, blur: 6 });
    enter($(root, ".big-sub"), t, 0.6, { dy: 24, dur: 0.7 });
    $$(root, ".meta").forEach((m, i) => enter(m, t, 0.85 + i * 0.15, { dy: 24, s0: 0.9, dur: 0.7, ease: E.outBack }));
  },
});

const DURATION = cursor + OVERLAP; // last scene ends here
window.DURATION = DURATION;

// Feature scenes get a progress segment each.
const featureScenes = scenes.filter((s) => s.chrome !== false);
featureScenes.forEach(() => progress.appendChild(h(`<div class="seg"><i></i></div>`)));

// ---------------------------------------------------------------- frame
function seek(t) {
  updateBackground(t);
  calmWipe.style.opacity = 0;
  let wipe = 1; // calm mode: how far the previous scene has been wiped away (1 = gone)
  for (const sc of scenes) {
    const lt = t - sc.start;
    const visible = lt >= 0 && lt <= sc.dur;
    sc.root.style.visibility = visible ? "visible" : "hidden";
    if (!visible) { wipe = 1; continue; }
    const incoming = wipe; // captured before this scene computes its own exit
    sc.update(sc.root, lt, sc.dur);
    // Scene exit: drift left, fade. The very last scene fades out entirely so
    // the loop restarts from the bare background (first frame of the intro).
    const out = E.inCubic(prog(lt, sc.dur - OVERLAP - 0.05, OVERLAP + 0.05));
    if (CALM) {
      // GIF: wipe the outgoing scene away instead of cross-fading every pixel.
      sc.root.style.opacity = 1;
      sc.root.style.transform = "none";
      // The incoming scene only shows where the outgoing one has been wiped away.
      const w = E.inOutCubic(out);
      const left = out > 0 ? w * 100 : 0;
      const right = incoming < 1 ? (1 - incoming) * 100 : 0;
      sc.root.style.clipPath = left > 0 || right > 0 ? `inset(0 ${right}% 0 ${left}%)` : "none";
      wipe = w;
      if (out > 0 && out < 1) {
        calmWipe.style.opacity = 1;
        calmWipe.style.left = `${w * 1920 - 2}px`;
      }
    } else {
      sc.root.style.opacity = 1 - out;
      sc.root.style.transform = `translateX(${-70 * out}px)`;
    }
  }
  // Persistent chrome is visible while a feature scene is on screen.
  const first = featureScenes[0], last = featureScenes[featureScenes.length - 1];
  const chromeIn = E.outCubic(prog(t, first.start, 0.6)) * (1 - E.inCubic(prog(t, last.start + last.dur - OVERLAP, OVERLAP)));
  brand.style.opacity = chromeIn;
  progress.style.opacity = chromeIn;
  featureScenes.forEach((sc, i) => {
    const k = clamp((t - sc.start) / (sc.dur - OVERLAP));
    progress.children[i].firstChild.style.width = k * 100 + "%";
  });
}
window.seek = seek;

// ---------------------------------------------------------------- preview mode
const q = new URLSearchParams(location.search);
if (q.has("t")) {
  seek(parseFloat(q.get("t")) || 0);
} else if (!q.has("render")) {
  const t0 = performance.now();
  const tick = () => { seek(((performance.now() - t0) / 1000) % DURATION); requestAnimationFrame(tick); };
  requestAnimationFrame(tick);
}
