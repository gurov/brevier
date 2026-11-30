//! Brevier — M0. Одна строчка, которую этот этап обязан отработать:
//!
//!     brevier https://example.com/article | less

use std::io::{self, Read, Write};
use std::process::ExitCode;

use brevier::error::Error;
use brevier::fetch::{ContentKind, UserAgent};
use brevier::{Address, address, extract, fetch, markdown};

const HELP: &str = "\
brevier — a JavaScript-free reader: fetches a page, extracts the article,
prints it as Markdown (CommonMark + GFM). A feed (RSS, Atom, JSON) prints as
a list of links, and a feed that discusses one page as a thread. Hacker News,
Lobsters and Discourse forums print their threads and lists the same way.

Usage: brevier [options] <url|feed://…|gh:owner/repo|gl:owner/repo|path|brevier:history>
       brevier --check [--min <0..100>] [--badge <path>] <url>…

Options:
      --ua <honest|browser>  User-Agent to send (default: honest)
      --stdin                read the page's HTML from stdin instead of
                             fetching it; the url tells where it came from
      --raw                  skip extraction, convert the whole page
      --html                 print the extracted HTML instead of Markdown
      --links                print the article's outgoing links, one per line
      --nav                  print the site's own navigation, one link per line
      --docs                 for a repository: entry points into its
                             documentation, one per line
      --check                score the page for a scriptless reader, 0..100,
                             and say what to change; with --stdin, check HTML
                             that is not deployed yet. Takes several urls,
                             one report after another
      --min <0..100>         with --check, the pass mark: exit non-zero below
                             it (default 80), so the check can sit in CI
      --badge <path>         with --check, write an SVG badge with the score
                             (the lowest one, for several urls)
      --save                 write the article to a file instead of stdout;
                             `.md` is the text, `.zip` the text plus its
                             images (needs the `save` feature)
  -o, --output <path>        where --save puts it; without it the name comes
                             from the article's title
  -h, --help                 this text
  -V, --version              version

Exit codes: 1 bad url, 2 network, 3 http status,
            4 content type, 5 nothing extracted, 6 conversion
With --check the exit code follows the score: 0 at or above --min, 1 below it.
";

struct Args {
    url: String,
    ua: UserAgent,
    /// HTML приходит из stdin, а не из сети. Адрес при этом всё равно нужен:
    /// по нему разворачиваются относительные ссылки.
    stdin: bool,
    raw: bool,
    html: bool,
    links: bool,
    /// Навигация сайта — его меню и подвал, а не текст статьи.
    nav: bool,
    docs: bool,
    /// Проверка страницы вместо чтения: отчёт со счётом 0..100.
    check: bool,
    /// Порог для `--check`: ниже него выходим с ненулём. По умолчанию 80.
    min: u8,
    /// Ещё адреса — только для `--check`: сайт проверяют списком страниц,
    /// и CI удобнее один вызов, чем цикл.
    more: Vec<String>,
    /// Куда положить значок со счётом (`--check`). Счёт — наименьший.
    badge: Option<String>,
    /// Статья ложится на диск, а не в stdout.
    save: bool,
    /// Куда именно. Выбор читателя старше нашего предложения — и здесь,
    /// и в диалоге окна. В сборке без `save` поле не читает никто, но разбор
    /// аргументов один на обе: флаг должен внятно отвечать и там, где
    /// сохранения нет.
    #[cfg_attr(not(feature = "save"), allow(dead_code))]
    output: Option<String>,
}

enum Parsed {
    Run(Box<Args>),
    /// `--help` / `--version`: печатаем и выходим с нулём.
    Print(String),
    Usage(String),
}

fn main() -> ExitCode {
    let args = match parse_args(std::env::args().skip(1)) {
        Parsed::Run(args) => args,
        Parsed::Print(text) => return out(&text),
        Parsed::Usage(message) => {
            eprintln!("brevier: {message}\n\n{HELP}");
            return ExitCode::from(1);
        }
    };

    brevier::init_crypto();

    if args.check {
        return check_page(&args);
    }

    if args.save {
        return save_page(&args);
    }

    match run(&args) {
        Ok(text) => out(&text),
        Err(e) => {
            eprintln!("brevier: {e}");
            ExitCode::from(e.exit_code())
        }
    }
}

