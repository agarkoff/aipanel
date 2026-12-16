// Сборка ролика про снимок экрана домашней машины: карточка хука, запись
// панели с титрами по битам (список → снимок → щипок → «Обновить» → второй
// монитор → закрытие), карточка финала. Озвучка — по тем же битам.
//
// Титр стоит нижней полосой во всех битах: сверху шапка и панель, снизу —
// терминал или карточки стенда, поэтому текст ложится на затемнённую полосу.
//
// Запуск: node shorts/build-shots.mjs 012
// Нужны: shorts/assets/012/{hook-shots.png,cta-shots.png}, voice/*.wav,
// shorts/out/.tmp/012/{take.mp4,marks.json}.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const SLUG = process.argv[2] || '012';
const ASSETS = path.join(ROOT, 'shorts/assets', SLUG);
const WORK = path.join(ROOT, 'shorts/out/.tmp', SLUG);
const OUT = path.join(ROOT, 'shorts/out');

const W = 1080;
const H = 1920;
const FPS = 30;
const FADE = 0.25;
const DIM = '0x0f1013';
const NOTE_A = '0xb8bbc2';

// ---------------------------------------------------------------- входные данные

const marksFile = path.join(WORK, 'marks.json');
const voiceFile = path.join(ASSETS, 'voice/timing.json');
for (const f of [marksFile, voiceFile]) {
  if (!fs.existsSync(f)) throw new Error(`нет ${path.relative(ROOT, f)} — сначала record-shots.mjs и voice.mjs`);
}
const { marks, duration: takeDuration } = JSON.parse(fs.readFileSync(marksFile, 'utf8'));
const voice = JSON.parse(fs.readFileSync(voiceFile, 'utf8'));

const metaFile = path.join(ROOT, 'shorts/scripts', `${SLUG}.meta.json`);
const meta = fs.existsSync(metaFile) ? JSON.parse(fs.readFileSync(metaFile, 'utf8')) : {};
const cards = {
  hook: meta.cards?.hook ?? 'hook-shots.png',
  cta: meta.cards?.cta ?? 'cta-shots.png',
};
const cap = meta.captions;
const L = { bandY: 1660, bandH: 260, titleY: 1694, noteY: 1782, ...(meta.layout ?? {}) };

// Биты записи: титр живёт от своей метки до следующей; у последнего — до конца.
const BEATS = [
  { name: 'list', from: 'list', to: 'open' },
  { name: 'open', from: 'open', to: 'zoom' },
  { name: 'zoom', from: 'zoom', to: 'refresh' },
  { name: 'refresh', from: 'refresh', to: 'switch' },
  { name: 'switch', from: 'switch', to: 'close' },
  { name: 'close', from: 'close', to: null },
];

const line = (id) => voice.lines.find((l) => l.id === id);
const len = (id) => line(id)?.duration ?? 0;

// ---------------------------------------------------------------- таймлайн

const HOOK = Number((len('01-hook') + 0.5).toFixed(2));
const CTA = Number((len('05-cta') + 0.85).toFixed(2));
const bodyStart = Math.max(0, marks.list - 0.1);
const bodyEnd = Math.min(takeDuration, marks.end + 0.1);
const BODY = Number((bodyEnd - bodyStart).toFixed(2));

const bodyAt = HOOK - FADE; // тело начинается на переходе, а не ровно после хука
const at = {};
for (const { name, from } of BEATS) at[name] = Number((bodyAt + (marks[from] - bodyStart)).toFixed(2));
at.cta = Number((HOOK + BODY - 2 * FADE).toFixed(2));

// Озвучка идёт по своим битам, но не наезжает друг на друга.
const vo = [];
let cursor = 0.3;
const place = (id, beat) => {
  const start = Math.max(beat, cursor + 0.15);
  vo.push({ id, start: Number(start.toFixed(2)), dur: len(id) });
  cursor = start + len(id);
};
place('01-hook', 0.3);
place('02-open', at.list + 0.2);
place('03-zoom', at.zoom + 0.2);
place('04-refresh', at.refresh + 0.2);
place('05-switch', at.switch + 0.2);
place('06-close', at.close + 0.2);
place('05-cta', at.cta + 0.3);

// Реплика не должна обрываться: видео длится не меньше последней из них.
const speechEnd = Math.max(...vo.map((v) => v.start + v.dur));
const TOTAL = Number(Math.max(HOOK + BODY + CTA - 2 * FADE, speechEnd + 0.4).toFixed(2));

// ---------------------------------------------------------------- шрифт и титры

function fontFile() {
  const candidates = [
    'C:/Windows/Fonts/segoeuisb.ttf',
    'C:/Windows/Fonts/segoeui.ttf',
    'C:/Windows/Fonts/arialbd.ttf',
    '/System/Library/Fonts/Supplemental/Arial Bold.ttf',
    '/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf',
  ];
  const found = candidates.find((p) => fs.existsSync(p));
  if (!found) throw new Error('не нашёл шрифт для подписей');
  return found;
}
const FONT = fontFile().replace(/\\/g, '/').replace(':', '\\:');

function drawtext(name, text, size, y, color, alpha, enable) {
  const file = path.join(WORK, `cap-${name}.txt`);
  fs.writeFileSync(file, text, 'utf8');
  return [
    `drawtext=fontfile='${FONT}'`,
    `textfile='${file.replace(/\\/g, '/').replace(':', '\\:')}'`,
    `fontsize=${size}`,
    `fontcolor=${color}`,
    'line_spacing=10',
    'x=(w-text_w)/2',
    `y=${y}`,
    'box=1',
    `boxcolor=${DIM}@${alpha}`,
    'boxborderw=24',
    `enable='${enable}'`,
  ].join(':');
}

const bodyT = (name) => (marks[name] - bodyStart).toFixed(2);

