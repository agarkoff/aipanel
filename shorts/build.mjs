// Сборка ролика: карточка хука + запись панели (с движением камеры) + карточка
// финала, титры по меткам записи, озвучка поверх.
//
// Запуск: node shorts/build.mjs 001
// Нужны: shorts/assets/<ролик>/{hook,cta}.png, shorts/assets/<ролик>/voice/*.wav,
// shorts/out/.tmp/<ролик>/{take.mp4,marks.json} — их делают record.mjs и voice.mjs.

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const SLUG = process.argv[2] || '001';
const ASSETS = path.join(ROOT, 'shorts/assets', SLUG);
const WORK = path.join(ROOT, 'shorts/out/.tmp', SLUG);
const OUT = path.join(ROOT, 'shorts/out');

const W = 1080;
const H = 1920;
const FPS = 30;
const FADE = 0.25;
const DIM = '0x0f1013';

// ---------------------------------------------------------------- входные данные

const marksFile = path.join(WORK, 'marks.json');
const voiceFile = path.join(ASSETS, 'voice/timing.json');
for (const f of [marksFile, voiceFile]) {
  if (!fs.existsSync(f)) throw new Error(`нет ${path.relative(ROOT, f)} — сначала record.mjs и voice.mjs`);
}
const { marks, duration: takeDuration } = JSON.parse(fs.readFileSync(marksFile, 'utf8'));
const voice = JSON.parse(fs.readFileSync(voiceFile, 'utf8'));

// Тексты титров и карточки — свои у каждого ролика: 002 идёт на английском,
// и переводить ради него сам скрипт сборки незачем.
const metaFile = path.join(ROOT, 'shorts/scripts', `${SLUG}.meta.json`);
const meta = fs.existsSync(metaFile) ? JSON.parse(fs.readFileSync(metaFile, 'utf8')) : {};
const cards = {
  hook: meta.cards?.hook ?? 'hook.png',
  cta: meta.cards?.cta ?? 'cta.png',
};
const cap = meta.captions ?? {
  prompt: { title: 'Агент просит cargo test', note: 'сессия стоит и ждёт' },
  tap: { title: 'Разрешаю с телефона', note: 'одно нажатие — ход пошёл' },
  result: { title: 'И сразу видно, что он изменил' },
};
// Положение титров по вертикали: у разных записей карточка разрешения стоит
// на разной высоте, и титр не должен её накрывать.
const L = { titleY: 1250, noteY: 1346, resultY: 1700, ...(meta.layout ?? {}) };

const line = (id) => voice.lines.find((l) => l.id === id);
const len = (id) => line(id)?.duration ?? 0;

// ---------------------------------------------------------------- таймлайн

const HOOK = Number((len('01-hook') + 0.5).toFixed(2)); // карточка хука
const CTA = Number((len('05-cta') + 0.85).toFixed(2)); // карточка финала
const bodyStart = Math.max(0, marks.list - 0.1);
const bodyEnd = Math.min(takeDuration, marks.end + 0.1);
const BODY = Number((bodyEnd - bodyStart).toFixed(2));

const at = {};
const bodyAt = HOOK - FADE; // тело начинается на переходе, а не ровно после хука
at.prompt = Number((bodyAt + (marks.prompt - bodyStart)).toFixed(2));
at.tap = Number((bodyAt + (marks.tap - bodyStart)).toFixed(2));
at.result = Number((bodyAt + (marks.result - bodyStart)).toFixed(2));
at.scroll = Number((bodyAt + (marks['scroll-up'] - bodyStart)).toFixed(2));
at.cta = Number((HOOK + BODY - 2 * FADE).toFixed(2));

// Озвучка идёт по своим битам, но не наезжает друг на друга: каждую следующую
// строку ставим не раньше конца предыдущей.
const vo = [];
let cursor = 0.3;
const place = (id, beat) => {
  const start = Math.max(beat, cursor + 0.15);
  vo.push({ id, start: Number(start.toFixed(2)), dur: len(id) });
  cursor = start + len(id);
};
place('01-hook', 0.3);
place('02-prompt', at.prompt + 0.15);
place('03-tap', at.tap + 0.1);
place('04-result', at.result + 0.15);
place('05-cta', at.cta + 0.3);

const TOTAL = Number((HOOK + BODY + CTA - 2 * FADE).toFixed(2));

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

// ---------------------------------------------------------------- движение камеры

