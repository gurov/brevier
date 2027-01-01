//! Вход для Android: приложение получает ядро общей библиотекой, и снаружи
//! у ядра четыре функции. Модуль собирается только под Android
//! (`cfg(target_os = "android")`), поэтому ни cli, ни окно о нём не знают —
//! тулкит и платформа по-прежнему сидят на краю.
//!
//! Контракт с Kotlin — класс `io.github.gurov.brevier.Core`:
//!
//! - `init(Context, String)` — обязателен и не про чтение: системный
//!   проверяющий сертификаты живёт в JVM, и `rustls-platform-verifier` должен
//!   получить контекст приложения **до** первого запроса. Без этого решение
//!   «доверие делегируем ОС» на Android не работает вовсе — а обходить
//!   проверку мы не станем и здесь. Вторым аргументом приходит папка,
//!   которую система выдала приложению: в ней живут история, закладки,
//!   настройки и сессия.
//! - `call(String, String): String` — всё остальное: имя действия и аргумент,
//!   ответ в JSON. Один вход вместо двадцати: каждая функция JNI — это
//!   обвязка, имя символа и шанс разойтись с Kotlin, а текстовый контракт
//!   виден целиком в одном `match`. Поля аргумента разделены знаком `U+001F`
//!   (разделитель единиц ASCII): его не бывает ни в адресах, ни в заголовках.
//! - `image(...)` — картинка: байты, а не текст, поэтому свой вход.
//!   Декодирует ядро, а не `BitmapFactory`: после отказа от JS декодер
//!   картинок — главная поверхность атаки, и отдавать её системному коду
//!   на C++ значило бы отменить решение «свои декодеры и потолки».
//! - `find(String, String): IntArray` — поиск по странице. Ищет ядро: правила
//!   «мягкий перенос не мешает, неразрывный пробел — пробел» одни на всех.
//!
//! Сеть синхронная (`ureq`), поэтому `call` с сетевыми действиями Kotlin
//! зовёт не из главного потока. Общее состояние — за мьютексом, и сеть
//! под ним не ходит никогда: иначе одна медленная страница держала бы
//! и подсказки адресной строки, и соседнюю вкладку.

use crate::lang::tr;

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use jni::EnvUnowned;
use jni::errors::{Error as JniError, ThrowRuntimeExAndDefault};
use jni::objects::{JByteArray, JClass, JIntArray, JObject, JString};

use crate::address::{self, Address};
use crate::archive::Archive;
use crate::cache::{self, Cache};
use crate::failure::{describe, describe_page};
use crate::fetch::UserAgent;
use crate::media::{self, Fit, Look, Source};
use crate::notes::{self, Notes};
use crate::outline;
use crate::page::{self, Page, json_string};
use crate::palette;
use crate::reading::{self, Progress, Readings};
use crate::repo;
use crate::save;
use crate::store::{self, HINTS, Marks, Settings, Stamp, Store};
use crate::{Document, Kind};

/// Разделитель полей аргумента `call`.
const FIELD: char = '\u{1f}';
/// Сколько прочитанных документов помнить ради сохранения. Страница
/// на экране у Kotlin есть готовая, но на диск ложится markdown, а он здесь.
const DOCUMENTS: usize = 64;
/// Сколько байтов картинок держим, прежде чем вытеснять старые. Столько же,
/// сколько у вкладки окна (`BLOB_BUDGET`).
const BLOB_BUDGET: usize = 48 * 1024 * 1024;

/// Что ядро держит между вызовами.
struct Core {
    store: Store,
    marks: Marks,
    /// Прочитанные документы по адресу — для сохранения.
    documents: VecDeque<(String, Document)>,
    /// Сырые байты уже скачанных картинок по адресу: «назад» декодирует
    /// их из памяти, а не тянет из сети заново.
    blobs: Blobs,
    /// Запомненные долгие чтения (#19): `reading.tsv`.
    readings: Readings,
    /// Прогресс открытых страниц по адресу (#19): сам счёт, текст страницы
    /// (телефон считает в UTF-16, ядро — в знаках) и начала разделов полки.
    /// Текст отсюда же берут заметки (#39): они бывают там же, где прогресс, —
    /// у статей.
    progress: VecDeque<Reading>,
    /// Заметки к страницам (#39): `notes.tsv`.
    notes: Notes,
}

/// Прогресс одной страницы на телефоне.
struct Reading {
    progress: Progress,
    text: String,
    starts: Vec<usize>,
    /// Оглавление и начала всех абзацев — делить раздел, где читатель (#19).
    contents: Vec<page::Mark>,
    leads: Vec<page::Mark>,
}

/// Сколько страниц держать с прогрессом — по числу документов в памяти.
const READINGS: usize = 16;

#[derive(Default)]
struct Blobs {
    map: HashMap<String, Arc<Vec<u8>>>,
    order: VecDeque<String>,
    bytes: usize,
}

impl Blobs {
    fn get(&self, url: &str) -> Option<Arc<Vec<u8>>> {
        self.map.get(url).cloned()
    }

    fn put(&mut self, url: String, data: Arc<Vec<u8>>) {
        if self.map.contains_key(&url) {
            return;
        }
        self.bytes += data.len();
        self.order.push_back(url.clone());
        self.map.insert(url, data);
        while self.bytes > BLOB_BUDGET {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            if let Some(gone) = self.map.remove(&old) {
                self.bytes = self.bytes.saturating_sub(gone.len());
            }
        }
    }
}

static CORE: OnceLock<Mutex<Core>> = OnceLock::new();

fn core() -> std::sync::MutexGuard<'static, Core> {
    let core = CORE.get_or_init(|| {
        Mutex::new(Core {
            store: Store::open(),
            marks: Marks::open(),
            documents: VecDeque::new(),
            blobs: Blobs::default(),
            readings: Readings::open(),
            progress: VecDeque::new(),
            notes: Notes::open(),
        })
    });
    // Отравленный мьютекс значит, что какой-то вызов упал посреди правки.
    // Ядро от этого не ломается: данные в нём — кэш и журнал, который и так
    // дописывается строкой. Работаем дальше, а не роняем приложение.
    core.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Отдать платформенному проверяющему контекст приложения, назвать папку
