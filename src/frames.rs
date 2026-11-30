//! Рамки для читателя без скрипта (#68).
//!
//! Brevier — браузер без скрипта, и `<noscript>` по смыслу обращён к нему.
//! Но в нём по большей части мусор: пиксель Google Tag Manager (359 страниц
//! из 1045 сохранённых), стили, вторая копия меню, «включите JavaScript», —
//! поэтому целиком мы его по-прежнему не показываем. Исключение — рамка
//! со своего сайта, которую автор положил туда нарочно для таких читателей:
//! mdBook кладёт так оглавление книги (`<nav>` с `<noscript><iframe
//! src="toc.html">`, «the frame is only used as a fallback when JS is turned
//! off» — из самого `toc.html`), личный сайт — список статей вместо того,
//! что рисует скрипт. Без неё у книги Rust пуста полка, у блога — главная.
//!
//! Рамку мы приносим и ставим на её место — внутрь бывшего `<noscript>`,
//! ставшего `<div>`, со всем, что автор написал рядом: дальше её разбирает
//! общий тракт, как будто она там и была. В `<nav>` она становится
//! навигацией сайта, в тексте — текстом. Решает форма, а не сайт.
//!
//! Чего не берём, и почему:
//!
//! - **рамки вне `<noscript>`** — это видео, твиты, реклама, баннеры своего
//!   же сайта (`/banner-by-position/…`) и капчи: их показывает и браузер
//!   со скриптом, читателю статьи они не нужны;
//! - **чужой сайт** — пиксели счётчиков и чужие виджеты; и запрос
//!   на чужой сайт — это сказать ему, что ты читаешь;
//! - **спрятанное** (`display:none`, нулевой размер) — пиксели и своего
//!   сайта тоже (`ixbt.com/al/nl.html`);
//! - **рамку в рамке** — один уровень, иначе цепочка запросов без конца.
//!
//! Запрос лишний, поэтому меряется: не больше двух рамок на страницу,
//! только HTML и не больше мегабайта, и память на процесс — оглавление
//! книги одно на все её главы, и спрашивать его на каждой главе незачем.
//! Ходит в сеть — поэтому, как комментарии Хабра, зовётся из тракта сети,
//! а не из `from_html`: HTML на руках (`--stdin`) рамку не приносит.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use dom_query::{Document, NodeRef};
use url::Url;

use crate::fetch::{ContentKind, UserAgent};

/// Сколько рамок приносим на страницу: оглавление и ещё одна.
const MAX_FRAMES: usize = 2;
/// Самая большая рамка. Оглавление большой книги — десятки килобайт.
const MAX_FRAME: usize = 1024 * 1024;
/// Сколько помнить принесённую рамку и сколько рамок.
const KEEP_FOR: Duration = Duration::from_secs(10 * 60);
const KEPT: usize = 16;

/// Страница с принесёнными рамками; `None` — нечего было приносить
/// или ничего не принеслось, и страница остаётся как была.
pub fn inline(html: &str, url: &str, ua: UserAgent) -> Option<String> {
    inline_with(html, url, |frame| fetched(frame, ua))
}

/// То же с чужим способом принести рамку — ради тестов: сети в них нет.
fn inline_with(
    html: &str,
    url: &str,
    mut bring: impl FnMut(&Url) -> Option<String>,
) -> Option<String> {
    // Дёшево отсеять почти все страницы: без `<noscript>` разбирать нечего.
    if !contains_ignoring_case(html, "<noscript") {
        return None;
    }
    let base = Url::parse(url).ok()?;
    let site = site_of(&base)?;
    let doc = Document::from(html);
    let mut brought = 0;
    let mut opened: Vec<(NodeRef, String)> = Vec::new();
    for frame in doc.select("noscript iframe[src]").nodes() {
        if brought == MAX_FRAMES {
            break;
        }
        if hidden(frame) {
            continue;
        }
        let Some(target) = frame.attr("src").and_then(|src| base.join(src.trim()).ok()) else {
            continue;
        };
        if !matches!(target.scheme(), "http" | "https")
            || site_of(&target).as_deref() != Some(site.as_str())
        {
            continue;
        }
        let Some(noscript) = frame
            .ancestors_it(None)
            .find(|node| node.node_name().as_deref() == Some("noscript"))
        else {
            continue;
        };
        let Some(body) = bring(&target) else {
            continue;
        };
        frame.replace_with_html(body);
        // Переименовать — после цикла: в одном `<noscript>` бывает две рамки.
        if !opened.iter().any(|(node, _)| node.id == noscript.id) {
            opened.push((noscript, target.to_string()));
        }
        brought += 1;
    }
    for (noscript, target) in &opened {
        noscript.rename("div");
        noscript.set_attr("data-brevier-frame", target);
    }
    (brought > 0).then(|| doc.html().to_string())
}

/// Пиксель, а не рамка: спрятан стилем, атрибутом или нулевым размером.
fn hidden(frame: &NodeRef) -> bool {
    let style = frame
        .attr("style")
        .map(|style| style.to_ascii_lowercase().replace(' ', ""))
        .unwrap_or_default();
    let zero = |name: &str| {
        frame
            .attr(name)
            .is_some_and(|value| value.trim().trim_end_matches("px").trim() == "0")
    };
    frame.has_attr("hidden")
        || style.contains("display:none")
        || style.contains("visibility:hidden")
        || zero("width")
        || zero("height")
}

