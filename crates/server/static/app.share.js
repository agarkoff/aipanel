'use strict';

// Ссылка на просмотр сессии: создаётся на сервере, копируется в буфер и
// открывает только ленту в режиме чтения. Токен ссылки в браузере не хранится:
// после обновления страницы ссылку можно только выпустить заново (прежняя
// перестанет работать) или отозвать.

let shareReqId = null;
let shareAction = '';
let shareFor = null; // { agent, session } — для какой сессии выпущена ссылка
let shareStatusReq = null; // ожидающий ответ, есть ли у сессии действующая ссылка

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
  if (!cur) {
    $('sm-share-revoke').hidden = true;
    shareStatusReq = null;
    return;
  }
  const same = Boolean(
    shareFor && shareFor.agent === cur.agent.name && shareFor.session === cur.session.key,
  );
  if (!same && shareReqId === null) setShareStatus('');
  if (!same) $('sm-share-revoke').hidden = true;
  const id = String(++cmdSeq);
  shareStatusReq = { id, agent: cur.agent.name, session: cur.session.key };
  if (!send({ t: 'share_status', id, agent: cur.agent.name, session: cur.session.key })) {
    $('sm-share-revoke').hidden = true;
    shareStatusReq = null;
  }
});

function onShareStatus(msg) {
  if (!shareStatusReq || msg.id !== shareStatusReq.id) return;
  const req = shareStatusReq;
  shareStatusReq = null;
  const cur = current();
  if (!cur || cur.agent.name !== req.agent || cur.session.key !== req.session) return;
  const active = msg.ok === true && msg.active === true;
  $('sm-share-revoke').hidden = !active;
  if (active && msg.expires_at) {
    $('sm-share-revoke').title =
      uiFormat`Отозвать ссылку этой сессии (действует до ${new Date(msg.expires_at * 1000).toLocaleString()})`;
  } else {
    $('sm-share-revoke').title = uiText('Отозвать ссылку этой сессии');
  }
}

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
    setShareStatus(uiText('Нет связи с сервером.'), true);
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
    setShareStatus(uiText('Нет связи с сервером.'), true);
  }
});

async function onShareLink(msg) {
  if (msg.id !== shareReqId) return;
  shareReqId = null;
  setShareBusy(false);
  if (!msg.ok) {
    setShareStatus(msg.error || uiText('Не удалось создать ссылку'), true);
    return;
  }
  const url = `${location.origin}/s/${msg.token}`;
  const copied = await copyToClipboard(url);
  $('sm-share-revoke').hidden = false;
  const until = msg.expires_at ? new Date(msg.expires_at * 1000).toLocaleString() : '';
  if (copied) {
    setShareStatus(
      uiFormat`Ссылка скопирована: ${url} — только просмотр ленты, без размышлений${until ? uiFormat`; действует до ${until}` : ''}.`,
    );
  } else {
    setShareStatus(uiFormat`Ссылка: ${url}`);
  }
}

function onShareRevoked(msg) {
  if (msg.id !== shareReqId) return;
  shareReqId = null;
  setShareBusy(false);
  if (!msg.ok) {
    setShareStatus(msg.error || uiText('Не удалось отозвать ссылку'), true);
    return;
  }
  shareFor = null;
  $('sm-share-revoke').hidden = true;
  setShareStatus(uiText('Ссылки отозваны.'));
}
