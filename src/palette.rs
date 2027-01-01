//! Цвета страницы.
//!
//! Заданы здесь, а не взяты у темы системы, по той же причине, по которой
//! в комплекте едут гарнитуры: вид задаёт читатель, а не система. И живут
//! в ядре, а не в окне: цвет бумаги, ссылки и приглушённого текста — часть
//! типографики, и на телефоне статья обязана выглядеть той же, что на
//! десктопе.
//!
//! Бумага цвета слоновой кости, а не белая: чистый белый на экране светится,
//! а тёплый тон это свечение снимает, не трогая контраст — краска остаётся
//! почти чёрной. Тёмная тема подобрана в тот же тёплый ряд, иначе переключение
//! выглядит сменой продукта, а не света.
//!
//! Высокий контраст (#44) — второй набор рядом с обычным, а не правка
//! обычного: белая бумага и чёрная краска (в тёмной теме — наоборот), и всё
//! прочее затемнено под них так, что любой текст держит 7:1 (WCAG AAA).
//! Обычный набор держит свою планку — 4.5:1 (AA): приглушённое на слоновой
//! кости было 4.4, комментарии кода — 3.4. Обе планки сверяют тесты.
//!
//! Бумагу выбирает читатель (#53, из комментариев к статье на Хабре: слоновая
//! кость по вкусу не всем): несколько готовых тонов, а не любой цвет. Каждый
//! тон — целый набор со своей краской, ссылкой и приглушённым, и каждый
//! держит AA: с цветом из палитры это обещание пропало бы. Светлая и тёмная
//! тема помнят каждая свою бумагу. Высокий контраст — над всеми тонами.
//!
//! Свои цвета (#67) — файлом, а не палитрой в настройках: тот, кому мало
//! готовых тонов, хочет свою схему целиком (Catppuccin, Solarized), а набирать
//! семнадцать цветов по одному в окне и на телефоне — мука. Файл `colors.tsv`
//! рядом с `settings.tsv`, разделы `[light]` и `[dark]`, строка — имя и цвет;
//! каждый раздел — ещё один тон своей темы, «Your colours». Не названное
//! выводится: нейтральное (полка, подложка кода, линейки, приглушённое) —
//! смесью бумаги и краски, цветное (ссылка, подсветка кода, заметки) — из
//! нашего тона той же темы. AA своему набору мы не обещаем, но говорим, где
//! он ниже (`Own::notes`): решает читатель, а не мы. Высокий контраст —
//! по-прежнему над ним.

use crate::lang::{marked, tr};

/// Найденное поиском. Цвета одни на обе темы и оба контраста: подсветка
/// обязана читаться везде, а жёлтый маркер узнаётся без объяснений.
pub const FOUND: &str = "#f2d47e";
pub const FOUND_HERE: &str = "#f6a13c";
pub const FOUND_INK: &str = "#1c1a17";

/// Чем печатать: тема и контраст. Решает читатель — контраст, пока он сам
/// не выбрал, решает система, — и одно на все вкладки: это настройка
/// читателя, а не страницы.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Theme {
    pub dark: bool,
    /// Высокий контраст: белая бумага и чёрная краска, в тёмной теме —
    /// чёрная бумага и белая краска. Бумагу читателя перекрывает.
    pub high: bool,
    /// Бумага светлой темы (`Paper::LIGHT`).
    pub paper: Paper,
    /// Бумага тёмной темы (`Paper::DARK`).
    pub dark_paper: Paper,
}

/// Тон бумаги (#53). `Usual` — наш: слоновая кость в светлой теме, тёплый
/// тёмный в тёмной. Серый есть в обеих, у каждой свой.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Paper {
    #[default]
    Usual,
    White,
    Grey,
    Sepia,
    /// Чёрный — для экранов OLED: там чёрное не светится вовсе.
    Black,
    /// Цвета читателя из `colors.tsv` (#67); есть в выборе, пока у темы есть
    /// свой раздел в файле.
    Own,
}