/// `--check`: вместо чтения — отчёт о том, что стоит между страницей и чтением.
/// Отказ доступа (403, сертификат) не роняет процесс, а становится находкой
/// со счётом 0: об этом и спрашивали. Код возврата идёт по порогу `--min`,
/// чтобы проверку можно было поставить в CI рядом с линтером.
fn check_page(args: &Args) -> ExitCode {
    use brevier::check;

    let mut reports = Vec::new();
    // Ошибка ввода (адрес не разобран, схема чужая) — не оценка страницы.
    // Остальные адреса списка всё равно проверяем, а код возврата берём
    // первой такой ошибки: она важнее порога.
    let mut failed: Option<u8> = None;
    if args.stdin {
        let html = match stdin_page(&args.url) {
            Ok(html) => html,
            Err(e) => {
                eprintln!("brevier: {e}");
                return ExitCode::from(6);
            }
        };
        reports.push(check::check_html(&html, &args.url));
    } else {
        for url in std::iter::once(&args.url).chain(&args.more) {
            match check::check(url, args.ua) {
                Ok(report) => reports.push(report),
                Err(e) => {
                    eprintln!("brevier: {e}");
                    failed.get_or_insert(e.exit_code());
                }
            }
        }
    }

    let lowest = reports.iter().map(|report| report.score).min();
    if let (Some(path), Some(score)) = (&args.badge, lowest)
        && let Err(e) = std::fs::write(path, check::badge(score))
    {
        eprintln!("brevier: cannot write the badge to {path}: {e}");
        failed.get_or_insert(7);
    }

    let code = match (failed, lowest) {
        (Some(code), _) => code,
        (None, Some(score)) if score < u32::from(args.min) => 1,
        _ => 0,
    };

    // Отчёт — в stdout, чтобы `brevier --check url | less` и запись в файл
    // работали как у всякого вывода. Код возврата отражает порог, не печать.
    // Несколько отчётов идут подряд, через черту.
    let text = reports
        .iter()
        .map(check::Report::to_markdown)
        .collect::<Vec<_>>()
        .join("\n---\n\n");
    let mut stdout = io::stdout();
    match stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Ok(()) => ExitCode::from(code),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::from(code),
        Err(e) => {
            eprintln!("brevier: {e}");
            ExitCode::from(7)
        }
    }
}

/// `--save`: статья ложится на диск, а не в stdout. Всю работу делает ядро
/// (`save::write`), сюда достаётся только выбор имени.
#[cfg(feature = "save")]
fn save_page(args: &Args) -> ExitCode {
    use std::path::PathBuf;

    let document = match document(args) {
        Ok(document) => document,
        Err(e) => {
            eprintln!("brevier: {e}");
            return ExitCode::from(e.exit_code());
        }
    };

    let path = match args.output.as_deref() {
        Some(path) => PathBuf::from(path),
        None => {
            let name = PathBuf::from(brevier::save::suggested_name(&document));
            // Имя придумали мы, а на диске уже что-то лежит: затирать чужой
            // файл молча нельзя. С `-o` такого вопроса нет — там выбрал читатель.
            if name.exists() {
                eprintln!(
                    "brevier: {} is already here; pass -o <path> to choose another name",
                    name.display()
                );
                return ExitCode::from(1);
            }
            name
        }
    };

    match brevier::save::write(&path, &document, args.ua) {
        Ok(saved) => {
            if saved.missed > 0 {
                let images = if saved.missed == 1 { "image" } else { "images" };
                eprintln!("brevier: {} {images} did not come", saved.missed);
            }
            // В stdout — только путь: по нему сохранённое подхватывает
            // следующая команда в конвейере.
            out(&format!("{}\n", saved.path.display()))
        }
        Err(e) => {
            eprintln!("brevier: {e}");
            ExitCode::from(e.exit_code())
        }
    }
}

