// Сборка ролика из кадров: движение камеры (ffmpeg zoompan), подписи, склейка
// через xfade, кодирование в 1080×1920 / 30 fps / H.264.
//
// Запуск: node shorts/build.mjs 001
// Кадры берутся из shorts/assets/<ролик>/, результат — shorts/out/<ролик>.mp4

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const SLUG = process.argv[2] || '001';
const ASSETS = path.join(ROOT, 'shorts/assets', SLUG);
const OUT = path.join(ROOT, 'shorts/out');
const TMP = path.join(OUT, '.tmp', SLUG);

const W = 1080;
const H = 1920;
const FPS = 30;
const FADE = 0.3;
const DIM = '0x0f1013';

// Путь к шрифту с двоеточием после буквы диска ломает фильтр: экранируем.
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
const FONT = fontFile();

// Окно zoompan задаётся в пикселях исходника: масштаб растёт — окно уже,
// focusY двигает окно по вертикали (0 — верх кадра, 1 — низ).
function zoompan(s) {
  const frames = Math.round(s.dur * FPS);
  const z0 = s.z0 ?? 1;
  const z1 = s.z1 ?? z0;
  const z = Math.abs(z1 - z0) < 1e-6 ? `'${z0}'` : `'${z0}+${(z1 - z0) / frames}*on'`;
  const fy = s.focusY ?? 0.5;
  const pre = s.frame
    ? `scale=${s.frame}:${Math.round((s.frame * H) / W / 2) * 2}:flags=lanczos,` +
      `pad=${W}:${H}:${Math.round((W - s.frame) / 2)}:${Math.round((H - (s.frame * H) / W) / 2)}:color=${DIM},`
    : '';
  return [
    `${pre}zoompan=z=${z}`,
    `x='iw/2-(iw/zoom/2)'`,
    `y='ih*${fy}-(ih/zoom/2)'`,
    `d=${frames}`,
    `s=${W}x${H}`,
    `fps=${FPS}`,
  ].join(':');
}

function drawtext(file, size, y, color, alpha) {
  return [
    `drawtext=fontfile='${FONT.replace(/\\/g, '/').replace(':', '\\:')}'`,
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

// Титр и вторая строка — двумя блоками: у них разный кегль и цвет.
function captionFilters(s) {
  const out = [];
  if (s.title) {
    const file = path.join(TMP, `cap-${s.name}-1.txt`);
    fs.writeFileSync(file, s.title, 'utf8');
    out.push(drawtext(file, 50, s.capY ?? 900, 'white', 0.88));
  }
  if (s.note) {
    const file = path.join(TMP, `cap-${s.name}-2.txt`);
    fs.writeFileSync(file, s.note, 'utf8');
    out.push(drawtext(file, 36, s.noteY ?? 1010, '0xb8bbc2', 0.8));
  }
  return out;
}

const scenes = [
  { name: 'hook', dur: 3.0, z0: 1, z1: 1.05, focusY: 0.5 },

  {
    name: '01-prompt',
    dur: 6.0,
    frame: 940,
    z0: 1.0,
    z1: 1.12,
    focusY: 0.5,
    title: 'Агент просит cargo test',
    capY: 880,
    note: 'сессия стоит и ждёт',
    noteY: 990,
  },
  {
    name: '02-approved',
    dur: 4.0,
    frame: 940,
    z0: 1.12,
    z1: 1.0,
    focusY: 0.5,
    title: 'Разрешаю с телефона',
    capY: 1500,
    note: 'одно нажатие — ход пошёл',
    noteY: 1596,
  },
  {
    name: '03-diff',
    dur: 5.0,
    frame: 940,
    z0: 1.0,
    z1: 1.12,
    focusY: 0.5,
    title: 'И сразу видно, что он изменил',
    capY: 1500,
  },

  { name: 'cta', dur: 4.0, z0: 1, z1: 1.04, focusY: 0.5 },
];

function run(args) {
  execFileSync('ffmpeg', args, { stdio: ['ignore', 'pipe', 'pipe'] });
}

fs.mkdirSync(OUT, { recursive: true });
fs.mkdirSync(TMP, { recursive: true });

const clips = [];
for (const s of scenes) {
  const src = path.join(ASSETS, `${s.name}.png`);
  if (!fs.existsSync(src)) throw new Error(`нет кадра ${path.relative(ROOT, src)} — сначала capture.mjs`);
  const clip = path.join(TMP, `${s.name}.mp4`);
  const frames = Math.round(s.dur * FPS);
  const vf = [zoompan(s), ...captionFilters(s), 'format=yuv420p'].join(',');
  run([
    '-y', '-loglevel', 'error',
    '-i', src,
    '-vf', vf,
    '-frames:v', String(frames),
    '-c:v', 'libx264', '-preset', 'medium', '-crf', '17',
    '-r', String(FPS),
    clip,
  ]);
  clips.push(clip);
  console.log(`ok    ${s.name} — ${s.dur} с`);
}

// Склейка с плавными переходами: смещение каждого следующего перехода
// накапливается, поэтому считаем его по сумме длительностей.
const args = ['-y', '-loglevel', 'error'];
for (const clip of clips) args.push('-i', clip);
const parts = [];
let offset = 0;
let cur = '[0:v]';
for (let i = 1; i < clips.length; i++) {
  offset += scenes[i - 1].dur - FADE;
  const label = `[x${i}]`;
  parts.push(`${cur}[${i}:v]xfade=transition=fade:duration=${FADE}:offset=${offset.toFixed(3)}${label}`);
  cur = label;
}
args.push(
  '-filter_complex', parts.join(';'),
  '-map', cur,
  '-c:v', 'libx264', '-preset', 'slow', '-crf', '19',
  '-pix_fmt', 'yuv420p',
  '-r', String(FPS),
  '-movflags', '+faststart',
  path.join(OUT, `${SLUG}.mp4`),
);
run(args);

const total = scenes.reduce((a, s) => a + s.dur, 0) - FADE * (scenes.length - 1);
console.log(`ok    shorts/out/${SLUG}.mp4 — ${total.toFixed(1)} с`);
