//! Оглавление статьи и типографская модель, по которой оно считается.
//!
//! Живёт в ядре, а не в интерфейсе: разбор заголовков и выбор вех от тулкита
//! не зависят, а любой второй интерфейс получит их готовыми и с тестами.

use crate::lang::{marked, tr};

/// Типографика. Числа связаны между собой, поэтому и живут вместе: мера
/// задана в кеглях, а не в пикселях, чтобы при смене размера шрифта строка
/// оставалась той же длины в знаках. Тридцать три кегля — это около
/// 65 знаков при средней ширине знака примерно в половину кегля.
pub const TEXT_SIZE: f32 = 16.5;
/// Мера. У гротеска знак шире, чем у антиквы, и прежние тридцать три кегля
/// давали строку в неполные шестьдесят знаков — коротко.
pub const MEASURE_IN_EMS: f32 = 36.0;
pub const MEASURE: f32 = TEXT_SIZE * MEASURE_IN_EMS;

/// Межстрочный интервал. Умолчание iced (1.3) собрано для интерфейса,
/// где строки короткие; на мере в 65 знаков глаз на обратном ходе
/// соскакивает на соседнюю строку. Полтора с небольшим — книжная норма.
pub const LINE_HEIGHT: f32 = 1.55;
/// В заголовке строки короткие, и полуторный интервал разваливает его
/// на отдельные строки. Плотнее.
pub const HEADING_LINE_HEIGHT: f32 = 1.15;

/// Шкала заголовков в долях кегля. Умолчание iced — вдвое на первом уровне
/// и минус четверть на каждом следующем; на экране это даёт заголовок
/// в 34 пункта, который спорит с текстом, а не ведёт к нему.
pub const HEADINGS: [f32; 6] = [1.75, 1.45, 1.28, 1.14, 1.05, 1.0];

/// Вес заголовков по уровням, в единицах Pango.
///
/// Крупные — светлые: на большом кегле жир кричит, а не ведёт, и в книжной
/// вёрстке крупный заголовок всегда светлее, чем кажется. Мелкие, наоборот,
/// требуют веса — иначе они ничем не отличаются от текста. Веса взяты те,
/// что есть в комплекте: 300, 400, 500 и 700.
pub const HEADING_WEIGHTS: [i32; 6] = [300, 300, 400, 500, 500, 700];

/// Кегль текста в пикселях окна: пункты при 96 точках на дюйм. Отступы ниже
/// заданы в этих пикселях; интерфейс с другим кеглем переводит их, умножая
/// на отношение своего кегля к этому, — так пропорции страницы одни на любом
/// экране.
pub const TEXT_PX: f32 = TEXT_SIZE * 96.0 / 72.0;
/// Отступ одного уровня списка и цитаты. У цитаты в нём стоит линейка.
pub const INDENT: f32 = 26.0;
/// Висячий отступ: насколько маркер пункта выступает влево от текста.
/// На столько же уходит вправо перенос длинной строки кода — его видно.
pub const HANG: f32 = 18.0;
/// Висячий отступ пункта с широким маркером (#13): номер в одну, две и три
/// цифры с точкой и воздухом после неё; галочка списка задач — как одна
/// цифра. В отступ маркера пункта «•» номер «10.» не влезает, и первое
/// слово пункта стояло правее его же переносов и кода под ним. Текст
/// начинается табуляцией на краю отступа — ровно там, где переносы.
pub const NUMBER_HANGS: [f32; 3] = [26.0, 39.0, 52.0];

/// Висячий отступ по ширине маркера: 0 — «•», 1..=3 — цифр в номере.
pub fn hang(width: u8) -> f32 {
    match width {
        0 => HANG,
        width => NUMBER_HANGS[usize::from(width.min(3)) - 1],
    }
}
/// Сноска под статьёй: свой отступ и свой вынос номера — она и есть пункт
/// списка.
pub const NOTE_INDENT: f32 = 30.0;
pub const NOTE_HANG: f32 = 22.0;
/// Воздух под строкой блока кода: строки кода стоят плотнее прозы.
pub const CODE_GAP: f32 = 2.0;
/// Кегль кода — в строке и в блоке — в долях кегля текста.
pub const CODE_SIZE: f32 = 0.9;
/// Поле панели кода сверху и снизу: пустая строка этого кегля.
pub const PAD_SIZE: f32 = 0.4;
/// Сноска под статьёй мельче текста.
pub const NOTE_SIZE: f32 = 0.9;
/// Метка сноски — верхним индексом: мельче и выше строки. Подъём в пунктах.
pub const NOTEREF_SIZE: f32 = 0.72;
pub const NOTEREF_RISE: f32 = 4.5;
/// Нижний индекс того же кегля. Опускаем меньше, чем поднимаем: иначе хвост
/// достаёт до следующей строки.
pub const SUB_DROP: f32 = 2.5;
/// Линейка слева от цитаты: толщина, место в левом поле цитаты и насколько
/// она короче строки сверху и снизу — вплотную к соседям она выглядит
/// сплошной колонкой, а не отметкой цитаты. Шаг уровня — [`INDENT`].
pub const RULE_WIDTH: f32 = 3.0;
pub const RULE_X: f32 = 8.0;
pub const RULE_INSET: f32 = 2.0;
/// Подпись оповещения: мельче, жирно и вразрядку. Разрядка в пунктах.
pub const ALERT_SIZE: f32 = 0.85;
pub const ALERT_TRACKING: f32 = 0.75;

