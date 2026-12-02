// Озвучка ролика: Yandex SpeechKit, Sber SaluteSpeech или локальный SAPI —
// что первым найдётся в окружении. Результат: shorts/assets/<ролик>/voice/NN.wav
// (48 кГц, моно, 16 бит) и timing.json с длительностями.
//
// Ключи (в окружении или в .local/, в git не попадают):
//   Yandex: YANDEX_FOLDER_ID + YANDEX_API_KEY (или YANDEX_IAM)
//   Сбер:   SBER_CLIENT_ID + SBER_CLIENT_SECRET
//
// Запуск: node shorts/voice.mjs 001 [--provider=yandex|sber|sapi]

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const SLUG = process.argv[2] || '001';
const FORCED = (process.argv.find((a) => a.startsWith('--provider=')) || '').split('=')[1];
const CONFIG = path.join(ROOT, 'shorts/scripts', `${SLUG}.voice.json`);
const OUT = path.join(ROOT, 'shorts/assets', SLUG, 'voice');
const TMP = path.join(OUT, '.tmp');

const cfg = JSON.parse(fs.readFileSync(CONFIG, 'utf8'));

// Ключи можно держать в .local/tts.env (каталог в .gitignore): тогда их не нужно
// выставлять в окружении перед каждым запуском.
function loadLocalEnv() {
  const file = path.join(ROOT, '.local/tts.env');
  if (!fs.existsSync(file)) return;
  for (const line of fs.readFileSync(file, 'utf8').split(/\r?\n/)) {
    const m = /^\s*([A-Z0-9_]+)\s*=\s*(.*)$/.exec(line);
    if (m && !process.env[m[1]]) process.env[m[1]] = m[2].trim();
  }
}
loadLocalEnv();

const env = process.env;

function pickProvider() {
  if (FORCED) return FORCED;
  if (cfg.provider && cfg.provider !== 'auto') return cfg.provider;
  if (env.YANDEX_API_KEY || env.YANDEX_IAM) return 'yandex';
  if (env.SBER_CLIENT_ID && env.SBER_CLIENT_SECRET) return 'sber';
  return 'sapi';
}

const provider = pickProvider();

// ------------------------------------------------------------------ провайдеры

async function yandex(text) {
  const params = new URLSearchParams({
    text,
    lang: cfg.lang || 'ru-RU',
    voice: cfg.voice?.yandex || 'filipp',
    format: 'oggopus',
    speed: String(cfg.speed ?? 1),
  });
  const res = await fetch('https://tts.api.cloud.yandex.net/speech/v1/tts:synthesize', {
    method: 'POST',
    headers: {
      Authorization: env.YANDEX_API_KEY ? `Api-Key ${env.YANDEX_API_KEY}` : `Bearer ${env.YANDEX_IAM}`,
      'x-folder-id': env.YANDEX_FOLDER_ID || '',
      'Content-Type': 'application/x-www-form-urlencoded',
    },
    body: params,
  });
  if (!res.ok) throw new Error(`Яндекс: ${res.status} ${await res.text()}`);
  return Buffer.from(await res.arrayBuffer());
}

async function sberToken() {
  const res = await fetch('https://ngw.devices.sberbank.ru:9443/api/v2/oauth', {
    method: 'POST',
    headers: {
      Authorization: `Basic ${env.SBER_CLIENT_ID}:${env.SBER_CLIENT_SECRET}`,
      RqUID: crypto.randomUUID(),
      'Content-Type': 'application/x-www-form-urlencoded',
    },
    body: new URLSearchParams({ scope: 'SALUTE_SPEECH_PERS' }),
  });
  if (!res.ok) throw new Error(`Сбер OAuth: ${res.status} ${await res.text()}`);
  const json = await res.json();
  return json.access_token;
}

async function sber(text, token) {
  const res = await fetch('https://smartspeech.sber.ru/rest/v1/text:synthesize?format=opus&voice=Bys_24000', {
    method: 'POST',
    headers: {
      Authorization: `Bearer ${token}`,
      'Content-Type': 'application/text',
    },
    body: text,
  });
  if (!res.ok) throw new Error(`Сбер синтез: ${res.status} ${await res.text()}`);
  return Buffer.from(await res.arrayBuffer());
}

// Локальный запасной путь: голоса Windows (Pavel, Irina). Нужен, чтобы конвейер
// работал без ключей; на публикацию идёт только облачная озвучка.
function sapi(text, file) {
  const voice = cfg.voice?.sapi || 'Microsoft Pavel';
  const ps = `
Add-Type -AssemblyName System.Speech
$s = New-Object System.Speech.Synthesis.SpeechSynthesizer
$s.SelectVoice('${voice.replace(/'/g, "''")}')
$s.Rate = ${Math.round(((cfg.speed ?? 1) - 1) * 10)}
$s.SetOutputToWaveFile('${file.replace(/\\/g, '\\\\').replace(/'/g, "''")}')
$s.Speak([Console]::In.ReadToEnd())
$s.Dispose()
`;
  execFileSync('pwsh', ['-NoProfile', '-Command', ps], { input: text, stdio: ['pipe', 'pipe', 'pipe'] });
}

// ------------------------------------------------------------------ сборка

fs.mkdirSync(OUT, { recursive: true });
fs.mkdirSync(TMP, { recursive: true });

const timing = [];
let token = null;
if (provider === 'sber') token = await sberToken();

for (const line of cfg.lines) {
  const raw = path.join(TMP, `${line.id}.raw`);
  const wav = path.join(OUT, `${line.id}.wav`);
  if (provider === 'sapi') {
    sapi(line.text, raw);
  } else {
    const data = provider === 'yandex' ? await yandex(line.text) : await sber(line.text, token);
    fs.writeFileSync(raw, data);
  }
  // Всё приводим к одному виду: 48 кГц, моно, 16 бит — дальше с ним работает ffmpeg.
  execFileSync('ffmpeg', ['-y', '-loglevel', 'error', '-i', raw, '-ac', '1', '-ar', '48000', '-c:a', 'pcm_s16le', wav]);
  const dur = Number(
    execFileSync('ffprobe', ['-v', 'error', '-show_entries', 'format=duration', '-of', 'default=nw=1:nk=1', wav])
      .toString()
      .trim(),
  );
  timing.push({ id: line.id, text: line.text, file: path.basename(wav), duration: Number(dur.toFixed(2)) });
  console.log(`ok    ${line.id} — ${dur.toFixed(2)} с`);
}

const total = timing.reduce((a, t) => a + t.duration, 0);
fs.writeFileSync(
  path.join(OUT, 'timing.json'),
  JSON.stringify({ provider, voice: cfg.voice?.[provider], total: Number(total.toFixed(2)), lines: timing }, null, 2),
  'utf8',
);
console.log(`ok    ${path.relative(ROOT, path.join(OUT, 'timing.json'))} — ${total.toFixed(1)} с речи (${provider})`);