/// хранилища и поставить провайдер шифров. Зовётся один раз, из
/// `Application.onCreate`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_gurov_brevier_Core_init<'caller>(
    mut unowned: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    context: JObject<'caller>,
    home: JString<'caller>,
    languages: JString<'caller>,
) {
    let outcome = unowned.with_env(|env| -> Result<(), JniError> {
        let home = home.try_to_string(env)?;
        // Язык интерфейса — по списку языков системы (`LocaleList`, через
        // запятую), до всего, что пишет слова: свои цвета, начальная страница.
        let languages = languages.try_to_string(env)?;
        crate::lang::set(crate::lang::pick(languages.split(',')));
        store::set_home(PathBuf::from(home));
        // Пометка прошлого запуска (#57) — до первой страницы.
        crate::guard::watch();
        // Своя строка User-Agent читателя — тоже до первого запроса.
        crate::fetch::use_readers_agent(Settings::load().readers_agent());
        // Свои цвета (#67) — до первого `typography`: тона бумаги едут в нём.
        store::load_own_colors();
        rustls_platform_verifier::android::init_with_env(env, context)?;
        crate::init_crypto();
        // Уборка недельного кэша страниц и архива — раз на запуск и в фоне.
        // Копия архива живёт, пока на неё указывает журнал, а у закладки
        // и у страницы с заметками — последняя копия навсегда (#8, #39).
        std::thread::spawn(|| {
            Cache::open().prune();
            let kept = Store::open().copies();
            Archive::open().prune(&kept, &notes::lasting());
        });
        Ok(())
    });
    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Язык интерфейса и его каталог: `{"code":"ru","strings":{"Reload":["Обновить"],…}}`.
/// Строки Kotlin переводит им сам (`Words.kt`), формы числа — по `code`.
/// Язык по языкам системы (`ru-RU,en-US`) и его каталог. Зовётся и при
/// смене языка на ходу: дальше ядро пишет свои страницы уже на новом.
fn catalog(languages: &str) -> String {
    if !languages.is_empty() {
        crate::lang::set(crate::lang::pick(languages.split(',')));
    }
    let lang = crate::lang::current();
    let mut out = format!("{{\"code\":\"{}\",\"strings\":{{", lang.code());
    for (at, (key, forms)) in crate::lang::entries(lang).enumerate() {
        if at > 0 {
            out.push(',');
        }
        json_string(&mut out, key);
        out.push_str(":[");
        for (n, form) in forms.iter().enumerate() {
            if n > 0 {
                out.push(',');
            }
            json_string(&mut out, form);
        }
        out.push(']');
    }
    out.push_str("}}");
    out
}

/// Отказ без подробностей: `{"ok":false,"headline":…}`.
fn refused(headline: &str) -> String {
    let mut out = String::from("{\"ok\":false,\"headline\":");
    json_string(&mut out, headline);
    out.push('}');
    out
}

/// Действие по имени; ответ — JSON.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_gurov_brevier_Core_call<'caller>(
    mut unowned: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    method: JString<'caller>,
    arg: JString<'caller>,
) -> JString<'caller> {
    let outcome = unowned.with_env(|env| -> Result<JString<'caller>, JniError> {
        let method = method.try_to_string(env)?;
        let arg = arg.try_to_string(env)?;
        let reply = deep(move || call(&method, &arg));
        JString::from_str(env, reply)
    });
    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Картинка: скачать (или взять из кэша) и разобрать под колонку.
///
/// Ответ — байты, последний — что это. `0`: RGBA построчно с нулевого
/// байта, за ними ширина и высота (по четыре байта, big-endian). `1`:
/// причина отказа в UTF-8 — её показывают на месте картинки.
///
/// Пиксели — с начала массива, а не после заголовка (#58): Android 9
/// и раньше в `Bitmap.copyPixelsFromBuffer` отпускал массив указателем
/// со сдвигом буфера, ART принимал его за копию и освобождал — SIGSEGV
/// в `free` на любой странице с картинками (LG V30, Android 9; эмулятор
/// API 28). Буфер с нуля сдвига не знает ни в одной версии.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_gurov_brevier_Core_image<'caller>(
    mut unowned: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    source: JString<'caller>,
    page: JString<'caller>,
    width: i32,
    paper: i32,
    ink: i32,
    font_size: f32,
    natural: bool,
) -> JByteArray<'caller> {
    let outcome = unowned.with_env(|env| -> Result<JByteArray<'caller>, JniError> {
        let source = source.try_to_string(env)?;
        let page = page.try_to_string(env)?;
        let look = Look {
            width: width.max(1) as u32,
            paper: [(paper >> 16) as u8, (paper >> 8) as u8, paper as u8],
            ink: [(ink >> 16) as u8, (ink >> 8) as u8, ink as u8],
            font_size,
            fit: if natural { Fit::Natural } else { Fit::Column },
            // Телефон считает в пикселях экрана сразу.
            density: 1.0,
        };
        let bytes = deep(move || image(&source, &page, look));
        env.byte_array_from_slice(&bytes)
    });
    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Совпадения поиска: пары «начало, конец» в единицах UTF-16 подряд.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_gurov_brevier_Core_find<'caller>(
    mut unowned: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    text: JString<'caller>,
    needle: JString<'caller>,
) -> JIntArray<'caller> {
    let outcome = unowned.with_env(|env| -> Result<JIntArray<'caller>, JniError> {
        let text = text.try_to_string(env)?;
        let needle = needle.try_to_string(env)?;
        let found = page::utf16_offsets(&text, &page::hits(&text, &needle));
        let flat: Vec<i32> = found
            .iter()
            .flat_map(|(from, to)| [*from as i32, *to as i32])
            .collect();
        let array = JIntArray::new(env, flat.len())?;
        array.set_region(env, 0, &flat)?;
        Ok(array)
    });
    outcome.resolve::<ThrowRuntimeExAndDefault>()
}

/// Стек потока, в котором работает ядро.
const CORE_STACK: usize = 8 * 1024 * 1024;