// ---------------------------------------------------------------- сборка

fs.mkdirSync(OUT, { recursive: true });

function run(args) {
  try {
    execFileSync('ffmpeg', args, { stdio: ['ignore', 'pipe', 'pipe'] });
  } catch (e) {
    throw new Error(`ffmpeg: ${e.stderr?.toString().slice(-900) || e.message}`);
  }
}

const scenes = [];

// 1. Карточка хука: медленный наезд, без титров — текст уже в карточке.
{
  const file = path.join(WORK, 'scene-hook.mp4');
  const frames = Math.round(HOOK * FPS);
  run([
    '-y', '-loglevel', 'error',
    '-loop', '1', '-i', path.join(ASSETS, cards.hook),
    '-vf', `zoompan=z='1+0.05*on/${frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d=${frames}:s=${W}x${H}:fps=${FPS},format=yuv420p`,
    '-frames:v', String(frames), '-c:v', 'libx264', '-preset', 'medium', '-crf', '17', file,
  ]);
  scenes.push({ file, dur: HOOK });
}

// 2. Запись панели: камера стоит, титры по битам в нижней полосе.
{
  const file = path.join(WORK, 'scene-body.mp4');
  const filters = [`fps=${FPS}`];
  BEATS.forEach((beat) => {
    const text = cap?.[beat.name];
    if (!text) throw new Error(`нет титра для бита ${beat.name} в scripts/${SLUG}.meta.json`);
    const from = bodyT(beat.from);
    const to = beat.to ? (Number(bodyT(beat.to)) - 0.02).toFixed(2) : (BODY - 0.2).toFixed(2);
    const on = `between(t,${from},${to})`;
    filters.push(`drawbox=x=0:y=${L.bandY}:w=${W}:h=${L.bandH}:color=${DIM}:t=fill:enable='${on}'`);
    filters.push(drawtext(beat.name, text.title, 50, L.titleY, 'white', 0.94, on));
    if (text.note) {
      filters.push(drawtext(`${beat.name}-note`, text.note, 36, L.noteY, NOTE_A, 0.9, on));
    }
  });
  filters.push('format=yuv420p');

  run([
    '-y', '-loglevel', 'error',
    '-ss', bodyStart.toFixed(3), '-i', path.join(WORK, 'take.mp4'),
    '-t', String(BODY),
    '-vf', filters.join(','),
    '-r', String(FPS), '-c:v', 'libx264', '-preset', 'medium', '-crf', '17', file,
  ]);
  scenes.push({ file, dur: BODY });
}

// 3. Карточка финала.
{
  const file = path.join(WORK, 'scene-cta.mp4');
  const frames = Math.round(CTA * FPS);
  run([
    '-y', '-loglevel', 'error',
    '-loop', '1', '-i', path.join(ASSETS, cards.cta),
    '-vf', `zoompan=z='1+0.04*on/${frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d=${frames}:s=${W}x${H}:fps=${FPS},format=yuv420p`,
    '-frames:v', String(frames), '-c:v', 'libx264', '-preset', 'medium', '-crf', '17', file,
  ]);
  scenes.push({ file, dur: CTA });
}

// 4. Склейка с плавными переходами.
const silent = path.join(WORK, 'silent.mp4');
{
  const args = ['-y', '-loglevel', 'error'];
  for (const s of scenes) args.push('-i', s.file);
  const parts = [];
  let offset = 0;
  let cur = '[0:v]';
  for (let i = 1; i < scenes.length; i++) {
    offset += scenes[i - 1].dur - FADE;
    const label = `[x${i}]`;
    parts.push(`${cur}[${i}:v]xfade=transition=fade:duration=${FADE}:offset=${offset.toFixed(3)}${label}`);
    cur = label;
  }
  args.push('-filter_complex', parts.join(';'), '-map', cur, '-c:v', 'libx264', '-preset', 'slow', '-crf', '19', '-pix_fmt', 'yuv420p', silent);
  run(args);
}

// 5. Озвучка: каждая строка ставится на своё место.
const mix = path.join(WORK, 'voice.wav');
{
  const args = ['-y', '-loglevel', 'error'];
  for (const v of vo) args.push('-i', path.join(ASSETS, 'voice', `${v.id}.wav`));
  const parts = vo.map(
    (v, i) => `[${i}:a]adelay=${Math.round(v.start * 1000)}|${Math.round(v.start * 1000)},volume=1.0[a${i}]`,
  );
  const inputs = vo.map((_, i) => `[a${i}]`).join('');
  parts.push(`${inputs}amix=inputs=${vo.length}:normalize=0:dropout_transition=0,alimiter=limit=0.95[a]`);
  args.push('-filter_complex', parts.join(';'), '-map', '[a]', '-ac', '1', '-ar', '48000', '-c:a', 'pcm_s16le', mix);
  run(args);
}

// 6. Финальный файл.
const out = path.join(OUT, `${SLUG}.mp4`);
run([
  '-y', '-loglevel', 'error',
  '-i', silent, '-i', mix,
  '-c:v', 'copy', '-c:a', 'aac', '-b:a', '160k',
  '-af', 'apad',
  '-t', String(TOTAL),
  '-movflags', '+faststart', out,
]);

console.log(`ok    биты: ${BEATS.map((b) => `${b.name}@${at[b.name]}`).join(', ')}`);
console.log(`ok    озвучка: ${vo.map((v) => `${v.id}@${v.start}`).join(', ')}`);
console.log(`ok    ${path.relative(ROOT, out)} — ${TOTAL.toFixed(1)} с`);

// Ролик, у которого полкадра пустая, — не Shorts.
execFileSync(process.execPath, [path.join(ROOT, 'shorts/check-frames.mjs'), SLUG], { stdio: 'inherit' });
