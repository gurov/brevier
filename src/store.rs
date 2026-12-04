//! Что и как храним на диске.
//!
//! Решено 12 сентября 2026, подсмотрено у зрелых браузеров и упрощено
//! до того, что этому продукту действительно нужно.
//!
//! **Место — по соглашениям ОС, а не одной папкой-профилем.** Chrome
//! и Firefox держат историю, настройки и кэш в одном профиле; так сложилось
//! исторически, и держится это на том, что профилей у них много. У нас
//! профиль один, зато есть три разных судьбы у данных: историю и закладки
//! читатель бы унёс с собой, настройки правил бы руками, а кэш выбросил
//! не глядя. Поэтому раскладка обычная для настольного приложения:
//! `$XDG_DATA_HOME/brevier` (история, закладки, сессия),
//! `$XDG_CONFIG_HOME/brevier` (настройки), `$XDG_CACHE_HOME/brevier` (кэш).
//! На macOS — `~/Library/Application Support/Brevier` и `~/Library/Caches`,
//! на Windows — `%LOCALAPPDATA%\Brevier`.
//!
//! **Формат — строки, а не база.** У браузеров это SQLite, и для их объёмов
//! это правильно. Нам он стоил бы С-библиотеки в проекте, который продаёт
//! memory safety, — той же ценой мы уже отказались от `syntect`. История
//! чтения одного человека это тысячи строк, а не миллионы; дописывание
//! строки в конец файла переживает падение программы не хуже, а прочитать
//! и починить свой файл читатель может обычным редактором. Разделитель —
//! табуляция, потому что она единственная не встречается в адресах
//! и заголовках сама собой; что всё-таки встретилось — экранируем.
//!
//! **Пишет только окно.** `brevier <url> | less` — инструмент конвейера,
//! и молча писать в историю читателя он не должен; в браузерах то же
//! правило действует для headless-режима.
//!
//! Жильцов здесь двое: журнал посещённого (`history.tsv`) и сессия —
//! открытые вкладки (`session.tsv`). Формат у них один, и это то самое,
//! ради чего вопрос решался целиком: второе хранилище со своей судьбой
//! не заводится.

use crate::lang::{fill, marked, tr};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::address::Address;
use crate::outline::{Face, Type};
use crate::palette::Paper;

/// Сколько визитов держим. Chrome хранит 90 дней, Firefox — около 180;
/// мера у них времени, у нас — числа строк, потому что за размер файла
/// отвечает именно оно. Пять тысяч визитов это годы чтения и меньше
/// полумегабайта.
const KEEP: usize = 5000;

/// Сколько подсказок показываем. Больше восьми — это уже не подсказка,
/// а список, который надо читать.
pub const HINTS: usize = 8;

/// Сколько недавних страниц на начальной странице. Пять — это «где я был»,
/// узнаваемое с одного взгляда; длиннее список уже читают, и для этого
/// есть страница истории.
pub const RECENT: usize = 5;

/// Сколько знаков заголовка в строке недавнего. Блок обязан быть
/// компактным: строка на страницу, а не абзац.
const RECENT_TITLE: usize = 56;

/// Один визит: когда, куда, что там было.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visit {
    pub stamp: Stamp,
    /// Адрес в том виде, в каком его показывает строка, — он же разбирается
    /// обратно (`address::parse`), поэтому хранить разобранный вид незачем.
    pub address: String,
    pub title: String,
    /// Копия страницы в архиве (#8): путь внутри него, `хост/файл.md.lz4`.
    /// Пусто — копии нет (архив выключен, лента, давняя строка журнала).
    pub copy: String,
}

/// Подсказка адресной строки: что показать и что подставить.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    pub address: String,
    pub title: String,
    /// Сколько раз читатель сюда приходил. Видно в подсказке не будет,
    /// но по нему они и упорядочены.
    pub visits: usize,
}

/// История посещённого.
///
/// Журнал, а не таблица: визит дописывается строкой в конец. Свод
/// по адресам считается при чтении — тысячи строк это микросекунды,
/// а журнал переживает обрыв и правится руками.
#[derive(Debug, Default)]
pub struct Store {
    path: Option<PathBuf>,
    visits: Vec<Visit>,
    /// Удалось ли открыть файл на запись. Если нет, история не ведётся,
    /// и сказать об этом надо прямо — на самой странице истории.
    writable: bool,
}

impl Store {
    /// Открыть историю в обычном месте. Не получилось — работаем без неё:
    /// читалка без истории читает, а падать из-за неё нельзя.
    pub fn open() -> Self {
        match data_dir() {
            Some(dir) => Self::at(dir.join("history.tsv")),
            None => Self::default(),
        }
    }

    /// Открыть историю в названном файле. Отдельно от [`open`](Self::open)
    /// ради тестов: настоящую историю читателя они трогать не должны.
    pub fn at(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let text = fs::read_to_string(&path).unwrap_or_default();
        let mut visits: Vec<Visit> = text.lines().filter_map(parse_line).collect();

        // Журнал подрезаем при открытии, а не при каждой записи: файл растёт
        // по строчке в минуту, и переписывать его ради этого каждый раз
        // значит менять дешёвое дописывание на дорогую перезапись.
        let long = visits.len() > KEEP;
        if long {
            visits.drain(..visits.len() - KEEP);
        }

        let writable = match path.parent() {
            Some(dir) => fs::create_dir_all(dir).is_ok(),
            None => true,
        };
        let mut store = Self {
            path: Some(path),
            visits,
            writable,
        };
        if long {
            store.rewrite();
        }
        store
    }

    pub fn visits(&self) -> &[Visit] {
        &self.visits
    }

    /// Записать визит. Смещение от UTC приносит тот, кто записывает:
    /// у ядра часового пояса нет, а у окна он есть (`GLib`). Записанное
    /// смещение потом и показывает время — даже если читатель переехал
    /// или сменилось летнее время.
    pub fn record(&mut self, address: &Address, title: &str, offset: i32) {
        self.record_with(address, title, offset, None);
    }

    /// Записать визит вместе с копией из архива (#8). Копии нет — строка
    /// указывает на прежнюю копию той же страницы, если она была: страница
    /// из недельного кэша прочитана по той же копии, что и неделю назад.
    pub fn record_with(&mut self, address: &Address, title: &str, offset: i32, copy: Option<&str>) {
        // Внутренние страницы в историю не идут: список истории, стоящий
        // в списке истории, — мусор. Браузеры поступают так же со своими
        // `chrome://`.
        if matches!(address, Address::Internal(_)) {
            return;
        }
        let address = address.display();
        let copy = match copy {
            Some(copy) => copy.to_owned(),
            None => self.copy_of(&address).unwrap_or_default().to_owned(),
        };
        // Перезагрузка страницы записью не считается — ровно то же правило,
        // что и у истории вперёд-назад (`history.rs`). Кроме новой копии:
        // перечитанная на другой день страница легла в архив рядом,
        // и без своей строки уборка её бы выбросила.
        if let Some(last) = self.visits.last()
            && last.address == address
            && last.copy == copy
        {
            return;
        }
        let visit = Visit {
            stamp: Stamp::now(offset),
            // Заголовок пишет не наш код: в нём попадаются и перевод строки,
            // и двойные пробелы. В строке журнала и в строке подсказки
            // он обязан быть одной строкой.
            title: title.split_whitespace().collect::<Vec<_>>().join(" "),
            address,
            copy,
        };
        self.append(&visit);
        self.visits.push(visit);
    }

    /// Последняя копия этой страницы в архиве, если журнал её помнит.
    pub fn copy_of(&self, address: &str) -> Option<&str> {
        self.visits
            .iter()
            .rev()
            .find(|visit| visit.address == address && !visit.copy.is_empty())
            .map(|visit| visit.copy.as_str())
    }

    /// Копии, на которые указывает журнал, — их уборка архива не трогает.
    pub fn copies(&self) -> HashSet<String> {
        self.visits
            .iter()
            .filter(|visit| !visit.copy.is_empty())
            .map(|visit| visit.copy.clone())
            .collect()
    }

    /// Под каким заголовком эту страницу читали в прошлый раз.
    ///
    /// Нужен восстановленной вкладке, которую ещё не открывали: корешок
    /// обязан назвать её раньше, чем страница поедет из сети. Браузеры
    /// держат заголовок прямо в сессии; нам его хранить второй раз незачем —
    /// он уже записан в журнале.
    pub fn title_of(&self, address: &str) -> Option<&str> {
        self.visits
            .iter()
            .rev()
            .find(|visit| visit.address == address && !visit.title.is_empty())
            .map(|visit| visit.title.as_str())
    }

    /// Похожие на напечатанное адреса, лучшие сверху.
    ///
    /// Порядок как у зрелых браузеров и по тем же причинам: сначала то,
    /// что совпало с начала имени хоста (человек печатает адрес слева
    /// направо), потом совпавшее где-то внутри адреса, потом совпавшее
    /// только заголовком. Внутри разряда — куда ходили чаще, а при равном
    /// счёте позже.
    pub fn suggest(&self, typed: &str, limit: usize) -> Vec<Hint> {
        let needle = typed.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }

        let mut counts: HashMap<&str, usize> = HashMap::new();
        for visit in &self.visits {
            *counts.entry(visit.address.as_str()).or_default() += 1;
        }