/// Работа ядра — в потоке со своим стеком. Kotlin зовёт нас из потоков
/// своего пула, а у них стек около мегабайта: разбор страницы рекурсивен,
/// и даже на пределе вложенности (`nesting::MAX_DEPTH`) запаса там лишь
/// вдвое. Восемь мегабайт — как у окна. Паника доходит до вызова, как
/// и без потока: её превращает в исключение Java `with_env`, а ловит
/// `Core.ask` в Kotlin — иначе одна страница закрывала бы приложение.
fn deep<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let worker = std::thread::Builder::new()
        .stack_size(CORE_STACK)
        .spawn(work)
        .expect("a thread for the core");
    match worker.join() {
        Ok(value) => value,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

/// Разобрать вызов. Незнакомое действие — ошибка в JSON, а не паника:
/// Kotlin и ядро собираются вместе, но расхождение должно быть видно.
fn call(method: &str, arg: &str) -> String {
    let fields: Vec<&str> = arg.split(FIELD).collect();
    let field = |at: usize| fields.get(at).copied().unwrap_or("");
    match method {
        "typography" => typography(),
        "catalog" => catalog(arg),
        "intro" => intro(),
        "parse" => parse(arg),
        "open" => open(field(0).parse().unwrap_or(0), field(1), field(2) == "1"),
        "follow" => follow(field(0), field(1)),
        "suggest" => suggest(arg),
        "title" => title(arg),
        "kept" => format!("{{\"kept\":{}}}", core().marks.has(arg)),
        "bookmark" => bookmark(field(0).parse().unwrap_or(0), field(1), field(2)),
        "settings" => settings(),
        // Свои цвета (#67): файл, выбранный читателем, — целиком текстом.
        // Ответ — что сказать о нём; тона бумаги Kotlin берёт заново из `typography`.
        "colors.save" => {
            store::save_own_colors(arg);
            own_colors_json()
        }
        // Язык интерфейса, выбранный читателем, до Android 13 (дальше его
        // хранит система): код или пусто — как в системе.
        "language.save" => {
            let mut settings = Settings::load();
            settings.language = crate::lang::Lang::from_code(arg);
            settings.save();
            "{}".to_owned()
        }
        "colors.starter" => {
            let mut out = String::from("{\"text\":");
            json_string(&mut out, &palette::starter(palette::Starter::Chosen));
            out.push('}');
            out
        }
        "colors.forget" => {
            store::forget_own_colors();
            own_colors_json()
        }
        "settings.save" => {
            let mut settings = Settings::load();
            settings.dark = field(0) == "1";
            settings.images = field(1) == "1";
            // Третьего поля нет — переключатель не трогали, и он остаётся каким был.
            if !field(2).is_empty() {
                settings.archive = field(2) == "1";
            }
            // Контраст (#44): пусто — читатель не выбирал, решает система.
            settings.high_contrast = match field(3) {
                "1" => Some(true),
                "0" => Some(false),
                _ => None,
            };
            // Шапка уезжает (#45); поля нет — переключатель не трогали.
            if !field(4).is_empty() {
                settings.slide_bar = field(4) == "1";
            }
            // Заметки под абзацами (#42) — так же.
            if !field(5).is_empty() {
                settings.notes = field(5) == "1";
            }
            // Полный экран (#60); поля нет — переключатель не трогали.
            if !field(8).is_empty() {
                settings.full_screen = field(8) == "1";
            }
            // Бумага светлой и тёмной темы (#53); чужое имя — не трогаем.
            if let Some(paper) = palette::Paper::from_name(field(6), false) {
                settings.paper = paper;
            }
            if let Some(paper) = palette::Paper::from_name(field(7), true) {
                settings.dark_paper = paper;
            }
            // Листание (#55): включённое через запятую, `off` — ничего;
            // поля нет — переключатели не трогали.
            if !field(9).is_empty() {
                settings.turn = crate::store::Turning::from_words(field(9));
            }
            // Своя строка User-Agent («For developers»): переключатель и сама
            // строка; поля нет — не трогали.
            if !field(10).is_empty() {
                settings.own_user_agent = field(10) == "1";
                if crate::fetch::valid_agent(field(11).trim()) {
                    settings.user_agent = field(11).trim().to_owned();
                }
            }
            settings.save();
            crate::fetch::use_readers_agent(settings.readers_agent());
            "{}".to_owned()
        }
        // Набор читателя (#4): гарнитура, кегль, мера, интерлиньяж, выключка,
        // воздух между абзацами (#59).
        "type.save" => {
            let mut settings = Settings::load();
            let chosen = &mut settings.typography;
            if let Some(face) = outline::Face::from_name(field(0)) {
                chosen.face = face;
            }
            if let Some(size) = outline::Type::size_from(field(1)) {
                chosen.size = size;
            }
            if let Some(measure) = outline::Type::measure_from(field(2)) {
                chosen.measure = measure;
            }
            if let Some(leading) = outline::Type::leading_from(field(3)) {
                chosen.leading = leading;
            }
            chosen.justify = field(4) == "1";
            if let Some(lines) = outline::Type::paragraphs_from(field(5)) {
                chosen.paragraphs = lines;
            }
            settings.save();
            "{}".to_owned()
        }
        "session" => session(),
        "session.save" => {
            remember(arg);
            "{}".to_owned()
        }
        "reading.tick" => reading_tick(
            field(0),
            field(1).parse().unwrap_or(0),
            field(2).parse().unwrap_or(0),
            field(3).parse().unwrap_or(0),
        ),
        "reading.inner" => reading_inner(
            field(0),
            field(1).parse().unwrap_or(0),
            field(2).parse().unwrap_or(0),
        ),
        "reading.leave" => {
            reading_leave(
                field(0),
                field(1).parse().unwrap_or(0),
                field(2).parse().unwrap_or(0),
            );
            "{}".to_owned()
        }
        "forget" => {
            {
                let mut core = core();
                core.readings.forget();
                for reading in core.progress.iter_mut() {
                    reading.progress.reset();
                }
            }
            core().store.forget();
            // Копии страниц и архив — такой же след прочитанного, как журнал;
            // кроме копий закладок и страниц с заметками — их обещано навсегда.
            // Сами заметки читатель написал сам: их «забыть всё» не трогает.
            Cache::open().forget();
            Archive::open().forget(&notes::lasting());
            "{}".to_owned()
        }
        "docs" => docs(arg),
        "savename" => savename(arg),
        "save" => save(field(0), field(1)),
        "picture.keep" => keep_picture(field(0), field(1)),
        "notes.of" => notes_of(arg),
        "notes.add" => {
            let out = add_note(
                field(0).parse().unwrap_or(0),
                field(1),
                field(2).parse().unwrap_or(0),
                field(3).parse().unwrap_or(0),
                field(4),
            );
            // Страница с заметкой хранится навсегда — с картинками (#42).
            if out.starts_with("{\"ok\":true") {
                gather_pictures(field(1));
            }
            out
        }
        "notes.edit" => {
            let done = core().notes.edit(field(0).parse().unwrap_or(0), field(1));
            format!("{{\"ok\":{done}}}")
        }
        "notes.remove" => {
            let done = core().notes.remove(field(0).parse().unwrap_or(0));
            format!("{{\"ok\":{done}}}")
        }
        "notes.attach" => attach_picture(field(0).parse().unwrap_or(0), field(1)),
        "notes.detach" => {
            // Kotlin знает картинку по пути: имя — его хвост.
            let name = std::path::Path::new(field(1))
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let done = core().notes.detach(field(0).parse().unwrap_or(0), &name);
            format!("{{\"ok\":{done}}}")
        }
        "notes.export" => export_notes(field(0), field(1)),
        // Картинка в работе у Kotlin (#58): пометка сторожа держится,
        // пока из неё делают `Bitmap`.
        "picture.hold" => {
            crate::guard::hold();
            "{}".to_owned()
        }
        "picture.release" => {
            crate::guard::release();
            "{}".to_owned()
        }
        // Приложение падает на этой странице (#57): необработанное исключение
        // в Kotlin, которого ядро не видит.
        "fell" => {
            crate::guard::fell(arg);
            "{}".to_owned()
        }
        other => {
            let mut out = String::from("{\"error\":");
            json_string(&mut out, &format!("unknown call: {other}"));
            out.push('}');
            out
        }
    }
}

/// Типографская модель и цвета — одним ответом. Kotlin чисел не повторяет:
/// мера, кегли и отступы у статьи одни на обеих платформах.
fn typography() -> String {
    let list = |values: &[f32]| {
        values
            .iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>()
            .join(",")
    };
    let weights = outline::HEADING_WEIGHTS
        .iter()
        .map(|weight| weight.to_string())
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"textSize\":{},\"textPx\":{},\"lineHeight\":{},\"headingLineHeight\":{},\
         \"headings\":[{}],\"headingWeights\":[{}],\"measureInEms\":{},\
         \"zoomSteps\":[{}],\"zoomNormal\":{},\
         \"indent\":{},\"hang\":{},\"numberHangs\":[{}],\"noteIndent\":{},\"noteHang\":{},\"codeGap\":{},\
         \"codeSize\":{},\"padSize\":{},\"noteSize\":{},\"noterefSize\":{},\
         \"noterefRise\":{},\"subDrop\":{},\"alertSize\":{},\"alertTracking\":{},\
         \"ruleWidth\":{},\"ruleX\":{},\"ruleInset\":{},\
         \"listLevels\":{},\"quoteLevels\":{},\"hints\":{},\
         \"found\":\"{}\",\"foundHere\":\"{}\",\"foundInk\":\"{}\",\
         \"light\":{},\"dark\":{},\"lightHigh\":{},\"darkHigh\":{},\
         \"lightPapers\":{{{}}},\"darkPapers\":{{{}}}}}",
        outline::TEXT_SIZE,
        outline::TEXT_PX,
        outline::LINE_HEIGHT,
        outline::HEADING_LINE_HEIGHT,
        list(&outline::HEADINGS),
        weights,
        outline::MEASURE_IN_EMS,
        list(&outline::ZOOM_STEPS),
        outline::ZOOM_NORMAL,
        outline::INDENT,
        outline::HANG,
        list(&outline::NUMBER_HANGS),
        outline::NOTE_INDENT,
        outline::NOTE_HANG,
        outline::CODE_GAP,
        outline::CODE_SIZE,
        outline::PAD_SIZE,
        outline::NOTE_SIZE,
        outline::NOTEREF_SIZE,
        outline::NOTEREF_RISE,
        outline::SUB_DROP,
        outline::ALERT_SIZE,
        outline::ALERT_TRACKING,
        outline::RULE_WIDTH,
        outline::RULE_X,
        outline::RULE_INSET,
        page::LIST_LEVELS,
        page::QUOTE_LEVELS,
        HINTS,
        palette::FOUND,
        palette::FOUND_HERE,
        palette::FOUND_INK,
        theme_json(false, false, palette::Paper::Usual),
        theme_json(true, false, palette::Paper::Usual),
        theme_json(false, true, palette::Paper::Usual),
        theme_json(true, true, palette::Paper::Usual),
        papers(false),
        papers(true),
    )
}

