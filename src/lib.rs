//! Brevier — чтение без JavaScript.
//!
//! Ядро отделено от интерфейса намеренно: markdown, извлечение, адресная
//! строка и история не знают, кто их рисует. Тулкит для рустовых GUI
//! выбирался замером — доступность против качества текста, — и смена выбора
//! должна стоить «переписать вид», а не «переписать всё».

pub mod address;
/// Вход для Android: ядро общей библиотекой плюс JNI, две функции наружу.
/// Только под Android — платформа сидит на краю, как и тулкит.
#[cfg(target_os = "android")]
pub mod android;
pub mod archive;
/// Прочитанное на неделю: страница открывается с диска, а не из сети.
/// Пишет и читает интерфейс; cli и корпус кэша не видят.
pub mod cache;
/// Проверка страницы на пригодность к чтению: `brevier --check <url>`.
/// Гоняет обычный тракт и печатает отчёт со счётом.
pub mod check;
pub mod code;
pub mod error;
pub mod extract;
pub mod failure;
/// Ленты RSS и Atom: адрес ленты открывается списком ссылок с датами,
/// а ленты, объявленные страницей, едут на полку.
pub mod feed;
pub mod fetch;
mod frames;
/// Страница, уронившая Brevier, не роняет его на каждом запуске (#57):
/// пометка на диске, пока ядро работает над страницей.
pub mod guard;
pub mod history;
/// Правила под хост — одной небольшой таблицей: площадки обсуждений,
/// поисковик, читалка книг, Wayback Machine.
pub mod hosts;
/// Текст начальной страницы. В ядре по той же причине, что и `failure`.
pub mod intro;
/// JSON в дерево — своим разбором, для JSON Feed.
pub mod json;
/// Язык интерфейса: каталоги `po/`, выбор по системе.
pub mod lang;
pub mod markdown;
pub mod math;
/// Картинки. За фичей `images`: корпусу M0 декодеры не нужны, а лишний
/// код в бинарнике про безопасность — лишняя поверхность.
#[cfg(feature = "images")]
pub mod media;
/// Глубина вложенности разметки — до разбора: глубже порога чужие
/// рекурсивные парсеры роняют процесс.
pub mod nesting;
/// Заметки к странице (#39): отметки и приписки, привязанные цитатой.
/// Считаются по тексту модели страницы, как и прогресс чтения.
#[cfg(all(feature = "images", feature = "typeset"))]
pub mod notes;
pub mod outline;
/// Архив `.zip` со статьёй читается как папка: путь внутри — продолжение
/// пути к нему. Без `save` (корпус) zip не разбираем.
pub mod packed;
/// Страница, разложенная для показа: текст, стили, ссылки, якоря, места
/// картинок и таблиц. Её рисует интерфейс — любой. Нужны и картинки
/// (откуда их брать), и типографика (переносы в прозе).
#[cfg(all(feature = "images", feature = "typeset"))]
pub mod page;
/// Цвета страницы: бумага, краска, ссылка, подсветка кода. Часть
/// типографики, а не оформления окна, — поэтому в ядре.
pub mod palette;
/// Печать: сноски-адреса, приложение с заметками, разбивка на листы.
/// Лист рисует интерфейс, решения о нём — здесь.
#[cfg(all(feature = "images", feature = "typeset"))]
pub mod paper;
/// Картинки страниц, что хранятся навсегда (#42): из архива при показе,
/// в архив — то, что уже скачано. Окну и телефону: заметки и `save` у них.
#[cfg(all(feature = "save", feature = "typeset"))]
pub mod pictures;
/// Прогресс чтения (#19): что прочитано и где остановились. Считается по
/// модели страницы, поэтому живёт рядом с ней — cli он не нужен.
#[cfg(all(feature = "images", feature = "typeset"))]
pub mod reading;
/// Режим репозитория: документация читается из репозитория напрямую.
pub mod repo;
/// Сохранение статьи на диск. За фичей `save`: zip нужен окну, не корпусу.
#[cfg(feature = "save")]
pub mod save;
/// Временная папка теста, которая убирает за собой и при панике.
#[cfg(test)]
mod scratch;
/// Что и как храним на диске: история посещённого, а дальше закладки
/// и сессия. Одно хранилище и один формат — иначе их заведётся два,
/// с разной судьбой.
pub mod store;
/// Типографика по языку: переносы и неразрывные пробелы. За фичей `typeset`
/// (её тянет `ui`): cli печатает markdown как есть, а паттерны переносов —
/// вес, не нужный ни ему, ни корпусу.
#[cfg(feature = "typeset")]
pub mod typeset;