impl Paper {
    pub const LIGHT: [Paper; 4] = [Paper::Usual, Paper::White, Paper::Grey, Paper::Sepia];
    pub const DARK: [Paper; 3] = [Paper::Usual, Paper::Grey, Paper::Black];

    /// Тона на выбор в этой теме: свои цвета — последними, если они есть.
    pub fn choices(dark: bool) -> Vec<Paper> {
        let mut out = if dark {
            Self::DARK.to_vec()
        } else {
            Self::LIGHT.to_vec()
        };
        if own(dark).is_some() {
            out.push(Paper::Own);
        }
        out
    }

    /// Имя в `settings.tsv` и в ответе ядра телефону.
    pub fn name(self, dark: bool) -> &'static str {
        match self {
            Paper::Usual if dark => "warm",
            Paper::Usual => "ivory",
            Paper::White => "white",
            Paper::Grey => "grey",
            Paper::Sepia => "sepia",
            Paper::Black => "black",
            Paper::Own => "own",
        }
    }

    /// Чужой теме тон не достаётся: «sepia» в тёмной — опечатка. Свои цвета
    /// читаются и без файла: сломал его на минуту — выбор не пропадает,
    /// а бумага пока наша (`colors`).
    pub fn from_name(name: &str, dark: bool) -> Option<Paper> {
        if name == "own" {
            return Some(Paper::Own);
        }
        let choices: &[Paper] = if dark { &Self::DARK } else { &Self::LIGHT };
        choices
            .iter()
            .copied()
            .find(|paper| paper.name(dark) == name)
    }

    /// Подпись в настройках.
    pub fn label(self, dark: bool) -> &'static str {
        match self {
            Paper::Usual if dark => tr("Warm"),
            Paper::Usual => tr("Ivory"),
            Paper::White => tr("White"),
            Paper::Grey => tr("Grey"),
            Paper::Sepia => tr("Sepia"),
            Paper::Black => tr("Black"),
            Paper::Own => tr("Your colours"),
        }
    }
}

/// Краски одной темы. Собраны в одном месте, потому что меняются вместе.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colors {
    pub paper: &'static str,
    pub ink: &'static str,
    /// Оглавлению отличаться можно: это не страница, а полка рядом с ней.
    pub shelf: &'static str,
    pub link: &'static str,
    pub dim: &'static str,
    /// Подложка блока кода и кода в строке.
    pub panel: &'static str,
    pub keyword: &'static str,
    pub literal: &'static str,
    pub number: &'static str,
    pub comment: &'static str,
    /// Линейки таблицы.
    pub rule: &'static str,
    /// Строка полки под глазами и строка под курсором. В ряду бумаги,
    /// а не в синем ряду темы: полка стоит вплотную к странице.
    pub chosen: &'static str,
    pub touched: &'static str,
    /// Заметка читателя (#39): подложка отмеченного и черта под тем, к чему
    /// приписаны слова. Зелёный маркер, а не жёлтый: жёлтый — найденное
    /// поиском, и одно не должно путаться с другим.
    pub note: &'static str,
    pub note_rule: &'static str,
}

pub fn colors(theme: Theme) -> Colors {
    match (theme.dark, theme.high) {
        (false, true) => HIGH_LIGHT,
        (true, true) => HIGH_DARK,
        (false, false) => match theme.paper {
            Paper::White => WHITE,
            Paper::Grey => GREY,
            Paper::Sepia => SEPIA,
            Paper::Own => own(false).unwrap_or(IVORY),
            Paper::Usual | Paper::Black => IVORY,
        },
        (true, false) => match theme.dark_paper {
            Paper::Grey => DARK_GREY,
            Paper::Black => BLACK,
            Paper::Own => own(true).unwrap_or(WARM),
            Paper::Usual | Paper::White | Paper::Sepia => WARM,
        },
    }
}

/// Имя файла своих цветов рядом с `settings.tsv`.
pub const OWN_FILE: &str = "colors.tsv";

