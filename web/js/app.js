// Gemeni-bot v2 — Multi-Agent PWA Controller
// Bots (AI teammates) · Direct & group chats · Tasks · Sandbox · Metrics

import { apiJson, streamPostSse, uploadFile, getToken, setToken } from './api.js';
import { renderMarkdown, esc } from './markdown.js';
import {
  renderBotAvatar,
  attachEyeTracking,
  PALETTES,
  SHAPES,
  EYES,
  AURAS,
} from './avatars.js';

const $ = (id) => document.getElementById(id);

const S = {
  boot: null,
  agents: [],
  chats: [],
  tasks: [],
  memory: [],
  settings: {},
  metrics: {},
  modes: [],
  chatId: null,
  chat: null,
  messages: [],
  activeRuns: 0,
  filter: 'all',
  mode: 'fast',
  media: [],
  targets: new Set(),
  abort: null,
  busy: false,
  stream: null, // { agentId, card, text, thoughtEl, thoughtText, toolsEl }
  search: { on: false, q: '', hits: [], idx: -1 },
  eventsAbort: null,
  pendingBotDraft: null,
};

const agentsById = () => new Map(S.agents.map((a) => [a.id, a]));
const agentOf = (id) => agentsById().get(id);

// ---------------------------------------------------------------------------
// Utils
// ---------------------------------------------------------------------------

function toast(text, kind = 'info', ms = 3200) {
  const t = $('toast');
  if (!t) return;
  t.textContent = text;
  t.className = `toast-pill ${kind === 'err' ? 'is-err' : ''}`;
  clearTimeout(toast._t);
  toast._t = setTimeout(() => t.classList.add('hidden'), ms);
}

function fmtTime(iso) {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  const now = new Date();
  const sameDay = d.toDateString() === now.toDateString();
  return sameDay
    ? d.toLocaleTimeString('uk-UA', { hour: '2-digit', minute: '2-digit' })
    : d.toLocaleDateString('uk-UA', { day: '2-digit', month: '2-digit' }) +
        ' ' +
        d.toLocaleTimeString('uk-UA', { hour: '2-digit', minute: '2-digit' });
}

function el(tag, cls, html) {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (html != null) n.innerHTML = html;
  return n;
}

function scrollBottom(smooth = false) {
  const v = $('stream-viewport');
  if (!v) return;
  v.scrollTo({ top: v.scrollHeight, behavior: smooth ? 'smooth' : 'auto' });
}

function autosizeTextarea() {
  const ta = $('composer-input');
  ta.style.height = 'auto';
  ta.style.height = Math.min(ta.scrollHeight, 200) + 'px';
  updateSendButton();
}

function updateSendButton() {
  const btn = $('send-stop-btn');
  const hasText = $('composer-input').value.trim().length > 0;
  const canSend = hasText || S.media.length > 0;
  if (S.busy) {
    btn.disabled = false;
    btn.classList.add('is-stop');
    $('ico-up')?.classList.add('hidden');
    $('ico-square')?.classList.remove('hidden');
  } else {
    btn.disabled = !canSend;
    btn.classList.remove('is-stop');
    $('ico-up')?.classList.remove('hidden');
    $('ico-square')?.classList.add('hidden');
  }
}

// ---------------------------------------------------------------------------
// Auth
// ---------------------------------------------------------------------------

function showPin() {
  $('pin-gate')?.classList.remove('hidden');
  $('shell')?.classList.add('hidden');
  setTimeout(() => $('pin-input')?.focus(), 60);
}

function hidePin() {
  $('pin-gate')?.classList.add('hidden');
  $('shell')?.classList.remove('hidden');
}

async function doLogin(pin) {
  const err = $('pin-err');
  err?.classList.add('hidden');
  try {
    const res = await apiJson('/api/auth/login', { method: 'POST', body: { pin } });
    if (res?.token) setToken(res.token);
    hidePin();
    await boot();
  } catch (e) {
    if (err) {
      err.textContent = e.message || 'Невірний PIN';
      err.classList.remove('hidden');
    }
  }
}

// ---------------------------------------------------------------------------
// Boot
// ---------------------------------------------------------------------------

async function boot() {
  const b = await apiJson('/api/bootstrap');
  S.boot = b;

  if (b.auth_required && !b.authenticated) {
    showPin();
    return;
  }
  hidePin();

  S.agents = b.agents || [];
  S.chats = b.chats || [];
  S.tasks = b.tasks || [];
  S.memory = b.memory || [];
  S.settings = b.settings || {};
  S.metrics = b.metrics || {};
  S.modes = b.modes || [];

  renderBanners(b);
  renderBots();
  renderChats();
  renderDock();
  renderModes();
  startEvents();

  const preferred = S.chats.find((c) => c.kind === 'direct') || S.chats[0];
  if (preferred) openChat(preferred.id);
  else if (S.agents[0]) createDirectChat(S.agents[0].id);
  else renderEmptyStage();
}

function renderBanners(b) {
  const strip = $('status-banner');
  const msgs = [];
  if (b.storage_warning) msgs.push(b.storage_warning);
  if (b.api_key_configured === false) {
    msgs.push('Не задано GEMINI_API_KEY — бот не зможе відповідати. Додай змінну середовища.');
  }
  if (!b.browser_cdp_configured) {
    msgs.push('Браузерний інструмент вимкнено (немає BROWSER_CDP_URL) — агент читає лише статичний HTML.');
  }
  if (!msgs.length) {
    strip.classList.add('hidden');
    return;
  }
  strip.innerHTML = msgs.map((m) => `<div>⚠ ${esc(m)}</div>`).join('');
  strip.classList.remove('hidden');
}

function renderDock() {
  const idx = $('storage-indicator');
  if (idx) {
    const ephemeral = S.boot?.storage_mode === 'ephemeral';
    idx.textContent = ephemeral ? 'SQLite · без диска' : 'SQLite · Диск';
    idx.classList.toggle('is-ephemeral', ephemeral);
  }
  const m = S.metrics || {};
  const total = m.total_tokens ?? m.tokens ?? m.today_tokens ?? 0;
  const counter = $('token-counter');
  if (counter) counter.textContent = `${Number(total).toLocaleString('uk-UA')} ток.`;
}

// ---------------------------------------------------------------------------
// Sidebar: bots & chats
// ---------------------------------------------------------------------------

function renderBots() {
  const list = $('bots-list');
  list.innerHTML = '';
  if (!S.agents.length) {
    list.appendChild(el('div', 'chat-item-preview', 'Ще немає ботів. Натисни «+ Бот».'));
    return;
  }
  for (const a of S.agents) {
    const card = el('div', 'bot-card');
    card.setAttribute('role', 'listitem');
    card.dataset.agentId = a.id;

    const top = el('div', 'bot-card-top');
    const av = el('div', 'gem-bot-avatar');
    av.appendChild(renderBotAvatar(a.avatar || {}, 34));
    top.appendChild(av);

    const info = el('div', 'bot-card-info');
    info.appendChild(el('div', 'bot-card-name', esc(a.name)));
    info.appendChild(el('div', 'bot-card-handle', `@${esc(a.handle || 'bot')}`));
    if (a.role) info.appendChild(el('div', 'bot-card-role', esc(a.role)));
    top.appendChild(info);

    const gear = el('button', 'bot-gear-btn', '⚙');
    gear.type = 'button';
    gear.title = 'Налаштування бота';
    gear.addEventListener('click', (e) => {
      e.stopPropagation();
      openBotEditor(a);
    });
    top.appendChild(gear);

    card.appendChild(top);
    card.addEventListener('click', () => openDirectFor(a.id));
    list.appendChild(card);
  }
}