// Медленный наезд на карточке разрешения, короткий рывок на нажатии, отъезд
// после ответа и мягкое приближение на прокрутке — в координатах записи.
function zoomExpr() {
  // Полнокадровая запись: наезд обрезал бы текст у краёв, поэтому камера стоит.
  if (meta.camera === 'none') return '1';
  const p = marks.prompt - bodyStart;
  const t = marks.tap - bodyStart;
  const s = marks['scroll-up'] - bodyStart;
  const e = BODY;
  const T = '(on/30)';
  const seg = (from, to, a, b) => `(${a}+${((b - a) / (to - from)).toFixed(6)}*(${T}-${from.toFixed(3)}))`;
  return (
    `if(lt(${T},${p.toFixed(3)}),${seg(0, p, 1.0, 1.05)},` +
    `if(lt(${T},${t.toFixed(3)}),${seg(p, t, 1.05, 1.08)},` +
    `if(lt(${T},${(t + 0.6).toFixed(3)}),${seg(t, t + 0.6, 1.08, 1.12)},` +
    `if(lt(${T},${s.toFixed(3)}),${seg(t + 0.6, s, 1.12, 1.04)},` +
    `${seg(s, e, 1.04, 1.0)}))))`
  );
}

// ---------------------------------------------------------------- сборка

fs.mkdirSync(OUT, { recursive: true });

function run(args) {
  try {
    execFileSync('ffmpeg', args, { stdio: ['ignore', 'pipe', 'pipe'] });
  } catch (e) {
    throw new Error(`ffmpeg: ${e.stderr?.toString().slice(-800) || e.message}`);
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

// 2. Запись панели: движение камеры по меткам и титры по битам.
{
  const file = path.join(WORK, 'scene-body.mp4');
  // Камера ходит прямо по записи 1080×1920: без подложки кадр в масштабе 1.0
  // совпадает с записью один в один — ни полей по краям, ни сдвига.
  const filters = [
    `fps=${FPS}`,
    `zoompan=z='${zoomExpr()}':x='iw/2-(iw/zoom/2)':y='ih/2-(ih/zoom/2)':d=1:s=${W}x${H}:fps=${FPS}`,
    drawtext(
      'prompt',
      cap.prompt.title,
      50,
      L.titleY,
      'white',
      0.94,
      `between(t,${(marks.prompt - bodyStart).toFixed(2)},${(marks.tap - bodyStart).toFixed(2)})`,
    ),
    drawtext(
      'prompt-note',
      cap.prompt.note,
      36,
      L.noteY,
      '0xb8bbc2',
      0.9,
      `between(t,${(marks.prompt - bodyStart).toFixed(2)},${(marks.tap - bodyStart).toFixed(2)})`,
    ),
    drawtext(
      'tap',
      cap.tap.title,
      50,
      L.titleY,
      'white',
      0.94,
      `between(t,${(marks.tap - bodyStart).toFixed(2)},${(marks.result + 0.9 - bodyStart).toFixed(2)})`,
    ),
    drawtext(
      'tap-note',
      cap.tap.note,
      36,
      L.noteY,
      '0xb8bbc2',
      0.9,
      `between(t,${(marks.tap - bodyStart).toFixed(2)},${(marks.result + 0.9 - bodyStart).toFixed(2)})`,
    ),
    drawtext(
      'result',
      cap.result.title,
      50,
      L.resultY,
      'white',
      0.94,
      `between(t,${(marks['scroll-up'] - bodyStart).toFixed(2)},${(BODY - 0.2).toFixed(2)})`,
    ),
    'format=yuv420p',
  ].join(',');

  run([
    '-y', '-loglevel', 'error',
    '-ss', bodyStart.toFixed(3), '-i', path.join(WORK, 'take.mp4'),
    '-t', String(BODY),
    '-vf', filters,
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

// 5. Озвучка: каждая строка ставится на своё место, лишнего не добавляем.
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

// 6. Финальный файл: видео + звук. Звук не должен резать видео, наоборот —
// тишина в конце озвучки просто добивается до конца картинки.
const out = path.join(OUT, `${SLUG}.mp4`);
run([
  '-y', '-loglevel', 'error',
  '-i', silent, '-i', mix,
  '-c:v', 'copy', '-c:a', 'aac', '-b:a', '160k',
  '-af', 'apad',
  '-t', String(TOTAL),
  '-movflags', '+faststart', out,
]);

console.log(`ok    ${path.relative(ROOT, out)} — ${TOTAL.toFixed(1)} с`);
console.log(
  `ok    озвучка: ${vo.map((v) => `${v.id}@${v.start}`).join(', ')}`,
);

// Ролик, у которого полкадра пустая, — не Shorts. Проверка идёт сразу после
// сборки, чтобы такой файл не ушёл в публикацию.
execFileSync(process.execPath, [path.join(ROOT, 'shorts/check-frames.mjs'), SLUG], { stdio: 'inherit' });