/// Свои цвета (#67) для настроек: `null` — файла нет, иначе что о нём сказать.
fn own_colors_json() -> String {
    match palette::own_notes() {
        None => "{\"own\":null}".to_owned(),
        Some(notes) => {
            let items: Vec<String> = notes
                .iter()
                .map(|note| {
                    let mut out = String::new();
                    json_string(&mut out, note);
                    out
                })
                .collect();
            format!("{{\"own\":{{\"notes\":[{}]}}}}", items.join(","))
        }
    }
}

/// Цвета одной темы и тона бумаги для Kotlin (`Palette`).
fn theme_json(dark: bool, high: bool, paper: palette::Paper) -> String {
    let colors = palette::colors(palette::Theme {
        dark,
        high,
        paper,
        dark_paper: paper,
    });
    format!(
        "{{\"paper\":\"{}\",\"ink\":\"{}\",\"shelf\":\"{}\",\
         \"link\":\"{}\",\"dim\":\"{}\",\"panel\":\"{}\",\"keyword\":\"{}\",\
         \"literal\":\"{}\",\"number\":\"{}\",\"comment\":\"{}\",\"rule\":\"{}\",\
         \"chosen\":\"{}\",\"touched\":\"{}\",\"note\":\"{}\",\"noteRule\":\"{}\"}}",
        colors.paper,
        colors.ink,
        colors.shelf,
        colors.link,
        colors.dim,
        colors.panel,
        colors.keyword,
        colors.literal,
        colors.number,
        colors.comment,
        colors.rule,
        colors.chosen,
        colors.touched,
        colors.note,
        colors.note_rule,
    )
}