function chatsForFilter() {
  if (S.filter === 'all') return S.chats;
  return S.chats.filter((c) => c.kind === S.filter);
}

function renderChats() {
  const list = $('chats-list');
  list.innerHTML = '';
  const chats = chatsForFilter();
  if (!chats.length) {
    list.appendChild(el('div', 'chat-item-preview', 'Порожньо. Створи чат кнопкою «+ Група» або клікни на бота.'));
    return;
  }
  for (const c of chats) {
    const item = el('div', 'chat-item' + (c.id === S.chatId ? ' is-selected' : ''));
    item.setAttribute('role', 'listitem');
    const body = el('div', 'chat-item-body');
    body.appendChild(el('div', 'chat-item-title', esc(c.title || 'Без назви')));
    body.appendChild(el('div', 'chat-item-preview', esc((c.preview || '').slice(0, 90))));
    item.appendChild(body);

    const del = el('button', 'chat-del-btn', '✕');
    del.type = 'button';
    del.title = 'Видалити чат';
    del.addEventListener('click', async (e) => {
      e.stopPropagation();
      if (!confirm(`Видалити чат «${c.title}»?`)) return;
      try {
        await apiJson(`/api/chats/${c.id}`, { method: 'DELETE' });
        S.chats = S.chats.filter((x) => x.id !== c.id);
        if (S.chatId === c.id) {
          S.chatId = null;
          S.chat = null;
          S.messages = [];
          renderEmptyStage();
        }
        renderChats();
      } catch (err) {
        toast(err.message, 'err');
      }
    });
    item.appendChild(del);

    item.addEventListener('click', () => openChat(c.id));
    list.appendChild(item);
  }
}

// ---------------------------------------------------------------------------
// Chats
// ---------------------------------------------------------------------------

async function openDirectFor(agentId) {
  const existing = S.chats.find(
    (c) => c.kind === 'direct' && (c.agent_ids || []).length === 1 && c.agent_ids[0] === agentId
  );
  if (existing) return openChat(existing.id);
  await createDirectChat(agentId);
}

async function createDirectChat(agentId) {
  try {
    const chat = await apiJson('/api/chats', {
      method: 'POST',
      body: { kind: 'direct', title: '', reply_mode: 'all', agent_ids: [agentId] },
    });
    S.chats.unshift(chat);
    renderChats();
    await openChat(chat.id);
  } catch (e) {
    toast(e.message, 'err');
  }
}

async function openChat(id) {
  if (S.abort) {
    try { S.abort.abort(); } catch (_) {}
    S.abort = null;
    S.busy = false;
    updateSendButton();
  }
  S.chatId = id;
  S.targets.clear();
  renderChats();
  closeSearch();
  try {
    const data = await apiJson(`/api/chats/${id}`);
    S.chat = data.chat;
    S.messages = data.messages || [];
    S.activeRuns = data.active_runs || 0;
    renderStageHeader();
    renderMessages();
    renderComposerTargets();
    renderHero();
  } catch (e) {
    toast(e.message, 'err');
  }
}

function renderStageHeader() {
  const chat = S.chat;
  const avatars = $('stage-avatars');
  avatars.innerHTML = '';
  const members = (chat?.agent_ids || []).map(agentOf).filter(Boolean);
  for (const a of members.slice(0, 4)) {
    const box = el('div', 'gem-bot-avatar');
    box.appendChild(renderBotAvatar(a.avatar || {}, 26));
    avatars.appendChild(box);
  }

  $('stage-title').textContent = chat?.title || (members[0]?.name ?? 'Gemeni-bot');
  const modeLabel = chat?.kind === 'group' ? 'Груповий чат' : 'Особистий чат';
  $('stage-sub').textContent = members.length
    ? `${modeLabel} · ${members.map((m) => m.name).join(', ')}`
    : modeLabel;

  const gm = $('group-mode-btn');
  if (chat?.kind === 'group') {
    gm.classList.remove('hidden');
    gm.textContent = chat.reply_mode === 'lead' ? 'Режим: ведучий' : 'Режим: усі відповідають';
  } else {
    gm.classList.add('hidden');
  }

  const regen = $('regen-last-btn');
  regen.classList.toggle('hidden', !(S.messages || []).some((m) => m.role === 'agent'));
}

function renderComposerTargets() {
  const box = $('composer-targets');
  box.innerHTML = '';
  if (S.chat?.kind !== 'group') {
    box.classList.add('hidden');
    return;
  }
  const members = (S.chat.agent_ids || []).map(agentOf).filter(Boolean);
  for (const a of members) {
    const pill = el('button', 'target-pill' + (S.targets.has(a.id) ? ' is-active' : ''), esc(a.name));
    pill.type = 'button';
    pill.addEventListener('click', () => {
      if (S.targets.has(a.id)) S.targets.delete(a.id);
      else S.targets.add(a.id);
      renderComposerTargets();
    });
    box.appendChild(pill);
  }
  box.classList.remove('hidden');
}

// ---------------------------------------------------------------------------
// Messages rendering
// ---------------------------------------------------------------------------

function renderHero() {
  const hero = $('empty-hero');
  const chat = S.chat;
  const members = (chat?.agent_ids || []).map(agentOf).filter(Boolean);
  const first = members[0];
  if (!chat || S.messages.length > 0) {
    hero.classList.add('hidden');
    return;
  }
  hero.classList.remove('hidden');
  const figs = $('hero-figurines');
  figs.innerHTML = '';
  for (const a of members.slice(0, 3)) {
    const box = el('div', 'gem-bot-avatar');
    box.appendChild(renderBotAvatar(a.avatar || {}, 64));
    figs.appendChild(box);
  }
  $('hero-name').textContent = chat.title || first?.name || 'Gemeni-bot';
  $('hero-role').textContent = first?.role || 'Автономна ІІ-команда 24/7';

  const grid = $('suggestion-grid');
  grid.innerHTML = '';
  const suggestions = first?.suggestions?.length
    ? first.suggestions
    : [
        'Сплануй мій день і виділи 3 головні задачі',
        'Знайди 5 свіжих вакансій під мій стек',
        'Перевір статус проєкту і склади короткий звіт',
        'Що сьогодні важливе в крипті? Дай 5 пунктів',
      ];
  for (const s of suggestions) {
    const chip = el('button', 'suggestion-chip', esc(s));
    chip.type = 'button';
    chip.addEventListener('click', () => {
      $('composer-input').value = s;
      autosizeTextarea();
      $('composer-input').focus();
    });
    grid.appendChild(chip);
  }
  attachEyeTracking();
}

function renderMessages() {
  const feed = $('messages-feed');
  feed.innerHTML = '';
  for (const m of S.messages) feed.appendChild(renderMessage(m));
  renderHero();
  scrollBottom();
  const regen = $('regen-last-btn');
  regen?.classList.toggle('hidden', !S.messages.some((m) => m.role === 'agent'));
}

