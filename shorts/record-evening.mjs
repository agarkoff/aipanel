// Запись анимированной страницы ролика про архитектуру: карточки хука и финала,
// таймлайн сцен по озвучке, кадры 1080×1920.
//
// Запуск: node shorts/record-evening.mjs 017
// PROBE=1 — только карточки и probe-кадры ключевых сцен, без видео.
// Результат: shorts/assets/017/{hook,cta}-evening.png, out/.tmp/017/{take.mp4,times.json,probe-*.png}

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { chromium } from 'playwright';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const SLUG = process.argv[2] || '017';
const ASSETS = path.join(ROOT, 'shorts/assets', SLUG);
const WORK = path.join(ROOT, 'shorts/out/.tmp', SLUG);
const FRAMES = path.join(WORK, 'frames');
const VOICE = path.join(ASSETS, 'voice/timing.json');
const PAGE = path.join(ROOT, 'shorts/cards', `${SLUG}-timeline.html`);
const META = JSON.parse(fs.readFileSync(path.join(ROOT, 'shorts/scripts', `${SLUG}.meta.json`), 'utf8'));
const PROBE = Boolean(process.env.PROBE);

const VIEW = { width: 1080, height: 1920 };

if (!fs.existsSync(VOICE)) throw new Error('нет timing.json — сначала voice.mjs');
const voice = JSON.parse(fs.readFileSync(VOICE, 'utf8'));
const dur = (id) => voice.lines.find((l) => l.id === id)?.duration ?? 0;

// Сцены идут за репликами: ролик не должен обгонять голос.
const pad = (d, min, extra) => Math.max(min, d + extra);
const s1 = 0.35;
const s2 = Number((s1 + pad(dur('01-hook'), 3.2, 0.7)).toFixed(2));
const s3 = Number((s2 + pad(dur('02-arch'), 3.6, 0.7)).toFixed(2));
const s4 = Number((s3 + pad(dur('03-ports'), 3.0, 0.6)).toFixed(2));
const s5 = Number((s4 + pad(dur('04-size'), 3.2, 0.6)).toFixed(2));
const end = Number((s5 + pad(dur('05-cta'), 3.0, 0.9)).toFixed(2));
const times = { s1, s2, s3, s4, s5, end };

fs.mkdirSync(ASSETS, { recursive: true });
fs.rmSync(WORK, { recursive: true, force: true });
fs.mkdirSync(FRAMES, { recursive: true });
fs.writeFileSync(path.join(WORK, 'times.json'), JSON.stringify(times, null, 2), 'utf8');

const browser = await chromium.launch({ channel: 'chrome' }).catch(() => chromium.launch());

try {
  // Карточки хука и финала — обычные скриншоты страниц 1080×1920.
  const cardCtx = await browser.newContext({ viewport: VIEW, colorScheme: 'dark' });
  const cardPage = await cardCtx.newPage();
  for (const png of [META.cards.hook, META.cards.cta]) {
    const html = png.replace(/\.png$/, '.html');
    await cardPage.goto(pathToFileURL(path.join(ROOT, 'shorts/cards', html)).href);
    await cardPage.waitForTimeout(400);
    await cardPage.screenshot({ path: path.join(ASSETS, png) });
    console.log(`ok    ${png}`);
  }
  await cardCtx.close();

  const launchPage = async () => {
    const ctx = await browser.newContext({
      viewport: VIEW,
      deviceScaleFactor: 1,
      colorScheme: 'dark',
      locale: 'ru-RU',
    });
    const page = await ctx.newPage();
    page.on('pageerror', (e) => console.error(`pageerror: ${e.message}`));
    await page.addInitScript((t) => {
      window.T = t;
    }, times);
    await page.goto(pathToFileURL(PAGE).href);
    await page.waitForTimeout(450);
    return { ctx, page };
  };

  if (PROBE) {
    const { ctx, page } = await launchPage();
    const probes = [
      ['hook', (s1 + s2) / 2],
      ['arch', (s2 + s3) / 2],
      ['ports', (s3 + s4) / 2],
      ['size', (s4 + s5) / 2],
      ['cta', (s5 + end) / 2],
    ];
    for (const [name, at] of probes) {
      await page.evaluate((v) => {
        window.__probe = v;
      }, at);
      await page.waitForTimeout(120);
      const shot = await page.screenshot({ type: 'png' });
      fs.writeFileSync(path.join(WORK, `probe-${name}.png`), shot);
      console.log(`ok    probe-${name}.png`);
    }
    await ctx.close();
    console.log(`ok    сцены: ${JSON.stringify(times)}`);
  } else {
    const { ctx, page } = await launchPage();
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

    recording = true;
    const grabber = grabLoop();
    await page.waitForTimeout(end * 1000 + 250);
    recording = false;
    await grabber;
    await ctx.close();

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
  }
} finally {
  await browser.close();
}