/// Сборка без `save` — в ней и zip нет. Молчать об этом нельзя: читатель
/// просил файл, а файла не будет.
#[cfg(not(feature = "save"))]
fn save_page(_args: &Args) -> ExitCode {
    eprintln!("brevier: this build cannot save; rebuild with `--features save`");
    ExitCode::from(1)
}

/// Документ целиком — то же, что показывает окно. Тракт тот же, что у печати:
/// страница из сети, репозиторий или уже готовый HTML из stdin.
#[cfg(feature = "save")]
fn document(args: &Args) -> Result<brevier::Document, Error> {
    if args.stdin {
        return brevier::from_html(&stdin_page(&args.url)?, &args.url);
    }
    brevier::open(&address::parse(&args.url)?, args.ua)
}

/// Страница из stdin. Байтами, а не строкой: старый веб бывает в cp1251
/// и koi8-r, и сказано это в самой странице (#32), — разбирает кодировку
/// тот же `fetch::decode`, что и у страницы из сети, только без заголовка.
/// Адрес — подсказка догадке, когда страница кодировку не назвала.
fn stdin_page(url: &str) -> Result<String, Error> {
    let mut bytes = Vec::new();
    io::stdin()
        .read_to_end(&mut bytes)
        .map_err(Error::Convert)?;
    Ok(brevier::fetch::decode(
        &bytes,
        None,
        brevier::fetch::ContentKind::Html,
        url,
    ))
}

fn run(args: &Args) -> Result<String, Error> {
    // Точки входа в документацию — вопрос к репозиторию, а не к документу:
    // отвечаем на него до того, как что-то скачано и разобрано.
    if args.docs {
        let Some(Address::Repo(repo)) = direct(args) else {
            return Err(Error::BadUrl(format!("{} is not a repository", args.url)));
        };
        let mut out = String::new();
        for entry in brevier::repo::documentation(&repo, args.ua) {
            out.push_str(&format!("{}\t{}\n", entry.path, entry.title));
        }
        return Ok(out);
    }

    let text = if args.stdin {
        let html = stdin_page(&args.url)?;
        // Лента на руках идёт тем же трактом, что из сети.
        if brevier::feed::is_feed(&html) {
            feed_text(&html, &args.url)?
        } else {
            page_text(&html, &args.url, args)?
        }
    } else {
        match direct(args) {
            // Репозиторий читается своим трактом: конвертировать нечего,
            // формат родной. Работа там в другом — развернуть ссылки внутри
            // документа, которых в сыром `.md` нет. Своя страница (история)
            // идёт тем же путём и по той же причине: сети за ней нет.
            Some(address) => {
                let document = brevier::open(&address, args.ua)?;
                // Каталог без README приезжает списком ссылок. Говорим
                // об этом той же строкой и туда же, что и на вебе:
                // в stdout идёт только документ.
                if document.kind == markdown::Kind::Listing {
                    eprintln!("brevier: a list of links, not an article");
                }
                document.markdown
            }
            None => {
                // Плоский тракт чтения идёт за markdown-двойником; интроспекция
                // (`--raw`, `--html`, `--links`, `--nav`) спрашивает про сам HTML.
                let page = if args.raw || args.html || args.links || args.nav {
                    fetch::fetch(&args.url, args.ua)?
                } else {
                    fetch::readable(&args.url, args.ua)?
                };

                match page.kind {
                    // Родной формат: конвертировать нечего, трогать текст автора —
                    // тем более. Сайт отдал его сам — скажем об этом, не пачкая stdout.
                    ContentKind::Markdown => {
                        eprintln!("brevier: served as Markdown by the site");
                        page.body
                    }
                    // Простой текст markdown-ом не является — отдаём как есть.
                    ContentKind::Text => page.body,
                    ContentKind::Html => {
                        // Про сам HTML (`--raw`, `--html`, `--nav`) спрашивают
                        // без того, что страница приносит скриптом.
                        let reading = !(args.raw || args.html || args.nav);
                        // Тред, которого в странице нет (#37), — как в окне.
                        let thread = reading
                            .then(|| brevier::fetched_thread(&page.body, &page.url, args.ua))
                            .flatten();
                        match thread {
                            Some(document) => document.markdown,
                            None => {
                                // Рамка из `<noscript>` своего сайта (#68): её видит
                                // и окно, и `--nav` (оглавление mdBook), а `--raw` —
                                // нет: он про сам HTML страницы.
                                let framed = if args.raw {
                                    std::borrow::Cow::Borrowed(page.body.as_str())
                                } else {
                                    brevier::with_frames(&page.body, &page.url, args.ua)
                                };
                                let mut text = page_text(&framed, &page.url, args)?;
                                // Комментарии под статьёй (#40).
                                if reading {
                                    brevier::append_comments(
                                        &mut text, &page.body, &page.url, args.ua,
                                    );
                                }
                                text
                            }
                        }
                    }
                    // Лента — список ссылок, и `--raw`, `--html`, `--nav`
                    // про неё спросить нечего: отдаём её как читателю.
                    ContentKind::Feed => feed_text(&page.body, &page.url)?,
                }
            }
        }
    };

    if args.links {
        let mut out = markdown::links(&text).join("\n");
        out.push('\n');
        return Ok(out);
    }
    Ok(text)
}

