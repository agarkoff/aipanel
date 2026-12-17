'use strict';

// Ссылка на просмотр сессии: создаётся на сервере, копируется в буфер и
// открывает только ленту в режиме чтения. Токен ссылки в браузере не хранится:
// после обновления страницы ссылку можно только выпустить заново (прежняя
// перестанет работать) или отозвать.

let shareReqId = null;
let shareAction = '';
let shareFor = null; // { agent, session } — для какой сессии выпущена ссылка

function setShareStatus(text, isError) {
  const box = $('sm-share-status');
  box.textContent = text;
  box.classList.toggle('error', Boolean(isError));
  box.hidden = !text;
}

function setShareBusy(busy) {
  $('sm-share').disabled = busy;
  $('sm-share-revoke').disabled = busy;
}

$('model-btn').addEventListener('click', () => {
  const cur = current();
  const same = Boolean(
    cur && shareFor && shareFor.agent === cur.agent.name && shareFor.session === cur.session.key,
  );
  if (!same && shareReqId === null) setShareStatus('');
});

$('sm-share').addEventListener('click', () => {
  const cur = current();
  if (!cur || shareReqId !== null) return;
  const id = String(++cmdSeq);
  shareReqId = id;
  shareAction = 'create';
  shareFor = { agent: cur.agent.name, session: cur.session.key };
  setShareBusy(true);
  setShareStatus('');
  if (!send({ t: 'share_create', id, agent: cur.agent.name, session: cur.session.key })) {
    shareReqId = null;
    setShareBusy(false);
    setShareStatus('Нет связи с сервером.', true);
  }
});

$('sm-share-revoke').addEventListener('click', () => {
  const cur = current();
  if (!cur || shareReqId !== null) return;
  const id = String(++cmdSeq);
  shareReqId = id;
  shareAction = 'revoke';
  setShareBusy(true);
  setShareStatus('');
  if (!send({ t: 'share_revoke', id, agent: cur.agent.name, session: cur.session.key })) {
    shareReqId = null;
    setShareBusy(false);
    setShareStatus('Нет связи с сервером.', true);
  }
});

async function onShareLink(msg) {
  if (msg.id !== shareReqId) return;
  shareReqId = null;
  setShareBusy(false);
  if (!msg.ok) {
    setShareStatus(msg.error || 'Не удалось создать ссылку', true);
    return;
  }
  const url = `${location.origin}/s/${msg.token}`;
  const copied = await copyToClipboard(url);
  const until = msg.expires_at ? new Date(msg.expires_at * 1000).toLocaleString() : '';
  if (copied) {
    setShareStatus(
      `Ссылка скопирована: ${url} — только просмотр ленты, без размышлений${until ? `; действует до ${until}` : ''}.`,
    );
  } else {
    setShareStatus(`Ссылка: ${url}`);
  }
}

function onShareRevoked(msg) {
  if (msg.id !== shareReqId) return;
  shareReqId = null;
  setShareBusy(false);
  if (!msg.ok) {
    setShareStatus(msg.error || 'Не удалось отозвать ссылку', true);
    return;
  }
  shareFor = null;
  setShareStatus('Ссылки отозваны.');
}