use std::path::Path;

pub use address::Address;
pub use error::Error;
pub use extract::Link;
pub use fetch::UserAgent;
pub use history::History;
pub use markdown::Kind;

use address::{ArchivePage, Internal, Repo};
use fetch::ContentKind;
use lang::tr;

/// Прочитанный документ в том виде, в каком его показывает окно.
#[derive(Debug, Clone)]
pub struct Document {
    /// Адрес, по которому документ открыт. После редиректов — итоговый.
    pub address: Address,
    pub title: String,
    /// Тело в markdown: и переваренная веб-страница, и родной `.md`.
    pub markdown: String,
    /// Статья или список ссылок. Знать это нужно интерфейсу: список ссылок
    /// читатель открывает не для чтения, а чтобы уйти дальше.
    pub kind: Kind,
    /// Сайт отдал текст markdown-ом сам — прямо по `Accept` или по ссылке
    /// `<link rel="alternate" type="text/markdown">`. Тогда извлечения не было
    /// вовсе, и интерфейс говорит об этом строкой: читатель получил точный
    /// текст автора, а не нашу реконструкцию.
    pub served: bool,
    /// Навигация самого сайта — его меню и подвал. В текст статьи это
    /// не идёт (меню посреди прозы — дефект), но и терять его нельзя:
    /// без JS страница остаётся набором ссылок, и с главной иначе некуда
    /// пойти. Показывать решает интерфейс.
    pub site: Vec<Link>,
    /// Ленты, которые страница объявила в шапке (`<link rel="alternate"
    /// type="application/rss+xml">`). Полка показывает их группой «This site
    /// has a feed»: подписка — дело будущего, а открыть ленту можно сейчас.
    pub feeds: Vec<Link>,
    /// Язык страницы (`<html lang>`), если объявлен. Окно берёт по нему
    /// переносы; без языка их нет.
    pub lang: Option<String>,
    /// Следующая страница, если страница её назвала (`rel="next"`, #35).
    /// Под текстом — строкой «Next: …»; в сохранённый markdown не идёт:
    /// это не слова автора.
    pub next: Option<Link>,
    /// Документ — копия из архива (#8): откуда она и когда прочитана.
    /// Над текстом — строкой «Your copy, read …»; в сам файл не идёт.
    pub archived: Option<Archived>,
}

/// Откуда копия из архива и когда её прочитали.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Archived {
    /// Адрес страницы, как его показывает строка: по нему копию и узнают.
    pub source: String,
    /// Когда прочитана: «9 October 2026».
    pub read: String,
    /// Копия не своя, а снимок Wayback Machine (#9); тогда `read` — день
    /// снимка.
    pub wayback: bool,
}

/// Установить провайдер шифров. `rustls` собран без встроенного, выбираем явно;
/// вызывать один раз при старте программы.
pub fn init_crypto() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Открыть адрес.
pub fn open(address: &Address, ua: UserAgent) -> Result<Document, Error> {
    match address {
        Address::Web(url) => open_web(url, ua),
        Address::Repo(repo) => open_repo(repo, ua),
        Address::File(path) => open_file(path),
        Address::Internal(page) => open_internal(page, ua),
    }
}