/// Как файл своих цветов доходит до Brevier: об этом говорит его шапка.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Starter {
    /// Окно: файл лежит на своём месте, и Brevier следит за ним.
    Watched,
    /// Телефон: файл у читателя, и Brevier берёт копию, когда его выбрали.
    Chosen,
}

/// С чего начать свой файл: оба раздела с нашими цветами целиком — правь
/// то, что хочешь, остальное можно и стереть: оно выведется.
pub fn starter(taken: Starter) -> String {
    let mut out = String::from(
        "# Brevier's colours, yours to change. One colour per line: a name, then\n\
         # #rrggbb. [light] is a paper of the light theme, [dark] of the dark one;\n\
         # delete a section you do not want. A line you delete is worked out from\n\
         # the paper and the ink (shelf, panel, rule, chosen, touched, dim, comment)\n\
         # or taken from Brevier's own paper (the rest). ",
    );
    out.push_str(match taken {
        Starter::Watched => {
            "Brevier reads the file\n\
             # again whenever you save it; choose \"Your colours\" under Paper.\n"
        }
        Starter::Chosen => {
            "When it is\n\
             # ready, choose this file in Brevier: Settings, Your colours. After\n\
             # another change, choose it again.\n"
        }
    });
    for (name, c) in [("light", IVORY), ("dark", WARM)] {
        out.push_str(&format!("\n[{name}]\n"));
        let values = [
            c.paper,
            c.ink,
            c.link,
            c.dim,
            c.shelf,
            c.panel,
            c.keyword,
            c.literal,
            c.number,
            c.comment,
            c.rule,
            c.chosen,
            c.touched,
            c.note,
            c.note_rule,
        ];
        for (field, value) in FIELDS.iter().zip(values) {
            out.push_str(&format!("{field:<10} {value}\n"));
        }
    }
    out
}

/// Свои цвета, прочитанные из файла, и что о них сказать читателю.
#[derive(Debug, Clone, Default)]
pub struct Own {
    light: Option<Colors>,
    dark: Option<Colors>,
    /// Строки, которых мы не поняли, и текст ниже AA — по-английски,
    /// для настроек.
    pub notes: Vec<String>,
}