        let mut best: Vec<(u8, usize, usize, Hint)> = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for (age, visit) in self.visits.iter().enumerate().rev() {
            let address = visit.address.to_lowercase();
            // Схему в сравнение не берём вовсе: её не печатают, зато буква
            // `s` из `https` иначе совпадает с половиной истории.
            let searchable = host_start(&address)
                .and_then(|start| address.get(start..))
                .unwrap_or(&address);
            let rank = if searchable.starts_with(&needle) {
                3
            } else if searchable.contains(&needle) {
                2
            } else if visit.title.to_lowercase().contains(&needle) {
                1
            } else {
                continue;
            };
            // Один адрес — одна подсказка: заголовок берём у самого свежего
            // визита, он же встретится первым.
            if !seen.insert(visit.address.as_str()) {
                continue;
            }
            let visits = counts.get(visit.address.as_str()).copied().unwrap_or(1);
            best.push((
                rank,
                visits,
                age,
                Hint {
                    address: visit.address.clone(),
                    title: visit.title.clone(),
                    visits,
                },
            ));
        }

        best.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)).then(b.2.cmp(&a.2)));
        best.into_iter()
            .take(limit)
            .map(|(.., hint)| hint)
            .collect()
    }

    /// Страница истории — обычный markdown, как всё остальное в продукте.
    ///
    /// Устроена как у браузеров: сверху свежее, записи сгруппированы по дням,
    /// у каждой время и заголовок ссылкой. Своего вида у неё нет и не нужно:
    /// markdown — внутреннее представление, а рисует его тот же отрисовщик,
    /// что и статью, поэтому история набрана той же типографикой.
    pub fn page(&self) -> String {
        let mut out = format!("# {}\n\n", tr("History"));

        if !self.writable {
            let file = self
                .path
                .as_deref()
                .map(where_it_is)
                .unwrap_or_else(|| tr("The history file").to_owned());
            out.push_str(&fill(
                tr("**History is not being saved.** {file} cannot be written."),
                &[("file", &file)],
            ));
            out.push_str("\n\n");
        }

        if self.visits.is_empty() {
            out.push_str(tr("Nothing here yet. Pages you read show up on this list."));
            out.push('\n');
            return out;
        }
        // Архив читателю — не третий список рядом с историей и закладками,
        // а «your copy» у строки этого списка и поиск по прочитанному.
        if self.visits.iter().any(|visit| !visit.copy.is_empty()) {
            out.push_str(
                "Next to a page, **your copy** is the text as you read it: it stays when \
                 the site changes or goes. **Search what you've read**, in the menu, looks \
                 through all of them.\n\n",
            );
        }

        // «Сегодня» считаем по часам последней записи: своего часового пояса
        // у ядра нет, а у визита он записан. Читатель, закрывший программу
        // вчера, увидит вчерашний день вчерашним.
        let offset = self
            .visits
            .last()
            .map(|visit| visit.stamp.offset)
            .unwrap_or(0);
        let today = Stamp::now(offset).days;

        let mut day = None;
        for visit in self.visits.iter().rev() {
            if day != Some(visit.stamp.days) {
                // Пустая строка между днями, но не перед первым: заголовок
                // страницы и так стоит через отбивку.
                if day.is_some() {
                    out.push('\n');
                }
                day = Some(visit.stamp.days);
                out.push_str(&format!("## {}\n\n", name_of_day(visit.stamp.days, today)));
            }
            let title = if visit.title.is_empty() {
                visit.address.clone()
            } else {
                visit.title.clone()
            };
            // Откуда страница, приписываем только если адрес этого не говорит
            // сам: у `gh:owner/repo` источник и адрес — одна и та же строка.
            let source = source_of(&visit.address);
            let source = if source == visit.address {
                String::new()
            } else {
                format!(" — {source}")
            };
            // Копия в архиве — ссылкой в той же строке: страница в сети
            // меняется и пропадает, а прочитанное осталось вот здесь.
            let copy = if visit.copy.is_empty() {
                String::new()
            } else {
                format!(
                    " · {}",
                    link("your copy", &crate::archive::copy_address(&visit.copy))
                )
            };
            out.push_str(&format!(
                "- {} {}{source}{copy}\n",
                visit.stamp.clock(),
                link(&title, &visit.address),
            ));
        }

        if let Some(path) = self.path.as_deref().filter(|_| self.writable) {
            out.push_str("\n---\n\n");
            out.push_str(&fill(
                tr(
                    "This list is a plain text file: {file}. Delete a line to forget one page; \
                    Settings has a button that forgets them all.",
                ),
                &[("file", &where_it_is(path))],
            ));
            out.push('\n');
        }
        out
    }

    /// Последние прочитанные страницы, свежие сверху, каждая по разу:
    /// страница, открытая за вечер дважды, — одна строка, а не две.
    pub fn recent(&self, count: usize) -> Vec<&Visit> {
        let mut seen = HashSet::new();
        self.visits
            .iter()
            .rev()
            .filter(|visit| seen.insert(visit.address.as_str()))
            .take(count)
            .collect()
    }

    /// Недавнее для начальной страницы — markdown: пять страниц строкой
    /// каждая и ссылка на всю историю последним пунктом того же списка.
    /// Отдельным абзацем она отбивалась бы от списка пустой строкой, а блок
    /// обязан быть компактным. Пусто, пока читать было нечего: на первом
    /// запуске про историю говорить незачем, и пустого заголовка не будет.
    pub fn recent_page(&self) -> String {
        let recent = self.recent(RECENT);
        if recent.is_empty() {
            return String::new();
        }
        let mut out = format!("### {}\n\n", tr("Recently read"));
        for visit in recent {
            let title = if visit.title.is_empty() {
                &visit.address
            } else {
                &visit.title
            };
            let title = crate::outline::clip(title, RECENT_TITLE);
            out.push_str(&format!("- {}\n", link(&title, &visit.address)));
        }
        out.push_str(&format!("- [{}](brevier:history)\n", tr("All history…")));
        out
    }

    /// Забыть всё прочитанное.
    ///
    /// Файл опустошаем, а не удаляем: у него уже есть место и права,
    /// а «файла нет» и «история пуста» для чтения одно и то же. Закладок
    /// и сессии это не касается — их читатель складывал руками.
    pub fn forget(&mut self) {
        self.visits.clear();
        if let Some(path) = &self.path
            && self.writable
        {
            self.writable = fs::write(path, "").is_ok();
        }
    }

    /// Дописать строку в конец журнала. Ошибку глотаем: сказать о ней
    /// есть где — на самой странице истории, — а ронять чтение нельзя.
    fn append(&mut self, visit: &Visit) {
        let Some(path) = &self.path else { return };
        if !self.writable {
            return;
        }
        let line = line_of(visit);
        let written = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|mut file| file.write_all(line.as_bytes()));
        self.writable = written.is_ok();
    }

    /// Переписать журнал целиком — после подрезки.
    fn rewrite(&mut self) {
        let Some(path) = &self.path else { return };
        if !self.writable {
            return;
        }
        let text: String = self.visits.iter().map(line_of).collect();
        self.writable = fs::write(path, text).is_ok();
    }
}

/// Строка журнала. Копия — четвёртым полем и только когда она есть:
/// строки без неё остаются такими, какими были до архива.
fn line_of(visit: &Visit) -> String {
    let mut line = format!(
        "{}\t{}\t{}",
        visit.stamp.text(),
        escape(&visit.address),
        escape(&visit.title)
    );
    if !visit.copy.is_empty() {
        line.push('\t');
        line.push_str(&escape(&visit.copy));
    }
    line.push('\n');
    line
}

/// Закладки: страницы, которые читатель отметил сам.
///
/// Хранятся тем же форматом, что и журнал, — отметка, адрес, заголовок.
/// Разница не в данных, а в том, кто их кладёт: журнал пишется сам и растёт,
/// пока его не подрежут, а закладку ставят руками, поэтому её умеют и снять.
/// Отсюда же и запись целиком вместо дописывания: закладки меняются по одной.
#[derive(Debug, Default)]
pub struct Marks {
    path: Option<PathBuf>,
    marks: Vec<Visit>,
    writable: bool,
}

impl Marks {
    pub fn open() -> Self {
        match data_dir() {
            Some(dir) => Self::at(dir.join("bookmarks.tsv")),
            None => Self::default(),
        }
    }

    pub fn at(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let text = fs::read_to_string(&path).unwrap_or_default();
        let writable = match path.parent() {
            Some(dir) => fs::create_dir_all(dir).is_ok(),
            None => true,
        };
        Self {
            marks: text.lines().filter_map(parse_line).collect(),
            path: Some(path),
            writable,
        }
    }

    pub fn marks(&self) -> &[Visit] {
        &self.marks
    }

    pub fn has(&self, address: &str) -> bool {
        self.marks.iter().any(|mark| mark.address == address)
    }

    /// Адреса закладок: их последние копии архив хранит навсегда, и «забыть
    /// всё» их не трогает.
    pub fn addresses(&self) -> HashSet<String> {
        self.marks.iter().map(|mark| mark.address.clone()).collect()
    }

    /// Отметить страницу или снять отметку. Отвечает тем, отмечена ли она
    /// теперь: на этот ответ смотрит звёздочка в панели.
    pub fn toggle(&mut self, address: &Address, title: &str, offset: i32) -> bool {
        let address = address.display();
        if self.has(&address) {
            self.marks.retain(|mark| mark.address != address);
            self.write();
            return false;
        }
        self.marks.push(Visit {
            stamp: Stamp::now(offset),
            title: title.split_whitespace().collect::<Vec<_>>().join(" "),
            address,
            copy: String::new(),
        });
        self.write();
        true
    }