/// Страница самой программы. Истории и закладкам сети не нужно, зато
/// есть диск: читаем его заново, а не из памяти окна, — так страница верна
/// и тогда, когда программа открыта дважды. Проверка ходит в сеть, как
/// `--check`, — за той страницей, которую проверяет.
fn open_internal(page: &Internal, ua: UserAgent) -> Result<Document, Error> {
    let mut archived = None;
    let (title, markdown) = match page {
        Internal::History => (tr("History").to_owned(), store::Store::open().page()),
        Internal::Bookmarks => {
            let marks = store::Marks::open();
            let copies = archive::Archive::open()
                .latest_of(marks.marks().iter().map(|mark| mark.address.as_str()));
            (tr("Bookmarks").to_owned(), marks.page(&copies))
        }
        #[cfg(all(feature = "images", feature = "typeset"))]
        Internal::Notes => {
            let notes = notes::Notes::open();
            let addresses = notes.addresses();
            let copies = archive::Archive::open().latest_of(addresses.iter().map(String::as_str));
            (tr("Your notes").to_owned(), notes.page(&copies))
        }
        // Заметки пишут окно и телефон; cli без модели страницы их не знает.
        #[cfg(not(all(feature = "images", feature = "typeset")))]
        Internal::Notes => (
            "Your notes".to_owned(),
            "# Your notes\n\nNotes live in the window and on the phone.\n".to_owned(),
        ),
        Internal::Check(None) => ("Check".to_owned(), check::about().to_owned()),
        Internal::Check(Some(url)) => {
            let report = check::check(url, ua)?;
            let host = url::Url::parse(url)
                .ok()
                .and_then(|parsed| parsed.host_str().map(str::to_owned))
                .unwrap_or_else(|| url.clone());
            (format!("Check · {host}"), report.to_markdown())
        }
        // Снимок Wayback (#9) — страница из сети, только адрес её узнаём
        // у самого Wayback. Документ — снимка, с его адресом.
        Internal::Wayback(url) => return open_web(&hosts::wayback_latest(url, ua)?, ua),
        Internal::Archive(ArchivePage::List) => {
            (tr("Archive").to_owned(), archive::Archive::open().page())
        }
        Internal::Archive(ArchivePage::Search(query)) => (
            lang::fill(tr("What you've read: {query}"), &[("query", query)]),
            archive::Archive::open().search_page(query),
        ),
        // Копия — файл как есть, шапка YAML с ним: её прячет рендерер,
        // а cli печатает ровно то, что дал бы `lz4 -d`. Откуда копия и когда
        // прочитана — отдельным полем: это строка над текстом, не текст.
        Internal::Archive(ArchivePage::Copy(path)) => match archive::Archive::open().read(path) {
            Some(copy) => {
                archived = Some(Archived {
                    source: copy.source.clone(),
                    read: archive::long_date(&copy.read),
                    wayback: false,
                });
                let title = if copy.title.is_empty() {
                    copy.source.clone()
                } else {
                    copy.title.clone()
                };
                (title, copy.markdown)
            }
            None => (
                tr("No longer kept").to_owned(),
                format!(
                    "# {}\n\n{}\n",
                    tr("No longer kept"),
                    tr("This copy is gone: a copy stays as long as its line \
                        in the [history](brevier:history), and a bookmark keeps the latest one.")
                ),
            ),
        },
    };
    Ok(Document {
        address: Address::Internal(page.clone()),
        title,
        markdown,
        // Ссылок тут список, но это не лента: читатель открыл историю
        // намеренно, и говорить ему «это список ссылок» незачем.
        kind: Kind::Article,
        served: false,
        site: Vec::new(),
        feeds: Vec::new(),
        lang: own_language(page),
        next: None,
        archived,
    })
}

/// Язык своей страницы. История и закладки написаны по-английски, а чужие
/// заголовки в них стоят пунктами списка, которые не выключаются: без
/// языка абзац над списком в наборе по ширине шёл бы дырами. Поиск, копии
/// и отчёт проверки несут чужой текст — их язык не наш.
fn own_language(page: &Internal) -> Option<String> {
    matches!(
        page,
        Internal::History | Internal::Bookmarks | Internal::Notes
    )
    .then(|| intro::lang().to_owned())
}

