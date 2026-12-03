//! Архив прочитанного (#8): копия каждой прочитанной страницы, навсегда.
//!
//! Решено в ROADMAP («The archive»): включён по умолчанию и сжат. Недельные
//! копии (`cache`) — ускорение, и живут неделю в кэше, который выбрасывают
//! не глядя; архив — данные читателя, и лежит там же, где история
//! и закладки: `$XDG_DATA_HOME/brevier/archive`. Кэш хранит документ
//! для мгновенного показа, архив — текст, который останется, когда страницы
//! в сети уже не будет.
//!
//! **Файл на страницу:** `archive/<host>/<дата>-<слаг>.md.lz4`. Внутри —
//! markdown с шапкой YAML (`title`, `source`, `read`), сжатый стандартным
//! кадром LZ4: `lz4 -d` открывает копию без Brevier, а Brevier читает
//! её же как любой `.md` — шапку он прячет, заголовок берёт из неё.
//! Между читателем и его текстом — только распаковщик, который у него уже
//! есть. Базы нет: жизнь чтения — тысячи страниц, не миллионы, и поиск
//! по ним — проход по файлам со скоростью памяти.
//!
//! **Или простым `.md`** (#43, по выбору в настройках окна): LZ4 не открывают
//! ни поиск по диску, ни Obsidian, ни другие читалки, а сжатие даёт всего
//! 1,84× (83 страницы `corpus/expected/`: 28 КБ текста на страницу против
//! 15). Выбор меняет только то, как ложатся новые копии; прежние остаются
//! какими были, и читается любая из двух. Телефон пишет сжатыми: архив там
//! в закрытой папке приложения, простой файл никому не виден, а резервной
//! копии Android вдвое теснее.
//!
//! **Что кладём** — то же, что и в недельный кэш: статью из сети или из
//! репозитория. Ленту — нет: её открывают ради нового, а не ради текста.
//! Свои страницы и локальные файлы — нет: первые и так на диске в своём
//! виде, вторые — сами себе копия.
//!
//! **Сколько живёт.** Строка истории указывает на свою копию; копия живёт,
//! пока на неё указывает история (журнал подрезается своим `KEEP`), а у
//! закладки последняя копия остаётся навсегда. Уборка — на запуске, в фоне.
//! «Забыть всё» опустошает архив вместе с журналом, кроме копий закладок:
//! закладки «забыть всё» оставляет, а с ними и обещанное; переключатель
//! в настройках перестаёт класть новое.
//!
//! **Читателю архив — не третий список** (13 октября 2026): по уборке он
//! ровно история плюс закладки, только с текстом. В меню его нет; копия —
//! ссылкой «your copy» в истории и закладках, поиск — «Search what you've
//! read». `brevier:archive` остаётся адресом.
//!
//! **Картинки** (#42) — только у страниц, что хранятся навсегда (закладки
//! и страницы с заметками): `archive/_pictures/<host>/<ключ адреса>/`, файлы
//! как есть, байт в байт (LZ4 на JPEG и PNG ничего не выигрывает), и
//! `index.tsv` — «адрес картинки ⇥ файл». Папка — у страницы, а не у копии:
//! копия каждого дня — свой файл, и папка при копии теряла бы картинки,
//! прочитанные раньше, — в тот день, когда картинки были выключены. Живёт,
//! пока жива хоть одна копия страницы. Отдельным корнем — ради резервной
//! копии Android: её правила маски не знают, а папку с префиксом исключают.
//! Новых запросов ради неё нет: кладётся то, что уже скачано (`pictures`).
//!
//! **Пишет только интерфейс**, как и историю: cli — инструмент конвейера.
//! Читать архив cli может: `brevier brevier:archive/<путь>` печатает копию
//! как есть.

use crate::lang::{fill, tr, trn};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::address::Address;
use crate::markdown::Kind;
use crate::store::{self, Stamp};
use crate::{Document, cache};

/// Хвост имени сжатой копии.
pub const COMPRESSED: &str = ".md.lz4";

/// Хвост имени копии простым текстом (#43).
pub const PLAIN: &str = ".md";

/// Как копия ложится на диск. По умолчанию — сжатой: так решено в ROADMAP
/// («on by default and compressed»).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Form {
    #[default]
    Compressed,
    Plain,
}

impl Form {
    fn extension(self) -> &'static str {
        match self {
            Form::Compressed => COMPRESSED,
            Form::Plain => PLAIN,
        }
    }

    fn other(self) -> Form {
        match self {
            Form::Compressed => Form::Plain,
            Form::Plain => Form::Compressed,
        }
    }

    /// Вид копии по имени файла; не копия — `None`. Сжатую проверяем первой:
    /// `.md.lz4` на `.md` не кончается, но порядок держит это явным.
    fn of(name: &str) -> Option<Form> {
        if name.ends_with(COMPRESSED) {
            Some(Form::Compressed)
        } else if name.ends_with(PLAIN) {
            Some(Form::Plain)
        } else {
            None
        }
    }
}

/// Имя копии: `.md.lz4` или `.md`, и ничего другого — ни адресная строка,
/// ни обход папки других файлов архивом не считают.
pub fn is_copy(name: &str) -> bool {
    Form::of(name).is_some()
}

/// Длина слага в знаках. Имя файла узнают глазами в списке каталога,
/// а не читают: полстроки заголовка хватает.
const SLUG_CHARS: usize = 60;

/// Сколько копий одной даты и одного слага, прежде чем сдаться. Разные
/// страницы под одним заголовком в один день — «News», «Live» — бывают;
/// десять — уже нет.
const SAME_NAME: usize = 10;

/// Сколько байт распаковываем, чтобы прочитать шапку. Шапка — три строки.
const HEAD_BYTES: usize = 4096;

/// Свежую копию уборка не трогает: её могли записать, пока уборка читала
/// журнал, и ссылка на неё в журнале ещё не появилась.
const GRACE: Duration = Duration::from_secs(24 * 3600);

/// Сколько найденного показывать. Дальше уточняют запрос.
const RESULTS: usize = 200;

/// Знаков текста вокруг найденного слова.
const SNIPPET_CHARS: usize = 90;

/// Папка картинок страниц (#42) — внутри архива, но не хостом: подчёркивания
/// в имени хоста не бывает.
const PICTURES: &str = "_pictures";
/// Строки «адрес картинки ⇥ файл» в папке страницы.
const PICTURES_INDEX: &str = "index.tsv";
/// Сколько картинок одной страницы храним: на страницу документации
/// со снимками экрана хватает с запасом, а фотогалерея целиком не ляжет.
pub const PICTURES_PER_PAGE: u64 = 32 * 1024 * 1024;
/// Картинка больше этого — не наша: столько же отрезает загрузка (`media`).
const PICTURE_BYTES: u64 = 8 * 1024 * 1024;

/// Картинки пишут потоки загрузки разом (по четыре на страницу): номер
/// файла и строку указателя берут по одному.
static PICTURE_WRITER: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Архив: папка с копиями. `None` — положить некуда; тогда архива нет,
/// а чтение идёт как шло.
#[derive(Debug, Clone)]
pub struct Archive {
    dir: Option<PathBuf>,
}