function renderMessage(m) {
  const card = el('div', `msg-card role-${m.role || 'agent'}`);
  card.dataset.messageId = m.id;

  if (m.role === 'user') {
    const bubble = el('div', 'user-bubble');
    if (m.attachments?.length) bubble.appendChild(mediaStrip(m.attachments));
    if (m.text) bubble.appendChild(el('div', 'md-content', renderMarkdown(m.text)));
    card.appendChild(bubble);
    card.appendChild(el('div', 'msg-footer', `<span class="msg-usage">${fmtTime(m.created_at)}</span>`));
    card.addEventListener('dblclick', () => editMessagePrompt(m));
    return card;
  }

  if (m.role === 'task') {
    card.appendChild(
      el('div', 'task-trigger-pill', `⏰ ${esc(m.meta?.task_title || 'Задача')} · ${esc(m.text?.slice(0, 120) || '')}`)
    );
    return card;
  }

  const agent = m.agent_id ? agentOf(m.agent_id) : null;
  const main = el('div', 'agent-msg-main');
  const av = el('div', 'gem-bot-avatar');
  av.appendChild(renderBotAvatar(agent?.avatar || {}, 32));
  main.appendChild(av);

  const bubble = el('div', 'agent-msg-body');
  const head = el('div', 'agent-msg-head');
  head.appendChild(el('span', 'agent-msg-name', esc(agent?.name || 'Агент')));
  head.appendChild(el('span', 'agent-msg-handle', `@${esc(agent?.handle || 'bot')}`));
  if (m.model) head.appendChild(el('span', 'agent-msg-role-badge', esc(shortModel(m.model))));
  bubble.appendChild(head);

  if (m.thoughts) bubble.appendChild(thoughtPanel(m.thoughts, m.thoughts.length < 400));
  if (m.tools?.length) bubble.appendChild(toolList(m.tools));
  if (m.attachments?.length) bubble.appendChild(mediaStrip(m.attachments));
  if (m.text) bubble.appendChild(el('div', 'md-content', renderMarkdown(m.text)));
  if (m.status === 'error') bubble.appendChild(el('div', 'md-content', `<p>⚠ ${esc(m.meta?.error || 'Помилка')}</p>`));

  main.appendChild(bubble);
  card.appendChild(main);

  const footer = el('div', 'msg-footer');
  const usage = m.usage?.prompt || m.usage?.output
    ? `${m.usage.prompt + m.usage.output + m.usage.thoughts} ток.`
    : '';
  footer.innerHTML = `<span class="msg-usage">${fmtTime(m.created_at)}${usage ? ' · ' + usage : ''}${
    m.duration_ms ? ' · ' + (m.duration_ms / 1000).toFixed(1) + 'с' : ''
  }</span>`;
  const acts = el('div', 'msg-act');
  const copy = el('button', 'msg-act-btn', 'Копіювати');
  copy.type = 'button';
  copy.addEventListener('click', () => navigator.clipboard?.writeText(m.text || ''));
  acts.appendChild(copy);
  footer.appendChild(acts);
  card.appendChild(footer);
  return card;
}

function shortModel(model) {
  return String(model).replace(/^gemini-/, '').replace(/-preview$/, '');
}

function thoughtPanel(text, collapsed) {
  const panel = el('div', 'thought-panel' + (collapsed ? '' : ' is-open'));
  const head = el('div', 'thought-head');
  head.appendChild(el('span', 'thought-dot'));
  head.appendChild(el('span', null, 'Міркування'));
  const body = el('div', 'thought-body md-content', renderMarkdown(text));
  head.addEventListener('click', () => panel.classList.toggle('is-open'));
  panel.appendChild(head);
  panel.appendChild(body);
  return panel;
}

function toolList(tools) {
  const list = el('div', 'tool-list');
  for (const t of tools) {
    const chip = el('div', 'tool-chip' + (t.ok ? '' : ' is-err'));
    chip.innerHTML = `<span class="tool-check">${t.ok ? '✓' : '✕'}</span> <code>${esc(t.name)}</code> <span>${esc(
      (t.summary || '').slice(0, 80)
    )}</span>`;
    list.appendChild(chip);
  }
  return list;
}

function mediaStrip(attachments) {
  const strip = el('div', 'msg-media-strip');
  for (const a of attachments) {
    if ((a.mime || '').startsWith('image/')) {
      const img = el('img', 'msg-media-img');
      img.src = `/api/media/${a.id}`;
      img.alt = a.name || '';
      img.loading = 'lazy';
      strip.appendChild(img);
    } else {
      const f = el('a', 'msg-media-file', `📄 ${esc(a.name)}`);
      f.href = `/api/media/${a.id}`;
      f.target = '_blank';
      strip.appendChild(f);
    }
  }
  return strip;
}

async function editMessagePrompt(m) {
  const next = prompt('Редагувати повідомлення:', m.text || '');
  if (next == null || next.trim() === '' || next === m.text) return;
  try {
    await apiJson(`/api/messages/${m.id}`, { method: 'PATCH', body: { text: next } });
    m.text = next;
    renderMessages();
  } catch (e) {
    toast(e.message, 'err');
  }
}

function renderEmptyStage() {
  $('messages-feed').innerHTML = '';
  S.messages = [];
  S.chat = null;
  $('stage-title').textContent = 'Gemeni-bot';
  $('stage-sub').textContent = 'Створи бота або чат, щоб почати';
  $('empty-hero').classList.remove('hidden');
  $('hero-name').textContent = 'Gemeni-bot';
  $('hero-role').textContent = 'Автономна ІІ-команда 24/7';
  const grid = $('suggestion-grid');
  grid.innerHTML = '';
  const chip = el('button', 'suggestion-chip', '+ Створити бота');
  chip.type = 'button';
  chip.addEventListener('click', () => openBotEditor(null));
  grid.appendChild(chip);
}

// ---------------------------------------------------------------------------
// Live streaming
// ---------------------------------------------------------------------------

function ensureStreamCard(agentId, agentName) {
  if (S.stream && S.stream.agentId === agentId) return S.stream;
  const agent = agentOf(agentId);
  const card = el('div', 'msg-card role-agent is-working');
  const main = el('div', 'agent-msg-main');
  const av = el('div', 'gem-bot-avatar');
  av.appendChild(renderBotAvatar(agent?.avatar || {}, 32));
  main.appendChild(av);

  const bubble = el('div', 'agent-msg-body');
  const head = el('div', 'agent-msg-head');
  head.appendChild(el('span', 'agent-msg-name', esc(agentName || agent?.name || 'Агент')));
  head.appendChild(el('span', 'agent-msg-handle', `@${esc(agent?.handle || 'bot')}`));
  bubble.appendChild(head);

  const thought = thoughtPanel('', false);
  thought.style.display = 'none';
  bubble.appendChild(thought);

  const tools = el('div', 'tool-list');
  tools.style.display = 'none';
  bubble.appendChild(tools);

  const body = el('div', 'md-content', '');
  bubble.appendChild(body);

  main.appendChild(bubble);
  card.appendChild(main);
  $('messages-feed').appendChild(card);
  scrollBottom();

  S.stream = { agentId, card, body, thought, tools, text: '', thoughtText: '', toolsArr: [] };
  return S.stream;
}