fn open_web(url: &str, ua: UserAgent) -> Result<Document, Error> {
    // `readable`, а не `fetch`: если страница объявила markdown-двойника,
    // читателю достаётся он — точный текст без извлечения.
    let page = fetch::readable(url, ua)?;
    let address = Address::Web(page.url.clone());

    match page.kind {
        // Родной формат и простой текст отдаём как есть: переписывать текст
        // автора незачем. Markdown сайт отдал сам — об этом скажет интерфейс.
        ContentKind::Markdown | ContentKind::Text => Ok(Document {
            title: heading_of(&page.body).unwrap_or_else(|| page.url.clone()),
            markdown: page.body,
            kind: Kind::Article,
            served: page.kind == ContentKind::Markdown,
            site: Vec::new(),
            feeds: Vec::new(),
            // Родной текст без HTML — языка мы не знаем.
            lang: None,
            next: None,
            archived: None,
            address,
        }),
        ContentKind::Html => {
            if let Some(document) = fetched_thread(&page.body, &page.url, ua) {
                return Ok(document);
            }
            // Рамка из `<noscript>` своего сайта (#68) — до разбора: дальше
            // она часть страницы.
            let framed = with_frames(&page.body, &page.url, ua);
            let mut document = from_html(&framed, &page.url)?;
            if document.kind == Kind::Article {
                append_comments(&mut document.markdown, &page.body, &page.url, ua);
            }
            Ok(document)
        }
        ContentKind::Feed => from_feed(&page.body, &page.url),
    }
}

/// Страница с рамками, которые автор положил в `<noscript>` для читателя
/// без скрипта (#68, `frames`): оглавление mdBook, список статей. Ходит
/// в сеть, поэтому — из тракта сети, как и комментарии.
pub fn with_frames<'a>(html: &'a str, url: &str, ua: UserAgent) -> std::borrow::Cow<'a, str> {
    match frames::inline(html, url, ua) {
        Some(framed) => std::borrow::Cow::Owned(framed),
        None => std::borrow::Cow::Borrowed(html),
    }
}

/// Комментарии, которые скрипт страницы приносит вторым запросом (#40,
/// Хабр): тот же запрос делаем и мы и ставим их под статьёй. Ходит в сеть,
/// поэтому зовётся из тракта сети, а не из `from_html`: HTML на руках сети
/// не трогает.
pub fn append_comments(markdown: &mut String, html: &str, url: &str, ua: UserAgent) {
    if let Some(comments) = hosts::habr::comments(url, html, ua) {
        *markdown = format!("{}\n\n{comments}", markdown.trim_end());
    }
}

/// Тред, которого в странице нет вовсе (#37, Mastodon): страница статуса без
/// скрипта пуста, а запись и ответы тот же сервер отдаёт своим API. Ходит
/// в сеть — поэтому, как и комментарии Хабра, зовётся из тракта сети,
/// а не из `from_html`.
pub fn fetched_thread(html: &str, url: &str, ua: UserAgent) -> Option<Document> {
    let (page, lang) = hosts::mastodon::thread(url, html, ua)?;
    Some(Document {
        address: Address::Web(url.to_owned()),
        title: page.title,
        markdown: page.markdown,
        kind: Kind::Article,
        served: false,
        site: page.site.unwrap_or_default(),
        feeds: Vec::new(),
        // Язык записи, а не страницы: у страницы это язык интерфейса сервера.
        lang,
        next: None,
        archived: None,
    })
}

/// Лента: список записей со ссылками и датами. Это «список ссылок», тот же
/// вид, что у главной блога, — и так же не кладётся в недельную копию:
/// ленту открывают ради нового. Лента обсуждения одной страницы — тред,
/// его читают, а не выбирают из него: это статья.
pub fn from_feed(xml: &str, url: &str) -> Result<Document, Error> {
    let parsed = feed::parse(xml, url)?;
    let thread = feed::thread(&parsed);
    let title = thread
        .as_ref()
        .filter(|thread| thread.post)
        .and_then(|_| parsed.entries.first()?.title.clone())
        .unwrap_or_else(|| parsed.title.clone());
    Ok(Document {
        address: Address::Web(url.to_owned()),
        title,
        markdown: feed::to_markdown(&parsed),
        kind: if thread.is_some() {
            Kind::Article
        } else {
            Kind::Listing
        },
        served: false,
        site: Vec::new(),
        feeds: Vec::new(),
        lang: None,
        next: None,
        archived: None,
    })
}

