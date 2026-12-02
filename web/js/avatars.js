// Custom Cosmic/Neon Gemini-Style Bot Figurines with Animated Living Eyes

export const PALETTES = {
  gemini: { label: 'Gemini Неон', c1: '#38bdf8', c2: '#818cf8', c3: '#e879f9', pupil: '#38bdf8' },
  cyber: { label: 'Кібер-Квант', c1: '#2dd4bf', c2: '#0ea5e9', c3: '#6366f1', pupil: '#2dd4bf' },
  aurora: { label: 'Аврора', c1: '#34d399', c2: '#38bdf8', c3: '#a855f7', pupil: '#34d399' },
  solar: { label: 'Сонячний Спалах', c1: '#fbbf24', c2: '#fb7185', c3: '#c084fc', pupil: '#fbbf24' },
  violet: { label: 'Глибокий Космос', c1: '#a855f7', c2: '#ec4899', c3: '#60a5fa', pupil: '#e879f9' },
};

export const SHAPES = {
  orb: 'Сфера',
  hex: 'Гекса-Ядро',
  prism: 'Призма',
  star: 'Астрал',
};

export const EYES = {
  spark: 'Іскри Gemini',
  visor: 'Кібер-Візор',
  curious: 'Допитливі',
  zen: 'Фокус',
};

export const AURAS = {
  rings: 'Орбіта',
  grid: 'Сяйво',
  pulse: 'Імпульс',
  none: 'Мінімал',
};

let uidCounter = 0;

/**
 * Creates a DOM element containing a customizable Gemini/Antigravity cosmic figurine with eyes.
 */
export function renderBotAvatar(avatarCfg = {}, size = 38, working = false) {
  const uid = `av${++uidCounter}`;
  const palKey = PALETTES[avatarCfg?.palette] ? avatarCfg.palette : 'gemini';
  const pal = PALETTES[palKey];
  const shape = SHAPES[avatarCfg?.shape] ? avatarCfg.shape : 'orb';
  const eyes = EYES[avatarCfg?.eyes] ? avatarCfg.eyes : 'spark';
  const aura = AURAS[avatarCfg?.aura] ? avatarCfg.aura : 'rings';

  const wrap = document.createElement('span');
  wrap.className = `gem-bot-avatar${working ? ' is-working' : ''}`;
  wrap.style.width = `${size}px`;
  wrap.style.height = `${size}px`;

  const bodyPath = buildShapeSvg(shape, uid);
  const auraSvg = buildAuraSvg(aura, uid);
  const eyesSvg = buildEyesSvg(eyes, pal);

  wrap.innerHTML = `
    <svg viewBox="0 0 100 100" fill="none" xmlns="http://www.w3.org/2000/svg">
      <defs>
        <linearGradient id="${uid}-g" x1="12" y1="10" x2="88" y2="90" gradientUnits="userSpaceOnUse">
          <stop offset="0%" stop-color="${pal.c1}"/>
          <stop offset="52%" stop-color="${pal.c2}"/>
          <stop offset="100%" stop-color="${pal.c3}"/>
        </linearGradient>
        <radialGradient id="${uid}-bg" cx="50%" cy="40%" r="55%">
          <stop offset="0%" stop-color="${pal.c2}" stop-opacity="0.28"/>
          <stop offset="100%" stop-color="#050508" stop-opacity="1"/>
        </radialGradient>
      </defs>
      ${auraSvg}
      ${bodyPath}
      <!-- Gemini Crown Spark -->
      <path d="M50 11 L53 18 L60 21 L53 24 L50 31 L47 24 L40 21 L47 18 Z" fill="url(#${uid}-g)" opacity="0.92"/>
      <!-- Visor Glass -->
      <rect x="24" y="40" width="52" height="24" rx="12" fill="#050509" stroke="#ffffff" stroke-opacity="0.16" stroke-width="1.6"/>
      <g class="gem-bot-eyes">
        ${eyesSvg}
      </g>
    </svg>
  `;
  return wrap;
}