/// Масштаб страницы ступенями, как в браузере. Лестница знакомая —
/// в неё попадают не думая, — и ступени редкие: разница меньше десятой
/// доли на экране не читается, а длинный список начинает требовать памяти.
///
/// Множитель один на всю модель разом: кегль, мера, шкала заголовков,
/// отступы списка, поля блока кода, линейка цитаты. Порознь они разъедутся
/// между собой. Мера задана в кеглях, поэтому строка на любой ступени
/// остаётся той же длины в знаках — ровно это и делает браузер, увеличивая
/// страницу, а не один шрифт.
///
/// Наверху — 250 и 300% (#56), как у Chrome и Edge: тем, кто плохо видит,
/// 200% мало. Окно на такую ступень встаёт, только если колонка влезает
/// в экран (`fits_on_screen`); на телефоне строка в 300% держит знаков
/// пятнадцать — и переносы.
pub const ZOOM_STEPS: [f32; 11] = [0.67, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];
/// Ступень «как задумано»: к ней возвращает Ctrl+0.
pub const ZOOM_NORMAL: usize = 3;

/// Набор читателя (#4): гарнитура, кегль, мера, интерлиньяж и выключка —
/// выбранные раз и для всех сайтов (`settings.tsv`). Умолчание — константы
/// выше, и пока набор не трогали, Brevier выглядит как выглядел.
///
/// Кегль множит всю модель, как и масштаб: отступы списка, поля кода
/// и шкала заголовков заданы в пикселях при [`TEXT_PX`] и без этого
/// разъехались бы с текстом. Мера — в кеглях, поэтому строка держит свою
/// длину в знаках на любом кегле. Масштаб — поверх набора, а не его часть:
/// он на запуск (`ZOOM_STEPS`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Type {
    pub face: Face,
    /// Кегль в пунктах.
    pub size: f32,
    /// Мера в кеглях.
    pub measure: f32,
    /// Межстрочный интервал в долях кегля.
    pub leading: f32,
    /// Выключка по ширине. Терпима только с переносами, а переносы есть
    /// лишь у страницы, объявившей язык (`typeset`), — решает читатель.
    pub justify: bool,
    /// Воздух между абзацами прозы сверх межстрочного (#59), в строках
    /// набора. Ноль — по-книжному: без воздуха, с красной строкой у абзаца,
    /// продолжающего прозу (`page::Style::Continued`). Числом, а не
    /// перечислением: выбор тот же ряд значений, что у кегля и меры.
    pub paragraphs: f32,
}

impl Default for Type {
    fn default() -> Self {
        Self::USUAL
    }
}

/// Кегли на выбор: шаг в полтора пункта — меньше на экране не различить;
/// выше 22.5 — крупный шрифт для слабого зрения (#65), шагом в восьмую-
/// шестую часть: до 22.5 × 300% масштаба читатель уже доходил, но масштаб
/// живёт один запуск. Окно не берёт кегль, с которым мера не влезает
/// в экран (`fits_on_screen`); на телефоне колонка — экран.
pub const SIZES: [f32; 15] = [
    13.5, 15.0, 16.5, 18.0, 19.5, 21.0, 22.5, 24.0, 27.0, 30.0, 36.0, 42.0, 48.0, 56.0, 64.0,
];
/// Меры на выбор, в кеглях: от 50 до 80 знаков, книжные пределы.
pub const MEASURES: [f32; 8] = [28.0, 30.0, 32.0, 34.0, 36.0, 38.0, 40.0, 44.0];
/// Интерлиньяж на выбор.
pub const LEADINGS: [f32; 6] = [1.35, 1.45, 1.55, 1.65, 1.75, 1.9];
/// Воздух между абзацами на выбор, в строках (#59). До него был один
/// на всех — около четверти строки, и абзацы на телефоне сливались:
/// письмо читателя, 2 ноября 2026. Ноль — красная строка вместо воздуха.
pub const PARAGRAPHS: [f32; 6] = [0.0, 0.25, 0.5, 0.75, 1.0, 1.5];
/// Воздух между абзацами по умолчанию: полстроки — заметно, а страница
/// не рассыпается на отдельные абзацы.
pub const PARAGRAPH_GAP: f32 = 0.5;