function handleEvent(ev) {
  switch (ev.type) {
    case 'user_message':
      if (ev.chat_id === S.chatId && ev.message) {
        const exists = S.messages.some((m) => m.id === ev.message.id);
        if (!exists) {
          S.messages.push(ev.message);
          $('messages-feed').appendChild(renderMessage(ev.message));
          renderHero();
          scrollBottom();
        }
      }
      break;

    case 'run_start': {
      if (ev.chat_id !== S.chatId) return;
      setBusy(true);
      ensureStreamCard(ev.agent_id, ev.agent_name);
      break;
    }

    case 'thought': {
      if (ev.chat_id !== S.chatId) return;
      const st = ensureStreamCard(ev.agent_id);
      st.thoughtText += ev.delta || '';
      st.thought.style.display = '';
      st.thought.querySelector('.thought-body').innerHTML = renderMarkdown(st.thoughtText);
      break;
    }

    case 'delta': {
      if (ev.chat_id !== S.chatId) return;
      const st = ensureStreamCard(ev.agent_id);
      st.text += ev.delta || '';
      st.body.innerHTML = renderMarkdown(st.text) + '<span class="live-caret">▍</span>';
      scrollBottom();
      break;
    }

    case 'tool_start': {
      if (ev.chat_id !== S.chatId) return;
      const st = ensureStreamCard(ev.agent_id);
      st.tools.style.display = '';
      st.tools.appendChild(
        el('div', 'tool-chip', `<span class="tool-check">…</span> <code>${esc(ev.name)}</code>`)
      );
      break;
    }

    case 'tool_done': {
      if (ev.chat_id !== S.chatId) return;
      const st = ensureStreamCard(ev.agent_id);
      const chips = st.tools.querySelectorAll('.tool-chip');
      const last = chips[chips.length - 1];
      if (last) {
        last.className = 'tool-chip' + (ev.ok ? '' : ' is-err');
        last.innerHTML = `<span class="tool-check">${ev.ok ? '✓' : '✕'}</span> <code>${esc(
          ev.name
        )}</code> <span>${esc((ev.summary || '').slice(0, 80))}</span>`;
      }
      break;
    }

    case 'run_done': {
      if (ev.chat_id !== S.chatId) return;
      finalizeRun(ev.message);
      break;
    }

    case 'run_error': {
      if (ev.chat_id !== S.chatId) {
        toast(`Помилка агента: ${ev.error}`, 'err');
        break;
      }
      finalizeRun(null, ev.error);
      break;
    }

    case 'batch_complete': {
      if (ev.chat_id !== S.chatId) return;
      setBusy(false);
      S.stream = null;
      refreshMetrics(ev.usage);
      break;
    }

    case 'task_notification': {
      toast(`⏰ ${ev.task?.title || 'Задача'}: ${(ev.preview || '').slice(0, 90)}`, 'info', 6000);
      refreshTasks();
      break;
    }
    default:
      break;
  }
}

function finalizeRun(message, error) {
  const st = S.stream;
  if (message) {
    if (!S.messages.some((m) => m.id === message.id)) S.messages.push(message);
    if (st) {
      const fresh = renderMessage(message);
      st.card.replaceWith(fresh);
    }
  } else if (st) {
    st.body.innerHTML = `<p>⚠ ${esc(error || 'Помилка')}</p>`;
    st.card.classList.remove('is-working');
  }
  S.stream = null;
  attachEyeTracking();
}

function setBusy(v) {
  S.busy = v;
  updateSendButton();
  document.querySelectorAll('.bot-card').forEach((c) => c.classList.toggle('is-working', v));
}

async function refreshMetrics(usage) {
  try {
    const m = await apiJson('/api/metrics');
    S.metrics = m;
    renderDock();
  } catch (_) {
    if (usage) {
      const total = (usage.prompt || 0) + (usage.output || 0) + (usage.thoughts || 0);
      const prev = Number(S.metrics?.total_tokens || 0);
      S.metrics = { ...(S.metrics || {}), total_tokens: prev + total };
      renderDock();
    }
  }
}

function startEvents() {
  if (S.eventsAbort) return;
  const ctrl = new AbortController();
  S.eventsAbort = ctrl;
  (async () => {
    while (!ctrl.signal.aborted) {
      try {
        const res = await fetch('/api/events', {
          headers: { 'X-Session-Token': getToken() },
          signal: ctrl.signal,
        });
        if (!res.ok || !res.body) throw new Error('events failed');
        const reader = res.body.getReader();
        const dec = new TextDecoder();
        let buf = '';
        while (true) {
          const { value, done } = await reader.read();
          if (done) break;
          buf += dec.decode(value, { stream: true });
          let i;
          while ((i = buf.indexOf('\n\n')) >= 0) {
            const frame = buf.slice(0, i);
            buf = buf.slice(i + 2);
            for (const line of frame.split('\n')) {
              if (!line.startsWith('data:')) continue;
              try {
                const ev = JSON.parse(line.slice(5).trim());
                if (ev.type === 'task_notification') handleEvent(ev);
                if (ev.type === 'batch_complete' && ev.chat_id !== S.chatId) refreshMetrics();
              } catch (_) {}
            }
          }
        }
      } catch (e) {
        if (ctrl.signal.aborted) break;
      }
      await new Promise((r) => setTimeout(r, 2500));
    }
  })();
}

// ---------------------------------------------------------------------------
// Composer: send / stop / regenerate / attachments
// ---------------------------------------------------------------------------

async function send() {
  if (!S.chatId) {
    if (!S.agents.length) return openBotEditor(null);
    await createDirectChat(S.agents[0].id);
  }
  const input = $('composer-input');
  const text = input.value.trim();
  if (!text && !S.media.length) return;

  const mediaIds = S.media.map((m) => m.id);
  input.value = '';
  S.media = [];
  renderPendingMedia();
  autosizeTextarea();

  S.abort = new AbortController();
  setBusy(true);
  try {
    await streamPostSse(
      `/api/chats/${S.chatId}/send`,
      {
        text,
        media_ids: mediaIds,
        mode: S.mode,
        target_agent_ids: [...S.targets],
      },
      S.abort.signal,
      handleEvent
    );
  } catch (e) {
    if (e.name !== 'AbortError') toast(e.message || 'Помилка надсилання', 'err');
  } finally {
    setBusy(false);
    S.abort = null;
  }
}

async function stop() {
  if (!S.chatId) return;
  try {
    await apiJson(`/api/chats/${S.chatId}/stop`, { method: 'POST' });
  } catch (_) {}
  if (S.abort) {
    try { S.abort.abort(); } catch (_) {}
    S.abort = null;
  }
  setBusy(false);
  S.stream = null;
  toast('Зупинено', 'info', 1500);
}

async function regenerate() {
  if (!S.chatId) return;
  S.abort = new AbortController();
  setBusy(true);
  try {
    await streamPostSse(
      `/api/chats/${S.chatId}/regenerate`,
      { mode: S.mode, target_agent_ids: [...S.targets] },
      S.abort.signal,
      handleEvent
    );
  } catch (e) {
    if (e.name !== 'AbortError') toast(e.message, 'err');
  } finally {
    setBusy(false);
    S.abort = null;
  }
}

