'use strict';

// Поиск по тексту переписки всех сессий. Поле над списком сначала фильтрует
// строки по названию и каталогу (это делает app.sessions.js), а через паузу
// спрашивает агентов: что из их переписки подходит под запрос. Найденное
// показывается над списком; нажатие открывает сессию на этом сообщении.

const SEARCH_MIN = 2;
/// Пауза после последней клавиши: пока человек печатает, искать незачем.
const SEARCH_DEBOUNCE = 400;
/// Сколько ждать ответа агента: старый агент команду не знает и не ответит.
const SEARCH_WAIT = 20000;
const SEARCH_MAX_HITS = 100;
/// С какой версии агент умеет искать по переписке: старый команду не знает и
/// не ответит, поэтому его лучше сразу попросить обновиться.
const SEARCH_MIN_AGENT = [19, 13];
/// Сколько страниц ранних сообщений догружается, чтобы дойти до найденного.
const JUMP_PAGES = 20;

/// Текущий поиск: запрос и состояние каждого агента. `null` — поиска нет.
let searchState = null;
let searchTimer = 0;
let searchSeq = 0;
/// Включён ли поиск по тексту переписки. По умолчанию выключен: поле ищет
/// только по названию и каталогу, пока не нажали «в чатах».
let chatSearchOn = false;
/// Сообщение, к которому нужно перейти после открытия сессии:
/// `{ key, id, pages }` (key — `sessionTag`, id — элемент ленты).
let pendingJump = null;

// Поле поиска: фильтр списка уже отработал, здесь — запрос к агентам.
$('filter').addEventListener('input', onSearchInput);
$('filter-chats').addEventListener('click', toggleChatSearch);

function toggleChatSearch() {
  chatSearchOn = !chatSearchOn;
  const btn = $('filter-chats');
  btn.classList.toggle('on', chatSearchOn);
  btn.setAttribute('aria-pressed', String(chatSearchOn));
  $('filter').placeholder = chatSearchOn
    ? 'Название, каталог, переписка'
    : 'Название или каталог';
  if (!chatSearchOn) {
    stopSearch();
    renderSessions();
    return;
  }
  // Запрос уже набран: включаем поиск по переписке сразу, не дожидаясь ввода.
  onSearchInput();
}

function onSearchInput() {
  const q = $('filter').value.trim();
  if (!chatSearchOn) {
    if (searchState || searchTimer) {
      stopSearch();
      renderSessions();
    }
    return;
  }
  if (searchState && searchState.q === q) return;
  clearTimeout(searchTimer);
  searchTimer = 0;
  clearSearchTimers();
  const seq = ++searchSeq;
  if (q.length < SEARCH_MIN) {
    searchState = null;
    renderSessions();
    return;
  }
  searchState = { q, agents: new Map() };
  addSearchAgents();
  renderSessions();
  searchTimer = setTimeout(() => runSearch(seq), SEARCH_DEBOUNCE);
}

// Поиск выключили: ответы на прежние запросы больше не нужны, ждать их незачем.
function stopSearch() {
  clearTimeout(searchTimer);
  searchTimer = 0;
  clearSearchTimers();
  searchSeq += 1;
  searchState = null;
}

// Агент появился или исчез: искать у нового тоже нужно, а исчезнувший не ответит.
function refreshSearchAgents() {
  if (!chatSearchOn || !searchState) return;
  if (addSearchAgents()) {
    renderSessions();
    if (!searchTimer) searchTimer = setTimeout(() => runSearch(searchSeq), SEARCH_DEBOUNCE);
  }
}

// Добавляет в поиск агентов, которых там ещё нет. `true` — список изменился.
function addSearchAgents() {
  const st = searchState;
  if (!st) return false;
  let changed = false;
  for (const a of agents) {
    if (!a.online || st.agents.has(a.name)) continue;
    const [major, minor] = String(a.version || '').split('.').map(Number);
    const canSearch =
      major > SEARCH_MIN_AGENT[0] ||
      (major === SEARCH_MIN_AGENT[0] && minor >= SEARCH_MIN_AGENT[1]);
    if (!canSearch) {
      st.agents.set(a.name, {
        id: '',
        status: 'failed',
        hits: [],
        error: `агент${a.version ? ` ${a.version}` : ''} не умеет искать по переписке — обновите агент`,
        timer: 0,
      });
      changed = true;
      continue;
    }
    st.agents.set(a.name, { id: '', status: 'wait', hits: [], error: '', timer: 0 });
    changed = true;
  }
  for (const name of st.agents.keys()) {
    const a = agents.find((x) => x.name === name);
    if (!a || !a.online) {
      // Агент пропал, не ответив: его результаты уже не придут.
      const rec = st.agents.get(name);
      if (rec.status === 'wait' || rec.status === 'search') {
        clearTimeout(rec.timer);
        rec.status = 'failed';
        rec.error = 'агент не в сети';
        changed = true;
      }
    }
  }
  return changed;
}