/// Готовые наборы (13 октября 2026, мейнтейнер): пять настроек подряд
/// пугают, поэтому сверху — четыре набора, а тонкая настройка свёрнута
/// под ними. Значения — из списков выше, чтобы выбор под ними их показал.
/// Первый — сам Brevier: он же и «вернуть как было».
pub const STYLES: [Style; 4] = [
    Style {
        name: marked("Brevier"),
        note: marked("Noto Sans, 16.5 pt, about 65 characters a line"),
        set: Type::USUAL,
    },
    Style {
        name: marked("Book"),
        note: marked("Your system's serif, 18 pt, justified, paragraphs indented"),
        set: Type {
            face: Face::Serif,
            size: 18.0,
            measure: 34.0,
            leading: 1.45,
            justify: true,
            paragraphs: 0.0,
        },
    },
    Style {
        name: marked("Large print"),
        note: marked("21 pt, shorter lines, more space between them"),
        set: Type {
            face: Face::Bundled,
            size: 21.0,
            measure: 30.0,
            leading: 1.65,
            justify: false,
            paragraphs: 0.75,
        },
    },
    Style {
        name: marked("Compact"),
        note: marked("15 pt, longer lines, more on the screen"),
        set: Type {
            face: Face::Bundled,
            size: 15.0,
            measure: 40.0,
            leading: 1.45,
            justify: false,
            paragraphs: 0.25,
        },
    },
];

/// Готовый набор: имя на кнопке, подпись к нему и сам набор.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    /// Имя и подпись по-английски; читателю — `label`, `description`.
    pub name: &'static str,
    pub note: &'static str,
    pub set: Type,
}

impl Style {
    pub fn label(&self) -> &'static str {
        tr(self.name)
    }

    pub fn description(&self) -> &'static str {
        tr(self.note)
    }
}

/// Пределы для правки руками: `settings.tsv` читатель открывает
/// в редакторе, и число вне них — опечатка, а не выбор.
const SIZE_LIMITS: (f32, f32) = (9.0, 72.0);
const MEASURE_LIMITS: (f32, f32) = (16.0, 60.0);
const LEADING_LIMITS: (f32, f32) = (1.0, 2.5);
const PARAGRAPH_LIMITS: (f32, f32) = (0.0, 3.0);

impl Type {
    /// Набор, каким его задумал Brevier.
    pub const USUAL: Type = Type {
        face: Face::Bundled,
        size: TEXT_SIZE,
        measure: MEASURE_IN_EMS,
        leading: LINE_HEIGHT,
        justify: false,
        paragraphs: PARAGRAPH_GAP,
    };

    /// Готовый набор, с которым этот совпадает, — его кнопка горит.
    /// `None` — набор свой, собранный тонкой настройкой.
    pub fn style(&self) -> Option<usize> {
        let near = |a: f32, b: f32| (a - b).abs() < 0.001;
        STYLES.iter().position(|style| {
            let set = style.set;
            set.face == self.face
                && near(set.size, self.size)
                && near(set.measure, self.measure)
                && near(set.leading, self.leading)
                && set.justify == self.justify
                && near(set.paragraphs, self.paragraphs)
        })
    }

    /// Набор из файла, писанного до #59: строки `paragraphs` в нём нет.
    /// Совпал без неё с готовым набором — значит, выбран был он, и воздух
    /// между абзацами — его: иначе «Book» читателя после обновления
    /// погас бы и стал «своим». Не совпал — умолчание, как у любой строки.
    pub fn with_paragraphs_of_its_style(self) -> Type {
        STYLES
            .iter()
            .enumerate()
            .find_map(|(index, style)| {
                let candidate = Type {
                    paragraphs: style.set.paragraphs,
                    ..self
                };
                (candidate.style() == Some(index)).then_some(candidate)
            })
            .unwrap_or(self)
    }

    /// Красная строка вместо воздуха (#59).
    pub fn indents(&self) -> bool {
        self.paragraphs < 0.001
    }

    /// Воздух под абзацем прозы сверх межстрочного — в пикселях десктопа
    /// при нашем кегле, как отступы выше; интерфейс множит его, как и их.
    /// Строка — кегль на интерлиньяж.
    pub fn paragraph_gap(&self) -> f32 {
        self.paragraphs * TEXT_PX * self.leading
    }

