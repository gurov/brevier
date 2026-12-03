//! Загрузка страницы. Доверие к сертификатам делегировано ОС
//! (`rustls-platform-verifier`), своего root store в бинарнике нет —
//! проверяется одной командой: `cargo tree | grep webpki-roots` пусто.

use std::time::Duration;

use dom_query::Document;
use ureq::Agent;
use ureq::config::Config;
use ureq::http::response::Response;
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Body, ResponseExt};
use url::Url;

use crate::error::Error;
use crate::feed;

/// Потолок на тело ответа. Читалка, а не качалка: страница, не влезающая
/// в 8 МиБ, почти наверняка не статья.
pub const MAX_BODY: u64 = 8 * 1024 * 1024;

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_REDIRECTS: u32 = 10;

/// Сколько раз идём за `<meta http-equiv="refresh">`. Больше одного шага
/// в жизни почти не встречается, запас — от закольцованных страниц.
const MAX_META_REFRESH: u8 = 3;

/// Задержка, до которой считаем meta refresh редиректом, а не «страница
/// обновится через полминуты».
const META_REFRESH_MAX_DELAY: f64 = 5.0;

/// Markdown просим первым. Сайт, отдающий текст в markdown, отдаёт его точным
/// и без вёрстки вокруг — читать это лучше, чем извлекать из HTML. HTML идёт
/// следом, `q=0.9`: у кого markdown-двойника нет (почти у всех), тот вернёт
/// HTML как и прежде.
const ACCEPT: &str =
    "text/markdown, text/html;q=0.9, application/xhtml+xml;q=0.9, text/plain;q=0.8, */*;q=0.1";

/// Какой User-Agent отправляем — открытый вопрос из TODO, и он прямо двигает
/// число на гейте M0. Поэтому оба варианта живут в коде: корпус гоняется дважды,
/// а дельта между прогонами и есть цена честной политики.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UserAgent {
    /// Как есть. Часть сайтов ответит 403 через Cloudflare — это и меряем.
    #[default]
    Honest,
    /// Маскировка под браузер: серая зона и гонка вооружений навсегда.
    Browser,
}

/// Строка User-Agent, которую читатель задал сам (настройки, «For
/// developers»; мейнтейнер, 3 ноября 2026, по просьбе читателя: строка
/// `Brevier` выделяется в толпе). Окно и телефон ставят её из настроек —
/// на старте и при смене; тогда ею, а не `Brevier/0.1`, называется
/// `UserAgent::Honest`. cli и корпус её не видят: настроек они не читают,
/// а замер обязан знать, кто спрашивал.
static READERS_AGENT: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// Поставить строку читателя; `None` или пустая — снова `Brevier`. Строка
/// с невидимыми знаками заголовком не уйдёт — её не ставим вовсе.
pub fn use_readers_agent(agent: Option<&str>) {
    let agent = agent
        .map(str::trim)
        .filter(|agent| !agent.is_empty() && valid_agent(agent))
        .map(str::to_owned);
    *READERS_AGENT
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = agent;
}

/// Что сказать читателю, включившему свою строку: окно и телефон — одно.
pub const READERS_AGENT_WARNING: &str = crate::lang::marked(
    "We recommend Brevier's own User-Agent. With \
another one, sites may show pages wrongly or not at all: many tell Brevier from a browser \
by more than this line, and a browser's name on a client that is not one looks like a bot. \
Meant for developers checking how a site answers.",
);

/// Годится ли строка в заголовок: видимый ASCII и пробелы.
pub fn valid_agent(agent: &str) -> bool {
    agent
        .bytes()
        .all(|byte| byte == b' ' || byte.is_ascii_graphic())
}

impl UserAgent {
    /// Строка, которой называемся на деле: у `Honest` — своя читателя,
    /// если он её задал.
    fn header(self) -> String {
        if self == UserAgent::Honest
            && let Some(own) = READERS_AGENT
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        {
            return own;
        }
        self.as_str().to_owned()
    }

    pub fn as_str(self) -> &'static str {
        match self {
            UserAgent::Honest => "Brevier/0.1",
            UserAgent::Browser => {
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36"
            }
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "honest" => Some(UserAgent::Honest),
            "browser" => Some(UserAgent::Browser),
            _ => None,
        }
    }
}

