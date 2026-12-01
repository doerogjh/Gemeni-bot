# Gemeni-bot

Автономний персональний ІІ-агент 24/7 на **Rust** (`axum 0.7`, `tokio`, `reqwest + rustls`) з підключенням до **Google Gemini API** та вбудованим в один бінарник **PWA-інтерфейсом** у стилі чистого чорного мінімалізму (`#000000`).

## Можливості

- **Чистий Rust-бекенд без C-залежностей** — швидка збірка, низьке споживання ОЗП (~10–25 МБ), підтримка `x86_64` і `ARM64` (Oracle Cloud Ampere A1 Free Tier).
- **SSE-стримінг у реальному часі** (`streamGenerateContent?alt=sse`) з підтримкою перемикання режимів прямо у полі вводу: **Flash**, **Think** (показ ходу думок), **Pro**, **Lite** або власна модель.
- **Автономні скіли (Function Calling)** — модульний `SkillRegistry` у `src/skills/`. З коробки працюють:
  - `get_current_time` — точний час і дата в будь-якому часовому поясі;
  - `calculate` — точний математичний калькулятор;
  - `fetch_webpage` — читання публічних веб-сторінок із захистом від SSRF.
- **Мульти-чати та збереження історії** — атомарне файлове сховище (`DATA_DIR`), автозаголовки, пошук, перейменування, експорт діалогу в Markdown.
- **Мультимодальність** — завантаження фото, скріншотів (`Ctrl+V` / Drag & Drop) і файлів прямо в діалог.
- **Повноцінний PWA** — `manifest.json`, Service Worker, адаптація під iPhone/Android (safe-area, свайп-сайдбар, голосовий ввід) та десктоп.
- **Опціональний PIN-захист** — достатньо задати змінну `ACCESS_PIN`.

## Змінні середовища

| Змінна | Обов'язкова | За замовчуванням | Опис |
|---|---|---|---|
| `GEMINI_API_KEY` | Так | — | Ключ Google Gemini API |
| `PORT` | Ні | `8080` | Порт HTTP-сервера |
| `GEMINI_MODEL` | Ні | `gemini-3-flash-preview` | Модель за замовчуванням для режиму Flash |
| `DATA_DIR` | Ні | `./data` (`/data` у Docker) | Папка збереження діалогів і налаштувань |
| `ACCESS_PIN` | Ні | — | Якщо задано, закриває доступ PIN-кодом |
| `SYSTEM_PROMPT` | Ні | стандартний | Базовий системний промпт агента |

## Локальний запуск

```bash
export GEMINI_API_KEY="твій_ключ"
cargo run --release
```

Після запуску відкрий `http://localhost:8080`.

## Деплой на Railway

1. Репозиторій автоматично збирається через `Dockerfile`.
2. У Variables має бути `GEMINI_API_KEY` (і за бажанням `ACCESS_PIN`).
3. Щоб історія чатів зберігалася між редеплоями, підключи **Volume** на шлях `/data`.

## Перенос на безкоштовний Oracle Cloud (ARM64 / AMD64)

```bash
git clone https://github.com/doerogjh/Gemeni-bot.git
cd Gemeni-bot
echo 'GEMINI_API_KEY=твій_ключ' > .env
echo 'ACCESS_PIN=твій_пін' >> .env
docker compose up -d --build
```

Для HTTPS-домену (потрібен для встановлення PWA на телефон) постав перед контейнером Caddy або Cloudflare Tunnel на порт `8080`.

## Як додати новий скіл

1. Створи файл `src/skills/my_skill.rs`, реалізуй `#[async_trait] impl Skill for MySkill`.
2. Зареєструй його одним рядком у `SkillRegistry::with_defaults()` в `src/skills/mod.rs`.