/// Копия, как она лежит: шапка и текст.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    /// Путь внутри архива: `<host>/<дата>-<слаг>.md.lz4` или `….md`.
    pub path: String,
    pub title: String,
    /// Адрес страницы в том виде, в каком его показывает строка Brevier.
    pub source: String,
    pub read: Stamp,
    /// Файл целиком, с шапкой: у сжатой копии — ровно то, что даст `lz4 -d`.
    pub markdown: String,
}

impl Archive {
    /// Архив на своём месте — рядом с историей (`store::data_dir`).
    pub fn open() -> Self {
        Self {
            dir: store::data_dir().map(|dir| dir.join("archive")),
        }
    }

    /// Архив в названной папке — для тестов.
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: Some(dir.into()),
        }
    }

    /// Положить сжатую копию прочитанной страницы — см. [`Archive::keep_as`].
    pub fn keep(&self, document: &Document, read: &Stamp) -> Option<String> {
        self.keep_as(document, read, Form::Compressed)
    }

    /// Положить копию прочитанной страницы в названном виде. Ответ — путь
    /// копии внутри архива: его записывает строка истории. `None` — класть
    /// нечего (лента, своя страница) или некуда.
    ///
    /// Та же страница, прочитанная в тот же день ещё раз, переписывает свою
    /// копию: имя у неё то же. В другой день — новая копия рядом: страница
    /// могла измениться, а прочитано было то, что было. Копия того же дня
    /// в другом виде уступает новой: копия дня одна, а строка журнала
    /// с прежним именем находит её через [`twin`].
    pub fn keep_as(&self, document: &Document, read: &Stamp, form: Form) -> Option<String> {
        let dir = self.dir.as_ref()?;
        if !worth_keeping(document) {
            return None;
        }
        let source = document.address.display();
        let host = host_of(&document.address)?;
        let date = date_of(read);
        let slug = slug_of(&document.title, &source);
        let text = file_text(&document.title, &source, read, &document.markdown);
        let bytes = match form {
            Form::Compressed => compress(text.as_bytes())?,
            Form::Plain => text.into_bytes(),
        };

        for number in 1..=SAME_NAME {
            let stem = if number == 1 {
                format!("{date}-{slug}")
            } else {
                format!("{date}-{slug}-{number}")
            };
            let name = format!("{stem}{}", form.extension());
            let path = dir.join(&host).join(&name);
            let other = dir
                .join(&host)
                .join(format!("{stem}{}", form.other().extension()));
            // Имя занято другой страницей, в любом из двух видов, — берём
            // следующее.
            if [&path, &other]
                .into_iter()
                .any(|file| read_head(file).is_some_and(|head| head.source != source))
            {
                continue;
            }
            cache::write_atomically(&path, &bytes);
            if !path.exists() {
                return None;
            }
            let _ = fs::remove_file(&other);
            return Some(format!("{host}/{name}"));
        }
        None
    }

    /// Копия по пути внутри архива. Путь проверяется: из адресной строки
    /// приходит что угодно, а выйти за пределы архива он не должен.
    /// Нет файла — ищем его двойника в другом виде: копию дня могли
    /// переписать иначе (#43), а журнал помнит прежнее имя.
    pub fn read(&self, path: &str) -> Option<Copy> {
        let dir = self.dir.as_ref()?;
        let (path, text) = [Some(path.to_owned()), twin(path)]
            .into_iter()
            .flatten()
            .find_map(|path| {
                let text = text_of(&dir.join(checked(&path)?))?;
                Some((path, text))
            })?;
        let head = parse_head(&text)?;
        Some(Copy {
            path,
            title: head.title,
            source: head.source,
            read: head.read,
            markdown: text,
        })
    }

    /// Последняя копия этой страницы, шапкой без текста: её предлагает
    /// страница отказа (#9). Ищем только в папке хоста — все копии страницы
    /// лежат там, и весь архив ради одной страницы не читаем. Решётка
    /// адреса не в счёт: в копию страница ложится без неё.
    pub fn latest(&self, address: &Address) -> Option<Copy> {
        let host = host_of(address)?;
        let shown = address.display();
        let source = shown.split('#').next().unwrap_or_default();
        let mut found = HashMap::new();
        self.newest_in(&host, &HashSet::from([source]), &mut found);
        found.remove(source)
    }

    /// Последние копии страниц из закладок, по адресу страницы: закладка
    /// хранит свою копию навсегда, и страница закладок на неё ссылается.
    /// Читаем папки только их хостов, каждую по разу.
    pub fn latest_of<'a>(
        &self,
        sources: impl IntoIterator<Item = &'a str>,
    ) -> HashMap<String, Copy> {
        let mut wanted: HashMap<String, HashSet<&str>> = HashMap::new();
        for source in sources {
            let source = source.split('#').next().unwrap_or_default();
            let Some(host) = crate::address::parse(source)
                .ok()
                .and_then(|address| host_of(&address))
            else {
                continue;
            };
            wanted.entry(host).or_default().insert(source);
        }
        let mut found = HashMap::new();
        for (host, sources) in &wanted {
            self.newest_in(host, sources, &mut found);
        }
        found
    }

    /// Самые свежие копии страниц `sources` в папке одного хоста.
    fn newest_in(&self, host: &str, sources: &HashSet<&str>, found: &mut HashMap<String, Copy>) {
        let Some(dir) = &self.dir else { return };
        let Ok(files) = fs::read_dir(dir.join(host)) else {
            return;
        };
        for file in files.flatten() {
            let Some(name) = file.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !is_copy(&name) {
                continue;
            }
            let Some(head) = read_head(&file.path()) else {
                continue;
            };
            if !sources.contains(head.source.as_str()) {
                continue;
            }
            let newer = found
                .get(&head.source)
                .is_none_or(|known: &Copy| moment(&head.read) > moment(&known.read));
            if newer {
                found.insert(
                    head.source.clone(),
                    Copy {
                        path: format!("{host}/{name}"),
                        title: head.title,
                        source: head.source,
                        read: head.read,
                        markdown: String::new(),
                    },
                );
            }
        }
    }

    /// С какой страницы снята копия — по одной шапке, без текста: так
    /// картинки копии (#42) находят свою страницу.
    pub fn source_of(&self, path: &str) -> Option<String> {
        let dir = self.dir.as_ref()?;
        [Some(path.to_owned()), twin(path)]
            .into_iter()
            .flatten()
            .find_map(|path| read_head(&dir.join(checked(&path)?)))
            .map(|head| head.source)
    }

    /// Папка картинок страницы (#42): по хосту и ключу адреса.
    fn pictures_dir(&self, source: &str) -> Option<PathBuf> {
        let dir = self.dir.as_ref()?;
        let source = source.split('#').next().unwrap_or_default();
        let host = crate::address::parse(source)
            .ok()
            .and_then(|address| host_of(&address))?;
        Some(dir.join(PICTURES).join(host).join(picture_key(source)))
    }

    /// Указатель папки: адрес картинки → имя файла.
    fn picture_index(folder: &Path) -> Vec<(String, String)> {
        fs::read_to_string(folder.join(PICTURES_INDEX))
            .unwrap_or_default()
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let (address, file) = line.split_once('\t')?;
                Some((store::unescape(address), file.to_owned()))
            })
            .collect()
    }

    /// Картинка страницы `source` по её адресу `url`, если она в архиве.
    pub fn picture(&self, source: &str, url: &str) -> Option<Vec<u8>> {
        let folder = self.pictures_dir(source)?;
        let (_, file) = Self::picture_index(&folder)
            .into_iter()
            .find(|(address, _)| address == url)?;
        // Имя из указателя — только имя: из папки страницы не выходит.
        if file.contains(['/', '\\']) || file.starts_with('.') {
            return None;
        }
        fs::read(folder.join(file)).ok()
    }

    /// Положить картинку страницы `source`: байты как есть, расширение —
    /// по подписи (`ext`). Уже лежит, больше `PICTURE_BYTES` или папка
    /// дошла до `PICTURES_PER_PAGE` — не кладём. Хранится ли страница
    /// навсегда, решает вызывающий (`pictures`).
    pub fn keep_picture(&self, source: &str, url: &str, bytes: &[u8], ext: &str) {
        if bytes.is_empty() || bytes.len() as u64 > PICTURE_BYTES || url.contains(['\n', '\r']) {
            return;
        }
        let Some(folder) = self.pictures_dir(source) else {
            return;
        };
        let _one = PICTURE_WRITER
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let index = Self::picture_index(&folder);
        if index.iter().any(|(address, _)| address == url) {
            return;
        }
        let held: u64 = fs::read_dir(&folder)
            .map(|files| {
                files
                    .flatten()
                    .filter_map(|file| file.metadata().ok())
                    .map(|meta| meta.len())
                    .sum()
            })
            .unwrap_or(0);
        if held + bytes.len() as u64 > PICTURES_PER_PAGE {
            return;
        }
        let ext: String = ext
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(5)
            .collect();
        let name = format!(
            "{:03}.{}",
            index.len() + 1,
            if ext.is_empty() { "bin" } else { &ext }
        );
        cache::write_atomically(&folder.join(&name), bytes);
        if !folder.join(&name).exists() {
            return;
        }
        let mut text = if index.is_empty() {
            format!(
                "# Pictures of {}, kept with its copy for good: address<TAB>file.\n",
                source.split('#').next().unwrap_or_default()
            )
        } else {
            fs::read_to_string(folder.join(PICTURES_INDEX)).unwrap_or_default()
        };
        text.push_str(&format!("{}\t{name}\n", store::escape(url)));
        cache::write_atomically(&folder.join(PICTURES_INDEX), text.as_bytes());
    }

    /// Убрать папки картинок страниц, у которых не осталось ни одной копии
    /// (`alive` — их адреса), и опустевшие папки хостов.
    fn sweep_pictures(&self, alive: &HashSet<String>) {
        let Some(dir) = &self.dir else { return };
        let root = dir.join(PICTURES);
        let keys: HashSet<String> = alive.iter().map(|source| picture_key(source)).collect();
        let Ok(hosts) = fs::read_dir(&root) else {
            return;
        };
        for host in hosts.flatten() {
            if let Ok(pages) = fs::read_dir(host.path()) {
                for page in pages.flatten() {
                    let name = page.file_name().to_string_lossy().into_owned();
                    if !keys.contains(&name) {
                        let _ = fs::remove_dir_all(page.path());
                    }
                }
            }
            let _ = fs::remove_dir(host.path());
        }
        let _ = fs::remove_dir(&root);
    }

    /// Все копии, свежие сверху: шапки без текста.
    pub fn list(&self) -> Vec<Copy> {
        let mut copies: Vec<Copy> = self
            .files()
            .into_iter()
            .filter_map(|(path, file)| {
                let head = read_head(&file)?;
                Some(Copy {
                    path,
                    title: head.title,
                    source: head.source,
                    read: head.read,
                    markdown: String::new(),
                })
            })
            .collect();
        copies.sort_by_key(|copy| std::cmp::Reverse(moment(&copy.read)));
        copies
    }

    /// Страница `brevier:archive`: все копии по дням, как история.
    pub fn page(&self) -> String {
        let mut out = format!("# {}\n\n", tr("Archive"));
        let copies = self.list();
        if copies.is_empty() {
            out.push_str(tr(
                "Nothing here yet. Every page you read is kept here, as a Markdown \
                 file, so you can read it again even when the site is gone.",
            ));
            out.push('\n');
            out.push_str(&self.footer());
            return out;
        }
        let today = Stamp::now(copies[0].read.offset).days;
        let mut day = None;
        for copy in &copies {
            if day != Some(copy.read.days) {
                if day.is_some() {
                    out.push('\n');
                }
                day = Some(copy.read.days);
                out.push_str(&format!(
                    "## {}\n\n",
                    store::name_of_day(copy.read.days, today)
                ));
            }
            out.push_str(&format!(
                "- {} {} — {}\n",
                copy.read.clock(),
                store::link(&shown_title(copy), &copy_address(&copy.path)),
                store::source_of(&copy.source),
            ));
        }
        out.push_str(&self.footer());
        out
    }

    /// Поиск по всему архиву: страницы, где есть каждое слово запроса,
    /// свежие сверху, с куском текста вокруг первого найденного.
    pub fn search(&self, query: &str) -> Vec<(Copy, String)> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let mut found = Vec::new();
        for (path, file) in self.files() {
            let Some(text) = text_of(&file) else {
                continue;
            };
            let Some(head) = parse_head(&text) else {
                continue;
            };
            // Сначала грубо, по исходнику: разбирать markdown каждой копии
            // архива ради отказа дорого. Обратная косая — экранирование,
            // в тексте статьи её нет (`foo\_bar`).
            let lower = crate::markdown::body(&text)
                .to_lowercase()
                .replace('\\', "");
            if !words.iter().all(|word| lower.contains(word.as_str())) {
                continue;
            }
            // Затем по тексту, который видел читатель: слово из адреса
            // ссылки — не находка.
            let plain = crate::markdown::plain_text(&text);
            let lower = plain.to_lowercase();
            if !words.iter().all(|word| lower.contains(word.as_str())) {
                continue;
            }
            let snippet = snippet(&plain, &words);
            found.push((
                Copy {
                    path,
                    title: head.title,
                    source: head.source,
                    read: head.read,
                    markdown: String::new(),
                },
                snippet,
            ));
        }
        found.sort_by_key(|(copy, _)| std::cmp::Reverse(moment(&copy.read)));
        found.truncate(RESULTS);
        found
    }

    /// Страница с найденным: `brevier:archive?q=…`. Читателю это не «архив»,
    /// а поиск по прочитанному — так зовётся и пункт меню; архив — где
    /// лежат копии, а не третий список рядом с историей и закладками.
    pub fn search_page(&self, query: &str) -> String {
        let query = query.trim();
        let mut out = format!(
            "# {}\n\n",
            fill(
                tr("What you've read: {query}"),
                &[("query", &escape_text(query))]
            )
        );
        let found = self.search(query);
        let said = match found.len() {
            0 => tr("None of your copies has all of these words.").to_owned(),
            1 => tr("One page.").to_owned(),
            RESULTS => trn(
                "The newest {n} page.",
                "The newest {n} pages.",
                RESULTS as u64,
            ),
            count => trn("{n} page.", "{n} pages.", count as u64),
        };
        out.push_str(&said);
        out.push('\n');
        for (copy, snippet) in &found {
            out.push_str(&format!(
                "\n## {}\n\n*{} · {}*\n",
                store::link(&shown_title(copy), &copy_address(&copy.path)),
                store::source_of(&copy.source),
                long_date(&copy.read),
            ));
            if !snippet.is_empty() {
                out.push_str(&format!("\n{snippet}\n"));
            }
        }
        out
    }

    /// Уборка: копия остаётся, если на неё указывает журнал (`kept`), или если
    /// это последняя копия страницы из закладок (`marked` — их адреса). Свежие
    /// не трогаем вовсе (`GRACE`). Пустые папки хостов убираем следом.
    pub fn prune(&self, kept: &HashSet<String>, marked: &HashSet<String>) {
        self.prune_at(kept, marked, SystemTime::now());
    }

    fn prune_at(&self, kept: &HashSet<String>, marked: &HashSet<String>, now: SystemTime) {
        self.sweep(kept, marked, |file| {
            fs::metadata(file)
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|modified| now.duration_since(modified).ok())
                .is_none_or(|age| age < GRACE)
        });
    }

    /// Убрать копии, кроме тех, на которые указывает журнал (`kept`),
    /// последних копий закладок (`marked`) и тех, что щадит `spare`.
    fn sweep(
        &self,
        kept: &HashSet<String>,
        marked: &HashSet<String>,
        spare: impl Fn(&Path) -> bool,
    ) {
        let Some(dir) = &self.dir else { return };
        let mut newest: HashMap<String, (i64, String)> = HashMap::new();
        let mut heads = Vec::new();
        for (path, file) in self.files() {
            let Some(head) = read_head(&file) else {
                continue;
            };
            if marked.contains(&head.source) {
                let when = moment(&head.read);
                let entry = newest
                    .entry(head.source.clone())
                    .or_insert((when, path.clone()));
                if when > entry.0 {
                    *entry = (when, path.clone());
                }
            }
            heads.push((path, file));
        }
        let marked_copies: HashSet<String> = newest.into_values().map(|(_, path)| path).collect();
        // Страницы, у которых копия осталась: их картинки (#42) живут.
        let mut alive = HashSet::new();
        for (path, file) in heads {
            // Журнал мог запомнить копию под именем другого вида (#43).
            let in_history =
                kept.contains(&path) || twin(&path).is_some_and(|other| kept.contains(&other));
            if in_history || marked_copies.contains(&path) || spare(&file) {
                if let Some(head) = read_head(&file) {
                    alive.insert(head.source);
                }
                continue;
            }
            let _ = fs::remove_file(&file);
        }
        self.sweep_pictures(&alive);
        if let Ok(hosts) = fs::read_dir(dir) {
            for host in hosts.flatten() {
                // Удаляется только пустая: `remove_dir` с содержимым не справится.
                let _ = fs::remove_dir(host.path());
            }
        }
    }

    /// Забыть всё: копии — такой же след прочитанного, как журнал. Кроме
    /// последних копий закладок (`marked` — их адреса): закладка обещает
    /// копию навсегда, а «забыть всё» закладки оставляет.
    pub fn forget(&self, marked: &HashSet<String>) {
        let Some(dir) = &self.dir else { return };
        if marked.is_empty() {
            let _ = fs::remove_dir_all(dir);
            return;
        }
        self.sweep(&HashSet::new(), marked, |_| false);
        // Пустой архив — пустая папка: её тоже нет.
        let _ = fs::remove_dir(dir);
    }

    /// Где лежит архив и как его читать без Brevier — подвал обеих страниц.
    fn footer(&self) -> String {
        let place = match &self.dir {
            Some(dir) => store::where_it_is(dir),
            None => tr("nowhere: there is no home folder").to_owned(),
        };
        let said = fill(
            tr(
                "These are plain files in {place}, one per page, in Markdown: a `.md` copy \
                opens in anything that reads text, and `lz4 -d` opens a `.md.lz4` one without \
                Brevier. **Search what you've read**, in the menu, looks through them all, and so \
                does `brevier:archive?q=` with your words in the address bar.",
            ),
            &[("place", &place)],
        );
        format!("\n---\n\n{said}\n")
    }

    /// Файлы копий: путь внутри архива и полный путь.
    fn files(&self) -> Vec<(String, PathBuf)> {
        let Some(dir) = &self.dir else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let Ok(hosts) = fs::read_dir(dir) else {
            return out;
        };
        for host in hosts.flatten() {
            let Some(host_name) = host.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            let Ok(files) = fs::read_dir(host.path()) else {
                continue;
            };
            for file in files.flatten() {
                let Some(name) = file.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if is_copy(&name) {
                    out.push((format!("{host_name}/{name}"), file.path()));
                }
            }
        }
        out
    }
}