function clearSearchTimers() {
  if (!searchState) return;
  for (const rec of searchState.agents.values()) clearTimeout(rec.timer);
}

function runSearch(seq) {
  searchTimer = 0;
  const st = searchState;
  if (!st || seq !== searchSeq) return;
  addSearchAgents();
  for (const [name, rec] of st.agents) {
    if (rec.status !== 'wait') continue;
    const id = `search:${seq}`;
    rec.id = id;
    rec.status = 'search';
    if (!send({ t: 'search', id, agent: name, q: st.q })) {
      rec.status = 'failed';
      rec.error = 'нет соединения с сервером';
      continue;
    }
    rec.timer = setTimeout(() => {
      if (rec.status !== 'search') return;
      rec.status = 'failed';
      rec.error = 'агент не ответил';
      renderSessions();
    }, SEARCH_WAIT);
  }
  renderSessions();
}

// Ответ агента. Опоздавший ответ на старый запрос отбрасывается: id у каждого
// запроса свой.
function onSearchResult(msg) {
  const st = searchState;
  if (!st) return;
  const rec = st.agents.get(msg.agent);
  if (!rec || !rec.id || rec.id !== msg.id) return;
  clearTimeout(rec.timer);
  rec.error = typeof msg.error === 'string' ? msg.error : '';
  rec.hits = Array.isArray(msg.hits) ? msg.hits.filter(validHit) : [];
  rec.status = rec.error && !rec.hits.length ? 'failed' : 'done';
  renderSessions();
}

function validHit(h) {
  return (
    h &&
    typeof h.session === 'string' &&
    typeof h.item === 'string' &&
    typeof h.text === 'string' &&
    h.item !== ''
  );
}

// Найденное по всем агентам, новые сверху. `agent` — чей это агент: по имени
// панель знает, к кому идти за лентой.
function searchHits() {
  const st = searchState;
  if (!st) return [];
  const list = [];
  for (const [agent, rec] of st.agents) {
    for (const hit of rec.hits) list.push({ agent, hit });
  }
  list.sort((a, b) => (b.hit.ts || 0) - (a.hit.ts || 0));
  return list.slice(0, SEARCH_MAX_HITS);
}

// Что показать над списком: ход поиска, найденное и пустой ответ.
function searchPlan(q) {
  if (!chatSearchOn) return [];
  const st = searchState;
  if (!st || st.q.toLowerCase() !== q) return [];
  const hits = searchHits();
  const plan = [];
  const status = searchStatus(st, hits);
  if (status) plan.push(searchStatusEntry(status));
  if (!hits.length) return plan;
  plan.push(searchHeadEntry(hits.length));
  for (const { agent, hit } of hits) plan.push(searchHitEntry(agent, hit));
  return plan;
}

function searchStatus(st, hits) {
  const recs = [...st.agents.values()];
  const searching = recs.some((r) => r.status === 'wait' || r.status === 'search');
  if (!recs.length) return agents.some((a) => a.online) ? 'Ищу в переписке…' : '';
  if (searching) {
    return hits.length ? 'Ищу дальше в переписке…' : 'Ищу в переписке…';
  }
  if (hits.length) return '';
  const failed = recs.find((r) => r.status === 'failed' && r.error);
  if (failed) return `Поиск в переписке не удался: ${failed.error}`;
  return 'В переписке ничего не найдено.';
}

function searchStatusEntry(text) {
  return {
    id: 'search:status',
    init(entry) {
      entry.node = el('div', 'search-status');
    },
    update(entry) {
      entry.node.textContent = text;
      entry.node.classList.toggle('error', text.startsWith('Поиск в переписке не удался'));
    },
  };
}