/// Тона бумаги темы (#53) — именем к набору цветов: Kotlin берёт набор
/// по имени, которое выбрал читатель.
fn papers(dark: bool) -> String {
    palette::Paper::choices(dark)
        .iter()
        .map(|paper| {
            format!(
                "\"{}\":{}",
                paper.name(dark),
                theme_json(dark, false, *paper)
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// Начальная страница: тот же тракт, что у статьи. Недавнее в ней — из
/// журнала на момент вызова, поэтому Kotlin спрашивает её на каждый показ.
fn intro() -> String {
    let markdown = crate::intro::page(&core().store, true);
    let document = Document {
        address: Address::Web(String::new()),
        title: crate::intro::TITLE.to_owned(),
        markdown,
        kind: Kind::Article,
        served: false,
        site: Vec::new(),
        feeds: Vec::new(),
        lang: Some(crate::intro::lang().to_owned()),
        next: None,
        archived: None,
    };
    let mut out = String::from("{\"title\":");
    json_string(&mut out, &document.title);
    out.push_str(",\"page\":");
    out.push_str(&Page::of(&document).to_json());
    out.push('}');
    out
}

/// Разобрать напечатанное. Окну это нужно до загрузки: в историю вкладки
/// идёт адрес, а не то, что набрали.
fn parse(typed: &str) -> String {
    match address::parse(typed) {
        Ok(address) => {
            let mut out = String::from("{\"ok\":true,");
            address_fields(&mut out, &address);
            out.push('}');
            out
        }
        Err(error) => failure_json(&describe(&error), None),
    }
}

/// Поля адреса в ответе: как показать, чем открыть снаружи, свой ли он.
fn address_fields(out: &mut String, address: &Address) {
    out.push_str("\"address\":");
    json_string(out, &address.display());
    out.push_str(",\"external\":");
    json_string(out, &address.external());
    out.push_str(&format!(
        ",\"internal\":{},\"insecure\":{}",
        address.is_internal(),
        address.display().starts_with("http://")
    ));
    // Проверка этой страницы — адресом, который решает ядро: веб да,
    // репозиторий и свои страницы нет.
    if let Some(check) = address.check() {
        out.push_str(",\"check\":");
        json_string(out, &check.display());
    }
    // Проект — для полки: точки входа в документацию принадлежат ему,
    // а не файлу, и переход между файлами одного проекта их не ищет заново.
    if let Address::Repo(repo) = address {
        out.push_str(",\"project\":");
        json_string(
            out,
            &format!("{:?}/{}/{}", repo.host, repo.owner, repo.name),
        );
    }
}

fn failure_json(failure: &crate::failure::Failure, external: Option<String>) -> String {
    let mut out = String::from("{\"ok\":false,\"headline\":");
    json_string(&mut out, failure.headline);
    out.push_str(",\"detail\":");
    json_string(&mut out, &failure.detail);
    out.push_str(",\"page\":");
    out.push_str(&Page::message(failure.headline, &failure.detail).to_json());
    if failure.offer_browser
        && let Some(external) = external.filter(|external| !external.is_empty())
    {
        out.push_str(",\"offer\":");
        json_string(&mut out, &external);
    }
    // Копии страницы (#9): кнопками, открываются в самом Brevier.
    if !failure.ways.is_empty() {
        out.push_str(",\"ways\":[");
        for (index, way) in failure.ways.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            out.push_str("{\"title\":");
            json_string(&mut out, way.label);
            out.push_str(",\"address\":");
            json_string(&mut out, &way.address);
            out.push('}');
        }
        out.push(']');
    }
    out.push('}');
    out
}

/// Открыть адрес: недельная копия или сеть, извлечение, раскладка — и запись
/// в журнал. `fresh` — мимо копии, прямо из сети (перезагрузка).
fn open(offset: i32, typed: &str, fresh: bool) -> String {
    let address = match address::parse(typed) {
        Ok(address) => address,
        Err(error) => return failure_json(&describe(&error), None),
    };
    let external = address.external();
    // Прошлый запуск умер посреди этой страницы (#57): сами не открываем,
    // спрашиваем. Раньше кэша — иначе её картинки уронили бы снова.
    let shown = address.display();
    if crate::guard::suspected(&shown) {
        return failure_json(&crate::failure::closed_last_time(&address), Some(external));
    }
    let _working = crate::guard::opening(&shown);
    let anchor = page::anchor_in(&address);
    let disk = Cache::open();
    let copy = (!fresh).then(|| disk.page(&address)).flatten();
    let saved = copy.as_ref().map(|copy| copy.saved);
    // Копия в архиве (#8) — только у свежей загрузки: страница из недельного
    // кэша уже лежит в архиве, и строка журнала укажет на ту же копию.
    let mut archived = None;
    let document = match copy {
        Some(copy) => copy.document,
        None => match crate::open(&address, UserAgent::Honest) {
            Ok(document) => {
                disk.keep(&address, &document);
                // Сжатой всегда (#43): архив в закрытой папке приложения,
                // простой файл другим программам не виден.
                if Settings::load().archive {
                    archived = Archive::open().keep(&document, &Stamp::now(offset));
                }
                document
            }
            Err(error) => {
                let failure = describe_page(&error, &address, &Archive::open());
                return failure_json(&failure, Some(external));
            }
        },
    };
    let page = Page::guarded(&document);

    let (kept, offer) = {
        let mut core = core();
        // Прогресс чтения (#19): у статьи, не у списка ссылок и не у своих
        // страниц. Что предложить продолжить — решает интерфейс, ядро только
        // знает, откуда.
        let mut offer = None;
        if document.kind == Kind::Article && !matches!(document.address, Address::Internal(_)) {
            let key = document.address.display();
            let mut progress = Progress::new(&key, &page.text, &page.anchors);
            if let Some(saved) = core.readings.find(&key).cloned() {
                progress.restore(&saved);
                offer = reading::offer(&progress, &saved);
            }
            core.progress
                .retain(|known| known.progress.address != progress.address);
            core.progress.push_back(Reading {
                progress,
                text: page.text.clone(),
                starts: page.contents.iter().map(|mark| mark.offset).collect(),
                contents: page.contents.clone(),
                leads: page.leads.clone(),
            });
            while core.progress.len() > READINGS {
                core.progress.pop_front();
            }
        }
        // В историю идёт то, что открылось, и адрес итоговый — после
        // редиректов.
        core.store.record_with(
            &document.address,
            &document.title,
            offset,
            archived.as_deref(),
        );
        let key = document.address.display();
        core.documents.retain(|(known, _)| *known != key);
        core.documents.push_back((key.clone(), document.clone()));
        while core.documents.len() > DOCUMENTS {
            core.documents.pop_front();
        }
        (core.marks.has(&key), offer)
    };

    let mut out = String::from("{\"ok\":true,");
    address_fields(&mut out, &document.address);
    out.push_str(",\"title\":");
    json_string(&mut out, &document.title);
    out.push_str(&format!(
        ",\"listing\":{},\"served\":{},\"kept\":{kept}",
        document.kind == Kind::Listing,
        document.served,
    ));
    // Страница из копии говорит об этом: это не то, что на сайте сейчас.
    if let Some(saved) = saved {
        out.push_str(",\"copy\":");
        json_string(&mut out, &cache::copy_note(saved));
    }
    if let Some(anchor) = anchor {
        out.push_str(",\"anchor\":");
        json_string(&mut out, &anchor);
    }
    // Откуда продолжить, если страницу уже читали долго (#19): место —
    // в UTF-16, как и всё на телефоне.
    if let Some((at, share)) = offer {
        let at = page::utf16_offsets(&page.text, &[(at, at)])[0].0;
        out.push_str(&format!(",\"continue\":{{\"at\":{at},\"share\":{share}}}"));
    }
    // Навигация сайта и его ленты. Адрес разбираем нашим же разбором: ссылка
    // на github из меню должна открыться режимом репозитория, как ссылка
    // из текста.
    out.push_str(",\"site\":");
    links_json(&mut out, &document.site);
    out.push_str(",\"feeds\":");
    links_json(&mut out, &document.feeds);
    if let Some(directory) = repo::directory_of(&document.address) {
        out.push_str(",\"directory\":");
        entry_json(&mut out, tr("Files in this directory"), &directory);
    }
    // Следующая страница (#35): листание (#55) в конце предлагает её, а сам
    // не уходит.
    if let Some(next) = &document.next {
        out.push_str(",\"next\":{\"title\":");
        json_string(&mut out, &next.title);
        out.push_str(",\"address\":");
        json_string(&mut out, &next.address);
        out.push('}');
    }
    out.push_str(",\"page\":");
    out.push_str(&page.to_json());
    out.push('}');
    out
}

fn links_json(out: &mut String, links: &[crate::Link]) {
    out.push('[');
    let mut first = true;
    for link in links {
        let Ok(target) = address::parse(&link.address) else {
            continue;
        };
        if !first {
            out.push(',');
        }
        first = false;
        entry_json(out, &link.title, &target);
    }
    out.push(']');
}

fn entry_json(out: &mut String, title: &str, address: &Address) {
    out.push_str("{\"title\":");
    json_string(out, title);
    out.push_str(",\"address\":");
    json_string(out, &address.display());
    out.push('}');
}

/// Что делать с нажатой ссылкой: прыгнуть внутри страницы или открыть адрес.
fn follow(here: &str, target: &str) -> String {
    let here = (!here.is_empty()).then_some(here);
    if let Some(anchor) = page::fragment_of(target, here) {
        let mut out = String::from("{\"jump\":");
        json_string(&mut out, &anchor);
        out.push('}');
        return out;
    }
    match address::parse(target) {
        Ok(address) => {
            let mut out = String::from("{\"open\":");
            json_string(&mut out, &address.display());
            out.push('}');
            out
        }
        Err(error) => {
            let mut out = String::from("{\"error\":");
            json_string(&mut out, describe(&error).headline);
            out.push('}');
            out
        }
    }
}

fn suggest(typed: &str) -> String {
    let hints = core().store.suggest(typed, HINTS);
    let mut out = String::from("[");
    // Уйдёт в поиск — первой строкой «Search DuckDuckGo for “…”» (#50):
    // адрес у неё — само напечатанное, `search` — показать без адреса.
    if let Some(label) = address::search_row(typed) {
        out.push_str("{\"address\":");
        json_string(&mut out, typed.trim());
        out.push_str(",\"title\":");
        json_string(&mut out, &label);
        out.push_str(",\"search\":true}");
        if !hints.is_empty() {
            out.push(',');
        }
    }
    for (index, hint) in hints.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str("{\"address\":");
        json_string(&mut out, &hint.address);
        out.push_str(",\"title\":");
        json_string(&mut out, &hint.title);
        out.push('}');
    }
    out.push(']');
    out
}

/// Под каким заголовком адрес читали в прошлый раз — корешку вкладки,
/// которую вернули из сессии, но ещё не открыли.
fn title(address: &str) -> String {
    let mut out = String::from("{\"title\":");
    match core().store.title_of(address) {
        Some(title) => json_string(&mut out, title),
        None => out.push_str("null"),
    }
    out.push('}');
    out
}

fn bookmark(offset: i32, typed: &str, title: &str) -> String {
    let Ok(address) = address::parse(typed) else {
        return "{\"kept\":false}".to_owned();
    };
    let kept = core().marks.toggle(&address, title, offset);
    if kept {
        gather_pictures(typed);
    }
    format!("{{\"kept\":{kept}}}")
}

/// Страницу положили в закладки или написали к ней заметку (#42): её
/// картинки, что уже скачаны, — в архив. В фоне: это копирование файлов.
fn gather_pictures(address: &str) {
    let key = address.split('#').next().unwrap_or(address);
    let (document, held) = {
        let core = core();
        let Some(document) = core
            .documents
            .iter()
            .rev()
            .find(|(known, _)| known == key)
            .map(|(_, document)| document.clone())
        else {
            return;
        };
        let held: HashMap<String, Arc<Vec<u8>>> = crate::markdown::images(&document.markdown)
            .iter()
            .filter_map(|link| match media::resolve(&document.address, link)? {
                Source::Web(url) => core.blobs.get(&url).map(|bytes| (url, bytes)),
                Source::File(_) | Source::Formula(_) => None,
            })
            .collect();
        (document, held)
    };
    std::thread::spawn(move || {
        crate::pictures::gather(&document, |url| {
            held.get(url).map(|bytes| (**bytes).clone())
        });
    });
}

/// Секунда чтения (#19): видимое `[from, to)` в UTF-16. Ответ — доли
/// прочитанного по разделам полки, в порядке её строк.
fn reading_tick(address: &str, from: usize, to: usize, offset: i32) -> String {
    let mut core = core();
    let key = address.split('#').next().unwrap_or(address);
    let Some(reading) = core
        .progress
        .iter_mut()
        .find(|known| known.progress.address == key)
    else {
        return "{\"shares\":[]}".to_owned();
    };
    let (from, to) = (
        page::chars_of_utf16(&reading.text, from),
        page::chars_of_utf16(&reading.text, to),
    );
    let save = reading
        .progress
        .tick(from, to, 1)
        .then(|| reading.progress.saved(Stamp::now(offset)));
    let shares = reading.progress.shares(&reading.starts);
    if let Some(saved) = save {
        core.readings.put(saved);
    }
    let shares: Vec<String> = shares.iter().map(|share| format!("{share:.3}")).collect();
    format!("{{\"shares\":[{}]}}", shares.join(","))
}

/// Вехи раздела, где читатель (#19): место `at` и экран — сколько знаков
/// на нём в среднем по статье (`ArticleView.screenUnits`), — в UTF-16.
/// Ответ — номер раздела среди строк оглавления (`-1` — делить нечего)
/// и его вехи со смещениями в UTF-16 и местом «40%».
fn reading_inner(address: &str, at: usize, screen: usize) -> String {
    let core = core();
    let key = address.split('#').next().unwrap_or(address);
    let Some(reading) = core
        .progress
        .iter()
        .find(|known| known.progress.address == key)
    else {
        return "{\"section\":-1}".to_owned();
    };
    let chars = |unit: usize| page::chars_of_utf16(&reading.text, unit);
    // Экран — число, а не место в тексте: знаки вне BMP (эмодзи) в нём
    // считаны по два, и на долю экрана это не влияет.
    let total = reading.progress.total();
    let Some((section, marks)) =
        reading::inner_of(&reading.contents, &reading.leads, total, chars(at), screen)
    else {
        return "{\"section\":-1}".to_owned();
    };
    let spans: Vec<(usize, usize)> = marks
        .iter()
        .map(|mark| (mark.offset, mark.offset))
        .collect();
    let units = page::utf16_offsets(&reading.text, &spans);
    let mut out = format!("{{\"section\":{section},\"marks\":[");
    for (index, (mark, (unit, _))) in marks.iter().zip(units).enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str("{\"title\":");
        json_string(&mut out, &mark.title);
        out.push_str(&format!(
            ",\"at\":{unit},\"level\":{},\"place\":",
            mark.level
        ));
        json_string(&mut out, &reading::place(mark.offset, total));
        out.push('}');
    }
    out.push_str("]}");
    out
}

/// Уход со страницы (#19): место — то, что у верха экрана; запомненная
/// страница записывается.
fn reading_leave(address: &str, top: usize, offset: i32) {
    let mut core = core();
    let key = address.split('#').next().unwrap_or(address);
    let Some(reading) = core
        .progress
        .iter_mut()
        .find(|known| known.progress.address == key)
    else {
        return;
    };
    let top = page::chars_of_utf16(&reading.text, top);
    reading.progress.set_place(top);
    let saved = reading
        .progress
        .remembered()
        .then(|| reading.progress.saved(Stamp::now(offset)));
    if let Some(saved) = saved {
        core.readings.put(saved);
    }
}

/// Настройки и набор читателя. К набору — значения на выбор с подписями:
/// подписи и вписанное руками значение — дело ядра, а не Kotlin.
fn settings() -> String {
    let settings = Settings::load();
    let chosen = settings.typography;
    let choices = |presets: &[f32], current: f32, label: fn(f32) -> String| {
        let items: Vec<String> = outline::choices(presets, current)
            .into_iter()
            .map(|value| {
                let mut out = format!("{{\"value\":{value},\"label\":");
                json_string(&mut out, &label(value));
                out.push('}');
                out
            })
            .collect();
        format!("[{}]", items.join(","))
    };
    let faces: Vec<String> = outline::Face::ALL
        .iter()
        .map(|face| {
            let mut out = format!("{{\"name\":\"{}\",\"label\":", face.name());
            json_string(&mut out, face.label());
            out.push('}');
            out
        })
        .collect();
    // Готовые наборы — кнопками над тонкой настройкой; `style` — какой
    // из них горит, -1 — набор свой.
    let styles: Vec<String> = outline::STYLES
        .iter()
        .map(|style| {
            let mut out = String::from("{\"name\":");
            json_string(&mut out, style.label());
            out.push_str(",\"note\":");
            json_string(&mut out, style.description());
            out.push_str(&format!(",\"type\":{}}}", type_json(&style.set)));
            out
        })
        .collect();
    // Тона бумаги (#53): выбранный в каждой теме и все на выбор с подписями.
    let tones = |dark: bool| {
        let items: Vec<String> = palette::Paper::choices(dark)
            .iter()
            .map(|paper| {
                let mut out = format!("{{\"name\":\"{}\",\"label\":", paper.name(dark));
                json_string(&mut out, paper.label(dark));
                out.push('}');
                out
            })
            .collect();
        format!("[{}]", items.join(","))
    };
    // Языки интерфейса — именами на них самих — и выбранный (пусто — как в системе).
    let languages: Vec<String> = crate::lang::Lang::ALL
        .iter()
        .map(|language| {
            let mut out = format!("{{\"code\":\"{}\",\"name\":", language.code());
            json_string(&mut out, language.name());
            out.push('}');
            out
        })
        .collect();
    format!(
        "{{\"language\":\"{}\",\"languages\":[{}],\"dark\":{},\"contrast\":\"{}\",\"images\":{},\"archive\":{},\"slideBar\":{},\"fullScreen\":{},\"notes\":{},\"turn\":\"{}\",\"ownUserAgent\":{},\"userAgent\":{},\
         \"paper\":\"{}\",\"darkPaper\":\"{}\",\"papers\":{},\"darkPapers\":{},\"ownColors\":{},\"type\":{},\
         \"styles\":[{}],\"style\":{},\
         \"faces\":[{}],\"sizes\":{},\"measures\":{},\"leadings\":{},\"paragraphs\":{}}}",
        settings.language.map_or("", |language| language.code()),
        languages.join(","),
        settings.dark,
        match settings.high_contrast {
            Some(true) => "high",
            Some(false) => "usual",
            None => "",
        },
        settings.images,
        settings.archive,
        settings.slide_bar,
        settings.full_screen,
        settings.notes,
        settings.turn.words().join(","),
        settings.own_user_agent,
        {
            let mut agent = String::new();
            json_string(&mut agent, &settings.user_agent);
            agent
        },
        settings.paper.name(false),
        settings.dark_paper.name(true),
        tones(false),
        tones(true),
        {
            // `{"own":…}` → только значение.
            let own = own_colors_json();
            own["{\"own\":".len()..own.len() - 1].to_owned()
        },
        type_json(&chosen),
        styles.join(","),
        chosen.style().map_or(-1, |index| index as i64),
        faces.join(","),
        choices(&outline::SIZES, chosen.size, outline::size_label),
        choices(&outline::MEASURES, chosen.measure, outline::measure_label),
        choices(&outline::LEADINGS, chosen.leading, outline::leading_label),
        choices(
            &outline::PARAGRAPHS,
            chosen.paragraphs,
            outline::paragraphs_label
        ),
    )
}

/// Набор читателя для Kotlin (`ReaderType.of`).
fn type_json(set: &outline::Type) -> String {
    format!(
        "{{\"face\":\"{}\",\"size\":{},\"measure\":{},\"leading\":{},\"justify\":{},\"paragraphs\":{}}}",
        set.face.name(),
        set.size,
        set.measure,
        set.leading,
        set.justify,
        set.paragraphs,
    )
}

fn session() -> String {
    let mut out = String::from("[");
    for (index, tab) in store::session().iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str("{\"addresses\":[");
        for (index, address) in tab.addresses.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            json_string(&mut out, address);
        }
        out.push_str(&format!(
            "],\"at\":{},\"place\":{},\"current\":{}}}",
            tab.at, tab.place, tab.current
        ));
    }
    out.push(']');
    out
}

