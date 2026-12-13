//! Извлечение основного содержимого — порт Mozilla Readability.
//!
//! Это самое хрупкое место продукта: сайты меняют разметку, эвристики протухают.
//! Поэтому вывод отсюда фиксируется в корпусе эталонов и служит базой
//! регрессионных тестов на всю жизнь проекта.

use std::collections::{HashMap, HashSet};

use dom_query::{Document, NodeRef};
use dom_smoothie::{Config, Readability, ReadabilityError};
use url::Url;

use crate::error::Error;

pub struct Article {
    pub title: String,
    pub byline: Option<String>,
    /// Когда статья опубликована, как её назвала сама страница
    /// (`article:published_time`, JSON-LD). Нужна `--check`: дату, которую
    /// извлечение не нашло, читатель не увидит.
    pub published: Option<String>,
    /// Очищенный HTML статьи. Относительные ссылки уже развёрнуты в абсолютные.
    pub content_html: String,
    /// Миниатюры записей: адрес ссылки → адрес картинки внутри неё.
    /// Собраны со всей страницы, до извлечения; подставляются обратно
    /// только в ленте — см. [`thumbs`].
    pub thumbs: HashMap<String, String>,
    /// Лента страницы — если страница оказалась лентой, а извлечение
    /// принесло из неё одну карточку. HTML с абсолютными адресами,
    /// см. [`listing`].
    pub listing_html: Option<String>,
    /// Сноски статьи, снятые с дерева до конвертации, — см. [`notes`].
    pub notes: Notes,
    /// Навигация самого сайта: то, что лежит в его шапке, меню и подвале.
    /// Не текст статьи и в него не идёт — см. [`site`].
    pub site: Vec<Link>,
    /// Ленты, объявленные в шапке, — см. [`crate::feed::advertised`].
    pub feeds: Vec<Link>,
    /// Язык страницы из `lang` на `<html>`, если он объявлен. Нужен окну
    /// для переносов (`typeset`); без него переносов нет, и `--check` про
    /// это говорит. Разбор по элементам (`lang` на абзаце) — на будущее.
    pub lang: Option<String>,
    /// Следующая страница, которую назвала сама страница, — см. [`next_page`].
    pub next: Option<Link>,
    /// Страница объявила себя этой самой статьёй — см. [`claims_article`].
    /// Тогда заголовки-анонсы в ней — витрина рядом со статьёй, а не лента.
    pub claims_article: bool,
}

/// Строка навигации: подпись и адрес.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub title: String,
    pub address: String,
}

/// Сноски статьи в едином виде.
///
/// Тела лежат html-ом, а не markdown-ом, намеренно: перевод в markdown —
/// работа конвертера, и делать её дважды в двух модулях незачем.
#[derive(Debug, Clone, Default)]
pub struct Notes {
    /// id цели → номер сноски. Номера идут в порядке первой ссылки
    /// в тексте, а не в порядке списка в конце: читателю сноска
    /// встречается там.
    pub numbers: HashMap<String, usize>,
    /// Тела сносок: `bodies[0]` — сноска номер один.
    pub bodies: Vec<String>,
}

/// Сколько карточек делают страницу лентой.
///
/// Восемь, а не три: три карточки бывают и в хвосте статьи («читайте ещё»),
/// и шесть бывают — у spectrum.ieee.org ровно шесть. Лента же начинается
/// от десятка: у habr их девятнадцать, у блога на главной — десять.
const MIN_CARDS: usize = 8;

/// Какую долю ленты может занимать извлечённое, чтобы считаться записью
/// из неё, а не статьёй, к которой ленту приложили сбоку.
///
/// Замер 11 сентября 2026, шесть страниц: у ленты habr извлечённое — 17%
/// от суммы карточек, у статьи spectrum с шестью анонсами — 73%,
/// у stratechery — 75%, у alistapart — 400%. Порог посередине пустоты.
const CARD_SHARE: f32 = 0.4;

/// Сколько заголовков делают корень сайта главной, а не страницей с парой
/// анонсов: столько же, сколько карточек — ленту.
const MIN_HEADLINES: usize = 8;

/// Заголовок — не короче этого, в знаках и в словах: «Weather», «Sport»,
/// «Read more», «Все новости» — пункты меню и кнопки, а не заголовки.
const HEADLINE_CHARS: usize = 20;
const HEADLINE_WORDS: usize = 4;

/// Путь статьи длиннее этого: `/news/`, `/world/europe` — разделы, а не статьи.
const ARTICLE_PATH: usize = 12;

/// Столько цифр подряд — уже номер статьи, а не год, и короткий путь
/// (`/news/298077` у The Insider) статьёй быть не мешает.
const ARTICLE_NUMBER: usize = 5;

/// Сегмент такой длины из букв вперемешку с цифрами — идентификатор
/// статьи: `/news/articles/cm2d6x11l6pko` у BBC, `/article/846619b2879d`.
const ARTICLE_ID: usize = 8;

/// До этого размера картинка — значок, а не изображение. Где именно
/// это значит «выбросить», решает место: см. [`deicon`].
const ICON_PX: u32 = 48;

/// Сколько шагов наверх искать язык блока кода: `<code>` внутри `<pre>`
/// внутри обёртки.
const LANG_DEPTH: usize = 3;

/// Короче этого абзац для сверки не годится: по трём словам не отличить
/// один абзац от другого.
const KEY_WORDS: usize = 6;

/// По скольким знакам начала узнаём абзац. Извлечение текст абзаца
/// не переписывает, поэтому начала хватает.
const KEY_LEN: usize = 60;

/// Короче этого выпавший абзац не возвращаем: это подпись, дата
/// или обрезок интерфейса, а не проза.
const ORPHAN_WORDS: usize = 8;

/// А из врезки — только настоящий текст. Замер 11 сентября 2026: во врезках
/// лежат и абзацы статьи (сноски и вставки Фаулера, 43–97 слов), и рекламные
/// блюрбы (alistapart, nngroup, smashing — 10–36 слов). Ни `aside`,
/// ни доля ссылок их не различают, а длина различает.
const ASIDE_WORDS: usize = 40;

/// Куда абзац попадает не как часть статьи: во врезку, в подвал, в меню,
/// в форму, в подпись к картинке.
const ASIDE_TAGS: [&str; 5] = ["aside", "footer", "nav", "form", "figure"];

/// Заголовок длиннее этого — не заголовок, а абзац, которому забыли сменить
/// тег: такие попадаются в старой вёрстке, и возвращать их незачем.
const HEAD_CHARS: usize = 120;

/// Всё, что бывает заголовком раздела.
const HEAD_TAGS: &str = "h1, h2, h3, h4, h5, h6";

/// Чем бывает тело сноски. Только блок: ссылка-номер ведёт и на `<sup>`
/// в самом тексте — так устроена обратная ссылка у википедии, — а телом
/// сноски `<sup>` не бывает нигде.
const NOTE_TAGS: [&str; 6] = ["li", "p", "dd", "div", "td", "blockquote"];

/// Длиннее этого номер сноски не бывает: три знака — это 999, а дальше
/// начинается не сноска, а год или сумма.
const NOTE_DIGITS: usize = 3;

/// Лента, снятая с исходного дерева: её html и её же текст — по тексту
/// потом решают, лента это или статья с витриной в хвосте.
struct Listing {
    html: String,
    /// Текст ленты целиком: извлечённое должно лежать внутри неё, иначе
    /// это статья, а лента — виджет сбоку от неё.
    text: String,
    /// Сколько текста в записях. Складывается по карточкам, а не берётся
    /// у ленты: между карточками лежит и обвязка, которая в счёт не идёт.
    weight: usize,
    cards: usize,
}

/// Чем скрипт отправляет браузер дальше: перезагрузка, переход, замена адреса,
/// отправка формы.
const GATE_MOVES: [&str; 6] = [
    "location.replace(",
    "location.reload(",
    "location.assign(",
    "location.href",
    "location =",
    // Скрипт решает задачку и отправляет форму (reddit с ноября 2026).
    "requestSubmit(",
];

/// Видимого текста у заслона нет или почти нет: «проверяем браузер…».
const GATE_TEXT: usize = 200;

/// Статьи не нашлось — но, может быть, и страницы не было: вместо неё
/// заслон (#23). Такой ответ не винит страницу в пустоте, а называет причину.
fn empty(html: &str) -> Error {
    if script_gate(html, false) {
        Error::ScriptGate
    } else {
        Error::EmptyExtraction
    }
}

/// Заслон ли это, а не страница (#23, #51). Признак по форме, а не по сайту:
/// видимого текста нет, а скрипт перезагружает страницу или уводит дальше —
/// обычно поставив куку, чтобы проверить, что клиент исполняет скрипты.
///
/// `refused` — ответ пришёл отказом, 401 или 403. Тогда хватает и внешнего
/// скрипта: заслон Qrator — пустое тело и один `<script src>`, без
/// перезагрузки в самой странице. Со статусом 200 так выглядит и обычное
/// приложение на скриптах (`<div id=root>` и бандл) — его пустым и зовём;
/// отказ же говорит, что за скриптом не страница, а проверка.
pub fn script_gate(html: &str, refused: bool) -> bool {
    let doc = Document::from(html);
    let checks = doc.select("script").iter().any(|script| {
        let code = script.text();
        GATE_MOVES.iter().any(|call| code.contains(call)) || (refused && script.has_attr("src"))
    });
    if !checks {
        return false;
    }
    doc.select("script, style, noscript, template").remove();
    doc.select("body").text().trim().chars().count() < GATE_TEXT
}

pub fn extract(html: &str, url: &str) -> Result<Article, Error> {
    if crate::nesting::html_too_deep(html) {
        return Err(Error::TooDeep(crate::nesting::MAX_DEPTH));
    }
    let cfg = Config::default();

    // Тулбар снимка Wayback (#9) — не страница: у короткой страницы
    // Readability брал его строку для печати вместе с текстом.
    let html = match crate::hosts::wayback_snapshot(url) {
        Some(_) => crate::hosts::without_wayback_toolbar(html),
        None => std::borrow::Cow::Borrowed(html),
    };
    let html = html.as_ref();
    let doc = Document::from(html);
    // Первым: остальные проходы должны видеть статью на её месте.
    unstream(&doc);
    deicon(&doc);
    formulas(&doc);
    // mdBook прячет служебные строки примера, сайт показывает их по кнопке.
    doc.select("pre .boring").remove();
    // Запасной текст Video.js: «To view this video please enable JavaScript…».
    doc.select(".vjs-no-js").remove();
    icon_words(&doc);
    spaced_credits(&doc);
    crate::markdown::code_in_pre(&doc);
    keep_lang(&doc);
    keep_verse_class(&doc);
    unglue(&doc);
    unprint(&doc);
    unbutton(&doc);
    unpermalink(&doc);
    ingredients_as_text(&doc);
    drop_caps(&doc);
    skipped_blocks(&doc);
    crate::hosts::without_wiki_edits(&doc);
    drop_broken_ld(&doc);
    // Снять до извлечения: `Readability` документ перебирает и чистит,
    // и половины картинок после него в дереве уже нет.
    let thumbs = thumbs(&doc, url);
    let navigation = site(&doc, url);
    let feeds = crate::feed::advertised(&doc, url);
    let next = next_page(&doc, url);
    let listing = listing(&doc, url);
    let front = front(url);
    let mut headlines = match &front {
        Some(Front::Home) => headlines(&doc, url, "/"),
        Some(Front::Section(path)) => headlines(&doc, url, path),
        None => Vec::new(),
    };
    let chrome = chrome(&doc, url);
    // Язык страницы — до того, как `Readability` заберёт документ себе.
    let lang = html_lang(&doc);
    // rustdoc (#11): статья у него в известном месте, угадывать её незачем.
    if let Some(page) = crate::hosts::rustdoc::read(&doc) {
        // Ссылки разворачивала бы Readability; без неё — сами.
        let (content_html, notes) = lift_notes(absolute_html(&page.html, url));
        return Ok(Article {
            title: page.title,
            byline: None,
            published: None,
            content_html,
            thumbs,
            listing_html: None,
            notes,
            site: navigation,
            feeds,
            next,
            lang,
            claims_article: false,
        });
    }
    // `<link>` и `<style>` посреди абзаца ничего не показывают, но Readability,
    // собирая абзац после двойного `<br>`, на них останавливается: у Wikisource
    // строфа рвалась на строке с номером (TemplateStyles кладёт их туда, #21).
    // Только в `<p>`: те, что между блоками, сдвигали ей выбор на главных
    // (у eluniversal пропадали заголовки колонок).
    doc.select("p link, p style").remove();
    // До копии: заглушка с настоящим адресом, и `restore` вернул бы её как сироту.
    noscript_twins(&doc);
    readable_sources(&doc);
    crate::hosts::with_dw_pictures(&doc);
    // Копия — под сверку с извлечённым: `Readability` документ забирает себе
    // и чистит на месте, а сироты ищутся в исходном дереве (см. `restore`).
    let source = doc.clone();
    // После копии: иначе `restore` принял бы за сирот картинки, которые
    // `Readability` выбросила как дубли карточек (главная eldiario.es).
    unlazy(&doc);

    let mut readability =
        Readability::with_document(doc, Some(url), Some(cfg)).map_err(|e| match e {
            ReadabilityError::BadDocumentURL => Error::BadUrl(url.to_owned()),
            _ => Error::EmptyExtraction,
        })?;

    let article = readability.parse().map_err(|_| empty(html))?;

    if article.content.trim().is_empty() {
        return Err(empty(html));
    }
    // Взяла обвязку при статье в `<main>` (#64) — заново, из одного `<main>`.
    // Заголовок, автор и дата остаются от первого прохода: JSON-LD и подпись
    // бывают и вне `<main>`. Главную с заголовками не трогаем: обвязку там
    // заменит их список (`front_page`), а лента карточек из `<main>` грязнее
    // его — склеенные рубрики, «Читать», заглушки картинок (forbes.ru).
    let content_html = headlines
        .is_empty()
        .then(|| chrome_instead_of_main(&source, &article.content))
        .flatten()
        .and_then(|main| {
            unlazy(&main);
            Readability::with_document(main, Some(url), Some(Config::default()))
                .ok()?
                .parse()
                .ok()
        })
        .map(|main| main.content.to_string())
        .filter(|content| !content.trim().is_empty())
        .unwrap_or_else(|| article.content.to_string());
    let content_html = relinked(content_html);

    let claim = claims_article(&source, url, &article.title);
    let claims_article = claim.is_some();
    // Страница, которая объявила себя этой статьёй, не лента, даже если
    // статья лежит среди карточек: у aawsat и openDemocracy под ней уже
    // подгружены следующие статьи, и найденная Readability выглядела одной
    // из них. Кроме случая, когда объявленный текст статьи вдвое длиннее
    // найденного: тогда Readability взяла обрывок (у El Comercio — тизер
    // над платной частью в 718 слов), а лента его хотя бы показывает целиком.
    let fragment = claim.is_some_and(|body| {
        body > 2 * squeeze(&Document::from(content_html.as_str()).text())
            .split_whitespace()
            .count()
    });
    let listing_html = listing
        .filter(|listing| (!claims_article || fragment) && listing.holds(&content_html))
        .map(|listing| listing.html);
    // Сироты возвращаем только в статью: в ленте абзацев статьи нет,
    // а решение «лента или статья» принято по строгому содержимому.
    let restored = listing_html
        .is_none()
        .then(|| restore(&source, &content_html, url, &article.title, claims_article))
        .flatten();
    // Раздел — списком, только если показанное короче самих заголовков:
    // значит, Readability нашла обвязку (подвал у mobile-review), а не
    // текст. Статья с колонкой ссылок вглубь своего адреса длиннее их,
    // лента карточек с подводками — тоже, и она богаче списка; у CNET её
    // возвращают сироты, поэтому мерим с ними.
    if let Some(Front::Section(_)) = front {
        let titles: usize = headlines
            .iter()
            .map(|link| link.title.split_whitespace().count())
            .sum();
        let shown = listing_html
            .as_deref()
            .or(restored.as_deref())
            .unwrap_or(&content_html);
        if words(shown) >= titles {
            headlines.clear();
        }
    }
    // Главная и раздел: заголовки, которых извлечение не донесло, — списком.
    let listing_html =
        front_page(&headlines, listing_html.as_deref().unwrap_or(&content_html)).or(listing_html);
    let content_html = match restored {
        Some(restored) if listing_html.is_none() => restored,
        _ => content_html,
    };

    // Навигация — из готового текста, а не из страницы до извлечения:
    // Readability должна видеть страницу как есть, иначе у неё меняется
    // выбор заголовка (sive.rs держит имя сайта в `<h1>` внутри `<nav>`).
    let content_html = unnav(&content_html, &chrome);

    // Стих — после того, как Readability выбрала область статьи, не до
    // него (#21). Отдать ей готовые `<p>` заранее значит подсунуть чужой
    // счёт: рядом со случайными тегами `<v>`/`<z>`, которые сами по себе
    // почти не весят, свежие абзацы перетягивают кандидата на себя —
    // ровно так на ilibrary.ru пропадало целиком «Предисловие» перед
    // стихом, лежащее в соседнем узле дерева. Стих поэтому собирается
    // здесь, уже в границах, которые определила сама Readability.
    let content_html = verse_html(&content_html);

    // Заглавная картинка — последней добавкой и только в статью без единой
    // своей: в ленте карточки несут миниатюры сами.
    let content_html = match &listing_html {
        Some(_) => content_html,
        None => with_cover(&source, content_html, url),
    };

    // Сноски снимаем последними: к этому времени статья собрана целиком,
    // вместе с вернувшейся прозой, и ссылка со своей целью наконец лежат
    // в одном дереве.
    let (content_html, notes) = lift_notes(content_html);

    let title = heading_title(&source, &article.title).unwrap_or_else(|| article.title.to_string());
    // Автор с именем самой страницы — повтор строкой ниже: так подписывают
    // личные сайты («OpenKacper» в `<title>` и в `rel=author` подвала, #64).
    let same = |byline: &str| squeeze(byline).to_lowercase() == squeeze(&title).to_lowercase();
    let byline = article.byline.filter(|b| names_someone(b) && !same(b));
    Ok(Article {
        title,
        byline,
        published: article.published_time.filter(|p| !p.trim().is_empty()),
        content_html,
        thumbs,
        listing_html,
        notes,
        site: navigation,
        feeds,
        next,
        lang,
        claims_article,
    })
}

/// Главное место страницы, как его назвал автор.
const MAIN: &str = "main, [role=main]";

/// Обвязка страницы: шапка, меню, подвал, колонка сбоку — и их роли ARIA.
const CHROME: &str = "footer, header, nav, aside, [role=contentinfo], [role=banner], \
                      [role=navigation], [role=complementary]";

/// Readability взяла обвязку, а статья лежит в `<main>` (#64). Ответ —
/// страница, у которой в `<body>` остался один `<main>`: из неё извлекать заново.
///
/// Readability судит по длине и запятым абзацев, а не по разметке, и у короткой
/// статьи абзац подвала бывает длиннее всех её собственных. Тогда читатель
/// получал подвал: на личном сайте — «Created at… Made by… CC BY-SA» вместо
/// «Introduction / Welcome there!», у Коммерсанта — строки «© АО „Коммерсантъ“…
/// Роскомнадзор…» вместо заметки в три абзаца, у almanar — подписку на
/// рассылку из меню в шапке. А где у страницы главное, автор сказал сам.
///
/// Узко с двух сторон. Взятое лежит целиком в обвязке — `<footer>`, `<header>`,
/// `<nav>`, `<aside>` вне `<main>` и `<article>` (шапка и подвал внутри
/// `<article>` — её собственные). Сверяем словами, а не узлами: Readability
/// перестраивает дерево и уносит из него подпись автора. И `<main>` на странице
/// один, не внутри обвязки и несёт слова, которых в обвязке нет. Вернуть
/// `<main>` как есть нельзя — рядом со статьёй там бывают лента, кнопки
/// и формы, а чистить их — работа той же Readability.
fn chrome_instead_of_main(source: &Document, content: &str) -> Option<Document> {
    fn tokens(text: &str) -> HashSet<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect()
    }
    let within = |node: &NodeRef, sel: &str| node.ancestors_it(None).any(|up| up.is(sel));

    let mains: Vec<NodeRef> = source
        .select(MAIN)
        .nodes()
        .iter()
        .filter(|node| !within(node, MAIN))
        .copied()
        .collect();
    let [main] = mains.as_slice() else {
        return None;
    };
    if within(main, CHROME) {
        return None;
    }

    let mut chrome = HashSet::new();
    for node in source.select(CHROME).nodes() {
        if !within(node, "main, [role=main], article") {
            chrome.extend(tokens(&node.text()));
        }
    }
    let taken = tokens(&Document::from(content).text());
    if taken.is_empty() || !taken.is_subset(&chrome) {
        return None;
    }

    let page = source.clone();
    let body = page.select("body");
    body.set_html(main.html());
    let own = page.clone();
    own.select("script, style, noscript, template").remove();
    if tokens(&own.select("body").text()).is_subset(&chrome) {
        return None;
    }
    Some(page)
}

/// Заголовок из `<h1>`, когда `<title>` — тот же заголовок с хвостом сайта
/// («<details> HTML details disclosure element - HTML | MDN»).
///
/// Хвост умеет срезать и `markdown::dedup_title`, но только сверяясь
/// с `<h1>` в тексте статьи, а Readability его часто оставляет снаружи —
/// у MDN он в шапке над статьёй. Сверяемся с единственным `<h1>` страницы:
/// он должен быть началом `<title>` и кончаться на разделителе.
fn heading_title(source: &Document, title: &str) -> Option<String> {
    const TAILS: [&str; 6] = [" | ", " — ", " – ", " · ", " :: ", " - "];
    let h1 = source.select("h1");
    if h1.length() != 1 {
        return None;
    }
    let heading = squeeze(&h1.text());
    if heading.chars().count() < 12 {
        return None;
    }
    let lower = title.to_lowercase();
    let prefix = heading.to_lowercase();
    // Хвост — имя сайта: короче самого заголовка. Иначе `<h1>` — это имя
    // сайта, а за разделителем — заголовок статьи («Сайт | Статья»).
    TAILS
        .iter()
        .find_map(|tail| lower.strip_prefix(&format!("{prefix}{tail}")))
        .is_some_and(|rest| {
            let rest = rest.chars().count();
            rest < heading.chars().count() && rest <= 60
        })
        .then_some(heading)
}

/// Объявила ли страница себя той статьёй, которую мы извлекли.
///
/// Признак — JSON-LD schema.org: `NewsArticle`, `Article`, `BlogPosting`
/// и их родня. Его ставит почти любое издание, потому что по нему Google
/// строит карточку, — это стандарт, а не вёрстка сайта. Решает он три
/// вещи: правило «три заголовка-ссылки — это лента» (`markdown::strip_teasers`)
/// и «извлечено одно из карточек» (`listing`) статью лентой не объявляют —
/// статья с блоком «читайте ещё» посередине (NPR, Metro, i, El Tiempo)
/// иначе становилась списком ссылок; и `restore` ищет её начало выше
/// первого взятого абзаца. Замер 9 октября 2026 по новостным сайтам:
/// списком ошибочно называлось 16 статей из 712, у 13 из них JSON-LD
/// есть и заголовок в нём совпадает.
///
/// Узко с трёх сторон, и каждая поймана на главных: объявление
/// **одно** (eltiempo и bluradio кладут на главную 159 и 49 `NewsArticle` —
/// по одному на анонс, и заголовок одного из них совпадает с тем, что
/// вытащила Readability); его `headline` совпадает с заголовком статьи;
/// адрес — не корень сайта (jungefreiheit и telesur объявляют статьёй саму
/// главную с именем сайта в `headline`). `og:type` для этого не годится:
/// `article` стоит у 23 главных из 236.
///
/// Ответ — `Some(слов в articleBody)`, если объявила (ноль, когда текста
/// в объявлении нет), и `None`, если нет.
fn claims_article(doc: &Document, url: &str, title: &str) -> Option<usize> {
    let root = Url::parse(url).is_ok_and(|url| matches!(url.path(), "" | "/"));
    if root {
        return None;
    }
    let mut headlines: Vec<String> = Vec::new();
    let mut body = 0;
    for script in doc.select("script[type='application/ld+json']").nodes() {
        let Some(value) = crate::json::parse(script.text().trim()) else {
            continue;
        };
        for item in ld_items(&value) {
            if !is_article_type(item) {
                continue;
            }
            let headline = item.text("headline").or_else(|| item.text("name"));
            // Сущности HTML внутри JSON — обычное дело: i пишет одно и то же
            // объявление дважды, тире в одном `–`, в другом `&#8211;`.
            let headline = Document::from(format!("<p>{}</p>", headline.unwrap_or_default()));
            let headline = plain_words(&headline.select("p").text());
            if !headlines.contains(&headline) {
                headlines.push(headline);
            }
            let words = item
                .text("articleBody")
                .map_or(0, |text| text.split_whitespace().count());
            body = body.max(words);
        }
    }
    let [headline] = headlines.as_slice() else {
        return None;
    };
    let title = plain_words(title);
    let same = !headline.is_empty()
        && !title.is_empty()
        && (title.contains(headline) || headline.contains(&title));
    same.then_some(body)
}