    /// Страница закладок. Дней тут нет, в отличие от истории: закладку
    /// ставят не «когда-то», а «вот это»; порядок — свежие сверху.
    ///
    /// `copies` — последние копии страниц в архиве по адресу
    /// (`Archive::latest_of`). Закладка хранит свою навсегда, и это главное,
    /// чем она отличается от строки истории, — поэтому копия видна здесь же,
    /// с датой: закладка бывает старше любой строки истории.
    pub fn page(&self, copies: &HashMap<String, crate::archive::Copy>) -> String {
        let mut out = format!("# {}\n\n", tr("Bookmarks"));
        if self.marks.is_empty() {
            out.push_str(tr(
                "Nothing here yet. The star (**Ctrl+D** in the window) keeps the page \
                 you are reading; press it again to take the page off this list.",
            ));
            out.push('\n');
            return out;
        }
        if self
            .marks
            .iter()
            .any(|mark| copies.contains_key(&mark.address))
        {
            out.push_str(tr(
                "A bookmark keeps **your copy** of its page for good — the text as you \
                 last read it, even after you forget everything you have read.",
            ));
            out.push_str("\n\n");
        }
        for mark in self.marks.iter().rev() {
            let title = if mark.title.is_empty() {
                mark.address.clone()
            } else {
                mark.title.clone()
            };
            let source = source_of(&mark.address);
            let source = if source == mark.address {
                String::new()
            } else {
                format!(" — {source}")
            };
            let copy = match copies.get(&mark.address) {
                Some(copy) => format!(
                    " · {}",
                    link(
                        &fill(
                            tr("your copy from {date}"),
                            &[("date", &crate::archive::long_date(&copy.read))],
                        ),
                        &crate::archive::copy_address(&copy.path),
                    )
                ),
                None => String::new(),
            };
            out.push_str(&format!(
                "- {}{source}{copy}\n",
                link(&title, &mark.address)
            ));
        }
        if let Some(path) = self.path.as_deref().filter(|_| self.writable) {
            out.push_str("\n---\n\n");
            out.push_str(&fill(
                tr("This list is a plain text file: {file}."),
                &[("file", &where_it_is(path))],
            ));
            out.push('\n');
        }
        out
    }

    fn write(&mut self) {
        let Some(path) = &self.path else { return };
        if !self.writable {
            return;
        }
        let mut text = String::new();
        for mark in &self.marks {
            text.push_str(&format!(
                "{}\t{}\t{}\n",
                mark.stamp.text(),
                escape(&mark.address),
                escape(&mark.title)
            ));
        }
        self.writable = fs::write(path, text).is_ok();
    }
}

/// Настройки читателя — то, что решают раз и надолго.
///
/// Лежат в своей папке (`$XDG_CONFIG_HOME/brevier/settings.tsv`), потому что
/// судьба у них третья: журнал читатель унесёт с собой, кэш выбросит,
/// а настройки будет править руками. Поэтому и разбор здесь мягче — поля
/// разделяет любой пробел, а не строго табуляция: этот файл открывают
/// в редакторе чаще всех остальных.
///
/// Неизвестная строка молча пропускается, пропущенная — остаётся своим
/// умолчанием: файл настроек переживает и обновление программы, и правку
/// не той строки.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub dark: bool,
    /// Высокий контраст (#44). `None` — читатель не выбирал, и решает
    /// система, если она что-то говорит, — по той же причине, что у
    /// `shelf_width`: умолчание, записанное в файл, застыло бы выбором.
    pub high_contrast: Option<bool>,
    pub images: bool,
    /// Показывать ли полку.
    pub shelf: bool,
    /// Ширина полки. `None` — «как решила программа»: типографскую модель
    /// задаёт интерфейс, и подставлять сюда число из ядра значило бы соврать
    /// про то, кто эту ширину выбрал.
    pub shelf_width: Option<i32>,
    /// Класть ли копию каждой прочитанной страницы в архив (#8).
    pub archive: bool,
    /// Класть ли её простым `.md`, а не сжатой (#43). Выбирают в окне;
    /// телефон пишет сжатыми всегда (`archive::Form`). В файл — только
    /// `archive-files plain`.
    pub plain_archive: bool,
    /// Уезжает ли шапка телефона, пока читают (#45). Окно этого не умеет
    /// и строку не пишет. По умолчанию уезжает (мейнтейнер, 25 октября 2026);
    /// в файл — только `bar stays`.
    pub slide_bar: bool,
    /// Полный экран телефона (#60): панели системы прячутся, пока читают.
    /// Окно этого не умеет и строку не пишет. По умолчанию выключен;
    /// в файл — только `screen full`.
    pub full_screen: bool,
    /// Показывать ли заметки рядом с текстом (#42): на поле справа, а где
    /// места нет — под абзацем. Выключено — только подложка в тексте.
    /// По умолчанию показываем; в файл — только `notes hidden`.
    pub notes: bool,
    /// Набор читателя (#4). В файл пишется только то, что отличается
    /// от умолчания, — по той же причине, что у `shelf_width`: иначе наше
    /// нынешнее умолчание застыло бы в файле как выбор читателя.
    pub typography: Type,
    /// Бумага светлой темы и тёмной (#53): каждая помнит свою. В файл —
    /// только не наша: `paper sepia`, `dark-paper black`.
    pub paper: Paper,
    pub dark_paper: Paper,
    /// Листание телефона (#55): касанием края, свайпом вбок, клавишами
    /// громкости. Окно этого не умеет. Всё выключено; в файл — перечень
    /// включённого: `turn taps,swipes,keys,left-hand`.
    pub turn: Turning,
    /// Своя строка User-Agent (раздел «For developers»): строка хранится
    /// и выключенной, чтобы её не набирать заново. В файл — `user-agent`
    /// со строкой до конца строки (в ней пробелы) и `own-user-agent on`.
    pub user_agent: String,
    pub own_user_agent: bool,
    /// Что идёт на бумагу вместе со статьёй (раздел «Printing»). Телефон
    /// не печатает и строку не трогает. Всё включено; в файл — только
    /// отличие: `print` и перечень включённого.
    pub print: Printing,
    /// Язык интерфейса, выбранный читателем. `None` — как в системе. Телефон
    /// на Android 13+ строку не пишет: там выбор хранит система.
    pub language: Option<crate::lang::Lang>,
}

impl Settings {
    /// Какой строкой называться, если не `Brevier`: своя включена и не пуста.
    pub fn readers_agent(&self) -> Option<&str> {
        let agent = self.user_agent.trim();
        (self.own_user_agent && !agent.is_empty()).then_some(agent)
    }
}

/// Что печатается вместе со статьёй. Каждое — своим переключателем:
/// конспекту нужны заметки, но не адреса; чистовику — ни то ни другое.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Printing {
    /// Адреса ссылок — сносками в конце: в тексте номер, в конце адрес.
    pub links: bool,
    /// Выделения на своих местах и заметки разделом в конце.
    pub notes: bool,
    /// Колонтитулы: адрес и дата на первом листе, заголовок на остальных,
    /// номера листов внизу.
    pub running: bool,
}

impl Default for Printing {
    fn default() -> Self {
        Self {
            links: true,
            notes: true,
            running: true,
        }
    }
}

impl Printing {
    /// Слова строки `print`: что включено; `none` — ничего.
    pub fn words(self) -> String {
        let on: Vec<&str> = [
            (self.links, "links"),
            (self.notes, "notes"),
            (self.running, "running"),
        ]
        .into_iter()
        .filter_map(|(on, word)| on.then_some(word))
        .collect();
        if on.is_empty() {
            "none".to_owned()
        } else {
            on.join(",")
        }
    }

    pub fn from_words(value: &str) -> Self {
        let has = |word| value.split(',').any(|part| part.trim() == word);
        Self {
            links: has("links"),
            notes: has("notes"),
            running: has("running"),
        }
    }
}

/// Чем телефон листает страницу (#55). Каждое — своим переключателем:
/// кому касание мешает выделять, тому могут пригодиться клавиши.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Turning {
    /// Касание края текста: справа — вперёд, слева — назад.
    pub taps: bool,
    /// Свайп вбок: справа налево — вперёд.
    pub swipes: bool,
    /// Клавиши громкости: «тише» — вперёд, «громче» — назад.
    pub keys: bool,
    /// Для левой руки: стороны касания меняются местами.
    pub left_hand: bool,
    /// Зоны касания с центром и краями (#66) читателю уже показаны. Касание
    /// включили до них — центр перестал листать под пальцем, и зоны
    /// показываются один раз после обновления.
    pub zones_seen: bool,
}

