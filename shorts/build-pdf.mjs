// Сборка ролика про экспорт сообщения в PDF: карточка хука, запись панели
// (кнопка экспорта у сообщения → «Собираем PDF через LaTeX…» → «PDF сохранён.»),
// вставка готового PDF между ожиданием и ответом, карточка финала.
//
// Кадры готового PDF сделаны из настоящей вёрстки LaTeX
// (assets/015/pdf/page-1.png, собран из message.tex шаблоном агента): первый
// кадр — вся страница, второй — крупно формула, таблица и код.
// Титр — компактной нижней полосой поверх поля ввода: кнопки у сообщения и
// подсказка панели остаются над ней.
//
// Запуск: node shorts/build-pdf.mjs 015
// Нужны: shorts/assets/015/{hook-pdf.png,cta-pdf.png,pdf/page-1.png}, voice/*.wav,
// shorts/out/.tmp/015/{take.mp4,marks.json}.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const SLUG = process.argv[2] || '015';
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
const pdfPage = path.join(ASSETS, 'pdf/page-1.png');
for (const f of [marksFile, voiceFile, pdfPage]) {
  if (!fs.existsSync(f)) throw new Error(`нет ${path.relative(ROOT, f)} — сначала record-pdf.mjs и voice.mjs`);
}
const { marks, duration: takeDuration } = JSON.parse(fs.readFileSync(marksFile, 'utf8'));
const voice = JSON.parse(fs.readFileSync(voiceFile, 'utf8'));

const metaFile = path.join(ROOT, 'shorts/scripts', `${SLUG}.meta.json`);
const meta = fs.existsSync(metaFile) ? JSON.parse(fs.readFileSync(metaFile, 'utf8')) : {};
const cards = {
  hook: meta.cards?.hook ?? 'hook-pdf.png',
  cta: meta.cards?.cta ?? 'cta-pdf.png',
};
const cap = meta.captions;
const L = {
  bandY: 1772,
  bandH: 148,
  titleY: 1782,
  noteY: 1838,
  titleSize: 42,
  noteSize: 28,
  ...(meta.layout ?? {}),
};

const line = (id) => voice.lines.find((l) => l.id === id);
const len = (id) => line(id)?.duration ?? 0;

// ---------------------------------------------------------------- таймлайн

// Длины сцен: хук и финал по озвучке, тело — по меткам записи.
const HOOK = Number((len('01-hook') + 0.5).toFixed(2));
const CTA = Number((len('05-cta') + 0.85).toFixed(2));
const bodyStart = Math.max(0, marks.start - 0.1);
const partAEnd = marks.cutA;
const partBStart = marks.saved;
const partBEnd = Math.min(takeDuration, marks.end + 0.15);

const A = Number((partAEnd - bodyStart).toFixed(2));
const PDF_DUR = Number((partBStart - partAEnd).toFixed(2));
const B = Number((partBEnd - partBStart).toFixed(2));
const PDF1 = Number(Math.min(PDF_DUR - 0.5, len('03-latex') + 0.45).toFixed(2));
const PDF2 = Number((PDF_DUR - PDF1).toFixed(2));
if (PDF2 < len('04-pdf') + 0.25) {
  throw new Error(`на крупный план PDF осталось ${PDF2} с — меньше реплики 04 (${len('04-pdf')} с)`);
}

// Сцены и их начало в итоговом ролике с учётом переходов.
const scenes = [
  { id: 'hook', dur: HOOK },
  { id: 'panelA', dur: A },
  { id: 'pdf1', dur: PDF1 },
  { id: 'pdf2', dur: PDF2 },
  { id: 'panelB', dur: B },
  { id: 'cta', dur: CTA },
];
const starts = {};
{
  let t = 0;
  for (const s of scenes) {
    starts[s.id] = Number(t.toFixed(2));
    t += s.dur - FADE;
  }
}
const TOTAL = Number((scenes.reduce((a, s) => a + s.dur, 0) - FADE * (scenes.length - 1)).toFixed(2));