/// Запомнить вкладки. Строка на вкладку: «текущая», место в истории,
/// место в тексте и адреса — полями через `U+001F`.
fn remember(arg: &str) {
    let tabs: Vec<store::Opened> = arg
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(FIELD);
            let current = fields.next()? == "1";
            let at = fields.next()?.parse().ok()?;
            let place = fields.next()?.parse().ok()?;
            let addresses: Vec<String> = fields
                .filter(|address| !address.is_empty())
                .map(str::to_owned)
                .collect();
            Some(store::Opened {
                addresses,
                at,
                place,
                current,
            })
        })
        .collect();
    store::remember(&tabs);
}

/// Точки входа в документацию проекта. Дюжина проб на CDN: зовётся фоном,
/// после того как страница уже на экране.
fn docs(typed: &str) -> String {
    let Ok(Address::Repo(repo)) = address::parse(typed) else {
        return "[]".to_owned();
    };
    let found = repo::documentation(&repo, UserAgent::Honest);
    let mut out = String::from("[");
    for (index, entry) in found.into_iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let target = repo::entry_address(&repo, entry.path);
        entry_json(&mut out, &entry.title, &target);
    }
    out.push(']');
    out
}

fn document(key: &str) -> Option<Document> {
    core()
        .documents
        .iter()
        .rev()
        .find(|(known, _)| known == key)
        .map(|(_, document)| document.clone())
}

