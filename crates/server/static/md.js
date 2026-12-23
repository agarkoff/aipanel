'use strict';

// Небольшой рендерер Markdown. Строит DOM-узлы напрямую и нигде не использует
// innerHTML, поэтому HTML из текста сообщения остаётся обычным текстом.

const renderMarkdown = (() => {
  const node = (tag, text) => {
    const n = document.createElement(tag);
    if (text !== undefined) n.textContent = text;
    return n;
  };

  // Символы имени файла или каталога в пути: латиница, цифры, кириллица, `.-_+@`.
  const PATH_CH = '\\w\\u0400-\\u04FF.@+\\-';
  const URL_SRC = '(https?:\\/\\/[^\\s<>"\'`]*[^\\s<>"\'`.,;:!?)\\]])';
  const PATH_SRC =
    `(?<![${PATH_CH}/\\\\:~])((?:[A-Za-z]:[\\\\/]|~[\\\\/]|\\.{1,2}[\\\\/]|\\/)?(?:[${PATH_CH}]+[\\\\/])*` +
    `[${PATH_CH}]+\\.(?:png|jpe?g|gif|webp|avif|bmp|svg|ico))(?![\\w\\u0400-\\u04FF/\\\\])`;
  // Адреса и пути картинок в выводе инструмента: 1 — адрес, 2 — путь.
  const FIND_IMAGES = new RegExp(`${URL_SRC}|${PATH_SRC}`, 'gi');

  const INLINE = new RegExp(
    [
      '\\\\([\\\\`*_{}\\[\\]()#+\\-.!|~>])', // 1: экранированный символ
      '(`+)([\\s\\S]*?[^`])\\2(?!`)', // 2, 3: код
      '\\*\\*([^\\s*](?:[\\s\\S]*?[^\\s])?)\\*\\*', // 4: жирный
      '__([^\\s_](?:[\\s\\S]*?[^\\s])?)__(?![A-Za-zА-Яа-яЁё0-9])', // 5: жирный
      '~~([^\\s~](?:[\\s\\S]*?[^\\s])?)~~', // 6: зачёркнутый
      '\\*([^\\s*](?:[^*]*?[^\\s*])?)\\*', // 7: курсив
      '(?<![A-Za-zА-Яа-яЁё0-9_])_([^\\s_](?:[^_]*?[^\\s_])?)_(?![A-Za-zА-Яа-яЁё0-9_])', // 8: курсив
      '\\[([^\\]\\n]+)\\]\\(([^)\\s]+)\\)', // 9, 10: ссылка
      URL_SRC, // 11: адрес
      '!\\[([^\\]\\n]*)\\]\\(([^)\\s]+)\\)', // 12, 13: картинка
      PATH_SRC, // 14: путь к картинке на машине агента (`C:\x\shot.png`, `./a.png`, `/tmp/b.jpg`)
    ].join('|'),
    'gi',
  );

  // Хеш коммита в тексте: короткий (7) или полный (до 64). Только строчные
  // шестнадцатеричные цифры, хотя бы одна буква и границы слова: иначе номер
  // заказа или имя файла `abc1234.png` стали бы ссылкой на коммит. Хеш в `коде`
  // обрабатывается отдельно — им агент тоже часто называет коммит.
  const RE_GIT_HASH = /(?<![0-9A-Za-z_.\-/\\#])(?=[0-9a-f]*[a-f])[0-9a-f]{7,64}(?![0-9A-Za-z_-]|\.[0-9A-Za-z])/g;
  // Тот же хеш, но занимающий `код` целиком: агент часто пишет хеш в обратных
  // кавычках, и он тоже должен вести в панель Git.
  const RE_GIT_HASH_WORD = /^(?=[0-9a-f]*[a-f])[0-9a-f]{7,64}$/;

  const RE_IMAGE_PATH = /\.(png|jpe?g|gif|webp|avif|bmp|svg|ico|heic|heif)$/i;
  // Путь целиком (в `коде` или в ссылке): тут допустимы и пробелы.
  const RE_LOCAL_PATH = /^(?:file:\/\/\/?)?[^<>"|*?\n]*[^\s<>"|*?\\/]\.(png|jpe?g|gif|webp|avif|bmp|svg|ico|heic|heif)$/i;

  // Адрес картинки с машины агента; задаётся на время одного вызова renderMarkdown.
  let localImage = null;
  // Необязательный обработчик блоков (`opts.onBlock`): получает узел и номера
  // его строк в исходнике. Нужен панели файлов, чтобы подсветить изменённые
  // места в отрендеренном документе.
  let blockMark = null;
  // Ссылка на коммит из текста (`opts.gitHash`): получает хеш и возвращает
  // узел-ссылку или null, если коммита в репозитории нет.
  let gitHash = null;
  // Агент на Windows: путь с одним ведущим `/` (`/icon.svg`) — это путь сайта,
  // а не файла на машине. Абсолютные пути там начинаются с буквы диска.
  let windowsAgent = false;
  // С пробелами — только явный путь (`C:\My Pictures\a.png`), иначе
  // `convert a.png b.png` из команды стал бы одним «путём».
  const RE_EXPLICIT_PATH = /^(?:file:\/\/\/?)?(?:[A-Za-z]:[\\/]|\/|~[\\/]|\.{1,2}[\\/])/;
  const RE_WEB_ROOT = /^\/(?![A-Za-z]\/)/;
  const isLocalPath = (s) => !!localImage && !/^[a-z][a-z0-9+.-]+:\/\//i.test(s.replace(/^file:/i, '')) &&
    RE_LOCAL_PATH.test(s) && (!/\s/.test(s) || RE_EXPLICIT_PATH.test(s)) &&
    !(windowsAgent && RE_WEB_ROOT.test(s));
  // Путь с каталогом. Имя без каталога — не ссылка: иначе каждая строка
  // листинга (`ls`, `git status`) и вывод сборки становятся ссылкой в никуда.
  // Исключение — явная ссылка или путь целиком, их проверяют отдельно.
  const isPathWithDir = (s) => RE_EXPLICIT_PATH.test(s) || /[\\/]/.test(s);

  // Путь к картинке становится ссылкой-переключателем на /api/image.
  function localLink(content, path) {
    const a = node('a');
    a.append(content);
    a.href = localImage(path);
    a.target = '_blank';
    a.rel = 'noopener noreferrer';
    a.dataset.local = '1';
    imageToggle(a);
    return a;
  }

  // Ссылка ведёт на картинку, если путь в адресе кончается расширением картинки
  // (параметры запроса и якорь не мешают: `photo.jpg?size=large`).
  function isImageUrl(href) {
    try {
      const url = new URL(href);
      return /^https?:$/.test(url.protocol) && RE_IMAGE_PATH.test(url.pathname);
    } catch {
      return false;
    }
  }

  function link(text, href) {
    if (isLocalPath(href)) return localLink(text, href);
    if (!/^(https?:|mailto:)/i.test(href)) return document.createTextNode(text);
    const a = node('a', text);
    a.href = href;
    a.target = '_blank';
    a.rel = 'noopener noreferrer';
    if (isImageUrl(href)) imageToggle(a);
    return a;
  }

  // Ссылка на картинку раскрывает под собой блок с ней. Картинка грузится только
  // по клику: чужой сайт не узнаёт об открытии ленты. Ctrl/Cmd/Shift-клик и
  // средняя кнопка по-прежнему открывают адрес в новой вкладке.
  function imageToggle(a) {
    a.classList.add('img-link');
    a.setAttribute('aria-expanded', 'false');
    a.title = 'Показать картинку';
    a.addEventListener('click', (e) => {
      if (e.button !== 0 || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
      e.preventDefault();
      setImageOpen(a, a.getAttribute('aria-expanded') !== 'true');
    });
  }

  function setImageOpen(a, open) {
    if (!a.classList.contains('img-link')) return;
    let box = a.imgPreview;
    if (open && !box) {
      box = node('span');
      box.className = 'img-preview';
      const full = node('a');
      full.href = a.href;
      full.target = '_blank';
      full.rel = 'noopener noreferrer';
      full.title = 'Открыть на весь экран';
      const img = node('img');
      img.alt = a.textContent;
      img.referrerPolicy = 'no-referrer';
      img.decoding = 'async';
      // Клик по раскрытой картинке показывает её на весь экран тем же
      // просмотром, что и снимок экрана: щипок, колесо и панорама. Ctrl/Cmd/
      // Shift-клик и средняя кнопка по-прежнему открывают адрес в новой вкладке.
      full.addEventListener('click', (e) => {
        if (e.button !== 0 || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
        if (typeof viewImage !== 'function') return;
        e.preventDefault();
        viewImage(img.src, img.alt);
      });
      const fail = (why) => box.replaceChildren(node('span', why || 'Не удалось загрузить картинку'));
      img.addEventListener('error', () => fail(), { once: true });
      if (a.dataset.local) {
        // Картинку с машины агента берём через fetch: так видна причина ошибки
        // (файла нет, агент не в сети), а не просто сломанная картинка.
        box.append(node('span', 'Загрузка…'));
        fetch(a.href, { credentials: 'same-origin' })
          .then(async (r) => {
            if (!r.ok) throw new Error((await r.text()) || `ошибка ${r.status}`);
            return r.blob();
          })
          .then((blob) => {
            img.src = URL.createObjectURL(blob);
            box.replaceChildren(full);
          })
          .catch((e) => fail(`Не удалось загрузить картинку: ${e.message}`));
      } else {
        img.src = a.href;
        box.append(full);
      }
      full.append(img);
      a.after(box);
      a.imgPreview = box;
    }
    if (box) box.hidden = !open;
    a.setAttribute('aria-expanded', String(open));
    a.title = open ? 'Скрыть картинку' : 'Показать картинку';
  }

  function imageLink(alt, href) {
    if (isLocalPath(href)) return localLink(alt || href.split(/[\\/]/).pop(), href);
    const a = link(alt || href.split(/[?#]/)[0].split('/').pop() || 'картинка', href);
    // `![](…)` без расширения в адресе — тоже картинка, раз так написал автор.
    if (a.nodeType === Node.ELEMENT_NODE && !a.classList.contains('img-link') && /^https?:/i.test(href)) {
      imageToggle(a);
    }
    return a;
  }

  // Обычный текст куска: хеши коммитов становятся ссылками, остальное остаётся
  // текстом. Внутри `кода`, адресов и путей этот разбор не идёт.
  function appendText(parent, text) {
    if (!gitHash || !text) {
      parent.append(text);
      return;
    }
    let last = 0;
    for (const m of text.matchAll(RE_GIT_HASH)) {
      if (m.index > last) parent.append(text.slice(last, m.index));
      const link = gitHash(m[0]);
      if (link) parent.append(link);
      else parent.append(m[0]);
      last = m.index + m[0].length;
    }
    if (last < text.length) parent.append(text.slice(last));
  }

  // Хеши внутри готового блока кода: их текст мог быть разбит подсветкой на
  // куски, поэтому идём по текстовым узлам. Так ссылкой становится и хеш в
  // размышлении агента, где команды и вывод часто лежат в ```-блоке.
  function linkifyGitHashes(root) {
    if (!gitHash || !root || !/[0-9a-f]{7,64}/.test(root.textContent || '')) return;
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    const texts = [];
    while (walker.nextNode()) {
      // Уже готовую ссылку (например, в подписи вывода) второй раз не разбираем:
      // вложение `<a>` в `<a>` браузер не покажет, а переход сломается.
      if (walker.currentNode.parentElement.closest('a')) continue;
      texts.push(walker.currentNode);
    }
    for (const text of texts) {
      const value = text.nodeValue || '';
      if (!value) continue;
      let last = 0;
      let part = null;
      for (const m of value.matchAll(RE_GIT_HASH)) {
        if (!part) part = document.createDocumentFragment();
        if (m.index > last) part.append(value.slice(last, m.index));
        const link = gitHash(m[0]);
        if (link) part.append(link);
        else part.append(m[0]);
        last = m.index + m[0].length;
      }
      if (!part) continue;
      if (last < value.length) part.append(value.slice(last));
      text.replaceWith(part);
    }
  }

  function inline(parent, text) {
    let last = 0;
    // matchAll работает с копией выражения: рекурсивные вызовы не сбивают позицию поиска.
    for (const m of text.matchAll(INLINE)) {
      if (m.index > last) appendText(parent, text.slice(last, m.index));
      last = m.index + m[0].length;
      if (m[1] !== undefined) parent.append(m[1]);
      else if (m[3] !== undefined) {
        const code = node('code', m[3].trim() || m[3]);
        if (isLocalPath(code.textContent)) {
          parent.append(localLink(code, code.textContent));
        } else if (gitHash && RE_GIT_HASH_WORD.test(code.textContent)) {
          const link = gitHash(code.textContent);
          if (link) {
            link.replaceChildren(code);
            parent.append(link);
          } else {
            parent.append(code);
          }
        } else {
          // Хеш в `коде` бывает не один: агент пишет `646871d — тема коммита`.
          // Разбираем такой фрагмент по тексту, а ссылку кладём внутрь `code`,
          // чтобы фон и шрифт остались у всего куска.
          linkifyGitHashes(code);
          parent.append(code);
        }
      }
      else if (m[4] !== undefined || m[5] !== undefined) inline(parent.appendChild(node('strong')), m[4] ?? m[5]);
      else if (m[6] !== undefined) inline(parent.appendChild(node('del')), m[6]);
      else if (m[7] !== undefined || m[8] !== undefined) inline(parent.appendChild(node('em')), m[7] ?? m[8]);
      else if (m[9] !== undefined) parent.append(link(m[9], m[10]));
      else if (m[11] !== undefined) parent.append(link(m[11], m[11]));
      else if (m[13] !== undefined) parent.append(imageLink(m[12], m[13]));
      else if (m[14] !== undefined) parent.append(isLocalPath(m[14]) && isPathWithDir(m[14]) ? localLink(m[14], m[14]) : m[14]);
    }
    if (last < text.length) appendText(parent, text.slice(last));
  }

  // Делит строку таблицы на ячейки; `|` внутри кода и после `\` не считается разделителем.
  function cells(line) {
    const out = [];
    let cur = '';
    let code = false;
    const s = line.trim();
    for (let i = 0; i < s.length; i++) {
      const c = s[i];
      if (c === '\\' && s[i + 1] === '|') {
        cur += '|';
        i++;
      } else if (c === '`') {
        code = !code;
        cur += c;
      } else if (c === '|' && !code) {
        out.push(cur);
        cur = '';
      } else {
        cur += c;
      }
    }
    out.push(cur);
    if (s.startsWith('|')) out.shift();
    if (s.endsWith('|') && !s.endsWith('\\|')) out.pop();
    return out.map((c) => c.trim());
  }

  const RE_FENCE = /^\s{0,3}(```+|~~~+)\s*([^\s`]*)/;
  const RE_HEADING = /^\s{0,3}(#{1,6})\s+(.*?)\s*#*\s*$/;
  const RE_HR = /^\s{0,3}([-*_])(\s*\1){2,}\s*$/;
  const RE_LIST = /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/;
  const RE_QUOTE = /^\s{0,3}>\s?(.*)$/;
  const RE_TABLE_SEP = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;

  const isTableStart = (lines, i) =>
    lines[i].includes('|') && i + 1 < lines.length && lines[i + 1].includes('-') && RE_TABLE_SEP.test(lines[i + 1]) &&
    cells(lines[i]).length === cells(lines[i + 1]).length;

  const startsBlock = (lines, i) =>
    RE_FENCE.test(lines[i]) || RE_HEADING.test(lines[i]) || RE_HR.test(lines[i]) || RE_LIST.test(lines[i]) ||
    RE_QUOTE.test(lines[i]) || isTableStart(lines, i);

  function table(lines, i, parent) {
    const aligns = cells(lines[i + 1]).map((c) =>
      c.startsWith(':') && c.endsWith(':') ? 'center' : c.endsWith(':') ? 'right' : '');
    const tbl = node('table');
    // Названия колонок из шапки: на телефоне строка становится карточкой, и имя
    // поля печатается перед значением — отдельно его взять неоткуда.
    const labels = [];
    const row = (line, tag, lineNo) => {
      const tr = node('tr');
      // Номер строки в исходнике: по нему панель файлов ставит удалённую строку
      // таблицы на её место в патче.
      tr.srcLine = lineNo;
      const data = cells(line);
      aligns.forEach((align, k) => {
        const cell = node(tag);
        if (align) cell.classList.add(align);
        inline(cell, data[k] || '');
        if (tag === 'td' && labels[k]) cell.dataset.label = labels[k];
        tr.append(cell);
      });
      return tr;
    };
    const head = row(lines[i], 'th', i + 1);
    tbl.appendChild(node('thead')).append(head);
    for (const th of head.cells) labels.push(th.textContent.trim());
    const body = tbl.appendChild(node('tbody'));
    i += 2;
    while (i < lines.length && lines[i].trim() && lines[i].includes('|')) {
      body.append(row(lines[i], 'td', i + 1));
      i += 1;
    }
    // Прокрутка живёт во внутреннем блоке: у наружного остаются кромки-подсказки
    // (`.cut-left`/`.cut-right`), которые иначе уехали бы вместе с таблицей.
    const scroller = node('div');
    scroller.className = 'table-scroll';
    scroller.append(tbl);
    const wrap = node('div');
    wrap.className = 'table-wrap';
    wrap.append(scroller);
    parent.append(wrap);
    return i;
  }

  function list(lines, i, parent) {
    // Стек открытых списков: отступ маркера и элемент списка.
    const stack = [];
    let item = null;
    while (i < lines.length) {
      const m = RE_LIST.exec(lines[i]);
      if (m) {
        const indent = m[1].replace(/\t/g, '    ').length;
        const ordered = /\d/.test(m[2]);
        while (stack.length > 1 && indent < stack[stack.length - 1].indent) stack.pop();
        let top = stack[stack.length - 1];
        const deeper = !top || indent >= top.indent + 2;
        if (deeper || top.ordered !== ordered) {
          // Новый уровень вложенности либо смена вида списка на том же уровне.
          const host = deeper ? item || parent : top.host;
          if (!deeper) stack.pop();
          const el = node(ordered ? 'ol' : 'ul');
          if (ordered && parseInt(m[2], 10) !== 1) el.start = parseInt(m[2], 10);
          host.append(el);
          top = { indent, el, ordered, host };
          stack.push(top);
        }
        item = node('li');
        const task = /^\[([ xX])\]\s+(.*)$/.exec(m[3]);
        if (task) {
          const box = node('input');
          box.type = 'checkbox';
          box.disabled = true;
          box.checked = task[1] !== ' ';
          item.append(box, ' ');
          inline(item, task[2]);
        } else {
          inline(item, m[3]);
        }
        top.el.append(item);
        i++;
      } else if (lines[i].trim() && /^\s+/.test(lines[i]) && item && !RE_FENCE.test(lines[i])) {
        item.append('\n');
        inline(item, lines[i].trim());
        i++;
      } else if (!lines[i].trim() && i + 1 < lines.length && RE_LIST.test(lines[i + 1])) {
        i++; // пустая строка между пунктами одного списка
      } else {
        break;
      }
    }
    return i;
  }

  function blocks(lines, parent, depth = 0) {
    let i = 0;
    while (i < lines.length) {
      const line = lines[i];
      const first = i + 1;
      const before = parent.childNodes.length;
      let m;
      if (!line.trim()) {
        i++;
      } else if ((m = RE_FENCE.exec(line))) {
        const close = new RegExp(`^\\s{0,3}${m[1][0]}{${m[1].length},}\\s*$`);
        const code = [];
        i++;
        while (i < lines.length && !close.test(lines[i])) code.push(lines[i++]);
        i++; // закрывающая строка; незакрытый блок идёт до конца текста
        const pre = node('pre');
        const text = code.join('\n');
        // Язык блока (```kotlin) подсвечивается, если hl.js его знает.
        const lang = typeof Highlight !== 'undefined' ? Highlight.lang(m[2]) : null;
        const el = node('code');
        if (lang) {
          el.dataset.lang = lang;
          el.append(Highlight.fragment(text, lang));
        } else {
          el.textContent = text;
        }
        pre.append(el);
        // Хеши в выводе команд и примерах кода тоже ведут в панель Git.
        linkifyGitHashes(el);
        parent.append(pre);
      } else if ((m = RE_HEADING.exec(line))) {
        inline(parent.appendChild(node(`h${m[1].length}`)), m[2]);
        i++;
      } else if (RE_HR.test(line)) {
        parent.append(node('hr'));
        i++;
      } else if (isTableStart(lines, i)) {
        i = table(lines, i, parent);
      } else if (RE_QUOTE.test(line)) {
        const inner = [];
        while (i < lines.length && (m = RE_QUOTE.exec(lines[i]))) {
          inner.push(m[1]);
          i++;
        }
        blocks(inner, parent.appendChild(node('blockquote')), depth + 1);
      } else if (RE_LIST.test(line)) {
        i = list(lines, i, parent);
      } else {
        const para = [line];
        i++;
        while (i < lines.length && lines[i].trim() && !startsBlock(lines, i)) para.push(lines[i++]);
        inline(parent.appendChild(node('p')), para.join('\n'));
      }
      // Номера строк — в исходнике, первая и последняя (обе включительно).
      // Вложенные блоки (цитата, список) не сообщаются: их строки — часть
      // строк внешнего блока.
      if (depth === 0 && blockMark && parent.childNodes.length > before) {
        blockMark(parent.lastChild, first, i);
      }
    }
  }

  // opts.localImage(path) — адрес картинки с машины агента для пути из текста;
  // без него пути к файлам остаются обычным текстом.
  // opts.onBlock(node, first, last) — обратный вызов на каждый блок верхнего
  // уровня: узел и номера его строк в исходнике.
  // opts.gitHash(hash) — ссылка на коммит для хеша из текста; без него хеши
  // остаются текстом.
  const render = (text, opts = {}) => {
    const root = document.createDocumentFragment();
    localImage = typeof opts.localImage === 'function' ? opts.localImage : null;
    windowsAgent = !!opts.windows;
    blockMark = typeof opts.onBlock === 'function' ? opts.onBlock : null;
    gitHash = typeof opts.gitHash === 'function' ? opts.gitHash : null;
    try {
      blocks(text.replace(/\r\n?/g, '\n').split('\n'), root);
    } finally {
      localImage = null;
      windowsAgent = false;
      blockMark = null;
      gitHash = null;
    }
    return root;
  };
  // Сообщение при обновлении строится заново: так раскрытые картинки переносятся
  // из старого узла в новый.
  // Строки, в которых искать картинки: у вызова инструмента текст — обычно JSON
  // аргументов (`{"file_path": "D:\\x\\shot.png"}`), и путь в нём экранирован.
  function toolStrings(text) {
    const t = text.trim();
    if (/^[[{]/.test(t)) {
      try {
        const out = [];
        const walk = (v) => {
          if (typeof v === 'string') out.push(v);
          else if (v && typeof v === 'object') Object.values(v).forEach(walk);
        };
        walk(JSON.parse(t));
        return out;
      } catch {}
    }
    return [text];
  }

  const MAX_TOOL_IMAGES = 8;

  // Картинки, на которые ссылается вызов инструмента или его результат: ссылки-
  // переключатели под строкой инструмента, чтобы смотреть их, не раскрывая вывод.
  // null — картинок в тексте нет.
  render.imageLinks = (text, opts = {}) => {
    if (!text || !/\.(png|jpe?g|gif|webp|avif|bmp|svg|ico)\b/i.test(text)) return null;
    localImage = typeof opts.localImage === 'function' ? opts.localImage : null;
    windowsAgent = !!opts.windows;
    try {
      const found = new Map(); // путь или адрес -> 'url' | 'path'
      for (const s of toolStrings(text)) {
        const whole = s.trim();
        if (isLocalPath(whole)) {
          found.set(whole, 'path');
          continue;
        }
        for (const m of s.matchAll(FIND_IMAGES)) {
          if (m[1] !== undefined && isImageUrl(m[1])) found.set(m[1], 'url');
          else if (m[2] !== undefined && isLocalPath(m[2]) && isPathWithDir(m[2])) found.set(m[2], 'path');
          if (found.size >= MAX_TOOL_IMAGES) break;
        }
        if (found.size >= MAX_TOOL_IMAGES) break;
      }
      if (!found.size) return null;
      const box = node('div');
      box.className = 'tool-images md';
      for (const [what, kind] of found) {
        const row = node('div');
        row.className = 'tool-image';
        row.append(kind === 'url' ? link(what, what) : localLink(what, what));
        box.append(row);
      }
      return box;
    } finally {
      localImage = null;
      windowsAgent = false;
    }
  };

  // Строки таблицы из куска разметки (удалённые строки патча): каждая строка
  // становится <tr> с `cols` ячейками, а не абзацем с вертикальными чертами.
  // null — кусок не похож на строки таблицы с тем же числом колонок.
  render.tableRows = (lines, cols, opts = {}) => {
    if (!cols || !lines.length) return null;
    if (lines.some((line) => !line.includes('|') || RE_TABLE_SEP.test(line))) return null;
    localImage = typeof opts.localImage === 'function' ? opts.localImage : null;
    windowsAgent = !!opts.windows;
    gitHash = typeof opts.gitHash === 'function' ? opts.gitHash : null;
    try {
      const rows = [];
      for (const line of lines) {
        const data = cells(line);
        if (data.length !== cols) return null;
        const tr = node('tr');
        for (let k = 0; k < cols; k++) {
          const cell = node('td');
          inline(cell, data[k]);
          tr.append(cell);
        }
        rows.push(tr);
      }
      return rows;
    } finally {
      localImage = null;
      windowsAgent = false;
      gitHash = null;
    }
  };

  // Хеши в готовом узле, собранном не разбором Markdown: вывод инструмента,
  // подпись его строки. Возвращает тот же узел; без `opts.gitHash` ничего не
  // меняет, поэтому вызывать можно не проверяя репозиторий.
  render.gitHashes = (root, opts = {}) => {
    if (!root) return root;
    gitHash = typeof opts.gitHash === 'function' ? opts.gitHash : null;
    try {
      linkifyGitHashes(root);
    } finally {
      gitHash = null;
    }
    return root;
  };

  render.keepOpenImages = (from, to) => {
    const was = [...from.querySelectorAll('a.img-link')];
    const now = [...to.querySelectorAll('a.img-link')];
    was.forEach((a, i) => {
      if (a.getAttribute('aria-expanded') === 'true' && now[i] && now[i].href === a.href) setImageOpen(now[i], true);
    });
  };

  // ------------------------------------------------------------- таблица

  // Кромки таблицы: тень у края появляется, только когда за ним осталась часть
  // таблицы. Так видно, что таблица листается вбок, и не теряется её край.
  function paintCuts(wrap) {
    const scroller = wrap.firstElementChild;
    if (!scroller) return;
    const max = scroller.scrollWidth - scroller.clientWidth;
    wrap.classList.toggle('cut-left', scroller.scrollLeft > 1);
    wrap.classList.toggle('cut-right', max > 1 && scroller.scrollLeft < max - 1);
  }

  // Кнопка «таблица/карточки» под таблицей, которая не влезла. Замер решает
  // по умолчанию, но сравнить колонки между строками карточки не дают, а замер
  // может и промахнуться — пусть будет выход. Выбор живёт до перерисовки
  // сообщения: пока идёт ответ, элемент собирается заново.
  function modeButton(wrap) {
    let btn = wrap.nextElementSibling;
    if (btn && btn.classList && btn.classList.contains('table-mode')) return btn;
    btn = node('button');
    btn.type = 'button';
    btn.className = 'table-mode';
    btn.addEventListener('click', () => {
      if (wrap.dataset.cards === 'off') delete wrap.dataset.cards;
      else wrap.dataset.cards = 'off';
      fitTable(wrap);
    });
    wrap.after(btn);
    return btn;
  }

  // Таблица шире своей колонки на телефоне читается плохо: тогда строка
  // становится карточкой «поле — значение». Решает замер, а не число колонок:
  // таблица, которая помещается, таблицей и остаётся.
  function fitTable(wrap) {
    if (!wrap.isConnected) return;
    const scroller = wrap.firstElementChild;
    // У свёрнутого `<details>` ширины нет: замер отложен до раскрытия.
    if (!scroller || !scroller.clientWidth) return;
    const forced = wrap.dataset.cards === 'off';
    // Меряем в табличном виде: в карточках переполнения нет по построению.
    wrap.classList.remove('wide');
    const over = scroller.scrollWidth > scroller.clientWidth + 1;
    wrap.classList.toggle('wide', over && !forced);
    paintCuts(wrap);
    // Переключать есть что только у не влезающей таблицы.
    if (!over) {
      const old = wrap.nextElementSibling;
      if (old && old.classList && old.classList.contains('table-mode')) old.hidden = true;
      return;
    }
    const btn = modeButton(wrap);
    btn.hidden = false;
    btn.textContent = forced ? 'Показать карточками' : 'Показать таблицей';
  }

  // Замер — после вставки в документ и не чаще кадра: пока идёт ответ, элемент
  // перерисовывается на каждом куске текста.
  const pending = new Set();
  let fitRaf = 0;
  render.fitTables = (root) => {
    if (!root || !root.querySelectorAll) return;
    if (root.matches && root.matches('.table-wrap')) pending.add(root);
    for (const wrap of root.querySelectorAll('.table-wrap')) pending.add(wrap);
    if (fitRaf || !pending.size) return;
    fitRaf = requestAnimationFrame(() => {
      fitRaf = 0;
      const list = [...pending];
      pending.clear();
      for (const wrap of list) fitTable(wrap);
    });
  };

  // Ширина изменилась (поворот телефона, окно) — ответ мог стать другим.
  // Высота меняется и от адресной строки мобильного браузера: такой вызов
  // ничего не перемеряет, иначе каждый скролл проверял бы все таблицы ленты.
  let fitTimer = 0;
  let fitWidth = 0;
  addEventListener('resize', () => {
    clearTimeout(fitTimer);
    fitTimer = setTimeout(() => {
      const width = document.documentElement.clientWidth;
      if (width === fitWidth) return;
      fitWidth = width;
      render.fitTables(document);
    }, 150);
  });

  // Раскрыли свёрнутый блок: таблица внутри впервые получила ширину.
  document.addEventListener('toggle', (e) => {
    const d = e.target;
    if (d && d.tagName === 'DETAILS' && d.open) render.fitTables(d);
  }, true);

  // `scroll` не всплывает — перехватываем его на документе.
  document.addEventListener('scroll', (e) => {
    const t = e.target;
    if (t && t.classList && t.classList.contains('table-scroll')) paintCuts(t.parentElement);
  }, true);

  return render;
})();
