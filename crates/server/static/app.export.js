'use strict';

// Экспорт сообщения в PDF через LaTeX. Собирает PDF агент на машине сессии:
// у него есть pdflatex (MiKTeX/TeX Live) и запас памяти, а сервер только
// передаёт исходный Markdown туда и готовый файл обратно. Панель скачивает
// полученный PDF как файл — без перехода на другую страницу.

const exportWaits = new Map(); // id команды -> { btn, filename, timer }

function exportButton(item) {
  const btn = el('button', 'export-pdf');
  btn.type = 'button';
  btn.title = uiText('Экспортировать сообщение в PDF');
  btn.setAttribute('aria-label', btn.title);
  btn.append(icon([
    'M4 1.5h5l3 3v10H4Z',
    'M9 1.5v3h3',
    'M8 7v4',
    'M6.2 9.2 8 11l1.8-1.8',
  ]));
  btn.addEventListener('click', () => exportMessage(item, btn));
  return btn;
}

function exportFilename(item, cur) {
  const title = (cur.session && cur.session.title) || uiText('сообщение');
  const who = item.role === 'user' ? uiText('вопрос') : uiText('ответ');
  const clean = `${title} — ${who}`
    .replace(/[\\/:*?"<>|\u0000-\u001f]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim()
    .slice(0, 100);
  return `${clean || uiText('сообщение')}.pdf`;
}

function exportMessage(item, btn) {
  const cur = current();
  if (!cur || !item.text || !selected) return;
  const id = String(++cmdSeq);
  const filename = exportFilename(item, cur);
  const when = item.ts ? new Date(item.ts).toLocaleString() : '';
  if (!send({
    t: 'export_pdf',
    id,
    agent: cur.agent.name,
    text: item.text,
    title: (cur.session && cur.session.title) || '',
    role: item.role === 'user' ? 'user' : 'assistant',
    when,
  })) {
    setHint(uiText('Нет соединения с сервером.'), true);
    return;
  }
  btn.disabled = true;
  const timer = setTimeout(() => {
    if (!exportWaits.delete(id)) return;
    btn.disabled = false;
    setHint(uiText('Экспорт PDF: агент не ответил.'), true);
  }, 60000);
  exportWaits.set(id, { btn, filename, timer });
  setHint(uiText('Собираем PDF через LaTeX…'));
}

function onExportPdf(msg) {
  const wait = exportWaits.get(msg.id);
  if (!wait) return;
  exportWaits.delete(msg.id);
  clearTimeout(wait.timer);
  if (wait.btn) wait.btn.disabled = false;
  if (msg.error) {
    setHint(uiFormat`Экспорт PDF: ${msg.error}`, true);
    return;
  }
  let bytes;
  try {
    const bin = atob(msg.data || '');
    bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  } catch {
    setHint(uiText('Экспорт PDF: пришёл повреждённый файл.'), true);
    return;
  }
  const blob = new Blob([bytes], { type: 'application/pdf' });
  const url = URL.createObjectURL(blob);
  const a = el('a');
  a.href = url;
  a.download = wait.filename;
  a.style.display = 'none';
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 60000);
  setHint(uiText('PDF сохранён.'));
}