/// Верхние объекты JSON-LD: сам документ, элементы массива и `@graph`.
/// Глубже не идём: там анонсы (`ItemList` главной) и автор статьи.
fn ld_items(value: &crate::json::Value) -> Vec<&crate::json::Value> {
    let top: Vec<&crate::json::Value> = match value {
        crate::json::Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    let mut items = Vec::new();
    for item in top {
        items.push(item);
        if let Some(graph) = item.get("@graph") {
            items.extend(graph.as_array());
        }
    }
    items
}

/// `Article`, `NewsArticle`, `ReportageNewsArticle`, `BlogPosting`… — тип
/// строкой или массивом строк.
fn is_article_type(item: &crate::json::Value) -> bool {
    let article = |kind: &str| kind.ends_with("Article") || kind.ends_with("BlogPosting");
    match item.get("@type") {
        Some(crate::json::Value::String(kind)) => article(kind),
        Some(crate::json::Value::Array(kinds)) => {
            kinds.iter().filter_map(|kind| kind.as_str()).any(article)
        }
        _ => false,
    }
}

/// Слова строки в нижнем регистре через пробел — без знаков препинания,
/// кавычек и разметки: «“Tiene talento…”» и «Tiene talento…» одно и то же.
fn plain_words(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Язык страницы из `lang` на `<html>`. Пустое и отсутствующее — одно и то же:
/// `None`, и тогда переносов нет.
///
/// Нет его на `<html>` — берём с того, что обнимает текст (#6): `<body>`,
/// `<main>` или `<article>` (у XHTML — `xml:lang` на `<html>`). Статей
/// с разными языками на странице бывает несколько — в ленте, — и тогда
/// язык не наш: переносы по чужим правилам хуже, чем никаких. Язык
/// отдельного абзаца — на будущее: markdown его не несёт.
pub(crate) fn html_lang(doc: &Document) -> Option<String> {
    let value = |selection: dom_query::Selection, name: &str| {
        selection
            .attr(name)
            .map(|lang| lang.trim().to_owned())
            .filter(|lang| !lang.is_empty())
    };
    if let Some(lang) = value(doc.select("html"), "lang")
        .or_else(|| value(doc.select("html"), "xml:lang"))
        .or_else(|| value(doc.select("body"), "lang"))
    {
        return Some(lang);
    }
    let mut found: Option<String> = None;
    for node in doc.select("main[lang], article[lang]").nodes() {
        let Some(lang) = node.attr("lang").map(|lang| lang.trim().to_owned()) else {
            continue;
        };
        if lang.is_empty() {
            continue;
        }
        match &found {
            Some(seen) if !seen.eq_ignore_ascii_case(&lang) => return None,
            Some(_) => {}
            None => found = Some(lang),
        }
    }
    found
}

/// Где лежит навигация сайта.
///
/// Тега `<nav>` мало: он моложе половины живого веба, и у 4pda, tonsky
/// и opennet меню свёрстано списком без него вовсе. Поэтому к тегам
/// добавлено имя — `menu` или `nav` в классе или в `id`. Это такое же
/// соглашение, как `language-*` у блоков кода или `noprint` у печати:
/// не правило под сайт, а способ, которым веб называет эту вещь.
const NAV_TAGS: &str = "nav a[href], footer a[href], [role=\"navigation\"] a[href], \
[class*=\"menu\" i] a[href], [class*=\"nav\" i] a[href], [id*=\"menu\" i] a[href], \
[id*=\"nav\" i] a[href], [class*=\"footer\" i] a[href], [id*=\"footer\" i] a[href]";

/// Подпись пункта меню.
///
/// Пункт бывает в два этажа — название и пояснение под ним
/// (`<a><div>Смартфоны</div><div>Новости, анонсы…</div></a>` у 4pda), —
/// и текстом это одна слипшаяся строка: пробела в разметке нет, разводит
/// их CSS. В меню нужен первый этаж: он и есть название раздела.
///
/// Первый этаж, спрятанный от дикторов (`aria-hidden`), — не название,
/// а украшение: номер главы mdBook (`<strong aria-hidden>3.1.</strong>
/// Variables`), стрелка, значок. Тогда подпись — весь текст ссылки.
fn label(link: &NodeRef) -> String {
    let first = link
        .children_it(false)
        .find(|child| child.is_element())
        .filter(|child| child.attr("aria-hidden").as_deref() != Some("true"))
        .map(|child| squeeze(&child.text()))
        .filter(|text| !text.is_empty());

    match first {
        Some(text) => text,
        None => squeeze(&link.text()),
    }
}

/// Навигация сайта — та, что у него в меню и в подвале.
///
/// Без JS страница остаётся тем, чем была, — набором ссылок, — и лишать
/// читателя этого набора значит отнимать у него сайт: с главной некуда
/// пойти, из статьи не подняться в раздел. Именно этим и берут текстовые
/// браузеры, у которых меню сайта видно всегда.
///
/// В текст статьи это не идёт и идти не должно: меню посреди прозы — дефект
/// по рубрике, и справедливо. Поэтому навигация едет рядом с документом
/// отдельным списком, а показывать ли её и где — дело интерфейса.
///
/// Что считается навигацией, решает форма: `<nav>`, `role="navigation"`,
/// подвал. Шапка целиком не годится — в ней у половины сайтов лежит
/// заголовок статьи и подпись автора, поэтому из неё берём только меню.
///
/// Дальше три отсева, и каждый нужен:
///
/// - **свой хост**: «мы в телеграме» и «сделано в студии» уводят с сайта,
///   а навигация — это про то, где ещё побывать здесь;
/// - **подпись короткая и не пустая**: ссылка-значок подписи не несёт,
///   а ссылка в абзац длиной — это не пункт меню, а текст, случайно
///   оказавшийся в подвале;
/// - **один адрес — одна строка**: меню на странице лежит дважды, для
///   широкого экрана и для узкого, и оба раза целиком;
/// - **одна подпись — одна строка**: раздел стоит в шапке, в подвале
///   и в меню для узкого экрана, бывает — по немного разным адресам; две
///   строки «Politik» читатель не различит, остаётся первая. А подпись
///   у четырёх адресов и больше — «Комментарии» у каждой карточки ленты
///   (у Хабра — двадцать строк подряд), «Подробности», «weiter», «Por»
///   перед именем автора — это действия записей, а не пункты меню, и уходит
///   целиком. Порог — по сохранённым главным 211 сайтов: у пунктов меню
///   повторов два-три, у действий — от четырёх (19 октября 2026).
///
/// Оглавление, которое автор положил в рамку для читателя без скрипта
/// (#68, `frames`: книга mdBook), — не меню, а указатель целиком: в нём
/// сотня глав и названия длиннее пункта меню. Ему пределы шире.
pub(crate) fn site(doc: &Document, url: &str) -> Vec<Link> {
    const MAX_TITLE: usize = 40;
    const MAX_ROWS: usize = 60;
    const MAX_FRAME_TITLE: usize = 100;
    const MAX_FRAME_ROWS: usize = 500;
    // Сколько раз один пункт меню бывает на странице: шапка, подвал, узкий экран.
    const MENU_COPIES: usize = 3;

    let base = Url::parse(url).ok();
    let host = base
        .as_ref()
        .and_then(|url| url.host_str())
        .map(str::to_owned);
    let here = base.as_ref().map(|url| {
        let mut url = url.clone();
        url.set_fragment(None);
        url.to_string()
    });

    let mut seen: HashSet<String> = HashSet::new();
    let mut rows: Vec<Link> = Vec::new();
    // Строки из рамки автора — те же отсевы, свои пределы.
    let mut framed: HashSet<String> = HashSet::new();

    for link in doc.select(NAV_TAGS).nodes() {
        let Some(href) = link.attr("href") else {
            continue;
        };
        let Some(address) = absolute(base.as_ref(), &href) else {
            continue;
        };
        let Ok(parsed) = Url::parse(&address) else {
            continue;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            continue;
        }
        if host.as_deref() != parsed.host_str() {
            continue;
        }
        // Ссылка на страницу, на которой читатель и стоит, никуда не ведёт;
        // с решёткой — это прыжок внутри неё («Skip to main content»,
        // оглавление), а не навигация сайта.
        let mut bare = parsed.clone();
        bare.set_fragment(None);
        if here.as_deref() == Some(bare.as_str()) {
            continue;
        }
        let in_frame = link
            .ancestors_it(None)
            .any(|node| node.has_attr("data-brevier-frame"));
        let longest = if in_frame { MAX_FRAME_TITLE } else { MAX_TITLE };
        let title = label(link);
        if title.is_empty() || title.chars().count() > longest {
            continue;
        }
        if !seen.insert(address.clone()) {
            continue;
        }
        if in_frame {
            framed.insert(address.clone());
        }
        rows.push(Link { title, address });
    }

    // Предел — после отсева: двадцать «Комментариев» иначе съели бы место
    // настоящих пунктов, стоящих ниже.
    let mut uses: HashMap<String, usize> = HashMap::new();
    for row in &rows {
        *uses.entry(row.title.to_lowercase()).or_default() += 1;
    }
    let mut named: HashSet<String> = HashSet::new();
    rows.retain(|row| {
        let title = row.title.to_lowercase();
        uses[&title] <= MENU_COPIES && named.insert(title)
    });
    let (mut menu, mut index) = (0, 0);
    rows.retain(|row| {
        let (count, most) = if framed.contains(&row.address) {
            (&mut index, MAX_FRAME_ROWS)
        } else {
            (&mut menu, MAX_ROWS)
        };
        *count += 1;
        *count <= most
    });
    rows
}

impl Listing {
    /// Лежит ли извлечённое внутри одной из карточек.
    ///
    /// Вопрос ровно один: что нашла Readability — статью или одну запись
    /// из двадцати. Ответ даёт место, а не размер. Текст статьи, у которой
    /// в хвосте витрина «читайте ещё», не лежит ни в одной карточке
    /// витрины; текст выбранной записи лежит в своей карточке целиком.
    ///
    /// Сверять с лентой целиком нельзя: общим предком карточек бывает
    /// и весь `body` — когда заголовок-ссылка нашёлся и в шапке, и в подвале,
    /// — а в нём лежит вообще всё, включая статью. Поэтому сверяем
    /// с отдельной карточкой, и куском из середины: начало занято
    /// заголовком и подписью автора, которые извлечение переписывает.
    fn holds(&self, content_html: &str) -> bool {
        const SAMPLE: usize = 120;

        let inside = squeeze(&Document::from(content_html).text());
        let length = inside.chars().count();
        if self.cards < MIN_CARDS || length < SAMPLE * 2 {
            return false;
        }

        // Статья, к которой ленту приложили сбоку, занимает больше, чем сама
        // лента; запись из ленты — малую её долю.
        if length as f32 > self.weight as f32 * CARD_SHARE {
            return false;
        }

        // И лежать эта запись должна внутри ленты: у статьи с виджетом
        // «читайте ещё» текст лежит мимо него. Берём кусок из середины —
        // начало занято заголовком и подписью автора, которые извлечение
        // переписывает по-своему.
        let from: String = inside.chars().skip(length / 3).collect();
        let sample: String = from.chars().take(SAMPLE).collect();
        self.text.contains(&sample)
    }
}

/// Выбросить значки: картинки, которые изображением не являются.
///
/// Аватар автора, флажок языка, иконка «поделиться», карандашик
/// «исправить в викиданных» — читателю каждая достаётся отдельной строкой
/// `![](…)`, а в окне ещё и рамкой на якоре. Признак по форме: объявлена
/// мелкой с обеих сторон — и стоит там, где картинке быть нечем.
///
/// Мест таких два, и подпись в них значит разное. **Одна в ссылке** — тогда
/// подпись роли не играет: это имя ссылки, а не подпись к картинке
/// (у википедии «Edit this at Wikidata», у medium — имя автора). **Одна
/// в блоке** — тогда только без подписи: подписанная мелкая картинка ещё
/// бывает иллюстрацией, и аватары собеседников у fasterthanli.me остаются.
///
/// Картинку посреди прозы не трогаем вовсе: там мелкая картинка — знак,
/// а не значок. На этом уже ловились: первая версия правила съела логотип
/// apple прямо посреди строки у tonsky.me. Формула цела по той же причине —
/// она стоит в строке, и в `alt` у неё исходник.
fn deicon(doc: &Document) {
    for link in doc.select("a").nodes() {
        if !link.text().trim().is_empty() {
            continue;
        }
        let images: Vec<NodeRef> = link
            .descendants()
            .into_iter()
            .filter(|node| node.node_name().as_deref() == Some("img"))
            .collect();
        let [image] = images.as_slice() else {
            continue;
        };
        if is_icon(image) {
            image.remove_from_parent();
        }
    }

    for image in doc.select("img").nodes() {
        if !is_icon(image) || captioned(image) {
            continue;
        }
        // Одна в блоке: кроме неё в родителе ни слова. Текст рядом
        // означает прозу, а в прозе мелкая картинка — знак.
        if image
            .parent()
            .is_some_and(|parent| parent.text().trim().is_empty())
        {
            image.remove_from_parent();
        }
    }
}

/// Вызовы потокового SSR React, которые переносят готовый кусок на его место.
/// `$RC` — граница Suspense дождалась содержимого, `$RR` — то же, но после
/// загрузки стилей, `$RS` — кусок встаёт на место заглушки `P:…`. `$RX`
/// («рисовать на клиенте») не трогаем: на его месте остаётся запасное.
const STREAM_CALLS: [&str; 3] = ["$RC(", "$RR(", "$RS("];

/// Убрать JSON-LD, который не разбирается как JSON, — до `Readability`.
///
/// `dom_smoothie` читает JSON-LD крейтом `gjson`, а тот битый JSON не
/// отвергает, а читает дальше без проверки: после `\u` берёт четыре байта,
/// даже если среди них не цифры, а половина русской буквы (`"\u044ж"`),
/// и из остатка буквы собирает `String` с испорченным UTF-8. Это
/// неопределённое поведение: первый же проход по такой строке читал
/// за концом памяти, и процесс падал с SIGSEGV (фаззинг, 21 октября 2026).
/// Целый JSON до этой ветки не доходит, поэтому `gjson` получает только
/// то, что принял наш строгий разбор (`json::parse`). Оболочку CDATA
/// снимаем так же, как `dom_smoothie`, иначе выбросили бы целое объявление.
fn drop_broken_ld(doc: &Document) {
    for script in doc.select(r#"script[type="application/ld+json"]"#).nodes() {
        let text = script.text();
        let content = match text.trim_start().strip_prefix("<![CDATA[") {
            Some(rest) => rest.split("]]>").next().unwrap_or(rest),
            None => &text,
        };
        if crate::json::parse(content.trim()).is_none() {
            script.remove_from_parent();
        }
    }
}

/// Собрать страницу, которую React отдал потоком (потоковый SSR).
///
/// Next.js и всё, что рисует React на сервере потоком, отдают статью
/// не на её месте, а в хвосте документа — в `<div hidden id="S:3">`, —
/// а на месте оставляют `<template id="B:7">` и заглушку: серые полосы
/// «идёт загрузка». На место кусок переносит строчка скрипта
/// `$RC("B:7","S:3")`. Без скрипта читатель получал заглушку, а сама статья
/// лежала в скрытом узле, который Readability честно выбрасывает: у Anadolu
/// от статьи доезжал один лид, у N+ — строка «Por Redacción».
///
/// Мы делаем ровно эту перестановку, ничего не исполняя: имена вызовов
/// и их аргументы — фиксированная форма протокола React, такая же
/// разметка, как `<noscript>`, только записанная строкой. Номера кусков
/// и границ не совпадают (`$RC("B:17","S:10")` у Anadolu), поэтому пары
/// берутся из вызовов, а не угадываются по числу. Порядок — порядок
/// вызовов в документе: кусок может держать заглушку, которую заполнит
/// следующий.
fn unstream(doc: &Document) {
    let calls: Vec<(String, String, String)> = doc
        .select("script:not([src])")
        .nodes()
        .iter()
        .flat_map(|script| stream_calls(&script.text()))
        .collect();
    if calls.is_empty() {
        return;
    }
    let mut parts: HashMap<String, NodeRef> = HashMap::new();
    for node in doc.select("[id]").nodes() {
        if let Some(id) = node.attr("id")
            && is_stream_id(&id)
        {
            parts.insert(id.to_string(), *node);
        }
    }
    for (call, first, second) in &calls {
        if call == "$RS(" {
            // Кусок `S:…` встаёт на место заглушки `P:…`.
            let (Some(segment), Some(placeholder)) = (parts.get(first), parts.get(second)) else {
                continue;
            };
            for child in segment.children() {
                placeholder.insert_before(&child);
            }
            placeholder.remove_from_parent();
            segment.remove_from_parent();
        } else {
            let (Some(boundary), Some(content)) = (parts.get(first), parts.get(second)) else {
                continue;
            };
            fill_boundary(boundary, content);
        }
    }
}

/// Вызовы `$RC/$RR/$RS("…","…"` из текста скрипта, в порядке текста: имя
/// и два первых аргумента. Аргументы — короткие идентификаторы вида `B:7`;
/// всё, что на них не похоже (определение самой функции, переменная вместо
/// строки), пропускаем.
fn stream_calls(code: &str) -> Vec<(String, String, String)> {
    let mut found: Vec<(usize, (String, String, String))> = Vec::new();
    for call in STREAM_CALLS {
        for (at, _) in code.match_indices(call) {
            let rest = &code[at + call.len()..];
            let Some((first, rest)) = quoted(rest) else {
                continue;
            };
            let Some(rest) = rest.trim_start().strip_prefix(',') else {
                continue;
            };
            let Some((second, _)) = quoted(rest.trim_start()) else {
                continue;
            };
            if is_stream_id(first) && is_stream_id(second) {
                found.push((at, (call.to_owned(), first.to_owned(), second.to_owned())));
            }
        }
    }
    found.sort_by_key(|(at, _)| *at);
    found.into_iter().map(|(_, call)| call).collect()
}

/// Строка в двойных кавычках в начале текста и остаток за ней.
fn quoted(text: &str) -> Option<(&str, &str)> {
    let inner = text.strip_prefix('"')?;
    let end = inner.find('"')?;
    Some((&inner[..end], &inner[end + 1..]))
}

/// `B:7`, `S:3`, `P:12` — идентификаторы кусков и границ у React.
fn is_stream_id(id: &str) -> bool {
    let mut chars = id.chars();
    matches!(chars.next(), Some('B' | 'S' | 'P'))
        && chars.next() == Some(':')
        && id.len() > 2
        && id[2..].chars().all(|c| c.is_ascii_alphanumeric())
}

/// Граница Suspense получает своё содержимое — как в `$RC` у React.
///
/// Перед `<template id="B:…">` стоит комментарий `<!--$?-->`, после
/// заглушки — `<!--/$-->`. Всё между ними (сам шаблон и заглушка) уходит,
/// на их место встают дети `<div hidden id="S:…">`. Вложенные границы
/// внутри заглушки считаются по своим комментариям, чтобы закрывающий
/// чужой границы не приняли за свой. Если формы нет — ничего не трогаем.
fn fill_boundary(boundary: &NodeRef, content: &NodeRef) {
    let Some(start) = boundary.prev_sibling() else {
        return;
    };
    if comment_text(&start).as_deref() != Some("$?") {
        return;
    }
    let mut depth = 0;
    let mut node = start.next_sibling();
    while let Some(current) = node {
        if let Some(text) = comment_text(&current) {
            if text == "/$" {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            } else if matches!(text.as_str(), "$" | "$?" | "$!") {
                depth += 1;
            }
        }
        node = current.next_sibling();
        current.remove_from_parent();
    }
    let Some(end) = node else {
        return;
    };
    for child in content.children() {
        end.insert_before(&child);
    }
    content.remove_from_parent();
}

fn comment_text(node: &NodeRef) -> Option<String> {
    node.query(|tree| match &tree.data {
        dom_query::NodeData::Comment { contents } => Some(contents.to_string()),
        _ => None,
    })
    .flatten()
}

/// Что страница сама исключила из печати. Имена из соглашений, а не
/// из вёрстки одного сайта: `noprint` у MediaWiki и вообще в вебе,
/// `hidden-print` и `d-print-none` у bootstrap.
const PRINT_HIDDEN: &str = ".noprint,.no-print,.hidden-print,.d-print-none";

/// Выбросить то, чего нет на печати.
///
/// Признак по форме и от самой страницы: она объявила, что этот кусок
/// в печатный документ не идёт, — значит это обвязка, а не текст.
/// Так со статьи уходит «Материал из Википедии — свободной энциклопедии»,
/// карандашики правки и навигационные коробки.
///
/// Соседняя мысль у defuddle — скрытое мобильными стилями почти наверняка
/// не текст; там признак тот же по духу, но читать чужой CSS мы не станем
/// принципиально, а класс лежит в самой разметке.
fn unprint(doc: &Document) {
    for node in doc.select(PRINT_HIDDEN).nodes() {
        node.remove_from_parent();
    }
}

/// Что страница сама объявила интерфейсом сайта — для [`unnav`]. Снимается
/// с исходного дерева: Readability меняет имена (`<h1>` статьи у неё
/// становится `<h2>`) и выбрасывает флажки.
struct Chrome {
    /// `id` флажков и переключателей: подпись к такому — кнопка на CSS.
    toggles: HashSet<String>,
    /// Текст `<h1>`, целиком ссылки на корень сайта, когда на странице есть
    /// и другой `<h1>`: это шапка сайта, а не заголовок статьи.
    mastheads: HashSet<String>,
}

fn chrome(doc: &Document, url: &str) -> Chrome {
    let toggles = doc
        .select("input[type=\"checkbox\" i][id], input[type=\"radio\" i][id]")
        .nodes()
        .iter()
        .filter_map(|input| input.attr("id").map(|id| id.to_string()))
        .collect();

    let base = Url::parse(url).ok();
    let root = |href: &str| {
        absolute(base.as_ref(), href)
            .and_then(|address| Url::parse(&address).ok())
            .is_some_and(|address| {
                address.path() == "/"
                    && address.query().is_none()
                    && address.host_str() == base.as_ref().and_then(Url::host_str)
            })
    };
    let headings = doc.select("h1").nodes().to_vec();
    let mastheads = if headings.len() < 2 {
        HashSet::new()
    } else {
        headings
            .iter()
            .filter(|heading| {
                let links = heading.find(&["a"]);
                matches!(links.as_slice(), [link]
                    if squeeze(&link.text()) == squeeze(&heading.text())
                        && link.attr("href").is_some_and(|href| root(&href)))
            })
            .map(|heading| squeeze(&heading.text()))
            .collect()
    };
    Chrome { toggles, mastheads }
}

/// Навигация сайта уходит из текста статьи (#33): полка её уже собрала
/// (`site`), следующую страницу — `next_page`.
///
/// Readability выбирает контейнер, и если статья не завёрнута в `<article>`
/// (тема Jekyll для GitHub Pages кладёт всё в один `div.markdown-body`),
/// меню едет в текст вместе с ним. Признаки по разметке, а не по сайту:
///
/// - `<nav>` и `role="navigation"` — навигация по определению; оглавление
///   в `<nav>` уходит тоже — на полке оно есть;
/// - подпись к флажку (`<label for>`) из одного значка — кнопка меню на CSS
///   («☰»). Подпись со словами остаётся: тем же приёмом делают сноски
///   на полях (without.boats), и там подпись — текст автора;
/// - шапка сайта — см. [`Chrome::mastheads`].
fn unnav(content: &str, chrome: &Chrome) -> String {
    let article = Document::from(content.to_owned());
    let mut changed = false;

    let navigation = article.select("nav, [role=\"navigation\" i]");
    if !navigation.is_empty() {
        navigation.remove();
        changed = true;
    }
    for label in article.select("label[for]").nodes() {
        let toggle = label
            .attr("for")
            .is_some_and(|id| chrome.toggles.contains(id.as_ref()));
        let glyph = !label.text().chars().any(char::is_alphanumeric);
        if toggle && glyph && !label.ancestors_it(None).any(|up| up.is("form")) {
            label.remove_from_parent();
            changed = true;
        }
    }
    if !chrome.mastheads.is_empty() {
        for heading in article.select("h1, h2").nodes() {
            let links = heading.find(&["a"]);
            if links.len() == 1 && chrome.mastheads.contains(&squeeze(&heading.text())) {
                heading.remove_from_parent();
                changed = true;
            }
        }
    }

    if !changed {
        return content.to_owned();
    }
    match article.select("#readability-page-1").nodes().first() {
        Some(node) => node.html().to_string(),
        None => article.select("body").inner_html().to_string(),
    }
}

/// Кнопка, притворившаяся ссылкой, — не ссылка.
///
/// `href="#"` и `href="javascript:…"` означают одно: нажатие обрабатывает
/// скрипт, а сам адрес не ведёт никуда. Без JS такая ссылка не делает
/// ничего, и предлагать её читателю — обманывать. Особенно густо их вокруг
/// комментариев: у opennet каждая реплика несёт «[+]/[–]», «свернуть ветку»
/// и «к родителю», и в тексте это шесть управляющих ссылок на реплику.
///
/// Текст оставляем: он бывает осмысленным («Показать ещё»), и решать
/// его судьбу — работа правил про обвязку, а не наша. Но если от кнопки
/// остался один значок, читать в нём нечего.
fn unbutton(doc: &Document) {
    const GLYPH_CHARS: usize = 3;

    for link in doc.select("a[href]").nodes() {
        let Some(href) = link.attr("href") else {
            continue;
        };
        let href = href.trim();
        let dead = href == "#" || href.to_lowercase().starts_with("javascript:");
        let text = squeeze(&link.text());
        // Значок вместо текста у ссылки внутрь страницы — та же кнопка,
        // только доехавшая до места: «^» к родителю, «^^» на уровень выше,
        // «···» свернуть ветку. Читать в ней нечего, а в треде их по три
        // на реплику.
        let glyph = text.chars().filter(|c| !c.is_whitespace()).count() <= GLYPH_CHARS
            && !text.chars().any(|c| c.is_alphanumeric());
        if !dead && !(href.starts_with('#') && glyph) {
            continue;
        }
        if glyph {
            unbracket(link);
            unseparate(link);
            link.remove_from_parent();
        } else {
            link.remove_attr("href");
        }
    }
}

/// Скобки, в которые кнопка была одета.
///
/// Старая школа пишет управляющие ссылки в квадратных скобках: `\[^\]`,
/// `\[ответить\]`, `\[править\]`. Скобки лежат текстом рядом с ссылкой,
/// и, убрав кнопку, мы оставляли читателю пустую пару — у opennet по три
/// на каждую реплику.
/// Разделитель, который разделять перестал.
///
/// Кнопки ставят в ряд через косую черту или точку — «[+]/[–]», «[править] ·
/// [удалить]». Убрав кнопки, мы оставляли читателю строку из одних
/// разделителей.
fn unseparate(link: &NodeRef) {
    const SEPARATORS: &str = "/|·•,;–—-";

    for side in [link.prev_sibling(), link.next_sibling()]
        .into_iter()
        .flatten()
    {
        if !side.is_text() {
            continue;
        }
        let text = side.text();
        let bare = text.trim();
        if !bare.is_empty() && bare.chars().all(|c| SEPARATORS.contains(c)) {
            side.remove_from_parent();
        }
    }
}

fn unbracket(link: &NodeRef) {
    let Some(left) = link.prev_sibling() else {
        return;
    };
    let Some(right) = link.next_sibling() else {
        return;
    };
    if !left.is_text() || !right.is_text() {
        return;
    }
    let before = left.text();
    let after = right.text();
    let Some(before) = before.strip_suffix('[') else {
        return;
    };
    let Some(after) = after.strip_prefix(']') else {
        return;
    };
    left.set_text(before);
    right.set_text(after);
}

/// Признаки подписи автора — те же, по которым её ищет Readability
/// (`[rel=author]`, `[itemprop*=author]`, класс или id со словом из списка
/// `byline`/`author`/`dateline`). Правим ровно то, что она потом возьмёт.
const BYLINE: &str = "[rel=\"author\"],[itemprop*=\"author\" i],[class*=\"author\" i],\
[class*=\"byline\" i],[class*=\"dateline\" i],[class*=\"writtenby\" i],\
[id*=\"author\" i],[id*=\"byline\" i],[id*=\"dateline\" i]";

/// Развести подпись автора и дату, слипшиеся на границе элементов.
///
/// `<a>RationalAnswer</a><span>8 сен в 13:42</span>` браузер разводит
/// стилями, а текстом это одна строка «RationalAnswer8 сен в 13:42»:
/// пробела в разметке нет вовсе. CSS мы не читаем принципиально, поэтому
/// пробел ставим сами — но только в подписи.
///
/// В прозе так делать нельзя: там граница элементов сплошь и рядом
/// настоящая — `<b>по</b><i>лу</i>слово`, ссылка внутри слова, дробь
/// из `<sup>` и `<sub>`. Подпись же тем и отличается, что склеены в ней
/// разные сведения: имя, дата, время чтения.
///
/// Статья подписью не бывает, а класс у неё может быть похожим: у arXiv —
/// `ltx_authors_1line`, и пробел вставал и в тексте, и в формулах, между `d`
/// и её индексом. Отличают её оба признака разом: абзацы бывают и в подписи
/// (имя и должность у thedailybeast), и длинной она бывает (виджет Tickaroo).
fn unglue(doc: &Document) {
    const BYLINE_CHARS: usize = 200;

    for byline in doc.select(BYLINE).nodes() {
        let paragraphs = dom_query::Selection::from(*byline).select("p").exists();
        if paragraphs && byline.text().chars().count() >= BYLINE_CHARS {
            continue;
        }
        for node in byline.descendants() {
            if !node.is_element() {
                continue;
            }
            // Комментарии между элементами не разделитель: в тексте
            // их нет. У habr между именем и датой их три подряд.
            let mut left = node.prev_sibling();
            while left.as_ref().is_some_and(NodeRef::is_comment) {
                left = left.and_then(|node| node.prev_sibling());
            }
            let Some(left) = left.filter(NodeRef::is_element) else {
                continue;
            };

            let ends = left.text().chars().last();
            let starts = node.text().chars().next();
            if let (Some(ends), Some(starts)) = (ends, starts)
                && ends.is_alphanumeric()
                && starts.is_alphanumeric()
            {
                node.before_html(" ");
            }
        }
    }
}

fn is_icon(image: &NodeRef) -> bool {
    let px = |name: &str| {
        image
            .attr(name)
            .and_then(|value| value.trim().parse::<u32>().ok())
    };
    let small = |name: &str| px(name).is_some_and(|size| size <= ICON_PX);

    // Распорка старой вёрстки подходит под значок по всем признакам, но
    // в её ширине записана вложенность треда, и разбирает её конвертер
    // (`markdown::image_handler`). Выбросить её здесь — сплющить тред.
    let spacer = px("height").is_some_and(|height| height <= crate::markdown::SPACER_PX);

    small("width") && small("height") && !spacer
}

fn captioned(image: &NodeRef) -> bool {
    image.attr("alt").is_some_and(|alt| !alt.trim().is_empty())
}

/// Вернуть в статью прозу, выпавшую внутри её же границ.
///
/// Readability выбирает один узел-кандидата и его соседей, а что лежит
/// в стороне — врезка, сноска, абзац в своей обёртке — теряет целиком,
/// и никакими настройками не возвращается: ослабление флагов у самого
/// `dom_smoothie` меняет отбор кандидата, а не добирает потерянное
/// (проверено на шести страницах — у Фаулера все политики дают один
/// и тот же текст). Это и есть «каскад с перезапуском» соседей в том
/// единственном месте, где он работает: сравниваем исходное дерево
/// с извлечённым и возвращаем то, что лежит **между** абзацами статьи.
///
/// Границы и решают. Абзац выше первого взятого — шапка, ниже последнего —
/// подвал и комментарии; между ними сайт обвязку почти не кладёт. Замер
/// по корпусу 11 сентября 2026: сироты нашлись на 12 страницах из 86,
/// и настоящей прозой оказались шесть — два потерянных абзаца
/// доказательства у ru.wikipedia (459 слов), врезки и сноски Фаулера
/// (1111 и 57), куски статьи у tim.blog (1178) и sqlite.org (332),
/// реплики у danluu. На остальных шести сироты — рекламные блюрбы,
/// и от прозы их отделяет длина, а не место: см. `ASIDE_WORDS`.
///
/// Порядок сохраняем, вставляя накопленное одним куском: `after_html`
/// ставит новое сразу за якорем, и два вызова подряд перевернули бы пару
/// абзацев местами.
fn restore(
    source: &Document,
    content: &str,
    base: &str,
    title: &str,
    claims: bool,
) -> Option<String> {
    let article = Document::from(content.to_string());

    let mut places: HashMap<String, NodeRef> = HashMap::new();
    for node in article.select("p").nodes() {
        if let Some((key, _)) = para_key(node) {
            places.entry(key).or_insert(*node);
        }
    }
    if places.is_empty() {
        return None;
    }

    // Текст статьи целиком — под проверку на дубль, и он растёт вместе
    // с возвращённым. Сверять абзацем мало с двух сторон: сноски Фаулера
    // лежат в статье списком, а на странице абзацем внутри врезки, и друг
    // друга по разметке не узнают; сама же врезка на странице стоит дважды —
    // обычная адаптивная вёрстка, копия на узкий экран. И там и там читатель
    // получал один и тот же текст по второму разу.
    let mut inside = squeeze(&article.select("body").text());

    // Заголовки, которые в статье уже есть, — по своему тексту. Сверять их
    // с телом статьи целиком нельзя: строка в два слова находится в прозе
    // слишком легко, и настоящий заголовок пропал бы из-за случайного
    // совпадения.
    let kept: HashSet<String> = article
        .select(HEAD_TAGS)
        .nodes()
        .iter()
        .filter_map(head_key)
        .collect();

    // Картинки статьи — по адресу: тем же ключом узнаётся потерянная.
    let root = Url::parse(base).ok();
    let mut shown: HashSet<String> = article
        .select("img")
        .nodes()
        .iter()
        .filter_map(|node| shot_key(node, root.as_ref()))
        .collect();

    let page: Vec<(NodeRef, Piece)> = source
        .select(&format!("p, img, {HEAD_TAGS}"))
        .nodes()
        .iter()
        .filter_map(|node| piece_of(node, root.as_ref()).map(|piece| (*node, piece)))
        .collect();

    // Границы считаем по абзацам, как и считали: заголовок в шапке страницы
    // или в подвале границей статьи не является.
    let inside_article = |piece: &Piece| match piece {
        Piece::Para(key, _) => places.contains_key(key),
        Piece::Head(_) | Piece::Shot(_) => false,
    };
    let first = page.iter().position(|(_, piece)| inside_article(piece))?;
    let last = page.iter().rposition(|(_, piece)| inside_article(piece))?;
    // Верхняя граница — заголовок самой статьи, если он стоит выше первого
    // взятого абзаца, а страница объявила себя этой статьёй (`claims`, см.
    // `claims_article`): между ними лежит её начало, а не шапка сайта.
    // На главной `<h1>` бывает именем сайта, и над первым анонсом там
    // лежат другие анонсы, а не начало чего-либо.
    // Readability берёт один узел-кандидат, а статья бывает разложена
    // по соседним обёрткам: у BBC каждый кусок текста — свой `data-block`,
    // и кандидатом становился второй, после подзаголовка, — статья
    // начиналась с середины, без лида и первых абзацев. Замер 9 октября
    // 2026 по новостным сайтам: так теряли начало BBC (две статьи из шести),
    // expansion.mx, cooperativa, ciperchile. Выше `<h1>` по-прежнему шапка.
    let start = page[..first]
        .iter()
        .rposition(
            |(node, piece)| matches!(piece, Piece::Head(text) if is_title(node, text, title)),
        )
        .filter(|_| claims)
        .map_or(first, |at| at + 1);
    // Между заголовком и первым взятым абзацем лежит не только начало
    // статьи: спонсоры (fasterthanli.me), биографии авторов (Фаулер,
    // smashing), подпись «23 комментария». Начало от них отличает вид:
    // статью набирают одним и тем же блоком от первого абзаца до последнего,
    // а у врезки он свой. Поэтому оттуда берём только абзац того же вида
    // (`block_kind`), что у абзацев статьи, а заголовок — только вслед за таким абзацем
    // (подзаголовок раздела, а не «Contents» над оглавлением). Картинки
    // оттуда не берём: заглавную ставит `with_cover`, а размеры одной
    // и той же картинки в адаптивной вёрстке приезжали бы парой.
    let body_blocks: HashSet<(String, String, String)> = page[first..=last]
        .iter()
        .filter(|(_, piece)| inside_article(piece))
        .filter_map(|(node, _)| block_kind(node))
        .collect();
    let mut lede = false;
    // Ниже последнего взятого абзаца обычно подвал, но статью бывает режет
    // реклама: у Ars Technica текст лежит в нескольких `div.post-content`,
    // каждый в своей колонке, и читатель получал половину статьи, не зная об этом.
    // Продолжение узнаём по виду: тот же блок с классом, в том же `<article>`.
    // Здесь только прибавляем: сведённые до Readability части сдвигали её выбор.
    let home = enclosing_article(&page[last].0);
    let goes_on = |node: &NodeRef| {
        block_kind(node).is_some_and(|kind| !kind.2.is_empty() && body_blocks.contains(&kind))
            && home.is_some()
            && enclosing_article(node) == home
    };
    let end = page[last + 1..]
        .iter()
        .rposition(|(node, piece)| matches!(piece, Piece::Para(..)) && goes_on(node))
        .map_or(last, |at| last + 1 + at);

    let mut anchor: Option<NodeRef> = None;
    let mut pending: Vec<String> = Vec::new();
    let mut blocks: HashSet<dom_query::NodeId> = HashSet::new();
    let mut restored = 0;

    let mut heads: HashSet<String> = HashSet::new();
    let mut used: HashSet<dom_query::NodeId> = HashSet::new();

    // Там же снимок берём, только если он в самом блоке текста: баннер рассылки
    // у BBC лежит рядом, и из-за него `with_cover` терял заглавный снимок.
    let in_body = |node: &NodeRef| {
        node.ancestors_it(Some(BODY_LEVELS)).any(|up| {
            up.attr("class")
                .is_some_and(|class| body_blocks.iter().any(|kind| *kind.2 == *class))
        })
    };
    // Заголовок ниже статьи, за которым не оказалось абзаца: «Most Popular» (Vox).
    let mut loose: Option<usize> = None;

    for (at, (node, piece)) in page.iter().enumerate().take(end + 1).skip(start) {
        let above = at < first;
        let (key, words) = match piece {
            Piece::Para(key, words) => (key, *words),
            Piece::Head(_) | Piece::Shot(_) if above && !lede => continue,
            Piece::Shot(_) if above => continue,
            Piece::Shot(_) if at > last && !in_body(node) => continue,
            // Заголовок, которого в статье нет, встаёт перед ближайшим
            // следующим её абзацем — то есть туда же, куда его накопленным
            // куском поставит якорь. Отдельного места ему не нужно.
            Piece::Head(text) => {
                if !kept.contains(text)
                    && worth_heading(node, text, title)
                    && heads.insert(text.clone())
                {
                    if at > last {
                        loose.get_or_insert(pending.len());
                    }
                    pending.push(fragment(&node.html(), base));
                    restored += 1;
                }
                continue;
            }
            // Иллюстрация, выпавшая внутри статьи, возвращается тем же
            // приёмом, что и проза. Теряется она у Readability регулярно:
            // галерея ixbt лежит в своём `<div>` без текста, и правило
            // про долю ссылок выносит её целиком. Вместе с картинкой
            // поднимаем её `<figure>` — там подпись.
            Piece::Shot(src) => {
                if worth_shot(node) && shown.insert(src.clone()) {
                    let block = lost_shot(node);
                    if blocks.insert(block.id) {
                        pending.push(fragment(&block.html(), base));
                        restored += 1;
                    }
                }
                continue;
            }
        };
        if let Some(place) = places.get(key) {
            // Каждое место в статье служит якорем один раз. Один и тот же
            // абзац на странице встречается дважды — повторённая цитата,
            // копия врезки на узкий экран, — а в статье ему соответствует
            // один узел: второй раз якорь уехал бы назад, и всё следующее
            // за ним встало бы выше по тексту. Поймано на теореме Эрроу:
            // цитата теоремы повторена в двух формулировках, и заголовок
            // «Доказательство» вставал перед разделом, которому предшествует.
            if !used.insert(place.id) {
                continue;
            }
            let next = place_after(place);
            if !pending.is_empty() {
                match anchor.take() {
                    Some(previous) => previous.after_html(pending.concat()),
                    // Накопленное выше первого абзаца статьи — её начало:
                    // встаёт перед ним, а не за ним.
                    None => next.before_html(pending.concat()),
                }
                pending.clear();
            }
            anchor = Some(next);
            continue;
        }
        if !worth_restoring(node, words) || inside.contains(key.as_str()) {
            continue;
        }
        if at > last && !goes_on(node) {
            continue;
        }
        if above {
            // Абзац, который целиком ссылка, — анонс или реклама подписки
            // (LBC), а не начало статьи.
            if !block_kind(node).is_some_and(|kind| body_blocks.contains(&kind)) || all_link(node) {
                continue;
            }
            lede = true;
        }
        let block = lost_block(node, &places);
        if !blocks.insert(block.id) {
            // Вторая сирота из того же куска: кусок уже возвращён целиком.
            continue;
        }
        pending.push(fragment(&block.html(), base));
        inside.push(' ');
        inside.push_str(&squeeze(&block.text()));
        restored += 1;
        loose = None;
    }
    if let Some(at) = loose {
        pending.truncate(at);
    }
    if let Some(previous) = anchor
        && !pending.is_empty()
    {
        previous.after_html(pending.concat());
    }

    if restored == 0 {
        return None;
    }

    // Отдаём в той же форме, в какой пришло: `#readability-page-1` —
    // обёртка самого Readability, и дальше по тракту ждут именно её.
    let page_node = article.select("#readability-page-1");
    Some(match page_node.nodes().first() {
        Some(node) => node.html().to_string(),
        None => article.select("body").inner_html().to_string(),
    })
}

/// На сколько уровней вверх снимок ещё считается лежащим в блоке текста:
/// `<img>`, `<picture>`, `<figure>` и сам блок.
const BODY_LEVELS: usize = 4;

fn enclosing_article(node: &NodeRef) -> Option<dom_query::NodeId> {
    node.ancestors_it(None)
        .find(|up| up.has_name("article"))
        .map(|article| article.id)
}

/// Что именно вернуть: сам абзац или обёртку, в которой он потерялся.
///
/// Абзац в `<li>` без своего пункта — половина мысли: у sqlite.org в пункте
/// лежат заголовок и объяснение, и без заголовка объяснение повисает.
/// Цитата, потерянная целиком, должна вернуться цитатой, а не строкой текста.
/// Поэтому поднимаемся на шаг — но только через обёртки известной формы
/// и только если в обёртке нет ничего из статьи: иначе абзац приедет
/// вместе с тем, что уже стоит на своём месте.
fn lost_block<'a>(para: &NodeRef<'a>, places: &HashMap<String, NodeRef>) -> NodeRef<'a> {
    const WRAPPERS: [&str; 4] = ["li", "aside", "blockquote", "figure"];

    let Some(parent) = para.parent() else {
        return *para;
    };
    let wrapper = parent
        .node_name()
        .is_some_and(|name| WRAPPERS.contains(&name.as_ref()));
    if !wrapper {
        return *para;
    }
    let mixed = parent.descendants().iter().any(|node| {
        node.node_name().as_deref() == Some("p")
            && para_key(node).is_some_and(|(key, _)| places.contains_key(&key))
    });
    if mixed { *para } else { parent }
}