impl Turning {
    /// Слова строки `turn`: что включено.
    pub fn words(self) -> Vec<&'static str> {
        [
            (self.taps, "taps"),
            (self.swipes, "swipes"),
            (self.keys, "keys"),
            (self.left_hand, "left-hand"),
            (self.zones_seen, "zones-seen"),
        ]
        .into_iter()
        .filter_map(|(on, word)| on.then_some(word))
        .collect()
    }

    pub fn from_words(value: &str) -> Self {
        let has = |word| value.split(',').any(|part| part.trim() == word);
        Self {
            taps: has("taps"),
            swipes: has("swipes"),
            keys: has("keys"),
            left_hand: has("left-hand"),
            zones_seen: has("zones-seen"),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            // Светлая по умолчанию: бумага белая, и читатель, которому нужно
            // иначе, жмёт переключатель.
            dark: false,
            high_contrast: None,
            // Читатель приходит читать статью с картинками, а не с рамками;
            // выключить их есть чем.
            images: true,
            shelf: true,
            shelf_width: None,
            // Включён по умолчанию: решено в ROADMAP. Выключить есть чем.
            archive: true,
            plain_archive: false,
            slide_bar: true,
            full_screen: false,
            notes: true,
            typography: Type::default(),
            paper: Paper::Usual,
            dark_paper: Paper::Usual,
            turn: Turning::default(),
            user_agent: String::new(),
            own_user_agent: false,
            print: Printing::default(),
            language: None,
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        match config_dir() {
            Some(dir) => Self::at(dir.join("settings.tsv")),
            None => Self::default(),
        }
    }

    pub fn save(&self) {
        if let Some(dir) = config_dir() {
            self.save_at(dir.join("settings.tsv"));
        }
    }

    /// То же, но в названном файле — отдельно ради тестов.
    pub fn at(path: impl AsRef<Path>) -> Self {
        let text = fs::read_to_string(path.as_ref()).unwrap_or_default();
        let mut settings = Self::default();
        let mut paragraphs = false;
        for line in text.lines() {
            if line.starts_with('#') {
                continue;
            }
            let mut parts = line.split_whitespace();
            let (Some(name), Some(value)) = (parts.next(), parts.next()) else {
                continue;
            };
            // Строка User-Agent — целиком, до конца строки: в ней пробелы.
            if name == "user-agent" {
                let rest = line.trim_start()[name.len()..].trim();
                if crate::fetch::valid_agent(rest) {
                    settings.user_agent = rest.to_owned();
                }
                continue;
            }
            match name {
                "theme" => settings.dark = value == "dark",
                "contrast" => {
                    settings.high_contrast = match value {
                        "high" => Some(true),
                        "usual" => Some(false),
                        _ => None,
                    }
                }
                "images" => settings.images = value == "on",
                "shelf" => settings.shelf = value == "on",
                "shelf-width" => settings.shelf_width = value.parse().ok(),
                "archive" => settings.archive = value == "on",
                "archive-files" => settings.plain_archive = value == "plain",
                "bar" => settings.slide_bar = value != "stays",
                "screen" => settings.full_screen = value == "full",
                "notes" => settings.notes = value != "hidden",
                "turn" => settings.turn = Turning::from_words(value),
                "own-user-agent" => settings.own_user_agent = value == "on",
                "print" => settings.print = Printing::from_words(value),
                "language" => settings.language = crate::lang::Lang::from_code(value),
                "face" => {
                    if let Some(face) = Face::from_name(value) {
                        settings.typography.face = face;
                    }
                }
                "size" => {
                    if let Some(size) = Type::size_from(value) {
                        settings.typography.size = size;
                    }
                }
                "measure" => {
                    if let Some(measure) = Type::measure_from(value) {
                        settings.typography.measure = measure;
                    }
                }
                "leading" => {
                    if let Some(leading) = Type::leading_from(value) {
                        settings.typography.leading = leading;
                    }
                }
                "justify" => settings.typography.justify = value == "on",
                "paper" => {
                    if let Some(paper) = Paper::from_name(value, false) {
                        settings.paper = paper;
                    }
                }
                "dark-paper" => {
                    if let Some(paper) = Paper::from_name(value, true) {
                        settings.dark_paper = paper;
                    }
                }
                "paragraphs" => {
                    if let Some(lines) = Type::paragraphs_from(value) {
                        settings.typography.paragraphs = lines;
                        paragraphs = true;
                    }
                }
                _ => {}
            }
        }
        // Файл до #59: воздух между абзацами — у готового набора свой.
        if !paragraphs {
            settings.typography = settings.typography.with_paragraphs_of_its_style();
        }
        settings
    }

    pub fn save_at(&self, path: impl AsRef<Path>) {
        let path = path.as_ref();
        if let Some(dir) = path.parent()
            && fs::create_dir_all(dir).is_err()
        {
            return;
        }
        let switch = |on: bool| if on { "on" } else { "off" };
        let mut text = String::from("# Brevier settings\n");
        text.push_str(&format!(
            "theme\t{}\nimages\t{}\nshelf\t{}\narchive\t{}\n",
            if self.dark { "dark" } else { "light" },
            switch(self.images),
            switch(self.shelf),
            switch(self.archive),
        ));
        if let Some(high) = self.high_contrast {
            text.push_str(&format!(
                "contrast\t{}\n",
                if high { "high" } else { "usual" }
            ));
        }
        if let Some(width) = self.shelf_width {
            text.push_str(&format!("shelf-width\t{width}\n"));
        }
        if self.plain_archive {
            text.push_str("archive-files\tplain\n");
        }
        if !self.slide_bar {
            text.push_str("bar\tstays\n");
        }
        if self.full_screen {
            text.push_str("screen\tfull\n");
        }
        if !self.notes {
            text.push_str("notes\thidden\n");
        }
        let turn = self.turn.words();
        if !turn.is_empty() {
            text.push_str(&format!("turn\t{}\n", turn.join(",")));
        }
        let agent = self.user_agent.trim();
        if !agent.is_empty() && crate::fetch::valid_agent(agent) {
            text.push_str(&format!("user-agent\t{agent}\n"));
        }
        if self.own_user_agent {
            text.push_str("own-user-agent\ton\n");
        }
        if let Some(language) = self.language {
            text.push_str(&format!("language\t{}\n", language.code()));
        }
        if self.print != Printing::default() {
            text.push_str(&format!("print\t{}\n", self.print.words()));
        }
        if self.paper != Paper::Usual {
            text.push_str(&format!("paper\t{}\n", self.paper.name(false)));
        }
        if self.dark_paper != Paper::Usual {
            text.push_str(&format!("dark-paper\t{}\n", self.dark_paper.name(true)));
        }
        let (chosen, usual) = (self.typography, Type::default());
        if chosen.face != usual.face {
            text.push_str(&format!("face\t{}\n", chosen.face.name()));
        }
        if chosen.size != usual.size {
            text.push_str(&format!("size\t{}\n", chosen.size));
        }
        if chosen.measure != usual.measure {
            text.push_str(&format!("measure\t{}\n", chosen.measure));
        }
        if chosen.leading != usual.leading {
            text.push_str(&format!("leading\t{}\n", chosen.leading));
        }
        if chosen.justify != usual.justify {
            text.push_str(&format!("justify\t{}\n", switch(chosen.justify)));
        }
        if chosen.paragraphs != usual.paragraphs {
            text.push_str(&format!("paragraphs\t{}\n", chosen.paragraphs_name()));
        }
        let _ = fs::write(path, text);
    }
}

/// Сколько шагов «назад» помним на вкладку. Больше полусотни не помнит
/// и сам читатель, а файл сессии должен оставаться обозримым.
const DEPTH: usize = 50;

/// Вкладка, какой её застали: весь её путь, место в этом пути и место
/// в тексте.
///
/// Хранить только текущий адрес было бы дешевле, но вернувшаяся вкладка
/// с мёртвыми «назад» и «вперёд» — это не та вкладка, которую закрыли.
/// Браузеры хранят то же самое и по той же причине.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub addresses: Vec<String>,
    /// Какой из адресов открыт сейчас.
    pub at: usize,
    /// Смещение в буфере той строки, что стояла у верхнего края. Не пиксели:
    /// они зависят от ширины окна, кегля и ступени масштаба, а смещение
    /// в тексте — ни от чего. Тем же приёмом держится место при смене
    /// масштаба (`redraw`).
    pub place: i32,
    /// Эта вкладка была впереди.
    pub current: bool,
}

/// Строка-пояснение в начале файла сессии. Файл читательский, и он должен
/// объяснять себя сам — как и журнал истории, только там формат очевиден
/// из данных, а здесь нет.
const SESSION_HEADER: &str =
    "# Brevier session: here|tab <entry you were on> <scroll offset> <addresses…>\n";

/// Что было открыто в прошлый раз.
pub fn session() -> Vec<Opened> {
    match data_dir() {
        Some(dir) => session_at(dir.join("session.tsv")),
        None => Vec::new(),
    }
}

/// Запомнить открытое.
pub fn remember(tabs: &[Opened]) {
    if let Some(dir) = data_dir() {
        remember_at(dir.join("session.tsv"), tabs);
    }
}

/// То же, но в названном файле — отдельно ради тестов, как и `Store::at`:
/// сессию читателя они трогать не должны.
pub fn session_at(path: impl AsRef<Path>) -> Vec<Opened> {
    let text = fs::read_to_string(path.as_ref()).unwrap_or_default();
    text.lines().filter_map(parse_tab).collect()
}

/// Пишется целиком: вкладок десятки, а не тысячи, и дописывать тут нечего —
/// сессия это не журнал, а слепок.
pub fn remember_at(path: impl AsRef<Path>, tabs: &[Opened]) {
    let path = path.as_ref();
    if let Some(dir) = path.parent()
        && fs::create_dir_all(dir).is_err()
    {
        return;
    }
    let mut text = String::from(SESSION_HEADER);
    for tab in tabs {
        // Вкладка без адреса — это начальная страница; запоминать в ней
        // нечего, а восстанавливать её незачем: пустая вкладка и так
        // заводится сама.
        if tab.addresses.is_empty() {
            continue;
        }
        // Хвост истории режем со стороны старого, а место пересчитываем:
        // выбросить то, на чём стоим, было бы хуже, чем забыть начало пути.
        let extra = tab.addresses.len().saturating_sub(DEPTH);
        let kept = &tab.addresses[extra..];
        let at = tab.at.saturating_sub(extra).min(kept.len() - 1);

        text.push_str(if tab.current { "here" } else { "tab" });
        text.push_str(&format!("\t{at}\t{}", tab.place.max(0)));
        for address in kept {
            text.push('\t');
            text.push_str(&escape(address));
        }
        text.push('\n');
    }
    let _ = fs::write(path, text);
}

fn parse_tab(line: &str) -> Option<Opened> {
    if line.starts_with('#') || line.trim().is_empty() {
        return None;
    }
    let mut parts = line.split('\t');
    let current = match parts.next()? {
        "here" => true,
        "tab" => false,
        _ => return None,
    };
    let at: usize = parts.next()?.parse().ok()?;
    let place: i32 = parts.next()?.parse().ok()?;
    let addresses: Vec<String> = parts.map(unescape).filter(|a| !a.is_empty()).collect();
    if addresses.is_empty() {
        return None;
    }
    Some(Opened {
        at: at.min(addresses.len() - 1),
        place: place.max(0),
        addresses,
        current,
    })
}