async function attachFiles(files) {
  for (const file of files) {
    try {
      const res = await uploadFile(file, S.chatId);
      S.media.push(res);
    } catch (e) {
      toast(`Не вдалося завантажити ${file.name}: ${e.message}`, 'err');
    }
  }
  renderPendingMedia();
  updateSendButton();
}

function renderPendingMedia() {
  const box = $('pending-media');
  box.innerHTML = '';
  if (!S.media.length) {
    box.classList.add('hidden');
    return;
  }
  S.media.forEach((m, i) => {
    const item = el('div', 'pending-item');
    item.innerHTML = `<span>${esc(m.name || m.id)}</span>`;
    const x = el('button', 'icon-btn', '✕');
    x.type = 'button';
    x.addEventListener('click', () => {
      S.media.splice(i, 1);
      renderPendingMedia();
      updateSendButton();
    });
    item.appendChild(x);
    box.appendChild(item);
  });
  box.classList.remove('hidden');
}

// ---------------------------------------------------------------------------
// In-chat search
// ---------------------------------------------------------------------------

function toggleSearch() {
  const bar = $('chat-search-bar');
  if (!bar.classList.contains('hidden')) return closeSearch();
  if (!S.chatId) return;
  bar.classList.remove('hidden');
  $('chat-search-input').focus();
}

function closeSearch() {
  $('chat-search-bar')?.classList.add('hidden');
  S.search = { on: false, q: '', hits: [], idx: -1 };
  document.querySelectorAll('.msg-card.search-hit, .msg-card.search-current').forEach((n) => {
    n.classList.remove('search-hit', 'search-current');
  });
}

function runSearch(q) {
  S.search.q = q;
  const cards = [...document.querySelectorAll('.msg-card')];
  cards.forEach((c) => c.classList.remove('search-hit', 'search-current'));
  if (!q.trim()) {
    S.search.hits = [];
    S.search.idx = -1;
    $('chat-search-count').textContent = '0 / 0';
    renderMessages();
    return;
  }
  S.search.hits = cards.filter((c) => c.textContent.toLowerCase().includes(q.toLowerCase()));
  S.search.idx = S.search.hits.length ? 0 : -1;
  S.search.hits.forEach((c) => c.classList.add('search-hit'));
  focusSearchHit();
}

function focusSearchHit() {
  document.querySelectorAll('.msg-card.search-current').forEach((n) => n.classList.remove('search-current'));
  const cur = S.search.hits[S.search.idx];
  if (cur) {
    cur.classList.add('search-current');
    cur.scrollIntoView({ block: 'center', behavior: 'smooth' });
  }
  $('chat-search-count').textContent = `${S.search.hits.length ? S.search.idx + 1 : 0} / ${S.search.hits.length}`;
}

function stepSearch(dir) {
  if (!S.search.hits.length) return;
  S.search.idx = (S.search.idx + dir + S.search.hits.length) % S.search.hits.length;
  focusSearchHit();
}

// ---------------------------------------------------------------------------
// Modal infrastructure
// ---------------------------------------------------------------------------

function openModal(title, contentNode, actions = []) {
  $('modal-title').textContent = title;
  const box = $('modal-content');
  box.innerHTML = '';
  box.appendChild(contentNode);
  const acts = $('modal-actions');
  acts.innerHTML = '';
  for (const a of actions) {
    const btn = el('button', a.cls || 'btn-ghost', esc(a.label));
    btn.type = 'button';
    btn.addEventListener('click', a.onClick);
    acts.appendChild(btn);
  }
  $('modal-root').classList.remove('hidden');
}

function closeModal() {
  $('modal-root')?.classList.add('hidden');
}

// ---------------------------------------------------------------------------
// Bot studio
// ---------------------------------------------------------------------------

function openBotEditor(agent) {
  const isNew = !agent;
  const a = agent || {
    name: '',
    role: '',
    instructions: '',
    avatar: { palette: 'gemini', shape: 'orb', eyes: 'spark', aura: 'rings' },
    mode: 'fast',
    tools: [],
    suggestions: [],
    temperature: 0.7,
  };

  const wrap = el('div');
  const preview = el('div', 'bot-studio-hero');
  const avBox = el('div', 'gem-bot-avatar');
  const renderPreview = () => {
    avBox.innerHTML = '';
    avBox.appendChild(renderBotAvatar(draft.avatar, 92));
    attachEyeTracking();
  };

  const draft = {
    name: a.name || '',
    role: a.role || '',
    instructions: a.instructions || '',
    avatar: { ...(a.avatar || {}) },
    mode: a.mode || 'fast',
    temperature: a.temperature ?? 0.7,
    tools: [...(a.tools || [])],
    suggestions: [...(a.suggestions || [])],
  };
  preview.appendChild(avBox);
  wrap.appendChild(preview);
  renderPreview();

  const grid = el('div', 'form-grid');
  const field = (label, input) => {
    const f = el('label', 'field');
    f.appendChild(el('span', null, esc(label)));
    f.appendChild(input);
    return f;
  };

  const nameInput = el('input');
  nameInput.value = draft.name;
  nameInput.placeholder = 'Наприклад: Атлас';
  nameInput.addEventListener('input', () => { draft.name = nameInput.value; });
  grid.appendChild(field('Імʼя бота', nameInput));

  const roleInput = el('input');
  roleInput.value = draft.role;
  roleInput.placeholder = 'Хто він: ресерчер, інженер, аналітик…';
  roleInput.addEventListener('input', () => { draft.role = roleInput.value; });
  grid.appendChild(field('Роль', roleInput));

  const modeSelect = el('select');
  for (const m of S.modes.length ? S.modes : [{ id: 'fast', label: 'Fast' }]) {
    const o = el('option', null, esc(m.label || m.id));
    o.value = m.id;
    modeSelect.appendChild(o);
  }
  modeSelect.value = draft.mode;
  modeSelect.addEventListener('change', () => { draft.mode = modeSelect.value; });
  grid.appendChild(field('Режим за замовчуванням', modeSelect));

  const tempInput = el('input');
  tempInput.type = 'range';
  tempInput.min = '0';
  tempInput.max = '1.5';
  tempInput.step = '0.1';
  tempInput.value = String(draft.temperature);
  tempInput.addEventListener('input', () => { draft.temperature = Number(tempInput.value); });
  grid.appendChild(field(`Температура: ${draft.temperature}`, tempInput));

  const instr = el('textarea');
  instr.rows = 6;
  instr.value = draft.instructions;
  instr.placeholder = 'Інструкції: як поводитись, що робити, чого не робити…';
  instr.addEventListener('input', () => { draft.instructions = instr.value; });
  wrap.appendChild(grid);
  wrap.appendChild(field('Інструкції', instr));

  // Avatar designer
  const swatches = el('div', 'studio-swatches');
  const pick = (group, key, value, current, onChange) => {
    const pill = el('button', 'swatch-pill' + (current === value ? ' is-active' : ''), esc(key));
    pill.type = 'button';
    pill.addEventListener('click', () => {
      draft.avatar[group] = value;
      [...swatches.querySelectorAll('.swatch-pill')].forEach((p) => p.classList.remove('is-active'));
      pill.classList.add('is-active');
      renderPreview();
      onChange?.();
    });
    return pill;
  };
  const avatarGrid = el('div', 'tools-checklist');
  const addRow = (title, options, group) => {
    const row = el('div');
    row.appendChild(el('div', 'list-row-meta', esc(title)));
    const pills = el('div', 'studio-swatches');
    for (const [value, label] of Object.entries(options)) {
      const current = draft.avatar[group] || Object.keys(options)[0];
      pills.appendChild(pick(group, label, value, current));
    }
    row.appendChild(pills);
    avatarGrid.appendChild(row);
  };
  addRow('Палітра', PALETTES, 'palette');
  addRow('Форма', SHAPES, 'shape');
  addRow('Очі', EYES, 'eyes');
  addRow('Аура', AURAS, 'aura');
  wrap.appendChild(avatarGrid);

  // Tools
  const toolsCatalog = S.boot?.tools_catalog || [];
  if (toolsCatalog.length) {
    const toolsBox = el('div', 'tools-checklist');
    toolsBox.appendChild(el('div', 'list-row-meta', 'Інструменти агента'));
    for (const t of toolsCatalog) {
      const id = t.name || t.id;
      const row = el('label', 'tool-row');
      const cb = el('input');
      cb.type = 'checkbox';
      cb.checked = draft.tools.includes(id);
      cb.addEventListener('change', () => {
        if (cb.checked) draft.tools.push(id);
        else draft.tools = draft.tools.filter((x) => x !== id);
      });
      row.appendChild(cb);
      row.appendChild(el('span', null, `${esc(id)} — ${esc(t.description || '')}`));
      toolsBox.appendChild(row);
    }
    wrap.appendChild(toolsBox);
  }

  const save = async () => {
    if (!draft.name.trim()) return toast('Вкажи імʼя бота', 'err');
    try {
      const payload = {
        name: draft.name.trim(),
        role: draft.role.trim(),
        instructions: draft.instructions,
        avatar: draft.avatar,
        mode: draft.mode,
        temperature: draft.temperature,
        tools: draft.tools,
        suggestions: draft.suggestions,
      };
      const saved = isNew
        ? await apiJson('/api/agents', { method: 'POST', body: payload })
        : await apiJson(`/api/agents/${agent.id}`, { method: 'PATCH', body: payload });

      const i = S.agents.findIndex((x) => x.id === saved.id);
      if (i >= 0) S.agents[i] = saved;
      else S.agents.push(saved);
      renderBots();
      closeModal();
      toast(isNew ? 'Бота створено' : 'Збережено');
      if (isNew) await createDirectChat(saved.id);
    } catch (e) {
      toast(e.message, 'err');
    }
  };

  const actions = [
    { label: 'Скасувати', cls: 'btn-ghost', onClick: closeModal },
    { label: isNew ? 'Створити' : 'Зберегти', cls: 'btn-white', onClick: save },
  ];
  if (!isNew) {
    actions.unshift({
      label: 'Видалити',
      cls: 'btn-red',
      onClick: async () => {
        if (!confirm(`Видалити бота «${agent.name}»?`)) return;
        try {
          await apiJson(`/api/agents/${agent.id}`, { method: 'DELETE' });
          S.agents = S.agents.filter((x) => x.id !== agent.id);
          S.chats = S.chats.filter((c) => !(c.agent_ids || []).includes(agent.id));
          renderBots();
          renderChats();
          closeModal();
        } catch (e) {
          toast(e.message, 'err');
        }
      },
    });
  }
  openModal(isNew ? 'Новий бот' : `Бот: ${agent.name}`, wrap, actions);
}

