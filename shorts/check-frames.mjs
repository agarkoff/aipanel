// Проверка, что ролик снят как Shorts: кадр 1080×1920 и в теле нет пустых
// полей. Пустота меряется по кадрам раз в секунду: кадр делится на блоки,
// блок считается пустым, если он почти однородный и тёмный. Хук и финальная
// карточка — титры, у них пустота допустима, поэтому проверяется только тело.
//
// Запуск: node shorts/check-frames.mjs 008
// Код возврата 1 — кадр не проходит: пустых полей больше порога.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const SLUG = process.argv[2] || '008';
const OUT = path.join(ROOT, 'shorts/out', `${SLUG}.mp4`);
const ASSETS = path.join(ROOT, 'shorts/assets', SLUG);
const WORK = path.join(ROOT, 'shorts/out/.tmp', SLUG, 'check');

if (!fs.existsSync(OUT)) throw new Error(`нет ${path.relative(ROOT, OUT)} — сначала build.mjs`);

const W = 108;
const H = 192;
const BLOCK = 12;
const MAX_AVG = 30; // средняя пустота тела, %
const MAX_FRAME = 55; // пустота отдельного кадра, %

function probe(args) {
  return execFileSync('ffprobe', ['-v', 'error', ...args]).toString().trim();
}

const [width, height] = probe([
  '-select_streams', 'v:0', '-show_entries', 'stream=width,height', '-of', 'csv=p=0', OUT,
])
  .split(',')
  .map(Number);
if (width !== 1080 || height !== 1920) {
  throw new Error(`кадр ${width}×${height}: Shorts — это 1080×1920`);
}

const duration = Number(probe(['-show_entries', 'format=duration', '-of', 'default=nw=1:nk=1', OUT]));

// Границы тела — те же, что в build.mjs: хук и финальная карточка.
const voice = JSON.parse(fs.readFileSync(path.join(ASSETS, 'voice/timing.json'), 'utf8'));
const len = (id) => voice.lines.find((l) => l.id === id)?.duration ?? 0;
const hook = Math.round(len('01-hook') + 0.5);
const cta = Math.round(len('05-cta') + 0.85);
// fps=1 отдаёт кадр с отметкой k, но его картинка взята из интервала k…k+1,
// поэтому по краям тела оставляем секунду запаса — иначе в проверку попадёт
// первая картинка финальной заставки.
const from = Math.ceil(hook);
const to = Math.max(from + 1, Math.floor(duration - cta) - 1);

fs.rmSync(WORK, { recursive: true, force: true });
fs.mkdirSync(WORK, { recursive: true });

execFileSync(
  'ffmpeg',
  [
    '-y', '-loglevel', 'error',
    '-i', OUT,
    '-vf', `fps=1,scale=${W}:${H}`,
    '-f', 'rawvideo', '-pix_fmt', 'rgb24',
    path.join(WORK, 'f.raw'),
  ],
  { stdio: ['ignore', 'pipe', 'pipe'] },
);

const raw = fs.readFileSync(path.join(WORK, 'f.raw'));
const frameSize = W * H * 3;
const frames = Math.floor(raw.length / frameSize);
const blocksX = W / BLOCK;
const blocksY = H / BLOCK;

// Пустота одного кадра: доля блоков без текста и элементов, %.
function emptyShare(buf) {
  let empty = 0;
  for (let by = 0; by < blocksY; by++) {
    for (let bx = 0; bx < blocksX; bx++) {
      let min = 255;
      let max = 0;
      let sum = 0;
      let n = 0;
      for (let y = by * BLOCK; y < (by + 1) * BLOCK; y++) {
        for (let x = bx * BLOCK; x < (bx + 1) * BLOCK; x++) {
          const o = (y * W + x) * 3;
          const lum = (buf[o] * 299 + buf[o + 1] * 587 + buf[o + 2] * 114) / 1000;
          if (lum < min) min = lum;
          if (lum > max) max = lum;
          sum += lum;
          n += 1;
        }
      }
      if (max - min <= 8 && sum / n < 70) empty += 1;
    }
  }
  return (empty / (blocksX * blocksY)) * 100;
}

const shares = [];
for (let i = 0; i < frames; i++) {
  const t = i; // fps=1: кадр i — секунда i
  if (t < from || t >= to) continue;
  shares.push({ t, share: emptyShare(raw.subarray(i * frameSize, (i + 1) * frameSize)) });
}

if (!shares.length) throw new Error('в теле ролика нет кадров для проверки');

const avg = shares.reduce((a, s) => a + s.share, 0) / shares.length;
const worst = shares.reduce((a, s) => (s.share > a.share ? s : a), shares[0]);

for (const s of shares) console.log(`${String(s.t).padStart(2)}s  пусто ${s.share.toFixed(1)}%`);
console.log(`ok    тело ${from}–${to} с: пусто в среднем ${avg.toFixed(1)}%, худший кадр ${worst.t} с — ${worst.share.toFixed(1)}%`);

fs.rmSync(WORK, { recursive: true, force: true });

if (avg > MAX_AVG || worst.share > MAX_FRAME) {
  console.error(
    `Не Shorts: пустых полей больше нормы (среднее ${avg.toFixed(1)}% ≤ ${MAX_AVG}%, кадр ${worst.share.toFixed(1)}% ≤ ${MAX_FRAME}%). ` +
      'Заполнить кадр содержимым — это правило съёмки, а не повод понизить порог.',
  );
  process.exit(1);
}
