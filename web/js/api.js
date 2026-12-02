// HTTP, Media Upload & SSE Streaming Transport Layer

const TOKEN_KEY = 'gemeni_session_token';

export function getToken() {
  return localStorage.getItem(TOKEN_KEY) || '';
}

export function setToken(tok) {
  if (tok) localStorage.setItem(TOKEN_KEY, tok);
  else localStorage.removeItem(TOKEN_KEY);
}

export function authHeaders(extra = {}) {
  const h = { ...extra };
  const t = getToken();
  if (t) h['X-Session-Token'] = t;
  return h;
}

export async function apiJson(url, opts = {}) {
  const headers = authHeaders(opts.headers || {});
  if (opts.body && typeof opts.body !== 'string') {
    headers['Content-Type'] = 'application/json';
    opts.body = JSON.stringify(opts.body);
  }
  const res = await fetch(url, { ...opts, headers });
  const data = await res.json().catch(() => ({}));
  if (res.status === 401) {
    const err = new Error(data.error || 'Потрібна авторизація');
    err.unauthorized = true;
    throw err;
  }
  if (!res.ok) {
    throw new Error(data.error || `Помилка HTTP ${res.status}`);
  }
  return data;
}

/**
 * Streams a POST SSE endpoint (`send` or `regenerate`) and invokes `onEvent(ev)` per frame.
 * Aborting `signal` immediately drops the TCP/HTTP stream, triggering `tx.closed()` on Rust!
 */
export async function streamPostSse(url, bodyObj, signal, onEvent) {
  const res = await fetch(url, {
    method: 'POST',
    headers: authHeaders({ 'Content-Type': 'application/json' }),
    body: JSON.stringify(bodyObj || {}),
    signal,
  });

  if (res.status === 401) {
    const err = new Error('Потрібна авторизація');
    err.unauthorized = true;
    throw err;
  }
  if (!res.ok) {
    const errJson = await res.json().catch(() => ({}));
    throw new Error(errJson.error || `Помилка HTTP ${res.status}`);
  }

  const reader = res.body.getReader();
  const decoder = new TextDecoder('utf-8');
  let buffer = '';

  while (true) {
    const { value, done } = await reader.read();
    if (done) break;
    buffer += decoder.decode(value, { stream: true });

    let idx;
    while ((idx = buffer.indexOf('\n\n')) !== -1) {
      const frame = buffer.slice(0, idx);
      buffer = buffer.slice(idx + 2);
      for (const line of frame.split('\n')) {
        if (!line.startsWith('data:')) continue;
        const raw = line.slice(5).trim();
        if (!raw) continue;
        try {
          onEvent(JSON.parse(raw));
        } catch (_) {}
      }
    }
  }
}

/** Uploads a File (compressing large images client-side first) to disk-backed `/api/media`. */
export async function uploadFile(file, chatId = null) {
  const { name, mime, base64 } = file.type.startsWith('image/')
    ? await compressImageToBase64(file)
    : await readRawBase64(file);

  return apiJson('/api/media', {
    method: 'POST',
    body: { chat_id: chatId, name, mime, data_base64: base64 },
  });
}

function readRawBase64(file) {
  return new Promise((resolve, reject) => {
    const r = new FileReader();
    r.onload = () => {
      const s = String(r.result || '');
      resolve({
        name: file.name,
        mime: file.type || 'text/plain',
        base64: s.includes(',') ? s.split(',')[1] : s,
      });
    };
    r.onerror = reject;
    r.readAsDataURL(file);
  });
}

function compressImageToBase64(file) {
  return new Promise((resolve, reject) => {
    const img = new Image();
    const u = URL.createObjectURL(file);
    img.onload = () => {
      URL.revokeObjectURL(u);
      const maxDim = 1560;
      let { width, height } = img;
      if (width > maxDim || height > maxDim) {
        const k = Math.min(maxDim / width, maxDim / height);
        width = Math.round(width * k);
        height = Math.round(height * k);
      }
      const c = document.createElement('canvas');
      c.width = width;
      c.height = height;
      c.getContext('2d').drawImage(img, 0, 0, width, height);
      const mime = file.type === 'image/png' ? 'image/png' : 'image/jpeg';
      const dataUrl = c.toDataURL(mime, 0.86);
      resolve({
        name: file.name || 'image.jpg',
        mime,
        base64: dataUrl.split(',')[1],
      });
    };
    img.onerror = (e) => {
      URL.revokeObjectURL(u);
      reject(e);
    };
    img.src = u;
  });
}