/// Лента в том виде, в каком её печатают. Что это список, а не статья,
/// говорим в stderr — stdout остаётся документу.
fn feed_text(xml: &str, url: &str) -> Result<String, Error> {
    let document = brevier::from_feed(xml, url)?;
    if document.kind == markdown::Kind::Listing {
        eprintln!("brevier: a feed, shown as a list of links");
    } else {
        eprintln!("brevier: a discussion feed, shown as a thread");
    }
    Ok(document.markdown)
}

/// Страница в том виде, в каком её печатают: тракт один и для скачанного
/// тела, и для поданного в stdin. Адрес нужен и без сети — по нему
/// разворачиваются относительные ссылки и решается, что тут за документ.
fn page_text(html: &str, url: &str, args: &Args) -> Result<String, Error> {
    if args.raw {
        return markdown::from_html(html);
    }
    // Выдача поисковика разбирается своим правилом, не извлечением.
    if !args.html && !args.nav && brevier::hosts::search_query(url).is_some() {
        let document = brevier::from_search(html, url)?;
        eprintln!("brevier: search results, shown as a list of links");
        return Ok(document.markdown);
    }
    // Треды и списки площадок обсуждений — тоже своим правилом (#11), и навигацию
    // сайта `--nav` печатает ту, что покажет полка.
    if !args.html
        && let Some(document) = brevier::from_discussion(html, url)
    {
        if args.nav {
            let mut out = String::new();
            for link in &document.site {
                out.push_str(&format!("{}\t{}\n", link.address, link.title));
            }
            return Ok(out);
        }
        if document.kind == markdown::Kind::Listing {
            eprintln!("brevier: a list of links, not an article");
        }
        return Ok(document.markdown);
    }

    let article = extract::extract(html, url)?;
    if args.html {
        return Ok(article.content_html);
    }
    // Навигация сайта в статью не идёт и печатается отдельно: спрашивают
    // про неё другой вопрос.
    if args.nav {
        let mut out = String::new();
        for link in &article.site {
            out.push_str(&format!("{}\t{}\n", link.address, link.title));
        }
        return Ok(out);
    }

    let reading = markdown::from_article(&article)?;
    // Сказать, что это не статья, надо так, чтобы не испортить `| less`
    // и перенаправление в файл: в stdout идёт только документ.
    if reading.kind == markdown::Kind::Listing {
        eprintln!("brevier: a list of links, not an article");
    }
    Ok(reading.markdown)
}

/// Адрес, который ядро открывает целиком само: репозиторий, наша
/// собственная страница или локальный `.md` — окно их так и открывало,
/// а cli отправлял файл в сеть и отвечал «not a URL». `--raw` и `--html` спрашивают про извлечение
/// из веба, которого ни там, ни там нет вовсе; при них тракт всегда
/// веб-овый.
fn direct(args: &Args) -> Option<Address> {
    if args.raw || args.html {
        return None;
    }
    match address::parse(&args.url) {
        Ok(address @ (Address::Repo(_) | Address::Internal(_) | Address::File(_))) => Some(address),
        _ => None,
    }
}

