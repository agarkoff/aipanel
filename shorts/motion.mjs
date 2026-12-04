// Запись анимированной страницы: таймлайн считаем по длительности озвучки,
// кадры снимаем в разрешении устройства (1080×1920), собираем в mp4.
//
// Запуск: node shorts/motion.mjs 003 cards/003-timeline.html
// Результат: shorts/out/.tmp/<ролик>/{take.mp4,times.json}

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const SLUG = process.argv[2] || '003';
const PAGE = path.join(ROOT, 'shorts', process.argv[3] || 'cards/003-timeline.html');
const WORK = path.join(ROOT, 'shorts/out/.tmp', SLUG);
const FRAMES = path.join(WORK, 'frames');
const VOICE = path.join(ROOT, 'shorts/assets', SLUG, 'voice/timing.json');

const VIEW = { width: 1080, height: 1920 };
const SCALE = 1;

if (!fs.existsSync(VOICE)) throw new Error('нет timing.json — сначала voice.mjs');
const voice = JSON.parse(fs.readFileSync(VOICE, 'utf8'));
const dur = (id) => voice.lines.find((l) => l.id === id)?.duration ?? 0;

// Сцены идут за репликами: ролик не должен обгонять голос.
const pad = (d, min, extra) => Math.max(min, d + extra);
const s1 = 0.35;
const s2 = Number((s1 + pad(dur('01-hook'), 3.2, 0.9)).toFixed(2));
const s3 = Number((s2 + pad(dur('02-parts'), 4.2, 0.9)).toFixed(2));
const s4 = Number((s3 + pad(dur('03-rust'), 3.2, 0.8)).toFixed(2));
const end = Number((s4 + pad(dur('04-cta'), 3.8, 1.0)).toFixed(2));
const times = { s1, s2, s3, s4, end };

fs.mkdirSync(WORK, { recursive: true });
fs.rmSync(FRAMES, { recursive: true, force: true });
fs.mkdirSync(FRAMES, { recursive: true });
fs.writeFileSync(path.join(WORK, 'times.json'), JSON.stringify(times, null, 2), 'utf8');

const browser = await chromium.launch({ channel: 'chrome' }).catch(() => chromium.launch());
const ctx = await browser.newContext({
  viewport: VIEW,
  deviceScaleFactor: SCALE,
  colorScheme: 'dark',
});
const page = await ctx.newPage();
const cdp = await ctx.newCDPSession(page);

const frames = [];
let recording = false;
async function grabLoop() {
  while (recording) {
    const t = Date.now() / 1000;
    try {
      const shot = await cdp.send('Page.captureScreenshot', { format: 'jpeg', quality: 95, fromSurface: true });
      frames.push({ t, data: shot.data });
    } catch {
      break;
    }
    await new Promise((r) => setTimeout(r, 15));
  }
}

try {
  await cdp.send('Page.enable');
  await cdp.send('Emulation.setDeviceMetricsOverride', {
    width: VIEW.width,
    height: VIEW.height,
    deviceScaleFactor: SCALE,
    mobile: false,
  });
  await page.addInitScript((t) => {
    window.T = t;
  }, times);
  await page.goto(`file:///${PAGE.replace(/\\/g, '/')}`);
  await page.waitForTimeout(300);
  recording = true;
  const grabber = grabLoop();
  await page.waitForTimeout(end * 1000 + 250);
  recording = false;
  await grabber;
} finally {
  await ctx.close();
  await browser.close();
}

if (frames.length < 10) throw new Error(`слишком мало кадров: ${frames.length}`);
const first = frames[0].t;

frames.forEach((f, i) => {
  f.file = `f${String(i + 1).padStart(5, '0')}.jpg`;
  fs.writeFileSync(path.join(FRAMES, f.file), Buffer.from(f.data, 'base64'));
  delete f.data;
});

const lines = [];
for (let i = 0; i < frames.length; i++) {
  const start = frames[i].t - first;
  const next = i + 1 < frames.length ? frames[i + 1].t - first : end;
  lines.push(`file '${frames[i].file}'`);
  lines.push(`duration ${Math.max(1 / 60, next - start).toFixed(4)}`);
}
lines.push(`file '${frames[frames.length - 1].file}'`);
fs.writeFileSync(path.join(FRAMES, 'list.txt'), lines.join('\n'), 'utf8');

execFileSync(
  'ffmpeg',
  [
    '-y', '-loglevel', 'error',
    '-f', 'concat', '-safe', '0', '-i', path.join(FRAMES, 'list.txt'),
    '-fps_mode', 'vfr', '-pix_fmt', 'yuv420p',
    '-c:v', 'libx264', '-preset', 'medium', '-crf', '16',
    path.join(WORK, 'take.mp4'),
  ],
  { stdio: ['ignore', 'pipe', 'pipe'] },
);

fs.rmSync(FRAMES, { recursive: true, force: true });
console.log(`ok    take.mp4 — ${end} с, ${frames.length} кадров`);
console.log(`ok    сцены: ${JSON.stringify(times)}`);