fn savename(key: &str) -> String {
    let mut out = String::from("{\"name\":");
    match document(key) {
        Some(document) => json_string(&mut out, &save::suggested_name(&document)),
        None => out.push_str("null"),
    }
    out.push('}');
    out
}

/// Сохранить статью в названный файл. Файл — во временной папке
/// приложения: куда его положить у читателя, решает системный диалог,
/// и копирует туда Kotlin.
fn save(key: &str, path: &str) -> String {
    let Some(mut document) = document(key) else {
        return refused(tr("Nothing to save yet"));
    };
    // Заметки едут в файл вместе со статьёй (#39): в конце, своим разделом,
    // а их картинки (#42) — рядом с картинками статьи.
    let attached = {
        let core = core();
        let notes = core.notes.of(key);
        document.markdown = notes::appended(&document.markdown, &notes);
        save::Attached::of(&notes, &core.notes)
    };
    match save::write_with(
        std::path::Path::new(path),
        &document,
        &attached,
        UserAgent::Honest,
    ) {
        Ok(saved) => format!(
            "{{\"ok\":true,\"images\":{},\"missed\":{}}}",
            saved.images, saved.missed
        ),
        Err(error) => {
            let mut out = String::from("{\"ok\":false,\"headline\":");
            json_string(&mut out, describe(&error).headline);
            out.push('}');
            out
        }
    }
}

/// Заметки открытой страницы (#39) — для подсветки, полки и полосы: места
/// в UTF-16, как всё на телефоне. Сначала те, что нашлись, в порядке текста;
/// потерявшие цитату — в конце, `from` у них −1.
fn notes_of(address: &str) -> String {
    let core = core();
    let key = address.split('#').next().unwrap_or(address);
    let notes = core.notes.of(key);
    let text = core
        .progress
        .iter()
        .find(|known| known.progress.address == key)
        .map(|reading| reading.text.as_str());
    let mut found: Vec<(Option<(usize, usize)>, &notes::Note)> = match text {
        Some(text) => notes::place(text, &notes)
            .into_iter()
            .zip(notes.iter().copied())
            .map(|(spot, note)| (spot.place, note))
            .collect(),
        None => notes.iter().map(|note| (None, *note)).collect(),
    };
    found.sort_by_key(|(place, _)| place.map_or(usize::MAX, |(from, _)| from));
    let units: Vec<(usize, usize)> = match text {
        Some(text) => {
            let spans: Vec<(usize, usize)> = found
                .iter()
                .map(|(place, _)| place.unwrap_or((0, 0)))
                .collect();
            page::utf16_offsets(text, &spans)
        }
        None => vec![(0, 0); found.len()],
    };
    let mut out = String::from("[");
    for (index, ((place, note), (from, to))) in found.iter().zip(units).enumerate() {
        if index > 0 {
            out.push(',');
        }
        let (from, to) = match place {
            Some(_) => (from as i64, to as i64),
            None => (-1, -1),
        };
        out.push_str(&format!(
            "{{\"id\":{},\"from\":{from},\"to\":{to},\"quote\":",
            note.id
        ));
        json_string(&mut out, &notes::preview(&note.quote));
        out.push_str(",\"text\":");
        json_string(&mut out, &note.text);
        // Картинки (#42) — путями: разбирает их тот же `Core.image`.
        out.push_str(",\"pictures\":[");
        let paths: Vec<PathBuf> = note
            .pictures
            .iter()
            .filter_map(|name| core.notes.picture(name))
            .collect();
        for (index, path) in paths.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            json_string(&mut out, &path.to_string_lossy());
        }
        out.push_str("]}");
    }
    out.push(']');
    out
}

/// Картинку — в заметку (#42). Kotlin копирует выбранную в свой кэш
/// (из галереи она приходит адресом `content://`, ядро его не читает),
/// ядро уменьшает её, если она совсем большая (`media::Shrink::PHONE`:
/// копия приложения у Google — до 25 МБ на всё), и кладёт рядом с заметками.
/// Копия в кэше уходит в любом случае.
fn attach_picture(id: u64, path: &str) -> String {
    let path = std::path::Path::new(path);
    let read = std::fs::read(path);
    let _ = std::fs::remove_file(path);
    let kept = read
        .map_err(|_| notes::Unkept::Nowhere)
        .and_then(|bytes| notes::fitted(&bytes, media::Shrink::PHONE))
        .and_then(|bytes| core().notes.attach(id, &bytes));
    match kept {
        Ok(_) => "{\"ok\":true}".to_owned(),
        Err(unkept) => {
            let mut out = String::from("{\"ok\":false,\"headline\":");
            json_string(&mut out, unkept.headline());
            out.push('}');
            out
        }
    }
}