    /// Красная строка в тех же пикселях: кегль, книжная норма. Без неё — ноль.
    pub fn first_line_indent(&self) -> f32 {
        if self.indents() { TEXT_PX } else { 0.0 }
    }

    /// Во сколько раз кегль читателя больше нашего: на столько множится
    /// вся модель.
    pub fn scale(&self) -> f32 {
        self.size / TEXT_SIZE
    }

    /// Кегль из файла настроек: вне пределов — умолчание.
    pub fn size_from(text: &str) -> Option<f32> {
        within(text, SIZE_LIMITS)
    }

    pub fn measure_from(text: &str) -> Option<f32> {
        within(text, MEASURE_LIMITS)
    }

    pub fn leading_from(text: &str) -> Option<f32> {
        within(text, LEADING_LIMITS)
    }

    /// Воздух между абзацами: число строк или `indent`.
    pub fn paragraphs_from(text: &str) -> Option<f32> {
        if text.trim() == "indent" {
            return Some(0.0);
        }
        within(text, PARAGRAPH_LIMITS)
    }

    /// Он же в файл: красная строка — словом, остальное числом.
    pub fn paragraphs_name(&self) -> String {
        if self.indents() {
            "indent".to_owned()
        } else {
            self.paragraphs.to_string()
        }
    }
}

fn within(text: &str, (low, high): (f32, f32)) -> Option<f32> {
    let value: f32 = text.trim().parse().ok()?;
    (low..=high).contains(&value).then_some(value)
}

/// Гарнитура текста. Код — всегда Noto Sans Mono из комплекта.
///
/// Сначала готовые наборы, произвольное семейство — потом (ROADMAP):
/// полка, шкала заголовков и панель кода подбирались под Noto Sans,
/// и чужое семейство должно сперва показать, что их держит.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Face {
    /// Noto Sans из комплекта: обещание держится и на машине без шрифтов.
    Bundled,
    /// Антиква, которую система называет `serif`.
    Serif,
    /// Гротеск системы, `sans-serif`.
    Sans,
}

impl Face {
    pub const ALL: [Face; 3] = [Face::Bundled, Face::Serif, Face::Sans];

    /// Имя в `settings.tsv` и в ответе ядра телефону.
    pub fn name(self) -> &'static str {
        match self {
            Face::Bundled => "noto",
            Face::Serif => "serif",
            Face::Sans => "sans",
        }
    }

    pub fn from_name(name: &str) -> Option<Face> {
        Face::ALL.into_iter().find(|face| face.name() == name)
    }

    /// Подпись в настройках.
    pub fn label(self) -> &'static str {
        match self {
            Face::Bundled => tr("Noto Sans, built in"),
            Face::Serif => tr("Serif, from your system"),
            Face::Sans => tr("Sans, from your system"),
        }
    }

    /// Семейство для fontconfig и Pango: `Serif` и `Sans` — их общие
    /// имена, система подставляет свои гарнитуры.
    pub fn family(self) -> &'static str {
        match self {
            Face::Bundled => "Noto Sans",
            Face::Serif => "Serif",
            Face::Sans => "Sans",
        }
    }
}

/// Значения на выбор: готовые и, если читатель вписал своё руками, его —
/// на своём месте по порядку. Иначе выбор показал бы не то, что стоит.
pub fn choices(presets: &[f32], current: f32) -> Vec<f32> {
    let mut out = presets.to_vec();
    if !out.iter().any(|value| (value - current).abs() < 0.001) {
        out.push(current);
        out.sort_by(f32::total_cmp);
    }
    out
}

/// Подпись кегля: «16.5 pt».
pub fn size_label(size: f32) -> String {
    crate::lang::fill(tr("{size} pt"), &[("size", &short(size))])
}

/// Подпись меры — в знаках, а не в кеглях: «36 em» читателю ничего
/// не говорит. Знаки — Noto Sans: 36 кеглей — около 65.
pub fn measure_label(measure: f32) -> String {
    crate::lang::fill(
        tr("About {count} characters"),
        &[("count", &(measure * 65.0 / 36.0).round().to_string())],
    )
}

/// Подпись интерлиньяжа: «1.55».
pub fn leading_label(leading: f32) -> String {
    short(leading)
}

