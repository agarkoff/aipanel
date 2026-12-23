'use strict';

// Страница просмотра сессии по ссылке. Ничего не меняет и не просит у сервера
// ничего, кроме ленты: соединение поднимается с токеном из адреса `/s/<токен>`,
// сервер сам привязывает его к одной сессии и отфильтровывает размышления.
// Здесь только отрисовка того, что пришло: ни файлов, ни Git, ни ввода.

(() => {
  const $ = (id) => document.getElementById(id);
  const el = (tag, cls, text) => {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    return node;
  };
  const firstLine = (text) => {
    const line = String(text || '').split('\n', 1)[0];
    return line.length > 140 ? `${line.slice(0, 140)}…` : line;
  };
  const cleanText = (text) => {
    const value = String(text ?? '');
    return typeof Highlight !== 'undefined' && typeof Highlight.plainText === 'function'
      ? Highlight.plainText(value)
      : value;
  };
  const safeSubId = (id) => typeof id === 'string' && /^[A-Za-z0-9_-]{1,128}$/.test(id);

  const token = (() => {
    const match = /^\/s\/([0-9a-f]{64})\/?$/.exec(location.pathname);
    return match ? match[1] : '';
  })();

  const stateBox = $('share-state');
  const feed = $('share-feed');
  const olderBtn = $('share-older');
  const subView = $('share-subview');
  const subFeed = $('share-subfeed');
  const subTitle = $('share-subtitle');

  function setState(text, isError) {
    stateBox.textContent = text || '';
    stateBox.classList.toggle('error', Boolean(isError));
    stateBox.hidden = !text;
  }

  function mdOptions() {
    // Картинки с машины агента по ссылке не запрашиваются: `/api/image`
    // требует входа в панель, а путь в ленте — не повод читать файл.
    return {};
  }

  function highlightOnOpen(details, body, build) {
    if (details.shareHl) details.removeEventListener('toggle', details.shareHl);
    let done = false;
    const run = () => {
      if (done || !details.open) return;
      done = true;
      let view = null;
      try {
        view = build();
      } catch (e) {
        console.error(uiText('подсветка:'), e);
      }
      if (view) {
        body.replaceChildren(view);
        body.classList.add('hl');
      }
    };
    details.addEventListener('toggle', run);
    details.shareHl = run;
    run();
  }

  function noticeFailed(text) {
    const match = /<status>([\s\S]*?)<\/status>/.exec(text);
    return !!match && match[1].trim() !== '' && match[1].trim() !== 'completed';
  }

  function noticeLabel(text) {
    const tag = (name) => {
      const match = new RegExp(`<${name}>([\\s\\S]*?)</${name}>`).exec(text);
      return match ? match[1].trim() : '';
    };
    const summary = tag('summary');
    const status = tag('status');
    const failed = status && status !== 'completed';
    const label = summary || uiFormat`Уведомление: ${firstLine(text.replace(/<[^>]+>/g, ' ').trim())}`;
    return `${label}${failed ? ` (${status})` : ''}`;
  }

  function resultLabel(text) {
    const value = String(text || '');
    if (/^[\[{][^\n]*\n\s+/.test(value.trim())) {
      const lines = value.trim().split('\n').length;
      return uiFormat`Результат: JSON в ${lines} стр.`;
    }
    return uiFormat`Результат: ${firstLine(value)}`;
  }

  function diffLineClass(line) {
    if (line.startsWith('+++') || line.startsWith('---') || line.startsWith('Index:') || line.startsWith('===')) {
      return 'meta';
    }
    if (line.startsWith('@@')) return 'hunk';
    if (line.startsWith('+')) return 'add';
    if (line.startsWith('-')) return 'del';
    return '';
  }

  function diffDetails(text) {
    const details = el('details', 'diff');
    details.open = true;
    let file = '';
    let add = 0;
    let del = 0;
    for (const line of text.split('\n')) {
      if (!file && line.startsWith('+++ ')) file = line.slice(4).replace(/^b\//, '').trim();
      else if (line.startsWith('+') && !line.startsWith('+++')) add++;
      else if (line.startsWith('-') && !line.startsWith('---')) del++;
    }
    const info = { file: file || uiText('файл'), add, del };
    const summary = el('summary');
    summary.append(
      el('span', 'diff-name', uiFormat`Изменения: ${info.file}`),
      el('span', 'diff-stat', `+${info.add} −${info.del}`),
    );
    const body = el('div', 'diff-body');
    const lines = text.split('\n');
    if (lines[lines.length - 1] === '') lines.pop();
    const code = Highlight.diffLines(lines, info.file);
    lines.forEach((line, k) => {
      const cls = diffLineClass(line);
      const row = el('div', cls ? `diff-line ${cls}` : 'diff-line');
      if (code[k]) row.append(line.slice(0, 1), code[k]);
      else row.textContent = line;
      body.append(row);
    });
    details.append(summary, body);
    return details;
  }

  function createFeed(container, onOpenSub) {
    const nodes = new Map();
    const toolCalls = new Map();
    const resultCalls = new Map();
    let pendingCalls = [];

    function track(item, isNew) {
      if (item.kind === 'tool_use') {
        toolCalls.set(item.id, item);
        if (isNew) pendingCalls.push(item);
      } else if (item.kind === 'text' && item.role === 'assistant' && isNew) {
        pendingCalls = [];
      }
    }

    function callFor(item, isNew) {
      if (resultCalls.has(item.id)) return resultCalls.get(item.id);
      let call = null;
      if (String(item.id).endsWith(':r') && toolCalls.has(item.id.slice(0, -2))) {
        call = toolCalls.get(item.id.slice(0, -2));
        pendingCalls = pendingCalls.filter((c) => c !== call);
      } else if (isNew) {
        call = pendingCalls.shift() || null;
      }
      resultCalls.set(item.id, call);
      return call;
    }

    function buildItem(item, isNew, call) {
      const role = ['user', 'assistant', 'system'].includes(item.role) ? item.role : 'system';
      const kind = String(item.kind || 'unknown').replace(/[^a-z0-9_-]/gi, '') || 'unknown';
      const node = el('div', `item ${role} ${kind}`);
      node.dataset.id = item.id;
      if (item.ts) node.dataset.ts = String(item.ts);
      const text = cleanText(item.text);
      if (kind === 'text') {
        const body = el('div', 'body md');
        body.append(renderMarkdown(text, mdOptions()));
        node.append(body);
      } else if (kind === 'error') {
        node.append(el('div', 'body', text));
      } else if (kind === 'queued') {
        const label = el('div', 'queue-label', uiText('В очереди'));
        const body = el('div', 'body md');
        body.append(renderMarkdown(text, mdOptions()));
        node.append(label, body);
      } else if (kind === 'notice' && item.tool === 'compact') {
        const details = el('details');
        const body = el('div', 'body md');
        body.append(renderMarkdown(text, mdOptions()));
        details.append(el('summary', '', uiText('Контекст сжат: сводка прежней части сессии')), body);
        node.append(details);
      } else if (kind === 'notice') {
        const details = el('details');
        const body = el('div', 'body', text);
        details.append(el('summary', noticeFailed(text) ? 'failed' : '', noticeLabel(text)), body);
        highlightOnOpen(details, body, () => Highlight.fragment(text, 'xml'));
        node.append(details);
      } else if (kind === 'cwd') {
        const line = el('div', 'cwd-switch');
        line.append(el('span', 'cwd-label', uiText('Каталог сменился →')), el('code', 'cwd-path', text));
        line.title = text;
        node.append(line);
      } else if (kind === 'diff') {
        node.append(diffDetails(text));
      } else if (kind === 'subagent') {
        const sub = safeSubId(item.sub) ? item.sub : '';
        const card = el('button', sub ? 'sub-card' : 'sub-card nolink');
        card.type = 'button';
        if (sub) card.dataset.sub = sub;
        card.append(
          el('span', 'sub-card-dot'),
          el('span', 'sub-card-kind', item.tool || uiText('подагент')),
          el('span', 'sub-card-title', firstLine(text) || uiText('Подагент')),
          (() => {
            const open = el('span', 'sub-card-open', '→');
            return open;
          })(),
        );
        if (sub && onOpenSub) card.addEventListener('click', () => onOpenSub(sub));
        else card.disabled = true;
        node.append(card);
      } else if (kind === 'subagent_result') {
        const details = el('details', 'sub-result');
        const body = el('div', 'body md');
        body.append(renderMarkdown(text, mdOptions()));
        details.append(el('summary', '', uiText('Итог подагента')), body);
        node.append(details);
      } else {
        const details = el('details');
        const label =
          kind === 'tool_use' ? `${item.tool || uiText('инструмент')}: ${firstLine(text)}` : resultLabel(text);
        const body = el('div', 'body', text);
        details.append(el('summary', '', label), body);
        if (kind === 'tool_use') {
          details.hlBuild = () => Highlight.toolInput(text, item.tool);
        } else if (kind === 'tool_result') {
          details.hlBuild = () => Highlight.toolResult(text, call && call.tool, call && call.text);
        }
        if (details.hlBuild) highlightOnOpen(details, body, details.hlBuild);
        node.append(details);
      }
      if (item.ts && (kind === 'text' || kind === 'error')) {
        const foot = el('div', 'foot');
        foot.append(el('div', 'time', new Date(item.ts).toLocaleString()));
        node.append(foot);
      }
      return node;
    }

    function place(item, opts = {}) {
      const old = nodes.get(item.id);
      const isNew = !old;
      track(item, isNew);
      const call = item.kind === 'tool_result' ? callFor(item, isNew) : null;
      const node = buildItem(item, isNew, call);
      if (old && old.isConnected) {
        const oldDetails = old.querySelector('details');
        const newDetails = node.querySelector('details');
        if (oldDetails && newDetails) newDetails.open = oldDetails.open;
        old.replaceWith(node);
      } else if (opts.fragment) {
        opts.fragment.append(node);
      } else {
        container.append(node);
      }
      nodes.set(item.id, node);
      if (typeof renderMarkdown.fitTables === 'function') renderMarkdown.fitTables(node);
    }

    function apply(items, opts = {}) {
      if (opts.reset) {
        nodes.clear();
        toolCalls.clear();
        resultCalls.clear();
        pendingCalls = [];
        container.replaceChildren();
      }
      // По ссылке показываем только переписку: размышления, вызовы
      // инструментов, их результаты и служебные строки отбрасываем и здесь,
      // хотя сервер уже присылает очищенную ленту.
      const list = Array.isArray(items)
        ? items.filter(
            (item) =>
              item &&
              item.kind === 'text' &&
              (item.role === 'user' || item.role === 'assistant'),
          )
        : [];
      if (opts.prepend) {
        const fragment = document.createDocumentFragment();
        for (const item of list) place(item, { fragment });
        container.prepend(fragment);
      } else {
        for (const item of list) place(item);
      }
      for (const id of Array.isArray(opts.drop) ? opts.drop : []) {
        const old = nodes.get(id);
        if (old) old.remove();
        nodes.delete(id);
        toolCalls.delete(id);
        resultCalls.delete(id);
      }
    }

    function reset() {
      apply([], { reset: true });
    }

    return { apply, reset, nodes, container };
  }

  let subOpen = '';
  const main = createFeed(feed, openSub);
  const sub = createFeed(subFeed, null);

  function openSub(id) {
    if (!safeSubId(id)) return;
    if (subOpen) send({ t: 'unwatch_sub', agent: 'shared', session: 'shared', sub: subOpen });
    subOpen = id;
    subTitle.textContent = uiText('Лента подагента');
    sub.reset();
    sub.container.append(el('div', 'empty', uiText('Загрузка ленты подагента…')));
    subView.hidden = false;
    send({ t: 'watch_sub', agent: 'shared', session: 'shared', sub: id });
  }

  function closeSub() {
    if (!subOpen) return;
    const id = subOpen;
    subOpen = '';
    subView.hidden = true;
    sub.reset();
    send({ t: 'unwatch_sub', agent: 'shared', session: 'shared', sub: id });
  }

  $('share-subback').addEventListener('click', closeSub);
  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && subOpen && !document.querySelector('dialog[open]')) closeSub();
  });

  let moreOlder = false;
  let olderBusy = false;
  let hasHistory = false;

  function updateOlder() {
    olderBtn.hidden = !(hasHistory && moreOlder && !subOpen);
    olderBtn.disabled = olderBusy;
  }

  olderBtn.addEventListener('click', () => {
    if (olderBusy || !hasHistory) return;
    olderBusy = true;
    updateOlder();
    if (!send({ t: 'older', agent: 'shared', session: 'shared' })) {
      olderBusy = false;
      updateOlder();
    }
  });

  function atEnd() {
    return feed.scrollHeight - feed.scrollTop - feed.clientHeight < 120;
  }

  function onMessage(msg) {
    if (!msg || typeof msg.t !== 'string') return;
    if (msg.t === 'history') {
      if (msg.agent !== 'shared' || msg.session !== 'shared') return;
      const stick = !hasHistory || atEnd();
      const prevTop = feed.scrollTop;
      const prevHeight = feed.scrollHeight;
      const reset = msg.reset === true;
      main.apply(msg.items, { reset, drop: msg.drop });
      hasHistory = true;
      setState(main.nodes.size ? '' : uiText('Лента пуста.'));
      moreOlder = msg.more === true;
      olderBusy = false;
      updateOlder();
      if (!main.nodes.size) return;
      if (reset) feed.scrollTop = stick ? feed.scrollHeight : prevTop;
      else feed.scrollTop = stick ? feed.scrollHeight : prevTop + (feed.scrollHeight - prevHeight);
    } else if (msg.t === 'older') {
      if (msg.agent !== 'shared' || msg.session !== 'shared') return;
      olderBusy = false;
      const prevTop = feed.scrollTop;
      const prevHeight = feed.scrollHeight;
      main.apply(msg.items, { prepend: true });
      moreOlder = msg.more === true;
      updateOlder();
      feed.scrollTop = prevTop + (feed.scrollHeight - prevHeight);
    } else if (msg.t === 'sub_history') {
      if (msg.agent !== 'shared' || msg.session !== 'shared') return;
      if (!subOpen || msg.sub !== subOpen) return;
      const stick = !sub.nodes.size || sub.container.scrollHeight - sub.container.scrollTop - sub.container.clientHeight < 120;
      const reset = msg.reset === true;
      sub.apply(msg.items, { reset });
      if (msg.more === true) subTitle.textContent = uiText('Лента подагента');
      if (stick) sub.container.scrollTop = sub.container.scrollHeight;
    }
  }

  let ws = null;
  let retryTimer = null;
  let retries = 0;

  function send(msg) {
    if (!ws || ws.readyState !== WebSocket.OPEN) return false;
    ws.send(JSON.stringify(msg));
    return true;
  }

  function connect() {
    clearTimeout(retryTimer);
    retryTimer = null;
    if (!token) {
      setState(uiText('Ссылка некорректна.'), true);
      return;
    }
    const proto = location.protocol === 'https:' ? 'wss' : 'ws';
    const sock = new WebSocket(`${proto}://${location.host}/ws?share=${token}`);
    ws = sock;
    sock.onopen = () => {
      if (ws !== sock) return;
      retries = 0;
      if (!hasHistory) setState(uiText('Загрузка ленты…'));
    };
    sock.onmessage = (event) => {
      if (ws !== sock) return;
      let msg;
      try {
        msg = JSON.parse(event.data);
      } catch {
        return;
      }
      onMessage(msg);
    };
    sock.onerror = () => {};
    sock.onclose = () => {
      if (ws !== sock) return;
      ws = null;
      retries += 1;
      if (retries > 10) {
        setState(uiText('Ссылка недействительна, просрочена или сервер недоступен.'), true);
        return;
      }
      if (!hasHistory) setState(uiText('Загрузка ленты… нет связи, переподключаюсь…'));
      else setState(uiText('Связь потеряна, переподключаюсь…'));
      retryTimer = setTimeout(connect, 2000);
    };
  }

  // Ответ на проверку связи после возврата вкладки: соединение могло умереть
  // в фоне, тогда переподключаемся сразу.
  function probe() {
    const sock = ws;
    if (!sock || sock.readyState !== WebSocket.OPEN) {
      if (!ws) connect();
      return;
    }
    let done = false;
    const ask = () => {
      if (ws !== sock || sock.readyState !== WebSocket.OPEN) return;
      if (done) return;
      try {
        send({ t: 'ping' });
        done = true;
        setTimeout(() => {
          if (ws === sock && sock.readyState === WebSocket.OPEN && !pongSeen) {
            try {
              sock.close();
            } catch {}
          }
        }, 1500);
      } catch {}
    };
    let pongSeen = false;
    const listener = (event) => {
      if (event.data === '{"t":"pong"}') {
        pongSeen = true;
        sock.removeEventListener('message', listener);
      }
    };
    sock.addEventListener('message', listener);
    ask();
  }

  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState !== 'visible') return;
    probe();
  });

  if (!token) setState(uiText('Ссылка некорректна.'), true);
  else connect();
})();
