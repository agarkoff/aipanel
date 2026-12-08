// Сборка ролика про десктопную версию: карточка хука, десктопная запись полосой
// в вертикальном холсте (общий план и наезд на дифф), та же сессия на телефоне,
// карточка финала. Озвучка — по сценам, без наездов друг на друга.
//
// Запуск: node shorts/build-desktop.mjs 007
// Нужны: shorts/assets/007/{hook-desktop.png,cta.png}, voice/*.wav,
// shorts/out/.tmp/007/{take.mp4,take-phone.mp4,marks.json,layout.json}.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const SLUG = process.argv[2] || '007';
const ASSETS = path.join(ROOT, 'shorts/assets', SLUG);
const WORK = path.join(ROOT, 'shorts/out/.tmp', SLUG);
const OUT = path.join(ROOT, 'shorts/out');

const W = 1080;
const H = 1920;
const FPS = 30;
const FADE = 0.25;
const DIM = '0x0f1013';
const BAND_Y = 560; // десктопная полоса 1080×675 стоит в верхней половине холста
const BAND_H = 675;

// ---------------------------------------------------------------- входные данные

const marksFile = path.join(WORK, 'marks.json');
const layoutFile = path.join(WORK, 'layout.json');
const voiceFile = path.join(ASSETS, 'voice/timing.json');
for (const f of [marksFile, layoutFile, voiceFile]) {
  if (!fs.existsSync(f)) throw new Error(`нет ${path.relative(ROOT, f)} — сначала record-desktop.mjs и voice.mjs`);
}
const { desktop, phone } = JSON.parse(fs.readFileSync(marksFile, 'utf8'));
const layout = JSON.parse(fs.readFileSync(layoutFile, 'utf8'));
const voice = JSON.parse(fs.readFileSync(voiceFile, 'utf8'));

const metaFile = path.join(ROOT, 'shorts/scripts', `${SLUG}.meta.json`);
const meta = JSON.parse(fs.readFileSync(metaFile, 'utf8'));
const cards = { hook: meta.cards.hook, cta: meta.cards.cta };
const cap = meta.captions;
const L = {
  desktopTitleY: 1350,
  desktopNoteY: 1460,
  phoneTitleY: 1590,
  phoneNoteY: 1686,
  ...(meta.layout ?? {}),
};

const line = (id) => voice.lines.find((l) => l.id === id);
const len = (id) => line(id)?.duration ?? 0;

// ---------------------------------------------------------------- длительности

// Сцена длится не меньше реплики: озвучка не догоняет картинку и не лезет
// на следующую сцену.
const HOOK = Number((len('01-hook') + 0.6).toFixed(2));
const WIDE = Number(Math.max(2.8, len('02-desktop') + 0.9).toFixed(2));
const DIFF = Number(Math.max(3.2, len('03-diff') + 0.9).toFixed(2));
const PHONE = Number(Math.max(2.8, len('04-phone') + 0.9).toFixed(2));
const CTA = Number((len('05-cta') + 0.85).toFixed(2));

const scenes = [];
const starts = {};
let cursor = 0;
const addScene = (name, dur) => {
  starts[name] = Number(cursor.toFixed(2));
  scenes.push({ name, dur });
  cursor = cursor + dur - FADE;
};
addScene('hook', HOOK);
addScene('wide', WIDE);
addScene('diff', DIFF);
addScene('phone', PHONE);
addScene('cta', CTA);
const TOTAL = Number((cursor + FADE).toFixed(2));

// ---------------------------------------------------------------- титры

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

function drawtext(name, text, size, y, color, alpha) {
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
  ].join(':');
}

// ---------------------------------------------------------------- сборка

fs.mkdirSync(OUT, { recursive: true });

function run(args) {
  try {
    execFileSync('ffmpeg', args, { stdio: ['ignore', 'pipe', 'pipe'] });
  } catch (e) {
    throw new Error(`ffmpeg: ${e.stderr?.toString().slice(-900) || e.message}`);
  }
}