/// Подпись воздуха между абзацами: «½ line», «1½ lines»; ноль — красная
/// строка. Вписанное руками — числом.
pub fn paragraphs_label(lines: f32) -> String {
    let near = |value: f32| (lines - value).abs() < 0.001;
    match () {
        _ if near(0.0) => tr("Indented, no space").to_owned(),
        _ if near(0.25) => tr("¼ line").to_owned(),
        _ if near(0.5) => tr("½ line").to_owned(),
        _ if near(0.75) => tr("¾ line").to_owned(),
        _ if near(1.0) => tr("1 line").to_owned(),
        _ if near(1.5) => tr("1½ lines").to_owned(),
        _ => crate::lang::fill(tr("{count} lines"), &[("count", &short(lines))]),
    }
}

/// Число без лишних нулей: 16.5, 18, 1.55.
fn short(value: f32) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Оглавление показываем, только если оно что-то даёт.
pub const MIN_HEADINGS: usize = 3;

/// Ниже этой высоты оглавление не нужно: страница и так вся под рукой.
pub const MIN_DOC_HEIGHT: f32 = 1800.0;
/// Через сколько высоты ставить веху, когда заголовков в статье нет.
pub const WAYPOINT_EVERY: f32 = 900.0;
pub const MAX_WAYPOINTS: usize = 14;

/// Заголовок в оглавлении и его место в документе — долей от полной высоты.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub level: u8,
    pub title: String,
    /// Доля от полной высоты — для тулкитов, которые умеют только её.
    pub at: f32,
    /// Смещение заголовка в исходном markdown, в байтах. Тулкиту,
    /// который умеет метки в тексте, доля не нужна — нужно это.
    pub offset: usize,
}

/// Якорь заголовка — то, чем он назван в ссылке `#…`.
///
/// Генераторы статических сайтов лепят якорь из текста заголовка по правилу
/// github: в нижний регистр, пробелы в дефисы, знаки препинания долой.
/// Точного стандарта нет, и мелкие расхождения между генераторами (два дефиса
/// подряд там, где другой поставит один) лечатся тем, что через эту же функцию
/// пропускается и то, что написано в ссылке: сравниваются не строки, а их
/// приведённые виды.
///
/// Буквы не только латинские: кириллический якорь в ссылке приезжает
/// процентными кодами, поэтому сначала раскодируем.
///
/// Подчёркивание — тот же разделитель, что дефис: MDN называет раздел
/// «Technical summary» якорем `#technical_summary`, а не `-summary`.
pub fn anchor(text: &str) -> String {
    let text = percent_decode(text);
    let mut out = String::with_capacity(text.len());

    for ch in text.chars() {
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
        } else if (ch == '-' || ch == '_' || ch.is_whitespace()) && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_owned()
}