/// Выдача поисковика (#25): список ссылок, как у ленты, и так же не идёт
/// в недельную копию — поиск повторяют ради свежего. Загадка вместо
/// выдачи — отказ, а не пустой список: читателю надо знать, что искал
/// не он, а поисковик отказался отвечать.
pub fn from_search(html: &str, url: &str) -> Result<Document, Error> {
    let query = hosts::search_query(url).unwrap_or_default();
    let hits = match hosts::results(html) {
        hosts::Results::Hits(hits) => hits,
        hosts::Results::Nothing => Vec::new(),
        hosts::Results::Challenge => return Err(Error::SearchChallenge),
    };
    Ok(Document {
        address: Address::Web(url.to_owned()),
        title: query.clone(),
        markdown: hosts::search_markdown(&query, &hits),
        kind: Kind::Listing,
        served: false,
        site: Vec::new(),
        feeds: Vec::new(),
        lang: None,
        next: None,
        archived: None,
    })
}

/// Площадки обсуждений (#11) — Hacker News, Lobsters, Discourse: тред и списки
/// разбирает правило хоста (`hosts::discussion`), мимо извлечения.
/// Ленты, язык и следующая страница — те же, что нашёл бы общий тракт;
/// навигация сайта — правила, если оно её знает. Страница другой формы —
/// `None`, и её читает общий тракт.
pub fn from_discussion(html: &str, url: &str) -> Option<Document> {
    if !hosts::may_be_discussion(url, html) || nesting::html_too_deep(html) {
        return None;
    }
    let doc = dom_query::Document::from(html);
    let page = hosts::discussion(&doc, url)?;
    Some(Document {
        address: Address::Web(url.to_owned()),
        title: page.title,
        markdown: page.markdown,
        kind: if page.thread {
            Kind::Article
        } else {
            Kind::Listing
        },
        served: false,
        site: page.site.unwrap_or_else(|| extract::site(&doc, url)),
        feeds: feed::advertised(&doc, url),
        lang: extract::html_lang(&doc),
        next: extract::next_page(&doc, url),
        archived: None,
    })
}

/// Страница, которая уже на руках: HTML пришёл не из сети, а из stdin
/// или из файла. Адрес обязателен и здесь — по нему разворачиваются
/// относительные ссылки и решается, что это за документ.
pub fn from_html(html: &str, url: &str) -> Result<Document, Error> {
    if nesting::html_too_deep(html) {
        return Err(Error::TooDeep(nesting::MAX_DEPTH));
    }
    if hosts::search_query(url).is_some() {
        return from_search(html, url);
    }
    if let Some(document) = from_discussion(html, url) {
        return Ok(document);
    }
    let article = extract::extract(html, url)?;
    let title = article.title.clone();
    let site = article.site.clone();
    let feeds = article.feeds.clone();
    let lang = article.lang.clone();
    let next = article.next.clone();
    let reading = markdown::from_article(&article)?;

    Ok(Document {
        markdown: reading.markdown,
        kind: reading.kind,
        // HTML на руках всегда проходит извлечение: markdown-двойника ищет
        // тракт из сети (`fetch::readable`), а не этот путь.
        served: false,
        site,
        feeds,
        lang,
        next,
        title: if title.trim().is_empty() {
            url.to_owned()
        } else {
            title
        },
        address: Address::Web(url.to_owned()),
        archived: None,
    })
}

/// Файл из репозитория. Конвертации здесь нет — формат родной; вся работа
/// в том, чтобы найти файл и вернуть его ссылкам контекст репозитория.
fn open_repo(repo: &Repo, ua: UserAgent) -> Result<Document, Error> {
    // Исходники и картинки режим репозитория не показывает: это не документы.
    // Отдаём их страницей хостинга — честная деградация, а не заглушка.
    if let Some(path) = &repo.path
        && repo::target(path) == repo::Target::Other
    {
        return open_web(&repo.blob_url(path), ua);
    }

    let loaded = repo::open(repo, ua)?;
    let address = Address::Repo(Repo {
        path: Some(loaded.path.clone()),
        // Каталог остаётся каталогом и в адресной строке, и в истории:
        // иначе «назад» вернуло бы README вместо списка, из которого ушли.
        listing: loaded.kind == Kind::Listing,
        source: None,
        ..repo.clone()
    });

    Ok(Document {
        title: heading_of(&loaded.markdown)
            .unwrap_or_else(|| format!("{}/{}/{}", repo.owner, repo.name, loaded.path)),
        markdown: loaded.markdown,
        // Каталог без README приезжает списком ссылок, а не статьёй:
        // читатель открыл его, чтобы выбрать, куда идти дальше.
        kind: loaded.kind,
        // Режим репозитория — свой тракт, а не «сайт отдал markdown»:
        // об этом читатель и так знает по адресу.
        served: false,
        // У репозитория своя навигация — точки входа в документацию,
        // и их ищет окно отдельно (`seek_entries`).
        site: Vec::new(),
        feeds: Vec::new(),
        // README — родной markdown, `<html lang>` в нём нет.
        lang: None,
        next: None,
        archived: None,
        address,
    })
}