/// Папка, которую назвал сам интерфейс. На Android домашней папки и XDG нет:
/// место приложению выдаёт система (`Context.getFilesDir`), и узнать его
/// ядро может только от того, кто его спросил.
static HOME: OnceLock<PathBuf> = OnceLock::new();

/// Назвать папку для всего, что переживает запуск: данных, настроек
/// и кэша разом. Зовётся один раз, до первого чтения; второй вызов
/// ничего не меняет — хранилище не переезжает посреди работы.
pub fn set_home(dir: PathBuf) {
    let _ = HOME.set(dir);
}

/// Своя папка, если её назвали: интерфейсом или переменной окружения.
/// Старше всего остального — ей открывают чистый профиль, как
/// `--user-data-dir` у браузеров.
fn own_dir() -> Option<PathBuf> {
    if let Some(home) = HOME.get() {
        return Some(home.clone());
    }
    std::env::var_os("BREVIER_DATA_DIR").map(PathBuf::from)
}

/// Куда кладём то, что переживает запуск. Данные, настройки и кэш — три
/// разные папки: см. шапку модуля.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(own) = own_dir() {
        return Some(own);
    }
    place("XDG_DATA_HOME", ".local/share", "Application Support")
}

/// Где лежат настройки. Пока ими никто не пользуется — раскладку решаем
/// один раз и целиком, иначе заведётся второе хранилище со своей судьбой.
pub fn config_dir() -> Option<PathBuf> {
    if let Some(own) = own_dir() {
        return Some(own);
    }
    place("XDG_CONFIG_HOME", ".config", "Application Support")
}

/// Свои цвета читателя (#67): `colors.tsv` рядом с `settings.tsv`.
pub fn own_colors_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(crate::palette::OWN_FILE))
}

/// Перечитать свои цвета и поставить их процессу. Файла нет — своих цветов
/// нет. Зовут интерфейсы: при запуске, а окно — ещё и когда файл меняется.
pub fn load_own_colors() {
    let own = own_colors_path()
        .and_then(|path| fs::read_to_string(path).ok())
        .map(|text| crate::palette::Own::parse(&text));
    crate::palette::set_own(own);
}

/// Телефон кладёт файл своих цветов, выбранный читателем, на место: файлам
/// приложения на Android снаружи не подойти.
pub fn save_own_colors(text: &str) {
    if let Some(path) = own_colors_path() {
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        crate::cache::write_atomically(&path, text.as_bytes());
    }
    load_own_colors();
}

/// Забыть свои цвета: файл долой.
pub fn forget_own_colors() {
    if let Some(path) = own_colors_path() {
        let _ = fs::remove_file(path);
    }
    crate::palette::set_own(None);
}

/// Где лежит то, что не жалко потерять.
pub fn cache_dir() -> Option<PathBuf> {
    if let Some(own) = own_dir() {
        return Some(own);
    }
    place("XDG_CACHE_HOME", ".cache", "Caches")
}

fn place(variable: &str, under_home: &str, apple: &str) -> Option<PathBuf> {
    let name = if cfg!(target_os = "linux") {
        "brevier"
    } else {
        "Brevier"
    };

    if cfg!(target_os = "windows") {
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
        return Some(base.join(name));
    }

    if cfg!(target_os = "macos") {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        return Some(home.join("Library").join(apple).join(name));
    }

    let base = match std::env::var_os(variable) {
        Some(set) if !set.is_empty() => PathBuf::from(set),
        _ => std::env::var_os("HOME")
            .map(PathBuf::from)?
            .join(under_home),
    };
    Some(base.join(name))
}

/// Путь в том виде, в каком его показывают читателю: домашняя папка
/// сокращается тильдой, как принято в любой консоли.
pub(crate) fn where_it_is(path: &Path) -> String {
    let shown = match std::env::var_os("HOME").map(PathBuf::from) {
        Some(home) => match path.strip_prefix(&home) {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        },
        None => path.display().to_string(),
    };
    format!("`{shown}`")
}

/// Откуда страница. У браузеров в этом месте стоит домен: адрес спрятан
/// под заголовком, и без домена два одинаковых заголовка не различить.
pub(crate) fn source_of(address: &str) -> String {
    if let Some(start) = host_start(address) {
        let host = &address[start..];
        let host = host.split(['/', '?', '#']).next().unwrap_or(host);
        return host.trim_start_matches("www.").to_owned();
    }
    // Репозиторий: `gh:owner/name/path` — источник тут проект, а не хост.
    if let Some((prefix, rest)) = address.split_once(':') {
        let mut parts = rest.trim_start_matches('/').split('/');
        if let (Some(owner), Some(name)) = (parts.next(), parts.next()) {
            return format!("{prefix}:{owner}/{name}");
        }
    }
    "file".to_owned()
}

/// Где в адресе начинается имя хоста. Печатают адрес слева направо,
/// но схему при этом чаще опускают — значит совпадение «с начала»
/// считается от хоста, а не от первого знака строки.
fn host_start(address: &str) -> Option<usize> {
    address.find("://").map(|at| at + 3)
}

/// Ссылка markdown-ом. Заголовок страницы пишет не наш код, поэтому
/// квадратные скобки в нём — обычное дело, и экранировать их обязаны мы.
pub(crate) fn link(text: &str, target: &str) -> String {
    let text = text
        .replace('\\', r"\\")
        .replace('[', r"\[")
        .replace(']', r"\]");
    if target.contains(['(', ')', ' ', '<', '>']) {
        format!("[{text}](<{target}>)")
    } else {
        format!("[{text}]({target})")
    }
}

/// Как называется день. Сегодня и вчера — словами, дальше датой:
/// ровно так устроена страница истории в браузерах, и по делу — «вторник,
/// 9 сентября» ищется глазами быстрее, чем «три дня назад».
pub(crate) fn name_of_day(days: i64, today: i64) -> String {
    match today - days {
        0 => tr("Today").to_owned(),
        1 => tr("Yesterday").to_owned(),
        _ => {
            let (year, month, day) = civil_from_days(days);
            fill(
                tr("{weekday}, {date}"),
                &[
                    ("weekday", tr(WEEKDAYS[weekday_of(days)])),
                    ("date", &date_text(year, month, day)),
                ],
            )
        }
    }
}

const WEEKDAYS: [&str; 7] = [
    marked("Thursday"),
    marked("Friday"),
    marked("Saturday"),
    marked("Sunday"),
    marked("Monday"),
    marked("Tuesday"),
    marked("Wednesday"),
];

/// Дата словами: «3 December 2026», в языке интерфейса. Месяц в переводе —
/// в той форме, в какой стоит в дате (по-русски — «декабря»): отдельно
/// названия месяцев интерфейсу не нужны.
pub(crate) fn date_text(year: i64, month: u32, day: u32) -> String {
    let month = MONTHS
        .get((month as usize).wrapping_sub(1))
        .map_or("", |name| tr(name));
    fill(
        tr("{day} {month} {year}"),
        &[
            ("day", &day.to_string()),
            ("month", month),
            ("year", &year.to_string()),
        ],
    )
}

/// Месяцы по-английски: ключи перевода и разбор дат RFC 822 в ленте (`feed`).
pub(crate) const MONTHS: [&str; 12] = [
    marked("January"),
    marked("February"),
    marked("March"),
    marked("April"),
    marked("May"),
    marked("June"),
    marked("July"),
    marked("August"),
    marked("September"),
    marked("October"),
    marked("November"),
    marked("December"),
];

/// День недели. Отсчёт от эпохи: 1 января 1970 был четвергом, отсюда
/// и порядок в таблице выше.
fn weekday_of(days: i64) -> usize {
    days.rem_euclid(7) as usize
}

/// Отметка времени: местные часы плюс смещение, с которым их записали.
///
/// Хранится в виде ISO-8601 (`2026-09-12T14:23:05+03:00`) — единственный
/// формат даты, который человек читает без пособия, а разбирается он
/// подстрокой. Смещение записано в самой отметке, поэтому показ времени
/// не требует знать часовой пояс вовсе.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    /// Суток от эпохи по местным часам.
    pub days: i64,
    /// Секунд от полуночи по ним же.
    pub seconds: i32,
    /// Смещение от UTC в секундах.
    pub offset: i32,
}