/// За чем встанет возвращённое.
///
/// За самим абзацем — кроме случая, когда абзац в обёртке один: тогда
/// за обёрткой. Иначе проза статьи уезжает внутрь цитаты и читается
/// цитатой — поймано на доказательстве теоремы Эрроу в википедии.
fn place_after<'a>(anchor: &NodeRef<'a>) -> NodeRef<'a> {
    const WRAPPERS: [&str; 3] = ["blockquote", "li", "figure"];

    let Some(parent) = anchor.parent() else {
        return *anchor;
    };
    let wrapper = parent
        .node_name()
        .is_some_and(|name| WRAPPERS.contains(&name.as_ref()));
    if !wrapper {
        return *anchor;
    }
    let alone = parent
        .descendants()
        .iter()
        .filter(|node| node.node_name().as_deref() == Some("p"))
        .count()
        == 1;
    if alone { parent } else { *anchor }
}

/// Ключ абзаца и его вес в словах. Ключ — начало текста без лишних
/// пробелов: этого хватает, чтобы узнать абзац в извлечённом.
/// Что именно встретилось в исходном дереве: абзац или заголовок раздела.
enum Piece {
    Para(String, usize),
    Head(String),
    Shot(String),
}

fn piece_of(node: &NodeRef, base: Option<&Url>) -> Option<Piece> {
    let name = node.node_name()?;
    if name.as_ref() == "p" {
        return para_key(node).map(|(key, words)| Piece::Para(key, words));
    }
    if name.as_ref() == "img" {
        return shot_key(node, base).map(Piece::Shot);
    }
    head_key(node).map(Piece::Head)
}

/// Чем узнаётся картинка — своим адресом. Рабочий `src` извлечение
/// не подменяет (с dom_smoothie 0.18.2 подсказка `loading="lazy"` для него
/// не признак ленивой картинки, #17), поэтому в нём то же, что увидит читатель.
///
/// Адрес приводим к абсолютному: в извлечённом его уже развернул
/// `Readability`, а на странице он лежит как написан. Сверяя как есть,
/// мы не узнавали в относительном `threads.svg` ту самую картинку,
/// которая в статье уже стоит, и возвращали её вторым экземпляром.
fn shot_key(node: &NodeRef, base: Option<&Url>) -> Option<String> {
    let src = node.attr("src")?;
    let src = src.trim();
    if src.is_empty() || src.starts_with("data:") {
        return None;
    }
    Some(absolute(base, src).unwrap_or_else(|| src.to_string()))
}

fn head_key(node: &NodeRef) -> Option<String> {
    let text = squeeze(&node.text());
    (!text.is_empty()).then_some(text)
}

/// Формула — один раз и такой, какой её задумал автор (#16).
///
/// В разметке она лежит сразу в нескольких видах, а извлечение читает всё
/// как текст: «a² + b²» выходило «a2+b2», дробь ½ — числом «12», и рядом тот
/// же исходник ещё раз. Что с ней делать, решает `math`: текстом или рисунком.
///
/// - MathML, спрятанный рядом с картинкой (Википедия), заменяет её: так
///   без запроса на формулу, и в тёмной теме нет светлых прямоугольников.
///   Рисовать нечем — остаётся картинка, копия для диктора уходит.
/// - Спрятанный без картинки — копия чего-то видимого: просто уходит.
/// - KaTeX рядом с MathML кладёт свою вёрстку на `span` — заменяем обе.
/// - Ни нарисовать, ни написать — исходник кодом; нет и его — не трогаем.
///
/// До снимка `source`: сверка абзацев в `restore` ждёт тот же текст.
fn formulas(doc: &Document) {
    for math in doc.select("math").nodes() {
        let hidden = math.parent().filter(is_hidden);
        let beside = hidden
            .as_ref()
            .and_then(NodeRef::parent)
            .filter(|up| dom_query::Selection::from(*up).select("img").exists());
        if hidden.is_some() && beside.is_none() {
            hidden.iter().for_each(NodeRef::remove_from_parent);
            continue;
        }
        let source = formula_source(math);
        let written = crate::math::spelled(math).or_else(|| {
            crate::math::drawn(math).map(|address| {
                let alt = source.as_deref().unwrap_or_default();
                format!(r#"<img src="{address}" alt="{}">"#, escape(alt))
            })
        });
        let written = written.or_else(|| {
            let code = source.as_ref().filter(|_| beside.is_none());
            code.map(|code| format!("<code>{}</code>", escape(code)))
        });
        let Some(written) = written else {
            hidden.iter().for_each(NodeRef::remove_from_parent);
            continue;
        };
        let written = if math.attr("display").as_deref() == Some("block") {
            format!("<br>{written}<br>")
        } else {
            written
        };
        let katex = math.ancestors_it(None).find(|up| up.has_class("katex"));
        beside
            .or(katex)
            .as_ref()
            .unwrap_or(math)
            .replace_with_html(written);
    }
}

/// Есть ли в подписи имя: у Спольски от «by <a></a>» остаётся одно слово,
/// у Википедии автором статьи записано «Contributors to Wikimedia projects».
fn names_someone(byline: &str) -> bool {
    let byline = byline.trim();
    !byline.is_empty()
        && !byline.eq_ignore_ascii_case("by")
        && !byline.eq_ignore_ascii_case("Contributors to Wikimedia projects")
}

fn is_hidden(node: &NodeRef) -> bool {
    node.attr("style").is_some_and(|style| {
        style
            .split(';')
            .filter_map(|rule| rule.split_once(':'))
            .any(|(name, value)| name.trim() == "display" && value.trim() == "none")
    })
}

fn formula_source(math: &NodeRef) -> Option<String> {
    let annotation =
        dom_query::Selection::from(*math).select("annotation[encoding=\"application/x-tex\"]");
    let source = if annotation.exists() {
        annotation.text().to_string()
    } else {
        math.attr("alttext")
            .map(|text| text.to_string())
            .or_else(|| crate::hosts::wiki_formula(math))?
    };
    let source = squeeze(&source);
    (!source.is_empty()).then_some(source)
}

/// Где ленивая картинка держит адрес, пока скрипт не переставит его в `src`.
const LAZY_ADDRESS: [&str; 3] = ["data-src", "data-lazy-src", "data-original"];

/// Настоящий адрес из `<noscript>` рядом с заглушкой.
///
/// taz кладёт в `<img>` снимок шириной в 14 точек и подменяет его скриптом,
/// а для тех, у кого скриптов нет, рядом лежит `<noscript>` с настоящей
/// картинкой — это мы. Readability ищет такого близнеца только перед
/// `<noscript>`, а здесь он за ним. `<source>` брать нельзя: на wired и france24
/// он мельче, чем `src`.
fn noscript_twins(doc: &Document) {
    for noscript in doc.select("noscript").nodes() {
        let beside = [
            noscript.next_element_sibling(),
            noscript.prev_element_sibling(),
        ];
        let Some(image) = beside
            .into_iter()
            .flatten()
            .find(|node| node.has_name("img"))
        else {
            continue;
        };
        let twin = dom_query::Selection::from(*noscript)
            .select("img")
            .attr("src");
        if let Some(address) = twin.filter(|address| !address.trim().is_empty()) {
            image.set_attr("src", address.trim());
            noscript.remove_from_parent();
        }
    }
}

/// Что читает `media::decode`, кроме SVG: остальные форматы нам не показать.
const READABLE_TYPES: [&str; 4] = ["image/webp", "image/png", "image/jpeg", "image/gif"];
const UNREADABLE_ENDINGS: [&str; 2] = [".avif", ".jxl"];

/// Адрес из `<source>`, если `src` в формате, которого мы не читаем.
///
/// fasterthanli.me пишет в `<img>` JPEG XL, а WebP кладёт рядом в `<picture>`:
/// браузер выбирает сам, а у нас вместо снимка стояла рамка. В остальных
/// случаях `src` лучше `<source>` (см. `noscript_twins`), поэтому только здесь.
/// Источник с `media` — для другого экрана: берём его, только если другого нет.
fn readable_sources(doc: &Document) {
    for image in doc.select("picture img[src]").nodes() {
        let unreadable = image.attr("src").is_some_and(|src| {
            let path = src.split(['?', '#']).next().unwrap_or_default();
            let path = path.trim_end().to_ascii_lowercase();
            UNREADABLE_ENDINGS.iter().any(|end| path.ends_with(end))
        });
        if !unreadable {
            continue;
        }
        let readable: Vec<NodeRef> = image
            .parent()
            .map(|picture| picture.element_children())
            .unwrap_or_default()
            .into_iter()
            .filter(|source| {
                source.has_name("source")
                    && source
                        .attr("type")
                        .is_some_and(|kind| READABLE_TYPES.contains(&kind.trim()))
            })
            .collect();
        let chosen = readable
            .iter()
            .find(|source| !source.has_attr("media"))
            .or(readable.first());
        let srcset = chosen.and_then(|source| source.attr("srcset"));
        let address = srcset.as_deref().and_then(|srcset| {
            let first = srcset.split(',').next()?;
            first.split_whitespace().next()
        });
        if let Some(address) = address {
            image.set_attr("src", address);
        }
    }
}

/// Тело SVG-заглушки короче этого, в знаках записи. Пустой `<svg>` занимает
/// около ста: на 1120 сохранённых страницах самая длинная заглушка — 106.
const PLACEHOLDER_SVG: usize = 256;

/// Адрес ленивой картинки вместо крошечной SVG-заглушки (#63).
///
/// Заглушку GIF подменит и `dom_smoothie`, как Readability.js, а SVG в base64
/// он пропускает нарочно: маленький SVG бывает настоящей картинкой. Поэтому
/// признаков два: размер заглушки и адрес рядом. Без адреса маленький SVG
/// остаётся картинкой, большой не трогаем и с адресом.
///
/// Заглушка в base64 и в процентной записи — одно и то же, и класс `lazy`
/// не обязателен: на него `dom_smoothie` смотрит, а страницы ставят не всегда.
/// `data-srcset` без `data-src` на сохранённых страницах не встретился,
/// а `srcset` дальше никто не читает.
fn unlazy(doc: &Document) {
    for image in doc.select("img[src^=\"data:image/svg+xml\" i]").nodes() {
        let placeholder = image.attr("src").is_some_and(|src| {
            src.split_once(',')
                .is_some_and(|(_, body)| body.len() < PLACEHOLDER_SVG)
        });
        let address = LAZY_ADDRESS
            .iter()
            .filter_map(|name| image.attr(name))
            .find(|address| !address.trim().is_empty());
        if let (true, Some(address)) = (placeholder, address) {
            image.set_attr("src", address.trim());
        }
    }
}

/// Значки шрифта Material: в тексте это слова, `chevron_left`, из которых
/// шрифт рисует стрелку. Подпись из нескольких слов значком не бывает.
fn icon_words(doc: &Document) {
    let icons = "[class*=\"material-icons\"], [class*=\"material-symbols\"]";
    for icon in doc.select(icons).nodes() {
        if !icon.text().trim().contains(' ') {
            icon.remove_from_parent();
        }
    }
}

/// Источник снимка в `<small>` CSS ставит с новой строки, а без него он
/// прилипал к подписи: «this weekImage: Valentyn» (dw.com).
fn spaced_credits(doc: &Document) {
    for credit in doc.select("figcaption small").nodes() {
        let glued = credit
            .prev_sibling()
            .and_then(|before| before.text().chars().last())
            .is_some_and(|sign| !sign.is_whitespace());
        if glued {
            credit.insert_before(&doc.tree.new_text(" "));
        }
    }
}

/// Буквица, отделённая от своего слова пробелом вёрстки.
///
/// На странице буква висит отдельно, и пробела за ней не видно, а без CSS
/// выходит «D er Krieg» (taz). Узнаём по классу, и только если буква одна
/// и слово за ней продолжается строчной.
fn drop_caps(doc: &Document) {
    const CAPS: &str = "[class*=\"initial-letter\" i], [class*=\"dropcap\" i], \
                        [class*=\"drop-cap\" i], [class*=\"first-letter\" i]";
    for letter in doc.select(CAPS).nodes() {
        let shown = letter.text();
        let mut signs = shown.trim().chars();
        if !signs.next().is_some_and(char::is_alphabetic) || signs.next().is_some() {
            continue;
        }
        let Some(gap) = letter.next_sibling().filter(NodeRef::is_text) else {
            continue;
        };
        let written = gap.text();
        let rest = written.trim_start();
        if rest.len() == written.len() {
            continue;
        }
        let word = if rest.is_empty() {
            gap.next_sibling().map(|next| next.text().to_string())
        } else {
            Some(rest.to_owned())
        };
        if word.is_some_and(|word| word.chars().next().is_some_and(char::is_lowercase)) {
            gap.replace_with(&doc.tree.new_text(rest));
        }
    }
}

/// Больше этого блок не врезка, а часть страницы: SZ зовёт так шапку всего сайта.
const SKIPPED_BLOCK_CHARS: usize = 3000;

/// Врезка, которую страница сама предлагает перепрыгнуть.
///
/// BBC ставит посреди статьи «Самое популярное» для скринридера: ссылка
/// «Skip … and continue reading» на `#end-of-recommendations`, список и метка
/// «End of …». Обе метки лежат внутри врезки — по ним она и видна: ближайший
/// предок ссылки, в котором есть цель, и есть вся врезка.
fn skipped_blocks(doc: &Document) {
    const LEVELS: usize = 3;
    for link in doc.select("a[href^=\"#end-of\"]").nodes() {
        let Some(href) = link.attr("href") else {
            continue;
        };
        let target = href.trim_start_matches('#');
        let block = link.ancestors_it(Some(LEVELS)).find(|up| {
            up.descendants_it()
                .any(|node| node.id_attr().as_deref() == Some(target))
        });
        if let Some(block) = block.filter(|block| {
            matches!(
                block.node_name().as_deref(),
                Some("section" | "aside" | "div")
            ) && block.text().chars().count() <= SKIPPED_BLOCK_CHARS
        }) {
            block.remove_from_parent();
        }
    }
}

/// Значок ссылки на сам заголовок — не текст заголовка.
///
/// Генераторы сайтов оборачивают заголовок ссылкой на него же, а внутрь
/// кладут «#», «¶» или звено цепи, спрятанные от скринридера
/// (`aria-hidden="true"`): глазами это кнопка «дай ссылку на этот раздел»,
/// в тексте — мусор перед первым словом («## [#TLDR](…)» у overreacted.io).
///
/// Правило по форме и узкое с двух сторон: только внутри заголовка, только
/// то, что сама страница объявила невидимым для чтения, и только если это
/// знак-другой. Подпись, честно спрятанную от скринридера как дубль
/// (карточки ленты, см. `thumbs`), такое правило не заденет — она длиннее.
fn unpermalink(doc: &Document) {
    const GLYPH_CHARS: usize = 2;

    let inside_heads: String = HEAD_TAGS
        .split(", ")
        .map(|tag| format!("{tag} [aria-hidden=\"true\"]"))
        .collect::<Vec<_>>()
        .join(", ");

    for node in doc.select(&inside_heads).nodes() {
        if node.text().trim().chars().count() <= GLYPH_CHARS {
            node.remove_from_parent();
        }
    }

    // Тот же жест, набранный иначе: ссылка на блок, внутри которого она
    // же и лежит. Номер пункта у «Ководства» (`<a href="#01">01</a>`
    // внутри `<div id="01">`), номер примечания у bizibah. Адрес такой
    // ссылки ведёт в то место, где читатель уже стоит, — снимаем адрес,
    // но оставляем текст: номер пункта это часть текста, по нему на него
    // и ссылаются.
    for link in doc.select("a[href^='#']").nodes() {
        let Some(href) = link.attr("href") else {
            continue;
        };
        let Some(id) = href.strip_prefix('#') else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        let self_link = link
            .ancestors_it(None)
            .any(|up| up.attr("id").is_some_and(|own| own.as_ref() == id));
        if !self_link {
            continue;
        }
        // Если текст ссылки — сам якорь, набранный якорем («#section2»
        // у alistapart), читать в нём нечего: это тот же значок «дай ссылку
        // на раздел», только словами. Решётка тут и есть признак: без неё
        // совпадение текста с якорем значит обратное — так набран сам
        // заголовок (`<h2 id="rust-analyzer"><a href="#rust-analyzer">
        // rust-analyzer</a></h2>` у matklad), и выбросить его значит
        // потерять раздел.
        let text = squeeze(&link.text());
        if text.strip_prefix('#') == Some(id) {
            link.remove_from_parent();
        } else {
            link.remove_attr("href");
        }
    }
}

/// Ингредиент рецепта — текст рецепта, даже когда он ссылка (#69).
///
/// Сайты рецептов ведут ингредиент на страницу продукта: у gastronom.ru
/// `<div itemprop="recipeIngredient"><a href="/product/…">сахар 4 ст. л.</a></div>`.
/// Блок, весь текст которого — ссылка, Readability считает обвязкой и выбрасывает:
/// из семи ингредиентов оставались два, те, что без ссылки. Что это часть
/// рецепта, говорит разметка schema.org (`recipeIngredient`, прежде
/// `ingredients`) — по ней и решаем, а не по сайту. Ссылка становится текстом:
/// без неё Readability ингредиент оставляет, а страница продукта читателю
/// рецепта ни к чему. Только когда ссылка — весь ингредиент: у povarenok.ru
/// ссылка — одно название («Молоко (цельное) — 250 мл»), такой ингредиент
/// Readability и так оставляет, и ссылка остаётся при нём.
fn ingredients_as_text(doc: &Document) {
    for item in doc
        .select("[itemprop~='recipeIngredient'], [itemprop~='ingredients']")
        .nodes()
    {
        let links = dom_query::Selection::from(*item).select("a");
        let whole = squeeze(&item.text());
        if whole.is_empty() || squeeze(&links.text()) != whole {
            continue;
        }
        for link in links.nodes() {
            for attr in ["href", "target", "rel"] {
                link.remove_attr(attr);
            }
            link.rename("span");
        }
    }
}

/// Стоит ли возвращать выпавший заголовок.
///
/// Правило узкое, потому что заголовков на странице всегда больше, чем
/// в статье: у коробки навигации, у инфобокса, у подвала — свои. Признаки
/// по форме: заголовок это короткая строка (`HEAD_CHARS`), он не лежит
/// в обвязке (`ASIDE_TAGS`) и не лежит в таблице — там он подпись
/// к таблице, а не раздел статьи.
/// Вид абзаца: его класс, тег и класс обёртки. По нему узнаётся начало
/// статьи выше первого взятого абзаца (см. `restore`). Свой класс нужен
/// не меньше обёртки: список спонсоров fasterthanli.me лежит в той же
/// обёртке, что и статья, но абзацем `class="sponsor-list"`.
fn block_kind(node: &NodeRef) -> Option<(String, String, String)> {
    let class = |node: &NodeRef| {
        node.attr("class")
            .map(|class| class.to_string())
            .unwrap_or_default()
    };
    let parent = node.parent()?;
    Some((class(node), parent.node_name()?.to_string(), class(&parent)))
}

/// Весь текст узла — текст его ссылок.
fn all_link(node: &NodeRef) -> bool {
    let links: String = node
        .descendants()
        .iter()
        .filter(|inner| inner.node_name().as_deref() == Some("a"))
        .map(|link| squeeze(&link.text()))
        .collect::<Vec<_>>()
        .join(" ");
    !links.is_empty() && squeeze(&links) == squeeze(&node.text())
}

/// `<h1>` с названием статьи — верхняя граница её текста (см. `restore`).
/// Название сверяем словами: `<title>` бывает с именем сайта, `<h1>` — без.
fn is_title(node: &NodeRef, text: &str, title: &str) -> bool {
    if node.node_name().as_deref() != Some("h1") {
        return false;
    }
    let (head, title) = (plain_words(text), plain_words(title));
    !head.is_empty() && !title.is_empty() && (title.contains(&head) || head.contains(&title))
}

fn worth_heading(node: &NodeRef, text: &str, title: &str) -> bool {
    if text.chars().count() > HEAD_CHARS {
        return false;
    }
    // Название статьи мы печатаем сами, первой строкой. Заголовок, который
    // его повторяет, — это тот же `<h1>` со страницы, и вернуть его значит
    // напечатать название дважды. Поймано на polygon: `<title>` набран
    // капитализацией, `<h1>` обычной строкой, — поэтому сверяем без учёта
    // регистра, а не побайтово.
    if !title.trim().is_empty() && text.to_lowercase() == squeeze(title).to_lowercase() {
        return false;
    }
    !node.ancestors_it(None).any(|up| {
        up.node_name()
            .is_some_and(|name| ASIDE_TAGS.contains(&name.as_ref()) || name.as_ref() == "table")
    })
}

/// Стоит ли возвращать выпавшую картинку.
///
/// Значок сюда не попадёт — его снял `deicon` до извлечения, — но проверку
/// повторяем: она дешёвая, а мелкая картинка в обвязке бывает и без ссылки.
/// Остальное решают границы статьи и место: картинка в шапке, в подвале,
/// в боковой колонке или в таблице иллюстрацией не является.
fn worth_shot(node: &NodeRef) -> bool {
    if is_icon(node) {
        return false;
    }
    // `figure` из списка обвязки здесь исключён намеренно: для прозы
    // врезка это обвязка, а для картинки `<figure>` — родное место.
    let chrome = node.ancestors_it(None).any(|up| {
        up.node_name().is_some_and(|name| {
            let name = name.as_ref();
            (ASIDE_TAGS.contains(&name) && name != "figure") || name == "table"
        })
    });
    if chrome {
        return false;
    }
    // Картинка в ссылке бывает двух разных вещей. Ссылка на файл картинки —
    // это «открыть в полном размере», нормальная часть статьи. Ссылка
    // на страницу — это анонс, карточка «читайте ещё», и возвращать её
    // значит тащить в статью чужие заголовки.
    node.ancestors_it(None)
        .filter(|up| up.node_name().as_deref() == Some("a"))
        .all(|link| {
            link.attr("href")
                .is_some_and(|href| crate::markdown::points_at_image(&href))
        })
}

/// Заглавная картинка статьи — та, которую страница объявила своей.
///
/// Иллюстрация лида доезжает до читателя не всегда: у panorama.pub она
/// вовсе не картинка, а фон блока (`data-bg-image-jpeg`), и `<img>` для
/// неё на странице нет ни одного. Разбирать чужой CSS мы не станем, но
/// то же самое страница объявляет о себе стандартом — Open Graph, той
/// самой карточкой, которую показывают мессенджеры.
///
/// Правило узкое с двух сторон: страница объявила себя статьёй
/// (`og:type`), и в статье не нашлось **ни одной** своей картинки —
/// иначе заглавная приехала бы вторым экземпляром того, что уже стоит
/// первым абзацем. Цена записана честно: у личного блога в этой карточке
/// лежит портрет автора (nav.al, joelonsoftware), и он встанет над
/// статьёй. Замер по корпусу 13 сентября 2026: тринадцать страниц без
/// картинки объявляют себя статьёй, у одиннадцати в карточке настоящая
/// иллюстрация, у двух — портрет.
fn with_cover(source: &Document, content_html: String, url: &str) -> String {
    let meta = |selector: &str| -> Option<String> {
        source
            .select(selector)
            .nodes()
            .first()
            .and_then(|node| node.attr("content"))
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };

    let article = meta("meta[property='og:type']").is_some_and(|kind| kind == "article");
    if !article {
        return content_html;
    }

    let content = Document::from(content_html.clone());
    if content.select("img").nodes().iter().any(has_source) {
        return content_html;
    }

    let Some(cover) =
        meta("meta[property='og:image']").or_else(|| meta("meta[name='twitter:image']"))
    else {
        return content_html;
    };
    let Some(cover) = absolute(Url::parse(url).ok().as_ref(), &cover) else {
        return content_html;
    };
    let alt = meta("meta[property='og:image:alt']").unwrap_or_default();

    let image = format!(
        "<p><img src=\"{}\" alt=\"{}\"></p>",
        escape(&cover),
        escape(&alt)
    );
    match content.select("#readability-page-1").nodes().first() {
        Some(node) => {
            node.prepend_html(image);
            node.html().to_string()
        }
        None => format!("{image}{content_html}"),
    }
}

fn has_source(node: &NodeRef) -> bool {
    node.attr("src")
        .is_some_and(|src| !src.trim().is_empty() && !src.trim().starts_with("data:"))
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

/// Что вернуть вместе с картинкой: её `<figure>`, если он есть, — там
/// подпись и ссылка «открыть в полном размере». Иначе саму картинку.
fn lost_shot<'a>(image: &NodeRef<'a>) -> NodeRef<'a> {
    const WRAPPERS: [&str; 2] = ["figure", "picture"];

    let mut block = *image;
    for up in image.ancestors_it(Some(3)) {
        if up
            .node_name()
            .is_some_and(|name| WRAPPERS.contains(&name.as_ref()))
        {
            block = up;
        }
    }
    block
}