// ---------------------------------------------------------------------------
// Group chat
// ---------------------------------------------------------------------------

function openGroupCreator() {
  const wrap = el('div');
  const field = (label, node) => {
    const f = el('label', 'field');
    f.appendChild(el('span', null, esc(label)));
    f.appendChild(node);
    return f;
  };
  const title = el('input');
  title.placeholder = 'Назва групи (напр. «Ранковий синк»)';
  wrap.appendChild(field('Назва', title));

  const mode = el('select');
  mode.innerHTML = '<option value="all">Усі відповідають</option><option value="lead">Ведучий + делегування</option>';
  wrap.appendChild(field('Режим відповіді', mode));

  const box = el('div', 'tools-checklist');
  box.appendChild(el('div', 'list-row-meta', 'Учасники'));
  const chosen = new Set(S.agents.slice(0, 2).map((a) => a.id));
  for (const a of S.agents) {
    const row = el('label', 'tool-row');
    const cb = el('input');
    cb.type = 'checkbox';
    cb.checked = chosen.has(a.id);
    cb.addEventListener('change', () => {
      if (cb.checked) chosen.add(a.id);
      else chosen.delete(a.id);
    });
    row.appendChild(cb);
    row.appendChild(el('span', null, `${esc(a.name)} — ${esc(a.role || 'бот')}`));
    box.appendChild(row);
  }
  wrap.appendChild(box);

  const create = async () => {
    if (chosen.size < 2) return toast('Обери мінімум 2 ботів', 'err');
    try {
      const chat = await apiJson('/api/chats', {
        method: 'POST',
        body: {
          kind: 'group',
          title: title.value.trim() || 'Група',
          reply_mode: mode.value,
          agent_ids: [...chosen],
        },
      });
      S.chats.unshift(chat);
      renderChats();
      closeModal();
      await openChat(chat.id);
    } catch (e) {
      toast(e.message, 'err');
    }
  };

  openModal('Нова група', wrap, [
    { label: 'Скасувати', cls: 'btn-ghost', onClick: closeModal },
    { label: 'Створити', cls: 'btn-white', onClick: create },
  ]);
}

// ---------------------------------------------------------------------------
// Tasks panel
// ---------------------------------------------------------------------------

async function refreshTasks() {
  try {
    S.tasks = await apiJson('/api/tasks');
  } catch (_) {}
}

async function openTasks() {
  await refreshTasks();
  const wrap = el('div');
  const add = el('button', 'btn-white', '+ Нова задача');
  add.type = 'button';
  add.style.marginBottom = '12px';
  add.addEventListener('click', () => openTaskEditor(null));
  wrap.appendChild(add);

  if (!S.tasks.length) wrap.appendChild(el('div', 'list-row-meta', 'Задач ще немає.'));

  for (const t of S.tasks) {
    const card = el('div', 'list-row-card');
    const head = el('div');
    head.innerHTML = `<strong>${esc(t.title)}</strong> <span class="list-row-meta">${esc(t.kind)}: ${esc(
      t.expr
    )}</span>`;
    card.appendChild(head);

    const meta = el('div', 'list-row-meta');
    const agent = agentOf(t.agent_id);
    meta.textContent = `${agent?.name || 'агент'} · запусків: ${t.run_count} · ${
      t.enabled ? 'увімкнено' : 'вимкнено'
    }${t.next_run ? ' · наступний: ' + fmtTime(t.next_run) : ''}${
      t.last_status ? ' · статус: ' + t.last_status : ''
    }`;
    card.appendChild(meta);
    if (t.last_error) card.appendChild(el('div', 'list-row-meta is-err', esc(t.last_error)));

    const row = el('div', 'modal-actions-inline');
    const runBtn = el('button', 'btn-ghost', '▶ Запустити');
    runBtn.type = 'button';
    runBtn.addEventListener('click', async () => {
      try {
        await apiJson(`/api/tasks/${t.id}/run`, { method: 'POST' });
        toast('Задачу поставлено в чергу');
      } catch (e) {
        toast(e.message, 'err');
      }
    });
    const toggle = el('button', 'btn-ghost', t.enabled ? '⏸ Вимкнути' : '⏵ Увімкнути');
    toggle.type = 'button';
    toggle.addEventListener('click', async () => {
      try {
        await apiJson(`/api/tasks/${t.id}`, {
          method: 'PUT',
          body: { ...t, enabled: !t.enabled },
        });
        openTasks();
      } catch (e) {
        toast(e.message, 'err');
      }
    });
    const del = el('button', 'btn-red', '✕');
    del.type = 'button';
    del.addEventListener('click', async () => {
      if (!confirm('Видалити задачу?')) return;
      try {
        await apiJson(`/api/tasks/${t.id}`, { method: 'DELETE' });
        openTasks();
      } catch (e) {
        toast(e.message, 'err');
      }
    });
    row.appendChild(runBtn);
    row.appendChild(toggle);
    row.appendChild(del);
    card.appendChild(row);
    wrap.appendChild(card);
  }

  openModal('Задачі за розкладом', wrap, [{ label: 'Закрити', cls: 'btn-ghost', onClick: closeModal }]);
}