const sceneFiles = {};

// 1. Карточка хука.
{
  const file = path.join(WORK, 'scene-hook.mp4');
  const frames = Math.round(HOOK * FPS);
  run([
    '-y', '-loglevel', 'error',
    '-loop', '1', '-i', path.join(ASSETS, cards.hook),
    '-vf', `zoompan=z='1+0.05*on/${frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d=${frames}:s=${W}x${H}:fps=${FPS},format=yuv420p`,
    '-frames:v', String(frames), '-c:v', 'libx264', '-preset', 'medium', '-crf', '17', file,
  ]);
  sceneFiles.hook = file;
}

// Десктопная полоса: масштаб, лёгкий наезд, холст 1080×1920, рамка и титры.
function band({ from, dur, crop, name, caption }) {
  const file = path.join(WORK, `scene-${name}.mp4`);
  const frames = Math.round(dur * FPS);
  const filters = ['fps=30'];
  if (crop) filters.push(`crop=${crop.w}:${crop.h}:${crop.x}:${crop.y}`);
  filters.push(`scale=${W}:${BAND_H}`);
  filters.push(`zoompan=z='1+0.04*on/${frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d=1:s=${W}x${BAND_H}:fps=${FPS}`);
  filters.push(`pad=${W}:${H}:0:${BAND_Y}:color=${DIM}`);
  filters.push(`drawbox=x=0:y=${BAND_Y}:w=${W}:h=${BAND_H}:color=0x3a3f47:t=2`);
  filters.push(drawtext(`${name}-title`, caption.title, 50, L.desktopTitleY, 'white', 0.94));
  if (caption.note) filters.push(drawtext(`${name}-note`, caption.note, 36, L.desktopNoteY, '0xb8bbc2', 0.9));
  filters.push('format=yuv420p');
  run([
    '-y', '-loglevel', 'error',
    '-ss', from.toFixed(3), '-t', String(dur), '-i', path.join(WORK, 'take.mp4'),
    '-vf', filters.join(','),
    '-r', String(FPS), '-c:v', 'libx264', '-preset', 'medium', '-crf', '17', file,
  ]);
  sceneFiles[name] = file;
}

const diffBox = layout.desktop.diff;
const cropDiff = (() => {
  // 660×412 CSS, выровнено по левому краю карточки диффа: заголовок и строки +/−
  // читаются крупнее, чем на общем плане. Справа счётчик обрезается — его
  // показывает общий план и титр.
  const cw = 660;
  const ch = 412;
  const cx = Math.max(0, Math.min(diffBox.x - 14, 1440 - cw));
  const cy = Math.max(0, Math.min(diffBox.y - 93, 900 - ch));
  return { x: cx * 2, y: cy * 2, w: cw * 2, h: ch * 2 }; // пиксели устройства
})();

// 2. Десктоп целиком: сессии слева, лента и дифф в центре.
band({
  from: Math.max(0, desktop.marks.prompt - 0.3),
  dur: WIDE,
  name: 'wide',
  caption: cap.desktop,
});

// 3. Наезд на дифф: те же строки, крупнее.
band({
  from: desktop.marks.prompt + 0.6,
  dur: DIFF,
  crop: cropDiff,
  name: 'diff',
  caption: cap.diff,
});

// 4. Телефон: та же сессия и тот же дифф.
{
  const file = path.join(WORK, 'scene-phone.mp4');
  const frames = Math.round(PHONE * FPS);
  const from = Math.max(0, phone.marks.prompt - 0.2);
  const filters = [
    'fps=30',
    // Телефонная запись чуть короче сцены: последний кадр дотягиваем.
    'tpad=stop_mode=clone:stop_duration=2',
    `zoompan=z='1+0.04*on/${frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d=1:s=${W}x${H}:fps=${FPS}`,
    drawtext('phone-title', cap.phone.title, 50, L.phoneTitleY, 'white', 0.94),
  ];
  if (cap.phone.note) filters.push(drawtext('phone-note', cap.phone.note, 36, L.phoneNoteY, '0xb8bbc2', 0.9));
  filters.push('format=yuv420p');
  run([
    '-y', '-loglevel', 'error',
    '-ss', from.toFixed(3), '-t', String(PHONE), '-i', path.join(WORK, 'take-phone.mp4'),
    '-vf', filters.join(','),
    '-r', String(FPS), '-c:v', 'libx264', '-preset', 'medium', '-crf', '17', file,
  ]);
  sceneFiles.phone = file;
}

