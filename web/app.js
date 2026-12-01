(() => {
  'use strict';

  const STORAGE_TOKEN_KEY = 'gemeni_access_token';
  const STORAGE_MODE_KEY = 'gemeni_active_mode';
  const STORAGE_SKILLS_KEY = 'gemeni_skills_enabled';

  const state = {
    token: localStorage.getItem(STORAGE_TOKEN_KEY) || '',
    modes: [],
    mode: localStorage.getItem(STORAGE_MODE_KEY) || 'flash',
    skillsEnabled: localStorage.getItem(STORAGE_SKILLS_KEY) !== 'false',
    settings: null,
    skills: [],
    sessions: [],
    currentSessionId: null,
    currentMessages: [],
    attachments: [],
    isStreaming: false,
    abortController: null,
    autoScroll: true,
    searchQuery: '',
    storagePersistent: true,
    version: '1.0.0',
  };

  const $ = (id) => document.getElementById(id);
  const el = {
    app: $('app'),
    authGate: $('auth-gate'),
    authForm: $('auth-form'),
    authInput: $('auth-input'),
    authError: $('auth-error'),
    sidebar: $('sidebar'),
    sidebarBackdrop: $('sidebar-backdrop'),
    sidebarOpenBtn: $('sidebar-open-btn'),
    sidebarCloseBtn: $('sidebar-close-btn'),
    brandBtn: $('brand-btn'),
    newChatBtn: $('new-chat-btn'),
    topNewChatBtn: $('top-new-chat-btn'),
    exportChatBtn: $('export-chat-btn'),
    sessionSearch: $('session-search'),
    sessionList: $('session-list'),
    skillsCountLabel: $('skills-count-label'),
    openSkillsBtn: $('open-skills-btn'),
    openSettingsBtn: $('open-settings-btn'),
    workspace: $('workspace'),
    chatTitle: $('chat-title'),
    apiKeyBanner: $('api-key-banner'),
    chatScroll: $('chat-scroll'),
    heroHeading: $('hero-heading'),
    messages: $('messages'),
    scrollBottomBtn: $('scroll-bottom-btn'),
    attachmentsBar: $('attachments-bar'),
    promptInput: $('prompt-input'),
    fileInput: $('file-input'),
    attachBtn: $('attach-btn'),
    modeBtn: $('mode-btn'),
    modeLabel: $('mode-label'),
    modeMenu: $('mode-menu'),
    skillsToggleBtn: $('skills-toggle-btn'),
    voiceBtn: $('voice-btn'),
    sendBtn: $('send-btn'),
    iconSend: $('icon-send'),
    iconStop: $('icon-stop'),
    quickChips: $('quick-chips'),
    settingsModal: $('settings-modal'),
    modalCloseBtn: $('modal-close-btn'),
    tabAgent: $('tab-agent'),
    tabSkills: $('tab-skills'),
    setSystemPrompt: $('set-system-prompt'),
    setDefaultMode: $('set-default-mode'),
    setTemperature: $('set-temperature'),
    tempVal: $('temp-val'),
    setCustomModel: $('set-custom-model'),
    storageMeta: $('storage-meta'),
    clearAllBtn: $('clear-all-btn'),
    saveSettingsBtn: $('save-settings-btn'),
    skillsGrid: $('skills-grid'),
    toast: $('toast'),
    dropOverlay: $('drop-overlay'),
  };

  let toastTimer = null;
  function showToast(msg) {
    el.toast.textContent = msg;
    el.toast.classList.remove('hidden');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.toast.classList.add('hidden'), 2600);
  }

  function apiHeaders(extra = {}) {
    const h = { ...extra };
    if (state.token) h['X-Access-Token'] = state.token;
    return h;
  }

  async function apiFetch(url, options = {}) {
    const res = await fetch(url, {
      ...options,
      headers: apiHeaders(options.headers || {}),
    });
    if (res.status === 401) {
      openAuthGate('Невірний або відсутній PIN-код');
      throw new Error('Unauthorized');
    }
    return res;
  }

  function openAuthGate(errorMsg = '') {
    el.authGate.classList.remove('hidden');
    el.authGate.setAttribute('aria-hidden', 'false');
    if (errorMsg) {
      el.authError.textContent = errorMsg;
      el.authError.classList.remove('hidden');
    } else {
      el.authError.classList.add('hidden');
    }
    setTimeout(() => el.authInput.focus(), 80);
  }

  function closeAuthGate() {
    el.authGate.classList.add('hidden');
    el.authGate.setAttribute('aria-hidden', 'true');
    el.authError.classList.add('hidden');
  }

  /* ========================================================================
     Bootstrap & Sessions
     ======================================================================== */

  async function bootstrap() {
    try {
      const res = await fetch('/api/bootstrap', { headers: apiHeaders() });
      const data = await res.json();

      if (data.auth_required && !data.authenticated) {
        openAuthGate(state.token ? 'Невірний PIN-код. Спробуй ще раз.' : '');
        return;
      }
      closeAuthGate();

      state.version = data.version || '1.0.0';
      state.modes = data.modes || [];
      state.settings = data.settings;
      state.sessions = data.sessions || [];
      state.skills = data.skills || [];
      state.storagePersistent = Boolean(data.storage_persistent);

      if (!localStorage.getItem(STORAGE_MODE_KEY) && data.settings?.default_mode) {
        state.mode = data.settings.default_mode;
      }
      if (!localStorage.getItem(STORAGE_SKILLS_KEY) && data.settings) {
        state.skillsEnabled = Boolean(data.settings.skills_enabled);
      }

      if (!data.api_key_configured) {
        el.apiKeyBanner.classList.remove('hidden');
      } else {
        el.apiKeyBanner.classList.add('hidden');
      }

      renderModes();
      syncModeUI();
      syncSkillsUI();
      renderSessions();
      renderSkillsModal();
      updateHeroGreeting();

      const params = new URLSearchParams(window.location.search);
      if (params.get('new') === '1') {
        startNewChat();
        window.history.replaceState({}, '', '/');
      } else if (state.sessions.length > 0 && !state.currentSessionId) {
        // Keep zero-state clean on first load; user can pick a session or type right away
        updateWorkspaceEmptyState();
      } else {
        updateWorkspaceEmptyState();
      }
    } catch (e) {
      showToast('Немає звʼязку із сервером');
    }
  }

  function updateHeroGreeting() {
    const h = new Date().getHours();
    const lines =
      h < 6
        ? ['Працюємо вночі?', 'Що розберемо зараз?']
        : h < 12
        ? ['Доброго ранку. З чого почнемо?', 'Чим займемось сьогодні?']
        : h < 18
        ? ['Чим займемось?', 'Яка задача на зараз?']
        : ['Добрий вечір. Я на звʼязку.', 'Що потрібно вирішити?'];
    el.heroHeading.textContent = lines[Math.floor(Math.random() * lines.length)];
  }

  function isMobile() {
    return window.innerWidth <= 820;
  }

  function openSidebar() {
    if (isMobile()) {
      el.app.classList.add('mobile-sidebar-open');
    } else {
      el.app.classList.remove('sidebar-collapsed');
    }
  }

  function closeSidebar() {
    if (isMobile()) {
      el.app.classList.remove('mobile-sidebar-open');
    } else {
      el.app.classList.add('sidebar-collapsed');
    }
  }

  function toggleSidebar() {
    if (isMobile()) {
      el.app.classList.toggle('mobile-sidebar-open');
    } else {
      el.app.classList.toggle('sidebar-collapsed');
    }
  }

  async function refreshSessions() {
    try {
      const res = await apiFetch('/api/sessions');
      state.sessions = await res.json();
      renderSessions();
    } catch (_) {}
  }

  function groupLabelForDate(iso) {
    const date = new Date(iso);
    const now = new Date();
    const startToday = new Date(now.getFullYear(), now.getMonth(), now.getDate());
    const startYesterday = new Date(startToday.getTime() - 86400000);
    const startWeek = new Date(startToday.getTime() - 7 * 86400000);
    if (date >= startToday) return 'Сьогодні';
    if (date >= startYesterday) return 'Вчора';
    if (date >= startWeek) return 'Останні 7 днів';
    return 'Раніше';
  }

  function renderSessions() {
    const q = state.searchQuery.trim().toLowerCase();
    const filtered = state.sessions.filter(
      (s) =>
        !q ||
        (s.title || '').toLowerCase().includes(q) ||
        (s.preview || '').toLowerCase().includes(q)
    );

    if (filtered.length === 0) {
      el.sessionList.innerHTML = `<div class="session-empty">${
        q ? 'Нічого не знайдено' : 'Історія діалогів порожня'
      }</div>`;
      return;
    }

    const groups = new Map();
    for (const s of filtered) {
      const label = groupLabelForDate(s.updated_at);
      if (!groups.has(label)) groups.set(label, []);
      groups.get(label).push(s);
    }

    const frag = document.createDocumentFragment();
    for (const [label, items] of groups.entries()) {
      const g = document.createElement('div');
      g.className = 'session-group-label';
      g.textContent = label;
      frag.appendChild(g);

      for (const s of items) {
        const row = document.createElement('div');
        row.className = 'session-item' + (s.id === state.currentSessionId ? ' is-active' : '');
        row.setAttribute('role', 'listitem');

        const title = document.createElement('span');
        title.className = 'session-item-title';
        title.textContent = s.title || 'Новий діалог';
        row.appendChild(title);

        const actions = document.createElement('div');
        actions.className = 'session-item-actions';

        const renameBtn = document.createElement('button');
        renameBtn.type = 'button';
        renameBtn.className = 'mini-btn';
        renameBtn.title = 'Перейменувати';
        renameBtn.innerHTML = `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M12 20h9"/><path d="M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z"/></svg>`;
        renameBtn.addEventListener('click', (e) => {
          e.stopPropagation();
          renameSession(s);
        });

        const delBtn = document.createElement('button');
        delBtn.type = 'button';
        delBtn.className = 'mini-btn danger';
        delBtn.title = 'Видалити';
        delBtn.innerHTML = `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M3 6h18"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6"/><path d="M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/></svg>`;
        delBtn.addEventListener('click', (e) => {
          e.stopPropagation();
          deleteSession(s.id);
        });

        actions.append(renameBtn, delBtn);
        row.appendChild(actions);

        row.addEventListener('click', () => {
          loadSession(s.id);
          if (isMobile()) closeSidebar();
        });

        frag.appendChild(row);
      }
    }

    el.sessionList.innerHTML = '';
    el.sessionList.appendChild(frag);
  }

  async function loadSession(id) {
    if (state.isStreaming) stopStreaming();
    try {
      const res = await apiFetch(`/api/sessions/${encodeURIComponent(id)}`);
      if (!res.ok) return;
      const session = await res.json();
      state.currentSessionId = session.id;
      state.currentMessages = session.messages || [];
      el.chatTitle.textContent = session.title || 'Gemeni-bot';
      renderAllMessages();
      renderSessions();
      updateWorkspaceEmptyState();
      scrollToBottom(true);
    } catch (_) {
      showToast('Не вдалося завантажити діалог');
    }
  }

  function startNewChat() {
    if (state.isStreaming) stopStreaming();
    state.currentSessionId = null;
    state.currentMessages = [];
    el.chatTitle.textContent = 'Gemeni-bot';
    el.messages.innerHTML = '';
    renderSessions();
    updateWorkspaceEmptyState();
    updateHeroGreeting();
    el.promptInput.focus();
    if (isMobile()) closeSidebar();
  }

  async function renameSession(session) {
    const next = prompt('Нова назва діалогу:', session.title || '');
    if (!next || !next.trim()) return;
    try {
      const res = await apiFetch(`/api/sessions/${encodeURIComponent(session.id)}`, {
        method: 'PATCH',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ title: next.trim() }),
      });
      if (res.ok) {
        if (state.currentSessionId === session.id) {
          el.chatTitle.textContent = next.trim();
        }
        await refreshSessions();
      }
    } catch (_) {
      showToast('Помилка перейменування');
    }
  }

  async function deleteSession(id) {
    try {
      const res = await apiFetch(`/api/sessions/${encodeURIComponent(id)}`, {
        method: 'DELETE',
      });
      if (res.ok) {
        if (state.currentSessionId === id) {
          startNewChat();
        }
        await refreshSessions();
        showToast('Діалог видалено');
      }
    } catch (_) {
      showToast('Не вдалося видалити');
    }
  }

  function updateWorkspaceEmptyState() {
    const isEmpty = state.currentMessages.length === 0 && el.messages.children.length === 0;
    el.workspace.classList.toggle('is-empty', isEmpty);
    el.exportChatBtn.classList.toggle('hidden', isEmpty);
  }

  /* ========================================================================
     Modes & Skills Controls
     ======================================================================== */

  function renderModes() {
    el.modeMenu.innerHTML = '';
    const list = state.modes.length
      ? state.modes
      : [
          { id: 'flash', label: 'Flash', desc: 'Швидкий і збалансований' },
          { id: 'think', label: 'Think', desc: 'Глибокі міркування' },
          { id: 'pro', label: 'Pro', desc: 'Складний код та аналіз' },
          { id: 'lite', label: 'Lite', desc: 'Надшвидкий і легкий' },
        ];

    if (state.settings?.custom_model) {
      list.push({
        id: 'custom',
        label: 'Custom',
        desc: state.settings.custom_model,
      });
    }

    for (const m of list) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'mode-option' + (state.mode === m.id ? ' is-selected' : '');
      btn.innerHTML = `
        <span class="mode-opt-top">
          <span>${escapeHtml(m.label)}</span>
          ${state.mode === m.id ? '<span style="color:var(--accent)">✓</span>' : ''}
        </span>
        <span class="mode-opt-desc">${escapeHtml(m.desc || '')}</span>
      `;
      btn.addEventListener('click', () => {
        state.mode = m.id;
        localStorage.setItem(STORAGE_MODE_KEY, m.id);
        syncModeUI();
        renderModes();
        el.modeMenu.classList.add('hidden');
        el.modeBtn.setAttribute('aria-expanded', 'false');
      });
      el.modeMenu.appendChild(btn);
    }
  }

  function syncModeUI() {
    const found = state.modes.find((m) => m.id === state.mode);
    el.modeLabel.textContent = found ? found.label : state.mode === 'custom' ? 'Custom' : 'Flash';
  }

  function syncSkillsUI() {
    el.skillsToggleBtn.classList.toggle('is-active', state.skillsEnabled);
    const n = state.skills.length;
    el.skillsCountLabel.textContent = state.skillsEnabled
      ? `Скіли: ${n} активні`
      : `Скіли: вимкнено`;
  }

  function renderSkillsModal() {
    el.skillsGrid.innerHTML = '';
    for (const s of state.skills) {
      const card = document.createElement('div');
      card.className = 'skill-card';
      card.innerHTML = `
        <div class="skill-card-head">
          <span class="skill-card-title">${escapeHtml(s.label)}</span>
          <span class="skill-card-badge">${escapeHtml(s.category)}</span>
        </div>
        <p class="skill-card-desc">${escapeHtml(s.description)}</p>
        <div class="skill-card-id">fn: ${escapeHtml(s.name)}()</div>
      `;
      el.skillsGrid.appendChild(card);
    }
  }

  /* ========================================================================
     Markdown & Code Renderer (Zero external dependencies, XSS-safe)
     ======================================================================== */

  function escapeHtml(str) {
    return String(str ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function highlightCode(code, lang) {
    const escaped = escapeHtml(code);
    const l = (lang || '').toLowerCase();
    if (!['rust', 'rs', 'js', 'javascript', 'ts', 'typescript', 'python', 'py', 'json', 'bash', 'sh', 'css', 'html'].includes(l)) {
      return escaped;
    }

    const placeholders = [];
    const stash = (cls, text) => {
      const idx = placeholders.length;
      placeholders.push(`<span class="${cls}">${text}</span>`);
      return `\u0000${idx}\u0000`;
    };

    let out = escaped;
    // Comments
    out = out.replace(/(\/\/[^\n]*|#[^\n]*)/g, (m) => stash('tok-cmt', m));
    // Strings
    out = out.replace(/(&quot;(?:\\.|[^&])*?&quot;|&#39;(?:\\.|[^&])*?&#39;|`[^`]*?`)/g, (m) =>
      stash('tok-str', m)
    );
    // Numbers
    out = out.replace(/\b(\d+(?:\.\d+)?)\b/g, '<span class="tok-num">$1</span>');
    // Common keywords
    const kwRegex =
      /\b(fn|let|mut|pub|struct|enum|impl|trait|async|await|match|if|else|for|while|loop|return|use|mod|const|type|where|self|Self|true|false|None|Some|Ok|Err|function|var|class|import|export|from|default|try|catch|def|in|and|or|not|with|as|pass|yield|lambda)\b/g;
    out = out.replace(kwRegex, '<span class="tok-kw">$1</span>');

    return out.replace(/\u0000(\d+)\u0000/g, (_, idx) => placeholders[Number(idx)]);
  }

  function renderInline(raw) {
    const codeStash = [];
    let s = escapeHtml(raw);

    // Inline code first so markdown inside code is untouched
    s = s.replace(/`([^`]+)`/g, (_, inner) => {
      const idx = codeStash.length;
      codeStash.push(`<code class="inline-code">${inner}</code>`);
      return `\u0001${idx}\u0001`;
    });

    // Links [text](https://...)
    s = s.replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g, (_, label, url) => {
      return `<a href="${url}" target="_blank" rel="noopener noreferrer">${label}</a>`;
    });

    // Bold, italic, strikethrough
    s = s.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
    s = s.replace(/__([^_]+)__/g, '<strong>$1</strong>');
    s = s.replace(/(^|[^\*])\*([^*\n]+)\*/g, '$1<em>$2</em>');
    s = s.replace(/~~([^~]+)~~/g, '<del>$1</del>');

    return s.replace(/\u0001(\d+)\u0001/g, (_, idx) => codeStash[Number(idx)]);
  }

  function renderMarkdown(markdown) {
    if (!markdown) return '';

    // Split by fenced code blocks ```lang ... ```
    const segments = [];
    const fenceRe = /```([a-zA-Z0-9_+-]*)\n?([\s\S]*?)```/g;
    let lastIdx = 0;
    let match;

    while ((match = fenceRe.exec(markdown)) !== null) {
      if (match.index > lastIdx) {
        segments.push({ type: 'text', content: markdown.slice(lastIdx, match.index) });
      }
      segments.push({ type: 'code', lang: match[1] || 'code', content: match[2].replace(/\n$/, '') });
      lastIdx = fenceRe.lastIndex;
    }

    // Handle an unclosed code fence during active streaming
    const tail = markdown.slice(lastIdx);
    const openFence = tail.match(/^([\s\S]*?)```([a-zA-Z0-9_+-]*)\n?([\s\S]*)$/);
    if (openFence) {
      if (openFence[1]) segments.push({ type: 'text', content: openFence[1] });
      segments.push({ type: 'code', lang: openFence[2] || 'code', content: openFence[3] });
    } else if (tail) {
      segments.push({ type: 'text', content: tail });
    }

    return segments
      .map((seg) => {
        if (seg.type === 'code') {
          const langLabel = escapeHtml(seg.lang || 'code');
          const highlighted = highlightCode(seg.content, seg.lang);
          const encodedRaw = encodeURIComponent(seg.content);
          return `<div class="code-block">
            <div class="code-header">
              <span class="code-lang">${langLabel}</span>
              <button type="button" class="code-copy-btn" data-copy="${encodedRaw}">Копіювати</button>
            </div>
            <pre><code>${highlighted}</code></pre>
          </div>`;
        }
        return renderTextBlocks(seg.content);
      })
      .join('');
  }

  function renderTextBlocks(text) {
    const lines = text.replace(/\r\n/g, '\n').split('\n');
    const html = [];
    let i = 0;

    while (i < lines.length) {
      const line = lines[i];
      if (!line.trim()) {
        i++;
        continue;
      }

      // Headings
      const hMatch = line.match(/^(#{1,4})\s+(.+)$/);
      if (hMatch) {
        const lvl = hMatch[1].length;
        html.push(`<h${lvl}>${renderInline(hMatch[2])}</h${lvl}>`);
        i++;
        continue;
      }

      // Horizontal rule
      if (/^(\-{3,}|\*{3,}|_{3,})$/.test(line.trim())) {
        html.push('<hr>');
        i++;
        continue;
      }

      // GFM Table
      if (
        line.includes('|') &&
        i + 1 < lines.length &&
        /^\s*\|?[\s:-]+\|[\s|:-]*$/.test(lines[i + 1])
      ) {
        const parseRow = (r) =>
          r
            .trim()
            .replace(/^\|/, '')
            .replace(/\|$/, '')
            .split('|')
            .map((c) => c.trim());
        const headers = parseRow(line);
        i += 2;
        const rows = [];
        while (i < lines.length && lines[i].includes('|') && lines[i].trim()) {
          rows.push(parseRow(lines[i]));
          i++;
        }
        html.push(
          `<div class="table-wrap"><table><thead><tr>${headers
            .map((h) => `<th>${renderInline(h)}</th>`)
            .join('')}</tr></thead><tbody>${rows
            .map((r) => `<tr>${r.map((c) => `<td>${renderInline(c)}</td>`).join('')}</tr>`)
            .join('')}</tbody></table></div>`
        );
        continue;
      }

      // Blockquote
      if (/^\s*>\s?/.test(line)) {
        const qLines = [];
        while (i < lines.length && /^\s*>\s?/.test(lines[i])) {
          qLines.push(lines[i].replace(/^\s*>\s?/, ''));
          i++;
        }
        html.push(`<blockquote>${qLines.map((l) => renderInline(l)).join('<br>')}</blockquote>`);
        continue;
      }

      // Unordered list
      if (/^\s*[-*•]\s+/.test(line)) {
        const items = [];
        while (i < lines.length && /^\s*[-*•]\s+/.test(lines[i])) {
          items.push(lines[i].replace(/^\s*[-*•]\s+/, ''));
          i++;
        }
        html.push(`<ul>${items.map((it) => `<li>${renderInline(it)}</li>`).join('')}</ul>`);
        continue;
      }

      // Ordered list
      if (/^\s*\d+\.\s+/.test(line)) {
        const items = [];
        while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i])) {
          items.push(lines[i].replace(/^\s*\d+\.\s+/, ''));
          i++;
        }
        html.push(`<ol>${items.map((it) => `<li>${renderInline(it)}</li>`).join('')}</ol>`);
        continue;
      }

      // Regular paragraph
      const pLines = [];
      while (
        i < lines.length &&
        lines[i].trim() &&
        !/^(#{1,4}\s+|[-*•]\s+|\d+\.\s+|>\s?|(\-{3,}|\*{3,}|_{3,})$)/.test(lines[i].trim())
      ) {
        pLines.push(lines[i]);
        i++;
      }
      html.push(`<p>${pLines.map((l) => renderInline(l)).join('<br>')}</p>`);
    }

    return html.join('');
  }

  /* ========================================================================
     Message DOM Rendering
     ======================================================================== */

  function renderAllMessages() {
    el.messages.innerHTML = '';
    state.currentMessages.forEach((msg, idx) => {
      const isLast = idx === state.currentMessages.length - 1;
      el.messages.appendChild(createMessageNode(msg, isLast));
    });
  }

  function createMessageNode(msg, isLast = false) {
    const row = document.createElement('article');
    row.className = `msg-row ${msg.role}`;

    if (msg.role === 'user') {
      if (msg.attachments && msg.attachments.length > 0) {
        const attWrap = document.createElement('div');
        attWrap.className = 'user-attachments';
        for (const att of msg.attachments) {
          if (att.mime_type && att.mime_type.startsWith('image/') && att.data) {
            const img = document.createElement('img');
            img.className = 'user-att-img';
            img.src = `data:${att.mime_type};base64,${att.data}`;
            img.alt = att.name || 'image';
            attWrap.appendChild(img);
          } else {
            const badge = document.createElement('span');
            badge.className = 'user-att-file';
            badge.textContent = `📎 ${att.name || 'file'}`;
            attWrap.appendChild(badge);
          }
        }
        row.appendChild(attWrap);
      }

      if (msg.text) {
        const bubble = document.createElement('div');
        bubble.className = 'user-bubble';
        bubble.textContent = msg.text;
        row.appendChild(bubble);
      }
      return row;
    }

    // Model message
    const header = document.createElement('div');
    header.className = 'model-header';
    header.innerHTML = `
      <img class="model-avatar" src="/icon.svg" alt="">
      <span class="model-name">Gemeni</span>
      ${msg.model ? `<span class="model-tag">${escapeHtml(msg.model)}</span>` : ''}
    `;
    row.appendChild(header);

    if (msg.thoughts) {
      row.appendChild(createThoughtBox(msg.thoughts, true));
    }

    if (msg.skills && msg.skills.length > 0) {
      const list = document.createElement('div');
      list.className = 'skills-trace-list';
      for (const sk of msg.skills) {
        list.appendChild(createSkillCapsule(sk.name, sk.summary, false, sk.ok));
      }
      row.appendChild(list);
    }

    const body = document.createElement('div');
    body.className = 'model-body';
    body.innerHTML = renderMarkdown(msg.text || '');
    row.appendChild(body);

    const actions = buildModelActions(msg.text || '', msg.duration_ms, isLast);
    row.appendChild(actions);

    return row;
  }

  function createThoughtBox(initialText, done = false) {
    const box = document.createElement('div');
    box.className = 'thought-box' + (done ? ' done' : '');
    const toggle = document.createElement('button');
    toggle.type = 'button';
    toggle.className = 'thought-toggle';
    toggle.innerHTML = `
      <span class="thought-spinner"></span>
      <span class="thought-label">${done ? 'Хід думок' : 'Міркую...'}</span>
      <svg class="thought-chevron" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2">
        <path d="m6 9 6 6 6-6"/>
      </svg>
    `;
    const content = document.createElement('div');
    content.className = 'thought-content';
    content.textContent = initialText || '';

    toggle.addEventListener('click', () => box.classList.toggle('is-open'));
    box.append(toggle, content);
    return box;
  }

  function createSkillCapsule(name, summary, loading = false, ok = true) {
    const cap = document.createElement('div');
    cap.className = 'skill-capsule' + (!loading && !ok ? ' is-error' : '');
    cap.innerHTML = `
      ${loading ? '<span class="skill-loader"></span>' : `<span>${ok ? '✦' : '✕'}</span>`}
      <span class="skill-capsule-name">${escapeHtml(name)}</span>
      <span class="skill-capsule-summary">${escapeHtml(summary || 'Виконую...')}</span>
    `;
    return cap;
  }

  function buildModelActions(rawText, durationMs, showRegenerate) {
    const bar = document.createElement('div');
    bar.className = 'msg-actions';

    const copyBtn = document.createElement('button');
    copyBtn.type = 'button';
    copyBtn.className = 'msg-action-btn';
    copyBtn.innerHTML = `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg> Копіювати`;
    copyBtn.addEventListener('click', () => copyText(rawText));
    bar.appendChild(copyBtn);

    if (showRegenerate) {
      const regenBtn = document.createElement('button');
      regenBtn.type = 'button';
      regenBtn.className = 'msg-action-btn';
      regenBtn.innerHTML = `<svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5"/></svg> Повторити`;
      regenBtn.addEventListener('click', () => sendMessage({ regenerate: true }));
      bar.appendChild(regenBtn);
    }

    if (durationMs) {
      const meta = document.createElement('span');
      meta.className = 'msg-meta-time';
      meta.textContent = `${(durationMs / 1000).toFixed(1)}s`;
      bar.appendChild(meta);
    }

    return bar;
  }

  async function copyText(text) {
    try {
      await navigator.clipboard.writeText(text);
      showToast('Скопійовано');
    } catch (_) {
      showToast('Не вдалося скопіювати');
    }
  }

  /* ========================================================================
     Streaming Chat Engine (SSE over fetch ReadableStream)
     ======================================================================== */

  function setStreamingUI(active) {
    state.isStreaming = active;
    el.sendBtn.classList.toggle('is-streaming', active);
    el.iconSend.classList.toggle('hidden', active);
    el.iconStop.classList.toggle('hidden', !active);
    el.sendBtn.setAttribute('aria-label', active ? 'Зупинити' : 'Відправити');
    updateSendButtonState();
  }

  function stopStreaming() {
    if (state.abortController) {
      state.abortController.abort();
      state.abortController = null;
    }
    setStreamingUI(false);
  }

  async function sendMessage({ regenerate = false, overrideText = null } = {}) {
    if (state.isStreaming) {
      stopStreaming();
      return;
    }

    const text = overrideText !== null ? overrideText.trim() : el.promptInput.value.trim();
    const attachments = regenerate ? [] : [...state.attachments];

    if (!regenerate && !text && attachments.length === 0) return;

    if (!regenerate) {
      el.promptInput.value = '';
      resizeTextarea();
      state.attachments = [];
      renderAttachmentsBar();

      const optimisticUser = {
        id: 'tmp-' + Date.now(),
        role: 'user',
        text,
        attachments,
      };
      state.currentMessages.push(optimisticUser);
      el.messages.appendChild(createMessageNode(optimisticUser, false));
    } else {
      if (state.currentMessages.length && state.currentMessages[state.currentMessages.length - 1].role === 'model') {
        state.currentMessages.pop();
        if (el.messages.lastElementChild) el.messages.lastElementChild.remove();
      }
    }

    updateWorkspaceEmptyState();
    state.autoScroll = true;

    // Create live assistant container
    const liveRow = document.createElement('article');
    liveRow.className = 'msg-row model';

    const header = document.createElement('div');
    header.className = 'model-header';
    header.innerHTML = `
      <img class="model-avatar" src="/icon.svg" alt="">
      <span class="model-name">Gemeni</span>
      <span class="model-tag" data-live-model>${escapeHtml(el.modeLabel.textContent)}</span>
    `;
    liveRow.appendChild(header);

    let thoughtBox = null;
    let thoughtContentEl = null;
    let thoughtLabelEl = null;
    let skillsWrap = null;
    const activeSkillEls = new Map();

    const body = document.createElement('div');
    body.className = 'model-body';
    body.innerHTML = `<div class="thinking-dots"><span></span><span></span><span></span></div>`;
    liveRow.appendChild(body);
    el.messages.appendChild(liveRow);
    scrollToBottom(true);

    setStreamingUI(true);
    state.abortController = new AbortController();

    let accText = '';
    let accThoughts = '';
    const accSkills = [];
    let finalModel = '';
    let finalDuration = 0;
    let renderScheduled = false;

    const flushRender = () => {
      renderScheduled = false;
      if (accText) {
        body.innerHTML = renderMarkdown(accText) + '<span class="streaming-caret"></span>';
      }
      if (state.autoScroll) scrollToBottom(false);
    };

    try {
      const res = await fetch('/api/chat/stream', {
        method: 'POST',
        headers: apiHeaders({ 'Content-Type': 'application/json' }),
        body: JSON.stringify({
          session_id: state.currentSessionId,
          message: text,
          attachments,
          mode: state.mode,
          skills_enabled: state.skillsEnabled,
          regenerate,
        }),
        signal: state.abortController.signal,
      });

      if (res.status === 401) {
        openAuthGate('Потрібен PIN-код доступу');
        liveRow.remove();
        setStreamingUI(false);
        return;
      }

      if (!res.ok) {
        const errData = await res.json().catch(() => ({}));
        throw new Error(errData.error || `HTTP ${res.status}`);
      }

      const reader = res.body.getReader();
      const decoder = new TextDecoder('utf-8');
      let buffer = '';

      while (true) {
        const { value, done } = await reader.read();
        if (done) break;
        buffer += decoder.decode(value, { stream: true });

        let sep;
        while ((sep = buffer.indexOf('\n\n')) !== -1) {
          const block = buffer.slice(0, sep);
          buffer = buffer.slice(sep + 2);

          for (const line of block.split('\n')) {
            if (!line.startsWith('data:')) continue;
            const rawJson = line.slice(5).trim();
            if (!rawJson) continue;

            let ev;
            try {
              ev = JSON.parse(rawJson);
            } catch (_) {
              continue;
            }

            switch (ev.type) {
              case 'session':
                state.currentSessionId = ev.session_id;
                if (ev.title) el.chatTitle.textContent = ev.title;
                break;

              case 'thought':
                accThoughts += ev.text || '';
                if (!thoughtBox) {
                  thoughtBox = createThoughtBox('', false);
                  thoughtContentEl = thoughtBox.querySelector('.thought-content');
                  thoughtLabelEl = thoughtBox.querySelector('.thought-label');
                  liveRow.insertBefore(thoughtBox, body);
                }
                thoughtContentEl.textContent = accThoughts;
                thoughtContentEl.scrollTop = thoughtContentEl.scrollHeight;
                if (state.autoScroll) scrollToBottom(false);
                break;

              case 'skill_start':
                if (!skillsWrap) {
                  skillsWrap = document.createElement('div');
                  skillsWrap.className = 'skills-trace-list';
                  liveRow.insertBefore(skillsWrap, body);
                }
                {
                  const cap = createSkillCapsule(ev.name, 'Виконую скіл...', true, true);
                  skillsWrap.appendChild(cap);
                  activeSkillEls.set(ev.name, cap);
                }
                if (state.autoScroll) scrollToBottom(false);
                break;

              case 'skill_result': {
                accSkills.push({
                  name: ev.name,
                  summary: ev.summary,
                  ok: ev.ok,
                });
                const existing = activeSkillEls.get(ev.name);
                const finished = createSkillCapsule(ev.name, ev.summary, false, ev.ok);
                if (existing) {
                  existing.replaceWith(finished);
                  activeSkillEls.delete(ev.name);
                } else {
                  if (!skillsWrap) {
                    skillsWrap = document.createElement('div');
                    skillsWrap.className = 'skills-trace-list';
                    liveRow.insertBefore(skillsWrap, body);
                  }
                  skillsWrap.appendChild(finished);
                }
                if (state.autoScroll) scrollToBottom(false);
                break;
              }

              case 'delta':
                if (thoughtBox && !thoughtBox.classList.contains('done')) {
                  thoughtBox.classList.add('done');
                  thoughtLabelEl.textContent = 'Хід думок';
                }
                accText += ev.text || '';
                if (!renderScheduled) {
                  renderScheduled = true;
                  requestAnimationFrame(flushRender);
                }
                break;

              case 'done':
                finalModel = ev.model || '';
                finalDuration = ev.duration_ms || 0;
                if (thoughtBox) {
                  thoughtBox.classList.add('done');
                  thoughtLabelEl.textContent = 'Хід думок';
                }
                {
                  const tagEl = header.querySelector('[data-live-model]');
                  if (tagEl && finalModel) tagEl.textContent = finalModel;
                }
                break;

              case 'error':
                throw new Error(ev.message || 'Помилка генерації');
            }
          }
        }
      }

      // Finalize rendered markdown without blinking caret
      if (accText) {
        body.innerHTML = renderMarkdown(accText);
        state.currentMessages.push({
          id: 'msg-' + Date.now(),
          role: 'model',
          text: accText,
          thoughts: accThoughts || null,
          skills: accSkills,
          model: finalModel,
          duration_ms: finalDuration,
        });
        liveRow.appendChild(buildModelActions(accText, finalDuration, true));
      } else {
        body.innerHTML = `<div class="msg-error-box">Відповідь порожня або була перервана.</div>`;
      }

      await refreshSessions();
    } catch (err) {
      if (err.name === 'AbortError') {
        if (accText) {
          body.innerHTML = renderMarkdown(accText);
          liveRow.appendChild(buildModelActions(accText, finalDuration, true));
        } else {
          body.innerHTML = `<div class="msg-error-box">Генерацію зупинено.</div>`;
        }
      } else {
        body.innerHTML = `<div class="msg-error-box">${escapeHtml(err.message || 'Помилка зʼєднання')}</div>`;
      }
    } finally {
      state.abortController = null;
      setStreamingUI(false);
      if (state.autoScroll) scrollToBottom(false);
    }
  }

  /* ========================================================================
     Attachments (File Picker, Paste Screenshots, Drag & Drop, Image Resize)
     ======================================================================== */

  async function handleFiles(fileList) {
    const files = Array.from(fileList || []);
    for (const file of files) {
      if (state.attachments.length >= 6) {
        showToast('Максимум 6 файлів за раз');
        break;
      }
      if (file.size > 15 * 1024 * 1024) {
        showToast(`Файл ${file.name} занадто великий (>15MB)`);
        continue;
      }
      try {
        const processed = file.type.startsWith('image/')
          ? await compressImage(file)
          : await readFileBase64(file);
        state.attachments.push(processed);
      } catch (_) {
        showToast(`Не вдалося прочитати ${file.name}`);
      }
    }
    renderAttachmentsBar();
    updateSendButtonState();
  }

  function readFileBase64(file) {
    return new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => {
        const result = String(reader.result || '');
        const base64 = result.includes(',') ? result.split(',')[1] : result;
        resolve({
          name: file.name,
          mime_type: file.type || 'text/plain',
          data: base64,
          size: file.size,
        });
      };
      reader.onerror = reject;
      reader.readAsDataURL(file);
    });
  }

  function compressImage(file) {
    return new Promise((resolve, reject) => {
      const img = new Image();
      const url = URL.createObjectURL(file);
      img.onload = () => {
        URL.revokeObjectURL(url);
        const maxDim = 1600;
        let { width, height } = img;
        if (width > maxDim || height > maxDim) {
          const ratio = Math.min(maxDim / width, maxDim / height);
          width = Math.round(width * ratio);
          height = Math.round(height * ratio);
        }
        const canvas = document.createElement('canvas');
        canvas.width = width;
        canvas.height = height;
        const ctx = canvas.getContext('2d');
        ctx.drawImage(img, 0, 0, width, height);
        const outMime = file.type === 'image/png' ? 'image/png' : 'image/jpeg';
        const dataUrl = canvas.toDataURL(outMime, 0.86);
        const base64 = dataUrl.split(',')[1];
        resolve({
          name: file.name || 'image.jpg',
          mime_type: outMime,
          data: base64,
          size: Math.round((base64.length * 3) / 4),
        });
      };
      img.onerror = (e) => {
        URL.revokeObjectURL(url);
        reject(e);
      };
      img.src = url;
    });
  }

  function renderAttachmentsBar() {
    if (state.attachments.length === 0) {
      el.attachmentsBar.classList.add('hidden');
      el.attachmentsBar.innerHTML = '';
      return;
    }
    el.attachmentsBar.classList.remove('hidden');
    el.attachmentsBar.innerHTML = '';

    state.attachments.forEach((att, idx) => {
      const chip = document.createElement('div');
      chip.className = 'att-chip';
      if (att.mime_type.startsWith('image/')) {
        const img = document.createElement('img');
        img.src = `data:${att.mime_type};base64,${att.data}`;
        chip.appendChild(img);
      }
      const name = document.createElement('span');
      name.className = 'att-chip-name';
      name.textContent = att.name;
      chip.appendChild(name);

      const rm = document.createElement('button');
      rm.type = 'button';
      rm.className = 'att-remove';
      rm.textContent = '×';
      rm.addEventListener('click', () => {
        state.attachments.splice(idx, 1);
        renderAttachmentsBar();
        updateSendButtonState();
      });
      chip.appendChild(rm);
      el.attachmentsBar.appendChild(chip);
    });
  }

  /* ========================================================================
     Voice Input (Web Speech API)
     ======================================================================== */

  function setupVoiceInput() {
    const SpeechRec = window.SpeechRecognition || window.webkitSpeechRecognition;
    if (!SpeechRec) return;

    el.voiceBtn.classList.remove('hidden');
    const recognition = new SpeechRec();
    recognition.lang = navigator.language || 'uk-UA';
    recognition.interimResults = true;
    recognition.continuous = false;

    let active = false;
    let baseText = '';

    el.voiceBtn.addEventListener('click', () => {
      if (active) {
        recognition.stop();
      } else {
        baseText = el.promptInput.value.trim();
        try {
          recognition.start();
        } catch (_) {}
      }
    });

    recognition.onstart = () => {
      active = true;
      el.voiceBtn.classList.add('is-recording');
    };
    recognition.onend = () => {
      active = false;
      el.voiceBtn.classList.remove('is-recording');
    };
    recognition.onresult = (event) => {
      let transcript = '';
      for (let i = 0; i < event.results.length; i++) {
        transcript += event.results[i][0].transcript;
      }
      el.promptInput.value = baseText ? `${baseText} ${transcript}` : transcript;
      resizeTextarea();
      updateSendButtonState();
    };
  }

  /* ========================================================================
     Settings & Export
     ======================================================================== */

  function openModal(tab = 'agent') {
    if (state.settings) {
      el.setSystemPrompt.value = state.settings.system_prompt || '';
      el.setDefaultMode.value = state.settings.default_mode || 'flash';
      el.setTemperature.value = state.settings.temperature ?? 0.7;
      el.tempVal.textContent = Number(el.setTemperature.value).toFixed(1);
      el.setCustomModel.value = state.settings.custom_model || '';
    }
    el.storageMeta.textContent = `Gemeni-bot v${state.version} · Сховище: ${
      state.storagePersistent ? 'диск активний' : 'тільки RAM'
    } · Чати: ${state.sessions.length}`;
    switchModalTab(tab);
    el.settingsModal.classList.remove('hidden');
  }

  function closeModal() {
    el.settingsModal.classList.add('hidden');
  }

  function switchModalTab(tab) {
    document.querySelectorAll('.modal-tab').forEach((btn) => {
      btn.classList.toggle('is-active', btn.dataset.tab === tab);
    });
    el.tabAgent.classList.toggle('hidden', tab !== 'agent');
    el.tabSkills.classList.toggle('hidden', tab !== 'skills');
  }

  async function saveSettings() {
    const payload = {
      system_prompt: el.setSystemPrompt.value.trim(),
      default_mode: el.setDefaultMode.value,
      custom_model: el.setCustomModel.value.trim() || null,
      temperature: parseFloat(el.setTemperature.value) || 0.7,
      skills_enabled: state.skillsEnabled,
    };
    try {
      const res = await apiFetch('/api/settings', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload),
      });
      if (res.ok) {
        state.settings = await res.json();
        renderModes();
        closeModal();
        showToast('Налаштування збережено');
      }
    } catch (_) {
      showToast('Помилка збереження');
    }
  }

  function exportCurrentChat() {
    if (!state.currentMessages.length) return;
    const title = el.chatTitle.textContent || 'Gemeni-bot';
    const md = [
      `# ${title}\n`,
      ...state.currentMessages.map((m) => {
        const who = m.role === 'user' ? '## Користувач' : `## Gemeni${m.model ? ` (${m.model})` : ''}`;
        return `${who}\n\n${m.text}\n`;
      }),
    ].join('\n---\n\n');

    const blob = new Blob([md], { type: 'text/markdown;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `${title.replace(/[^\p{L}\p{N}_-]+/gu, '_').slice(0, 40) || 'chat'}.md`;
    a.click();
    URL.revokeObjectURL(url);
    showToast('Експортовано у Markdown');
  }

  /* ========================================================================
     Scrolling, Input Sizing & Touch Gestures
     ======================================================================== */

  function resizeTextarea() {
    el.promptInput.style.height = 'auto';
    el.promptInput.style.height = Math.min(el.promptInput.scrollHeight, 200) + 'px';
  }

  function updateSendButtonState() {
    if (state.isStreaming) {
      el.sendBtn.disabled = false;
      return;
    }
    const hasContent = el.promptInput.value.trim().length > 0 || state.attachments.length > 0;
    el.sendBtn.disabled = !hasContent;
  }

  function scrollToBottom(instant = false) {
    el.chatScroll.scrollTo({
      top: el.chatScroll.scrollHeight,
      behavior: instant ? 'auto' : 'smooth',
    });
  }

  function setupTouchSwipe() {
    let startX = 0;
    let startY = 0;
    document.addEventListener(
      'touchstart',
      (e) => {
        if (e.touches.length !== 1) return;
        startX = e.touches[0].clientX;
        startY = e.touches[0].clientY;
      },
      { passive: true }
    );
    document.addEventListener(
      'touchend',
      (e) => {
        if (!isMobile() || e.changedTouches.length !== 1) return;
        const dx = e.changedTouches[0].clientX - startX;
        const dy = Math.abs(e.changedTouches[0].clientY - startY);
        if (dy > 60) return;
        if (startX < 34 && dx > 65) openSidebar();
        if (el.app.classList.contains('mobile-sidebar-open') && dx < -65) closeSidebar();
      },
      { passive: true }
    );
  }

  /* ========================================================================
     Event Wiring
     ======================================================================== */

  function bindEvents() {
    el.authForm.addEventListener('submit', async (e) => {
      e.preventDefault();
      state.token = el.authInput.value.trim();
      localStorage.setItem(STORAGE_TOKEN_KEY, state.token);
      el.authInput.value = '';
      await bootstrap();
    });

    el.sidebarOpenBtn.addEventListener('click', toggleSidebar);
    el.sidebarCloseBtn.addEventListener('click', closeSidebar);
    el.sidebarBackdrop.addEventListener('click', closeSidebar);

    el.brandBtn.addEventListener('click', startNewChat);
    el.newChatBtn.addEventListener('click', startNewChat);
    el.topNewChatBtn.addEventListener('click', startNewChat);
    el.exportChatBtn.addEventListener('click', exportCurrentChat);

    el.sessionSearch.addEventListener('input', (e) => {
      state.searchQuery = e.target.value;
      renderSessions();
    });

    el.promptInput.addEventListener('input', () => {
      resizeTextarea();
      updateSendButtonState();
    });

    el.promptInput.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' && !e.shiftKey && !isMobile()) {
        e.preventDefault();
        sendMessage();
      }
    });

    // Paste images straight from clipboard (screenshots!)
    el.promptInput.addEventListener('paste', (e) => {
      const items = Array.from(e.clipboardData?.items || []);
      const files = items
        .filter((it) => it.kind === 'file')
        .map((it) => it.getAsFile())
        .filter(Boolean);
      if (files.length) {
        e.preventDefault();
        handleFiles(files);
      }
    });

    el.sendBtn.addEventListener('click', () => sendMessage());

    el.attachBtn.addEventListener('click', () => el.fileInput.click());
    el.fileInput.addEventListener('change', (e) => {
      handleFiles(e.target.files);
      el.fileInput.value = '';
    });

    // Mode picker popover
    el.modeBtn.addEventListener('click', (e) => {
      e.stopPropagation();
      const open = el.modeMenu.classList.toggle('hidden') === false;
      el.modeBtn.setAttribute('aria-expanded', String(open));
    });
    document.addEventListener('click', (e) => {
      if (!el.modeMenu.contains(e.target) && !el.modeBtn.contains(e.target)) {
        el.modeMenu.classList.add('hidden');
        el.modeBtn.setAttribute('aria-expanded', 'false');
      }
    });

    el.skillsToggleBtn.addEventListener('click', () => {
      state.skillsEnabled = !state.skillsEnabled;
      localStorage.setItem(STORAGE_SKILLS_KEY, String(state.skillsEnabled));
      syncSkillsUI();
      showToast(state.skillsEnabled ? 'Автономні скіли увімкнено' : 'Скіли вимкнено');
    });

    // Quick chips
    el.quickChips.addEventListener('click', (e) => {
      const chip = e.target.closest('.chip');
      if (!chip) return;
      const promptText = chip.dataset.prompt;
      if (promptText) sendMessage({ overrideText: promptText });
    });

    // Copy buttons inside rendered code blocks (event delegation)
    el.messages.addEventListener('click', (e) => {
      const copyBtn = e.target.closest('.code-copy-btn');
      if (!copyBtn) return;
      const raw = decodeURIComponent(copyBtn.dataset.copy || '');
      copyText(raw);
      copyBtn.textContent = 'Готово ✓';
      setTimeout(() => (copyBtn.textContent = 'Копіювати'), 1600);
    });

    // Smart auto-scroll detection
    el.chatScroll.addEventListener('scroll', () => {
      const dist = el.chatScroll.scrollHeight - el.chatScroll.scrollTop - el.chatScroll.clientHeight;
      state.autoScroll = dist < 90;
      el.scrollBottomBtn.classList.toggle('hidden', dist < 160 || el.workspace.classList.contains('is-empty'));
    });
    el.scrollBottomBtn.addEventListener('click', () => {
      state.autoScroll = true;
      scrollToBottom(false);
    });

    // Settings & Skills Modal
    el.openSettingsBtn.addEventListener('click', () => openModal('agent'));
    el.openSkillsBtn.addEventListener('click', () => openModal('skills'));
    el.modalCloseBtn.addEventListener('click', closeModal);
    el.settingsModal.querySelector('.modal-backdrop').addEventListener('click', closeModal);
    document.querySelectorAll('.modal-tab').forEach((btn) => {
      btn.addEventListener('click', () => switchModalTab(btn.dataset.tab));
    });
    el.setTemperature.addEventListener('input', () => {
      el.tempVal.textContent = Number(el.setTemperature.value).toFixed(1);
    });
    el.saveSettingsBtn.addEventListener('click', saveSettings);
    el.clearAllBtn.addEventListener('click', async () => {
      if (!confirm('Видалити всю історію діалогів?')) return;
      try {
        await apiFetch('/api/sessions/clear', { method: 'POST' });
        startNewChat();
        await refreshSessions();
        closeModal();
        showToast('Усі чати очищено');
      } catch (_) {
        showToast('Помилка очищення');
      }
    });

    // Global keyboard shortcuts
    document.addEventListener('keydown', (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        startNewChat();
      } else if (e.key === 'Escape') {
        closeModal();
        el.modeMenu.classList.add('hidden');
      }
    });

    // Drag & drop files anywhere
    let dragCounter = 0;
    window.addEventListener('dragenter', (e) => {
      if (e.dataTransfer?.types?.includes('Files')) {
        dragCounter++;
        el.dropOverlay.classList.remove('hidden');
      }
    });
    window.addEventListener('dragleave', () => {
      dragCounter = Math.max(0, dragCounter - 1);
      if (dragCounter === 0) el.dropOverlay.classList.add('hidden');
    });
    window.addEventListener('dragover', (e) => e.preventDefault());
    window.addEventListener('drop', (e) => {
      e.preventDefault();
      dragCounter = 0;
      el.dropOverlay.classList.add('hidden');
      if (e.dataTransfer?.files?.length) handleFiles(e.dataTransfer.files);
    });
  }

  function registerServiceWorker() {
    if ('serviceWorker' in navigator) {
      navigator.serviceWorker.register('/sw.js').catch(() => {});
    }
  }

  // Init
  bindEvents();
  setupVoiceInput();
  setupTouchSwipe();
  registerServiceWorker();
  bootstrap();
})();