/// Тело рамки, готовое встать в страницу, — из памяти или из сети.
fn fetched(target: &Url, ua: UserAgent) -> Option<String> {
    static KEPT_FRAMES: Mutex<Vec<(String, Instant, Option<String>)>> = Mutex::new(Vec::new());
    let key = target.as_str().to_owned();
    if let Ok(kept) = KEPT_FRAMES.lock()
        && let Some((_, _, body)) = kept
            .iter()
            .find(|(address, at, _)| *address == key && at.elapsed() < KEEP_FOR)
    {
        return body.clone();
    }
    // Неудачу тоже помним: иначе каждая глава книги с битым оглавлением
    // спрашивала бы его заново.
    let body = crate::fetch::fetch(target.as_str(), ua)
        .ok()
        .filter(|page| page.kind == ContentKind::Html && page.body.len() <= MAX_FRAME)
        .and_then(|page| {
            let landed = Url::parse(&page.url).ok()?;
            // Перенаправило на чужой сайт — это уже не рамка автора.
            (site_of(&landed) == site_of(target)).then(|| prepared(&page.body, &landed))
        });
    if let Ok(mut kept) = KEPT_FRAMES.lock() {
        kept.retain(|(address, at, _)| *address != key && at.elapsed() < KEEP_FOR);
        if kept.len() >= KEPT {
            kept.remove(0);
        }
        kept.push((key, Instant::now(), body.clone()));
    }
    body
}

/// Тело рамки для чужой страницы: ссылки и картинки — полными адресами
/// (относительные считались от рамки, а встанут в страницу с другим
/// адресом), скрипты и стили — долой, `target` — тоже: рамки больше нет.
/// Вложенный `<noscript>` остаётся — его снимет общий тракт, рамку в рамке
/// мы не приносим.
fn prepared(html: &str, base: &Url) -> String {
    let doc = Document::from(html);
    doc.select("script, style, link, meta, iframe").remove();
    for (selector, attribute) in [("[href]", "href"), ("[src]", "src")] {
        for node in doc.select(selector).nodes() {
            if let Some(value) = node.attr(attribute)
                && let Ok(absolute) = base.join(value.trim())
            {
                node.set_attr(attribute, absolute.as_str());
            }
        }
    }
    doc.select("[target]").remove_attr("target");
    doc.select("body").inner_html().to_string()
}

fn site_of(url: &Url) -> Option<String> {
    url.host_str().map(crate::extract::site_key)
}

fn contains_ignoring_case(haystack: &str, needle: &str) -> bool {
    let needle = needle.as_bytes();
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOOK: &str = "<html><body><nav class=\"sidebar\"><noscript>\
        <iframe class=\"sidebar-iframe-outer\" src=\"toc.html\"></iframe></noscript></nav>\
        <main><h1>Installation</h1><p>Words.</p></main>\
        <noscript><iframe src=\"https://www.googletagmanager.com/ns.html?id=X\" height=\"0\" \
        width=\"0\"></iframe></noscript></body></html>";

    fn toc(url: &Url) -> Option<String> {
        assert_eq!(url.as_str(), "https://doc.example.org/book/toc.html");
        Some("<ol><li><a href=\"ch01.html\">Getting Started</a></li></ol>".to_owned())
    }

    #[test]
    fn a_frame_of_its_own_site_takes_the_place_of_its_noscript() {
        let html = inline_with(BOOK, "https://doc.example.org/book/install.html", toc).unwrap();
        assert!(
            html.contains("data-brevier-frame=\"https://doc.example.org/book/toc.html\""),
            "{html}"
        );
        assert!(html.contains("Getting Started"), "{html}");
        // Пиксель чужого сайта как был — его снимет общий тракт.
        assert!(html.contains("googletagmanager"), "{html}");
        assert!(!html.contains("sidebar-iframe-outer"), "{html}");
    }

    #[test]
    fn hidden_foreign_and_bare_frames_are_not_fetched() {
        let never = |url: &Url| -> Option<String> { panic!("fetched {url}") };
        let page = "<body><noscript><iframe src=\"/nl.html\" style=\"display: none\"></iframe>\
            </noscript><noscript><iframe src=\"https://other.org/x.html\"></iframe></noscript>\
            <noscript><iframe src=\"javascript:void(0)\"></iframe></noscript>\
            <iframe src=\"/banner.html\"></iframe></body>";
        assert_eq!(inline_with(page, "https://www.example.org/a", never), None);
        assert_eq!(
            inline_with("<p>no frames</p>", "https://example.org/", never),
            None
        );
    }

    #[test]
    fn a_subdomain_is_the_same_site_and_two_frames_are_enough() {
        let mut asked = Vec::new();
        let page = "<body><noscript><iframe src=\"https://static.example.org/a.html\"></iframe>\
            <iframe src=\"/b.html\"></iframe><iframe src=\"/c.html\"></iframe></noscript></body>";
        let html = inline_with(page, "https://www.example.org/", |url| {
            asked.push(url.to_string());
            Some(format!("<p>{}</p>", url.path()))
        })
        .unwrap();
        assert_eq!(asked.len(), 2, "{asked:?}");
        assert!(
            html.contains("/a.html") && html.contains("/b.html") && !html.contains("<p>/c.html")
        );
    }

    #[test]
    fn a_frame_body_comes_with_full_addresses_and_without_scripts() {
        let base = Url::parse("https://doc.example.org/book/toc.html").unwrap();
        let body = prepared(
            "<html><head><style>x{}</style></head><body><script>bad()</script>\
             <a href=\"ch01.html\" target=\"_parent\">One</a><img src=\"i.png\"></body></html>",
            &base,
        );
        assert!(
            body.contains("href=\"https://doc.example.org/book/ch01.html\""),
            "{body}"
        );
        assert!(
            body.contains("src=\"https://doc.example.org/book/i.png\""),
            "{body}"
        );
        assert!(
            !body.contains("target") && !body.contains("bad()") && !body.contains("x{}"),
            "{body}"
        );
    }
}