fn para_key(node: &NodeRef) -> Option<(String, usize)> {
    let text = squeeze(&shown_text(node));
    let words = text.split_whitespace().count();
    if words < KEY_WORDS {
        return None;
    }
    Some((text.chars().take(KEY_LEN).collect(), words))
}

/// Текст абзаца без того, что снимет `Readability`. Иначе один абзац дал бы
/// два ключа, на странице и в статье, и вернулся бы второй копией.
fn shown_text(node: &NodeRef) -> String {
    const HIDDEN: &str =
        "[aria-hidden=\"true\"], [hidden], [style*=\"display:none\"], [style*=\"display: none\"]";
    if !dom_query::Selection::from(*node).select(HIDDEN).exists() {
        return node.text().to_string();
    }
    let copy = Document::from(node.html().to_string());
    copy.select(HIDDEN).remove();
    copy.select("body").text().to_string()
}

/// Стоит ли возвращать выпавший абзац.
fn worth_restoring(node: &NodeRef, words: usize) -> bool {
    if words < ORPHAN_WORDS {
        return false;
    }
    let aside = node.ancestors_it(None).any(|up| {
        up.node_name()
            .is_some_and(|name| ASIDE_TAGS.contains(&name.as_ref()))
    });
    !aside || words >= ASIDE_WORDS
}

/// Развернуть адреса в куске, оставив его куском: `absolute_html` отдаёт
/// целый документ, а этот кусок встаёт соседом абзаца внутри статьи.
fn fragment(html: &str, base: &str) -> String {
    let doc = Document::from(absolute_html(html, base));
    doc.select("body").inner_html().to_string()
}

/// Язык блока кода — в атрибут, который переживёт извлечение.
///
/// Подсветка (`code::spans`) берёт язык из ограждения, ограждение пишет
/// конвертер по классу `language-*` — а Readability классы вычищает целиком
/// (`keep_classes: false`, и `classes_to_preserve` понимает точные имена,
/// не префиксы). До конвертера язык не доезжает, и подсветка на любой
/// веб-странице выходит общая. Поэтому снимаем язык сами, до извлечения,
/// и кладём в `data-lang`: атрибуты Readability не трогает.
///
/// Лежит он в трёх местах, и все три встречаются в корпусе: на самом
/// `<code>` (brandur, rust book), на нём же атрибутом (`data-lang="plain"`
/// у блога Rust), на обёртке — у fasterthanli.me язык объявлен
/// на `<figure class="code-block" data-lang="shell">`, а у `<code>`
/// внутри только класс вёрстки.
fn keep_lang(doc: &Document) {
    for code in doc.select("code").nodes() {
        // Блок, а не код-спан: признак тот же, по которому их различает
        // конвертер, — перевод строки внутри либо `<pre>` снаружи.
        let in_pre = code
            .parent()
            .and_then(|parent| parent.node_name())
            .as_deref()
            == Some("pre");
        if !in_pre && !code.text().contains('\n') {
            continue;
        }
        let plain = code.has_attr("data-plain").then(|| "text".to_owned());
        let Some(language) = nearest_language(code).or(plain) else {
            continue;
        };
        code.set_attr("data-lang", &language);
    }
}

/// Стих, размеченный классом, — в атрибут, который переживёт извлечение
/// (#21).
///
/// Повод тот же, что у [`keep_lang`]: Readability снимает `class` с итоговой
/// статьи, и после неё признак `verse`/`stanza`/`poem` уже не прочесть.
/// Атрибуты она не трогает — кладём признак в `data-verse`, а собирает
/// строки [`verse`] уже после извлечения. Тег не меняем: у `div` и `p`
/// в счёте Readability свои правила, и переименование сдвинуло бы выбор.
///
/// Класс — без оглядки на регистр (`div.Poem` у rupoem.ru): селектор `.poem`
/// его не находит, поэтому перебираем классы сами.
///
/// Здесь же строки с висячим отступом: так стих верстают без всякого класса
/// (Poetry Foundation — `<div style="text-indent: -1em; padding-left: 1em">`
/// на строку, пустой такой же между строфами). Readability снимает `style`,
/// превращает строки в абзацы и выбрасывает пустые, и стих приезжал абзацем
/// на строку, без строф. Ряд таких соседей — стих, если в нём хотя бы четыре
/// строки и три четверти из них короткие, как у стиха ([`VERSE_LINE`]):
/// висячим отступом набирают и список литературы, но его строки длинные.
/// Строка после пустой помечается началом строфы ([`STANZA_ATTR`]).
fn keep_verse_class(doc: &Document) {
    for node in doc.select("[class]").nodes() {
        if let Some(class) = VERSE_CLASSES
            .into_iter()
            .find(|class| has_word_class(node, class))
        {
            node.set_attr(VERSE_ATTR, class);
        }
    }

    let mut runs: Vec<Vec<NodeRef>> = Vec::new();
    for node in doc.select("[style*=\"text-indent\" i]").nodes() {
        if !hangs(node) {
            continue;
        }
        let follows = runs.last().and_then(|run| run.last()).is_some_and(|last| {
            last.next_element_sibling()
                .is_some_and(|next| next.id == node.id)
        });
        match runs.last_mut() {
            Some(run) if follows => run.push(*node),
            _ => runs.push(vec![*node]),
        }
    }
    for run in runs {
        let lengths: Vec<usize> = run
            .iter()
            .map(|line| squeeze(&line.text()).chars().count())
            .filter(|&chars| chars > 0)
            .collect();
        let short = lengths.iter().filter(|&&chars| chars <= VERSE_LINE).count();
        if lengths.len() < 4 || short * 4 < lengths.len() * 3 {
            continue;
        }
        let mut gap = false;
        for line in run {
            if squeeze(&line.text()).is_empty() {
                gap = true;
                continue;
            }
            // `<div>` из одного текста Readability сама делает `<p>`, но новым
            // узлом, без атрибутов, — и метка пропадала. Делаем это раньше неё:
            // счёт тот же, метка остаётся.
            if line.is("div") && !line.children().iter().any(|child| child.is(BLOCKS)) {
                line.rename("p");
            }
            line.set_attr(VERSE_ATTR, "verse");
            if std::mem::take(&mut gap) {
                line.set_attr(STANZA_ATTR, "");
            }
        }
    }
}

/// Узлы, которые сами делят текст на строки или абзацы: внутри строки стиха
/// их не бывает.
const BLOCKS: &str = "p, div, li, ul, ol, table, blockquote, pre, h1, h2, h3, h4, h5, h6, \
                      figure, section, article, poem, stanza, v";

/// Висячий отступ в собственном `style`: `text-indent` меньше нуля.
fn hangs(node: &NodeRef) -> bool {
    node.attr("style").is_some_and(|style| {
        style
            .split(';')
            .filter_map(|rule| rule.split_once(':'))
            .any(|(name, value)| {
                name.trim().eq_ignore_ascii_case("text-indent") && value.trim().starts_with('-')
            })
    })
}

/// Классы стиха: строка, строфа, стихотворение.
const VERSE_CLASSES: [&str; 3] = ["verse", "stanza", "poem"];

/// Куда [`keep_verse_class`] кладёт класс стиха.
const VERSE_ATTR: &str = "data-verse";

/// Строка, с которой начинается строфа, — когда строфы не обёрнуты,
/// а разделены пустой строкой (см. [`keep_verse_class`]).
const STANZA_ATTR: &str = "data-stanza";

/// Самая длинная строка, которую ещё считаем строкой стиха, — та же,
/// что у `page::VERSE_LINE`.
const VERSE_LINE: usize = 60;

/// Язык у самого блока или у ближайшей обёртки.
fn nearest_language(code: &NodeRef) -> Option<String> {
    std::iter::successors(Some(*code), NodeRef::parent)
        .take(LANG_DEPTH)
        .find_map(|node| language_of(&node))
}

/// Где язык объявлен атрибутом.
pub(crate) const LANG_ATTRS: [&str; 3] = ["data-lang", "data-language", "data-code-language"];

/// Чем размечают язык в классе.
pub(crate) const LANG_PREFIXES: [&str; 5] = [
    "language-",
    "lang-",
    "highlight-source-",
    "mw-highlight-lang-",
    "highlight-",
];

/// Что на узле объявлено языком.
///
/// Атрибут вперёд класса: у chroma рядом стоят `class="language-rust"`
/// и `data-lang="rust"`, и второй уже очищен от префикса.
fn language_of(node: &NodeRef) -> Option<String> {
    let named = LANG_ATTRS.iter().find_map(|attr| node.attr(attr));
    if let Some(language) = named.as_deref().and_then(language_token) {
        return Some(language);
    }

    let class = node.attr("class")?;
    // SyntaxHighlighter и MDN пишут язык через двоеточие и пробел:
    // `class="brush: html notranslate"`.
    if let Some(language) = class.split("brush:").nth(1).and_then(language_token) {
        return Some(language);
    }
    class.split_whitespace().find_map(|class| {
        LANG_PREFIXES
            .iter()
            .find_map(|prefix| class.strip_prefix(prefix))
            .and_then(language_token)
    })
}

/// Имя языка, пригодное для ограждения: одно слово из букв, цифр и знаков,
/// которые встречаются в именах языков (`c++`, `c#`, `objective-c`).
///
/// Сайты кладут в это место что угодно — «Shell session», пустую строку,
/// подпись к блоку, — а попадает оно прямо в текст статьи и в сохранённый
/// файл.
pub(crate) fn language_token(raw: &str) -> Option<String> {
    const LIMIT: usize = 20;

    let token = raw.split_whitespace().next()?.to_ascii_lowercase();
    let ok = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '#' | '-' | '_' | '.');
    // `default` — так Sphinx зовёт язык проекта, имени в нём нет.
    if token.is_empty() || token.len() > LIMIT || !token.chars().all(ok) || token == "default" {
        return None;
    }
    Some(token)
}

/// Лента страницы: узел, в котором лежат все карточки.
///
/// Карточка — заголовок, который целиком ссылка на другую страницу; форма
/// та же, по которой конвертер отличает анонс от раздела. Readability
/// на ленте выбирает самую текстовую карточку и выбрасывает остальные
/// девятнадцать: получается «статья» под именем сайта, которой на странице
/// нет. Поэтому ленту снимаем сами — общим предком карточек, а не всей
/// страницей: так в текст не попадают ни меню, ни подвал.
///
/// Снимать надо до извлечения: `Readability` забирает документ себе.
fn listing(doc: &Document, base: &str) -> Option<Listing> {
    let cards: Vec<NodeRef> = doc
        .select("h1, h2, h3")
        .nodes()
        .iter()
        .filter(|node| is_card(node))
        .cloned()
        .collect();

    if cards.len() < MIN_CARDS {
        return None;
    }

    let region = common_ancestor(&cards)?;
    // Лента — часть страницы, а не страница целиком. Если в вырезанное
    // попали меню или подвал, значит общий предок карточек — весь документ:
    // так бывает, когда заголовок-ссылка нашёлся и в шапке, и сбоку.
    // Тогда вырезать нечего, и страница остаётся статьёй.
    if region
        .descendants()
        .iter()
        .any(|node| matches!(node.node_name().as_deref(), Some("nav" | "footer")))
    {
        return None;
    }

    let weight = cards
        .iter()
        .map(|card| squeeze(&block_of(card, &cards).text()).chars().count())
        .sum();

    Some(Listing {
        html: absolute_html(&region.html(), base),
        text: squeeze(&region.text()),
        weight,
        cards: cards.len(),
    })
}

/// Карточка целиком: самый верхний предок заголовка, в котором нет других
/// заголовков-карточек. Это и есть запись ленты — с миниатюрой, датой
/// и подводкой.
fn block_of<'a>(card: &NodeRef<'a>, cards: &[NodeRef<'a>]) -> NodeRef<'a> {
    let mut block = *card;

    for parent in card.ancestors_it(None) {
        let shared = cards
            .iter()
            .any(|other| other.id != card.id && inside(other, &parent));
        if shared {
            break;
        }
        block = parent;
    }

    block
}

fn inside(node: &NodeRef, ancestor: &NodeRef) -> bool {
    node.ancestors_it(None).any(|up| up.id == ancestor.id)
}

/// Развернуть адреса в вырезанном куске.
///
/// Правим копию, а не само дерево: правка на месте досталась бы и статье —
/// `Readability` разбирает тот же документ, — и якоря заголовков
/// (`[#section2](#section2)`) превратились бы в адреса страницы.
fn absolute_html(html: &str, base: &str) -> String {
    let doc = Document::from(html.to_string());
    let base = Url::parse(base).ok();

    for node in doc.select("a[href], img[src]").nodes() {
        let attr = match node.node_name().as_deref() {
            Some("a") => "href",
            _ => "src",
        };
        let Some(value) = node.attr(attr) else {
            continue;
        };
        if let Some(absolute) = absolute(base.as_ref(), &value) {
            node.set_attr(attr, &absolute);
        }
    }

    doc.html().to_string()
}

/// Заголовок, который целиком является ссылкой на другую страницу.
fn is_card(node: &NodeRef) -> bool {
    let text = node.text();
    let text = text.trim();
    if text.is_empty() {
        return false;
    }

    let links: Vec<NodeRef> = node
        .descendants()
        .into_iter()
        .filter(|node| node.node_name().as_deref() == Some("a") && node.has_attr("href"))
        .collect();
    let [link] = links.as_slice() else {
        return false;
    };

    let href = link.attr("href").unwrap_or_default();
    let href = href.trim();
    // Ссылка на якорь внутри страницы — это раздел статьи, а не карточка.
    !href.is_empty() && !href.starts_with('#') && link.text().trim() == text
}

/// Ближайший общий предок карточек.
fn common_ancestor<'a>(cards: &[NodeRef<'a>]) -> Option<NodeRef<'a>> {
    let chains: Vec<Vec<dom_query::NodeId>> = cards
        .iter()
        .map(|card| card.ancestors_it(None).map(|node| node.id).collect())
        .collect();

    cards
        .first()?
        .ancestors_it(None)
        .find(|node| chains.iter().all(|chain| chain.contains(&node.id)))
}

/// Текст без лишних пробелов: разметка ставит их как придётся, а сравнивать
/// приходится куски из разных мест дерева.
fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Ссылка-карточка, которую Readability сделала `<div>`.
///
/// Readability (как и readability.js) переименовывает в `<div>` всякого
/// соседа статьи, который не блок из короткого списка, — чтобы его не сняли
/// потом по ошибке. Ссылка-карточка (`<a href><h2>…</h2><p>…</p></a>`,
/// список статей блога) так теряет ссылку: адрес остаётся атрибутом
/// `<div href>`, а открыть заголовок уже нельзя (#68, mzte.de). `href`
/// у `<div>` не бывает — значит, это и есть бывшая ссылка.
fn relinked(content_html: String) -> String {
    if !content_html.contains("<div href=") {
        return content_html;
    }
    let doc = Document::from(content_html.as_str());
    for node in doc.select("div[href]").nodes() {
        node.rename("a");
    }
    doc.select("body").inner_html().to_string()
}

/// Главная сайта — список его заголовков, а не одна статья.
///
/// Readability ищет на странице одну статью и находит её и на главной
/// новостного сайта: самую текстовую заметку, блок «главное» или колонку
/// мнений. Ленту карточек ([`listing`]) это не спасает: заголовки главной
/// редко лежат в `<h2>` под одним предком — они в `<span>`, `<div>`
/// и самих ссылках, разбросаны по десятку блоков. Замер 9 октября 2026,
/// 211 главных с лентой: из свежих заголовков ленты, которые есть в HTML,
/// до читателя доходило 42%, у половины главных — меньше половины, у многих
/// ни одного (elmundo, interfax, foxnews, huffpost).
///
/// Поэтому на корне сайта заголовки снимаются по форме ссылки — см.
/// [`headlines`], — и если извлечение донесло меньше двух третей, читатель
/// получает их списком, в порядке страницы. Донесло больше — оставляем
/// его: там лента с подводками, миниатюрами и рубриками, это богаче.
/// Половины мало: у TRT Arabi, «Медиазоны» и Express извлечение брало
/// 53–66% заголовков и теряло как раз свежую ленту. Итог на тех же
/// главных — 95% (2432 из 2561), хуже стал один «Коммерсантъ» (из 8
/// заголовков ленты — 0 вместо 1: свежая лента у него во врезке, а вместо
/// фотоблока теперь главные заметки дня).
///
/// Глубже корня бывает статья с колонкой ссылок рядом, и отличить её
/// по одной форме ссылок нельзя, — поэтому раздел узнаётся строже, см.
/// [`front`].
fn front_page(headlines: &[Link], shown_html: &str) -> Option<String> {
    if headlines.len() < MIN_HEADLINES {
        return None;
    }
    let shown: HashSet<String> = Document::from(shown_html)
        .select("a[href]")
        .nodes()
        .iter()
        .filter_map(|link| link.attr("href"))
        .filter_map(|href| bare_address(&href))
        .collect();
    let reached = headlines
        .iter()
        .filter(|link| bare_address(&link.address).is_some_and(|address| shown.contains(&address)))
        .count();
    if reached * 3 >= headlines.len() * 2 {
        return None;
    }
    let mut html = String::from("<ul>");
    for link in headlines {
        html.push_str(&format!(
            "<li><a href=\"{}\">{}</a></li>",
            escape(&link.address),
            escape(&link.title)
        ));
    }
    html.push_str("</ul>");
    Some(html)
}

/// Страница, которая — заголовки, а не статья (#41).
enum Front {
    /// Корень сайта или языковой версии: заголовки — со всего сайта.
    Home,
    /// Раздел: заголовки — только под этим путём (`/all/`).
    Section(String),
}

/// Главная или раздел — по адресу. Раздел — страница, чей адрес на статью
/// не похож, а статьи лежат под ним: `/all/` → `/all/reviews/gadgets/…`
/// у mobile-review, `/world` → `/world/2026/oct/…` у The Guardian.
/// Ссылки колонки рядом со статьёй ведут к соседям, а не вглубь её
/// адреса, — так раздел со статьёй не спутать. Страница ленты
/// (`/all/page/2/`) — тот же раздел. Лента рубрики из другого места сайта
/// (`/rubrics/world/` → `/news/…` у Ленты.ру) разделом не считается.
fn front(url: &str) -> Option<Front> {
    if is_front(url) {
        return Some(Front::Home);
    }
    let mut url = Url::parse(url).ok()?;
    let mut segments: Vec<String> = url
        .path_segments()?
        .filter(|segment| !segment.is_empty())
        .map(str::to_owned)
        .collect();
    if let [.., page, number] = segments.as_slice()
        && page == "page"
        && number.chars().all(|c| c.is_ascii_digit())
    {
        segments.truncate(segments.len() - 2);
    }
    if segments.is_empty() {
        return None;
    }
    let path = format!("/{}/", segments.join("/"));
    url.set_path(&path);
    (!looks_like_article(&url)).then_some(Front::Section(path))
}

/// Слова в тексте куска разметки.
fn words(html: &str) -> usize {
    Document::from(html).text().split_whitespace().count()
}

/// Корень сайта или его языковой версии: `/`, `/ru/`, `/en-us/`, `/index.html`,
/// а ещё `/home/index.html`: туда перенаправляет корень dailymail.com.
fn is_front(url: &str) -> bool {
    let Ok(url) = Url::parse(url) else {
        return false;
    };
    let segments: Vec<&str> = url.path().split('/').filter(|s| !s.is_empty()).collect();
    match segments.as_slice() {
        [] => true,
        [one] => is_locale(one) || one.starts_with("index.") || *one == "home",
        ["home", index] => index.starts_with("index."),
        _ => false,
    }
}

/// Код языка в пути: `ru`, `en-us`, `pt_BR`.
fn is_locale(segment: &str) -> bool {
    let letters = |part: &str| part.len() == 2 && part.chars().all(|c| c.is_ascii_alphabetic());
    let mut parts = segment.split(['-', '_']);
    let lang = parts.next().unwrap_or_default();
    let region = parts.next();
    parts.next().is_none() && letters(lang) && region.is_none_or(letters)
}

/// Заголовки страницы: ссылки, которые по форме ведут на статью своего сайта.
///
/// Заголовок — ссылка с текстом длиной в заголовок ([`HEADLINE_CHARS`],
/// [`HEADLINE_WORDS`]) на свой сайт ([`site_key`]), на адрес, похожий
/// на статью ([`looks_like_article`]), и не из меню, шапки, подвала или
/// врезки. Один адрес — одна строка: на главной одна заметка стоит дважды,
/// картинкой и заголовком, а то и в двух блоках сразу. Прототип того же
/// правила на 211 главных донёс 84% заголовков против 42%. У раздела
/// заголовки — только под его путём (`under`), у главной — `/`.
///
/// Снимать надо до извлечения: `Readability` забирает документ себе.
fn headlines(doc: &Document, url: &str, under: &str) -> Vec<Link> {
    let Ok(base) = Url::parse(url) else {
        return Vec::new();
    };
    let Some(home) = base.host_str().map(site_key) else {
        return Vec::new();
    };
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for link in doc.select("a[href]").nodes() {
        if in_chrome(link) {
            continue;
        }
        let Some(address) = link
            .attr("href")
            .and_then(|href| absolute(Some(&base), &href))
        else {
            continue;
        };
        let Ok(parsed) = Url::parse(&address) else {
            continue;
        };
        if !matches!(parsed.scheme(), "http" | "https")
            || parsed.host_str().map(site_key).as_deref() != Some(home.as_str())
            || !parsed.path().starts_with(under)
        {
            continue;
        }
        let heading = heading_of(link);
        // Пустая ссылка поверх карточки называет заметку в `aria-label`
        // (The Guardian): для скринридера это и есть её заголовок.
        let title = heading.clone().unwrap_or_else(|| {
            let text = spaced_text(link);
            match link.attr("aria-label") {
                Some(label) if text.is_empty() => squeeze(&label),
                _ => text,
            }
        });
        let words = title.split_whitespace().count();
        let shaped = looks_like_article(&parsed)
            && title.chars().count() >= HEADLINE_CHARS
            && words >= HEADLINE_WORDS;
        // Заголовок карточки — заголовок, какой бы короткий он ни был
        // («Hardy times» у The Critic). Но не рубрика: «Sport» ведёт
        // в раздел, а в адресе раздела нет ни слага, ни номера.
        let slug = parsed.path().contains('-') || looks_like_article(&parsed);
        let card = heading.is_some() && words >= 2 && slug;
        if !shaped && !card {
            continue;
        }
        let Some(key) = bare_address(&address) else {
            continue;
        };
        if seen.insert(key) {
            out.push(Link { title, address });
        }
    }
    out
}

/// Заголовок, которым ссылка является: `<h3><a>…</a></h3>` — целиком,
/// или `<a><h3>…</h3><p>…</p></a>` — тогда заголовок без подводки.
fn heading_of(link: &NodeRef) -> Option<String> {
    let is_heading =
        |node: &NodeRef| matches!(node.node_name().as_deref(), Some("h1" | "h2" | "h3" | "h4"));
    if let Some(up) = link.ancestors_it(Some(3)).find(is_heading) {
        let text = squeeze(&up.text());
        return (text == squeeze(&link.text())).then_some(text);
    }
    link.descendants()
        .into_iter()
        .find(is_heading)
        .map(|heading| squeeze(&heading.text()))
        .filter(|text| !text.is_empty())
}