/// `feed://host/path` — старая ссылка «подписаться» — это адрес ленты
/// в вебе. Приводим её здесь: веб-адрес cli отдаёт загрузке как напечатан.
fn plain_url(arg: String) -> String {
    match address::parse(&arg) {
        Ok(Address::Web(url)) if arg.starts_with("feed:") => url,
        // Не адрес — запрос (#25): `brevier "borrow checker"` ищет,
        // как искала бы адресная строка окна.
        Ok(Address::Web(url)) if brevier::hosts::search_query(&url).is_some() => url,
        _ => arg,
    }
}

/// Печать с оглядкой на `| less`: если пейджер закрыли раньше, чем мы дописали,
/// это не ошибка, а нормальный конец чтения.
fn out(text: &str) -> ExitCode {
    let text = brevier::math::exported(text);
    let mut stdout = io::stdout();
    match stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("brevier: {e}");
            ExitCode::from(7)
        }
    }
}

/// `--min` принимает число 0..100. Всё прочее — недоразумение, о котором надо
/// сказать, а не молча взять восемьдесят.
fn parse_min(value: &str) -> Result<u8, String> {
    match value.trim().parse::<u16>() {
        Ok(n) if n <= 100 => Ok(n as u8),
        _ => Err(format!("--min takes a number 0..100, got `{value}`")),
    }
}