function buildShapeSvg(shape, uid) {
  switch (shape) {
    case 'hex':
      return `<polygon points="50,16 81,33 81,69 50,86 19,69 19,33" fill="url(#${uid}-bg)" stroke="url(#${uid}-g)" stroke-width="3.4" stroke-linejoin="round"/>`;
    case 'prism':
      return `<rect x="20" y="20" width="60" height="62" rx="20" fill="url(#${uid}-bg)" stroke="url(#${uid}-g)" stroke-width="3.4"/>`;
    case 'star':
      return `<path d="M50 15 C67 15 83 31 83 51 C83 71 67 86 50 86 C33 86 17 71 17 51 C17 31 33 15 50 15 Z" fill="url(#${uid}-bg)" stroke="url(#${uid}-g)" stroke-width="3.4" stroke-dasharray="10 3"/>`;
    default:
      return `<circle cx="50" cy="52" r="33" fill="url(#${uid}-bg)" stroke="url(#${uid}-g)" stroke-width="3.4"/>`;
  }
}

function buildAuraSvg(aura, uid) {
  switch (aura) {
    case 'rings':
      return `<g class="gem-bot-orbit"><ellipse cx="50" cy="52" rx="45" ry="17" transform="rotate(-24 50 52)" stroke="url(#${uid}-g)" stroke-opacity="0.45" stroke-width="1.8"/></g>`;
    case 'grid':
      return `<g class="gem-bot-orbit"><circle cx="50" cy="52" r="42" stroke="url(#${uid}-g)" stroke-opacity="0.32" stroke-width="1.5" stroke-dasharray="4 6"/></g>`;
    case 'pulse':
      return `<circle cx="50" cy="52" r="41" fill="url(#${uid}-g)" opacity="0.11"/>`;
    default:
      return '';
  }
}

function buildEyesSvg(eyes, pal) {
  switch (eyes) {
    case 'visor':
      return `
        <rect x="31" y="49" width="14" height="6" rx="3" fill="#f8fafc"/>
        <rect x="55" y="49" width="14" height="6" rx="3" fill="#f8fafc"/>
        <rect x="35" y="50.5" width="6" height="3" rx="1.5" fill="${pal.pupil}"/>
        <rect x="59" y="50.5" width="6" height="3" rx="1.5" fill="${pal.pupil}"/>
      `;
    case 'curious':
      return `
        <circle cx="38" cy="52" r="6.2" fill="#f8fafc"/>
        <circle cx="62" cy="52" r="4.8" fill="#f8fafc"/>
        <circle cx="39.2" cy="51" r="2.5" fill="${pal.pupil}"/>
        <circle cx="63" cy="51" r="2" fill="${pal.pupil}"/>
      `;
    case 'zen':
      return `
        <path d="M32 53 Q38 47 44 53" stroke="#f8fafc" stroke-width="3" stroke-linecap="round" fill="none"/>
        <path d="M56 53 Q62 47 68 53" stroke="#f8fafc" stroke-width="3" stroke-linecap="round" fill="none"/>
      `;
    default:
      // Spark eyes with twin Gemini starlights
      return `
        <circle cx="38" cy="52" r="5.6" fill="#f8fafc"/>
        <circle cx="62" cy="52" r="5.6" fill="#f8fafc"/>
        <circle cx="39.4" cy="50.6" r="2.2" fill="${pal.pupil}"/>
        <circle cx="63.4" cy="50.6" r="2.2" fill="${pal.c3}"/>
      `;
  }
}

/** Subtle eye tracking following cursor on desktop for living presence */
export function attachEyeTracking() {
  let raf = 0;
  window.addEventListener(
    'mousemove',
    (e) => {
      if (raf) return;
      raf = requestAnimationFrame(() => {
        raf = 0;
        const nx = (e.clientX / window.innerWidth - 0.5) * 3.2;
        const ny = (e.clientY / window.innerHeight - 0.5) * 2.4;
        document.querySelectorAll('.gem-bot-avatar:not(.is-working) .gem-bot-eyes').forEach((g) => {
          g.style.transform = `translate(${nx.toFixed(1)}px, ${ny.toFixed(1)}px)`;
        });
      });
    },
    { passive: true }
  );
}