/// Текст узла с пробелом на границах блоков: у карточки
/// `<div>Алиса Литовка</div><div>микробиолог</div><p>Пока…</p>` — три куска,
/// а не «Алиса ЛитовкамикробиологПока…», как склеивает `text()`.
fn spaced_text(node: &NodeRef) -> String {
    fn walk(node: &NodeRef, out: &mut String) {
        for child in node.children_it(false) {
            if child.is_text() {
                out.push_str(&child.text());
                continue;
            }
            if !child.is_element() {
                continue;
            }
            let name = child.node_name();
            let name = name.as_deref().unwrap_or_default();
            if matches!(name, "script" | "style" | "noscript" | "template") {
                continue;
            }
            let inline = matches!(
                name,
                "a" | "span"
                    | "b"
                    | "i"
                    | "em"
                    | "strong"
                    | "small"
                    | "sup"
                    | "sub"
                    | "mark"
                    | "abbr"
                    | "time"
                    | "q"
                    | "s"
                    | "u"
                    | "code"
                    | "cite"
                    | "bdi"
                    | "font"
            );
            if !inline {
                out.push(' ');
            }
            walk(&child, out);
            if !inline {
                out.push(' ');
            }
        }
    }
    let mut out = String::new();
    walk(node, &mut out);
    squeeze(&out)
}

/// Ссылка из обвязки страницы: меню, врезка, шапка или подвал сайта.
///
/// Шапка и подвал внутри `<article>` — свои у карточки, а не у сайта:
/// в `<header>` карточки заголовок и стоит (Expansión, Caracol).
fn in_chrome(link: &NodeRef) -> bool {
    let mut edge = false;
    for up in link.ancestors_it(None) {
        match up.node_name().as_deref() {
            Some("nav" | "aside") => return true,
            Some("header" | "footer") => edge = true,
            Some("article") => edge = false,
            _ => {}
        }
    }
    edge
}

/// Адрес похож на статью: путь длиннее раздела, и в нём номер (три цифры
/// подряд — id или год), слаг через дефисы или идентификатор; номер
/// подлиннее ([`ARTICLE_NUMBER`]) — при любой длине пути.
fn looks_like_article(url: &Url) -> bool {
    let path = url.path();
    let digits = |run: usize| {
        path.as_bytes()
            .windows(run)
            .any(|window| window.iter().all(u8::is_ascii_digit))
    };
    if digits(ARTICLE_NUMBER) {
        return true;
    }
    if path.chars().count() <= ARTICLE_PATH {
        return false;
    }
    let id = path.split('/').any(|segment| {
        segment.len() >= ARTICLE_ID
            && segment.chars().all(|c| c.is_ascii_alphanumeric())
            && segment.chars().any(|c| c.is_ascii_digit())
            && segment.chars().any(|c| c.is_ascii_alphabetic())
    });
    digits(3) || id || path.matches('-').count() >= 2
}

/// Сайт по хосту: без `www.` и без поддомена — `edition.cnn.com` и `cnn.com`
/// один сайт. Списка публичных суффиксов у нас нет, поэтому грубо: два
/// последних имени, а при двухбуквенной зоне с общим вторым именем
/// ([`SECOND_LEVEL`]: `bbc.co.uk`, `abc.net.au`) — три.
///
/// Общее имя — списком, не по длине: «второе имя не длиннее трёх букв»
/// делало зоной и `rbc.ru`, и региональная главная `nsk.rbc.ru` теряла
/// заголовки с `www.rbc.ru` — шесть своих против порога в восемь (#49).
pub(crate) fn site_key(host: &str) -> String {
    let host = host.strip_prefix("www.").unwrap_or(host);
    let labels: Vec<&str> = host.split('.').collect();
    let n = labels.len();
    let take = if n > 2 && labels[n - 1].len() == 2 && SECOND_LEVEL.contains(&labels[n - 2]) {
        3
    } else {
        2
    };
    labels[n.saturating_sub(take)..].join(".")
}

/// Имена второго уровня, под которыми страны раздают домены:
/// `co.uk`, `com.au`, `ne.jp`, `gob.mx`, `gouv.fr`.
const SECOND_LEVEL: &[&str] = &[
    "ac", "co", "com", "edu", "go", "gob", "gouv", "gov", "govt", "ltd", "mil", "ne", "net", "nhs",
    "nic", "nom", "or", "org", "plc", "sch",
];

/// Адрес без запроса и решётки: так одна заметка узнаётся под разными
/// метками (`?utm_source=…`, `#comments`).
fn bare_address(address: &str) -> Option<String> {
    let mut url = Url::parse(address.trim()).ok()?;
    url.set_query(None);
    url.set_fragment(None);
    Some(url.to_string())
}

/// Картинки, спрятанные за ссылками: адрес ссылки → адрес картинки.
///
/// Лента состоит из карточек «миниатюра плюс заголовок», и миниатюру сайт
/// помечает `aria-hidden="true"` — для скринридера она дубль соседнего
/// заголовка, и размечено это правильно. Readability понимает подсказку
/// буквально и выбрасывает картинку вместе со ссылкой; читателю, который
/// смотрит глазами, карточка без картинки уже не карточка.
///
/// Поэтому миниатюры снимаются с исходного дерева, до извлечения, и в текст
/// возвращаются только там, где страница оказалась лентой: в статье такая
/// подстановка была бы отсебятиной.
///
/// Адреса разворачиваем сами: `fix_relative_uris` из dom_smoothie правит
/// только извлечённое содержимое, а мы берём картинки мимо него.
fn thumbs(doc: &Document, base: &str) -> HashMap<String, String> {
    /// Насколько глубоко картинка сидит внутри ссылки. Обычно `<a><img>`,
    /// но между ними бывает `<figure>` или `<span>` с рамкой.
    const DEPTH: usize = 4;

    let base = Url::parse(base).ok();
    let mut out = HashMap::new();

    for img in doc.select("img[src]").nodes() {
        let Some(src) = img.attr("src") else {
            continue;
        };
        let Some(link) = img
            .ancestors_it(Some(DEPTH))
            .find(|node| node.node_name().as_deref() == Some("a"))
        else {
            continue;
        };
        let Some(href) = link.attr("href") else {
            continue;
        };

        let (Some(href), Some(src)) = (
            absolute(base.as_ref(), &href),
            absolute(base.as_ref(), &src),
        ) else {
            continue;
        };
        // Первая картинка ссылки и есть её миниатюра: дальше идут значки
        // вроде «комментарии» и «поделиться».
        out.entry(href).or_insert(src);
    }

    out
}

/// Снять сноски со статьи, отдав её html без их тел.
fn lift_notes(content_html: String) -> (String, Notes) {
    let article = Document::from(content_html.as_str());
    let notes = notes(&article);
    if notes.bodies.is_empty() {
        return (content_html, Notes::default());
    }

    // В той же форме, в какой пришло, — как и в `restore`.
    let page = article.select("#readability-page-1");
    let html = match page.nodes().first() {
        Some(node) => node.html().to_string(),
        None => article.select("body").inner_html().to_string(),
    };
    (html, notes)
}

/// Сноски к единому виду.
///
/// В вебе сноска — это ссылка на якорь внутри страницы, а её текст лежит
/// пунктом списка в конце: `[1](#fn:R)` у danluu, `[1](#footnote-1)`
/// у brandur, `[\[1\]](#cite_note-…)` у википедии, `[[1](#f1n)` у Грэма.
/// До читателя не доезжало ни то ни другое: markdown несёт только текст
/// ссылки, а id пункта теряется при конвертации. В окне сноска выходила
/// мёртвой ссылкой, в `less` — строкой мусора, и на статье о Rust таких
/// строк двести семьдесят семь.
///
/// Поэтому сноски снимаются здесь, по дереву, где ещё видно и ссылку,
/// и цель; дальше они живут сносками GFM, которые умеет и конвертер,
/// и окно.
///
/// Форма узкая, и каждое условие поймано на живой странице: текст ссылки —
/// только число (иначе в сноски уедет оглавление, у которого ссылки
/// такие же), цель — блок (обратная ссылка википедии ведёт на `<sup>`
/// посреди текста), цель — внутри статьи (ссылка в никуда сноской
/// не была).
fn notes(doc: &Document) -> Notes {
    // Тела ищем среди блоков с id: по ним и опознаётся сноска.
    let mut blocks: HashMap<String, NodeRef> = HashMap::new();
    for node in doc.select("[id]").nodes() {
        let Some(id) = node.attr("id") else { continue };
        if node
            .node_name()
            .is_some_and(|name| NOTE_TAGS.contains(&name.as_ref()))
        {
            blocks.entry(id.to_string()).or_insert(*node);
        }
    }
    if blocks.is_empty() {
        return Notes::default();
    }

    // Номера раздаём в порядке ссылок в тексте: читателю сноска встречается
    // там, а не в списке под статьёй.
    let mut numbers: HashMap<String, usize> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for link in doc.select("a[href]").nodes() {
        let Some(href) = link.attr("href") else {
            continue;
        };
        let Some(id) = href.strip_prefix('#') else {
            continue;
        };
        if !is_note_mark(&squeeze(&link.text())) {
            continue;
        }
        let Some(body) = blocks.get(id) else { continue };
        // Метка сноски стоит в тексте, а тело — в стороне. Ссылка,
        // лежащая внутри того блока, на который она же и показывает, —
        // это постоянная ссылка на абзац («дай ссылку на этот пункт»),
        // и таким набран весь «Ководство» и разметка примечаний bizibah.
        // Не отличив одно от другого, мы уносили в сноски саму статью.
        if inside(link, body) {
            continue;
        }
        let id = id.to_owned();
        if !numbers.contains_key(&id) {
            numbers.insert(id.clone(), order.len() + 1);
            order.push(id);
        }
    }
    if order.is_empty() {
        return Notes::default();
    }

    // Тело берём после того, как раздали номера: внутри сноски бывают
    // ссылки на другие сноски, и они тоже должны получить свой номер.
    let mut bodies = Vec::with_capacity(order.len());
    for id in &order {
        let body = blocks[id];
        // Обратная ссылка («↑», «1 2» у википедии, «[return]» у danluu)
        // ведёт назад в текст: в едином виде дорогу назад даёт окно,
        // и здесь она лишняя. Остальные ссылки внутрь страницы ведут туда,
        // куда markdown дойти не может, — у них снимаем адрес, но оставляем
        // текст. Снять вместе с текстом значит потерять прозу: у википедии
        // короткая ссылка на источник («Klabnik & Nichols 2023») набрана
        // именно так, и на одной статье их двести восемьдесят.
        let inside: Vec<NodeRef> = body
            .descendants_it()
            .filter(|node| node.node_name().as_deref() == Some("a"))
            .collect();
        for inner in inside {
            let Some(href) = inner.attr("href") else {
                continue;
            };
            if let Some(target) = href.strip_prefix('#')
                && !numbers.contains_key(target)
            {
                if is_backlink(&squeeze(&inner.text())) {
                    inner.remove_from_parent();
                } else {
                    inner.remove_attr("href");
                }
            }
        }
        bodies.push(body.inner_html().to_string());
    }

    // Тела из статьи убираем: они уезжают в свой блок, и остаться на месте
    // значило бы приехать к читателю дважды.
    for id in &order {
        blocks[id].remove_from_parent();
    }
    // Список, из которого всё вынули, — пустая строка перед хвостом.
    for list in doc.select("ol, ul, dl").nodes() {
        let holds_picture = list
            .descendants_it()
            .any(|node| node.node_name().as_deref() == Some("img"));
        if squeeze(&list.text()).is_empty() && !holds_picture {
            list.remove_from_parent();
        }
    }

    Notes { numbers, bodies }
}

/// Обратная ссылка сноски — та, что ведёт из неё назад в текст.
fn is_backlink(text: &str) -> bool {
    let text = text.trim_matches(|c: char| "[]() ".contains(c)).trim();
    text.is_empty()
        || text.chars().all(|c| "↑↩⇑^".contains(c))
        || text.chars().all(|c| c.is_ascii_digit())
        || matches!(
            text.to_lowercase().as_str(),
            "return" | "back" | "jump up" | "назад" | "вверх"
        )
}

/// Похож ли текст ссылки на номер сноски: «1», «\[1\]», «(1)».
fn is_note_mark(text: &str) -> bool {
    let digits = text.trim_matches(|c: char| !c.is_ascii_digit());
    !digits.is_empty()
        && digits.len() <= NOTE_DIGITS
        && digits.chars().all(|c| c.is_ascii_digit())
        // Кроме цифр и скобок в метке сноски ничего не бывает; «глава 2»
        // и «2 сентября» — это текст, а не метка.
        && text
            .chars()
            .all(|c| c.is_ascii_digit() || "[]()（）【】 \u{00a0}".contains(c))
}

/// Следующая страница, которую назвала сама страница (#35): многостраничная
/// статья, серия, глава книги на mdBook или Sphinx, вторая страница треда.
/// Признак по разметке, а не по сайту — `rel="next"`: сначала у ссылки
/// `<a>` (у неё есть подпись), потом у `<link>` в шапке. Подпись — текст
/// ссылки, без него её `title`, без него сам адрес. Ссылка на эту же
/// страницу и не-веб адреса — не следующая страница.
pub(crate) fn next_page(doc: &Document, url: &str) -> Option<Link> {
    let base = Url::parse(url).ok();
    let bare = |address: &str| {
        Url::parse(address).ok().map(|mut url| {
            url.set_fragment(None);
            url.to_string()
        })
    };
    let here = bare(url);
    for selector in ["a[rel][href]", "link[rel][href]"] {
        for node in doc.select(selector).nodes() {
            let rel = node.attr("rel").unwrap_or_default().to_ascii_lowercase();
            if !rel.split_ascii_whitespace().any(|token| token == "next") {
                continue;
            }
            let Some(address) = absolute(base.as_ref(), &node.attr("href").unwrap_or_default())
            else {
                continue;
            };
            if !address.starts_with("http://") && !address.starts_with("https://") {
                continue;
            }
            if bare(&address) == here {
                continue;
            }
            let words = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
            let text = if selector.starts_with('a') {
                words(&node.text())
            } else {
                String::new()
            };
            let title = [text, words(&node.attr("title").unwrap_or_default())]
                .into_iter()
                .find(|title| !title.is_empty())
                .unwrap_or_else(|| address.clone());
            return Some(Link { title, address });
        }
    }
    None
}

fn absolute(base: Option<&Url>, link: &str) -> Option<String> {
    let link = link.trim();
    if link.is_empty() || link.starts_with("data:") {
        return None;
    }
    match base {
        Some(base) => base.join(link).ok().map(String::from),
        None => Url::parse(link).ok().map(String::from),
    }
}

/// Стих: строки, размеченные отдельным элементом каждая, — тегом или классом,
/// не структурой абзацев (#21).
///
/// Многие русские электронные библиотеки сводят книгу из FictionBook (FB2)
/// в HTML и оставляют имена FB2 как есть: `<v>` — строка, `<stanza>`/`<poem>`
/// — строфа и стихотворение. Это не HTML-теги: парсер держит их как
/// неизвестные элементы, и без разбора строки слипаются в одну — перевод
/// строки между элементами для конвертера ничего не значит. Тот же смысл
/// несут классы `verse`/`stanza`/`poem`; их до извлечения переносит
/// в `data-verse` [`keep_verse_class`], потому что `class` Readability снимает.
///
/// Правило по форме, а не по хосту. Строфа становится абзацем с жёсткими
/// переносами внутри — `page.rs` узнаёт в нём стих уже по этому знаку,
/// тегов к тому времени нет. Строки без явной обёртки (ilibrary.ru: `<v>`
/// подряд под `<z>`, вперемешку с пустыми `<o>`/`<c>`) собираются по
/// соседству: подряд идущие строки — один абзац.
///
/// Работает над уже извлечённой статьёй, см. [`verse_html`].
fn verse(doc: &Document) {
    // Первым, пока обёртка стиха на месте: она и говорит, что переводы
    // строк внутри — строки, а не вёрстка исходника.
    newline_stanzas(doc);

    // Стихотворение — обёртка без своего смысла: развернуть на месте, чтобы
    // строфы и голые строки внутри достались следующим шагам соседями.
    for group in doc.select(&verse_selector("poem", "poem")).nodes() {
        if !is_verse_kind(group, "poem", "poem") {
            continue;
        }
        match group.first_child() {
            Some(first) => first.unwrap_node(),
            None => group.remove_from_parent(),
        }
    }

    // Явная строфа: её строки идут в абзац с жёсткими переносами, и сам
    // узел становится этим абзацем.
    for stanza in doc.select(&verse_selector("stanza", "stanza")).nodes() {
        if !is_verse_kind(stanza, "stanza", "stanza") {
            continue;
        }
        join_verse(stanza);
        stanza.remove_attr(VERSE_ATTR);
        stanza.rename("p");
    }

    // Строки без обёртки: подряд идущие — один абзац. Строфы выше свои
    // строки уже забрали, здесь остаются ничем не сгруппированные.
    for run in verse_runs(doc) {
        join_run(&run);
    }
}

/// Стих, у которого строки — переводы строк в самом тексте, а показывает
/// их CSS (`white-space: pre-line` у rupoem.ru): без CSS он сливался в один
/// абзац. Верим переводам строк только внутри стиха, названного тегом или
/// классом ([`keep_verse_class`]), и только в блоке без своих блоков
/// и `<br>`: в обычной разметке перевод строки — просто пробел исходника.
/// Пустая строка делит строфы.
fn newline_stanzas(doc: &Document) {
    let groups = format!(
        "{}, {}, {}",
        verse_selector("poem", "poem"),
        verse_selector("stanza", "stanza"),
        verse_selector("v", "verse")
    );
    let mut blocks: Vec<NodeRef> = Vec::new();
    for group in doc.select(&groups).nodes() {
        for node in std::iter::once(*group).chain(group.descendants()) {
            if node.is("p, div, poem, stanza")
                && !blocks.iter().any(|seen| seen.id == node.id)
                && lines_by_newline(&node)
            {
                blocks.push(node);
            }
        }
    }
    for block in blocks {
        let mut stanzas: Vec<Vec<String>> = vec![Vec::new()];
        let mut line = String::new();
        let end_line = |line: &mut String, stanzas: &mut Vec<Vec<String>>| {
            let text = std::mem::take(line);
            match (text.trim(), stanzas.last_mut()) {
                ("", Some(stanza)) if !stanza.is_empty() => stanzas.push(Vec::new()),
                ("", _) => {}
                (text, Some(stanza)) => stanza.push(text.to_owned()),
                (_, None) => {}
            }
        };
        for child in block.children() {
            let html = child.html().to_string();
            if !child.is_text() {
                line.push_str(&html);
                continue;
            }
            let mut parts = html.split('\n');
            if let Some(first) = parts.next() {
                line.push_str(first);
            }
            for part in parts {
                end_line(&mut line, &mut stanzas);
                line.push_str(part);
            }
        }
        end_line(&mut line, &mut stanzas);
        let html: String = stanzas
            .iter()
            .filter(|stanza| !stanza.is_empty())
            .map(|stanza| format!("<p>{}</p>", stanza.join("<br>")))
            .collect();
        if block.is("p") {
            block.replace_with_html(html);
        } else {
            block.set_html(html);
        }
    }
}

/// В блоке не меньше двух строк, разделённых переводом строки в тексте,
/// и ничего, что делит строки само: блоков и `<br>`.
fn lines_by_newline(node: &NodeRef) -> bool {
    if node
        .children()
        .iter()
        .any(|child| child.is("br") || child.is(BLOCKS))
    {
        return false;
    }
    let mut text = String::new();
    for child in node.children() {
        if child.is_text() {
            text.push_str(&child.text());
        } else {
            // Внутри строки перевод — не конец строки.
            text.push_str(&squeeze(&child.text()));
        }
    }
    text.lines().filter(|line| !line.trim().is_empty()).count() >= 2
}

/// [`verse`] над уже извлечённым HTML статьи.
///
/// Именно после Readability, а не до: готовые `<p>` до извлечения —
/// чужой счёт. Рядом с неизвестными `<v>`/`<z>`, которые почти ничего
/// не весят, свежие абзацы перетягивали кандидата на себя, и на
/// ilibrary.ru целиком пропадало «Предисловие» перед стихом, лежащее
/// в соседнем узле дерева.
fn verse_html(content: &str) -> String {
    let article = Document::from(content.to_owned());
    if article.select(&verse_selector("v", "verse")).is_empty()
        && article
            .select(&verse_selector("stanza", "stanza"))
            .is_empty()
        && article.select(&verse_selector("poem", "poem")).is_empty()
    {
        return content.to_owned();
    }
    verse(&article);
    match article.select("#readability-page-1").nodes().first() {
        Some(node) => node.html().to_string(),
        None => article.select("body").inner_html().to_string(),
    }
}

/// Селектор стиха одного рода: имя FictionBook либо метка [`keep_verse_class`].
fn verse_selector(name: &str, class: &str) -> String {
    format!("{name}, [{VERSE_ATTR}=\"{class}\"]")
}

/// Узел — стих этого рода: по имени FictionBook (html5ever приводит имена
/// к нижнему регистру) либо по метке класса.
fn is_verse_kind(node: &NodeRef, name: &str, class: &str) -> bool {
    node.node_name().is_some_and(|tag| tag.as_ref() == name)
        || node
            .attr(VERSE_ATTR)
            .is_some_and(|value| value.as_ref() == class)
}

/// Строка стиха: `<v>` либо класс `verse`.
fn is_verse_line(node: &NodeRef) -> bool {
    is_verse_kind(node, "v", "verse")
}

/// Класс несёт слово `word` целиком, а не как часть другого имени:
/// `class="poem intro"` подходит под `poem`, `class="poem-outer"` — нет.
fn has_word_class(node: &NodeRef, word: &str) -> bool {
    node.class().is_some_and(|class| {
        class
            .split_whitespace()
            .any(|c| c.eq_ignore_ascii_case(word))
    })
}

/// Узел ничего не несёт сам по себе: пустой текст, комментарий или
/// элемент без текста (`<o>`/`<c>` у ilibrary.ru). Между строками стиха
/// такие узлы выбрасываются вместе со строками. Картинка текста не несёт,
/// но значима — её не трогаем.
fn is_insignificant(node: &NodeRef) -> bool {
    if node.is_comment() {
        return true;
    }
    if node.is_text() {
        return node.text().trim().is_empty();
    }
    node.is_element()
        && !is_verse_line(node)
        && squeeze(&node.text()).is_empty()
        && !node.is("img, picture, svg, video, iframe, object")
        && !node
            .descendants()
            .iter()
            .any(|inner| inner.is("img, picture, svg"))
}

/// Склеить прямых детей строфы в её собственный HTML: строки — их
/// содержимым (с вложенной разметкой вроде `<i>он</i>`), жёстким переносом
/// между ними; незначимое выбрасывается; что-то третье (проза внутри
/// строфы) остаётся как есть, своей строкой.
fn join_verse(container: &NodeRef) {
    let mut lines: Vec<String> = Vec::new();
    for child in container.children() {
        if is_verse_line(&child) {
            lines.push(line_html(&child));
        } else if !is_insignificant(&child) {
            lines.push(child.html().to_string());
        }
    }
    container.set_html(lines.join("<br>"));
}

/// Ряды подряд идущих строк без обёртки строфы: между строками ряда лежат
/// только незначимые узлы. Что-то весомое между ними — проза, картинка —
/// разводит ряды.
fn verse_runs(doc: &Document) -> Vec<Vec<NodeRef<'_>>> {
    let mut runs: Vec<Vec<NodeRef>> = Vec::new();
    for line in doc
        .select(&verse_selector("v", "verse"))
        .nodes()
        .iter()
        .copied()
    {
        match runs.last_mut() {
            Some(run)
                if !line.has_attr(STANZA_ATTR)
                    && run
                        .last()
                        .is_some_and(|previous| directly_follows(previous, &line)) =>
            {
                run.push(line)
            }
            _ => runs.push(vec![line]),
        }
    }
    runs
}

/// Строка стиха без `<br>` в конце: перенос между строками ставит сборка,
/// а свой у строки (Poetry Foundation: `строка<br>` в каждом `<div>`) дал бы
/// пустую строку посреди строфы.
fn line_html(line: &NodeRef) -> String {
    let mut html = line.inner_html().to_string();
    loop {
        let trimmed = html.trim_end();
        let Some(rest) = ["<br>", "<br/>", "<br />"]
            .iter()
            .find_map(|br| trimmed.strip_suffix(br))
        else {
            break;
        };
        html = rest.to_owned();
    }
    html.trim().to_owned()
}

/// `next` идёт сразу за `prev` у того же родителя, и между ними только
/// незначимые узлы.
fn directly_follows(prev: &NodeRef, next: &NodeRef) -> bool {
    let mut cursor = prev.next_sibling();
    while let Some(node) = cursor {
        if node.id == next.id {
            return true;
        }
        if !is_insignificant(&node) {
            return false;
        }
        cursor = node.next_sibling();
    }
    false
}