/// Что мы вообще соглашаемся читать. Всё остальное — чужой проект:
/// PDF, картинки, видео.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentKind {
    Html,
    /// `text/markdown` (RFC 7763) — родной формат, конвертация не нужна.
    Markdown,
    Text,
    /// Лента RSS, Atom или JSON Feed. Отдают её под полудюжиной типов,
    /// а общие `application/xml` и `application/json` бывают чем угодно,
    /// поэтому решает начало тела (`feed::is_feed`), а тип — лишь повод
    /// посмотреть.
    Feed,
}

impl ContentKind {
    fn from_mime(mime: &str) -> Option<Self> {
        match mime {
            "text/html" | "application/xhtml+xml" => Some(ContentKind::Html),
            "text/markdown" | "text/x-markdown" => Some(ContentKind::Markdown),
            "text/plain" => Some(ContentKind::Text),
            "application/rss+xml"
            | "application/atom+xml"
            | "application/rdf+xml"
            | "application/xml"
            | "text/xml"
            // JSON Feed: свой тип есть, но чаще отдают просто JSON.
            | "application/feed+json"
            | "application/json" => Some(ContentKind::Feed),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct Page {
    /// URL после редиректов. Относительные ссылки разрешаются от него,
    /// а не от того, что набрал пользователь.
    pub url: String,
    pub kind: ContentKind,
    pub body: String,
    /// Сколько раз адрес переехал, прежде чем отдал страницу: переходы HTTP
    /// и `<meta http-equiv=refresh>` вместе. Читателю это стоит времени,
    /// а `--check` говорит о длинной цепочке автору.
    pub redirects: u8,
}

/// Что скачали, кроме текста. Картинку разбирает `media`, а тракт загрузки —
/// тот же, что у страниц: те же таймауты, те же корни, тот же User-Agent.
#[derive(Debug)]
pub struct Blob {
    pub url: String,
    /// Тип, как его назвал сервер. Верить ему на слово нельзя, но знать полезно.
    pub mime: String,
    pub bytes: Vec<u8>,
}

pub fn fetch(url: &str, ua: UserAgent) -> Result<Page, Error> {
    let mut target = url.to_owned();
    let mut hops = 0;
    let mut redirects = 0u8;

    loop {
        // Обрыв повторяем один раз, как браузер: иначе случайность сети
        // стоила читателю страницы.
        let mut page = match fetch_once(&target, ua) {
            Err(error) if error.was_cut_off() => fetch_once(&target, ua)?,
            other => other?,
        };
        redirects = redirects.saturating_add(page.redirects);

        match meta_refresh(&page) {
            Some(next) if hops < MAX_META_REFRESH && next != page.url => {
                hops += 1;
                redirects = redirects.saturating_add(1);
                target = next;
            }
            // Бюджет кончился или редиректа нет — отдаём что есть.
            _ => {
                page.redirects = redirects;
                return Ok(page);
            }
        }
    }
}

/// Читаемое представление страницы: то же, что [`fetch`], но если пришёл HTML,
/// объявивший markdown-двойника (`<link rel="alternate" type="text/markdown">`),
/// берём двойника — точный текст автора, которому извлечение уже не нужно.
/// Второй запрос ради этого — оправданный размен: решение «Запросы меряются
/// разумом, а не счётчиком».
///
/// Адрес остаётся исходный: читатель открывал эту страницу, а не файл рядом
/// с ней. `--check`, `--raw`, `--html`, `--links` и `--nav` сюда не ходят —
/// им нужен сам HTML, а не его замена.
pub fn readable(url: &str, ua: UserAgent) -> Result<Page, Error> {
    // Читалка книги (#20): порцию текста берём отдельным запросом, как её
    // берёт скрипт сайта.
    if let Some(part) = crate::hosts::book_part(url) {
        return book(url, part, ua);
    }
    // Хост из таблицы (`hosts`): страницу читаем её лентой. Адрес остаётся
    // тем, что открывали, — как и у markdown-двойника.
    if let Some(feed) = crate::hosts::feed_for(url) {
        match fetch(&feed, ua) {
            Ok(page) if page.kind == ContentKind::Feed => {
                return Ok(Page {
                    url: url.to_owned(),
                    ..page
                });
            }
            // Лимит — ответ про сайт целиком: страница ответила бы тем же
            // или пустой заглушкой, а читателю честнее «подождите».
            Err(Error::HttpStatus(429)) => return Err(Error::HttpStatus(429)),
            // Ленты у страницы нет (тред удалён, адрес не тот) — идём
            // за самой страницей, как шли без таблицы.
            _ => {}
        }
    }
    let page = fetch(url, ua)?;
    let Some(alternate) = alternate_markdown(&page) else {
        return Ok(page);
    };

    match fetch(&alternate, ua) {
        // Двойник обязан быть markdown; вернул сервер иное — остаёмся при HTML
        // и извлекаем как обычно.
        Ok(md) if md.kind == ContentKind::Markdown => Ok(Page {
            url: page.url,
            kind: md.kind,
            body: md.body,
            redirects: page.redirects,
        }),
        _ => Ok(page),
    }
}

/// Порция книги из читалки (`hosts::Book`): страница читалки, а в ней
/// вместо первой порции — нужная. Первую сервер кладёт в страницу сам;
/// не положил (так было до конца сентября 2026) — берём и её. Номер за
/// последней порцией — последняя, как листает и сайт. Не читалка
/// (`#bid` нет) — страница идёт как есть, обычным трактом.
fn book(url: &str, part: usize, ua: UserAgent) -> Result<Page, Error> {
    let mut page = fetch(url, ua)?;
    if page.kind != ContentKind::Html {
        return Ok(page);
    }
    let Some(mut book) = crate::hosts::Book::of(&page.body) else {
        return Ok(page);
    };
    if book.parts() == 0
        && let Some(map) = book.map_url(&page.url)
    {
        book.set_map(&fetch(&map, ua)?.body);
    }
    let part = part.min(book.parts().saturating_sub(1));
    let text = match book.part_url(&page.url, part) {
        Some(text) if part > 0 || !book.served => Some(fetch(&text, ua)?.body),
        _ => None,
    };
    page.body = crate::hosts::book_page(&page.body, url, &book, part, text.as_deref());
    Ok(page)
}

/// Скачать что-то нетекстовое: картинку. Content-type не проверяем здесь —
/// это дело того, кто заказывал: `media` умеет отличить svg от png в байтах,
/// а сервера ошибаются в заголовке чаще, чем хотелось бы.
pub fn binary(url: &str, ua: UserAgent, accept: &str, limit: u64) -> Result<Blob, Error> {
    match binary_within(url, ua, accept, limit, TIMEOUT) {
        Err(error) if error.was_cut_off() => binary_within(url, ua, accept, limit, TIMEOUT),
        other => other,
    }
}

/// То же со своим потолком времени: для ответа, который заведомо долгий
/// и которого читатель ждёт сам, нажав кнопку (список снимков Wayback, #9).
pub fn binary_within(
    url: &str,
    ua: UserAgent,
    accept: &str,
    limit: u64,
    timeout: Duration,
) -> Result<Blob, Error> {
    let parsed = target(url)?;

    let mut res: Response<Body> = agent_within(ua, accept, timeout)
        .get(parsed.as_str())
        .call()?;
    let final_url = res.get_uri().to_string();
    let mime = res
        .body()
        .mime_type()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let bytes = res.body_mut().with_config().limit(limit).read_to_vec()?;

    Ok(Blob {
        url: final_url,
        mime,
        bytes,
    })
}

fn fetch_once(url: &str, ua: UserAgent) -> Result<Page, Error> {
    let parsed = target(url)?;

    let mut res: Response<Body> = agent(ua, ACCEPT).get(parsed.as_str()).call()?;
    let status = res.status().as_u16();
    if status >= 400 {
        return Err(refusal(&mut res, status, url));
    }

    let final_url = res.get_uri().to_string();
    // В истории переходов первый адрес — сам запрос, поэтому переездов
    // на один меньше, чем адресов.
    let redirects = res
        .get_redirect_history()
        .map(|history| history.len().saturating_sub(1))
        .unwrap_or(0)
        .min(u8::MAX as usize) as u8;
    let mime = res
        .body()
        .mime_type()
        .unwrap_or("text/html")
        .to_ascii_lowercase();
    let kind = ContentKind::from_mime(&mime).ok_or(Error::UnsupportedContentType(mime.clone()))?;

    // Тело читаем байтами: кодировку страница часто называет сама, а не
    // заголовок ответа (#32), — и лента тоже, в объявлении XML.
    let charset = res.body().charset().map(str::to_owned);
    let bytes = res.body_mut().with_config().limit(MAX_BODY).read_to_vec()?;
    let (kind, body) = if kind == ContentKind::Feed {
        let body = feed::decode(&bytes, charset.as_deref());
        if crate::nesting::xml_too_deep(&body) {
            return Err(Error::TooDeep(crate::nesting::MAX_DEPTH));
        }
        // `application/xml` оказался не лентой — это не текст для чтения.
        if !feed::is_feed(&body) {
            return Err(Error::UnsupportedContentType(mime));
        }
        (kind, body)
    } else {
        let body = decode(&bytes, charset.as_deref(), kind, &final_url);
        // Ленту отдают и `text/html`, и `text/plain` (сырые файлы хостингов):
        // по телу видно, что это она.
        let kind = if feed::is_feed(&body) {
            ContentKind::Feed
        } else {
            kind
        };
        // До первого разбора: его делает уже `meta_refresh` ниже по тракту.
        let deep = match kind {
            ContentKind::Html => crate::nesting::html_too_deep(&body),
            ContentKind::Feed => crate::nesting::xml_too_deep(&body),
            _ => false,
        };
        if deep {
            return Err(Error::TooDeep(crate::nesting::MAX_DEPTH));
        }
        (kind, body)
    };

    Ok(Page {
        url: final_url,
        kind,
        body,
        redirects,
    })
}

/// Сколько тела отказа читаем, чтобы узнать в нём заслон. Заслоны Cloudflare
/// и Qrator — несколько килобайт; страница отказа, которая длиннее, — уже
/// не проверка скриптом, а чей-то текст.
const REFUSAL_BODY: u64 = 256 * 1024;

/// Ошибка вместо страницы. За 401 и 403 бывает не закрытая дверь, а заслон
/// (#51): Cloudflare («Just a moment…») и Qrator отвечают отказом, пока
/// клиент не исполнит их скрипт, а браузер читателя проходит его сам.
/// Тогда это `ScriptGate`, как и заслон со статусом 200 (#23), — читателю
/// честнее «сайт пускает только браузеры со скриптами», чем «не пустили».
/// Тело остальных отказов не читаем: в нём нет ничего, что меняет ответ.
fn refusal(res: &mut Response<Body>, status: u16, url: &str) -> Error {
    if !matches!(status, 401 | 403) {
        return Error::HttpStatus(status);
    }
    let mime = res
        .body()
        .mime_type()
        .unwrap_or("text/html")
        .to_ascii_lowercase();
    if ContentKind::from_mime(&mime) != Some(ContentKind::Html) {
        return Error::HttpStatus(status);
    }
    let charset = res.body().charset().map(str::to_owned);
    let Ok(bytes) = res
        .body_mut()
        .with_config()
        .limit(REFUSAL_BODY)
        .read_to_vec()
    else {
        return Error::HttpStatus(status);
    };
    let body = decode(&bytes, charset.as_deref(), ContentKind::Html, url);
    if !crate::nesting::html_too_deep(&body) && crate::extract::script_gate(&body, true) {
        Error::ScriptGate
    } else {
        Error::HttpStatus(status)
    }
}

/// Текст страницы из её байтов (#32).
///
/// Порядок — браузерный (HTML Standard, «encoding sniffing») без того, что
/// требует браузера: метка порядка байтов; `charset` заголовка; объявление
/// в самой странице — `<meta charset>` или `http-equiv` в первых 1024 байтах,
/// а у XHTML и ленты на руках — объявление XML; UTF-8, если байты им
/// и являются; иначе — догадка (`guess`). Старый веб чаще всего такой:
/// сервер молчит, а страница называет cp1251 или koi8-r в `<meta>`, — но
/// бывает, что молчит и она (FrontPage, IIS: spsl.nsc.ru).
///
/// Битый байт — не ошибка, а U+FFFD, как у браузера: страница в кодировке,
/// которую она назвала неверно, всё равно читается почти целиком.
pub fn decode(bytes: &[u8], charset: Option<&str>, kind: ContentKind, url: &str) -> String {
    let named = |label: &str| encoding_rs::Encoding::for_label(label.trim().as_bytes());
    let header = charset.and_then(named);
    let inside = || {
        if kind != ContentKind::Html {
            return None;
        }
        let encoding = prescan(bytes)
            .or_else(|| feed::declared(bytes))
            .and_then(|label| named(&label))?;
        // Так велит стандарт: объявление, сделанное ASCII-байтами, не может
        // говорить правду о UTF-16, а `x-user-defined` — это windows-1252.
        Some(
            if encoding == encoding_rs::UTF_16LE || encoding == encoding_rs::UTF_16BE {
                encoding_rs::UTF_8
            } else if encoding == encoding_rs::X_USER_DEFINED {
                encoding_rs::WINDOWS_1252
            } else {
                encoding
            },
        )
    };
    let encoding = header.or_else(inside).unwrap_or_else(|| {
        // Недописанный последний знак — обрыв тела, а не другая кодировка.
        match std::str::from_utf8(bytes) {
            Err(error) if error.error_len().is_some() => guess(bytes, url),
            _ => encoding_rs::UTF_8,
        }
    });
    // `decode` сам смотрит на метку порядка байтов, и она старше всего.
    encoding.decode(bytes).0.into_owned()
}

/// Сколько байт от первого не-ASCII читает догадка: десятки тысяч букв.
const GUESS_FROM: usize = 256 * 1024;

/// Кодировка страницы, что не назвала её и не UTF-8, — по частотам пар
/// букв (chardetng, как Firefox с 2020 года): стандарт такую догадку
/// разрешает, а его умолчание, windows-1252, — это умолчание браузера
/// с английским интерфейсом; русский браузер берёт cp1251 и показывает
/// такую страницу верно. Домен — подсказка: на `.ru` короткий текст скорее
/// кириллица. UTF-8 детектору уже не предлагаем — байты его не прошли.
///
/// Детектор небыстрый (5 МБ/с на компьютере: 8 МиБ — полторы секунды),
/// а частотам хватает и куска: ASCII до первого иного байта он пропускает
/// сам, дальше читаем `GUESS_FROM` байт.
fn guess(bytes: &[u8], url: &str) -> &'static encoding_rs::Encoding {
    let tld = Url::parse(url).ok().and_then(|url| {
        let domain = url.domain()?.trim_end_matches('.').to_ascii_lowercase();
        let tld = domain.rsplit('.').next()?.to_owned();
        // Что-то кроме строчных ASCII — паника детектора, а не подсказка.
        (!tld.is_empty()
            && tld
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'))
        .then_some(tld)
    });
    let start = encoding_rs::Encoding::ascii_valid_up_to(bytes);
    let end = bytes.len().min(start + GUESS_FROM);
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    // Кусок — не конец потока: недописанный знак на срезе не ошибка.
    detector.feed(&bytes[..end], end == bytes.len());
    detector.guess(
        tld.as_deref().map(str::as_bytes),
        chardetng::Utf8Detection::Deny,
    )
}

/// Кодировка из `<meta>` в первых 1024 байтах страницы: `charset="…"` или
/// `http-equiv="Content-Type" content="text/html; charset=…"`. Разбор
/// грубее стандартного, но тех же правил: теги ищутся вне комментариев,
/// регистр не важен, кавычки любые или никаких.
fn prescan(bytes: &[u8]) -> Option<String> {
    // Байты как Latin-1: позиции совпадают с байтовыми, а всё, что нужно
    // найти, — ASCII.
    let head: String = bytes[..bytes.len().min(1024)]
        .iter()
        .map(|&byte| char::from(byte).to_ascii_lowercase())
        .collect();
    let mut at = 0;
    while let Some(found) = head[at..].find('<') {
        let rest = &head[at + found..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            let end = comment.find("-->")?;
            at += found + 4 + end + 3;
            continue;
        }
        at += found + 1;
        let Some(tag) = rest.strip_prefix("<meta") else {
            continue;
        };
        if !tag.starts_with(|ch: char| ch.is_ascii_whitespace() || ch == '/') {
            continue;
        }
        let tag = &tag[..tag.find('>').unwrap_or(tag.len())];
        let attributes = attributes(tag);
        let value = |name: &str| {
            attributes
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        };
        if let Some(charset) = value("charset") {
            return Some(charset.to_owned());
        }
        if value("http-equiv") == Some("content-type")
            && let Some(content) = value("content")
            && let Some((_, charset)) = content.split_once("charset")
            && let Some(charset) = charset.trim_start().strip_prefix('=')
        {
            let charset = charset.trim_start().trim_matches(['"', '\'']);
            let end = charset
                .find(|ch: char| ch == ';' || ch == '"' || ch == '\'' || ch.is_ascii_whitespace())
                .unwrap_or(charset.len());
            return Some(charset[..end].to_owned());
        }
    }
    None
}

/// Атрибуты тега парами «имя — значение»: значение в любых кавычках или без.
fn attributes(tag: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut rest = tag;
    loop {
        rest = rest.trim_start_matches(|ch: char| ch.is_ascii_whitespace() || ch == '/');
        let end = rest
            .find(|ch: char| ch.is_ascii_whitespace() || ch == '=' || ch == '/')
            .unwrap_or(rest.len());
        if end == 0 {
            return found;
        }
        let name = rest[..end].to_owned();
        rest = rest[end..].trim_start();
        let Some(after) = rest.strip_prefix('=') else {
            found.push((name, String::new()));
            continue;
        };
        let after = after.trim_start();
        let (value, tail) = match after.chars().next() {
            Some(quote @ ('"' | '\'')) => {
                let inner = &after[1..];
                let close = inner.find(quote).unwrap_or(inner.len());
                (&inner[..close], inner.get(close + 1..).unwrap_or(""))
            }
            _ => {
                let close = after
                    .find(|ch: char| ch.is_ascii_whitespace())
                    .unwrap_or(after.len());
                (&after[..close], &after[close..])
            }
        };
        found.push((name, value.to_owned()));
        rest = tail;
    }
}

/// Что отправляем серверу. Схема проверяется здесь, и здесь же отрезается
/// решётка: якорь — дело читателя, серверу его не показывают, а в строке
/// запроса он ломает разбор адреса.
fn target(url: &str) -> Result<Url, Error> {
    let mut parsed = Url::parse(url).map_err(|_| Error::BadUrl(url.to_owned()))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => return Err(Error::UnsupportedScheme(other.to_owned())),
    }
    parsed.set_fragment(None);
    Ok(parsed)
}

/// Страница-редирект: `<meta http-equiv="refresh" content="0; url=...">`.
///
/// Так живут переехавшие адреса — blog.rust-lang.org отдаёт такую страницу
/// на старых ссылках. Без этого шага читатель получает «статью» из одной
/// строчки «Click here», причём с кодом 0: и корпус, и человек считают,
/// что всё хорошо.
fn meta_refresh(page: &Page) -> Option<String> {
    if page.kind != ContentKind::Html || !contains_ignore_case(&page.body, "http-equiv") {
        return None;
    }

    let document = Document::from(page.body.as_str());
    let base = Url::parse(&page.url).ok()?;

    for node in document.select("meta[http-equiv]").nodes() {
        let equiv = node.attr("http-equiv").unwrap_or_default();
        if !equiv.trim().eq_ignore_ascii_case("refresh") {
            continue;
        }
        let Some(content) = node.attr("content") else {
            continue;
        };
        if let Some(target) = parse_refresh(&content)
            && let Ok(absolute) = base.join(target)
        {
            return Some(absolute.to_string());
        }
    }
    None
}

/// markdown-двойник страницы: `<link rel="alternate" type="text/markdown" href>`
/// в шапке. Сайты начали отдавать точный текст в markdown, и это ровно то,
/// о чём просит манифест; если ссылка есть, [`readable`] по ней и идёт.
fn alternate_markdown(page: &Page) -> Option<String> {
    if page.kind != ContentKind::Html || !contains_ignore_case(&page.body, "alternate") {
        return None;
    }

    let document = Document::from(page.body.as_str());
    let base = Url::parse(&page.url).ok()?;

    for node in document.select("link[rel][type][href]").nodes() {
        let rel = node.attr("rel").unwrap_or_default();
        if !rel
            .split_whitespace()
            .any(|token| token.eq_ignore_ascii_case("alternate"))
        {
            continue;
        }
        let mime = node.attr("type").unwrap_or_default();
        if !mime.trim().eq_ignore_ascii_case("text/markdown") {
            continue;
        }
        let Some(href) = node.attr("href") else {
            continue;
        };
        if let Ok(absolute) = base.join(href.trim()) {
            return Some(absolute.to_string());
        }
    }
    None
}

/// `0; url=/new/place` → `/new/place`. Задержку длиннее
/// [`META_REFRESH_MAX_DELAY`] игнорируем: это не переезд, а автолистание.
fn parse_refresh(content: &str) -> Option<&str> {
    let (delay, rest) = content.split_once(';')?;
    let delay: f64 = delay.trim().parse().ok()?;
    if delay > META_REFRESH_MAX_DELAY {
        return None;
    }

    let rest = rest.trim_start();
    if !contains_ignore_case(rest, "url") {
        return None;
    }
    let value = rest.split_once('=')?.1.trim();
    let value = value.trim_matches(|c| c == '\'' || c == '"').trim();

    (!value.is_empty()).then_some(value)
}

fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

/// Агент для страниц: статус ответа `fetch_once` смотрит сам — за отказом
/// бывает заслон, и его тело нужно прочесть (#51).
fn agent(ua: UserAgent, accept: &str) -> Agent {
    config(ua, accept, TIMEOUT)
        .http_status_as_error(false)
        .build()
        .new_agent()
}

fn agent_within(ua: UserAgent, accept: &str, timeout: Duration) -> Agent {
    config(ua, accept, timeout).build().new_agent()
}

fn config(
    ua: UserAgent,
    accept: &str,
    timeout: Duration,
) -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    let tls = TlsConfig::builder()
        // Никогда не трогать disable_verification, даже временно.
        .root_certs(RootCerts::PlatformVerifier)
        .build();

    Config::builder()
        .user_agent(ua.header())
        .accept(accept)
        .tls_config(tls)
        .max_redirects(MAX_REDIRECTS)
        // Цепочку переходов меряет `--check`; стоит это список адресов
        // на запрос, а не запрос.
        .save_redirect_history(true)
        .timeout_global(Some(timeout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_with_parameters_is_recognised() {
        // ureq отдаёт mime_type() уже без `; charset=...`, но регистр бывает любой.
        assert_eq!(ContentKind::from_mime("text/html"), Some(ContentKind::Html));
        assert_eq!(ContentKind::from_mime("application/pdf"), None);
    }

    /// «Привет» в cp1251 и в koi8-r.
    const CP1251: &[u8] = &[0xcf, 0xf0, 0xe8, 0xe2, 0xe5, 0xf2];
    const KOI8: &[u8] = &[0xf0, 0xd2, 0xc9, 0xd7, 0xc5, 0xd4];

    fn page(head: &str, text: &[u8]) -> Vec<u8> {
        let mut bytes = format!("<html><head>{head}</head><body><p>").into_bytes();
        bytes.extend_from_slice(text);
        bytes.extend_from_slice(b"</p></body></html>");
        bytes
    }

    fn read(bytes: &[u8], charset: Option<&str>) -> String {
        decode(bytes, charset, ContentKind::Html, "https://e.com/")
    }

    #[test]
    fn a_page_names_its_encoding_in_meta() {
        let html = read(&page(r#"<meta charset="windows-1251">"#, CP1251), None);
        assert!(html.contains("<p>Привет</p>"), "{html}");
        let html = read(&page("<META CHARSET=koi8-r>", KOI8), None);
        assert!(html.contains("<p>Привет</p>"), "{html}");
    }

    #[test]
    fn the_older_http_equiv_form_counts_too() {
        let head = r#"<meta http-equiv="Content-Type" content="text/html; charset=koi8-r">"#;
        assert!(read(&page(head, KOI8), None).contains("Привет"));
        let head = "<meta content='text/html;charset=windows-1251' http-equiv='content-type'>";
        assert!(read(&page(head, CP1251), None).contains("Привет"));
    }

    #[test]
    fn the_header_outranks_the_page_and_a_byte_order_mark_outranks_both() {
        // Сервер прав, страница ошиблась: верим серверу, как браузер.
        let bytes = page(r#"<meta charset="koi8-r">"#, CP1251);
        assert!(read(&bytes, Some("windows-1251")).contains("Привет"));
        // Метка UTF-8 — старше заголовка.
        let mut bytes = b"\xef\xbb\xbf".to_vec();
        bytes.extend_from_slice(&page("", "Привет".as_bytes()));
        assert!(read(&bytes, Some("windows-1251")).contains("Привет"));
    }

    #[test]
    fn a_meta_in_a_comment_or_past_1024_bytes_is_not_read() {
        // Прочитанный koi8-r испортил бы cp1251; не прочитан — решает догадка.
        let head = r#"<!-- <meta charset="koi8-r"> -->"#;
        assert!(read(&page(head, CP1251), None).contains("Привет"));
        let head = format!("<title>{}</title><meta charset=koi8-r>", "x".repeat(1100));
        assert!(read(&page(&head, CP1251), None).contains("Привет"));
    }

    #[test]
    fn a_page_that_says_nothing_is_utf8_if_it_can_be_and_never_an_error() {
        assert!(read(&page("", "Привет".as_bytes()), None).contains("Привет"));
        // Обрыв посреди знака — всё ещё UTF-8.
        let cut = &"Привет".as_bytes()[..5];
        assert!(read(cut, None).starts_with("Пр"));
        // Не UTF-8 и не названа — догадка, а не отказ.
        assert_eq!(read(b"caf\xe9 au lait", None), "café au lait");
    }

    #[test]
    fn a_page_that_says_nothing_and_is_not_utf8_is_guessed() {
        let text = "Старые страницы часто молчат о своей кодировке, \
                    и читалке остаётся угадать её по самим буквам.";
        for encoding in [encoding_rs::WINDOWS_1251, encoding_rs::KOI8_R] {
            let (bytes, _, _) = encoding.encode(text);
            let html = read(&page("", &bytes), None);
            assert!(html.contains(text), "{}: {html}", encoding.name());
        }
        // Домен подсказывает, когда слов мало: без него «шарф» — иврит.
        let (scarf, _, _) = encoding_rs::WINDOWS_1251.encode("шарф");
        let short = |url| decode(&scarf, None, ContentKind::Markdown, url);
        assert_eq!(short("https://www.spsl.nsc.ru/"), "шарф");
        assert_eq!(short("https://e.RU./x"), "шарф");
        assert_ne!(short("https://e.com/"), "шарф");
    }

    #[test]
    fn a_strange_host_is_no_hint_and_no_panic() {
        let bytes = page("", CP1251);
        // Нелатинский домен — уже в Punycode, его и получает детектор.
        let urls = [
            "",
            "not a url",
            "https://127.0.0.1/",
            "https://[::1]/",
            "file:///x.html",
            "https://пример.рф/",
        ];
        for url in urls {
            decode(&bytes, None, ContentKind::Html, url);
        }
    }

    #[test]
    fn markdown_is_not_searched_for_meta() {
        // Метатег в markdown — пример в тексте, а не объявление.
        let text = b"Example: <meta charset=\"koi8-r\">\n\n\xd0\x9f\xd1\x80\xd0\xb8";
        assert!(decode(text, None, ContentKind::Markdown, "https://e.com/").ends_with("При"));
    }

    fn html_page(body: &str) -> Page {
        Page {
            url: "https://e.com/old/page.html".to_owned(),
            kind: ContentKind::Html,
            body: body.to_owned(),
            redirects: 0,
        }
    }

    #[test]
    fn meta_refresh_is_followed_and_resolved() {
        let page = html_page(r#"<meta http-equiv="Refresh" content="0; url=/new/place">"#);
        assert_eq!(
            meta_refresh(&page).as_deref(),
            Some("https://e.com/new/place")
        );
    }

    #[test]
    fn quoted_and_spaced_refresh_targets() {
        let page = html_page(r#"<meta http-equiv="refresh" content="2 ; URL='https://x.org/a'">"#);
        assert_eq!(meta_refresh(&page).as_deref(), Some("https://x.org/a"));
    }

    #[test]
    fn slow_refresh_is_not_a_redirect() {
        // «Страница обновится через полминуты» — не переезд, читателю не мешает.
        let page = html_page(r#"<meta http-equiv="refresh" content="30; url=/loop">"#);
        assert_eq!(meta_refresh(&page), None);
    }

    #[test]
    fn other_meta_tags_are_left_alone() {
        let page = html_page(r#"<meta http-equiv="content-type" content="text/html"><p>текст</p>"#);
        assert_eq!(meta_refresh(&page), None);
    }

    #[test]
    fn alternate_markdown_link_is_found_and_resolved() {
        let page = html_page(r#"<link rel="alternate" type="text/markdown" href="page.md">"#);
        assert_eq!(
            alternate_markdown(&page).as_deref(),
            Some("https://e.com/old/page.md")
        );
    }

    #[test]
    fn a_non_markdown_alternate_is_ignored() {
        // Фид — тоже `alternate`, но не наш формат.
        let page = html_page(r#"<link rel="alternate" type="application/rss+xml" href="/f.xml">"#);
        assert_eq!(alternate_markdown(&page), None);
    }

    #[test]
    fn the_fragment_never_reaches_the_server() {
        let asked = target("https://e.com/a/b?q=1#place").unwrap();
        assert_eq!(asked.as_str(), "https://e.com/a/b?q=1");
    }

    #[test]
    fn non_http_schemes_are_refused() {
        let err = fetch("gemini://example.com/", UserAgent::Honest).unwrap_err();
        assert!(matches!(err, Error::UnsupportedScheme(s) if s == "gemini"));
    }
}