impl Stamp {
    pub fn now(offset: i32) -> Self {
        let unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|since| since.as_secs() as i64)
            .unwrap_or_default();
        Self::of_unix(unix, offset)
    }

    pub fn of_unix(unix: i64, offset: i32) -> Self {
        let local = unix + offset as i64;
        Self {
            days: local.div_euclid(86_400),
            seconds: local.rem_euclid(86_400) as i32,
            offset,
        }
    }

    /// Часы и минуты — то, что видно на странице истории.
    pub fn clock(&self) -> String {
        format!("{:02}:{:02}", self.seconds / 3600, self.seconds % 3600 / 60)
    }

    /// Как отметка лежит в файле.
    pub fn text(&self) -> String {
        let (year, month, day) = civil_from_days(self.days);
        let (hour, minute, second) = (
            self.seconds / 3600,
            self.seconds % 3600 / 60,
            self.seconds % 60,
        );
        let zone = if self.offset == 0 {
            "Z".to_owned()
        } else {
            let sign = if self.offset < 0 { '-' } else { '+' };
            let away = self.offset.abs();
            format!("{sign}{:02}:{:02}", away / 3600, away % 3600 / 60)
        };
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{zone}")
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        let (date, rest) = text.split_once('T')?;
        let mut parts = date.split('-');
        let year: i64 = parts.next()?.parse().ok()?;
        let month: u32 = parts.next()?.parse().ok()?;
        let day: u32 = parts.next()?.parse().ok()?;

        let (clock, zone) = match rest.find(['Z', '+']) {
            Some(at) => rest.split_at(at),
            // Минус ищем только после часов: в самих часах его не бывает,
            // а вот в смещении он и есть половина случаев.
            None => match rest.rfind('-') {
                Some(at) => rest.split_at(at),
                None => (rest, ""),
            },
        };
        let mut clock = clock.split(':');
        let hour: i32 = clock.next()?.parse().ok()?;
        let minute: i32 = clock.next()?.parse().ok()?;
        let second: i32 = clock.next().unwrap_or("0").parse().ok()?;

        let offset = match zone {
            "" | "Z" => 0,
            away => {
                let sign = if away.starts_with('-') { -1 } else { 1 };
                let mut parts = away[1..].split(':');
                let hours: i32 = parts.next()?.parse().ok()?;
                let minutes: i32 = parts.next().unwrap_or("0").parse().ok()?;
                sign * (hours * 3600 + minutes * 60)
            }
        };

        Some(Self {
            days: days_from_civil(year, month, day),
            seconds: hour * 3600 + minute * 60 + second,
            offset,
        })
    }
}

/// Суток от эпохи по календарной дате и обратно. Алгоритм Хиннанта:
/// год начинается с марта, и високосный день тогда оказывается последним
/// днём года, а не посреди него. Своё, потому что крейт времени ради
/// двух функций в проект не едет.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = month as i64;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day as i64 - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

pub(crate) fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let months = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * months + 2) / 5 + 1) as u32;
    let month = (months + if months < 10 { 3 } else { -9 }) as u32;
    (year + i64::from(month <= 2), month, day)
}

fn parse_line(line: &str) -> Option<Visit> {
    let mut parts = line.split('\t');
    let stamp = Stamp::parse(parts.next()?)?;
    let address = unescape(parts.next()?);
    if address.is_empty() {
        return None;
    }
    Some(Visit {
        stamp,
        address,
        title: unescape(parts.next().unwrap_or_default()),
        copy: unescape(parts.next().unwrap_or_default()),
    })
}

/// Табуляция и перевод строки — разделители файла, поэтому в поле они
/// приезжают записанными, а не собой. Обратная косая уезжает первой,
/// иначе она съела бы то, что мы сами и написали.
pub(crate) fn escape(text: &str) -> String {
    text.replace('\\', r"\\")
        .replace('\t', r"\t")
        .replace('\n', r"\n")
        .replace('\r', "")
}