fn open_file(path: &Path) -> Result<Document, Error> {
    let bytes = packed::read(path, fetch::MAX_BODY).map_err(Error::Convert)?;
    // Сохранённый архив: статья из него, картинки — оттуда же (`packed`).
    if packed::is_archive(&bytes) {
        return open_archive(path);
    }
    // Лента на диске: скачанная, сохранённая, открытая из файлового
    // менеджера. Кодировку она называет сама, в объявлении XML.
    let decoded = feed::decode(&bytes, None);
    if feed::is_feed(&decoded) {
        let mut document = from_feed(&decoded, &path.display().to_string())?;
        document.address = Address::File(path.to_path_buf());
        return Ok(document);
    }
    // XML и JSON, которые не лента, — не текст для чтения: показывать их
    // исходником значило бы выдать разметку за статью.
    let extension = path
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase());
    if let Some(kind @ ("xml" | "rss" | "atom" | "json")) = extension.as_deref() {
        let mime = if kind == "json" {
            "application/json"
        } else {
            "application/xml"
        };
        return Err(Error::UnsupportedContentType(mime.to_owned()));
    }
    let body = String::from_utf8(bytes).map_err(|error| {
        Error::Convert(std::io::Error::new(std::io::ErrorKind::InvalidData, error))
    })?;
    let title = heading_of(&body)
        .or_else(|| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .unwrap_or_default();

    Ok(Document {
        address: Address::File(path.to_path_buf()),
        title,
        markdown: body,
        kind: Kind::Article,
        served: false,
        site: Vec::new(),
        feeds: Vec::new(),
        lang: None,
        next: None,
        archived: None,
    })
}

/// Архив со статьёй (`packed`). Одна страница — она сама, адресом внутри
/// архива: так её картинки находятся рядом с ней. Несколько (выгрузка
/// заметок) — список ссылок на них. Без markdown внутри — не страница.
#[cfg(feature = "save")]
fn open_archive(path: &Path) -> Result<Document, Error> {
    let pages = packed::pages(path).map_err(Error::Convert)?;
    match pages.as_slice() {
        [] => Err(Error::UnsupportedContentType("application/zip".to_owned())),
        [one] => open_file(&path.join(one)),
        many => {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            // Ссылка — целым адресом `file://`: относительную окно
            // и телефон развернули бы от папки архива, а не от него самого.
            let whole = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
            let mut markdown = format!("# {}\n\n", feed::heading(&name));
            for page in many {
                if let Ok(url) = url::Url::from_file_path(whole.join(page)) {
                    markdown.push_str(&format!(
                        "- [{}]({})\n",
                        feed::inline(page),
                        feed::destination(url.as_str())
                    ));
                }
            }
            Ok(Document {
                address: Address::File(path.to_path_buf()),
                title: name,
                markdown,
                kind: Kind::Listing,
                served: false,
                site: Vec::new(),
                feeds: Vec::new(),
                lang: None,
                next: None,
                archived: None,
            })
        }
    }
}

#[cfg(not(feature = "save"))]
fn open_archive(_path: &Path) -> Result<Document, Error> {
    Err(Error::UnsupportedContentType("application/zip".to_owned()))
}

/// Заголовок документа — первый `# ` в тексте.
/// Ищем в тексте после шапки YAML: строка `# …` в самой шапке — комментарий
/// YAML, а не заголовок. Нет заголовка в тексте — берём `title:` из шапки.
fn heading_of(markdown: &str) -> Option<String> {
    markdown::body(markdown)
        .lines()
        .find_map(|line| {
            line.strip_prefix("# ")
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        })
        .or_else(|| markdown::front_matter_title(markdown))
}