impl Own {
    /// Разбирает `colors.tsv`. Что не понято — в `notes`, остальное берётся:
    /// одна опечатка не отменяет весь набор.
    pub fn parse(text: &str) -> Own {
        let mut notes = Vec::new();
        let mut sections: [Option<Vec<(&'static str, String)>>; 2] = [None, None];
        let mut current: Option<usize> = None;
        for (number, line) in text.lines().enumerate() {
            let line = line.trim();
            let number = number + 1;
            // `#` в начале строки — примечание; цвет после имени его не путает.
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if line.starts_with('[') {
                match line.trim_matches(|c| c == '[' || c == ']').trim() {
                    "light" => current = Some(0),
                    "dark" => current = Some(1),
                    other => {
                        current = None;
                        notes.push(crate::lang::fill(
                            tr("Line {number}: “[{other}]” — the sections are [light] and [dark]."),
                            &[("number", &number.to_string()), ("other", other)],
                        ));
                    }
                }
                if let Some(at) = current {
                    sections[at].get_or_insert_with(Vec::new);
                }
                continue;
            }
            let Some(at) = current else {
                notes.push(crate::lang::fill(
                    tr("Line {number}: a colour before [light] or [dark] belongs to neither."),
                    &[("number", &number.to_string())],
                ));
                continue;
            };
            let mut words = line.split_whitespace();
            let (Some(name), Some(value)) = (words.next(), words.next()) else {
                notes.push(crate::lang::fill(
                    tr("Line {number}: a name and a colour, like “paper #1e1e2e”."),
                    &[("number", &number.to_string())],
                ));
                continue;
            };
            let Some(field) = field_name(name) else {
                notes.push(crate::lang::fill(
                    tr("Line {number}: “{name}” is not one of Brevier's colours ({names})."),
                    &[
                        ("number", &number.to_string()),
                        ("name", name),
                        ("names", &FIELDS.join(", ")),
                    ],
                ));
                continue;
            };
            let Some(hex) = hex_colour(value) else {
                notes.push(crate::lang::fill(
                    tr("Line {number}: “{value}” is not a colour; write it as #rrggbb."),
                    &[("number", &number.to_string()), ("value", value)],
                ));
                continue;
            };
            if let Some(list) = sections[at].as_mut() {
                list.retain(|(known, _)| *known != field);
                list.push((field, hex));
            }
        }
        let [light, dark] = sections;
        let light = light.map(|named| fill(&named, IVORY));
        let dark = dark.map(|named| fill(&named, WARM));
        for (theme, colors) in [("light", &light), ("dark", &dark)] {
            if let Some(colors) = colors {
                notes.extend(low_contrast(colors).into_iter().map(|(what, ratio)| {
                    crate::lang::fill(
                        tr("In [{theme}], {what} reads at {ratio}:1; 4.5:1 is the least that WCAG asks for."),
                        &[
                            ("theme", theme),
                            ("what", tr(what)),
                            ("ratio", &format!("{ratio:.1}")),
                        ],
                    )
                }));
            }
        }
        Own { light, dark, notes }
    }

    pub fn has(&self, dark: bool) -> bool {
        if dark {
            self.dark.is_some()
        } else {
            self.light.is_some()
        }
    }
}

/// Имена строк файла, в том порядке, в каком их перечисляет подсказка.
const FIELDS: [&str; 15] = [
    "paper",
    "ink",
    "link",
    "dim",
    "shelf",
    "panel",
    "keyword",
    "literal",
    "number",
    "comment",
    "rule",
    "chosen",
    "touched",
    "note",
    "note-rule",
];

fn field_name(name: &str) -> Option<&'static str> {
    let name = name
        .trim_end_matches([':', '='])
        .to_ascii_lowercase()
        .replace('_', "-");
    FIELDS.iter().copied().find(|field| *field == name)
}

/// `#rgb`, `#rrggbb` (и без решётки) в `#rrggbb` строчными.
fn hex_colour(value: &str) -> Option<String> {
    let hex = value.trim_start_matches('#');
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let hex = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect::<String>(),
        6 => hex.to_owned(),
        _ => return None,
    };
    Some(format!("#{}", hex.to_ascii_lowercase()))
}