function openTaskEditor() {
  const wrap = el('div');
  const field = (label, node) => {
    const f = el('label', 'field');
    f.appendChild(el('span', null, esc(label)));
    f.appendChild(node);
    return f;
  };

  const title = el('input');
  title.placeholder = 'Утренняя сводка';
  wrap.appendChild(field('Назва', title));

  const promptTa = el('textarea');
  promptTa.rows = 5;
  promptTa.placeholder = 'Що саме зробити. Промпт має бути самодостатнім.';
  wrap.appendChild(field('Завдання для агента', promptTa));

  const agentSel = el('select');
  for (const a of S.agents) {
    const o = el('option', null, esc(a.name));
    o.value = a.id;
    agentSel.appendChild(o);
  }
  wrap.appendChild(field('Хто виконує', agentSel));

  const kind = el('select');
  kind.innerHTML =
    '<option value="cron">cron (0 9 * * 1-5)</option><option value="interval">інтервал (секунди)</option><option value="once">один раз (RFC3339)</option>';
  wrap.appendChild(field('Тип розкладу', kind));

  const expr = el('input');
  expr.placeholder = '0 9 * * 1-5';
  wrap.appendChild(field('Розклад', expr));

  const create = async () => {
    if (!title.value.trim() || !promptTa.value.trim()) return toast('Заповни назву і завдання', 'err');
    try {
      await apiJson('/api/tasks', {
        method: 'POST',
        body: {
          agent_id: agentSel.value,
          chat_id: S.chatId,
          title: title.value.trim(),
          prompt: promptTa.value.trim(),
          kind: kind.value,
          expr: expr.value.trim(),
          enabled: true,
        },
      });
      closeModal();
      await openTasks();
    } catch (e) {
      toast(e.message, 'err');
    }
  };

  openModal('Нова задача', wrap, [
    { label: 'Скасувати', cls: 'btn-ghost', onClick: () => openTasks() },
    { label: 'Створити', cls: 'btn-white', onClick: create },
  ]);
}

// ---------------------------------------------------------------------------
// Sandbox & metrics
// ---------------------------------------------------------------------------

async function openSandbox(path = '') {
  let data;
  try {
    data = await apiJson(`/api/sandbox/files?path=${encodeURIComponent(path)}`);
  } catch (e) {
    return toast(e.message, 'err');
  }
  const wrap = el('div', 'sandbox-split');
  const tree = el('div', 'sandbox-tree');
  const editor = el('pre', 'sandbox-editor');
  editor.textContent = data.snippet || 'Обери файл ліворуч';

  for (const entry of data.entries || []) {
    const row = el('div', 'sbx-entry' + (entry.is_dir ? ' is-dir' : ''), esc(entry.name));
    row.addEventListener('click', () => {
      if (entry.is_dir) openSandbox(entry.path);
      else editor.textContent = entry.preview || '(порожньо)';
    });
    tree.appendChild(row);
  }
  if (path) {
    const back = el('div', 'sbx-entry', '.. назад');
    back.addEventListener('click', () => openSandbox(path.split('/').slice(0, -1).join('/')));
    tree.prepend(back);
  }
  wrap.appendChild(tree);
  wrap.appendChild(editor);
  openModal('Робоча среда (sandbox)', wrap, [{ label: 'Закрити', cls: 'btn-ghost', onClick: closeModal }]);
}

async function openMetrics() {
  let m;
  try {
    m = await apiJson('/api/metrics');
  } catch (e) {
    return toast(e.message, 'err');
  }
  const wrap = el('div', 'kpi-grid');
  for (const [k, v] of Object.entries(m || {})) {
    const box = el('div', 'kpi-box');
    box.appendChild(el('div', 'kpi-val', esc(typeof v === 'object' ? JSON.stringify(v) : String(v))));
    box.appendChild(el('div', 'kpi-lbl', esc(k)));
    wrap.appendChild(box);
  }
  openModal('Метрики', wrap, [{ label: 'Закрити', cls: 'btn-ghost', onClick: closeModal }]);
}

async function openSettings() {
  const wrap = el('div');
  const b = S.boot || {};
  const rows = [
    ['Версія', b.version],
    ['Build', b.build_id],
    ['Сховище', `${b.storage_mode || '?'} · ${b.data_dir || ''}`],
    ['Таймзона', b.timezone],
    ['API-ключ Gemini', b.api_key_configured ? 'налаштовано' : 'НЕ налаштовано'],
    ['Браузер (CDP)', b.browser_cdp_configured ? 'доступний' : 'вимкнено'],
    ['Дозволені shell-команди', (b.shell_allowlist || []).join(', ') || 'немає'],
  ];
  for (const [k, v] of rows) {
    const row = el('div', 'list-row-card');
    row.innerHTML = `<strong>${esc(k)}</strong><div class="list-row-meta">${esc(String(v ?? '—'))}</div>`;
    wrap.appendChild(row);
  }
  openModal('Налаштування', wrap, [{ label: 'Закрити', cls: 'btn-ghost', onClick: closeModal }]);
}

// ---------------------------------------------------------------------------
// Voice input
// ---------------------------------------------------------------------------

function setupVoice() {
  const SR = window.SpeechRecognition || window.webkitSpeechRecognition;
  const btn = $('voice-input-btn');
  if (!SR || !btn) return;
  btn.classList.remove('hidden');
  const rec = new SR();
  rec.lang = 'uk-UA';
  rec.interimResults = true;
  let base = '';
  let active = false;

  btn.addEventListener('click', () => {
    if (active) return rec.stop();
    base = $('composer-input').value;
    try {
      rec.start();
      active = true;
      btn.classList.add('is-rec');
    } catch (_) {}
  });
  rec.onresult = (e) => {
    let text = '';
    for (let i = e.resultIndex; i < e.results.length; i++) text += e.results[i][0].transcript;
    $('composer-input').value = (base ? base + ' ' : '') + text;
    autosizeTextarea();
  };
  rec.onend = () => {
    active = false;
    btn.classList.remove('is-rec');
  };
  rec.onerror = () => {
    active = false;
    btn.classList.remove('is-rec');
  };
}