pub(crate) fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.chars();
    while let Some(letter) = rest.next() {
        if letter != '\\' {
            out.push(letter);
            continue;
        }
        match rest.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::{Repo, RepoHost};
    use crate::scratch::Scratch;

    fn temporary(name: &str) -> Scratch {
        Scratch::new(&format!("store-{name}"))
    }

    fn web(url: &str) -> Address {
        Address::Web(url.to_owned())
    }

    #[test]
    fn the_calendar_agrees_with_itself() {
        for (days, date) in [
            (0, (1970, 1, 1)),
            (20_708, (2026, 9, 12)),
            (-1, (1969, 12, 31)),
            (11_016, (2000, 2, 29)),
        ] {
            assert_eq!(civil_from_days(days), date, "день {days}");
            assert_eq!(
                days_from_civil(date.0, date.1, date.2),
                days,
                "дата {date:?}"
            );
        }
    }

    #[test]
    fn the_epoch_was_a_thursday() {
        assert_eq!(WEEKDAYS[weekday_of(0)], "Thursday");
        // 12 сентября 2026 — суббота, проверено календарём.
        assert_eq!(
            WEEKDAYS[weekday_of(days_from_civil(2026, 9, 12))],
            "Saturday"
        );
    }

    #[test]
    fn a_stamp_survives_the_round_trip() {
        for text in [
            "2026-09-12T14:23:05+03:00",
            "2026-01-02T00:00:00Z",
            "2026-06-30T23:59:59-07:30",
        ] {
            let stamp = Stamp::parse(text).expect(text);
            assert_eq!(stamp.text(), text);
        }
    }

    #[test]
    fn the_clock_is_local_and_the_offset_is_written_down() {
        // Один и тот же миг, записанный в двух поясах, показывает разное
        // время — и это ровно то, чего мы хотим: читатель видит свои часы.
        let moscow = Stamp::of_unix(1_757_680_980, 3 * 3600);
        let utc = Stamp::of_unix(1_757_680_980, 0);
        assert_eq!(moscow.clock(), "15:43");
        assert_eq!(utc.clock(), "12:43");
        assert_eq!(moscow.days, utc.days);
    }

    #[test]
    fn tabs_and_breaks_come_back_as_they_went() {
        let title = "A\ttitle\nwith \\ everything";
        assert_eq!(unescape(&escape(title)), title);
        assert!(!escape(title).contains('\t'));
    }

    #[test]
    fn a_visit_survives_closing_the_program() {
        let dir = temporary("visits");
        let path = dir.join("history.tsv");
        let mut store = Store::at(&path);
        store.record(
            &web("https://danluu.com/keyboard-latency/"),
            "Keyboard latency",
            0,
        );
        store.record(&web("https://sive.rs/faq"), "FAQ", 0);

        let again = Store::at(&path);
        assert_eq!(again.visits().len(), 2);
        assert_eq!(again.visits()[0].title, "Keyboard latency");
        assert_eq!(again.visits()[1].address, "https://sive.rs/faq");
    }

    #[test]
    fn reloading_the_same_page_is_not_a_second_visit() {
        let dir = temporary("reload");
        let path = dir.join("history.tsv");
        let mut store = Store::at(&path);
        store.record(&web("https://danluu.com/"), "danluu", 0);
        store.record(&web("https://danluu.com/"), "danluu", 0);
        assert_eq!(store.visits().len(), 1);

        // А вот возвращение после другой страницы — уже визит.
        store.record(&web("https://sive.rs/"), "sivers", 0);
        store.record(&web("https://danluu.com/"), "danluu", 0);
        assert_eq!(store.visits().len(), 3);
    }

    /// Строка журнала указывает на копию в архиве (#8); без копии —
    /// на прежнюю копию той же страницы. Перечитанная в другой день страница
    /// с новой копией — новая строка, даже подряд.
    #[test]
    fn a_visit_points_to_its_copy_in_the_archive() {
        let dir = temporary("copies");
        let path = dir.join("history.tsv");
        let mut store = Store::at(&path);
        let page = web("https://danluu.com/keyboard-latency/");
        store.record_with(
            &page,
            "Latency",
            0,
            Some("danluu.com/2026-10-08-latency.md.lz4"),
        );
        store.record(&web("https://sive.rs/"), "sivers", 0);
        // Из недельного кэша, без новой копии: та же копия, что и вчера.
        store.record_with(&page, "Latency", 0, None);
        assert_eq!(
            store.visits()[2].copy,
            "danluu.com/2026-10-08-latency.md.lz4"
        );
        // Подряд и с той же копией — перезагрузка; с новой — новая строка.
        store.record_with(&page, "Latency", 0, None);
        assert_eq!(store.visits().len(), 3);
        store.record_with(
            &page,
            "Latency",
            0,
            Some("danluu.com/2026-10-09-latency.md.lz4"),
        );
        assert_eq!(store.visits().len(), 4);

        let copies = store.copies();
        assert_eq!(copies.len(), 2);
        assert!(copies.contains("danluu.com/2026-10-09-latency.md.lz4"));

        // Переживает перечитывание файла, а строка без копии — как была.
        let again = Store::at(&path);
        assert_eq!(again.visits(), store.visits());
        let text = fs::read_to_string(&path).unwrap();
        let sivers = text.lines().find(|line| line.contains("sive.rs")).unwrap();
        assert_eq!(sivers.split('\t').count(), 3);
        // На странице истории копия — ссылкой рядом со страницей, и сверху
        // сказано, что это и где по ним искать.
        let page = store.page();
        assert!(page.contains("[your copy](brevier:archive/danluu.com/2026-10-09-latency.md.lz4)"));
        assert!(page.contains("**Search what you've read**"));
    }

    #[test]
    fn internal_pages_stay_out_of_the_history() {
        let dir = temporary("internal");
        let path = dir.join("history.tsv");
        let mut store = Store::at(&path);
        store.record(
            &Address::Internal(crate::address::Internal::History),
            "History",
            0,
        );
        assert!(store.visits().is_empty());
    }

    #[test]
    fn the_repository_mode_keeps_its_short_form() {
        let dir = temporary("repo");
        let path = dir.join("history.tsv");
        let mut store = Store::at(&path);
        store.record(
            &Address::Repo(Repo {
                host: RepoHost::GitHub,
                owner: "BurntSushi".to_owned(),
                name: "ripgrep".to_owned(),
                path: None,
                listing: false,
                source: None,
            }),
            "ripgrep",
            0,
        );
        assert_eq!(store.visits()[0].address, "gh:BurntSushi/ripgrep");
        assert_eq!(
            source_of(&store.visits()[0].address),
            "gh:BurntSushi/ripgrep"
        );
    }

    #[test]
    fn a_page_is_remembered_by_the_title_it_had() {
        let dir = temporary("titles");
        let path = dir.join("history.tsv");
        let mut store = Store::at(&path);
        store.record(&web("https://sive.rs/faq"), "FAQ", 0);
        store.record(&web("https://danluu.com/"), "danluu", 0);
        store.record(&web("https://sive.rs/faq"), "Frequently Asked Questions", 0);

        // Свежий заголовок старше прежнего: страницу могли переименовать.
        assert_eq!(
            store.title_of("https://sive.rs/faq"),
            Some("Frequently Asked Questions")
        );
        assert_eq!(store.title_of("https://never.test/"), None);
    }

    #[test]
    fn what_starts_with_the_host_comes_first() {
        let dir = temporary("suggest");
        let path = dir.join("history.tsv");
        let mut store = Store::at(&path);
        // Заголовком совпадает, адресом — нет.
        store.record(&web("https://example.test/1"), "Sive and the art", 0);
        // Совпадает серединой адреса.
        store.record(&web("https://mirror.test/sive.rs/faq"), "Mirror", 0);
        // Совпадает с начала хоста — это и есть то, что печатают.
        store.record(&web("https://sive.rs/faq"), "FAQ", 0);

        let hints = store.suggest("sive", HINTS);
        assert_eq!(hints.len(), 3);
        assert_eq!(hints[0].address, "https://sive.rs/faq");
        assert_eq!(hints[1].address, "https://mirror.test/sive.rs/faq");
        assert_eq!(hints[2].address, "https://example.test/1");
        assert!(store.suggest("   ", HINTS).is_empty());
    }

    #[test]
    fn the_scheme_is_not_part_of_the_search() {
        let dir = temporary("scheme");
        let path = dir.join("history.tsv");
        let mut store = Store::at(&path);
        store.record(&web("https://danluu.com/"), "danluu", 0);
        // `s` есть в «https» у каждого адреса на свете — и это не совпадение,
        // а шум: схему читатель не печатает.
        assert!(store.suggest("s", HINTS).is_empty());
        assert!(store.suggest("http", HINTS).is_empty());
        assert_eq!(store.suggest("danluu", HINTS).len(), 1);
    }

    #[test]
    fn where_you_go_often_outranks_where_you_went_once() {
        let dir = temporary("often");
        let path = dir.join("history.tsv");
        let mut store = Store::at(&path);
        for _ in 0..2 {
            store.record(&web("https://danluu.com/keyboard-latency/"), "Latency", 0);
            store.record(&web("https://danluu.com/about/"), "About", 0);
        }
        store.record(&web("https://danluu.com/keyboard-latency/"), "Latency", 0);
        store.record(&web("https://danluu.com/deconstruct-files/"), "Files", 0);

        let hints = store.suggest("danluu", HINTS);
        // Три адреса, а не шесть визитов: подсказка про адрес, а не про раз.
        assert_eq!(hints.len(), 3);
        assert_eq!(hints[0].visits, 3);
        assert_eq!(hints[0].address, "https://danluu.com/keyboard-latency/");
        assert_eq!(hints[2].address, "https://danluu.com/deconstruct-files/");
    }

    #[test]
    fn the_page_groups_by_day_and_links_every_row() {
        let dir = temporary("page");
        let path = dir.join("history.tsv");
        let mut store = Store::at(&path);
        store.record(
            &web("https://danluu.com/keyboard-latency/"),
            "Keyboard latency",
            0,
        );

        // Вчерашний визит подкладываем прямо в журнал: часы мы не двигаем.
        let today = store.visits()[0].stamp;
        store.visits.insert(
            0,
            Visit {
                stamp: Stamp {
                    days: today.days - 1,
                    seconds: 9 * 3600 + 5 * 60,
                    offset: 0,
                },
                address: "gh:BurntSushi/ripgrep".to_owned(),
                title: "ripgrep".to_owned(),
                copy: String::new(),
            },
        );

        let page = store.page();
        assert!(page.starts_with("# History\n\n## Today\n"));
        // Страницы разные и друг на друга не ссылаются: в каждую ведёт своё
        // меню, а ссылка поперёк делала из двух списков один.
        assert!(!page.contains("brevier:bookmarks"));
        assert!(page.contains("## Today"));
        assert!(page.contains("## Yesterday"));
        assert!(
            page.contains("[Keyboard latency](https://danluu.com/keyboard-latency/) — danluu.com")
        );
        // Адрес репозитория сам называет источник — приписывать его второй раз
        // незачем.
        assert!(page.contains("09:05 [ripgrep](gh:BurntSushi/ripgrep)\n"));
        // Свежее сверху, как на любой странице истории.
        assert!(page.find("## Today").unwrap() < page.find("## Yesterday").unwrap());
    }

    #[test]
    fn an_empty_history_says_so() {
        let page = Store::at(temporary("empty").join("history.tsv")).page();
        assert!(page.contains("Nothing here yet"));
    }

    #[test]
    fn brackets_in_a_title_do_not_break_the_link() {
        let dir = temporary("brackets");
        let path = dir.join("history.tsv");
        let mut store = Store::at(&path);
        store.record(&web("https://example.test/"), "Rust 1.90 [stable]", 0);
        assert!(
            store
                .page()
                .contains(r"[Rust 1.90 \[stable\]](https://example.test/)")
        );
    }

    #[test]
    fn recent_pages_are_the_freshest_each_once() {
        let dir = temporary("recent");
        let path = dir.join("history.tsv");
        let mut store = Store::at(&path);
        for (url, title) in [
            ("https://a.test/", "A"),
            ("https://b.test/", "B"),
            ("https://a.test/", "A again"),
            ("https://c.test/", ""),
            ("https://d.test/", "D"),
            ("https://e.test/", "E"),
            ("https://f.test/", "F"),
        ] {
            store.record(&web(url), title, 0);
        }
        let recent: Vec<&str> = store
            .recent(RECENT)
            .iter()
            .map(|visit| visit.address.as_str())
            .collect();
        // Пять, свежие сверху, и `a` один раз — там, где его читали последним.
        assert_eq!(
            recent,
            [
                "https://f.test/",
                "https://e.test/",
                "https://d.test/",
                "https://c.test/",
                "https://a.test/"
            ]
        );

        let page = store.recent_page();
        assert!(page.starts_with("### Recently read\n\n- [F](https://f.test/)\n"));
        // Без заголовка страница называется адресом.
        assert!(page.contains("- [https://c.test/](https://c.test/)\n"));
        assert!(page.contains("- [A again](https://a.test/)\n"));
        assert!(!page.contains("https://b.test/"));
        assert!(
            page.ends_with("- [A again](https://a.test/)\n- [All history…](brevier:history)\n")
        );
    }

    #[test]
    fn recent_pages_are_one_line_each_and_absent_on_a_first_run() {
        assert_eq!(
            Store::at(temporary("recent-none").join("history.tsv")).recent_page(),
            ""
        );

        let dir = temporary("recent-long");

        let path = dir.join("history.tsv");
        let mut store = Store::at(&path);
        let long = "A title that goes on and on, far longer than one line of the list";
        store.record(&web("https://long.test/"), long, 0);
        let page = store.recent_page();
        let line = page.lines().find(|line| line.starts_with("- ")).unwrap();
        assert!(line.contains("…](https://long.test/)"), "{line}");
        assert!(!line.contains(long));
    }

    #[test]
    fn a_title_is_always_one_line() {
        let dir = temporary("oneline");
        let path = dir.join("history.tsv");
        let mut store = Store::at(&path);
        store.record(&web("https://example.test/"), "  Two\n   lines  ", 0);
        assert_eq!(store.visits()[0].title, "Two lines");
        assert_eq!(Store::at(&path).visits()[0].title, "Two lines");
    }

    #[test]
    fn a_bookmark_goes_on_and_comes_off() {
        let dir = temporary("marks");
        let path = dir.join("bookmarks.tsv");
        let mut marks = Marks::at(&path);
        let page = web("https://danluu.com/keyboard-latency/");

        assert!(marks.toggle(&page, "Keyboard latency", 0));
        assert!(marks.has("https://danluu.com/keyboard-latency/"));
        // Пережило закрытие программы.
        assert!(Marks::at(&path).has("https://danluu.com/keyboard-latency/"));

        // Второй раз — снять: звёздочка работает в обе стороны.
        assert!(!marks.toggle(&page, "Keyboard latency", 0));
        assert!(!marks.has("https://danluu.com/keyboard-latency/"));
        assert!(Marks::at(&path).marks().is_empty());
    }

    #[test]
    fn the_bookmarks_page_lists_the_freshest_first() {
        let dir = temporary("marks-page");
        let path = dir.join("bookmarks.tsv");
        let mut marks = Marks::at(&path);
        marks.toggle(&web("https://sive.rs/faq"), "FAQ", 0);
        marks.toggle(&web("https://danluu.com/"), "danluu", 0);

        let page = marks.page(&HashMap::new());
        assert!(page.starts_with("# Bookmarks\n\n- "));
        assert!(!page.contains("brevier:history"));
        assert!(!page.contains("your copy"));
        assert!(page.find("danluu").unwrap() < page.find("FAQ").unwrap());
        assert!(
            Marks::at(temporary("no-marks").join("bookmarks.tsv"))
                .page(&HashMap::new())
                .contains("Nothing here yet")
        );

        // Копия закладки — ссылкой с датой, и сверху сказано, что она навсегда.
        let copy = crate::archive::Copy {
            path: "danluu.com/2026-10-09-danluu.md.lz4".to_owned(),
            title: "danluu".to_owned(),
            source: "https://danluu.com/".to_owned(),
            read: Stamp::of_unix(1_791_540_000, 0),
            markdown: String::new(),
        };
        let page = marks.page(&HashMap::from([(copy.source.clone(), copy)]));
        assert!(page.contains("A bookmark keeps **your copy**"), "{page}");
        assert!(
            page.contains("· [your copy from 9 October 2026](brevier:archive/danluu.com/2026-10-09-danluu.md.lz4)"),
            "{page}"
        );
        assert_eq!(page.matches("your copy from").count(), 1);
    }

    #[test]
    fn forgetting_empties_the_journal_but_leaves_the_file() {
        let dir = temporary("forget");
        let path = dir.join("history.tsv");
        let mut store = Store::at(&path);
        store.record(&web("https://danluu.com/"), "danluu", 0);
        store.forget();

        assert!(store.visits().is_empty());
        assert!(Store::at(&path).visits().is_empty());
        assert_eq!(fs::read_to_string(&path).unwrap(), "");
        // Забыли — но писать по-прежнему умеем.
        store.record(&web("https://sive.rs/"), "sivers", 0);
        assert_eq!(Store::at(&path).visits().len(), 1);
    }

    fn opened(addresses: &[&str], at: usize, place: i32, current: bool) -> Opened {
        Opened {
            addresses: addresses.iter().map(|a| (*a).to_owned()).collect(),
            at,
            place,
            current,
        }
    }

    #[test]
    fn settings_survive_the_round_trip() {
        let dir = temporary("settings");
        let path = dir.join("settings.tsv");
        let chosen = Settings {
            dark: true,
            high_contrast: Some(true),
            images: false,
            shelf: false,
            shelf_width: Some(320),
            archive: false,
            plain_archive: true,
            slide_bar: false,
            full_screen: true,
            notes: false,
            typography: Type {
                face: Face::Serif,
                size: 18.0,
                measure: 32.0,
                leading: 1.65,
                justify: true,
                paragraphs: 0.0,
            },
            paper: Paper::Sepia,
            dark_paper: Paper::Black,
            turn: Turning {
                taps: true,
                swipes: false,
                keys: true,
                left_hand: true,
                zones_seen: true,
            },
            user_agent: "Mozilla/5.0 (Android 9; Mobile; rv:128.0) Gecko/128.0 Firefox/128.0"
                .to_owned(),
            own_user_agent: true,
            print: Printing {
                links: false,
                notes: true,
                running: false,
            },
            language: Some(crate::lang::Lang::Ru),
        };
        chosen.save_at(&path);
        assert_eq!(Settings::at(&path), chosen);
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("paragraphs\tindent")
        );
        let nothing = Settings {
            print: Printing {
                links: false,
                notes: false,
                running: false,
            },
            ..Settings::default()
        };
        nothing.save_at(&path);
        assert_eq!(Settings::at(&path), nothing);
        assert!(fs::read_to_string(&path).unwrap().contains("print\tnone"));
        Settings::default().save_at(&path);
        assert!(!fs::read_to_string(&path).unwrap().contains("print"));
    }

    /// Воздух между абзацами (#59): числом или красной строкой; вне пределов —
    /// умолчание. Файл до #59 с готовым набором получает воздух этого набора,
    /// и набор горит, как горел.
    #[test]
    fn paragraph_spacing_is_read_and_older_files_keep_their_style() {
        let dir = temporary("paragraphs");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.tsv");
        fs::write(&path, "paragraphs 0.75\n").unwrap();
        assert_eq!(Settings::at(&path).typography.paragraphs, 0.75);
        fs::write(&path, "paragraphs 9\n").unwrap();
        assert_eq!(Settings::at(&path).typography, Type::USUAL);

        let book = crate::outline::STYLES[1].set;
        fs::write(
            &path,
            "face serif\nsize 18\nmeasure 34\nleading 1.45\njustify on\n",
        )
        .unwrap();
        let typography = Settings::at(&path).typography;
        assert_eq!(typography, book);
        assert_eq!(typography.style(), Some(1));
        // Свой набор остаётся своим, с воздухом по умолчанию.
        fs::write(&path, "size 18\n").unwrap();
        let own = Settings::at(&path).typography;
        assert_eq!(own.paragraphs, Type::USUAL.paragraphs);
        assert_eq!(own.style(), None);
    }

    /// Не тронутый набор в файл не пишется; вписанное руками вне пределов
    /// остаётся умолчанием.
    #[test]
    fn the_type_is_written_only_where_the_reader_chose() {
        let dir = temporary("type");
        let path = dir.join("settings.tsv");
        Settings::default().save_at(&path);
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("size") && !text.contains("face"), "{text}");
        // Шапка телефона (#45) и простые копии архива (#43) — тоже только
        // не по умолчанию.
        assert!(!text.contains("bar"), "{text}");
        assert!(!text.contains("screen"), "{text}");
        assert!(!text.contains("archive-files"), "{text}");
        assert!(!text.contains("notes"), "{text}");
        assert!(!text.contains("paper"), "{text}");

        fs::write(&path, "size 17\nmeasure 900\nface comic\nleading 1.4\n").unwrap();
        let typography = Settings::at(&path).typography;
        assert_eq!(typography.size, 17.0);
        assert_eq!(typography.measure, Type::default().measure);
        assert_eq!(typography.face, Face::Bundled);
        assert_eq!(typography.leading, 1.4);
    }

    /// Контраст, который читатель не выбирал, в файле не стоит: решает
    /// система (#44). Выбранный — стоит, в обе стороны.
    #[test]
    fn contrast_is_written_only_once_chosen() {
        let dir = temporary("contrast");
        let path = dir.join("settings.tsv");
        Settings::default().save_at(&path);
        assert!(!fs::read_to_string(&path).unwrap().contains("contrast"));
        assert_eq!(Settings::at(&path).high_contrast, None);

        let usual = Settings {
            high_contrast: Some(false),
            ..Settings::default()
        };
        usual.save_at(&path);
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("contrast\tusual\n")
        );
        assert_eq!(Settings::at(&path).high_contrast, Some(false));

        fs::write(&path, "contrast high\n").unwrap();
        assert_eq!(Settings::at(&path).high_contrast, Some(true));
        fs::write(&path, "contrast loud\n").unwrap();
        assert_eq!(Settings::at(&path).high_contrast, None);
    }

    #[test]
    fn a_missing_setting_keeps_its_default() {
        let dir = temporary("half-settings");
        let path = dir.join("settings.tsv");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Файл правят руками: пробелы вместо табуляции, незнакомая строка,
        // половина ключей отсутствует.
        fs::write(&path, "# мои настройки\ntheme dark\nloudness  11\n").unwrap();

        let settings = Settings::at(&path);
        assert!(settings.dark);
        assert_eq!(settings.images, Settings::default().images);
        assert_eq!(settings.shelf_width, None);
        // Нет файла вовсе — тоже умолчания, а не отказ.
        assert_eq!(Settings::at("/nowhere/at/all.tsv"), Settings::default());
    }

    #[test]
    fn a_session_comes_back_as_it_went() {
        let dir = temporary("session");
        let path = dir.join("session.tsv");
        let tabs = vec![
            opened(&["https://a.test/", "https://b.test/"], 1, 4200, false),
            opened(&["gh:BurntSushi/ripgrep"], 0, 0, true),
        ];
        remember_at(&path, &tabs);
        assert_eq!(session_at(&path), tabs);

        // Файл объясняет себя сам: читателю его открывать и править.
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Brevier session:"));
        assert!(text.contains("here\t0\t0\tgh:BurntSushi/ripgrep"));
    }

    #[test]
    fn an_empty_tab_is_not_worth_remembering() {
        let dir = temporary("empty-tab");
        let path = dir.join("session.tsv");
        remember_at(&path, &[opened(&[], 0, 0, true)]);
        assert!(session_at(&path).is_empty());
    }

    #[test]
    fn a_deep_history_is_cut_from_the_old_end() {
        let dir = temporary("deep");
        let path = dir.join("session.tsv");
        let addresses: Vec<String> = (0..DEPTH + 5)
            .map(|n| format!("https://example.test/{n}"))
            .collect();
        let tabs = vec![Opened {
            at: addresses.len() - 1,
            addresses,
            place: 0,
            current: true,
        }];
        remember_at(&path, &tabs);

        let back = session_at(&path);
        assert_eq!(back[0].addresses.len(), DEPTH);
        // Резали начало, а стоим по-прежнему на последней странице.
        assert_eq!(back[0].addresses[0], "https://example.test/5");
        assert_eq!(back[0].at, DEPTH - 1);
    }

    #[test]
    fn a_hand_broken_session_loses_only_the_broken_line() {
        let dir = temporary("broken-session");
        let path = dir.join("session.tsv");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            "# заголовок\nмусор\nhere\tничего\t0\thttps://a.test/\ntab\t0\t12\thttps://b.test/\n",
        )
        .unwrap();
        let back = session_at(&path);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].addresses[0], "https://b.test/");
        assert_eq!(back[0].place, 12);
    }

    #[test]
    fn a_long_log_is_trimmed_on_opening() {
        let dir = temporary("trim");
        let path = dir.join("history.tsv");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut text = String::new();
        for number in 0..KEEP + 10 {
            text.push_str(&format!(
                "2026-09-12T10:00:00Z\thttps://example.test/{number}\tpage {number}\n"
            ));
        }
        fs::write(&path, text).unwrap();

        let store = Store::at(&path);
        assert_eq!(store.visits().len(), KEEP);
        // Подрезка доехала до файла, а не осталась в памяти.
        assert_eq!(Store::at(&path).visits().len(), KEEP);
        assert_eq!(store.visits()[0].address, "https://example.test/10");
    }

    #[test]
    fn a_broken_line_does_not_take_the_file_with_it() {
        let dir = temporary("broken");
        let path = dir.join("history.tsv");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            "не отметка\tпочти\tстрока\n\n2026-09-12T10:00:00Z\thttps://example.test/\tfine\n",
        )
        .unwrap();
        let store = Store::at(&path);
        assert_eq!(store.visits().len(), 1);
        assert_eq!(store.visits()[0].title, "fine");
    }
}