/// Ключ папки картинок страницы: FNV-1a адреса, 16 знаков. Слаг не годится:
/// у двух страниц с одним заголовком он один.
fn picture_key(source: &str) -> String {
    let source = source.split('#').next().unwrap_or_default();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in source.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Адрес копии в Brevier.
pub fn copy_address(path: &str) -> String {
    format!("brevier:archive/{path}")
}

/// Годится ли документ в архив: статья из сети или из репозитория.
fn worth_keeping(document: &Document) -> bool {
    document.kind == Kind::Article && matches!(document.address, Address::Web(_) | Address::Repo(_))
}

/// Папка копии — хост страницы, без `www.`: так их и ищут глазами.
fn host_of(address: &Address) -> Option<String> {
    let external = address.external();
    let host = url::Url::parse(&external).ok()?.host_str()?.to_lowercase();
    let host = host.trim_start_matches("www.").to_owned();
    (!host.is_empty() && !host.contains(['/', '\\']) && host != "." && host != "..").then_some(host)
}

/// Дата прочтения по местным часам: `2026-10-09`.
fn date_of(read: &Stamp) -> String {
    read.text().split('T').next().unwrap_or_default().to_owned()
}

/// Слаг из заголовка: буквы и цифры любого письма, остальное — дефис.
/// Кириллица остаётся кириллицей: имя файла читает человек, а не URL.
/// Пустой заголовок — последний кусок адреса.
fn slug_of(title: &str, source: &str) -> String {
    let make = |text: &str| -> String {
        let mut slug = String::new();
        for ch in text.chars() {
            if ch.is_alphanumeric() {
                slug.extend(ch.to_lowercase());
            } else if !slug.ends_with('-') && !slug.is_empty() {
                slug.push('-');
            }
            if slug.chars().count() >= SLUG_CHARS {
                break;
            }
        }
        slug.trim_end_matches('-').to_owned()
    };
    let slug = make(title);
    if !slug.is_empty() {
        return slug;
    }
    let last = source
        .split(['?', '#'])
        .next()
        .unwrap_or(source)
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let slug = make(last);
    if slug.is_empty() {
        "page".to_owned()
    } else {
        slug
    }
}

/// Та же копия в другом виде: `хост/имя.md.lz4` ↔ `хост/имя.md`.
fn twin(path: &str) -> Option<String> {
    let form = Form::of(path)?;
    let stem = path.strip_suffix(form.extension())?;
    Some(format!("{stem}{}", form.other().extension()))
}

/// Путь внутри архива, если он законный: ровно `хост/имя.md.lz4` или
/// `хост/имя.md`, без выхода наверх и без абсолютных путей.
fn checked(path: &str) -> Option<PathBuf> {
    let mut parts = path.split('/');
    let (host, name) = (parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    // Двоеточие — тоже выход: на Windows `C:` — диск, а `имя:поток` —
    // скрытый поток файла. В имени хоста и в слаге его не бывает.
    let fine = |part: &str| {
        !part.is_empty() && part != "." && part != ".." && !part.contains(['\\', '\0', ':'])
    };
    (fine(host) && fine(name) && is_copy(name)).then(|| Path::new(host).join(name))
}

/// Текст файла: шапка YAML и markdown страницы.
fn file_text(title: &str, source: &str, read: &Stamp, markdown: &str) -> String {
    format!(
        "---\ntitle: {}\nsource: {}\nread: {}\n---\n\n{}\n",
        quoted(title),
        quoted(source),
        read.text(),
        markdown.trim_end()
    )
}

/// Строка YAML в двойных кавычках: обратная косая и кавычка экранируются,
/// перевод строки в заголовке не нужен вовсе.
fn quoted(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("\"{}\"", flat.replace('\\', r"\\").replace('"', "\\\""))
}

fn unquoted(value: &str) -> String {
    let value = value.trim();
    let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else {
        return value.to_owned();
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Шапка копии.
struct Head {
    title: String,
    source: String,
    read: Stamp,
}

fn parse_head(text: &str) -> Option<Head> {
    let rest = text.strip_prefix("---\n")?;
    let end = rest.find("\n---")?;
    let (mut title, mut source, mut read) = (String::new(), None, None);
    for line in rest[..end].lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key.trim() {
            "title" => title = unquoted(value),
            "source" => source = Some(unquoted(value)),
            "read" => read = Stamp::parse(value.trim()),
            _ => {}
        }
    }
    Some(Head {
        title,
        source: source.filter(|source| !source.is_empty())?,
        read: read?,
    })
}

/// Вид копии по имени её файла.
fn form_of(file: &Path) -> Option<Form> {
    Form::of(file.file_name()?.to_str()?)
}

/// Текст копии целиком, какого бы вида она ни была.
fn text_of(file: &Path) -> Option<String> {
    let form = form_of(file)?;
    let bytes = fs::read(file).ok()?;
    match form {
        Form::Compressed => decompress(&bytes),
        Form::Plain => String::from_utf8(bytes).ok(),
    }
}

/// Шапка файла, без чтения и распаковки всего текста.
fn read_head(file: &Path) -> Option<Head> {
    let form = form_of(file)?;
    let reader = fs::File::open(file).ok()?;
    let mut reader: Box<dyn Read> = match form {
        Form::Compressed => Box::new(lz4_flex::frame::FrameDecoder::new(reader)),
        Form::Plain => Box::new(reader),
    };
    let mut head = vec![0; HEAD_BYTES];
    let mut filled = 0;
    while filled < head.len() {
        match reader.read(&mut head[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(_) => return None,
        }
    }
    head.truncate(filled);
    // Обрезка могла прийтись на середину знака — шапке это не мешает.
    let text = String::from_utf8_lossy(&head);
    parse_head(&text)
}

fn compress(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut encoder = lz4_flex::frame::FrameEncoder::new(Vec::new());
    encoder.write_all(bytes).ok()?;
    encoder.finish().ok()
}

fn decompress(bytes: &[u8]) -> Option<String> {
    let mut decoder = lz4_flex::frame::FrameDecoder::new(bytes);
    let mut text = String::new();
    decoder.read_to_string(&mut text).ok()?;
    Some(text)
}

/// Момент прочтения в секундах от эпохи — для порядка «свежие сверху».
fn moment(read: &Stamp) -> i64 {
    read.days * 86_400 + i64::from(read.seconds) - i64::from(read.offset)
}

/// «9 October 2026».
pub fn long_date(read: &Stamp) -> String {
    let (year, month, day) = store::civil_from_days(read.days);
    store::date_text(year, month, day)
}

fn shown_title(copy: &Copy) -> String {
    if copy.title.is_empty() {
        copy.source.clone()
    } else {
        copy.title.clone()
    }
}

/// Кусок текста вокруг первого найденного слова, одной строкой, со словами
/// запроса жирным. `plain` — текст статьи без разметки
/// (`markdown::plain_text`).
fn snippet(plain: &str, words: &[String]) -> String {
    let chars: Vec<char> = plain.chars().collect();
    let lower: Vec<char> = plain.chars().flat_map(char::to_lowercase).collect();
    // Нижний регистр бывает длиннее исходного (немецкое ß в верхнем) —
    // тогда ищем по исходному и места не сверяем.
    if lower.len() != chars.len() {
        return String::new();
    }
    let lower_text: String = lower.iter().collect();
    let Some(at) = words.iter().find_map(|word| {
        lower_text
            .find(word.as_str())
            .map(|byte| lower_text[..byte].chars().count())
    }) else {
        return String::new();
    };
    let start = at.saturating_sub(SNIPPET_CHARS / 3);
    let end = (start + SNIPPET_CHARS * 2).min(chars.len());
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    let piece: String = chars[start..end].iter().collect();
    out.push_str(&bold_words(&piece, words));
    if end < chars.len() {
        out.push('…');
    }
    out
}

/// Слова запроса жирным, остальное — экранированным текстом.
fn bold_words(piece: &str, words: &[String]) -> String {
    let chars: Vec<char> = piece.chars().collect();
    let lower: Vec<char> = piece.chars().flat_map(char::to_lowercase).collect();
    if lower.len() != chars.len() {
        return escape_text(piece);
    }
    let mut marked = vec![false; chars.len()];
    for word in words {
        let needle: Vec<char> = word.chars().collect();
        if needle.is_empty() {
            continue;
        }
        let mut i = 0;
        while i + needle.len() <= lower.len() {
            if lower[i..i + needle.len()] == needle[..] {
                marked[i..i + needle.len()]
                    .iter_mut()
                    .for_each(|m| *m = true);
                i += needle.len();
            } else {
                i += 1;
            }
        }
    }
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let bold = marked[i];
        let mut j = i;
        while j < chars.len() && marked[j] == bold {
            j += 1;
        }
        let run: String = chars[i..j].iter().collect();
        if bold {
            out.push_str(&format!("**{}**", escape_text(&run)));
        } else {
            out.push_str(&escape_text(&run));
        }
        i = j;
    }
    out
}

/// Текст, который markdown не должен принять за разметку.
fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(
            ch,
            '\\' | '*' | '_' | '[' | ']' | '`' | '<' | '>' | '#' | '|' | '~'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::parse;
    use crate::scratch::Scratch;

    fn temporary(name: &str) -> Scratch {
        Scratch::new(&format!("archive-{name}"))
    }

    fn article(url: &str, title: &str, text: &str) -> Document {
        Document {
            address: parse(url).unwrap(),
            title: title.to_owned(),
            markdown: format!("# {title}\n\n{text}\n"),
            kind: Kind::Article,
            served: false,
            site: Vec::new(),
            feeds: Vec::new(),
            lang: None,
            next: None,
            archived: None,
        }
    }

    fn stamp(text: &str) -> Stamp {
        Stamp::parse(text).unwrap()
    }

    /// Копия — стандартный кадр LZ4 с markdown внутри: шапка и текст,
    /// и её путь — хост и дата со слагом.
    #[test]
    fn a_page_read_is_kept_as_compressed_markdown() {
        let dir = temporary("keep");
        let archive = Archive::at(&dir);
        let read = stamp("2026-10-09T09:36:28+02:00");
        let page = article(
            "https://www.danluu.com/keyboard-latency/",
            "Keyboard \"latency\"",
            "If you look at gaming keyboards…",
        );
        let path = archive.keep(&page, &read).expect("не положили");
        assert_eq!(path, "danluu.com/2026-10-09-keyboard-latency.md.lz4");

        let bytes = fs::read(dir.join(&path)).unwrap();
        // Магическое число кадра LZ4: `lz4 -d` его узнает.
        assert_eq!(&bytes[..4], &[0x04, 0x22, 0x4d, 0x18]);
        let text = decompress(&bytes).unwrap();
        assert!(
            text.starts_with("---\ntitle: \"Keyboard \\\"latency\\\"\"\n"),
            "{text}"
        );
        assert!(text.contains("source: \"https://www.danluu.com/keyboard-latency/\"\n"));
        assert!(text.contains("read: 2026-10-09T09:36:28+02:00\n---\n\n# Keyboard"));

        let copy = archive.read(&path).unwrap();
        assert_eq!(copy.title, "Keyboard \"latency\"");
        assert_eq!(copy.source, "https://www.danluu.com/keyboard-latency/");
        assert_eq!(copy.markdown, text);
        // Сам Brevier читает копию как обычный markdown: заголовок из шапки.
        assert_eq!(
            crate::markdown::front_matter_title(&copy.markdown).as_deref(),
            Some("Keyboard \"latency\"")
        );
    }

    /// Простая копия (#43) — тот же текст без сжатия, в `.md`: её откроет
    /// любая программа, а архив находит, читает и ищет её как сжатую.
    #[test]
    fn a_page_can_be_kept_as_plain_markdown() {
        let dir = temporary("plain-keep");
        let archive = Archive::at(&dir);
        let read = stamp("2026-10-09T09:36:28+02:00");
        let page = article(
            "https://danluu.com/keyboard-latency/",
            "Keyboard latency",
            "If you look at gaming keyboards…",
        );
        let path = archive.keep_as(&page, &read, Form::Plain).unwrap();
        assert_eq!(path, "danluu.com/2026-10-09-keyboard-latency.md");

        let text = fs::read_to_string(dir.join(&path)).unwrap();
        assert!(
            text.starts_with("---\ntitle: \"Keyboard latency\"\n"),
            "{text}"
        );
        assert_eq!(archive.read(&path).unwrap().markdown, text);
        assert_eq!(archive.list().len(), 1);
        assert_eq!(archive.search("gaming").len(), 1);
        assert_eq!(
            archive
                .latest(&parse("https://danluu.com/keyboard-latency/").unwrap())
                .unwrap()
                .path,
            path
        );
    }

    /// Копия дня одна: та же страница в тот же день, но в другом виде,
    /// заменяет прежнюю. Строка журнала с прежним именем по-прежнему ведёт
    /// к копии, и уборка её не трогает.
    #[test]
    fn a_copy_written_again_in_the_other_form_replaces_it() {
        let dir = temporary("plain-twin");
        let archive = Archive::at(&dir);
        let read = stamp("2026-10-09T09:00:00Z");
        let url = "https://danluu.com/keyboard-latency/";
        let old = archive
            .keep(&article(url, "Keyboard latency", "Old text."), &read)
            .unwrap();
        let new = archive
            .keep_as(
                &article(url, "Keyboard latency", "New text."),
                &read,
                Form::Plain,
            )
            .unwrap();
        assert_eq!(old, "danluu.com/2026-10-09-keyboard-latency.md.lz4");
        assert_eq!(new, "danluu.com/2026-10-09-keyboard-latency.md");
        assert!(!dir.join(&old).exists());
        assert_eq!(archive.list().len(), 1);

        let copy = archive.read(&old).expect("старое имя не ведёт к копии");
        assert_eq!(copy.path, new);
        assert!(copy.markdown.contains("New text."));

        let later = SystemTime::now() + Duration::from_secs(48 * 3600);
        archive.prune_at(&[old].into(), &HashSet::new(), later);
        assert!(dir.join(&new).exists());
    }

    /// Имя, занятое другой страницей в другом виде, тоже занято: её копию
    /// новая не заменяет.
    #[test]
    fn a_name_taken_in_the_other_form_is_taken() {
        let dir = temporary("plain-names");
        let archive = Archive::at(&dir);
        let monday = stamp("2026-10-05T10:00:00+02:00");
        let one = article("https://news.example.org/a/1", "Live", "first");
        let two = article("https://news.example.org/a/2", "Live", "second");
        let first = archive.keep(&one, &monday).unwrap();
        assert_eq!(
            archive.keep_as(&two, &monday, Form::Plain).unwrap(),
            "news.example.org/2026-10-05-live-2.md"
        );
        assert!(dir.join(&first).exists());
    }

    /// Странице отказа (#9) — последняя копия именно этой страницы: соседка
    /// по хосту не в счёт, решётка в адресе не мешает.
    #[test]
    fn the_latest_copy_of_a_page_is_found_by_its_address() {
        let dir = temporary("latest");
        let archive = Archive::at(&dir);
        let url = "https://danluu.com/keyboard-latency/";
        let page = article(url, "Keyboard latency", "Old text.");
        archive.keep(&page, &stamp("2026-10-01T09:00:00Z")).unwrap();
        let page = article(url, "Keyboard latency", "New text.");
        archive.keep(&page, &stamp("2026-10-07T09:00:00Z")).unwrap();
        let other = article("https://danluu.com/input-lag/", "Input lag", "…");
        archive
            .keep(&other, &stamp("2026-10-08T09:00:00Z"))
            .unwrap();

        let copy = archive
            .latest(&parse(&format!("{url}#computers")).unwrap())
            .expect("не нашли");
        assert_eq!(copy.path, "danluu.com/2026-10-07-keyboard-latency.md.lz4");
        assert_eq!(copy.read, stamp("2026-10-07T09:00:00Z"));
        assert_eq!(
            archive.latest(&parse("https://danluu.com/branch-prediction/").unwrap()),
            None
        );
        assert_eq!(
            archive.latest(&parse("https://example.org/").unwrap()),
            None
        );
    }

    /// Ленту, свои страницы и файлы не кладём.
    #[test]
    fn only_articles_from_the_web_and_repositories_are_kept() {
        let dir = temporary("worth");
        let archive = Archive::at(&dir);
        let read = stamp("2026-10-09T09:00:00Z");
        let mut listing = article("https://blog.example.org/", "Blog", "…");
        listing.kind = Kind::Listing;
        assert_eq!(archive.keep(&listing, &read), None);
        let file = article("/tmp/notes.md", "Notes", "…");
        assert_eq!(archive.keep(&file, &read), None);
        let repo = article("gh:rust-lang/book", "The Rust Book", "…");
        assert_eq!(
            archive.keep(&repo, &read).as_deref(),
            Some("github.com/2026-10-09-the-rust-book.md.lz4")
        );
    }

    /// Та же страница в тот же день — та же копия; другая страница под тем
    /// же заголовком — рядом, со своим номером; в другой день — новая копия.
    #[test]
    fn names_are_shared_only_by_the_same_page_on_the_same_day() {
        let dir = temporary("names");
        let archive = Archive::at(&dir);
        let monday = stamp("2026-10-05T10:00:00+02:00");
        let one = article("https://news.example.org/a/1", "Live", "first");
        let two = article("https://news.example.org/a/2", "Live", "second");
        let first = archive.keep(&one, &monday).unwrap();
        assert_eq!(archive.keep(&one, &monday).unwrap(), first);
        assert_eq!(
            archive.keep(&two, &monday).unwrap(),
            "news.example.org/2026-10-05-live-2.md.lz4"
        );
        let tuesday = stamp("2026-10-06T10:00:00+02:00");
        assert_eq!(
            archive.keep(&one, &tuesday).unwrap(),
            "news.example.org/2026-10-06-live.md.lz4"
        );
    }

    /// Кириллица остаётся в имени; заголовка нет — слаг из адреса.
    #[test]
    fn slugs_keep_letters_of_any_script() {
        assert_eq!(
            slug_of("Котлета по-киевски: рецепт", ""),
            "котлета-по-киевски-рецепт"
        );
        assert_eq!(
            slug_of("", "https://e.org/posts/hello-world/?x=1"),
            "hello-world"
        );
        assert_eq!(slug_of("", "https://e.org/"), "e-org");
        assert_eq!(slug_of("…", "https://e.org/!!!/"), "page");
    }

    /// Из адресной строки приходит что угодно: выйти из архива путь не должен.
    #[test]
    fn a_path_cannot_leave_the_archive() {
        let dir = temporary("escape");
        let archive = Archive::at(&dir);
        for path in [
            "../history.tsv",
            "host/../../etc/passwd.md.lz4",
            "/etc/passwd.md.lz4",
            "host/name.txt",
            "a/b/c.md.lz4",
            "..",
            "C:/notes.md.lz4",
            "example.org/x.md.lz4:hidden.md.lz4",
            "../history.md",
            "example.org/x.lz4",
        ] {
            assert!(checked(path).is_none(), "{path}");
            assert!(archive.read(path).is_none(), "{path}");
        }
        assert!(checked("example.org/2026-10-09-x.md.lz4").is_some());
        assert!(checked("example.org/2026-10-09-x.md").is_some());
    }

    /// Список — свежие сверху, по дням; поиск — все слова запроса, с куском
    /// текста, где они стоят.
    #[test]
    fn the_archive_lists_and_searches_its_copies() {
        let dir = temporary("search");
        let archive = Archive::at(&dir);
        let old = stamp("2026-10-01T08:00:00Z");
        let new = stamp("2026-10-09T08:00:00Z");
        archive.keep(
            &article(
                "https://a.example.org/x",
                "Borrow checker",
                "The borrow checker rejects this code.",
            ),
            &old,
        );
        archive.keep(
            &article(
                "https://b.example.org/y",
                "Lifetimes",
                "Lifetimes help the Borrow checker reason.",
            ),
            &new,
        );
        archive.keep(
            &article("https://c.example.org/z", "Cooking", "Nothing about Rust."),
            &new,
        );

        let list = archive.list();
        assert_eq!(
            list.iter()
                .map(|copy| copy.title.as_str())
                .collect::<Vec<_>>()[2],
            "Borrow checker"
        );
        let page = archive.page();
        assert!(page.starts_with("# Archive\n\n## "), "{page}");
        assert!(page.contains("(brevier:archive/a.example.org/2026-10-01-borrow-checker.md.lz4)"));
        assert!(page.contains("`lz4 -d`"));

        let found = archive.search("borrow CHECKER");
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].0.title, "Lifetimes");
        assert!(
            found[0].1.contains("**Borrow** **checker**"),
            "{}",
            found[0].1
        );
        assert!(archive.search("borrow cooking").is_empty());

        let results = archive.search_page("borrow checker");
        assert!(
            results.starts_with("# What you've read: borrow checker\n\n2 pages.\n"),
            "{results}"
        );
        assert!(
            archive
                .search_page("[x]")
                .starts_with("# What you've read: \\[x\\]")
        );
    }

    /// Кусок — из текста, который видел читатель, а не из исходника (#36):
    /// ни хвоста `](адрес)` от ссылки, ни обратных кавычек, ни звёздочек;
    /// слово только из адреса ссылки — не находка.
    #[test]
    fn a_snippet_is_the_text_the_reader_saw() {
        let dir = temporary("plain");
        let archive = Archive::at(&dir);
        let read = stamp("2026-10-09T08:00:00Z");
        archive.keep(
            &article(
                "https://danluu.com/keyboard-latency/",
                "Keyboard latency",
                "The only one who [publicly benchmarked keyboard latency]\
                 (http://forums.blurbusters.com/viewtopic.php?f=10&t=1836) and \
                 they only tested two keyboards. Call `poll()` *quickly*; \
                 snake\\_case stays.\n\n![A keyboard](https://example.org/k.png)\n",
            ),
            &read,
        );

        let found = archive.search("latency");
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].1,
            "…publicly benchmarked keyboard **latency** and they only tested two \
             keyboards. Call poll() quickly; snake\\_case stays."
        );
        assert!(archive.search("blurbusters").is_empty());
        assert_eq!(archive.search("snake_case").len(), 1);
    }

    /// Уборка: копия с журналом остаётся, без него — уходит, у закладки
    /// остаётся последняя копия; свежую не трогаем.
    #[test]
    fn pruning_keeps_what_history_and_bookmarks_point_to() {
        let dir = temporary("prune");
        let archive = Archive::at(&dir);
        let page = |url: &str, title: &str| article(url, title, "text");
        let a = archive
            .keep(
                &page("https://a.org/1", "Kept"),
                &stamp("2026-01-01T08:00:00Z"),
            )
            .unwrap();
        let b = archive
            .keep(
                &page("https://b.org/1", "Gone"),
                &stamp("2026-01-01T08:00:00Z"),
            )
            .unwrap();
        let older = archive
            .keep(
                &page("https://c.org/1", "Marked"),
                &stamp("2026-01-01T08:00:00Z"),
            )
            .unwrap();
        let newer = archive
            .keep(
                &page("https://c.org/1", "Marked"),
                &stamp("2026-02-01T08:00:00Z"),
            )
            .unwrap();
        let kept: HashSet<String> = [a.clone()].into();
        let marked: HashSet<String> = ["https://c.org/1".to_owned()].into();

        // Сейчас всё свежее — уборка ничего не трогает.
        archive.prune(&kept, &marked);
        assert_eq!(archive.list().len(), 4);

        // Через двое суток — уже трогает.
        let later = SystemTime::now() + Duration::from_secs(48 * 3600);
        archive.prune_at(&kept, &marked, later);
        assert!(dir.join(&a).exists());
        assert!(!dir.join(&b).exists());
        assert!(!dir.join(&older).exists());
        assert!(dir.join(&newer).exists());
        // Папка хоста без копий убрана.
        assert!(!dir.join("b.org").exists());
    }

    /// Картинки страницы (#42): кладутся байт в байт, находятся по адресу,
    /// дважды не кладутся, а сверх потолка страницы — не кладутся вовсе.
    #[test]
    fn a_kept_pages_pictures_are_found_by_their_address() {
        let dir = temporary("pictures");
        let archive = Archive::at(&dir);
        let page = "https://docs.example.org/guide#setup";
        let png = b"\x89PNG\r\n\x1a\nfirst".to_vec();
        archive.keep_picture(page, "https://cdn.example.org/a.png", &png, "png");
        archive.keep_picture(page, "https://cdn.example.org/a.png", b"other", "png");
        archive.keep_picture(
            page,
            "https://cdn.example.org/b.jpg",
            b"\xff\xd8\xffjpeg",
            "jpg",
        );
        // Решётка адреса — та же страница.
        assert_eq!(
            archive.picture(
                "https://docs.example.org/guide",
                "https://cdn.example.org/a.png"
            ),
            Some(png)
        );
        assert!(
            archive
                .picture(page, "https://cdn.example.org/b.jpg")
                .is_some()
        );
        assert_eq!(archive.picture(page, "https://cdn.example.org/c.gif"), None);
        assert_eq!(
            archive.picture(
                "https://docs.example.org/other",
                "https://cdn.example.org/a.png"
            ),
            None
        );
        let folder = archive.pictures_dir(page).unwrap();
        let names: Vec<String> = Archive::picture_index(&folder)
            .into_iter()
            .map(|(_, file)| file)
            .collect();
        assert_eq!(names, ["001.png", "002.jpg"]);

        // Больше потолка картинки — нет.
        let huge = vec![0u8; PICTURE_BYTES as usize + 1];
        archive.keep_picture(page, "https://cdn.example.org/huge.png", &huge, "png");
        assert_eq!(
            archive.picture(page, "https://cdn.example.org/huge.png"),
            None
        );
    }

    /// Картинки живут, пока жива копия страницы, и уходят вместе с последней.
    #[test]
    fn pictures_leave_with_the_last_copy_of_their_page() {
        let dir = temporary("pictures-prune");
        let archive = Archive::at(&dir);
        let page = |url: &str, title: &str| article(url, title, "text");
        let kept_url = "https://a.org/kept";
        let gone_url = "https://b.org/gone";
        let kept = archive
            .keep(&page(kept_url, "Kept"), &stamp("2026-01-01T08:00:00Z"))
            .unwrap();
        archive
            .keep(&page(gone_url, "Gone"), &stamp("2026-01-01T08:00:00Z"))
            .unwrap();
        archive.keep_picture(kept_url, "https://a.org/1.png", b"one", "png");
        archive.keep_picture(gone_url, "https://b.org/1.png", b"two", "png");

        let later = SystemTime::now() + Duration::from_secs(48 * 3600);
        archive.prune_at(&[kept].into(), &HashSet::new(), later);
        assert!(archive.picture(kept_url, "https://a.org/1.png").is_some());
        assert_eq!(archive.picture(gone_url, "https://b.org/1.png"), None);
        assert!(!dir.join(PICTURES).join("b.org").exists());

        // «Забыть всё» без закладок — и картинок нет.
        archive.forget(&HashSet::new());
        assert_eq!(archive.picture(kept_url, "https://a.org/1.png"), None);
    }

    #[test]
    fn forgetting_empties_the_archive() {
        let dir = temporary("forget");
        let archive = Archive::at(&dir);
        archive.keep(
            &article("https://a.org/1", "One", "x"),
            &stamp("2026-10-09T08:00:00Z"),
        );
        archive.forget(&HashSet::new());
        assert!(!dir.exists());
        assert!(archive.list().is_empty());
        assert!(archive.page().contains("Nothing here yet"));
    }

    /// Закладка обещает копию навсегда, а «забыть всё» закладки оставляет —
    /// значит, и их последние копии. Свежесть не в счёт: забывают сразу.
    #[test]
    fn forgetting_keeps_the_bookmarks_copies() {
        let dir = temporary("forget-marks");
        let archive = Archive::at(&dir);
        let older = archive
            .keep(
                &article("https://a.org/1", "One", "x"),
                &stamp("2026-10-01T08:00:00Z"),
            )
            .unwrap();
        let newer = archive
            .keep(
                &article("https://a.org/1", "One", "y"),
                &stamp("2026-10-09T08:00:00Z"),
            )
            .unwrap();
        let other = archive
            .keep(
                &article("https://b.org/2", "Two", "z"),
                &stamp("2026-10-09T09:00:00Z"),
            )
            .unwrap();
        archive.forget(&["https://a.org/1".to_owned()].into());
        assert!(dir.join(&newer).exists());
        assert!(!dir.join(&older).exists());
        assert!(!dir.join(&other).exists());
        assert!(!dir.join("b.org").exists());
    }

    /// Последние копии закладок: папки только их хостов, решётка не в счёт,
    /// страница без копии — без строки.
    #[test]
    fn the_latest_copies_of_bookmarks() {
        let dir = temporary("latest-of");
        let archive = Archive::at(&dir);
        archive.keep(
            &article("https://a.org/1", "One", "x"),
            &stamp("2026-10-01T08:00:00Z"),
        );
        let newer = archive
            .keep(
                &article("https://a.org/1", "One", "y"),
                &stamp("2026-10-09T08:00:00Z"),
            )
            .unwrap();
        archive.keep(
            &article("https://a.org/2", "Two", "z"),
            &stamp("2026-10-09T09:00:00Z"),
        );
        let found =
            archive.latest_of(["https://a.org/1#part", "https://c.org/3", "not an address"]);
        assert_eq!(found.len(), 1);
        assert_eq!(found["https://a.org/1"].path, newer);
        assert_eq!(
            archive
                .latest(&crate::address::parse("https://a.org/1").unwrap())
                .unwrap()
                .path,
            newer
        );
    }
}