/// Набор из названного читателем; прочее — смесью бумаги и краски или
/// из нашего тона `base`. Строки живут до конца процесса (`Colors` — из
/// `&'static str`, как у готовых тонов): файл перечитывается, только когда
/// меняется, и набор — полторы сотни байт.
fn fill(named: &[(&'static str, String)], base: Colors) -> Colors {
    let get = |field: &str| {
        named
            .iter()
            .find(|(name, _)| *name == field)
            .map(|(_, hex)| hex.clone())
    };
    let paper = get("paper").unwrap_or_else(|| base.paper.to_owned());
    let ink = get("ink").unwrap_or_else(|| base.ink.to_owned());
    // Доли — как у нашей слоновой кости и тёплой тёмной: полка и подложка
    // чуть темнее бумаги, линейка заметна, приглушённое — на две трети к краске.
    let mixed = |field: &str, share: f64| get(field).unwrap_or_else(|| mix(&paper, &ink, share));
    let kept = |field: &str, ours: &str| get(field).unwrap_or_else(|| ours.to_owned());
    let dim = mixed("dim", 0.63);
    let leak = |text: String| -> &'static str { Box::leak(text.into_boxed_str()) };
    Colors {
        shelf: leak(mixed("shelf", 0.04)),
        panel: leak(mixed("panel", 0.05)),
        rule: leak(mixed("rule", 0.14)),
        chosen: leak(mixed("chosen", 0.10)),
        touched: leak(mixed("touched", 0.05)),
        comment: leak(get("comment").unwrap_or_else(|| dim.clone())),
        dim: leak(dim),
        link: leak(kept("link", base.link)),
        keyword: leak(kept("keyword", base.keyword)),
        literal: leak(kept("literal", base.literal)),
        number: leak(kept("number", base.number)),
        note: leak(kept("note", base.note)),
        note_rule: leak(kept("note-rule", base.note_rule)),
        paper: leak(paper),
        ink: leak(ink),
    }
}

/// `share` пути от `from` к `to`, по каналам sRGB.
fn mix(from: &str, to: &str, share: f64) -> String {
    let (a, b) = (rgb(from), rgb(to));
    let channel =
        |i: usize| (f64::from(a[i]) + (f64::from(b[i]) - f64::from(a[i])) * share).round() as u8;
    format!("#{:02x}{:02x}{:02x}", channel(0), channel(1), channel(2))
}

/// Текст своего набора, что ниже AA, — те же пары, что сверяет тест готовых тонов.
fn low_contrast(c: &Colors) -> Vec<(&'static str, f64)> {
    let pairs = [
        (marked("the text"), c.ink, c.paper),
        (marked("a link"), c.link, c.paper),
        (marked("muted text"), c.dim, c.paper),
        (marked("the text on the shelf"), c.ink, c.shelf),
        (marked("the text in code"), c.ink, c.panel),
        (marked("a keyword in code"), c.keyword, c.panel),
        (marked("a string in code"), c.literal, c.panel),
        (marked("a number in code"), c.number, c.panel),
        (marked("a comment in code"), c.comment, c.panel),
        (marked("the text on a note"), c.ink, c.note),
    ];
    pairs
        .into_iter()
        .map(|(what, fore, back)| (what, contrast(fore, back)))
        .filter(|(_, ratio)| *ratio < 4.5)
        .collect()
}

/// Относительная яркость по WCAG 2.
fn luminance(hex: &str) -> f64 {
    let channel = |byte: u8| {
        let c = f64::from(byte) / 255.0;
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let [r, g, b] = rgb(hex);
    0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)
}

/// Контраст двух цветов по WCAG 2: от 1 до 21.
pub fn contrast(a: &str, b: &str) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Свои цвета процесса: одни на все окна и вкладки, как и настройки.
static OWN: std::sync::RwLock<Option<Own>> = std::sync::RwLock::new(None);

/// Ставит свои цвета (`None` — файла нет). Дальше `colors` и `Paper::choices`
/// видят их; кто рисует, перерисовывается сам.
pub fn set_own(own: Option<Own>) {
    if let Ok(mut slot) = OWN.write() {
        *slot = own;
    }
}

/// Что сказать о своих цветах в настройках; `None` — файла нет.
pub fn own_notes() -> Option<Vec<String>> {
    OWN.read().ok()?.as_ref().map(|own| own.notes.clone())
}

fn own(dark: bool) -> Option<Colors> {
    let slot = OWN.read().ok()?;
    let own = slot.as_ref()?;
    if dark { own.dark } else { own.light }
}

const IVORY: Colors = Colors {
    paper: "#faf5ea",
    ink: "#23201c",
    shelf: "#f3ecdd",
    link: "#0d6a9e",
    dim: "#70685c",
    panel: "#f2ead9",
    keyword: "#7b3fa0",
    literal: "#1c7539",
    number: "#9a5518",
    comment: "#70675a",
    rule: "#e2d9c6",
    chosen: "#e7dabc",
    touched: "#efe7d6",
    note: "#dfeccb",
    note_rule: "#6f8f45",
};

const WARM: Colors = Colors {
    paper: "#1d1b19",
    ink: "#ded8cf",
    shelf: "#171514",
    link: "#8ec4d4",
    dim: "#958c80",
    panel: "#26231f",
    keyword: "#c79bd4",
    literal: "#8fbf8f",
    number: "#dda15e",
    comment: "#9a9185",
    rule: "#3d3833",
    chosen: "#332e27",
    touched: "#252220",
    note: "#33402a",
    note_rule: "#8fae6a",
};

/// Белая: нейтральный ряд, без тёплого тона.
const WHITE: Colors = Colors {
    paper: "#ffffff",
    ink: "#1f1f1f",
    shelf: "#f3f3f3",
    link: "#0d6a9e",
    dim: "#686868",
    panel: "#f2f2f2",
    keyword: "#7b3fa0",
    literal: "#1c7539",
    number: "#9a5518",
    comment: "#686868",
    rule: "#dedede",
    chosen: "#e2e2e2",
    touched: "#ececec",
    note: "#dfeccb",
    note_rule: "#6f8f45",
};

/// Серая: светится меньше белой и слоновой кости, без тона.
const GREY: Colors = Colors {
    paper: "#e5e5e3",
    ink: "#1f1f1f",
    shelf: "#dcdcda",
    link: "#0a5a88",
    dim: "#575757",
    panel: "#dadad8",
    keyword: "#6a3189",
    literal: "#165f2e",
    number: "#81450f",
    comment: "#575757",
    rule: "#c4c4c2",
    chosen: "#cbcbc9",
    touched: "#d6d6d4",
    note: "#cfe0b8",
    note_rule: "#5a7a35",
};

/// Сепия: желтее и темнее слоновой кости, краска коричневая — как у читалок
/// книг.
const SEPIA: Colors = Colors {
    paper: "#f1e4c7",
    ink: "#3b2e1f",
    shelf: "#e9dbbb",
    link: "#0b5a85",
    dim: "#66563f",
    panel: "#e8d9b8",
    keyword: "#6c3590",
    literal: "#1a6532",
    number: "#844810",
    comment: "#66563f",
    rule: "#d6c49f",
    chosen: "#ddcba4",
    touched: "#e5d6b3",
    note: "#d9e3b5",
    note_rule: "#66803a",
};

/// Тёмная серая: нейтральный ряд, чуть светлее тёплой.
const DARK_GREY: Colors = Colors {
    paper: "#2a2b2d",
    ink: "#dedede",
    shelf: "#232426",
    link: "#93c7e0",
    dim: "#a0a0a0",
    panel: "#333436",
    keyword: "#cfa6dd",
    literal: "#98c898",
    number: "#e2a868",
    comment: "#a3a3a3",
    rule: "#48494b",
    chosen: "#3c3d40",
    touched: "#313235",
    note: "#3a4632",
    note_rule: "#93b16e",
};

/// Чёрная: для OLED. Краска не белая — белая на чёрном у высокого контраста.
const BLACK: Colors = Colors {
    paper: "#000000",
    ink: "#d8d8d8",
    shelf: "#0e0e0e",
    link: "#8ec4d4",
    dim: "#8f8f8f",
    panel: "#161616",
    keyword: "#c79bd4",
    literal: "#8fbf8f",
    number: "#dda15e",
    comment: "#949494",
    rule: "#333333",
    chosen: "#2a2a2a",
    touched: "#1c1c1c",
    note: "#253320",
    note_rule: "#8fae6a",
};

// Белая бумага светится — это и есть цена, которую за контраст
// платит читатель, попросивший его. Тёплого ряда здесь нет: серое
// на белом — самое тёмное, что не спорит с краской.
const HIGH_LIGHT: Colors = Colors {
    paper: "#ffffff",
    ink: "#000000",
    shelf: "#f2f2f2",
    link: "#0a4a78",
    dim: "#404040",
    panel: "#f0f0f0",
    keyword: "#5f1f8a",
    literal: "#0f5c2a",
    number: "#7a3a00",
    comment: "#404040",
    rule: "#858585",
    chosen: "#dedede",
    touched: "#e9e9e9",
    note: "#d3efb5",
    note_rule: "#4a7a1a",
};

const HIGH_DARK: Colors = Colors {
    paper: "#000000",
    ink: "#ffffff",
    shelf: "#141414",
    link: "#9fd2ff",
    dim: "#c0c0c0",
    panel: "#1a1a1a",
    keyword: "#e2b6ff",
    literal: "#a6e3a6",
    number: "#ffc27a",
    comment: "#c0c0c0",
    rule: "#707070",
    chosen: "#303030",
    touched: "#242424",
    note: "#23401a",
    note_rule: "#9ad16f",
};

/// Бумага, на которую ложится прозрачное в картинке: светлая бумага того же
/// контраста и того тона, что выбран для светлой темы (#53), — и в тёмной
/// теме тоже. Не белое: белая карточка посреди слоновой кости заметна,
/// а схеме нужен только светлый фон — на тёмной теме тем более. Высокому
/// контрасту — белая.
pub fn picture_paper(theme: Theme) -> [u8; 3] {
    rgb(colors(Theme {
        dark: false,
        ..theme
    })
    .paper)
}

/// `#rrggbb` в три байта. Цвета записаны так, как их читают глазами,
/// а декодеру картинок нужны числа.
pub fn rgb(hex: &str) -> [u8; 3] {
    let hex = hex.trim_start_matches('#');
    if hex.len() < 6 {
        return [255, 255, 255];
    }
    let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).unwrap_or(255);
    [byte(0), byte(2), byte(4)]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Каждая тема с каждым своим тоном бумаги (#53) и оба контраста.
    fn themes() -> Vec<Theme> {
        let mut out = Vec::new();
        for high in [false, true] {
            for paper in Paper::LIGHT {
                out.push(Theme {
                    dark: false,
                    high,
                    paper,
                    ..Theme::default()
                });
            }
            for dark_paper in Paper::DARK {
                out.push(Theme {
                    dark: true,
                    high,
                    dark_paper,
                    ..Theme::default()
                });
            }
        }
        out
    }

    #[test]
    fn every_text_reads_at_its_level() {
        for theme in themes() {
            let c = colors(theme);
            // Любой текст: AA у обычного набора, AAA у высокого.
            let least = if theme.high { 7.0 } else { 4.5 };
            let pairs = [
                ("ink", c.ink, c.paper),
                ("link", c.link, c.paper),
                ("dim", c.dim, c.paper),
                ("ink on the shelf", c.ink, c.shelf),
                ("dim on the shelf", c.dim, c.shelf),
                ("ink on code", c.ink, c.panel),
                ("dim on code", c.dim, c.panel),
                ("keyword", c.keyword, c.panel),
                ("literal", c.literal, c.panel),
                ("number", c.number, c.panel),
                ("comment", c.comment, c.panel),
                ("ink on a note", c.ink, c.note),
                ("ink on a chosen row", c.ink, c.chosen),
            ];
            for (what, fore, back) in pairs {
                let ratio = contrast(fore, back);
                assert!(ratio >= least, "{theme:?}: {what} {ratio:.2} < {least}");
            }
            assert!(contrast(FOUND_INK, FOUND) >= 7.0);
        }
    }

    #[test]
    fn high_contrast_rules_are_seen_too() {
        // Линейки и черта заметки — не текст: им WCAG просит 3:1.
        for theme in themes().into_iter().filter(|theme| theme.high) {
            let c = colors(theme);
            assert!(contrast(c.rule, c.paper) >= 3.0, "{theme:?}");
            assert!(contrast(c.rule, c.shelf) >= 3.0, "{theme:?}");
            assert!(contrast(c.note_rule, c.paper) >= 3.0, "{theme:?}");
        }
    }

    #[test]
    fn pictures_lie_on_light_paper_of_their_contrast() {
        let dark = Theme {
            dark: true,
            ..Theme::default()
        };
        assert_eq!(picture_paper(dark), rgb("#faf5ea"));
        let high = Theme {
            dark: true,
            high: true,
            ..Theme::default()
        };
        assert_eq!(picture_paper(high), [255, 255, 255]);
        // Тон светлой темы, который выбрал читатель (#53), — и в тёмной.
        let sepia = Theme {
            dark: true,
            paper: Paper::Sepia,
            dark_paper: Paper::Black,
            ..Theme::default()
        };
        assert_eq!(picture_paper(sepia), rgb(SEPIA.paper));
    }

    /// Тона различимы между собой и с высоким контрастом: иначе выбор
    /// ничего бы не менял. Имена — свои у каждой темы, чужой тон не читается.
    #[test]
    fn every_paper_is_its_own() {
        let papers: Vec<&str> = themes().into_iter().map(|t| colors(t).paper).collect();
        let light: Vec<&str> = papers[..4].to_vec();
        let dark: Vec<&str> = papers[4..7].to_vec();
        for set in [light, dark] {
            let mut unique = set.clone();
            unique.sort();
            unique.dedup();
            assert_eq!(unique.len(), set.len(), "{set:?}");
        }
        for dark in [false, true] {
            for paper in Paper::choices(dark) {
                assert_eq!(Paper::from_name(paper.name(dark), dark), Some(paper));
            }
        }
        assert_eq!(Paper::from_name("sepia", true), None);
        assert_eq!(Paper::from_name("black", false), None);
        assert_eq!(Paper::from_name("grey", true), Some(Paper::Grey));
    }

    /// Свой набор (#67): названное берётся как есть, `#abc` — полным цветом,
    /// нейтральное выводится из бумаги и краски, цветное — из нашего тона.
    #[test]
    fn own_colours_fill_what_is_not_named() {
        let own = Own::parse(
            "# Mocha-like\n[dark]\npaper  #1e1e2e\nink\t#CDD6F4\nlink #89b4fa\nnote_rule: #a6e3a1\n",
        );
        assert!(own.has(true) && !own.has(false));
        let c = own.dark.unwrap();
        assert_eq!(
            (c.paper, c.ink, c.link, c.note_rule),
            ("#1e1e2e", "#cdd6f4", "#89b4fa", "#a6e3a1")
        );
        assert_eq!(c.keyword, WARM.keyword);
        assert_eq!(c.comment, c.dim);
        // Приглушённое — между бумагой и краской, ближе к краске.
        let dim = contrast(c.dim, c.paper);
        assert!(dim > 4.5 && dim < contrast(c.ink, c.paper), "{dim}");
        assert_eq!(hex_colour("#AbC").as_deref(), Some("#aabbcc"));
        assert_eq!(hex_colour("12345"), None);
        assert_eq!(hex_colour("#ggghhh"), None);
    }

    #[test]
    fn own_colours_say_what_they_did_not_take() {
        let own = Own::parse(
            "paper #fff\n[light]\nbackground #fff\nink blue\n[sepia]\nink #000\n[light]\nink #fafafa\n",
        );
        let notes = own.notes.join("\n");
        assert!(notes.contains("Line 1:"), "{notes}");
        assert!(notes.contains("“background”"), "{notes}");
        assert!(notes.contains("“blue”"), "{notes}");
        assert!(notes.contains("[sepia]"), "{notes}");
        // Краска почти бумаги — так и сказано.
        assert!(notes.contains("In [light], the text reads at"), "{notes}");
        assert!(own.has(false));
    }

    #[test]
    fn own_paper_comes_and_goes_with_its_file() {
        let _guard = OWN_TEST.lock().unwrap();
        set_own(Some(Own::parse("[light]\npaper #eff1f5\nink #4c4f69\n")));
        assert!(Paper::choices(false).contains(&Paper::Own));
        assert!(!Paper::choices(true).contains(&Paper::Own));
        let theme = Theme {
            paper: Paper::Own,
            ..Theme::default()
        };
        assert_eq!(colors(theme).paper, "#eff1f5");
        set_own(None);
        assert_eq!(colors(theme).paper, IVORY.paper);
        assert_eq!(Paper::from_name("own", false), Some(Paper::Own));
    }

    /// Заготовка читается без замечаний и даёт ровно наши тона.
    #[test]
    fn the_starter_file_is_our_own_paper() {
        for taken in [Starter::Watched, Starter::Chosen] {
            let own = Own::parse(&starter(taken));
            assert!(own.notes.is_empty(), "{:?}", own.notes);
            assert_eq!(own.light, Some(IVORY));
            assert_eq!(own.dark, Some(WARM));
        }
    }

    /// Свои цвета — общие на процесс: тесты, что их ставят, — по одному.
    static OWN_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());
}