fn parse_args(args: impl Iterator<Item = String>) -> Parsed {
    let mut url: Option<String> = None;
    let mut ua = UserAgent::default();
    let mut stdin = false;
    let mut raw = false;
    let mut html = false;
    let mut links = false;
    let mut nav = false;
    let mut docs = false;
    let mut check = false;
    let mut min: u8 = 80;
    let mut min_set = false;
    let mut more: Vec<String> = Vec::new();
    let mut badge: Option<String> = None;
    let mut save = false;
    let mut output: Option<String> = None;

    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Parsed::Print(HELP.to_owned()),
            "-V" | "--version" => {
                return Parsed::Print(format!("brevier {}\n", env!("CARGO_PKG_VERSION")));
            }
            "--stdin" => stdin = true,
            "--raw" => raw = true,
            "--html" => html = true,
            "--links" => links = true,
            "--nav" => nav = true,
            "--docs" => docs = true,
            "--check" => check = true,
            "--min" => match args.next().as_deref().map(parse_min) {
                Some(Ok(value)) => {
                    min = value;
                    min_set = true;
                }
                Some(Err(message)) => return Parsed::Usage(message),
                None => return Parsed::Usage("--min needs a number 0..100".to_owned()),
            },
            _ if arg.starts_with("--min=") => match parse_min(&arg["--min=".len()..]) {
                Ok(value) => {
                    min = value;
                    min_set = true;
                }
                Err(message) => return Parsed::Usage(message),
            },
            "--badge" => match args.next() {
                Some(path) => badge = Some(path),
                None => return Parsed::Usage("--badge needs a path".to_owned()),
            },
            _ if arg.starts_with("--badge=") => {
                badge = Some(arg["--badge=".len()..].to_owned());
            }
            "--save" => save = true,
            "-o" | "--output" => match args.next() {
                Some(path) => output = Some(path),
                None => return Parsed::Usage("-o needs a path".to_owned()),
            },
            _ if arg.starts_with("--output=") => {
                output = Some(arg["--output=".len()..].to_owned());
            }
            "--ua" => match args.next() {
                Some(value) => match UserAgent::parse(&value) {
                    Some(parsed) => ua = parsed,
                    None => return Parsed::Usage(format!("unknown user agent `{value}`")),
                },
                None => return Parsed::Usage("--ua needs a value".to_owned()),
            },
            _ if arg.starts_with("--ua=") => match UserAgent::parse(&arg["--ua=".len()..]) {
                Some(parsed) => ua = parsed,
                None => return Parsed::Usage(format!("unknown user agent `{arg}`")),
            },
            _ if arg.starts_with('-') && arg != "-" => {
                return Parsed::Usage(format!("unknown option `{arg}`"));
            }
            _ if url.is_none() => url = Some(plain_url(arg)),
            _ => more.push(plain_url(arg)),
        }
    }

    // Списком проверяют сайт; читают и сохраняют — по одной странице,
    // а из stdin приходит одна страница по определению.
    if let Some(extra) = more.first()
        && (!check || stdin)
    {
        return Parsed::Usage(format!("only one url at a time, got `{extra}` too"));
    }

    // Точки входа ищутся в репозитории, а в stdin приходит страница:
    // вопросы разные, и молча предпочесть один другому нельзя.
    if stdin && docs {
        return Parsed::Usage("--docs asks a repository, not stdin".to_owned());
    }
    // Сохранение отдаёт статью, а эти флаги спрашивают про другое — что
    // внутри страницы до конвертации, куда она ведёт, что в репозитории.
    // Молча предпочесть одно другому нельзя.
    if save && (raw || html || links || nav || docs) {
        return Parsed::Usage(
            "--save writes the article; --raw, --html, --links, --nav and --docs ask other questions"
                .to_owned(),
        );
    }
    if output.is_some() && !save {
        return Parsed::Usage(
            "-o says where to write, but nothing is being written: add --save".to_owned(),
        );
    }
    // Проверка спрашивает «читается ли эта страница», а эти флаги — что внутри
    // неё, куда она ведёт, что в репозитории, куда её сохранить. Не смешиваем.
    if check && (raw || html || links || nav || docs || save) {
        return Parsed::Usage(
            "--check scores the page; --raw, --html, --links, --nav, --docs and --save ask other questions"
                .to_owned(),
        );
    }
    // Порог без проверки ничего не значит.
    if min_set && !check {
        return Parsed::Usage("--min is the pass mark for --check; add --check".to_owned());
    }
    if badge.is_some() && !check {
        return Parsed::Usage("--badge shows the score of --check; add --check".to_owned());
    }

    match url {
        // Адрес обязателен и при `--stdin`: сеть он не трогает, но без него
        // относительные ссылки страницы разворачивать не во что.
        Some(url) => Parsed::Run(Box::new(Args {
            url,
            ua,
            stdin,
            raw,
            html,
            links,
            nav,
            docs,
            check,
            min,
            more,
            badge,
            save,
            output,
        })),
        None => Parsed::Usage("no url given".to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Parsed {
        parse_args(args.iter().map(|s| (*s).to_owned()))
    }

    #[test]
    fn url_and_flags() {
        let Parsed::Run(args) = parse(&["--ua", "browser", "--raw", "https://e.com/a"]) else {
            panic!("не разобралось");
        };
        assert_eq!(args.url, "https://e.com/a");
        assert_eq!(args.ua, UserAgent::Browser);
        assert!(args.raw && !args.html);
    }

    #[test]
    fn ua_defaults_to_honest() {
        let Parsed::Run(args) = parse(&["https://e.com/a"]) else {
            panic!("не разобралось");
        };
        assert_eq!(args.ua, UserAgent::Honest);
    }

    #[test]
    fn html_comes_from_stdin_but_the_url_is_still_needed() {
        let Parsed::Run(args) = parse(&["--stdin", "https://e.com/a"]) else {
            panic!("не разобралось");
        };
        assert!(args.stdin);
        assert_eq!(args.url, "https://e.com/a");

        // Адрес нужен и здесь: по нему разворачиваются ссылки страницы.
        assert!(matches!(parse(&["--stdin"]), Parsed::Usage(_)));
        // А точки входа в документацию спрашивают репозиторий, не страницу.
        assert!(matches!(
            parse(&["--stdin", "--docs", "gh:o/n"]),
            Parsed::Usage(_)
        ));
    }

    #[test]
    fn saving_takes_a_place_to_write() {
        let Parsed::Run(args) = parse(&["--save", "-o", "/tmp/a.zip", "https://e.com/a"]) else {
            panic!("не разобралось");
        };
        assert!(args.save);
        assert_eq!(args.output.as_deref(), Some("/tmp/a.zip"));

        let Parsed::Run(args) = parse(&["--save", "--output=a.md", "https://e.com/a"]) else {
            panic!("не разобралось");
        };
        assert_eq!(args.output.as_deref(), Some("a.md"));

        // Без `-o` имя берётся из заголовка статьи — это не ошибка.
        let Parsed::Run(args) = parse(&["--save", "https://e.com/a"]) else {
            panic!("не разобралось");
        };
        assert!(args.save && args.output.is_none());
    }

    #[test]
    fn saving_answers_a_different_question_than_the_printing_flags() {
        assert!(matches!(
            parse(&["--save", "--html", "https://e.com/a"]),
            Parsed::Usage(_)
        ));
        assert!(matches!(
            parse(&["--save", "--docs", "gh:o/n"]),
            Parsed::Usage(_)
        ));
        // Место для записи без самой записи — тоже недоразумение.
        assert!(matches!(
            parse(&["-o", "a.md", "https://e.com/a"]),
            Parsed::Usage(_)
        ));
        assert!(matches!(parse(&["--save", "-o"]), Parsed::Usage(_)));
    }

    #[test]
    fn url_is_required() {
        assert!(matches!(parse(&["--raw"]), Parsed::Usage(_)));
        assert!(matches!(
            parse(&["--ua=nonsense", "https://e.com"]),
            Parsed::Usage(_)
        ));
    }

    #[test]
    fn check_takes_a_threshold_and_reads_stdin() {
        let Parsed::Run(args) = parse(&["--check", "--min", "70", "https://e.com/a"]) else {
            panic!("не разобралось");
        };
        assert!(args.check);
        assert_eq!(args.min, 70);

        // Порог по умолчанию восемьдесят.
        let Parsed::Run(args) = parse(&["--check", "https://e.com/a"]) else {
            panic!("не разобралось");
        };
        assert_eq!(args.min, 80);

        // `--check --stdin` — проверка ещё не выложенного HTML.
        let Parsed::Run(args) = parse(&["--check", "--stdin", "https://e.com/a"]) else {
            panic!("не разобралось");
        };
        assert!(args.check && args.stdin);
    }

    #[test]
    fn check_answers_a_different_question_than_the_other_flags() {
        assert!(matches!(
            parse(&["--check", "--html", "https://e.com/a"]),
            Parsed::Usage(_)
        ));
        assert!(matches!(
            parse(&["--check", "--save", "https://e.com/a"]),
            Parsed::Usage(_)
        ));
        // Порог без проверки — недоразумение.
        assert!(matches!(
            parse(&["--min", "70", "https://e.com/a"]),
            Parsed::Usage(_)
        ));
        // И число должно быть числом 0..100.
        assert!(matches!(
            parse(&["--check", "--min", "200", "https://e.com/a"]),
            Parsed::Usage(_)
        ));
        // Значок — тоже про проверку.
        assert!(matches!(
            parse(&["--badge", "b.svg", "https://e.com/a"]),
            Parsed::Usage(_)
        ));
    }

    #[test]
    fn a_site_is_checked_as_a_list_of_pages() {
        let Parsed::Run(args) = parse(&[
            "--check",
            "--badge",
            "check.svg",
            "https://e.com/a",
            "https://e.com/b",
        ]) else {
            panic!("не разобралось");
        };
        assert_eq!(args.url, "https://e.com/a");
        assert_eq!(args.more, ["https://e.com/b"]);
        assert_eq!(args.badge.as_deref(), Some("check.svg"));

        // Читают по одной странице, и из stdin приходит одна.
        assert!(matches!(
            parse(&["https://e.com/a", "https://e.com/b"]),
            Parsed::Usage(_)
        ));
        assert!(matches!(
            parse(&["--check", "--stdin", "https://e.com/a", "https://e.com/b"]),
            Parsed::Usage(_)
        ));
    }
}