// 5. Карточка финала.
{
  const file = path.join(WORK, 'scene-cta.mp4');
  const frames = Math.round(CTA * FPS);
  run([
    '-y', '-loglevel', 'error',
    '-loop', '1', '-i', path.join(ASSETS, cards.cta),
    '-vf', `zoompan=z='1+0.04*on/${frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d=${frames}:s=${W}x${H}:fps=${FPS},format=yuv420p`,
    '-frames:v', String(frames), '-c:v', 'libx264', '-preset', 'medium', '-crf', '17', file,
  ]);
  sceneFiles.cta = file;
}

// 6. Склейка с плавными переходами.
const silent = path.join(WORK, 'silent.mp4');
{
  const order = ['hook', 'wide', 'diff', 'phone', 'cta'];
  const args = ['-y', '-loglevel', 'error'];
  for (const name of order) args.push('-i', sceneFiles[name]);
  const parts = [];
  let offset = 0;
  let cur = '[0:v]';
  for (let i = 1; i < order.length; i++) {
    offset += scenes[i - 1].dur - FADE;
    const label = `[x${i}]`;
    parts.push(`${cur}[${i}:v]xfade=transition=fade:duration=${FADE}:offset=${offset.toFixed(3)}${label}`);
    cur = label;
  }
  args.push('-filter_complex', parts.join(';'), '-map', cur, '-c:v', 'libx264', '-preset', 'slow', '-crf', '19', '-pix_fmt', 'yuv420p', silent);
  run(args);
}

// 7. Озвучка: каждая реплика — на своей сцене.
const mix = path.join(WORK, 'voice.wav');
{
  const vo = [
    { id: '01-hook', start: 0.35 },
    { id: '02-desktop', start: starts.wide + 0.15 },
    { id: '03-diff', start: starts.diff + 0.15 },
    { id: '04-phone', start: starts.phone + 0.15 },
    { id: '05-cta', start: starts.cta + 0.15 },
  ];
  const args = ['-y', '-loglevel', 'error'];
  for (const v of vo) args.push('-i', path.join(ASSETS, 'voice', `${v.id}.wav`));
  const parts = vo.map(
    (v, i) => `[${i}:a]adelay=${Math.round(v.start * 1000)}|${Math.round(v.start * 1000)},volume=1.0[a${i}]`,
  );
  const inputs = vo.map((_, i) => `[a${i}]`).join('');
  parts.push(`${inputs}amix=inputs=${vo.length}:normalize=0:dropout_transition=0,alimiter=limit=0.95[a]`);
  args.push('-filter_complex', parts.join(';'), '-map', '[a]', '-ac', '1', '-ar', '48000', '-c:a', 'pcm_s16le', mix);
  run(args);
  console.log(`ok    озвучка: ${vo.map((v) => `${v.id}@${v.start.toFixed(2)}`).join(', ')}`);
}

// 8. Финальный файл.
const out = path.join(OUT, `${SLUG}.mp4`);
run([
  '-y', '-loglevel', 'error',
  '-i', silent, '-i', mix,
  '-c:v', 'copy', '-c:a', 'aac', '-b:a', '160k',
  '-af', 'apad',
  '-t', String(TOTAL),
  '-movflags', '+faststart', out,
]);

console.log(`ok    сцены: ${scenes.map((s) => `${s.name} ${s.dur}`).join(', ')}`);
console.log(`ok    ${path.relative(ROOT, out)} — ${TOTAL.toFixed(1)} с`);