// ---------------------------------------------------------------------------
// Wiring
// ---------------------------------------------------------------------------

function renderModes() {
  document.querySelectorAll('.mode-seg').forEach((btn) => {
    btn.classList.toggle('is-active', btn.dataset.mode === S.mode);
  });
}

function wire() {
  $('pin-form')?.addEventListener('submit', (e) => {
    e.preventDefault();
    doLogin($('pin-input').value.trim());
  });

  $('brand-home')?.addEventListener('click', () => {
    if (S.agents[0]) openDirectFor(S.agents[0].id);
    else openBotEditor(null);
  });

  $('add-bot-btn')?.addEventListener('click', () => openBotEditor(null));
  $('new-group-btn')?.addEventListener('click', openGroupCreator);
  $('new-thread-btn')?.addEventListener('click', () => {
    const first = S.agents[0];
    if (first) openDirectFor(first.id);
    else openBotEditor(null);
  });

  document.querySelectorAll('.sb-tab').forEach((tab) => {
    tab.addEventListener('click', () => {
      document.querySelectorAll('.sb-tab').forEach((t) => t.classList.remove('is-active'));
      tab.classList.add('is-active');
      S.filter = tab.dataset.filter || 'all';
      renderChats();
    });
  });

  $('sb-collapse-btn')?.addEventListener('click', () => {
    $('shell')?.classList.toggle('sidebar-hidden');
  });
  $('sb-open-btn')?.addEventListener('click', () => {
    $('shell')?.classList.toggle('mobile-sb-open');
  });
  $('sb-backdrop')?.addEventListener('click', () => $('shell')?.classList.remove('mobile-sb-open'));

  $('open-tasks-btn')?.addEventListener('click', openTasks);
  $('open-sandbox-btn')?.addEventListener('click', () => openSandbox(''));
  $('open-memory-btn')?.addEventListener('click', openMetrics);
  $('stage-edit-bot-btn')?.addEventListener('click', () => {
    const members = (S.chat?.agent_ids || []).map(agentOf).filter(Boolean);
    if (members.length === 1) openBotEditor(members[0]);
    else if (members.length > 1) openGroupEditor();
    else openSettings();
  });

  $('group-mode-btn')?.addEventListener('click', async () => {
    if (!S.chat) return;
    const next = S.chat.reply_mode === 'lead' ? 'all' : 'lead';
    try {
      S.chat = await apiJson(`/api/chats/${S.chat.id}`, {
        method: 'PATCH',
        body: { reply_mode: next },
      });
      renderStageHeader();
      toast(next === 'lead' ? 'Режим: ведучий' : 'Режим: усі відповідають', 'info', 1500);
    } catch (e) {
      toast(e.message, 'err');
    }
  });

  $('toggle-search-btn')?.addEventListener('click', toggleSearch);
  $('search-close-btn')?.addEventListener('click', closeSearch);
  $('search-next-btn')?.addEventListener('click', () => stepSearch(1));
  $('search-prev-btn')?.addEventListener('click', () => stepSearch(-1));
  let searchTimer = null;
  $('chat-search-input')?.addEventListener('input', (e) => {
    clearTimeout(searchTimer);
    const q = e.target.value;
    searchTimer = setTimeout(() => runSearch(q), 180);
  });

  const ta = $('composer-input');
  ta?.addEventListener('input', autosizeTextarea);
  ta?.addEventListener('keydown', (e) => {
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault();
      if (!S.busy) send();
    }
  });

  $('send-stop-btn')?.addEventListener('click', () => (S.busy ? stop() : send()));
  $('regen-last-btn')?.addEventListener('click', regenerate);

  $('attach-media-btn')?.addEventListener('click', () => $('media-file-input')?.click());
  $('media-file-input')?.addEventListener('change', async (e) => {
    await attachFiles([...e.target.files]);
    e.target.value = '';
  });

  document.querySelectorAll('.mode-seg').forEach((btn) => {
    btn.addEventListener('click', () => {
      S.mode = btn.dataset.mode;
      renderModes();
    });
  });

  $('modal-close')?.addEventListener('click', closeModal);
  $('modal-bg')?.addEventListener('click', closeModal);

  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      if (!$('modal-root')?.classList.contains('hidden')) return closeModal();
      if (S.search.on) return closeSearch();
    }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f') {
      e.preventDefault();
      toggleSearch();
    }
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
      e.preventDefault();
      openBotEditor(null);
    }
  });

  // Drag & drop
  $('stream-viewport')?.addEventListener('dragover', (e) => e.preventDefault());
  $('stream-viewport')?.addEventListener('drop', async (e) => {
    e.preventDefault();
    if (e.dataTransfer?.files?.length) await attachFiles([...e.dataTransfer.files]);
  });

  setupVoice();
  setupSwUpdate();
}

// Новый Service Worker получает контроль над страницей — перезагружаемся один раз,
// чтобы клиент сразу переехал на свежий бандл (без «застрявших» старых вкладок).
function setupSwUpdate() {
  if (!('serviceWorker' in navigator)) return;
  navigator.serviceWorker.addEventListener('controllerchange', () => {
    if (window.__gemeniReloaded) return;
    window.__gemeniReloaded = true;
    location.reload();
  });
}

function openGroupEditor() {
  if (!S.chat) return;
  const wrap = el('div');
  const title = el('input');
  title.value = S.chat.title || '';
  const f = el('label', 'field');
  f.appendChild(el('span', null, 'Назва групи'));
  f.appendChild(title);
  wrap.appendChild(f);

  const box = el('div', 'tools-checklist');
  box.appendChild(el('div', 'list-row-meta', 'Учасники'));
  const chosen = new Set(S.chat.agent_ids || []);
  for (const a of S.agents) {
    const row = el('label', 'tool-row');
    const cb = el('input');
    cb.type = 'checkbox';
    cb.checked = chosen.has(a.id);
    cb.addEventListener('change', () => {
      if (cb.checked) chosen.add(a.id);
      else chosen.delete(a.id);
    });
    row.appendChild(cb);
    row.appendChild(el('span', null, esc(a.name)));
    box.appendChild(row);
  }
  wrap.appendChild(box);

  const save = async () => {
    try {
      S.chat = await apiJson(`/api/chats/${S.chat.id}`, {
        method: 'PATCH',
        body: { title: title.value.trim() || 'Група', agent_ids: [...chosen] },
      });
      const i = S.chats.findIndex((c) => c.id === S.chat.id);
      if (i >= 0) S.chats[i] = S.chat;
      renderChats();
      renderStageHeader();
      closeModal();
    } catch (e) {
      toast(e.message, 'err');
    }
  };

  openModal('Налаштування групи', wrap, [
    { label: 'Скасувати', cls: 'btn-ghost', onClick: closeModal },
    { label: 'Зберегти', cls: 'btn-white', onClick: save },
  ]);
}

// ---------------------------------------------------------------------------
// Start
// ---------------------------------------------------------------------------

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', () => {
    wire();
    boot().catch((e) => {
      if (e.unauthorized) showPin();
      else toast(e.message || 'Помилка запуску', 'err');
    });
  });
} else {
  wire();
  boot().catch((e) => {
    if (e.unauthorized) showPin();
    else toast(e.message || 'Помилка запуску', 'err');
  });
}