/// Выгрузить заметки (#42) в папку `dir` — страницы `address` или все,
/// если адреса нет. Имя и вид файла — `save::notes_name`; дальше, в
/// «Поделиться», его несёт Kotlin.
fn export_notes(address: &str, dir: &str) -> String {
    let core = core();
    let addresses: Vec<String> = if address.is_empty() {
        let mut addresses: Vec<String> = Vec::new();
        for note in core.notes.all().iter().rev() {
            if !addresses.contains(&note.address) {
                addresses.push(note.address.clone());
            }
        }
        addresses
    } else {
        vec![address.split('#').next().unwrap_or(address).to_owned()]
    };
    let pages: Vec<Vec<&notes::Note>> = addresses
        .iter()
        .map(|address| core.notes.of(address))
        .filter(|page| !page.is_empty())
        .collect();
    if pages.is_empty() {
        return refused(tr("No notes yet"));
    }
    let path = std::path::Path::new(dir).join(save::notes_name(&pages));
    match save::notes(&path, &pages, &core.notes) {
        Ok(saved) => {
            let mut out = String::from("{\"ok\":true,\"path\":");
            json_string(&mut out, &saved.path.to_string_lossy());
            out.push_str(&format!(",\"images\":{}}}", saved.images));
            out
        }
        Err(error) => {
            let mut out = String::from("{\"ok\":false,\"headline\":");
            json_string(&mut out, describe(&error).headline);
            out.push('}');
            out
        }
    }
}

/// Новая заметка по выделению `[from, to)` в UTF-16 (#39). Только у статьи:
/// текст страницы ядро держит там, где считает прогресс.
fn add_note(offset: i32, address: &str, from: usize, to: usize, text: &str) -> String {
    let mut core = core();
    let key = address.split('#').next().unwrap_or(address);
    let Some(reading) = core
        .progress
        .iter()
        .find(|known| known.progress.address == key)
    else {
        return refused(tr("Notes are kept for articles"));
    };
    let (from, to) = (
        page::chars_of_utf16(&reading.text, from),
        page::chars_of_utf16(&reading.text, to),
    );
    let selection = match notes::select(&reading.text, from, to) {
        Ok(selection) => selection,
        Err(refusal) => {
            let mut out = String::from("{\"ok\":false,\"headline\":");
            json_string(&mut out, refusal.headline());
            out.push('}');
            return out;
        }
    };
    let title = core
        .documents
        .iter()
        .rev()
        .find(|(known, _)| known == key)
        .map(|(_, document)| document.title.clone())
        .unwrap_or_default();
    let id = core
        .notes
        .add(key, &title, selection, text, Stamp::now(offset));
    format!("{{\"ok\":true,\"id\":{id}}}")
}

/// Картинку — себе (#38): ядро кладёт её байты в папку `dir` под именем
/// с расширением по содержимому, а в галерею, в выбранное место или
/// в «Поделиться» её несёт Kotlin. Байты — из памяти, если картинка
/// на экране; сеть — только если её уже вытеснили.
fn keep_picture(source: &str, dir: &str) -> String {
    let source = source_of(source);
    let held = match &source {
        Source::Web(url) => core().blobs.get(url),
        Source::File(_) | Source::Formula(_) => None,
    };
    let kept = save::picture(&source, held, UserAgent::Honest).and_then(|bytes| {
        let name = save::picture_name(&source, &bytes);
        let path = std::path::Path::new(dir).join(&name);
        std::fs::create_dir_all(dir).map_err(crate::error::Error::Convert)?;
        std::fs::write(&path, &bytes).map_err(crate::error::Error::Convert)?;
        let mime = save::picture_type(&bytes).map_or("application/octet-stream", |(_, mime)| mime);
        Ok((path, name, mime))
    });
    match kept {
        Ok((path, name, mime)) => {
            let mut out = String::from("{\"ok\":true,\"path\":");
            json_string(&mut out, &path.to_string_lossy());
            out.push_str(",\"name\":");
            json_string(&mut out, &name);
            out.push_str(",\"mime\":");
            json_string(&mut out, mime);
            out.push('}');
            out
        }
        Err(error) => {
            let mut out = String::from("{\"ok\":false,\"headline\":");
            json_string(&mut out, describe(&error).headline);
            out.push('}');
            out
        }
    }
}

fn source_of(source: &str) -> Source {
    if source.starts_with("http://") || source.starts_with("https://") {
        Source::Web(source.to_owned())
    } else if source.starts_with(crate::math::DRAWN) {
        Source::Formula(source.to_owned())
    } else {
        Source::File(PathBuf::from(source))
    }
}

/// Скачать или взять из кэша, затем разобрать.
fn image(source: &str, page: &str, look: Look) -> Vec<u8> {
    let source = source_of(source);
    // Страница, чья это картинка (#42): хранится навсегда — картинка
    // берётся из архива раньше сети и ложится туда, когда скачана.
    let page = address::parse(page).ok();
    let cached = match &source {
        Source::Web(url) => core().blobs.get(url),
        Source::File(_) | Source::Formula(_) => None,
    };
    // Нет в памяти — недельная копия на диске, затем архив; их тоже в память.
    let disk = Cache::open();
    let mut from_archive = false;
    let cached = cached.or_else(|| match &source {
        Source::Web(url) => disk
            .image(url)
            .or_else(|| {
                let kept = page
                    .as_ref()
                    .and_then(|page| crate::pictures::from_archive(page, url));
                from_archive = kept.is_some();
                kept
            })
            .map(|bytes| {
                let bytes = Arc::new(bytes);
                core().blobs.put(url.clone(), bytes.clone());
                bytes
            }),
        Source::File(_) | Source::Formula(_) => None,
    });
    if let (Some(page), Some(bytes), Source::Web(url)) = (&page, &cached, &source)
        && !from_archive
    {
        crate::pictures::offer(page, url, bytes);
    }
    let decoded = match cached {
        Some(bytes) => media::decode(&bytes, None, look),
        // В кэш — только то, что разобралось: битые байты хранить незачем.
        None => media::grab(&source, UserAgent::Honest).and_then(|(bytes, mime)| {
            let raster = media::decode(&bytes, mime.as_deref(), look)?;
            if let Source::Web(url) = &source {
                disk.keep_image(url, &bytes);
                if let Some(page) = &page {
                    crate::pictures::offer(page, url, &bytes);
                }
                core().blobs.put(url.clone(), Arc::new(bytes));
            }
            Ok(raster)
        }),
    };
    match decoded {
        Ok(raster) => {
            let mut out = raster.rgba;
            out.reserve_exact(13);
            out.extend_from_slice(&raster.width.to_be_bytes());
            out.extend_from_slice(&raster.height.to_be_bytes());
            out.extend_from_slice(&raster.depth.to_be_bytes());
            out.push(0);
            out
        }
        Err(error) => {
            let mut out = describe(&error).headline.as_bytes().to_vec();
            out.push(1);
            out
        }
    }
}
