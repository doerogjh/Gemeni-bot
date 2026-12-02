// XSS-Safe Markdown, Syntax Highlighting & In-Chat Search Highlighting

export function esc(s) {
  return String(s ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function highlightSyntax(code, lang) {
  const safe = esc(code);
  const l = (lang || '').toLowerCase();
  if (!['rust', 'rs', 'js', 'ts', 'javascript', 'typescript', 'py', 'python', 'sh', 'bash', 'json', 'sql', 'toml'].includes(l)) {
    return safe;
  }
  const bag = [];
  const keep = (cls, txt) => {
    const i = bag.length;
    bag.push(`<span class="${cls}">${txt}</span>`);
    return `\u0000${i}\u0000`;
  };
  let out = safe;
  out = out.replace(/(\/\/[^\n]*|#[^\n]*|--[^\n]*)/g, (m) => keep('tk-cmt', m));
  out = out.replace(/(&quot;(?:\\.|[^&])*?&quot;|&#39;(?:\\.|[^&])*?&#39;|`[^`]*?`)/g, (m) =>
    keep('tk-str', m)
  );
  out = out.replace(/\b(\d+(?:\.\d+)?)\b/g, '<span class="tk-num">$1</span>');
  out = out.replace(
    /\b(fn|let|mut|pub|struct|enum|impl|trait|async|await|match|if|else|for|while|loop|return|use|mod|const|type|where|self|Self|true|false|Some|None|Ok|Err|function|class|import|export|from|def|SELECT|FROM|WHERE|INSERT|UPDATE|DELETE|CREATE|TABLE)\b/g,
    '<span class="tk-kw">$1</span>'
  );
  return out.replace(/\u0000(\d+)\u0000/g, (_, i) => bag[Number(i)]);
}

function inlineMd(raw, searchTerm = '') {
  const stash = [];
  let s = esc(raw);

  s = s.replace(/`([^`]+)`/g, (_, code) => {
    const i = stash.length;
    stash.push(`<code class="inl">${code}</code>`);
    return `\u0001${i}\u0001`;
  });

  s = s.replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g, (_, lbl, url) => {
    return `<a href="${url}" target="_blank" rel="noopener noreferrer">${lbl}</a>`;
  });

  s = s.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
  s = s.replace(/(^|[^\*])\*([^*\n]+)\*/g, '$1<em>$2</em>');

  if (searchTerm) {
    const escapedQ = esc(searchTerm).replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    if (escapedQ) {
      s = s.replace(new RegExp(`(${escapedQ})`, 'gi'), '<mark class="hl">$1</mark>');
    }
  }

  return s.replace(/\u0001(\d+)\u0001/g, (_, i) => stash[Number(i)]);
}

export function renderMarkdown(md, searchTerm = '') {
  if (!md) return '';
  const parts = [];
  const re = /```([a-zA-Z0-9_+-]*)\n?([\s\S]*?)```/g;
  let last = 0;
  let m;
  while ((m = re.exec(md)) !== null) {
    if (m.index > last) parts.push({ t: 'txt', v: md.slice(last, m.index) });
    parts.push({ t: 'code', lang: m[1] || 'code', v: m[2].replace(/\n$/, '') });
    last = re.lastIndex;
  }
  const rest = md.slice(last);
  const unclosed = rest.match(/^([\s\S]*?)```([a-zA-Z0-9_+-]*)\n?([\s\S]*)$/);
  if (unclosed) {
    if (unclosed[1]) parts.push({ t: 'txt', v: unclosed[1] });
    parts.push({ t: 'code', lang: unclosed[2] || 'code', v: unclosed[3] });
  } else if (rest) {
    parts.push({ t: 'txt', v: rest });
  }

  return parts
    .map((p) => {
      if (p.t === 'code') {
        const enc = encodeURIComponent(p.v);
        return `<div class="code-box">
          <div class="code-box-bar">
            <span>${esc(p.lang)}</span>
            <button type="button" class="code-copy" data-copy="${enc}">Копіювати</button>
          </div>
          <pre><code>${highlightSyntax(p.v, p.lang)}</code></pre>
        </div>`;
      }
      return blocks(p.v, searchTerm);
    })
    .join('');
}

function blocks(text, searchTerm) {
  const lines = text.replace(/\r\n/g, '\n').split('\n');
  const out = [];
  let i = 0;
  while (i < lines.length) {
    const ln = lines[i];
    if (!ln.trim()) {
      i++;
      continue;
    }
    const h = ln.match(/^(#{1,4})\s+(.+)$/);
    if (h) {
      out.push(`<h${h[1].length}>${inlineMd(h[2], searchTerm)}</h${h[1].length}>`);
      i++;
      continue;
    }
    if (ln.includes('|') && i + 1 < lines.length && /^\s*\|?[\s:-]+\|[\s|:-]*$/.test(lines[i + 1])) {
      const cells = (r) =>
        r
          .trim()
          .replace(/^\|/, '')
          .replace(/\|$/, '')
          .split('|')
          .map((c) => c.trim());
      const head = cells(ln);
      i += 2;
      const rows = [];
      while (i < lines.length && lines[i].includes('|') && lines[i].trim()) {
        rows.push(cells(lines[i]));
        i++;
      }
      out.push(
        `<div class="md-table-wrap"><table><thead><tr>${head
          .map((c) => `<th>${inlineMd(c, searchTerm)}</th>`)
          .join('')}</tr></thead><tbody>${rows
          .map((r) => `<tr>${r.map((c) => `<td>${inlineMd(c, searchTerm)}</td>`).join('')}</tr>`)
          .join('')}</tbody></table></div>`
      );
      continue;
    }
    if (/^\s*>\s?/.test(ln)) {
      const q = [];
      while (i < lines.length && /^\s*>\s?/.test(lines[i])) {
        q.push(lines[i].replace(/^\s*>\s?/, ''));
        i++;
      }
      out.push(`<blockquote>${q.map((x) => inlineMd(x, searchTerm)).join('<br>')}</blockquote>`);
      continue;
    }
    if (/^\s*[-*•]\s+/.test(ln)) {
      const ul = [];
      while (i < lines.length && /^\s*[-*•]\s+/.test(lines[i])) {
        ul.push(lines[i].replace(/^\s*[-*•]\s+/, ''));
        i++;
      }
      out.push(`<ul>${ul.map((x) => `<li>${inlineMd(x, searchTerm)}</li>`).join('')}</ul>`);
      continue;
    }
    if (/^\s*\d+\.\s+/.test(ln)) {
      const ol = [];
      while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i])) {
        ol.push(lines[i].replace(/^\s*\d+\.\s+/, ''));
        i++;
      }
      out.push(`<ol>${ol.map((x) => `<li>${inlineMd(x, searchTerm)}</li>`).join('')}</ol>`);
      continue;
    }
    const p = [];
    while (
      i < lines.length &&
      lines[i].trim() &&
      !/^(#{1,4}\s+|[-*•]\s+|\d+\.\s+|>\s?)/.test(lines[i].trim())
    ) {
      p.push(lines[i]);
      i++;
    }
    out.push(`<p>${p.map((x) => inlineMd(x, searchTerm)).join('<br>')}</p>`);
  }
  return out.join('');
}