function searchHeadEntry(count) {
  const word = count === 1 ? 'совпадение' : count < 5 ? 'совпадения' : 'совпадений';
  return {
    id: 'search:head',
    init(entry) {
      entry.node = el('div', 'search-head');
    },
    update(entry) {
      entry.node.textContent = `В переписке · ${count} ${word}`;
    },
  };
}

function searchHitEntry(agentName, hit) {
  const key = hit.session;
  return {
    id: `search:${agentName}\n${key}\n${hit.item}`,
    init(entry) {
      entry.agentName = agentName;
      entry.key = key;
      entry.item = hit.item;
      entry.node = el('button', 'search-hit');
      entry.node.type = 'button';
      entry.root = el('span', 'search-hit-top');
      entry.title = el('span', 'search-hit-title');
      entry.when = el('span', 'search-hit-when');
      entry.root.append(entry.title, entry.when);
      entry.text = el('span', 'search-hit-snippet');
      entry.meta = el('span', 'search-hit-meta');
      entry.node.append(entry.root, entry.text, entry.meta);
      entry.node.addEventListener('click', () => openSearchHit(entry.agentName, entry.key, entry.item));
    },
    update(entry) {
      entry.agentName = agentName;
      entry.key = key;
      entry.item = hit.item;
      const session = sessionOf(agentName, key);
      const title = session ? session.title || key : key;
      entry.title.textContent = title;
      entry.title.title = title;
      entry.when.textContent = ago(hit.ts);
      entry.meta.textContent = session
        ? `${agentName} · ${session.tool} · ${placeLabel(session)}`
        : `${agentName} · ${sessionId(key)}`;
      entry.meta.title = session ? placeHint(session) : key;
      entry.node.setAttribute('aria-label', `Открыть сессию «${title}» на найденном сообщении`);
      // Куски сообщений перерисовываем только при смене запроса или текста:
      // пересборка списка случается каждые полсекунды, а подсветка в ней не
      // меняется.
      const sig = `${searchState ? searchState.q : ''}\n${hit.text}`;
      if (entry.sig === sig) return;
      entry.sig = sig;
      entry.text.replaceChildren(markedText(hit.text, searchState ? searchState.q : ''));
    },
  };
}

// Текст с подсветкой первого совпадения: `mark` вокруг него, остальное — как есть.
function markedText(text, query) {
  const frag = document.createDocumentFragment();
  const at = query ? text.toLowerCase().indexOf(query.toLowerCase()) : -1;
  if (at < 0) {
    frag.append(text);
    return frag;
  }
  frag.append(text.slice(0, at), el('mark', null, text.slice(at, at + query.length)));
  frag.append(text.slice(at + query.length));
  return frag;
}

function sessionOf(agentName, key) {
  const agent = agentByName(agentName);
  return agent ? agent.sessions.find((s) => s.key === key) : null;
}

// Переход к найденному сообщению: сессия открывается как обычно, а лента
// догружает ранние страницы, пока сообщение не найдётся.
function openSearchHit(agentName, session, item) {
  if (!sessionOf(agentName, session)) {
    setHint('Сессии больше нет в списке: возможно, её закрыли или удалили.', true);
    return;
  }
  select(agentName, session, undefined, item);
}

// Продолжение перехода. `true` — прокрутку уже выполнил (или ждёт страницу),
// и обычному месту чтения здесь делать нечего.
function continueSearchJump() {
  const jump = pendingJump;
  if (!jump || !selected) return false;
  if (jump.key !== sessionTag(selected.agent, selected.session)) {
    pendingJump = null;
    return false;
  }
  const node = nodes.get(jump.id);
  if (node) {
    pendingJump = null;
    // Узел уже в ленте, но браузер ещё не посчитал его положение: прокрутка
    // после кадра попадёт точно на него.
    requestAnimationFrame(() => {
      if (selected && jump.key === sessionTag(selected.agent, selected.session)) jumpToNode(node);
    });
    return true;
  }
  if (olderMore && jump.pages < JUMP_PAGES && askOlder()) {
    jump.pages += 1;
    return true;
  }
  pendingJump = null;
  setHint('Найденное сообщение не попало в загруженную часть ленты.', true);
  return false;
}