/// `%D0%BF` → байты. Своё, потому что ради десяти строк тащить крейт незачем,
/// а `url` наружу декодер не отдаёт.
fn percent_decode(text: &str) -> String {
    if !text.contains('%') {
        return text.to_owned();
    }
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        match (bytes[i], bytes.get(i + 1), bytes.get(i + 2)) {
            (b'%', Some(&high), Some(&low)) => match hex(high).zip(hex(low)) {
                Some((high, low)) => {
                    out.push(high * 16 + low);
                    i += 3;
                }
                None => {
                    out.push(bytes[i]);
                    i += 1;
                }
            },
            _ => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Сколько знаков влезает в строку на нашей мере.
const CHARS_PER_LINE: f32 = MEASURE_IN_EMS * 2.0;
/// Высота блока-картинки: кнопка-заглушка плюс подпись.
const IMAGE_BLOCK: f32 = 90.0;

/// Блок разметки с его местом по высоте.
struct Block {
    at: f32,
    offset: usize,
    kind: Kind,
}

enum Kind {
    Heading { level: u8, title: String },
    Paragraph { lead: String },
}

/// Оглавление статьи.
///
/// Заголовки есть не везде: половина статей в вебе — сплошной текст без
/// единого `##`. Оглавление там всё равно нужно, иначе длинную статью
/// не с чего листать, — только вехами служат не заголовки, а начала
/// абзацев, расставленные примерно через экран. На короткой странице
/// не нужно ни то, ни другое: она и так вся под рукой.
///
/// Прыгать по документу iced умеет только долями от полной высоты
/// (`snap_to`), а спросить, где лежит виджет, нечем: `visible_bounds`
/// в 0.14 нет. Поэтому высоту считаем сами по разметке — так же, как её
/// потом разложит рендерер. Это оценка, а не измерение; систематическая
/// ошибка масштаба безвредна, она сокращается в доле.
pub fn outline(source: &str) -> Vec<Entry> {
    let (blocks, height) = scan(source);

    if height < MIN_DOC_HEIGHT {
        return Vec::new();
    }

    let mut headings: Vec<Entry> = blocks
        .iter()
        .filter_map(|block| match &block.kind {
            Kind::Heading { level, title } => Some(Entry {
                level: *level,
                title: title.clone(),
                at: block.at,
                offset: block.offset,
            }),
            Kind::Paragraph { .. } => None,
        })
        .collect();

    // Название статьи — не раздел: оно и так наверху, и в счёт разделов
    // не идёт. Иначе статья с двумя разделами считалась бы за три.
    if matches!(headings.first(), Some(first) if first.level == 1 && first.at == 0.0) {
        headings.remove(0);
    }

    let entries = if headings.len() >= MIN_HEADINGS {
        headings
    } else {
        waypoints(&blocks, height)
    };

    into_fractions(entries, height)
}

/// Перевести высоты в доли от полной.
fn into_fractions(mut entries: Vec<Entry>, height: f32) -> Vec<Entry> {
    let total = height.max(1.0);
    for entry in &mut entries {
        entry.at = (entry.at / total).clamp(0.0, 1.0);
    }
    entries
}

/// Вехи по началам абзацев — примерно через экран.
fn waypoints(blocks: &[Block], height: f32) -> Vec<Entry> {
    let leads: Vec<&Block> = blocks
        .iter()
        .filter(|block| matches!(block.kind, Kind::Paragraph { .. }))
        .collect();
    if leads.is_empty() {
        return Vec::new();
    }

    let wanted = ((height / WAYPOINT_EVERY).round() as usize).clamp(2, MAX_WAYPOINTS);
    let mut entries: Vec<Entry> = Vec::with_capacity(wanted);
    let mut taken = 0usize;

    for step in 0..wanted {
        let target = height * (step as f32 + 0.5) / wanted as f32;
        // Ближайший абзац к цели, но не тот, что уже взяли.
        let Some((index, block)) = leads
            .iter()
            .enumerate()
            .skip(taken)
            .min_by(|(_, a), (_, b)| (a.at - target).abs().total_cmp(&(b.at - target).abs()))
        else {
            break;
        };
        taken = index + 1;

        if let Kind::Paragraph { lead } = &block.kind {
            entries.push(Entry {
                level: 1,
                title: lead.clone(),
                at: block.at,
                offset: block.offset,
            });
        }
    }
    entries
}

/// Разложить разметку на блоки и посчитать высоту так, как её разложит
/// рендерер: абзац занимает столько строк, сколько знаков не влезло
/// в меру, у кода строка своя, у картинки — фиксированный блок.
fn scan(source: &str) -> (Vec<Block>, f32) {
    let line_px = TEXT_SIZE * LINE_HEIGHT;
    let gap = TEXT_SIZE * 0.95;
    let code_line = TEXT_SIZE * 0.88 * 1.35;

    let mut blocks = Vec::new();
    let mut height = 0.0f32;
    let mut in_code = false;
    let mut offset = 0usize;

    // `lines()` теряет смещения, а они нужны тулкиту с метками в тексте,
    // поэтому идём по строкам вместе с переводами.
    for raw in source.split_inclusive('\n') {
        let here = offset;
        offset += raw.len();
        let text = raw.trim();

        if text.starts_with("```") {
            in_code = !in_code;
            height += code_line;
            continue;
        }
        if in_code {
            height += code_line;
            continue;
        }
        if text.is_empty() {
            height += gap;
            continue;
        }
        if let Some((level, title)) = heading(text) {
            blocks.push(Block {
                at: height,
                offset: here,
                kind: Kind::Heading { level, title },
            });
            height += TEXT_SIZE * HEADINGS[usize::from(level - 1)] * HEADING_LINE_HEIGHT
                + TEXT_SIZE * 1.4;
            continue;
        }
        if text.starts_with("![") {
            height += IMAGE_BLOCK;
            continue;
        }

        let rows = (text.chars().count() as f32 / CHARS_PER_LINE)
            .ceil()
            .max(1.0);
        if rows >= 2.0 {
            // Вехой может быть только настоящий абзац, а не строка списка
            // или подпись: у коротких строк начало ничего не говорит.
            blocks.push(Block {
                at: height,
                offset: here,
                kind: Kind::Paragraph { lead: lead(text) },
            });
        }
        height += rows * line_px;
    }

    (blocks, height)
}

/// Начало абзаца как подпись к вехе: до первой границы слова после сорока
/// знаков. Смысл в том, чтобы читатель узнал место, а не прочитал абзац.
pub fn lead(text: &str) -> String {
    let plain = plain(text);
    let mut out = String::new();

    for word in plain.split_whitespace() {
        if out.chars().count() + word.chars().count() > 40 {
            out.push('…');
            return out;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// `## Заголовок` → уровень и текст без разметки.
fn heading(line: &str) -> Option<(u8, String)> {
    let level = line.chars().take_while(|c| *c == '#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = line[level..].strip_prefix(' ')?.trim();
    (!rest.is_empty()).then(|| (level as u8, plain(rest)))
}

/// Снять разметку с текста заголовка: в оглавлении нужен только он сам.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut depth = 0usize;

    while let Some(c) = chars.next() {
        match c {
            // `[текст](ссылка)` — оставляем текст, адрес выбрасываем.
            '[' => {}
            ']' if chars.peek() == Some(&'(') => {
                depth = 1;
                chars.next();
            }
            '(' if depth > 0 => depth += 1,
            ')' if depth > 0 => depth -= 1,
            _ if depth > 0 => {}
            '*' | '_' | '`' => {}
            '\\' => {
                if let Some(escaped) = chars.next() {
                    out.push(escaped);
                }
            }
            _ => out.push(c),
        }
    }
    out.trim().to_owned()
}

/// Обрезать подпись по границе знака, с многоточием.
pub fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out = out.trim_end().to_owned();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Достаточно длинный кусок текста, чтобы страница не считалась короткой.
    fn filler() -> String {
        let para = "Длинный абзац статьи, в котором знаков хватает на несколько \
строк нашей меры, иначе страница выйдет короткой и оглавления не получит.";
        [para; 12].join("\n\n")
    }

    #[test]
    fn outline_skips_the_article_title() {
        let text = filler();
        let doc = format!(
            "# Название статьи\n\n{text}\n\n## Первый\n\n{text}\n\n## Второй\n\n{text}\n\n## Третий\n"
        );
        let entries = outline(&doc);
        assert_eq!(
            entries.len(),
            3,
            "название в оглавление не идёт: {entries:?}"
        );
        assert_eq!(entries[0].title, "Первый");
        assert_eq!(entries[0].level, 2);
    }

    #[test]
    fn outline_places_headings_in_order() {
        let text = filler();
        let doc = format!(
            "# Название\n\n{text}\n\n## Начало\n\n{text}\n\n## Середина\n\n{text}\n\n## Конец\n\n{text}\n"
        );
        let entries = outline(&doc);
        assert_eq!(entries.len(), 3, "{entries:?}");
        assert!(
            entries.windows(2).all(|w| w[0].at < w[1].at),
            "порядок нарушен: {entries:?}"
        );
        let middle = entries[1].at;
        assert!(
            (0.35..0.7).contains(&middle),
            "середина не в середине: {middle}"
        );
        assert!(entries.iter().all(|e| (0.0..=1.0).contains(&e.at)));
    }

    #[test]
    fn heading_text_loses_its_markup() {
        assert_eq!(
            heading("## [Ссылка](https://example.com) и **жирное**"),
            Some((2, "Ссылка и жирное".to_owned()))
        );
        assert_eq!(heading("#Не заголовок"), None);
        assert_eq!(heading("Обычный текст"), None);
    }

    #[test]
    fn code_fences_do_not_become_headings() {
        let text = filler();
        let doc = format!(
            "# Название\n\n```\n# это комментарий, а не заголовок\n```\n\n\
## Первый\n\n{text}\n\n## Второй\n\n{text}\n\n## Третий\n\n{text}\n"
        );
        let entries = outline(&doc);
        assert_eq!(
            entries.len(),
            3,
            "комментарий в коде — не заголовок: {entries:?}"
        );
        assert!(
            entries
                .iter()
                .all(|e| e.title != "это комментарий, а не заголовок")
        );
    }

    #[test]
    fn a_short_page_gets_no_contents() {
        let doc = "# Заметка\n\nОдин абзац, и на этом всё.\n";
        assert!(
            outline(doc).is_empty(),
            "короткой странице оглавление не нужно"
        );
    }

    #[test]
    fn a_long_page_without_headings_gets_waypoints() {
        let para = "Длинный абзац статьи, в котором достаточно знаков, чтобы \
он занял несколько строк на нашей мере и попал в разметку вехой.";
        let doc = format!("# Название\n\n{}\n", vec![para; 40].join("\n\n"));
        let entries = outline(&doc);
        assert!(
            entries.len() >= 2,
            "вехи должны появиться: {}",
            entries.len()
        );
        assert!(entries.len() <= MAX_WAYPOINTS);
        assert!(
            entries.windows(2).all(|w| w[0].at <= w[1].at),
            "порядок вех нарушен"
        );
        assert!(entries.iter().all(|e| !e.title.is_empty()));
    }

    #[test]
    fn a_waypoint_label_is_short() {
        let long =
            "Это очень длинное начало абзаца, которое ни в какое оглавление целиком не влезет";
        let label = lead(long);
        assert!(
            label.chars().count() <= 42,
            "подпись слишком длинная: {label:?}"
        );
        assert!(label.ends_with('…'));
    }

    #[test]
    fn an_anchor_is_built_like_github_builds_it() {
        assert_eq!(anchor("What the week was about"), "what-the-week-was-about");
        assert_eq!(anchor("Don't panic!"), "dont-panic");
        assert_eq!(anchor("  Method  "), "method");
    }

    #[test]
    fn the_link_and_the_heading_meet_in_the_middle() {
        // Слева — то, что стоит в href, справа — заголовок статьи.
        assert_eq!(anchor("#a--b"), anchor("A — B"));
        assert_eq!(
            anchor("%D0%9F%D0%BE%D0%B4%D0%B2%D0%BE%D0%B4%D0%BD%D1%8B%D0%B5"),
            "подводные"
        );
    }

    #[test]
    fn a_long_title_fits_the_tab() {
        let clipped = clip("Announcing Rust 1.81.0 | Rust Blog", 24);
        assert!(clipped.chars().count() <= 24, "{clipped:?}");
        assert!(clipped.ends_with('…'));
        assert_eq!(clip("Коротко", 24), "Коротко");
    }

    /// Ctrl+0 обязан возвращать ровно ту типографику, которая выбрана
    /// в остальных константах, — иначе «сто процентов» ничего не значит.
    #[test]
    fn the_zoom_ladder_stands_on_the_size_we_chose() {
        assert_eq!(ZOOM_STEPS[ZOOM_NORMAL], 1.0);
        assert!(ZOOM_STEPS.windows(2).all(|pair| pair[0] < pair[1]));
    }

    /// Умолчание набора — среди готовых значений и равно константам:
    /// не тронутые настройки не меняют ничего.
    #[test]
    fn the_default_type_is_one_of_the_choices() {
        let chosen = Type::default();
        assert_eq!(chosen.scale(), 1.0);
        assert!(SIZES.contains(&chosen.size));
        assert!(MEASURES.contains(&chosen.measure));
        assert!(LEADINGS.contains(&chosen.leading));
        assert_eq!(measure_label(chosen.measure), "About 65 characters");
        assert_eq!(size_label(16.5), "16.5 pt");
        assert_eq!(size_label(18.0), "18 pt");
        assert_eq!(leading_label(1.55), "1.55");
        assert_eq!(leading_label(1.9), "1.9");
    }

    /// Готовые наборы: первый — сам Brevier, все значения — из списков
    /// выбора (иначе тонкая настройка показала бы не то), наборы разные,
    /// и свой набор ни с одним не совпадает.
    #[test]
    fn the_styles_are_made_of_the_choices() {
        assert_eq!(STYLES[0].set, Type::USUAL);
        assert_eq!(Type::USUAL.style(), Some(0));
        for (index, style) in STYLES.iter().enumerate() {
            assert!(SIZES.contains(&style.set.size), "{}", style.name);
            assert!(MEASURES.contains(&style.set.measure), "{}", style.name);
            assert!(LEADINGS.contains(&style.set.leading), "{}", style.name);
            assert_eq!(style.set.style(), Some(index), "{}", style.name);
        }
        let own = Type {
            size: 19.5,
            ..Type::USUAL
        };
        assert_eq!(own.style(), None);
    }

    /// Своё значение, вписанное руками, встаёт среди готовых на своё место;
    /// вне пределов — не значение.
    #[test]
    fn a_hand_written_value_joins_the_choices() {
        assert_eq!(choices(&SIZES, 16.5), SIZES.to_vec());
        let with = choices(&SIZES, 17.0);
        assert_eq!(with.len(), SIZES.len() + 1);
        assert_eq!(with[3], 17.0);
        assert_eq!(Type::size_from("17"), Some(17.0));
        assert_eq!(Type::size_from("170"), None);
        assert!(SIZES.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(
            SIZES
                .iter()
                .all(|size| Type::size_from(&size.to_string()) == Some(*size))
        );
        assert_eq!(Type::leading_from("0.5"), None);
        assert_eq!(Type::measure_from("NaN"), None);
        for face in Face::ALL {
            assert_eq!(Face::from_name(face.name()), Some(face));
        }
    }

    #[test]
    fn an_underscore_in_a_fragment_finds_its_heading() {
        assert_eq!(anchor("Technical summary"), anchor("technical_summary"));
        assert_eq!(anchor("#c_qdpll5".trim_start_matches('#')), "c-qdpll5");
    }
}