/// Собрать ряд строк в один абзац на месте первой строки: содержимое —
/// строки через жёсткий перенос. Остальные строки ряда и всё незначимое
/// между ними и по краям ряда (`<o>`, `<c>`) уходят из дерева. Если ряд
/// уже стоит внутри абзаца (Readability превращает `<div>` из одних
/// строк в `<p>`), вложенного абзаца не заводим — строка становится `<span>`.
fn join_run(run: &[NodeRef]) {
    let Some((first, rest)) = run.split_first() else {
        return;
    };
    let last = rest.last().copied().unwrap_or(*first);
    let lines: Vec<String> = run.iter().map(line_html).collect();

    let mut after = first.next_sibling();
    if first.id != last.id {
        while let Some(current) = after {
            after = current.next_sibling();
            let reached_last = current.id == last.id;
            current.remove_from_parent();
            if reached_last {
                break;
            }
        }
    }
    while let Some(current) = after.filter(is_insignificant) {
        after = current.next_sibling();
        current.remove_from_parent();
    }
    let mut before = first.prev_sibling();
    while let Some(current) = before.filter(is_insignificant) {
        before = current.prev_sibling();
        current.remove_from_parent();
    }

    let inside_p = first
        .parent()
        .and_then(|parent| parent.node_name())
        .is_some_and(|name| name.as_ref() == "p");
    first.set_html(lines.join("<br>"));
    first.remove_attr(VERSE_ATTR);
    first.remove_attr(STANZA_ATTR);
    first.rename(if inside_p { "span" } else { "p" });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Абзац настоящей длины: извлечению нужен текст, иначе оно ничего
    /// не выбирает.
    const TEXT: &str = "Кеннет Эрроу доказал теорему о невозможности коллективного \
        выбора, и это перевернуло теорию общественного благосостояния. \
        Ниже разбирается, что именно утверждает теорема и почему её \
        следствия так неудобны для любой процедуры голосования.";

    /// Статья с картинкой, у которой рядом со `src` лежит посторонний
    /// атрибут с похожим на картинку значением.
    fn page(img: &str) -> String {
        let text = TEXT;
        format!(
            "<html><body><article><h1>Эрроу</h1><p>{img}</p><p>{text}</p><p>{text}</p><p>{text}</p></article></body></html>"
        )
    }

    /// Заглушка yapishu.net (#23) байт в байт: кука и перезагрузка.
    const GATE: &str = "<!doctype html>\n<html>\n<head>\n\
        <meta name=\"robots\" content=\"noindex,nofollow\">\n</head>\n<body>\n<script>\n\
        document.cookie = \"hc=1; path=/; max-age=3600\";\nlocation.replace(location.href);\n\
        </script>\n<noscript>\n<meta http-equiv=\"refresh\" content=\"2\">\n</noscript>\n</body>\n</html>\n";

    /// Страница с тем, что ей надо сказать о следующей: `head` — в шапку,
    /// `nav` — после статьи.
    fn series(head: &str, nav: &str) -> String {
        let text = TEXT;
        format!(
            "<html><head>{head}</head><body><article><h1>Часть первая</h1><p>{text}</p><p>{text}</p><p>{text}</p></article>{nav}</body></html>"
        )
    }

    #[test]
    fn the_page_names_its_next_page() {
        let url = "https://e.com/series/1/";
        // Ссылка в тексте или меню — с её подписью; слова сводятся в строку.
        let page = series(
            "",
            r#"<nav><a href="/series/2/" rel="next">Дальше:
            часть вторая →</a></nav>"#,
        );
        let next = extract(&page, url).unwrap().next.unwrap();
        assert_eq!(next.address, "https://e.com/series/2/");
        assert_eq!(next.title, "Дальше: часть вторая →");
        // Значок без текста (mdBook) — подпись из `title`.
        let page = series(
            "",
            r#"<a rel="next prefetch" href="ch02.html" title="Next chapter"><i class="fa"></i></a>"#,
        );
        let next = extract(&page, url).unwrap().next.unwrap();
        assert_eq!(
            (next.address.as_str(), next.title.as_str()),
            ("https://e.com/series/1/ch02.html", "Next chapter")
        );
        // Только `<link>` в шапке — подписью сам адрес.
        let page = series(r#"<link rel="next" href="https://e.com/series/2/">"#, "");
        let next = extract(&page, url).unwrap().next.unwrap();
        assert_eq!(next.title, "https://e.com/series/2/");
    }

    #[test]
    fn site_navigation_inside_the_container_leaves_the_text() {
        // Как у темы GitHub Pages: ни `<article>`, ни `<main>` — один
        // контейнер, и меню сайта лежит в нём рядом со статьёй (#33).
        let text = TEXT;
        let page = format!(
            r##"<html><body><div class="container markdown-body">
            <h1><a href="https://e.com/">The Site Title</a></h1>
            <input type="checkbox" id="series-nav" class="toggle">
            <label for="series-nav" class="button">☰</label>
            <nav class="panel"><h2>Серия</h2><ul>
              <li><a href="/ru/"><span>I</span><span>Первая часть</span></a></li>
              <li><a href="/ru/2/"><span>II</span><span>Вторая часть</span></a></li>
            </ul><label for="series-nav">✕ Закрыть</label></nav>
            <nav id="top"><span>НЕДЕЛЯ: <strong>I</strong>—<a href="/ru/2/">II</a></span></nav>
            <h1 id="first">Первая часть</h1>
            <p>{text}</p><p>{text}</p><p>{text}</p>
            <nav><a href="#top">↑ Наверх</a> · <a href="/ru/2/" rel="next">Дальше: вторая часть</a></nav>
            </div></body></html>"##
        );
        let article = extract(&page, "https://e.com/ru/").unwrap();
        let html = &article.content_html;
        for gone in [
            "☰",
            "Закрыть",
            "НЕДЕЛЯ",
            "Наверх",
            "The Site Title",
            "IПервая",
        ] {
            assert!(!html.contains(gone), "{gone} в тексте:\n{html}");
        }
        assert!(html.contains("Кеннет Эрроу"));
        // Полка и «дальше» своё уже взяли.
        assert!(
            article
                .site
                .iter()
                .any(|link| link.address == "https://e.com/ru/2/")
        );
        assert_eq!(article.next.unwrap().address, "https://e.com/ru/2/");
    }

    #[test]
    fn a_heading_that_links_home_stays_when_it_is_the_only_one() {
        let text = TEXT;
        let page = format!(
            r#"<html><body><article><h1><a href="/">Единственный заголовок</a></h1><p>{text}</p><p>{text}</p></article></body></html>"#
        );
        let article = extract(&page, "https://e.com/post").unwrap();
        assert!(
            article.content_html.contains("Единственный заголовок"),
            "{}",
            article.content_html
        );
    }

    /// Короткая страница в `<main>` и подвал с абзацем длиннее её (#64).
    fn short_main(main: &str) -> String {
        format!(
            r#"<html><head><title>OpenKacper</title></head><body>
            <header><h1>OpenKacper</h1></header><nav><a href="/">homepage</a></nav>
            {main}
            <footer>Created at <time>2026-11-09</time><p>Made by <a rel="author" href="mailto:a@b.c">OpenKacper</a>
            © 2026 <a href="/LICENSE">CC BY-SA 4.0</a>, all of it, with thanks to everyone.</p></footer>
            </body></html>"#
        )
    }

    #[test]
    fn a_footer_does_not_stand_in_for_a_short_main() {
        let page = short_main("<main><h2>Introduction</h2><p>Welcome there!</p></main>");
        let article = extract(&page, "https://openkacper.codeberg.page/").unwrap();
        let html = &article.content_html;
        assert!(html.contains("Welcome there!"), "{html}");
        assert!(html.contains("Introduction"), "{html}");
        assert!(!html.contains("Made by"), "{html}");
        // Автор с именем самой страницы второй строкой не повторяется.
        assert_eq!(article.byline, None);
    }

    #[test]
    fn a_main_with_nothing_of_its_own_leaves_the_choice_alone() {
        // `<main>` пуст (его наполняет скрипт) — подвал хотя бы не хуже пустоты.
        let page = short_main("<main><script>render()</script></main>");
        let html = extract(&page, "https://e.com/").unwrap().content_html;
        assert!(html.contains("Made by"), "{html}");
    }

    #[test]
    fn an_article_s_own_footer_is_not_chrome() {
        // Readability взяла `<article>` с его подвалом — это статья, не обвязка.
        let text = TEXT;
        let page = format!(
            r#"<html><body><main><p>Короткое вступление.</p></main>
            <article><h1>Статья</h1><p>{text}</p><footer><p>{text}</p></footer></article></body></html>"#
        );
        let html = extract(&page, "https://e.com/a").unwrap().content_html;
        assert!(html.contains("Кеннет Эрроу"), "{html}");
    }

    #[test]
    fn a_sidenote_label_with_words_is_the_author_s_text() {
        // Сноска на полях на CSS (without.boats): подпись к флажку — слова
        // автора, а не кнопка.
        let text = TEXT;
        let page = format!(
            r#"<html><body><article><h1>Заметка</h1><p>{text} <span class="sidenote"><label class="sidenote-label" for="1">Подпись к сноске на полях</label><input class="sidenote-checkbox" type="checkbox" id="1"><span class="sidenote-content">Сама сноска.</span></span></p><p>{text}</p></article></body></html>"#
        );
        let html = extract(&page, "https://e.com/note").unwrap().content_html;
        assert!(html.contains("Подпись к сноске на полях"), "{html}");
    }

    #[test]
    fn a_label_inside_a_form_is_not_a_menu_toggle() {
        let text = TEXT;
        let page = format!(
            r#"<html><body><article><h1>Опрос</h1><p>{text}</p><form><input type="checkbox" id="agree"><label for="agree">Согласен с условиями опроса</label></form><p>{text}</p></article></body></html>"#
        );
        assert!(
            extract(&page, "https://e.com/poll")
                .unwrap()
                .content_html
                .contains("Согласен")
        );
    }

    #[test]
    fn a_link_to_itself_or_off_the_web_is_not_a_next_page() {
        let url = "https://e.com/series/1/";
        let page = series(
            "",
            r##"<a rel="next" href="#comments">к обсуждению</a><a rel="next" href="mailto:a@e.com">почта</a>"##,
        );
        assert_eq!(extract(&page, url).unwrap().next, None);
        assert_eq!(extract(&series("", ""), url).unwrap().next, None);
    }

    #[test]
    fn a_script_that_reloads_the_page_is_a_gate_not_an_empty_page() {
        let url = "https://yapishu.net/book/274446";
        assert!(matches!(extract(GATE, url), Err(Error::ScriptGate)));
        // Пустая страница без такого скрипта — по-прежнему пустая.
        let blank =
            "<html><body><div id=\"root\"></div><script src=\"/app.js\"></script></body></html>";
        assert!(matches!(extract(blank, url), Err(Error::EmptyExtraction)));
        // Страница с текстом, у которой скрипт только поминает адрес, — тоже
        // не заслон: виноват не он.
        let words = "<p>Здесь много слов, но ни одной статьи. </p>".repeat(12);
        let busy = format!(
            "<html><body><nav>{words}</nav><script>var here = location.href;</script></body></html>"
        );
        assert!(!matches!(empty(&busy), Error::ScriptGate));
    }

    /// Заслон reddit на месте треда (декабрь 2026), 200: скрипт решает задачку
    /// и отправляет спрятанную форму. Сокращён: значок SVG и стили сняты.
    const REDDIT: &str = "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"UTF-8\" />\
        <title>Reddit</title><script nonce=\"b8\">\
        document.addEventListener(\"DOMContentLoaded\",async function(){var e=document.forms[0],\
        n=(e.onsubmit=function(t){return!0},await(async e=>e+e)(\"bf27\"));\
        e.elements.namedItem(\"solution\").value=n,e.requestSubmit()},{once:!0});</script>\
        </head><body><main><div class='logo'><svg viewBox=\"0 0 216 216\"></svg></div></main>\
        <form hidden method=\"GET\" action=\"/r/linuxquestions/comments/iatxbx/\">\
        <input type=\"hidden\" name=\"solution\" /></form></body></html>";

    #[test]
    fn a_script_that_submits_a_form_is_a_gate() {
        let url = "https://www.reddit.com/r/linuxquestions/comments/iatxbx/";
        assert!(matches!(extract(REDDIT, url), Err(Error::ScriptGate)));
    }

    /// Заслон Cloudflare с garnstudio.com (#51), 403, без длинных токенов.
    const CLOUDFLARE: &str = "<!DOCTYPE html><html lang=\"en-US\"><head><title>Just a moment...</title>\
        <meta http-equiv=\"refresh\" content=\"360\"></head><body>\
        <div class=\"main-wrapper\" role=\"main\"><div class=\"main-content\"><noscript>\
        <div class=\"h2\"><span id=\"challenge-error-text\">Enable JavaScript and cookies to continue</span>\
        </div></noscript></div></div><script>(function(){window._cf_chl_opt = {cType: 'managed'};\
        var a = document.createElement('script');a.src = '/cdn-cgi/challenge-platform/h/g/orchestrate/chl_page/v1';\
        window._cf_chl_opt.cOgUHash = location.hash === '' && location.href.indexOf('#') !== -1 ? '#' : location.hash;\
        document.getElementsByTagName('head')[0].appendChild(a);}());</script></body></html>";

    /// Заслон Qrator с rbc.ru (#49, #51), 401, байт в байт.
    const QRATOR: &str = "<!DOCTYPE html>\n<html><head>\n\
        <meta http-equiv=\"Content-Type\" content=\"text/html; charset=utf-8\"/>\n\
        <link rel=\"icon\" href=\"data:,\"/>\n<meta name=\"referrer\" content=\"no-referrer\" />\n\
        <script src=\"/__qrator/ldr_v2e_v0986.js?t=1793535021.826\" charset=\"utf-8\"></script>\n\
        </head><body></body>\n</html>\n";

    #[test]
    fn a_refusal_that_wants_a_script_is_a_gate() {
        assert!(script_gate(CLOUDFLARE, true));
        assert!(script_gate(CLOUDFLARE, false));
        assert!(script_gate(QRATOR, true));
        // Без отказа внешний скрипт на пустой странице — приложение, а не заслон.
        assert!(!script_gate(QRATOR, false));
        // Отказ с текстом — настоящий отказ, хоть скрипты на нём и есть.
        let words = "<p>You need to sign in to read this. </p>".repeat(12);
        let closed = format!("<html><body>{words}<script src=\"/app.js\"></script></body></html>");
        assert!(!script_gate(&closed, true));
        // И отказ без скриптов вовсе.
        assert!(!script_gate(
            "<html><body><h1>403 Forbidden</h1></body></html>",
            true
        ));
    }

    /// taz: заглушка в 14 точек, настоящий адрес — в `<noscript>` перед ней.
    #[test]
    fn a_placeholder_takes_the_address_of_its_noscript_twin() {
        let text = TEXT;
        let page = format!(
            "<html><body><article><h1>T</h1><p>{text}</p><figure><picture>\
             <source srcset=\"https://e.com/665/a.webp\">\
             <noscript><img src=\" https://e.com/665/a.webp\" alt=\"a\"></noscript>\
             <img src=\"https://e.com/14/a.webp\" alt=\"a\"></picture></figure>\
             <p>{text}</p><p>{text}</p></article></body></html>"
        );
        let html = extract(&page, "https://e.com/x").unwrap().content_html;
        assert!(html.contains("665/a.webp"), "{html}");
        assert!(!html.contains("14/a.webp"), "{html}");
    }

    #[test]
    fn a_byline_with_no_name_in_it_is_no_byline() {
        assert!(!names_someone(" by "));
        assert!(!names_someone("By"));
        assert!(!names_someone("Contributors to Wikimedia projects"));
        assert!(names_someone("by Joel Spolsky"));
        assert!(names_someone("dpa"));
    }

    #[test]
    fn a_byline_keeps_the_name_apart_from_the_date() {
        let text = TEXT;
        let page = format!(
            "<html><body><article>\
             <span class=\"tm-user-info author\">\
             <a href=\"/users/RationalAnswer/\">RationalAnswer</a><!----><!--[-->\
             <span class=\"datetime-published\"><time>8 сен в 13:42</time></span>\
             </span>\
             <h1>Эрроу</h1><p>{text}</p><p>{text}</p><p>{text}</p></article></body></html>"
        );
        let article = extract(&page, "https://example.org/a").unwrap();
        assert_eq!(
            article.byline.as_deref(),
            Some("RationalAnswer 8 сен в 13:42")
        );
    }

    #[test]
    fn what_the_page_hides_from_print_is_not_text() {
        let text = TEXT;
        let page = format!(
            "<html><body><article>\
             <div id=\"siteSub\" class=\"noprint\">Материал из Википедии — свободной энциклопедии</div>\
             <p>{text}</p><p>{text} <a class=\"noprint\" href=\"/wikidata\">[вд]</a></p><p>{text}</p>\
             </article></body></html>"
        );
        let article = extract(&page, "https://example.org/a").unwrap();
        assert!(!article.content_html.contains("Материал из Википедии"));
        assert!(!article.content_html.contains("[вд]"));
        assert!(article.content_html.contains("Кеннет Эрроу"));
    }

    #[test]
    fn a_lazy_hint_does_not_replace_a_working_address() {
        let img = r#"<img loading="lazy" src="https://upload.example.org/commons/portrait.jpg" resource="https://example.org/wiki/File:Portrait.jpg">"#;
        let article = extract(&page(img), "https://example.org/wiki/Arrow").unwrap();
        assert!(
            article
                .content_html
                .contains(r#"src="https://upload.example.org/commons/portrait.jpg""#)
        );
        assert!(
            !article
                .content_html
                .contains(r#"src="https://example.org/wiki/File:Portrait.jpg""#)
        );
    }

    /// Ингредиенты-ссылки (#69, gastronom.ru): каждый в своём блоке, и весь
    /// текст блока — ссылка на страницу продукта. Остаются все, текстом.
    #[test]
    fn recipe_ingredients_stay_when_they_are_links() {
        let item = |name: &str, link: bool| {
            if link {
                format!(
                    r#"<div itemprop="recipeIngredient"><a href="/product/{}" target="_blank">{name}</a></div>"#,
                    name.len()
                )
            } else {
                format!(r#"<div itemprop="recipeIngredient"><span>{name}</span></div>"#)
            }
        };
        let ingredients: String = [
            ("дрожжи свежие 25 г", false),
            ("сахар 4 ст. л.", true),
            ("тёплая вода 6 ст. л.", true),
            ("яйца куриные 4 шт.", true),
            ("мука 600 г", true),
            ("масло сливочное 200 г", true),
            ("шоколадная крошка 200 г", false),
        ]
        .iter()
        .map(|(name, link)| item(name, *link))
        .chain([
            // Ссылка — только название (povarenok.ru): остаётся ссылкой.
            r#"<div itemprop="recipeIngredient"><a href="/ingredient/1125/">молоко</a> (цельное) — 250 мл</div>"#.to_owned(),
        ])
        .collect();
        let page = format!(
            "<html><body><article itemscope itemtype=\"https://schema.org/Recipe\">\
             <h1>Бриошь с шоколадом</h1><p>{TEXT}</p>\
             <div><div><span>Ингредиенты на 6 порций</span></div>\
             <div>{ingredients}</div></div>\
             <p>{TEXT}</p><p>{TEXT}</p></article></body></html>"
        );
        let article = extract(&page, "https://www.example.ru/recipe/50036/briosh").unwrap();
        for name in [
            "дрожжи свежие",
            "сахар 4",
            "тёплая вода",
            "яйца куриные",
            "мука 600",
            "масло сливочное",
            "шоколадная крошка",
        ] {
            assert!(
                article.content_html.contains(name),
                "{name}: {}",
                article.content_html
            );
        }
        assert!(!article.content_html.contains("/product/"));
        assert!(
            article.content_html.contains("/ingredient/1125/"),
            "{}",
            article.content_html
        );
    }

    /// Строки FB2 без обёртки строфы (ilibrary.ru): `<v>` подряд под `<z>`,
    /// вперемешку с пустыми `<o>`/`<c>` — те сайт ставит сам, и в тексте
    /// от них ничего не остаётся.
    #[test]
    fn bare_verse_lines_break_without_a_stanza_wrapper() {
        let page = format!(
            "<html><body><article><h1>Медный всадник</h1>\
             <p>{TEXT}</p>\
             <z><o></o><v>На берегу пустынных волн</v><c></c>\n\
             <v>Стоял <i>он</i>, дум великих полн,</v><c></c>\n\
             <v>И вдаль глядел. Пред ним широко</v><c></c></z>\
             </article></body></html>"
        );
        let article = extract(&page, "https://example.org/a").unwrap();
        assert!(
            article
                .content_html
                .contains("На берегу пустынных волн<br>Стоял <i>он</i>, дум великих полн,<br>И вдаль глядел. Пред ним широко"),
            "{}",
            article.content_html
        );
        // Ни `<v>`, ни его обвязка (`<z>`, `<o>`, `<c>`) наружу не идут.
        assert!(!article.content_html.contains("<v>"));
        assert!(!article.content_html.contains("<o>"));
        assert!(!article.content_html.contains("<c>"));
    }

    /// `<stanza>`/`<poem>` — явная разметка FictionBook: строфы становятся
    /// разными абзацами, чтобы между ними в markdown вышла пустая строка.
    #[test]
    fn explicit_stanzas_become_separate_paragraphs() {
        let page = format!(
            "<html><body><article><h1>Стихи</h1>\
             <p>{TEXT}</p>\
             <poem>\
             <stanza><v>Первая строка первой строфы</v><v>Вторая строка первой строфы</v></stanza>\
             <stanza><v>Первая строка второй строфы</v><v>Вторая строка второй строфы</v></stanza>\
             </poem>\
             </article></body></html>"
        );
        let article = extract(&page, "https://example.org/a").unwrap();
        assert!(
            article
                .content_html
                .contains("<p>Первая строка первой строфы<br>Вторая строка первой строфы</p>"),
            "{}",
            article.content_html
        );
        assert!(
            article
                .content_html
                .contains("<p>Первая строка второй строфы<br>Вторая строка второй строфы</p>"),
            "{}",
            article.content_html
        );
        assert!(!article.content_html.contains("<poem"));
        assert!(!article.content_html.contains("<stanza"));
    }

    /// Признак по форме годится и на классы, не только на имена тегов
    /// FictionBook — так верстает Wikisource (`<div class="poem">`
    /// с построчной разметкой `class="verse"`).
    #[test]
    fn verse_by_class_name_works_the_same_way() {
        let page = format!(
            "<html><body><article><h1>Стихи</h1>\
             <p>{TEXT}</p>\
             <div class=\"poem\">\
             <div class=\"stanza\">\
             <span class=\"verse\">Первая строка</span>\
             <span class=\"verse\">Вторая строка</span>\
             </div>\
             </div>\
             </article></body></html>"
        );
        let article = extract(&page, "https://example.org/a").unwrap();
        assert!(
            article
                .content_html
                .contains("Первая строка<br>Вторая строка"),
            "{}",
            article.content_html
        );
    }

    /// Строка на `<div>` с висячим отступом, пустой такой же между строфами
    /// (Poetry Foundation).
    #[test]
    fn verse_set_with_a_hanging_indent_keeps_its_lines_and_stanzas() {
        let line = |text: &str| {
            format!("<div style=\"text-indent: -1em; padding-left: 1em;\">\n {text}<br></div>")
        };
        let poem: String = [
            "Two roads diverged in a yellow wood,",
            "And sorry I could not travel both",
            "",
            "Then took the other, as just as fair,",
            "And having perhaps the better claim,",
        ]
        .iter()
        .map(|text| line(text))
        .collect();
        let page = format!(
            "<html><body><article><h1>The Road</h1><p>{TEXT}</p><div class=\"rich\">{poem}</div>\
             </article></body></html>"
        );
        let html = extract(&page, "https://example.org/poem")
            .unwrap()
            .content_html;
        assert!(
            html.contains(
                "Two roads diverged in a yellow wood,<br>And sorry I could not travel both</p>"
            ),
            "{html}"
        );
        assert!(
            html.contains("<p>Then took the other, as just as fair,<br>And having"),
            "{html}"
        );
    }

    #[test]
    fn a_hanging_indent_on_long_lines_is_a_bibliography_not_verse() {
        let entry = |n: usize| {
            format!(
                "<div style=\"text-indent:-2em;padding-left:2em\">Author {n}. A rather long title \
                 of a book that runs well past a line of verse. Publisher, 2001.</div>"
            )
        };
        let list: String = (0..5).map(entry).collect();
        let page = format!(
            "<html><body><article><h1>Sources</h1><p>{TEXT}</p><div>{list}</div></article></body></html>"
        );
        let html = extract(&page, "https://example.org/refs")
            .unwrap()
            .content_html;
        assert!(!html.contains("2001.<br>"), "{html}");
    }

    /// Строки — переводы строк в тексте, показывает их CSS (rupoem.ru).
    #[test]
    fn verse_broken_by_newlines_inside_a_poem_class_keeps_its_lines() {
        let page = format!(
            "<html><body><article><h1>Стихи</h1><p>{TEXT}</p>\
             <div class=\"Poem\"><div class=\"poem-text\">Я помню чудное мгновенье:\n\
             Передо мной явилась ты,\n\nКак мимолетное виденье,\n\
             Как гений <i>чистой</i> красоты.</div></div></article></body></html>"
        );
        let html = extract(&page, "https://example.org/a")
            .unwrap()
            .content_html;
        assert!(
            html.contains("<p>Я помню чудное мгновенье:<br>Передо мной явилась ты,</p>"),
            "{html}"
        );
        assert!(
            html.contains("<p>Как мимолетное виденье,<br>Как гений <i>чистой</i> красоты.</p>"),
            "{html}"
        );
    }

    #[test]
    fn newlines_outside_verse_are_only_spaces() {
        let page = format!(
            "<html><body><article><h1>Проза</h1><p>{TEXT}</p>\
             <div class=\"text\">Первая строка\nвторая строка\nтретья</div></article></body></html>"
        );
        let html = extract(&page, "https://example.org/a")
            .unwrap()
            .content_html;
        assert!(!html.contains("строка<br>"), "{html}");
    }

    /// Номер строки Wikisource и `<link>` TemplateStyles посреди строфы.
    #[test]
    fn a_wikisource_stanza_keeps_its_lines_without_line_numbers() {
        let page = format!(
            "<html><head><meta name=\"generator\" content=\"MediaWiki 1.45\"></head><body>\
             <article><h1>Парус</h1><p>{TEXT}</p><div class=\"poem\">\
             <p>Увы! он счастия не ищет,<br />\nИ не от счастия бежит!<br />\n<br />\n\
             Под ним струя светлей лазури,<br />\n\
             <link rel=\"mw-deduplicated-inline-style\" href=\"mw-data:x\" />\
             <span class=\"linenumright\" id=\"10\">10</span> Над ним луч солнца золотой...<br />\n\
             А он, мятежный, просит бури,</p></div></article></body></html>"
        );
        let html = extract(&page, "https://ru.wikisource.org/wiki/x")
            .unwrap()
            .content_html;
        assert!(!html.contains(">10<"), "{html}");
        assert!(!html.contains("лазури,</p>"), "{html}");
        assert!(html.contains("Над ним луч солнца золотой...<br>"), "{html}");
    }

    /// Регрессия: строфа, ставшая полноценным абзацем, не должна перетягивать
    /// на себя выбор Readability и ронять соседнюю прозу — эпиграф перед
    /// стихотворением остаётся на месте (ilibrary.ru, «Предисловие» перед
    /// «Медным всадником», см. #21).
    #[test]
    fn verse_does_not_starve_a_sibling_paragraph_of_the_readability_pick() {
        let long_poem: String = (0..40)
            .map(|n| format!("<v>Строка стихотворения номер {n} среди прочих</v>"))
            .collect();
        let page = format!(
            "<html><body>\
             <article>\
             <h2>Предисловие</h2>\
             <p>{TEXT}</p>\
             <div id=\"pmt1\"><h2>Вступление</h2><z>{long_poem}</z></div>\
             </article>\
             </body></html>"
        );
        let article = extract(&page, "https://example.org/a").unwrap();
        assert!(
            article.content_html.contains("Кеннет Эрроу"),
            "эпиграф выпал: {}",
            article.content_html
        );
        assert!(
            article
                .content_html
                .contains("Строка стихотворения номер 0")
        );
    }

    /// Проза, выпавшая внутри статьи, возвращается на своё место;
    /// обвязка за её границами и короткая врезка — нет.
    #[test]
    fn lost_prose_comes_back_and_boilerplate_does_not() {
        let long = "слово ".repeat(50);
        let source = Document::from(format!(
            "<body>\
             <header><p>Шапка сайта: разделы, поиск и вход в личный кабинет</p></header>\
             <article>\
             <p>Первый абзац статьи, с которого всё начинается тут</p>\
             <p>Выпавший абзац, который лежит между своими: {long}</p>\
             <p>Второй выпавший подряд, и порядок двух должен сохраниться</p>\
             <aside><p>Реклама курса: успейте записаться сегодня со скидкой</p></aside>\
             <aside><p>Врезка в полновесный абзац, и она часть статьи: {long}</p></aside>\
             <p>Последний абзац статьи, на котором она заканчивается тут</p>\
             </article>\
             <footer><p>Подвал сайта: копирайт, ссылки на соцсети и лицензия</p></footer>\
             </body>"
        ));
        let content = "<div id=\"readability-page-1\">\
             <p>Первый абзац статьи, с которого всё начинается тут</p>\
             <p>Последний абзац статьи, на котором она заканчивается тут</p>\
             </div>";

        let restored =
            restore(&source, content, "https://example.org/post", "", false).expect("ничего");

        assert!(restored.contains("Выпавший абзац"), "{restored}");
        assert!(
            restored.contains("Врезка в полновесный абзац"),
            "{restored}"
        );
        // Порядок двух подряд идущих сирот сохраняется.
        let second = restored
            .find("Второй выпавший подряд")
            .expect("нет второго");
        assert!(restored.find("Выпавший абзац").unwrap() < second);
        // Шапка и подвал лежат за границами статьи, короткая врезка —
        // реклама: ни того, ни другого в статье быть не должно.
        assert!(!restored.contains("Шапка сайта"), "{restored}");
        assert!(!restored.contains("Подвал сайта"), "{restored}");
        assert!(!restored.contains("Реклама курса"), "{restored}");
    }

    /// Заголовки статьи возвращаются на свои места — и только они.
    ///
    /// Современный MediaWiki заворачивает заголовок в `<div class="mw-heading">`,
    /// и кандидат выбирается мимо них: на теореме Эрроу в выводе не оставалось
    /// ни одного `##`, оглавление собиралось из вех по абзацам. Заголовков
    /// на странице при этом всегда больше, чем в статье, — у коробки
    /// навигации и у подвала свои, — поэтому правило узкое с четырёх сторон.
    #[test]
    fn the_headings_of_the_article_come_back_and_nothing_else() {
        let source = Document::from(
            "<body>\
             <nav><h2>Навигация по сайту</h2></nav>\
             <article>\
             <h1>Заголовок статьи, он же её название</h1>\
             <p>Первый абзац статьи, с которого всё начинается тут</p>\
             <div class=\"mw-heading\"><h2>Формулировки</h2></div>\
             <p>Второй абзац статьи, он идёт сразу за заголовком раздела</p>\
             <div class=\"mw-heading\"><h3>Доказательство</h3></div>\
             <p>Последний абзац статьи, на котором она заканчивается тут</p>\
             <table><tr><td><h2>Подпись таблицы, а не раздел</h2></td></tr></table>\
             </article>\
             <footer><h2>Подвал сайта</h2></footer>\
             </body>"
                .to_string(),
        );
        let content = "<div id=\"readability-page-1\">\
             <p>Первый абзац статьи, с которого всё начинается тут</p>\
             <p>Второй абзац статьи, он идёт сразу за заголовком раздела</p>\
             <p>Последний абзац статьи, на котором она заканчивается тут</p>\
             </div>";

        let restored = restore(
            &source,
            content,
            "https://example.org/post",
            "Заголовок статьи, он же её название",
            false,
        )
        .expect("заголовки не вернулись");

        // Порядок — страницы, а не наш: раздел стоит перед своим абзацем.
        let head = restored.find("Формулировки").expect("нет заголовка");
        let para = restored.find("Второй абзац").expect("нет абзаца");
        assert!(head < para, "{restored}");
        assert!(restored.contains("Доказательство"), "{restored}");

        // Название статьи мы печатаем сами: второй раз не надо.
        assert!(!restored.contains("он же её название"), "{restored}");
        // Обвязка за границами статьи и подпись таблицы — не разделы.
        assert!(!restored.contains("Навигация по сайту"), "{restored}");
        assert!(!restored.contains("Подвал сайта"), "{restored}");
        assert!(!restored.contains("Подпись таблицы"), "{restored}");
    }

    /// Заголовок, который в статье уже есть, вторым экземпляром не приезжает.
    #[test]
    fn a_heading_already_in_the_article_is_left_alone() {
        let source = Document::from(
            "<body><article>\
             <p>Первый абзац статьи, с которого всё начинается тут</p>\
             <h2>Раздел про шину</h2>\
             <p>Последний абзац статьи, на котором она заканчивается тут</p>\
             </article></body>"
                .to_string(),
        );
        let content = "<div id=\"readability-page-1\">\
             <p>Первый абзац статьи, с которого всё начинается тут</p>\
             <h2>Раздел про шину</h2>\
             <p>Последний абзац статьи, на котором она заканчивается тут</p>\
             </div>";
        assert!(restore(&source, content, "https://example.org/post", "", false).is_none());
    }

    /// Значок ссылки на сам заголовок — не текст заголовка.
    #[test]
    fn a_permalink_glyph_is_not_part_of_the_heading() {
        let doc = Document::from(
            "<body><article>\
             <h2 id=\"tldr\"><a href=\"#tldr\"><span aria-hidden=\"true\">#</span>TLDR</a></h2>\
             <p>Абзац с подписью, спрятанной от скринридера как дубль</p>\
             <figure><img src=\"a.png\"><figcaption aria-hidden=\"true\">Подпись, которую \
             скринридер услышит из alt, и она длиннее значка</figcaption></figure>\
             </article></body>"
                .to_string(),
        );
        unpermalink(&doc);

        let html = doc.select("body").inner_html().to_string();
        assert!(!html.contains(">#<"), "{html}");
        assert!(html.contains("TLDR"), "{html}");
        // Правило живёт только внутри заголовка: спрятанное в другом месте
        // бывает содержанием (карточки ленты, см. `thumbs`).
        assert!(html.contains("Подпись, которую"), "{html}");
    }

    /// Дубль — не сирота, и ловится он текстом, а не разметкой: в статье
    /// сноска лежит списком, на странице — абзацем во врезке; а сама врезка
    /// на странице стоит дважды, копией на узкий экран.
    #[test]
    fn the_same_text_comes_back_once_and_only_if_missing() {
        let long = "слово ".repeat(50);
        let note = format!("Сноска про шину предприятия, и она длинная: {long}");
        let page = |note: &str| {
            format!(
                "<body><article>\
                 <p>Первый абзац статьи, с которого всё начинается тут</p>\
                 <aside><p>{note}</p></aside>\
                 <aside><p>{note}</p></aside>\
                 <p>Последний абзац статьи, на котором она заканчивается тут</p>\
                 </article></body>"
            )
        };
        let head = "<p>Первый абзац статьи, с которого всё начинается тут</p>";
        let tail = "<p>Последний абзац статьи, на котором она заканчивается тут</p>";

        // Сноски в статье нет — возвращается, и один раз, а не два.
        let restored = restore(
            &Document::from(page(&note)),
            &format!("<div id=\"readability-page-1\">{head}{tail}</div>"),
            "https://example.org/post",
            "",
            false,
        )
        .expect("сноска не вернулась");
        assert_eq!(restored.matches("Сноска про шину").count(), 1, "{restored}");

        // Сноска в статье уже есть, только другой разметкой — не трогаем.
        let already =
            format!("<div id=\"readability-page-1\">{head}<ul><li>{note}</li></ul>{tail}</div>");
        assert!(
            restore(
                &Document::from(page(&note)),
                &already,
                "https://example.org/post",
                "",
                false
            )
            .is_none()
        );
    }

    /// Возвращать нечего — возвращаем `None`, а не переписанный html:
    /// на подавляющем большинстве страниц сирот нет вовсе.
    #[test]
    fn a_whole_article_is_left_alone() {
        let source = Document::from(
            "<body><article>\
             <p>Первый абзац статьи, с которого всё начинается тут</p>\
             <p>Последний абзац статьи, на котором она заканчивается тут</p>\
             </article></body>"
                .to_string(),
        );
        let content = "<div id=\"readability-page-1\">\
             <p>Первый абзац статьи, с которого всё начинается тут</p>\
             <p>Последний абзац статьи, на котором она заканчивается тут</p>\
             </div>";
        assert!(restore(&source, content, "https://example.org/post", "", false).is_none());
    }

    /// Значок против картинки: правило проверяется на всех местах сразу,
    /// потому что различает их именно место, а не сама картинка.
    #[test]
    fn an_icon_goes_and_a_picture_stays() {
        let doc = Document::from(
            "<body>\
             <p><a href=\"/edit\"><img src=\"pencil.png\" alt=\"Edit this at Wikidata\" \
               width=\"10\" height=\"10\"></a></p>\
             <div><img src=\"share.png\" width=\"16\" height=\"16\"></div>\
             <p>Логотип <img src=\"apple.png\" width=\"24\" height=\"24\"> в строке.</p>\
             <div><img src=\"avatar.png\" alt=\"Cool bear\" width=\"42\" height=\"42\"></div>\
             <div><img src=\"s.gif\" width=\"40\" height=\"1\"></div>\
             <p><img src=\"photo.jpg\" width=\"600\" height=\"400\"></p>\
             </body>"
                .to_string(),
        );
        deicon(&doc);
        let html = doc.html();

        // Значок в ссылке: подпись у него — имя ссылки, а не подпись.
        assert!(!html.contains("pencil.png"), "карандашик цел");
        // Значок один в блоке — кнопка, а не изображение.
        assert!(!html.contains("share.png"), "кнопка цела");
        // Знак посреди прозы, подписанная картинка, распорка треда
        // и обычная иллюстрация остаются.
        assert!(html.contains("apple.png"), "логотип в строке съеден");
        assert!(html.contains("avatar.png"), "подписанная картинка съедена");
        assert!(html.contains("s.gif"), "распорка треда съедена");
        assert!(html.contains("photo.jpg"), "иллюстрация съедена");
    }

    /// Класс с языком Readability вычищает вместе со всеми классами,
    /// и подсветка на веб-странице выходила общая. Язык должен доехать
    /// до конвертера — хоть со своего `<code>`, хоть с обёртки:
    /// у fasterthanli.me он объявлен на `<figure>`.
    #[test]
    fn a_code_language_survives_extraction() {
        let code = "<pre><code class=\"language-rust\">fn main() {\n}</code></pre>\
            <figure class=\"code-block\" data-lang=\"shell\">\
            <code class=\"scroll-wrapper\">cargo test\ncargo run</code></figure>";
        let html = page(code);

        let article = extract(&html, "https://example.org/post").unwrap();
        assert!(
            !article.content_html.contains("language-rust"),
            "класс цел?"
        );
        assert!(article.content_html.contains(r#"data-lang="rust""#));
        assert!(article.content_html.contains(r#"data-lang="shell""#));

        let markdown = crate::markdown::from_article(&article).unwrap().markdown;
        assert!(markdown.contains("```rust\n"), "{markdown}");
        assert!(markdown.contains("```shell\n"), "{markdown}");
    }

    /// SyntaxHighlighter и MDN пишут язык как `class="brush: html"`.
    #[test]
    fn a_brush_class_names_the_language() {
        let html = page(
            "<pre class=\"brush: html notranslate\"><code>&lt;details&gt;\n&lt;/details&gt;</code></pre>",
        );
        let article = extract(&html, "https://example.org/post").unwrap();
        let markdown = crate::markdown::from_article(&article).unwrap().markdown;
        assert!(markdown.contains("```html\n<details>"), "{markdown}");
    }

    /// `<title>` — это `<h1>` плюс имя сайта: заголовком берём `<h1>`,
    /// даже если Readability оставила его за статьёй. Наоборот — нет:
    /// «Сайт | Статья» с именем сайта в `<h1>` не режется до имени сайта.
    #[test]
    fn the_site_s_tail_is_cut_from_the_title() {
        let doc = Document::from(
            "<html><head><title>&lt;details&gt; HTML details element - HTML | MDN</title></head>\
             <body><h1><code>&lt;details&gt;</code> HTML details element</h1></body></html>",
        );
        assert_eq!(
            heading_title(&doc, "<details> HTML details element - HTML | MDN").as_deref(),
            Some("<details> HTML details element")
        );
        let site = Document::from("<html><body><h1>The Critic Magazine</h1></body></html>");
        assert_eq!(
            heading_title(
                &site,
                "The Critic Magazine | On clichéd critiques of the Conservatives"
            ),
            None
        );
    }

    /// Код-спан посреди абзаца языком обёртки не красится: у него
    /// ограждения нет вовсе, а `data-lang` в тексте — мусор.
    #[test]
    fn an_inline_span_keeps_no_language() {
        let doc = Document::from(
            "<div data-lang=\"rust\"><p>Тут <code>Vec</code> и всё.</p></div>".to_string(),
        );
        keep_lang(&doc);
        assert!(!doc.select("code[data-lang]").exists());
    }

    /// Лента: десяток карточек, и Readability приносит из них одну.
    /// Правило должно узнать в этом ленту — проверяем само правило,
    /// а не то, какую из карточек выберет извлечение.
    #[test]
    fn a_feed_is_recognised_when_extraction_keeps_one_card() {
        let teaser = TEXT.repeat(2);
        let mut cards = String::new();
        for i in 1..=10 {
            cards.push_str(&format!(
                "<article><h2><a href=\"/post/{i}\">Запись номер {i}</a></h2><p>{teaser}</p></article>"
            ));
        }
        let html =
            format!("<html><body><main><div class=\"feed\">{cards}</div></main></body></html>");

        let listing =
            listing(&Document::from(html), "https://example.org/feed").expect("лента не опознана");
        // Извлечение принесло одну запись из десяти.
        assert!(listing.holds(&format!("<div><p>{teaser}</p></div>")));
        assert!(listing.html.contains("Запись номер 10"));
        // Адреса в ленте разворачиваем сами: мимо Readability это некому.
        assert!(listing.html.contains("https://example.org/post/3"));
    }

    /// Статья, к которой приложили витрину «читайте ещё», остаётся статьёй:
    /// её текст больше всей витрины.
    #[test]
    fn an_article_with_a_teaser_grid_is_not_a_feed() {
        let mut cards = String::new();
        for i in 1..=10 {
            cards.push_str(&format!(
                "<div><h3><a href=\"/post/{i}\">Другая статья {i}</a></h3><p>{TEXT}</p></div>"
            ));
        }
        let body = TEXT.repeat(12);
        let html = format!(
            "<html><body><main><article><h1>Статья</h1><p>{body}</p></article>\
             <div class=\"more\">{cards}</div></main></body></html>"
        );

        let listing =
            listing(&Document::from(html), "https://example.org/post").expect("витрина есть");
        assert!(
            !listing.holds(&format!("<article><p>{body}</p></article>")),
            "статью приняли за запись ленты"
        );
    }

    /// Главная новостного сайта: заголовки разбросаны по блокам без `<h2>`,
    /// Readability берёт одну заметку — читатель получает все заголовки.
    fn front_page_html() -> String {
        let mut blocks = String::new();
        for i in 1..=10 {
            blocks.push_str(&format!(
                "<div class=\"unit\"><span><a href=\"/news/2026/10/0{}/story-number-{i}\">\
                 Заметка номер {i} о том, что случилось сегодня</a></span></div>",
                i % 9 + 1
            ));
        }
        format!(
            "<html><body><header><nav><a href=\"/news/\">Новости</a></nav>\
             <a href=\"/about/who-we-are-and-why\">Кто мы такие и зачем всё это</a></header>\
             <main><div class=\"lead\"><p>{TEXT}</p><p>{TEXT}</p></div>\
             <div class=\"grid\">{blocks}</div></main></body></html>"
        )
    }

    #[test]
    fn a_front_page_reads_as_its_headlines() {
        let article = extract(&front_page_html(), "https://example.org/").unwrap();
        let listing = article.listing_html.expect("главная не стала списком");
        for i in 1..=10 {
            assert!(
                listing.contains(&format!("Заметка номер {i} о том")),
                "{listing}"
            );
        }
        assert!(listing.contains("https://example.org/news/2026/10/02/story-number-1"));
        // Шапка сайта — не заголовки, даже если ссылка длинная и похожа на статью.
        assert!(!listing.contains("Кто мы такие"), "{listing}");
    }

    /// Глубже корня заголовки — только под адресом страницы: у статьи
    /// ссылки колонки рядом ведут к соседям, а не вглубь неё.
    #[test]
    fn headlines_elsewhere_on_the_site_make_no_section() {
        let article = extract(&front_page_html(), "https://example.org/world/").unwrap();
        assert!(article.listing_html.is_none());
    }

    /// Раздел как у mobile-review: заголовок и подводка внутри ссылки,
    /// статьи — под адресом раздела, и прозой Readability считает подвал.
    fn section_html(prose: &str) -> String {
        let cards: String = (1..=10)
            .map(|i| {
                format!(
                    "<article><a href=\"/all/reviews/review-number-{i}/\">\
                     <h2>Обзор номер {i} о том, что вышло сегодня</h2>\
                     <p>Подводка к обзору, в две строки.</p></a></article>"
                )
            })
            .collect();
        format!(
            "<html><body><main>{prose}</main><div class=\"cards\">{cards}</div>\
             <footer><p>Сайт простым языком рассказывает о технологиях, гаджетах, \
             устройстве бизнеса электроники изнутри и интересных событиях в мире \
             техники. На сайте есть статьи для широкого круга читателей, а есть \
             и профильные материалы для игроков рынка.</p></footer></body></html>"
        )
    }

    #[test]
    fn a_section_reads_as_its_headlines() {
        for url in [
            "https://example.org/all/",
            "https://example.org/all/page/2/",
        ] {
            let article = extract(&section_html(""), url).unwrap();
            let listing = article.listing_html.expect(url);
            assert!(
                listing.contains("https://example.org/all/reviews/review-number-10/"),
                "{listing}"
            );
        }
    }

    /// Своего текста больше, чем в заголовках под адресом, — это статья
    /// с оглавлением, а не раздел, хотя извлечение ни одного не донесло.
    #[test]
    fn a_page_with_its_own_text_is_no_section() {
        let prose = format!("<h1>Руководство</h1>{}", format!("<p>{TEXT}</p>").repeat(4));
        let article = extract(&section_html(&prose), "https://example.org/all/").unwrap();
        assert!(article.listing_html.is_none());
    }

    #[test]
    fn the_shape_of_a_section_address() {
        let section = |url: &str| match front(url) {
            Some(Front::Section(path)) => Some(path),
            _ => None,
        };
        assert_eq!(
            section("https://example.org/all/").as_deref(),
            Some("/all/")
        );
        assert_eq!(
            section("https://example.org/all/page/218/").as_deref(),
            Some("/all/")
        );
        assert_eq!(
            section("https://example.org/world").as_deref(),
            Some("/world/")
        );
        assert_eq!(
            section("https://example.org/news/2026/10/09/a-story-slug"),
            None
        );
        assert!(matches!(
            front("https://example.org/ru/"),
            Some(Front::Home)
        ));
    }

    /// Извлечение уже донесло две трети заголовков — его и оставляем:
    /// у ленты подводки, миниатюры и рубрики.
    #[test]
    fn a_front_page_already_shown_stays_as_it_is() {
        let headlines: Vec<Link> = (1..=10)
            .map(|i| Link {
                title: format!("Заметка номер {i}"),
                address: format!("https://example.org/news/2026/story-number-{i}"),
            })
            .collect();
        let shown: String = (1..=7)
            .map(|i| {
                format!("<a href=\"https://example.org/news/2026/story-number-{i}?ref=home\">x</a>")
            })
            .collect();
        assert!(front_page(&headlines, &shown).is_none());
        let shown: String = (1..=6)
            .map(|i| format!("<a href=\"https://example.org/news/2026/story-number-{i}\">x</a>"))
            .collect();
        let list = front_page(&headlines, &shown).expect("заголовки не дошли");
        assert!(list.contains("story-number-10"));
    }

    /// Заголовок карточки — в её собственной шапке, короткий заголовок в `<h3>`
    /// целиком ссылкой, пустая ссылка поверх карточки с `aria-label`.
    #[test]
    fn headlines_come_in_several_shapes() {
        let html = "<html><body>\
            <header><a href=\"/2026/10/09/site-wide-banner-story\">Баннер шапки сайта на всю ширину</a></header>\
            <article><header><a href=\"/2026/10/09/card-in-its-header\">Заметка в шапке своей карточки</a></header></article>\
            <div><h3><a href=\"/hardy-times/\">Hardy times</a></h3></div>\
            <div><h3><a href=\"/sport/\">Sport</a></h3></div>\
            <div><a href=\"/world/2026/oct/09/overlay\" aria-label=\"Заголовок только в подписи для скринридера\"></a></div>\
            <a href=\"/opinions/a-long-card-link\"><div>Алиса Литовка</div><div>микробиолог</div><p>Пока мы обсуждаем</p></a>\
            <aside><a href=\"/2026/10/09/most-read-in-the-aside\">Самое читаемое во врезке сбоку</a></aside>\
            <a href=\"https://other.example.com/2026/10/09/elsewhere-story\">Чужой сайт со своей длинной заметкой</a>\
            </body></html>";
        let titles: Vec<String> = headlines(&Document::from(html), "https://www.example.org/", "/")
            .into_iter()
            .map(|link| link.title)
            .collect();
        assert_eq!(
            titles,
            [
                "Заметка в шапке своей карточки",
                "Hardy times",
                "Заголовок только в подписи для скринридера",
                "Алиса Литовка микробиолог Пока мы обсуждаем",
            ]
        );
    }

    #[test]
    fn the_shape_of_a_front_page_address() {
        for front in [
            "https://example.org",
            "https://example.org/",
            "https://habr.com/ru/",
            "https://example.org/en-us",
            "https://example.org/index.html",
            "https://example.org/home/index.html",
            "https://example.org/?page=1",
        ] {
            assert!(is_front(front), "{front}");
        }
        for deeper in [
            "https://example.org/news/",
            "https://example.org/ru/news/",
            "https://example.org/about",
        ] {
            assert!(!is_front(deeper), "{deeper}");
        }
    }

    #[test]
    fn the_shape_of_an_article_address() {
        let article = |url: &str| looks_like_article(&Url::parse(url).unwrap());
        assert!(article("https://example.org/news/2026/10/09/x"));
        assert!(article("https://example.org/a/story-with-a-slug"));
        assert!(!article("https://example.org/world/europe"));
        assert!(!article("https://example.org/a-b-c"));
        assert!(article("https://theins.ru/news/298077"));
        assert!(article("https://www.bbc.co.uk/news/articles/cm2d6x11l6pko"));
        assert!(!article("https://example.org/news/2026"));
        assert!(!article("https://example.org/news/livestream"));
        assert_eq!(site_key("edition.cnn.com"), "cnn.com");
        assert_eq!(site_key("www.bbc.co.uk"), "bbc.co.uk");
        assert_eq!(site_key("news.bbc.co.uk"), "bbc.co.uk");
        assert_eq!(site_key("lenta.ru"), "lenta.ru");
        assert_eq!(site_key("www.abc.net.au"), "abc.net.au");
        assert_eq!(site_key("www.smh.com.au"), "smh.com.au");
        // Короткое имя — ещё не зона (#49).
        assert_eq!(site_key("nsk.rbc.ru"), "rbc.ru");
        assert_eq!(site_key("www.rbc.ru"), "rbc.ru");
        assert_eq!(site_key("news.bbc.com"), "bbc.com");
    }

    /// Меню и подвал внутри вырезанного означают, что общим предком карточек
    /// оказалась вся страница. Вырезать нечего.
    #[test]
    fn a_page_wide_region_is_not_a_feed() {
        let mut cards = String::new();
        for i in 1..=10 {
            cards.push_str(&format!(
                "<div><h3><a href=\"/post/{i}\">Запись {i}</a></h3><p>{TEXT}</p></div>"
            ));
        }
        let html = format!(
            "<html><body><div><h3><a href=\"/top\">Самое читаемое</a></h3>{cards}\
             <footer>Все права</footer></div></body></html>"
        );

        assert!(listing(&Document::from(html), "https://example.org/").is_none());
    }

    /// Аватар в ленте — значок, а не картинка: он один заполняет ссылку,
    /// объявлен мелким и без подписи.
    #[test]
    fn an_icon_filling_a_link_is_dropped() {
        let img = r#"<p><a href="https://example.org/users/kot"><img src="https://example.org/avatar.jpg" width="24" height="24" alt=""></a></p>"#;
        let article = extract(&page(img), "https://example.org/feed").unwrap();
        assert!(!article.content_html.contains("avatar.jpg"));
    }

    /// А та же мелкая картинка в строке текста — картинка: так tonsky
    /// ставит логотип apple посреди абзаца.
    #[test]
    fn a_small_picture_in_the_text_survives() {
        let img = r#"<p>и вы увидите <img src="https://example.org/logo.png" width="16" height="16" alt=""> вот это</p>"#;
        let article = extract(&page(img), "https://example.org/post").unwrap();
        assert!(article.content_html.contains("logo.png"));
    }

    #[test]
    fn a_placeholder_is_still_replaced() {
        let img = r#"<img loading="lazy" src="data:image/gif;base64,R0lGODlhAQABAAAAACH5BAEKAAEALAAAAAABAAEAAAICTAEAOw==" data-src="https://upload.example.org/commons/portrait.jpg">"#;
        let article = extract(&page(img), "https://example.org/wiki/Arrow").unwrap();
        assert!(
            article
                .content_html
                .contains("upload.example.org/commons/portrait.jpg")
        );
    }

    /// KaTeX: MathML с исходником и рядом та же формула вёрсткой на `span`.
    const KATEX: &str = r#"<span class="katex"><span class="katex-mathml"><math><semantics><mrow><msup><mi>a</mi><mn>2</mn></msup></mrow><annotation encoding="application/x-tex">a^2</annotation></semantics></math></span><span class="katex-html" aria-hidden="true"><span class="mord">a</span><span class="mord mtight">2</span></span></span>"#;

    fn with_formula(formula: &str) -> String {
        let html = page(&format!("Правило гласит: {formula} и только так."));
        extract(&html, "https://example.org/wiki/Arrow")
            .unwrap()
            .content_html
            .to_string()
    }

    #[test]
    fn a_katex_formula_reads_once_as_text() {
        let html = with_formula(KATEX);
        assert!(html.contains("<em>a</em><sup>2</sup>"));
        assert!(!html.contains("a^2"));
        assert!(!html.contains("katex"));
        assert_eq!(html.matches("Правило гласит").count(), 1);
    }

    /// Parsoid: ни картинки, ни `annotation`, исходник только в `data-mw`.
    #[cfg(feature = "images")]
    #[test]
    fn a_mediawiki_formula_keeps_its_source_on_the_drawing() {
        let html = with_formula(
            r#"<math data-mw='{"name":"math","attrs":{},"body":{"extsrc":"\\frac{1}{2}"}}'><mfrac><mn>1</mn><mn>2</mn></mfrac></math>"#,
        );
        assert!(html.contains(crate::math::DRAWN));
        assert!(html.contains(r"\frac{1}{2}"));
    }

    /// LaTeXML (arXiv): дробь рисуется, текстом она слиплась бы в «12».
    #[cfg(feature = "images")]
    #[test]
    fn a_fraction_is_drawn_not_flattened() {
        let html = with_formula(
            r#"<math alttext="\frac{1}{2}"><mfrac><mn>1</mn><mn>2</mn></mfrac></math>"#,
        );
        assert!(html.contains(crate::math::DRAWN));
        assert!(!html.contains("<math"));
        assert!(!html.contains("12"));
    }

    /// Сборке без картинок рисовать нечем, и дробь остаётся исходником, а не «12».
    #[cfg(not(feature = "images"))]
    #[test]
    fn a_fraction_with_nothing_to_draw_it_is_its_source() {
        let html = with_formula(
            r#"<math alttext="\frac{1}{2}"><mfrac><mn>1</mn><mn>2</mn></mfrac></math>"#,
        );
        assert!(html.contains(r"<code>\frac{1}{2}</code>"), "{html}");
    }

    /// Класс статьи arXiv похож на подпись, а вся статья подписью не бывает.
    #[test]
    fn an_article_with_a_byline_class_is_not_a_byline() {
        let text = TEXT;
        let html = format!(
            "<html><body><article class=\"ltx_authors_1line\"><h1>Эрроу</h1><p>{text}</p>\
             <p>Размер <em>d</em><sub>k</sub> у ключей и у запросов, как сказано выше в статье.</p>\
             <p>{text}</p></article></body></html>"
        );
        let article = extract(&html, "https://example.org/wiki/Arrow").unwrap();
        assert!(article.content_html.contains("<em>d</em><sub>k</sub>"));
    }

    #[test]
    fn a_block_formula_stands_on_its_own_line() {
        let html = with_formula(r#"<math display="block"><mi>a</mi><mo>=</mo><mi>b</mi></math>"#);
        assert!(html.contains("<br") && html.contains("<em>a</em> = <em>b</em>"));
    }

    #[test]
    fn what_cannot_be_written_or_drawn_is_shown_as_its_source() {
        let html = with_formula(
            r#"<math alttext="a&lt;b"><menclose notation="box"><mi>a</mi></menclose></math>"#,
        );
        assert!(html.contains("<code>a&lt;b</code>"));
    }

    /// Википедия: MathML — для диктора, картинка — глазам. Рисуем сами,
    /// и запрос за картинкой уходит вместе с ней.
    #[test]
    fn hidden_mathml_replaces_the_picture_beside_it() {
        let html = with_formula(
            r#"<span class="mwe-math-element"><span class="mwe-math-mathml-a11y" style="display: none;"><math alttext="{\displaystyle x^{2}}"><semantics><msup><mi>x</mi><mn>2</mn></msup><annotation encoding="application/x-tex">{\displaystyle x^{2}}</annotation></semantics></math></span><img src="https://wikimedia.org/api/rest_v1/media/math/render/svg/220de5" class="mwe-math-fallback-image-inline" alt="{\displaystyle x^{2}}"></span>"#,
        );
        assert!(html.contains("<em>x</em><sup>2</sup>"));
        assert!(!html.contains("media/math/render"));
        assert!(!html.contains("displaystyle"));
    }

    /// Нарисовать нечем: картинка Википедии лучше исходника кодом.
    #[test]
    fn hidden_mathml_leaves_a_picture_it_cannot_better() {
        let html = with_formula(
            r#"<span class="mwe-math-element"><span style="display: none;"><math><menclose notation="box"><mi>x</mi></menclose></math></span><img src="https://wikimedia.org/api/rest_v1/media/math/render/svg/220de5" alt="x"></span>"#,
        );
        assert!(html.contains("media/math/render"));
        assert!(!html.contains("<math"));
    }

    #[test]
    fn hidden_mathml_with_nothing_beside_it_is_only_a_copy() {
        let html = with_formula(r#"<span style="display:none"><math><mi>y</mi></math></span>"#);
        assert!(!html.contains("<em>y</em>"));
    }

    #[test]
    fn a_formula_with_no_source_and_no_way_to_draw_it_is_left_alone() {
        let html = with_formula(r#"<math><menclose notation="box"><mi>y</mi></menclose></math>"#);
        assert!(html.contains("<math"));
    }

    /// `Readability` снимает спрятанное, а на странице оно осталось: ключи
    /// абзаца расходились, и `restore` возвращал его второй копией.
    #[test]
    fn a_paragraph_with_a_hidden_piece_is_not_repeated() {
        let text = TEXT;
        for hidden in [
            r#"<span aria-hidden="true">двойник</span>"#,
            r#"<span style="display:none">двойник</span>"#,
            "<span hidden>двойник</span>",
        ] {
            let html = format!(
                "<html><body><article><h1>Эрроу</h1><p>{text}</p>\
                 <p>Правило {hidden} гласит, что абзац с этим куском стоит ровно один раз, \
                 сколько бы раз его ни сверяли с исходной страницей.</p>\
                 <p>{text}</p><p>{text}</p></article></body></html>"
            );
            let article = extract(&html, "https://example.org/wiki/Arrow").unwrap();
            assert_eq!(
                article.content_html.matches("гласит").count(),
                1,
                "{hidden}"
            );
        }
    }

    /// Заглушка Smush на WordPress (#63): пустой `<svg>` 1×1 в base64.
    const SVG_PLACEHOLDER: &str = "data:image/svg+xml;base64,PHN2ZyB3aWR0aD0iMSIgaGVpZ2h0PSIxIiB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciPjwvc3ZnPg==";

    #[test]
    fn a_tiny_svg_gives_way_to_the_lazy_address() {
        let img = format!(
            r#"<img class="lazyload" src="{SVG_PLACEHOLDER}" data-src="https://upload.example.org/commons/portrait.jpg?w=250">"#
        );
        let article = extract(&page(&img), "https://example.org/wiki/Arrow").unwrap();
        assert!(
            article
                .content_html
                .contains("upload.example.org/commons/portrait.jpg")
        );
        assert!(!article.content_html.contains("data:image/svg"));
    }

    /// Так заглушка выглядит на сохранённых страницах: процентной записью,
    /// без класса `lazy` и с адресом от корня сайта.
    #[test]
    fn a_tiny_svg_in_percent_form_gives_way_too() {
        let img = r#"<img src="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 880 495'%3E%3C/svg%3E" data-lazy-src="/uploads/portrait.jpg">"#;
        let article = extract(&page(img), "https://example.org/wiki/Arrow").unwrap();
        assert!(
            article
                .content_html
                .contains("https://example.org/uploads/portrait.jpg")
        );
        assert!(!article.content_html.contains("data:image/svg"));
    }

    #[test]
    fn a_small_svg_with_no_lazy_address_stays() {
        let img = format!(r#"<img src="{SVG_PLACEHOLDER}" alt="Схема голосования">"#);
        let article = extract(&page(&img), "https://example.org/wiki/Arrow").unwrap();
        assert!(article.content_html.contains("data:image/svg"));
    }

    #[test]
    fn a_drawing_in_svg_keeps_its_place_beside_a_lazy_address() {
        let drawing = "%3Cpath d='M0 0h9v9z'/%3E".repeat(20);
        let img = format!(
            r#"<img src="data:image/svg+xml,%3Csvg%3E{drawing}%3C/svg%3E" data-src="https://upload.example.org/commons/portrait.jpg">"#
        );
        let article = extract(&page(&img), "https://example.org/wiki/Arrow").unwrap();
        assert!(article.content_html.contains("data:image/svg"));
    }

    /// Ссылка на абзац, внутри которого она же и лежит, — постоянная
    /// ссылка, а не метка сноски. Не отличив, мы уносили в сноски саму
    /// статью: так набрано «Ководство» и примечания bizibah.
    #[test]
    fn a_permalink_to_its_own_block_is_not_a_footnote() {
        let text = TEXT;
        let page = format!(
            "<html><body><article><h1>Эрроу</h1>             <div id=\"01\"><div><a href=\"#01\">01</a></div><p>{text}</p></div>             <div id=\"02\"><div><a href=\"#02\">02</a></div><p>{text}</p></div>             <div id=\"03\"><div><a href=\"#03\">03</a></div><p>{text}</p></div>             </article></body></html>"
        );
        let article = extract(&page, "https://example.org/kovodstvo/188/").unwrap();
        assert!(
            article.notes.bodies.is_empty(),
            "сноски: {:?}",
            article.notes
        );
        assert!(article.content_html.contains("Кеннет Эрроу"));
        // Адрес у такой ссылки ведёт туда, где читатель уже стоит: снимаем
        // его, но номер пункта оставляем текстом.
        assert!(!article.content_html.contains("href=\"#01\""));
        assert!(article.content_html.contains("01"));
    }

    /// А заголовок, который сам себе ссылка, теряет только адрес: выбросить
    /// его целиком значит потерять раздел (matklad). Исключение — текст,
    /// набранный якорем («#section2» у alistapart): там читать нечего.
    #[test]
    fn a_self_linked_heading_keeps_its_text() {
        let text = TEXT;
        let page = format!(
            "<html><body><article><h1>Эрроу</h1><p>{text}</p>             <h2 id=\"rust-analyzer\"><a href=\"#rust-analyzer\">rust-analyzer</a></h2><p>{text}</p>             <h2 id=\"section2\">Как считают<a href=\"#section2\">#section2</a></h2><p>{text}</p>             </article></body></html>"
        );
        let article = extract(&page, "https://example.org/post").unwrap();
        assert!(article.content_html.contains("rust-analyzer"));
        assert!(article.content_html.contains("Как считают"));
        assert!(!article.content_html.contains("#section2"));
    }

    /// Иллюстрация, выпавшая внутри статьи, возвращается тем же приёмом,
    /// что и проза: галерея ixbt лежит в своём блоке без текста, и правило
    /// про долю ссылок выносит её целиком.
    #[test]
    fn a_lost_illustration_comes_back() {
        let text = TEXT;
        let page = format!(
            "<html><body><article><h1>Эрроу</h1><p>{text}</p>             <div class=\"gallery\"><figure>             <a href=\"https://example.org/big.jpg\"><img src=\"/small.jpg\" alt=\"Фото 1\" width=\"1045\" height=\"740\"></a>             </figure></div>             <p>{text}</p><p>{text}</p></article></body></html>"
        );
        let article = extract(&page, "https://example.org/post").unwrap();
        assert!(
            article
                .content_html
                .contains("https://example.org/small.jpg"),
            "{}",
            article.content_html
        );
    }

    /// Но вернуться она должна один раз: адрес на странице относительный,
    /// а в извлечённом уже развёрнутый, и сверяя как есть мы не узнавали
    /// в них одну и ту же картинку.
    #[test]
    fn an_illustration_already_shown_is_not_doubled() {
        let text = TEXT;
        let page = format!(
            "<html><body><article><h1>Эрроу</h1><p>{text}</p>             <p><img src=\"/chart.svg\" alt=\"График\" width=\"800\" height=\"600\"></p>             <p>{text}</p><p>{text}</p></article></body></html>"
        );
        let article = extract(&page, "https://example.org/post").unwrap();
        assert_eq!(article.content_html.matches("chart.svg").count(), 1);
    }

    /// Что возвращать картинкой, а что нет. Ссылка на файл картинки — это
    /// «открыть в полном размере», часть статьи; ссылка на страницу —
    /// карточка «читайте ещё». Подвал и боковая колонка не иллюстрации
    /// вовсе, а `<figure>`, наоборот, родное место картинки.
    #[test]
    fn only_illustrations_are_worth_returning() {
        let doc = Document::from(
            r#"<html><body>
               <figure><a href="https://example.org/big.jpg"><img id="full" src="/small.jpg"></a></figure>
               <div><a href="https://example.org/other-story"><img id="teaser" src="/teaser.jpg"></a></div>
               <footer><img id="under" src="/logo.png"></footer>
               <p><img id="badge" src="/flag.svg" width="16" height="16"></p>
               </body></html>"#
                .to_string(),
        );
        let shot = |id: &str| worth_shot(doc.select(id).nodes().first().expect(id));
        assert!(shot("#full"));
        assert!(!shot("#teaser"));
        assert!(!shot("#under"));
        assert!(!shot("#badge"));
    }

    /// Навигацию берём из меню и подвала, а отсеиваем по трём признакам:
    /// чужой хост, пустая или слишком длинная подпись, повтор адреса.
    /// Подпись в два этажа сводим к первому — это название раздела.
    /// Оглавление из рамки автора (#68): номер главы, спрятанный от дикторов,
    /// не съедает название, и длинное название и сотня глав — не меню, их
    /// пределы шире. Меню рядом держит свои.
    #[test]
    fn a_framed_table_of_contents_is_kept_whole() {
        let mut chapters = String::new();
        for n in 1..=80 {
            chapters.push_str(&format!(
                "<li><a href=\"/book/ch{n}.html\"><strong aria-hidden=\"true\">{n}.</strong> \
                 A chapter title that runs longer than any menu item, number {n}</a></li>"
            ));
        }
        let page = format!(
            "<html><body><nav><a href=\"/\">Home</a><div data-brevier-frame=\"https://example.org/book/toc.html\">\
             <ol>{chapters}</ol></div></nav></body></html>"
        );
        let doc = Document::from(page);
        let rows = site(&doc, "https://example.org/book/ch0.html");
        assert_eq!(rows.len(), 81);
        assert_eq!(rows[0].title, "Home");
        assert_eq!(
            rows[1].title,
            "1. A chapter title that runs longer than any menu item, number 1"
        );
    }

    /// Ссылку-карточку Readability делает `<div href>` — возвращаем ссылкой.
    #[test]
    fn a_card_link_readability_turned_into_a_div_is_a_link_again() {
        let html = relinked(
            "<div id=\"readability-page-1\"><div href=\"https://mzte.de/a/1/\"><h2>Title</h2>\
             <p>Lead.</p></div></div>"
                .to_owned(),
        );
        assert!(
            html.contains("<a href=\"https://mzte.de/a/1/\"><h2>Title</h2>"),
            "{html}"
        );
        let markdown = crate::markdown::from_html(&html).unwrap();
        assert!(
            markdown.contains("## [Title](https://mzte.de/a/1/)"),
            "{markdown}"
        );
    }

    #[test]
    fn site_navigation_is_menu_and_footer_only() {
        let page = "<html><body>\
             <div class=\"menu\"><a href=\"/news/\"><div>Новости</div><div>анонсы и слухи</div></a>\
             <a href=\"/news/\">Новости</a>\
             <a href=\"https://t.me/example\">Мы в телеграме</a></div>\
             <p><a href=\"/article/other\">ссылка из текста</a></p>\
             <footer><a href=\"/about\">О проекте</a>\
             <a href=\"/legal\">Этот текст слишком длинный, чтобы быть пунктом меню сайта</a>\
             <a href=\"/here\"><img src=\"/i.png\"></a></footer>\
             </body></html>";
        let doc = Document::from(page.to_string());
        let rows = site(&doc, "https://example.org/article/one");
        let titles: Vec<&str> = rows.iter().map(|link| link.title.as_str()).collect();
        assert_eq!(titles, vec!["Новости", "О проекте"]);
        assert_eq!(rows[0].address, "https://example.org/news/");
    }

    /// Подпись у многих адресов — действие у записей ленты, а не меню;
    /// у двух-трёх — пункт меню в шапке и подвале, и он остаётся один.
    #[test]
    fn a_label_repeated_for_different_addresses_is_not_navigation() {
        let cards: String = (1..=20)
            .map(|n| format!("<div class=\"tm-article-snippet__footer\"><a href=\"/ru/articles/{n}/comments/\">Комментарии</a></div>"))
            .collect();
        let menu: String = (1..=60)
            .map(|n| format!("<a href=\"/ru/section/{n}/\">Раздел {n}</a>"))
            .collect();
        // «Новости» в шапке и подвале по разным адресам — пункт меню, первый.
        let page = format!(
            "<html><body><nav><a href=\"/ru/articles/\">Статьи</a><a href=\"/ru/news/\">Новости</a></nav>\
             <main>{cards}</main><footer><a href=\"/ru/news/?from=footer\">Новости</a>{menu}\
             <a href=\"/ru/about/\">О сайте</a><a href=\"/ru/about/\">о сайте</a></footer></body></html>"
        );
        let doc = Document::from(page);
        let rows = site(&doc, "https://habr.com/ru/");
        let titles: Vec<&str> = rows.iter().map(|link| link.title.as_str()).collect();
        assert!(!titles.contains(&"Комментарии"), "{titles:?}");
        assert_eq!(&titles[..3], ["Статьи", "Новости", "Раздел 1"]);
        assert_eq!(rows[1].address, "https://habr.com/ru/news/");
        // Предел считается после отсева: «Комментарии» места не съели.
        assert_eq!(rows.len(), 60);
        assert_eq!(titles[59], "Раздел 58");
    }

    /// Ссылка на страницу, на которой читатель и стоит, никуда не ведёт.
    #[test]
    fn site_navigation_skips_the_page_we_are_on() {
        let page = "<html><body><nav>\
             <a href=\"#content\">Skip to main content</a><a href=\"/here#search\">Skip to search</a>\
             <a href=\"/here\">Эта страница</a><a href=\"/there\">Другая</a>\
             </nav></body></html>";
        let doc = Document::from(page.to_string());
        let rows = site(&doc, "https://example.org/here");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Другая");
    }

    /// Ссылка, которая без JS не делает ничего, — кнопка, а не ссылка.
    /// Вокруг комментариев их особенно густо: у opennet каждая реплика
    /// несёт «[+]/[–]», «свернуть ветку» и «к родителю».
    #[test]
    fn a_link_that_leads_nowhere_is_a_button() {
        let doc = Document::from(
            r##"<html><body><p id="p">оценка [<a href="#">+</a>/<a href="#">–</a>]
               [<a href="#1">^</a>] <a href="javascript:more()">Показать ещё</a>
               <a href="https://e.com/reply">ответить</a></p></body></html>"##
                .to_string(),
        );
        unbutton(&doc);
        let html = doc.select("#p").inner_html().to_string();
        // Значок исчезает вместе со скобками и разделителем.
        assert!(!html.contains('+'), "{html}");
        assert!(!html.contains('^'), "{html}");
        assert!(!html.contains("[]"), "{html}");
        // Осмысленный текст остаётся, но уже не притворяется ссылкой.
        assert!(html.contains("Показать ещё"), "{html}");
        assert!(!html.contains("javascript:"), "{html}");
        // Настоящая ссылка не тронута.
        assert!(html.contains(r##"href="https://e.com/reply""##), "{html}");
    }

    /// Заглавную картинку берём из карточки Open Graph — но только если
    /// страница объявила себя статьёй и своей картинки в ней нет ни одной.
    #[test]
    fn a_cover_comes_from_the_open_graph_card() {
        let text = TEXT;
        let head = "<meta property=\"og:type\" content=\"article\">                    <meta property=\"og:image\" content=\"https://cdn.example.org/lead.jpg\">                    <meta property=\"og:image:alt\" content=\"Бегун\">";
        let page = format!(
            "<html><head>{head}</head><body><article><h1>Налог</h1>             <p>{text}</p><p>{text}</p><p>{text}</p></article></body></html>"
        );
        let article = extract(&page, "https://example.org/news/tax").unwrap();
        assert!(article.content_html.contains("cdn.example.org/lead.jpg"));
        assert!(article.content_html.contains("Бегун"));
    }

    #[test]
    fn a_cover_does_not_double_a_picture_the_article_already_has() {
        let text = TEXT;
        let head = "<meta property=\"og:type\" content=\"article\">                    <meta property=\"og:image\" content=\"https://cdn.example.org/lead.jpg\">";
        let page = format!(
            "<html><head>{head}</head><body><article><h1>Налог</h1>             <p><img src=\"https://cdn.example.org/own.jpg\" alt=\"Своя\" width=\"800\" height=\"600\"></p>             <p>{text}</p><p>{text}</p><p>{text}</p></article></body></html>"
        );
        let article = extract(&page, "https://example.org/news/tax").unwrap();
        assert!(!article.content_html.contains("lead.jpg"));
    }

    /// Страница, которая статьёй себя не объявляла, заглавной картинки
    /// не получает: в карточке у такой лежит логотип сайта.
    #[test]
    fn a_page_that_is_not_an_article_gets_no_cover() {
        let text = TEXT;
        let head = "<meta property=\"og:type\" content=\"website\">                    <meta property=\"og:image\" content=\"https://cdn.example.org/logo.png\">";
        let page = format!(
            "<html><head>{head}</head><body><article><h1>Раздел</h1>             <p>{text}</p><p>{text}</p><p>{text}</p></article></body></html>"
        );
        let article = extract(&page, "https://example.org/section").unwrap();
        assert!(!article.content_html.contains("logo.png"));
    }

    #[test]
    fn the_page_language_is_captured() {
        let text = TEXT;
        let page = format!(
            "<html lang=\"ru\"><body><article><h1>Эрроу</h1>\
             <p>{text}</p><p>{text}</p><p>{text}</p></article></body></html>"
        );
        let article = extract(&page, "https://example.org/post").unwrap();
        assert_eq!(article.lang.as_deref(), Some("ru"));

        // Без `lang` — ничего: `None`, и тогда переносов не будет.
        let bare = page.replacen("<html lang=\"ru\">", "<html>", 1);
        let article = extract(&bare, "https://example.org/post").unwrap();
        assert_eq!(article.lang, None);

        // На `<html>` нет, на статье есть — берём со статьи.
        let inner = bare.replacen("<article>", "<article lang=\"ru\">", 1);
        let article = extract(&inner, "https://example.org/post").unwrap();
        assert_eq!(article.lang.as_deref(), Some("ru"));

        // Две статьи на разных языках — язык не наш.
        let two = inner.replacen(
            "</body>",
            &format!("<article lang=\"en\"><p>{text}</p></article></body>"),
            1,
        );
        let article = extract(&two, "https://example.org/post").unwrap();
        assert_eq!(article.lang, None);
    }

    /// Потоковый SSR React: статья лежит в скрытом куске в хвосте,
    /// на её месте — заглушка; `$RC` с несовпадающими номерами ставит
    /// кусок на место, заглушка уходит.
    #[test]
    fn a_streamed_react_boundary_is_filled_in_place() {
        let doc = Document::from(
            "<body><main><h1>Заголовок</h1>\
             <!--$?--><template id=\"B:17\"></template><div class=\"skeleton\">Загрузка…</div><!--/$-->\
             <p>После статьи</p></main>\
             <div hidden id=\"S:10\"><p>Текст статьи из потока</p></div>\
             <script>$RC=function(b,c){};$RC(\"B:17\",\"S:10\")</script></body>",
        );
        unstream(&doc);
        let body = doc.select("main").html().to_string();
        assert!(body.contains("Текст статьи из потока"), "{body}");
        assert!(!body.contains("Загрузка"), "{body}");
        assert!(
            body.find("Текст статьи").unwrap() < body.find("После статьи").unwrap(),
            "{body}"
        );
        assert!(doc.select("[hidden]").is_empty());
    }

    /// `$RS` ставит кусок на место заглушки `P:…`; вызов без такой формы
    /// (определение функции) и чужие идентификаторы ничего не трогают.
    #[test]
    fn a_streamed_segment_replaces_its_placeholder() {
        let doc = Document::from(
            "<body><main><template id=\"P:2\"></template></main>\
             <div hidden id=\"S:2\"><p>Кусок</p></div>\
             <div hidden id=\"S:9\"><p>Ничей</p></div>\
             <script>$RS=function(a,b){};$RS(\"S:2\",\"P:2\");$RS(x,\"P:9\")</script></body>",
        );
        unstream(&doc);
        assert_eq!(doc.select("main").text().trim(), "Кусок");
        assert!(doc.select("template").is_empty());
        assert_eq!(doc.select("[hidden]").text().trim(), "Ничей");
    }

    /// Весь путь: статья, отданная потоком, доезжает до читателя
    /// (у Anadolu от неё оставался один лид).
    #[test]
    fn a_streamed_article_is_extracted() {
        let text = TEXT;
        let page = format!(
            "<html><body><article><h1>Эрроу</h1><p>Лид статьи.</p>\
             <!--$?--><template id=\"B:0\"></template><div></div><!--/$--></article>\
             <div hidden id=\"S:0\"><p>{text}</p><p>{text}</p><p>{text}</p></div>\
             <script>$RC(\"B:0\",\"S:0\")</script></body></html>"
        );
        let article = extract(&page, "https://example.org/post").unwrap();
        assert!(
            article.content_html.contains("Кеннет Эрроу"),
            "{}",
            article.content_html
        );
    }

    fn ld(json: &str) -> String {
        format!("<script type=\"application/ld+json\">{json}</script>")
    }

    /// До `gjson` доходит только целый JSON-LD: обрезанный `\u` перед
    /// русской буквой ронял процесс. Целое объявление и объявление
    /// в CDATA остаются.
    #[test]
    fn broken_json_ld_never_reaches_readability() {
        let whole = r#"{"@type":"NewsArticle","headline":"\u041f\u043e\u0434"}"#;
        let broken = r#"{"@type":"NewsArticle","headline":"\u041f\u044ж"}"#;
        let doc = Document::from(format!(
            "<head>{}{}<script type=\"application/ld+json\"><![CDATA[{whole}]]></script></head>",
            ld(whole),
            ld(broken),
        ));
        drop_broken_ld(&doc);
        let left: Vec<String> = doc
            .select("script")
            .nodes()
            .iter()
            .map(|node| node.text().to_string())
            .collect();
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(left.iter().all(|text| !text.contains('ж')), "{left:?}");
    }

    /// Страница объявила себя статьёй — одной, с тем же заголовком и не
    /// на корне сайта. Тип бывает строкой и массивом, объявление — в `@graph`.
    #[test]
    fn a_page_claims_the_article_it_carries() {
        let claims = |head: &str, url: &str, title: &str| {
            claims_article(&Document::from(format!("<head>{head}</head>")), url, title).is_some()
        };
        let news = ld(r#"{"@type":"NewsArticle","headline":"“Tiene talento, pero carencias”"}"#);
        let post = "https://e.com/2026/10/09/post";
        assert!(claims(
            &news,
            post,
            "Tiene talento, pero carencias | El Comercio"
        ));
        assert!(!claims(&news, post, "Совсем другой заголовок"));
        // Главная объявляет себя статьёй с именем сайта — не верим.
        assert!(!claims(
            &news,
            "https://e.com/",
            "Tiene talento, pero carencias"
        ));
        let graph = ld(
            r#"{"@graph":[{"@type":"WebPage","name":"x"},{"@type":["ReportageNewsArticle"],"headline":"Nuevo giro"}]}"#,
        );
        assert!(claims(&graph, post, "Nuevo giro"));
        // Анонсы главной — по объявлению на каждый: это не одна статья.
        let many = format!(
            "{}{}",
            ld(r#"{"@type":"NewsArticle","headline":"Nuevo giro"}"#),
            ld(r#"{"@type":"NewsArticle","headline":"Otra noticia"}"#)
        );
        assert!(!claims(&many, post, "Nuevo giro"));
        // Один и тот же заголовок дважды (i повторяет объявление, и в одном
        // тире записано сущностью) — одна статья.
        let twice = format!(
            "{news}{}",
            ld(r#"{"@type":"NewsArticle","headline":"“Tiene talento &#8211; pero carencias”"}"#)
        );
        assert!(claims(&twice, post, "Tiene talento, pero carencias"));
        // Битый JSON и чужой тип — не объявление.
        assert!(!claims(&ld("{\"@type\":"), post, "Nuevo giro"));
        assert!(!claims(
            &ld(r#"{"@type":"VideoObject","name":"Nuevo giro"}"#),
            post,
            "Nuevo giro"
        ));
    }

    /// Начало статьи между `<h1>` и первым взятым абзацем возвращается
    /// перед ним, в своём порядке, с подзаголовком (BBC). Спонсоры в той же
    /// обёртке, но своим классом, и анонс-ссылка — нет. Без объявления
    /// статьи граница прежняя.
    #[test]
    fn the_lost_lede_above_the_first_paragraph_comes_back() {
        let source = Document::from(
            "<body><article><h1>Обзор диагнозов</h1>\
             <div class=\"text\"><p class=\"sponsors\">Спасибо спонсорам: Анна, Борис, Вера, Глеб, Дина, Егор, Жанна</p></div>\
             <div class=\"text\"><p class=\"par\">Лид статьи, ради которого её и открыли, в нём главное</p>\
             <p class=\"par\">Второй абзац начала, он тоже пропадал вместе с лидом</p>\
             <p class=\"par\"><a href=\"/subscribe\">Подпишитесь на рассылку и получайте новости каждое утро</a></p></div>\
             <h2>Долгое ожидание</h2>\
             <div class=\"text\"><p class=\"par\">Первый абзац, который взяло извлечение, середина статьи</p>\
             <p class=\"par\">Последний абзац статьи, на котором она заканчивается тут</p></div>\
             </article></body>",
        );
        let content = "<div id=\"readability-page-1\">\
             <p class=\"par\">Первый абзац, который взяло извлечение, середина статьи</p>\
             <p class=\"par\">Последний абзац статьи, на котором она заканчивается тут</p>\
             </div>";

        let restored =
            restore(&source, content, "https://e.com/a", "Обзор диагнозов", true).expect("ничего");
        let at = |text: &str| {
            restored
                .find(text)
                .unwrap_or_else(|| panic!("нет «{text}»: {restored}"))
        };
        assert!(at("Лид статьи") < at("Второй абзац начала"));
        assert!(at("Второй абзац начала") < at("Долгое ожидание"));
        assert!(at("Долгое ожидание") < at("Первый абзац, который взяло"));
        assert!(!restored.contains("спонсорам"), "{restored}");
        assert!(!restored.contains("Подпишитесь"), "{restored}");

        assert!(
            restore(
                &source,
                content,
                "https://e.com/a",
                "Обзор диагнозов",
                false
            )
            .is_none()
        );
    }

    /// На странице буква висит отдельно, а без CSS выходило «D er Krieg».
    #[test]
    fn a_drop_cap_joins_its_word() {
        let doc = Document::from(
            "<p><span class=\"initial-letter-outer\"><span class=\"initial-letter\">D</span></span> \
             <span>er Krieg</span></p>",
        );
        drop_caps(&doc);
        assert_eq!(doc.select("p").text().as_ref(), "Der Krieg");
    }

    #[test]
    fn a_letter_before_a_capital_is_a_word() {
        let html = "<p><span class=\"dropcap\">A</span> Word</p>";
        let doc = Document::from(html);
        drop_caps(&doc);
        assert_eq!(doc.select("p").text().as_ref(), "A Word");
    }

    /// BBC: «Самое популярное» посреди статьи, для скринридера с «перепрыгнуть».
    #[test]
    fn a_block_the_page_offers_to_skip_goes() {
        let doc = Document::from(
            "<article><p>Before.</p><section><div><a href=\"#end-of-recommendations\">Skip</a>\
             <ul><li>Teaser</li></ul><p id=\"end-of-recommendations\">End of it</p></div></section>\
             <p>After.</p></article>",
        );
        skipped_blocks(&doc);
        assert_eq!(doc.select("article").text().as_ref(), "Before.After.");
    }

    /// SZ так зовёт шапку всего сайта: цель лежит вне ближних предков.
    #[test]
    fn a_skip_link_to_elsewhere_removes_nothing() {
        let doc = Document::from(
            "<header><div><a href=\"#end-of-header\">Zum Inhalt</a></div></header>\
             <main><p id=\"end-of-header\">Text</p></main>",
        );
        skipped_blocks(&doc);
        assert!(doc.select("a").exists());
    }

    /// fasterthanli.me: JPEG XL в `src`, WebP рядом, а показать мы можем только его.
    #[test]
    fn a_picture_we_cannot_read_takes_its_readable_source() {
        let doc = Document::from(
            "<picture><source type=\"image/webp\" media=\"(max-width: 400px)\" srcset=\"s.webp 1x\">\
             <source type=\"image/webp\" srcset=\"https://e.com/a.webp 1x, https://e.com/a.webp 2x\">\
             <img src=\"https://e.com/a.jxl\"></picture>",
        );
        readable_sources(&doc);
        assert_eq!(
            doc.select("img").attr("src").as_deref(),
            Some("https://e.com/a.webp")
        );
    }

    /// На wired и france24 `<source>` мельче, чем `src`: читаемый `src` не трогаем.
    #[test]
    fn a_readable_picture_keeps_its_address() {
        let doc = Document::from(
            "<picture><source type=\"image/webp\" srcset=\"https://e.com/s.webp\">\
             <img src=\"https://e.com/a.jpg\"></picture>",
        );
        readable_sources(&doc);
        assert_eq!(
            doc.select("img").attr("src").as_deref(),
            Some("https://e.com/a.jpg")
        );
    }

    /// Sphinx и Википедия: язык — на обёртке, а `<code>` внутри `<pre>` нет.
    #[test]
    fn a_language_on_the_wrapper_of_a_bare_pre_reaches_the_code() {
        for (class, language) in [
            ("highlight-python3 notranslate", "python3"),
            ("mw-highlight mw-highlight-lang-rust mw-content-ltr", "rust"),
        ] {
            let doc = Document::from(format!("<div class=\"{class}\"><pre>x = 1\n</pre></div>"));
            crate::markdown::code_in_pre(&doc);
            keep_lang(&doc);
            assert_eq!(
                doc.select("code").attr("data-lang").as_deref(),
                Some(language)
            );
        }
    }

    #[test]
    fn sphinx_default_names_no_language() {
        let doc =
            Document::from("<div class=\"highlight-default\"><pre><span>x</span>\n</pre></div>");
        crate::markdown::code_in_pre(&doc);
        keep_lang(&doc);
        assert!(doc.select("code").attr("data-lang").is_none());
    }

    /// Рассылка LWN в `<pre>`: без языка и без подсветки это текст.
    #[test]
    fn a_bare_pre_without_paint_is_text() {
        let doc = Document::from("<pre>An update for perl\n</pre>");
        crate::markdown::code_in_pre(&doc);
        keep_lang(&doc);
        assert_eq!(
            doc.select("code").attr("data-lang").as_deref(),
            Some("text")
        );
    }

    #[test]
    fn a_language_outranks_the_plain_mark() {
        let doc = Document::from("<pre class=\"language-c\">int x;\n</pre>");
        crate::markdown::code_in_pre(&doc);
        keep_lang(&doc);
        assert_eq!(doc.select("code").attr("data-lang").as_deref(), Some("c"));
    }

    #[test]
    fn an_icon_word_goes_and_a_label_stays() {
        let doc = Document::from(
            "<p><span class=\"material-icons\">chevron_left</span>Home\
             <span class=\"material-symbols-outlined\">Read more now</span></p>",
        );
        icon_words(&doc);
        assert_eq!(doc.select("p").text().as_ref(), "HomeRead more now");
    }

    #[test]
    fn a_credit_gets_its_space() {
        let doc = Document::from("<figcaption>Kyiv this week<small>Image: AP</small></figcaption>");
        spaced_credits(&doc);
        assert_eq!(
            doc.select("figcaption").text().as_ref(),
            "Kyiv this week Image: AP"
        );
    }

    /// Ars Technica: реклама режет статью на части в разных колонках, а ниже
    /// последнего взятого абзаца `restore` раньше ничего не возвращал.
    #[test]
    fn an_article_cut_by_an_advert_goes_on_after_it() {
        let words =
            "Plain words of an article that goes on for a while, with commas, and more of them. ";
        let part = |name: &str| {
            format!(
                "<div class=\"grid\"><div class=\"post-content\"><p>{name} one. {w}</p>\
                 <p>{name} two. {w}</p><p>{name} three. {w}</p></div></div>",
                w = words.repeat(5)
            )
        };
        let html = format!(
            "<html><head><title>Cut</title></head><body><article><h1>Cut</h1>{}\
             <div class=\"ad\">Advert</div>{}\
             <div class=\"comment\"><p>A comment. {w}</p></div></article>\
             <footer><p>Footer. {w}</p></footer></body></html>",
            part("First"),
            part("Second"),
            w = words.repeat(3)
        );
        let article = extract(&html, "https://e.com/a/some-long-article-address").unwrap();
        assert!(
            article.content_html.contains("Second three."),
            "{}",
            article.content_html
        );
        assert!(
            !article.content_html.contains("A comment."),
            "{}",
            article.content_html
        );
        assert!(
            !article.content_html.contains("Footer."),
            "{}",
            article.content_html
        );
    }
}