// Озвучка по сценам, без наездов друг на друга.
const vo = [];
let cursor = 0.3;
const place = (id, when) => {
  const start = Math.max(when, cursor + 0.15);
  vo.push({ id, start: Number(start.toFixed(2)), dur: len(id) });
  cursor = start + len(id);
};
place('01-hook', 0.3);
place('02-tap', starts.panelA + 0.25);
place('03-latex', starts.pdf1 + 0.2);
place('04-pdf', starts.pdf2 + 0.2);
place('05-saved', starts.panelB + 0.2);
place('05-cta', starts.cta + 0.3);

const speechEnd = Math.max(...vo.map((v) => v.start + v.dur));
if (TOTAL < speechEnd + 0.2) {
  throw new Error(`ролик ${TOTAL} с короче озвучки (${speechEnd.toFixed(2)} с)`);
}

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

function drawtext(name, text, size, y, color, enable) {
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
    `enable='${enable}'`,
  ].join(':');
}

const bandFilter = (enable) =>
  `drawbox=x=0:y=${L.bandY}:w=${W}:h=${L.bandH}:color=${DIM}:t=fill:enable='${enable}'`;

function captionFilters(beats) {
  const out = [bandFilter('between(t,0,999)')];
  for (const beat of beats) {
    const text = cap?.[beat.name];
    if (!text) throw new Error(`нет титра для бита ${beat.name} в scripts/${SLUG}.meta.json`);
    const on = `between(t,${beat.from.toFixed(2)},${beat.to.toFixed(2)})`;
    out.push(drawtext(beat.name, text.title, L.titleSize, L.titleY, 'white', on));
    if (text.note) out.push(drawtext(`${beat.name}-note`, text.note, L.noteSize, L.noteY, NOTE_A, on));
  }
  return out;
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

function cardScene(png, dur, out, zoom = 0.05) {
  const frames = Math.round(dur * FPS);
  run([
    '-y', '-loglevel', 'error',
    '-loop', '1', '-i', path.join(ASSETS, png),
    '-vf', `zoompan=z='1+${zoom}*on/${frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d=${frames}:s=${W}x${H}:fps=${FPS},format=yuv420p`,
    '-frames:v', String(frames), '-c:v', 'libx264', '-preset', 'medium', '-crf', '17', out,
  ]);
}

// Промежуточные PNG для кадров PDF: crop из страницы 300 dpi в 9:16, затем
// увеличение до 1440×2560, чтобы zoompan не мылил.
function pdfStill(name, crop) {
  const out = path.join(WORK, name);
  run([
    '-y', '-loglevel', 'error',
    '-i', pdfPage,
    '-vf', `crop=${crop},scale=1440:2560:flags=lanczos`,
    out,
  ]);
  return out;
}

function pdfScene(still, dur, out, beats, zoom = 0.05) {
  const frames = Math.round(dur * FPS);
  const filters = [
    `zoompan=z='1+${zoom}*on/${frames}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d=${frames}:s=${W}x${H}:fps=${FPS}`,
    ...captionFilters(beats),
    'format=yuv420p',
  ];
  run([
    '-y', '-loglevel', 'error',
    '-loop', '1', '-i', still,
    '-vf', filters.join(','),
    '-frames:v', String(frames), '-c:v', 'libx264', '-preset', 'medium', '-crf', '17', out,
  ]);
}

const built = [];
const sceneFile = (name) => path.join(WORK, `scene-${name}.mp4`);

// 1. Карточка хука.
cardScene(cards.hook, HOOK, sceneFile('hook'), 0.05);
built.push({ id: 'hook', file: sceneFile('hook'), dur: HOOK });

// 2. Запись панели: сообщение с кнопкой экспорта и ожидание сборки.
{
  const file = sceneFile('panelA');
  const buildingT = marks.building - bodyStart;
  const filters = [
    `fps=${FPS}`,
    ...captionFilters([
      { name: 'tap', from: 0.05, to: buildingT - 0.05 },
      { name: 'build', from: buildingT, to: A - 0.12 },
    ]),
    'format=yuv420p',
  ];
  run([
    '-y', '-loglevel', 'error',
    '-ss', bodyStart.toFixed(3), '-i', path.join(WORK, 'take.mp4'),
    '-t', String(A),
    '-vf', filters.join(','),
    '-r', String(FPS), '-c:v', 'libx264', '-preset', 'medium', '-crf', '17', file,
  ]);
  built.push({ id: 'panelA', file, dur: A });
}

// 3. Готовый PDF: вся страница целиком, затем крупно формула, таблица и код.
{
  // Страница 2480×3508: тело ответа лежит в x 236…1692, y 242…3162.
  const still1 = pdfStill('pdf-full.png', '1850:3289:60:195');
  pdfScene(still1, PDF1, sceneFile('pdf1'), [{ name: 'doc1', from: 0.05, to: PDF1 - 0.12 }], 0.015);
  built.push({ id: 'pdf1', file: sceneFile('pdf1'), dur: PDF1 });

  const still2 = pdfStill('pdf-close.png', '1550:2756:190:752');
  pdfScene(still2, PDF2, sceneFile('pdf2'), [{ name: 'doc2', from: 0.05, to: PDF2 - 0.12 }], 0.04);
  built.push({ id: 'pdf2', file: sceneFile('pdf2'), dur: PDF2 });
}

// 4. Возврат в панель: PDF сохранён, кнопка снова доступна.
{
  const file = sceneFile('panelB');
  const filters = [
    `fps=${FPS}`,
    ...captionFilters([{ name: 'saved', from: 0.05, to: B - 0.12 }]),
    'format=yuv420p',
  ];
  run([
    '-y', '-loglevel', 'error',
    '-ss', partBStart.toFixed(3), '-i', path.join(WORK, 'take.mp4'),
    '-t', String(B),
    '-vf', filters.join(','),
    '-r', String(FPS), '-c:v', 'libx264', '-preset', 'medium', '-crf', '17', file,
  ]);
  built.push({ id: 'panelB', file, dur: B });
}

// 5. Карточка финала.
cardScene(cards.cta, CTA, sceneFile('cta'), 0.04);
built.push({ id: 'cta', file: sceneFile('cta'), dur: CTA });

// 6. Склейка с плавными переходами.
const silent = path.join(WORK, 'silent.mp4');
{
  const args = ['-y', '-loglevel', 'error'];
  for (const s of built) args.push('-i', s.file);
  const parts = [];
  let offset = 0;
  let cur = '[0:v]';
  for (let i = 1; i < built.length; i++) {
    offset += built[i - 1].dur - FADE;
    const label = `[x${i}]`;
    parts.push(`${cur}[${i}:v]xfade=transition=fade:duration=${FADE}:offset=${offset.toFixed(3)}${label}`);
    cur = label;
  }
  args.push('-filter_complex', parts.join(';'), '-map', cur, '-c:v', 'libx264', '-preset', 'slow', '-crf', '19', '-pix_fmt', 'yuv420p', silent);
  run(args);
}

// 7. Озвучка: каждая строка ставится на своё место.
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

console.log(`ok    сцены: ${built.map((s) => `${s.id} ${s.dur} с`).join(', ')}`);
console.log(`ok    озвучка: ${vo.map((v) => `${v.id}@${v.start}`).join(', ')}`);
console.log(`ok    ${path.relative(ROOT, out)} — ${TOTAL.toFixed(1)} с`);

// Ролик, у которого полкадра пустая, — не Shorts.
execFileSync(process.execPath, [path.join(ROOT, 'shorts/check-frames.mjs'), SLUG], { stdio: 'inherit' });
