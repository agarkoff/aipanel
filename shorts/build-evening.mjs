// Сборка ролика про архитектуру: реплики по сценам анимированной страницы,
// затемнение в конце, проверка кадра Шортса.
//
// Запуск: node shorts/build-evening.mjs 017
// Нужны: out/.tmp/017/{take.mp4,times.json} и assets/017/voice/*.wav

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const SLUG = process.argv[2] || '017';
const WORK = path.join(ROOT, 'shorts/out/.tmp', SLUG);
const ASSETS = path.join(ROOT, 'shorts/assets', SLUG);
const OUT = path.join(ROOT, 'shorts/out');

const timesFile = path.join(WORK, 'times.json');
const voiceFile = path.join(ASSETS, 'voice/timing.json');
for (const f of [timesFile, voiceFile, path.join(WORK, 'take.mp4')]) {
  if (!fs.existsSync(f)) throw new Error(`нет ${path.relative(ROOT, f)}`);
}

const T = JSON.parse(fs.readFileSync(timesFile, 'utf8'));
const voice = JSON.parse(fs.readFileSync(voiceFile, 'utf8'));
const dur = (id) => voice.lines.find((l) => l.id === id)?.duration ?? 0;

// Реплики ставим по сценам, но не внахлёст: следующая не раньше конца предыдущей.
const plan = [];
let cursor = 0;
const place = (id, beat) => {
  const start = Math.max(beat, cursor + 0.12);
  plan.push({ id, start: Number(start.toFixed(2)) });
  cursor = start + dur(id);
};
place('01-hook', T.s1 + 0.25);
place('02-arch', T.s2 + 0.25);
place('03-ports', T.s3 + 0.2);
place('04-size', T.s4 + 0.25);
place('05-cta', T.s5 + 0.35);

fs.mkdirSync(OUT, { recursive: true });
const mix = path.join(WORK, 'voice.wav');
{
  const args = ['-y', '-loglevel', 'error'];
  for (const p of plan) args.push('-i', path.join(ASSETS, 'voice', `${p.id}.wav`));
  const parts = plan.map(
    (p, i) => `[${i}:a]adelay=${Math.round(p.start * 1000)}|${Math.round(p.start * 1000)}[a${i}]`,
  );
  parts.push(
    `${plan.map((_, i) => `[a${i}]`).join('')}amix=inputs=${plan.length}:normalize=0,alimiter=limit=0.95[a]`,
  );
  args.push('-filter_complex', parts.join(';'), '-map', '[a]', '-ac', '1', '-ar', '48000', '-c:a', 'pcm_s16le', mix);
  execFileSync('ffmpeg', args, { stdio: ['ignore', 'pipe', 'pipe'] });
}

const out = path.join(OUT, `${SLUG}.mp4`);
execFileSync(
  'ffmpeg',
  [
    '-y', '-loglevel', 'error',
    '-i', path.join(WORK, 'take.mp4'), '-i', mix,
    '-filter:v', `fade=t=out:st=${(T.end - 0.45).toFixed(2)}:d=0.45`,
    '-c:v', 'libx264', '-preset', 'slow', '-crf', '19', '-pix_fmt', 'yuv420p',
    '-c:a', 'aac', '-b:a', '160k',
    '-af', 'apad',
    '-t', String(T.end),
    '-movflags', '+faststart',
    out,
  ],
  { stdio: ['ignore', 'pipe', 'pipe'] },
);

console.log(`ok    ${path.relative(ROOT, out)} — ${T.end} с`);
console.log(`ok    озвучка: ${plan.map((p) => `${p.id}@${p.start}`).join(', ')}`);

// Ролик, у которого полкадра пустая, — не Shorts.
execFileSync(process.execPath, [path.join(ROOT, 'shorts/check-frames.mjs'), SLUG], { stdio: 'inherit' });
