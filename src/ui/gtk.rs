//! Окно Brevier на GTK4.
//!
//! Статья рисуется одним `GtkTextView`, а не набором виджетов на абзац:
//! выделение должно идти через весь документ, а не обрываться на границе
//! абзаца. Тем же решением бесплатно приходят копирование, контекстное меню,
//! точное оглавление по меткам в тексте и доступность через AT-SPI.
//!
//! Тулкит живёт только здесь. Разбор адреса, история, оглавление и тексты
//! ошибок лежат в ядре и про GTK не знают ничего.

// На Windows окно — оконная программа, а не консольная: иначе запуск из меню
// «Пуск» поднимал бы рядом пустую консоль. `--help` и `--version` при этом
// видны, только если вывод перенаправлен; в консоли отвечает `brevier.exe`.
#![cfg_attr(windows, windows_subsystem = "windows")]

use brevier::lang::{self, marked, tr, trn};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

mod article;
mod drawing;
mod formula;
mod margin;
mod paper;
mod sharp;
mod timing;
// Коллекция шрифтов нужна только Windows; тест — везде.
#[cfg(any(windows, test))]
mod ttc;

use article::Article;
use formula::Formula;
use margin::{Ask, Form};
use sharp::Sharp;

use gtk::gio;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{Application, ApplicationWindow};

use brevier::address::{self, Address, Internal, Repo};
use brevier::failure::{Failure, describe, describe_page};
use brevier::media::{self, Raster, Source};
use brevier::notes::{self, Notes};
use brevier::outline::{
    self, ALERT_SIZE, ALERT_TRACKING, CODE_GAP, CODE_SIZE, Face, HANG, HEADING_WEIGHTS, HEADINGS,
    INDENT, NOTE_HANG, NOTE_INDENT, NOTE_SIZE, NOTEREF_RISE, NOTEREF_SIZE, PAD_SIZE, SUB_DROP,
    TEXT_SIZE, Type, ZOOM_NORMAL, ZOOM_STEPS, clip,
};
use brevier::page::{self, Block};
use brevier::palette::{
    self, FOUND, FOUND_HERE, FOUND_INK, Paper, Theme, colors, picture_paper, rgb,
};
use brevier::reading::{self, Progress, Readings};
use brevier::save;
use brevier::store::{self, HINTS, Hint, Marks, Printing, Settings, Store};
use brevier::{Document, History, UserAgent};

const APP_ID: &str = "io.github.gurov.brevier";

thread_local! {
    /// Когда приложение нарисовало первый кадр первого окна. Запуск без
    /// адреса, начатый раньше, нового окна не открывает (`main`).
    static FIRST_FRAME: Cell<Option<SystemTime>> = const { Cell::new(None) };
}

/// Переменная, в которой каждый запуск несёт главному экземпляру время
/// своего начала, в миллисекундах от эпохи (`ApplicationFlags::SEND_ENVIRONMENT`).
const LAUNCHED_AT: &str = "BREVIER_LAUNCHED_AT";

/// Высота полосы прогресса внизу статьи (#19), в точках.
const BAR_HEIGHT: i32 = 7;
/// Сколько читатель «здесь» после последнего движения: экран текста читают
/// около минуты, три — с запасом на длинный абзац.
const PRESENT: Duration = Duration::from_secs(180);
/// Сколько висит предложение «Continue from N%» (#19).
const OFFER_FOR: Duration = Duration::from_secs(60);
/// Начало адреса поиска по архиву (#8): его ставит `Ctrl+Shift+F`.
const ARCHIVE_SEARCH: &str = "brevier:archive?q=";
const MONO_FAMILY: &str = "Noto Sans Mono";
/// Жирность в единицах Pango: свойство тега — целое, а не перечисление.
const BOLD: i32 = 700;
/// Ширина полки: с чего она начинает и в каких пределах её тянут
/// за делитель. Верхний предел ещё и упирается в меру статьи: ужать
/// колонку текста делитель не даёт.
const TOC_WIDTH: i32 = 260;
const TOC_MIN: i32 = 150;
const TOC_MAX: i32 = 520;
/// Сколько строк отводим пункту полки. Что не влезло — многоточие.
/// Заголовки бывают длинными, и обрезанный заголовок хуже длинного:
/// по нему не опознать раздел, ради которого в полку и смотрят.
const TOC_LINES: i32 = 5;
/// Длиннее этого заголовок в полку не отдаём вовсе: раскладывать абзац,
/// от которого видно пять строк, незачем.
const TOC_CHARS: usize = 300;
/// Сколько знаков влезает на корешок вкладки.
const TAB_LABEL: usize = 24;
/// Естественная ширина подписи в рамке картинки, в знаках. Подпись всё равно
/// переносится по всей ширине рамки; число только не даёт ей просить больше.
/// Без него переносимая метка GTK просит ширину всего текста в одну строку,
/// и длинный `alt` раздвигал колонку за меру — у nngroup до края окна.
const CAPTION_CHARS: i32 = 40;

/// Докуда растёт список подсказок. Восемь строк в две строчки каждая —
/// и ни пикселем больше: подсказка помогает выбрать, а не читать.
const HINT_HEIGHT: i32 = 330;

/// Уже этого список не показываем, даже если адресная строка уже: в узком
/// окне она короче адреса, и подсказка из одних многоточий не подсказка.
const HINT_WIDTH: i32 = 420;

/// Как называется дверь снаружи: действие окна, которым второй запуск
/// передаёт адрес уже открытому.
const OPEN_ACTION: &str = "open-address";

/// Докуда растёт «Loading…», прежде чем начать сначала.
const LOADING_DOTS: usize = 10;
/// Что говорим на странице, оказавшейся списком ссылок, а не статьёй.
const LISTING: &str = marked("A list of links, not an article — pick one to read.");
const SERVED_MARKDOWN: &str = marked("Served as Markdown by the site — the author's exact text.");
/// Чем и как отмечена страница, приехавшая по `http://`.
const INSECURE_ICON: &str = "channel-insecure-symbolic";
const INSECURE: &str = marked(
    "Not secure: this page came over plain http, so anyone on the way can read and change it.",
);
/// Метка, которой прокручивают буфер: одна на все прыжки.
const JUMP: &str = "brevier-jump";
/// Сколько кадров ждём, пока картинки и таблицы займут своё место.
const SETTLE_FRAMES: u8 = 45;
/// Куда по высоте окна ставить заголовок, к которому прыгнули: вплотную
/// к кромке он выглядит обрезанным.
const ANCHOR_ALIGN: f64 = 0.1;

/// Что окно отвечает в терминале. Оно запускается строкой, значит обязано
/// уметь объяснить себя там же: `--help` у окна — такая же часть продукта,
/// как и у cli.
const HELP: &str = "\
brevier-ui — the Brevier window: reading without JavaScript, in the typography
you chose rather than the one the site shipped.

Usage: brevier-ui [options] [<url|feed://…|gh:owner/repo|path>…]

Every address opens in its own tab; without one the window starts on its intro
page. Brevier is a single application: a second launch adds a window to the one
already running.

Options:
  -h, --help     this text
  -V, --version  version

Keys: Ctrl+L the address bar, Ctrl+T new tab, Ctrl+W close it, Ctrl+H what you
      have read, Ctrl+F find on page, Ctrl+S save the article, Ctrl+P print it,
      Ctrl+O hand the page to your system browser, Ctrl+plus/minus/0 zoom the
      page.

Pages you read are remembered: the address bar suggests them as you type, and
`brevier:history` lists them by day. The list is a plain text file under
$XDG_DATA_HOME/brevier (BREVIER_DATA_DIR moves it); deleting a line forgets
a page.
";

fn main() -> glib::ExitCode {
    timing::start();
    // Про саму программу отвечаем до того, как поднято приложение: у GTK
    // второй запуск отдаёт строку уже работающему экземпляру, и ответ вышел бы
    // в чужой терминал — в тот, из которого запустили первое окно.
    match answer(&std::env::args().skip(1).collect::<Vec<String>>()) {
        Some(Ok(text)) => {
            print!("{text}");
            return glib::ExitCode::SUCCESS;
        }
        Some(Err(text)) => {
            eprint!("{text}");
            return glib::ExitCode::FAILURE;
        }
        None => {}
    }

    // Время начала запуска — главному экземпляру, если им окажется
    // не этот процесс: щелчок, сделанный до того, как окно появилось,
    // нового окна не просит (`FIRST_FRAME`). Ставим, пока поток один:
    // менять окружение при живых потоках нельзя.
    let launched = timing::launched_at()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    // Безопасно: других потоков ещё нет.
    unsafe {
        std::env::set_var(LAUNCHED_AT, launched.to_string());
        // Окно Windows, не дожившее до первого кадра, — рисовать без
        // видеокарты (#61). Тоже окружение, тоже пока поток один.
        drawing::choose();
    }

    // Язык интерфейса — выбранный в настройках, иначе по системе. До всего,
    // что пишет слова: свои цвета, сессия, начальная страница.
    let chosen = Settings::load().language;
    CHOSEN_LANGUAGE.set(chosen);
    lang::set(chosen.unwrap_or_else(system_language));
    brevier::init_crypto();
    // fontconfig читает свой конфиг при первой отрисовке, поэтому до GTK;
    // на Windows шрифты отдаются Pango, а её карта шрифтов есть только после.
    #[cfg(not(windows))]
    use_bundled_fonts();

    let app = Application::builder()
        .application_id(APP_ID)
        // Адреса разбираем сами, поэтому GTK их трогать не должен.
        // Окружение второго запуска едет главному ради `LAUNCHED_AT`.
        .flags(
            gio::ApplicationFlags::HANDLES_COMMAND_LINE | gio::ApplicationFlags::SEND_ENVIRONMENT,
        )
        .build();

    // Иконка ставится на запуске приложения, а не в `main`: темы значков
    // до открытого дисплея ещё нет. Там же, раз на запуск и в фоне, — уборка
    // недельного кэша страниц: второй экземпляр сюда не доходит.
    app.connect_startup(|_| {
        timing::mark("startup: this process is the main one");
        // Пометка прошлого запуска (#57): умер посреди страницы — её сессия
        // сама не откроет. Только главный экземпляр: второй уходит раньше.
        brevier::guard::watch();
        drawing::starting();
        use_bundled_icon();
        #[cfg(windows)]
        use_bundled_fonts();
        timing::mark("startup: icon and fonts are in place");
        std::thread::spawn(|| {
            brevier::cache::Cache::open().prune();
            // Архив (#8): копия живёт, пока на неё указывает журнал, а у
            // закладки и у страницы с заметками (#39) — последняя навсегда.
            let kept = brevier::store::Store::open().copies();
            brevier::archive::Archive::open().prune(&kept, &brevier::notes::lasting());
        });
    });

    app.connect_command_line(|app, command_line| {
        let start: Vec<String> = command_line
            .arguments()
            .into_iter()
            .skip(1)
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();

        // Адрес, пришедший снаружи — из чата, почты, «открыть с помощью», —
        // ложится вкладкой в уже открытое окно. Это продуктовый выбор,
        // и он такой же, как у браузеров: ссылка означает «покажи мне ещё
        // одну страницу», а не «дай мне ещё одно окно». Второе окно
        // по-прежнему заводится запуском без адреса.
        // Действие висит на `ApplicationWindow`: только он и умеет
        // быть группой действий. Окно, которое ещё ни разу не было в фокусе,
        // тоже годится: адрес, пришедший, пока первое окно встаёт, иначе
        // открыл бы второе.
        let window = app
            .active_window()
            .or_else(|| app.windows().into_iter().next())
            .and_then(|window| window.downcast::<ApplicationWindow>().ok());
        match window {
            Some(window) if !start.is_empty() => {
                timing::mark("command line: the address goes to the open window");
                for text in &start {
                    ActionGroupExt::activate_action(&window, OPEN_ACTION, Some(&text.to_variant()));
                }
                window.present();
            }
            // Запуск без адреса — новое окно, но не тот, что начат раньше,
            // чем первое окно появилось: на Windows оно встаёт секундами,
            // и читатель, не увидев его, щёлкает по значку снова. Второе
            // окно ему не нужно, ему нужно первое. Сравниваем время начала,
            // а не время прихода: пока окно встаёт, главный экземпляр глух,
            // и второй запуск доходит до него уже после первого кадра.
            Some(window) if started_before_first_frame(command_line) => {
                timing::mark("command line: launched again while starting, the window is raised");
                window.present();
            }
            _ => {
                timing::mark("command line: building a window");
                build(app, start);
            }
        }
        glib::ExitCode::SUCCESS
    });

    timing::mark("GTK is next: registering on the session bus");
    app.run()
}

/// Начат ли этот запуск раньше, чем приложение нарисовало первый кадр.
/// Запуск без отметки (чужая сборка, `LAUNCHED_AT` не дошла) считается
/// поздним: лишнее окно лучше, чем несработавший щелчок.
fn started_before_first_frame(command_line: &gio::ApplicationCommandLine) -> bool {
    let Some(shown) = FIRST_FRAME.get() else {
        return true;
    };
    command_line
        .getenv(LAUNCHED_AT)
        .and_then(|value| value.as_str().parse::<u64>().ok())
        .map(|millis| SystemTime::UNIX_EPOCH + Duration::from_millis(millis))
        .is_some_and(|launched| launched < shown)
}

/// Ответ терминалу вместо окна — или `None`, если в строке одни адреса.
///
/// Читается до GTK, поэтому отвечает всегда тот процесс, которого спросили.
///
/// Всё, начинающееся с дефиса, считается ключом: адреса с него не начинаются,
/// и открывать вкладку на опечатке в ключе — худший из ответов, потому что
/// выглядит он как сломанная страница.
fn answer(args: &[String]) -> Option<Result<String, String>> {
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => return Some(Ok(HELP.to_owned())),
            "-V" | "--version" => {
                return Some(Ok(format!("brevier-ui {}\n", env!("CARGO_PKG_VERSION"))));
            }
            _ if arg.starts_with('-') && arg != "-" => {
                return Some(Err(format!("brevier-ui: unknown option `{arg}`\n\n{HELP}")));
            }
            _ => {}
        }
    }
    None
}

/// Виджеты окна. Живут отдельно от данных: GTK-виджеты сами по себе
/// разделяемые и изменяемые, а вот состояние вкладок требует `RefCell`,
/// и держать их вместе значило бы занимать заём на каждый чих.
#[derive(Clone)]
struct Ui {
    window: ApplicationWindow,
    notebook: gtk::Notebook,
    entry: gtk::Entry,
    back: gtk::Button,
    forward: gtk::Button,
    /// История посещённого. Место ей рядом с «назад» и «вперёд»: это тоже
    /// навигация, только не по ссылкам, а по времени.
    history: gtk::Button,
    /// Подсказки адресной строки: список под ней, как в любом браузере.
    /// Не `autohide`: всплывающее окно, забирающее себе клавиатуру, отняло
    /// бы её у строки, в которой в этот момент печатают.
    hints: gtk::Popover,
    hint_list: gtk::ListBox,
    /// Строку адреса окно правит и само — при каждом переходе. Пока правит,
    /// подсказки молчат: список, выскакивающий после каждой загруженной
    /// страницы, — это не помощь.
    quiet: Rc<Cell<bool>>,
    contents: gtk::ListBox,
    /// Полка целиком: подпись, черта и прокрутка под ними. Прячется
    /// и показывается она, а не список, — подпись обязана уходить вместе
    /// с оглавлением.
    shelf: gtk::Box,
    /// Окно прокрутки полки. Нужно отдельно: по нему подсвеченную строку
    /// доводят до глаз, когда оглавление длиннее полки.
    shelf_view: gtk::ScrolledWindow,
    /// Делитель окна: ширину полки читатель задаёт перетаскиванием.
    split: gtk::Paned,
    /// Ширина полки, которую выбрал читатель. Храним ширину, а не позицию
    /// делителя: позиция считается от левого края, полка стоит у правого,
    /// и при смене размера окна одна и та же позиция означала бы разную
    /// ширину.
    shelf_width: Rc<Cell<i32>>,
    show_contents: gtk::ToggleButton,
    /// Меню в шапке: настройки, история, закладки. Раньше здесь была
    /// шестерёнка, открывавшая отдельное окно настроек; теперь это выпадающее
    /// меню, а сами настройки живут вкладкой, а не отдельным окном.
    menu: gtk::MenuButton,
    /// Ступень масштаба. Появляется в шапке, только когда она не сто
    /// процентов, и одним нажатием возвращает к ним: панель не свалка,
    /// а кнопка, которая всегда показывает «100%», не говорит ничего.
    zoom_level: gtk::Button,
    save: gtk::Button,
    /// Закладка на открытую страницу. Кнопка, а не строка настроек:
    /// решение это не «раз и надолго», а про ту страницу, что сейчас
    /// на экране, — и состояние своё она показывает сама, значком.
    star: gtk::Button,
    /// Строка состояния внизу: что сохранилось, что не загрузилось.
    notice: gtk::Label,
    /// «Continue from 43%» (#19): предложение, а не прыжок — кнопкой рядом
    /// со строкой состояния.
    offer: gtk::Button,
    /// Тонкая полоса внизу статьи: докуда дочитано и точки разделов —
    /// как в читалках книг (CoolReader). Рисует `draw_bar`.
    bar: gtk::DrawingArea,
    /// Поиск по странице: строка внизу окна, как в браузерах.
    search: gtk::SearchBar,
    needle: gtk::SearchEntry,
    tally: gtk::Label,
    /// Свои цвета страницы. Тема GTK красит окно, эта таблица — текст.
    paint: gtk::CssProvider,
}

/// Вкладка: своя статья, своя история, своё место в тексте.
///
/// Место хранить не нужно: у каждой вкладки собственный `ScrolledWindow`,
/// и он помнит прокрутку сам.
struct Tab {
    id: u64,
    view: gtk::TextView,
    label: gtk::Label,
    history: History,
    /// Ссылки в тексте: где начинается, где кончается, куда ведёт.
    links: Vec<page::Link>,
    /// Ссылка под отметкой клавиатуры — номер в `links` (#34). Новая
    /// отрисовка её снимает: тег уходит вместе с текстом.
    focus: Option<usize>,
    /// Куда прыгать по оглавлению — смещения в буфере, а не доли высоты.
    marks: Vec<page::Mark>,
    /// Начала всех абзацев: ими полка делит длинный раздел, где читатель (#19).
    leads: Vec<page::Mark>,
    /// Якоря заголовков: по ним находится место для ссылки вида `#anchor`.
    anchors: Vec<(String, usize)>,
    /// Места картинок в тексте.
    shots: Vec<Shot>,
    /// Таблицы страницы — для поиска и копирования (#10).
    tables: Vec<TableCells>,
    /// Навигация сайта: его меню и подвал. Свойство страницы, а не вкладки,
    /// — у каждого сайта своё.
    site: Vec<Entry>,
    /// Ленты, объявленные страницей. Тоже свойство страницы.
    feeds: Vec<Entry>,
    /// Точки входа в документацию проекта. Свойство репозитория, а не файла:
    /// при переходе между файлами одного проекта заново не ищутся.
    entries: Vec<Entry>,
    /// Для какого проекта они найдены. Ставится до того, как проба вернулась,
    /// иначе каждый открытый файл запускал бы её снова.
    entries_for: Option<Repo>,
    /// Что показано. Нужно для сохранения: на экране текст уже разложен
    /// по буферу, а на диск ложится markdown.
    document: Option<Document>,
    /// Номер загрузки. Ответ брошенной страницы отличаем по нему: отменить
    /// синхронный `ureq` нечем, но и слушать его уже незачем.
    generation: u64,
    /// Страница едет прямо сейчас. По нему живёт счётчик точек в слове
    /// «Loading»: номера загрузки мало — он остаётся тем же и после того,
    /// как страница приехала.
    loading: bool,
    /// Куда вернуть читателя, когда страница приедет: смещение в буфере
    /// из сохранённой сессии. Живёт во вкладке, а не в аргументах `open`,
    /// потому что нужно ровно один раз и ровно после загрузки.
    resume: Option<i32>,
    /// Копия только что загруженной страницы в архиве (#8): путь для строки
    /// журнала. Живёт до показа страницы — ровно как `resume`.
    copy: Option<String>,
    /// Прогресс чтения открытой страницы (#19): что прочитано, где место.
    progress: Option<Progress>,
    /// Страницу открыли заново — ссылкой, адресом, из истории, — а не шагом
    /// «назад/вперёд»: только тогда предлагаем продолжить с прошлого места.
    fresh_visit: bool,
    /// Вкладка есть, страницы ещё нет: так возвращается из сессии всё,
    /// кроме той вкладки, что была впереди. Грузится она в тот миг,
    /// когда на неё переключились, — десять восстановленных вкладок
    /// не должны означать десять запросов на старте.
    pending: bool,
    /// На какой ступени масштаба вкладка сейчас нарисована. Масштаб общий
    /// на окно; если читатель сменил его, пока эта вкладка была в фоне,
    /// при показе её надо перерисовать под новую ступень.
    zoom_seen: usize,
    /// Под какой набор читателя (#4) она нарисована: сменили в настройках —
    /// перерисовать при показе, как при смене ступени.
    type_seen: Type,
    /// При какой плотности экрана (`scale_factor`) разобраны её картинки.
    /// Окно переехало на другой экран — перерисовать, как при смене ступени:
    /// картинки разбираются в пикселях экрана (#15).
    density_seen: i32,
    /// На какую бумагу легли прозрачные места её картинок: высокий контраст
    /// кладёт их на белую (#44), читатель выбирает тон (#53). Сменилась —
    /// перерисовать при показе.
    paper_seen: [u8; 3],
    /// Кэш «назад/вперёд»: уже показанные документы этой вкладки, по адресу.
    /// «Назад» рисует страницу из него сразу, без сети, — как bfcache
    /// у браузеров. Живёт ровно на путь истории: страницы, обрубленные
    /// новым переходом, из кэша уходят (`prune_pages`). Внутренние страницы
    /// (сама история) не кэшируются — они обязаны показывать то, что на диске.
    pages: HashMap<String, Document>,
    /// Уже скачанные картинки этой вкладки — сырые байты по адресу источника.
    /// Чтобы «назад» показывал их из памяти, а не тянул из сети заново. Общий
    /// на вкладку: одна и та же картинка на двух страницах качается один раз.
    blobs: Blobs,
    /// Это вкладка настроек, а не статья: `view` у неё заглушка, истории нет,
    /// в сессию она не едет и на масштаб не отзывается. Одна на окно.
    settings: bool,
    /// Заметки показанной статьи (#39): места в буфере — для полки, полосы
    /// и щелчка по отмеченному.
    notes: Vec<Noted>,
}

/// Заметка на открытой странице (#39): номер, место в буфере (`None` —
/// цитаты на странице больше нет), цитата строкой полки, приписанное
/// и картинки читателя (#42) — имена файлов.
#[derive(Clone)]
struct Noted {
    id: u64,
    place: Option<(i32, i32)>,
    quote: String,
    text: String,
    pictures: Vec<String>,
}

impl Noted {
    /// Есть что показать на поле: слова или картинка.
    fn says(&self) -> bool {
        !self.text.is_empty() || !self.pictures.is_empty()
    }
}

/// Сколько байтов картинок держим на вкладке, прежде чем вытеснять старые.
/// Читательская сессия иначе набрала бы сотни мегабайт за день; вытесняем
/// по возрасту — самое старое первым.
const BLOB_BUDGET: usize = 48 * 1024 * 1024;

/// Кэш сырых байтов картинок вкладки с потолком по объёму.
#[derive(Default)]
struct Blobs {
    map: HashMap<String, Arc<Vec<u8>>>,
    /// Порядок прихода — по нему вытесняем старое, когда упёрлись в потолок.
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

struct State {
    tabs: Vec<Tab>,
    next_id: u64,
    /// Тема общая для всех вкладок: это настройка читателя, а не страницы.
    dark: bool,
    /// Высокий контраст (#44), если читатель его выбрал; `None` — решает
    /// система, её ответ — в `system_contrast`.
    high_contrast: Option<bool>,
    /// Бумага светлой и тёмной темы (#53).
    paper: Paper,
    dark_paper: Paper,
    /// Просит ли высокий контраст система (`follow_system_contrast`).
    system_contrast: bool,
    /// Подписка на смену контраста в портале: уходит вместе с окном.
    contrast_watch: Option<gio::SignalSubscription>,
    /// Слежка за `colors.tsv` (#67): сохранил файл — окно перекрасилось.
    colors_watch: Option<gio::FileMonitor>,
    /// Вкладка настроек, если открыта, обновляет свой выбор бумаги и подпись
    /// своих цветов, когда файл поменялся.
    colors_shown: Option<Rc<dyn Fn()>>,
    /// Грузить ли картинки. Читатель волен выключить их кнопкой в панели:
    /// после отказа от JS декодер картинок — единственная серьёзная
    /// поверхность атаки, и закрыть её должно быть чем.
    images: bool,
    /// Класть ли копию каждой прочитанной страницы в архив (#8).
    archive: bool,
    /// Простым `.md`, а не сжатой (#43).
    plain_archive: bool,
    /// Своя строка User-Agent («For developers») и включена ли она.
    user_agent: String,
    own_user_agent: bool,
    /// Ступень масштаба — одна на окно, общая для всех страниц. Читатель
    /// выставляет её раз и ждёт её везде: разная по хостам ступень
    /// оборачивалась тем, что соседняя страница открывалась «странно».
    /// На диск по-прежнему не едет — только на этот запуск: иначе это уже
    /// хранилище настроек со своим форматом и починкой при обновлении.
    zoom: usize,
    /// Набор читателя (#4): гарнитура, кегль, мера, интерлиньяж, выключка.
    /// В отличие от ступени — на диске, в `settings.tsv`.
    typography: Type,
    /// Куда читатель уже ходил. Журнал на диске, свод в памяти: по нему
    /// строятся подсказки адресной строки, а страница истории читает файл
    /// заново — программа может быть открыта и дважды.
    store: Store,
    /// Страницы, отмеченные читателем. В памяти — чтобы звёздочка знала,
    /// зажигаться ли ей, не заглядывая на диск при каждом переходе.
    marks: Marks,
    /// Запомненные долгие чтения (#19): `reading.tsv`.
    readings: Readings,
    /// Заметки к страницам (#39): `notes.tsv`.
    notes: Notes,
    /// Показывать ли заметки рядом с текстом (#42): поле справа или под
    /// абзацем. Выключено — только подложка.
    show_notes: bool,
    /// Что печатать вместе со статьёй (раздел «Printing»).
    print: Printing,
    /// Принтер и лист последней печати: вторая печать за запуск начинается
    /// с них. На диск не едут — это забота системы печати.
    printer: Option<gtk::PrintSettings>,
    page_setup: Option<gtk::PageSetup>,
    /// Когда читатель последний раз что-то делал со страницей: листал,
    /// нажимал, водил мышью. Время чтения идёт, только пока это было
    /// недавно (`PRESENT`) и окно активно.
    last_input: Instant,
    /// Полоски долей прочитанного у строк оглавления: где начинается раздел,
    /// его доля и сама полоска.
    bars: Vec<(usize, Rc<Cell<f32>>, gtk::DrawingArea)>,
    /// Вехи раздела, где читатель, вставленные в полку (#19).
    inner: Option<Inner>,
    /// Предложение продолжить, которое сейчас висит у строки состояния:
    /// чья вкладка и куда.
    offered: Option<(u64, usize)>,
    /// Это окно отвечает за сессию: оно её подняло, оно её и пишет.
    /// Сессия одна на программу, а окон бывает несколько — иначе второе
    /// окно затирало бы вкладки первого своими.
    keeps_session: bool,
    /// Что сейчас в списке подсказок. Как и у полки: обработчик подключён
    /// один раз, а строка ищет себя по месту в списке.
    hints: Vec<String>,
    /// Поиск: строка одна на окно, поэтому и состояние одно.
    search: Search,
    /// Что делает строка полки. Полка одна на окно, значит и список один,
    /// а обработчик подключён раз при сборке: иначе на каждой открытой
    /// странице копился бы ещё один, со ссылками на прошлую.
    shelf: Vec<Row>,
}

/// Что нашёл поиск и на котором совпадении стоим.
#[derive(Default)]
struct Search {
    hits: Vec<Hit>,
    at: usize,
}

/// Совпадение поиска: в тексте буфера или в ячейке таблицы (#10) — текст
/// таблицы живёт в виджетах, а не в буфере.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    /// Смещения в буфере.
    Text(i32, i32),
    /// Номер таблицы на странице, номер ячейки в ней по порядку чтения
    /// и смещения в тексте ячейки — в символах.
    Cell {
        table: usize,
        cell: usize,
        from: usize,
        to: usize,
    },
    /// Нарисованная формула (#16) — целиком; смещение её знака в буфере.
    Formula(i32),
}

/// Таблица на странице: где её знак в буфере, её текст для буфера обмена
/// (`page::Table::text`), ячейки по порядку чтения и разметка каждой —
/// с неё подсветка поиска начинается заново (`mark_cells`).
#[derive(Clone)]
struct TableCells {
    at: i32,
    text: String,
    cells: Vec<gtk::Label>,
    markup: Vec<String>,
}

impl Hit {
    /// Место в документе — для порядка и для «ближайшего к видимому».
    /// Ячейка стоит там, где знак её таблицы.
    fn at(&self, tables: &[TableCells]) -> i32 {
        match *self {
            Hit::Text(from, _) | Hit::Formula(from) => from,
            Hit::Cell { table, .. } => tables.get(table).map_or(0, |table| table.at),
        }
    }
}

/// Место картинки в тексте.
///
/// В буфере на её месте стоит якорь с контейнером: сначала в нём заглушка,
/// после загрузки — сама картинка с подписью. Контейнер, а не текст, потому
/// что подменять текст пришлось бы вместе со всеми смещениями ссылок,
/// заголовков и совпадений поиска.
#[derive(Clone)]
struct Shot {
    source: Source,
    alt: String,
    /// Картинка внутри строки — обычно формула: у неё нет ни своей строки,
    /// ни подписи, и роста она с текст, а не с колонку.
    inline: bool,
    slot: Slot,
    /// Чтобы второй клик не начинал вторую загрузку той же картинки.
    busy: Rc<Cell<bool>>,
}

/// Куда приедет картинка.
///
/// Иллюстрация — в рамку-виджет на якоре: у неё своя строка, подпись
/// и меню по щелчку (#38). Формула — в холст прямо в буфере:
/// виджет посреди строки текста стоит прокрутки, и это замерено
/// (см. шапку `formula.rs`). У холста помним его место в буфере — по нему
/// формулу опускают под базовую линию (`sink`).
#[derive(Clone)]
enum Slot {
    Frame(gtk::Box),
    Canvas(Formula, i32),
}

impl Shot {
    fn new(source: &Source, alt: &str, inline: bool, slot: Slot) -> Self {
        Shot {
            source: source.clone(),
            alt: alt.to_owned(),
            inline,
            slot,
            busy: Rc::new(Cell::new(false)),
        }
    }
}

impl Slot {
    fn frame(&self) -> Option<&gtk::Box> {
        match self {
            Slot::Frame(frame) => Some(frame),
            Slot::Canvas(..) => None,
        }
    }
}

impl State {
    fn find(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    /// Чем печатать: выбор читателя, а пока его нет — что говорит система.
    fn theme(&self) -> Theme {
        Theme {
            dark: self.dark,
            high: self.high_contrast.unwrap_or(self.system_contrast),
            paper: self.paper,
            dark_paper: self.dark_paper,
        }
    }
}

/// Точка входа в документацию проекта: строка полки, ведущая в другой файл.
#[derive(Clone)]
struct Entry {
    title: String,
    address: Address,
}

/// Что делает строка полки. Две группы рядом означают две разные работы:
/// строка оглавления прокручивает открытый документ, строка проекта уводит
/// в другой файл.
#[derive(Clone)]
enum Row {
    Jump(i32),
    /// Веха внутри раздела, где читатель (#19): прыжок, как у `Jump`, но строка
    /// временная — уходит, когда читатель уходит из раздела.
    Inner(i32),
    Open(Address),
    /// Заметка (#39): её номер и место; без места — прыгать некуда.
    Note(u64, Option<i32>),
    /// Подпись над группой, а не строка: нажать её нельзя.
    Header,
}

thread_local! {
    /// Язык, выбранный в настройках (`None` — как в системе). Один на все
    /// окна процесса: каждое пишет `settings.tsv` из своего состояния,
    /// и выбор, сделанный в одном, другое затёрло бы.
    static CHOSEN_LANGUAGE: Cell<Option<lang::Lang>> = const { Cell::new(None) };
}

/// Первый из языков системы, который у нас есть (`LANGUAGE`, `LC_ALL`,
/// `LC_MESSAGES`, `LANG`; на Windows — язык пользователя), иначе английский.
fn system_language() -> lang::Lang {
    lang::pick(glib::language_names().iter().map(|name| name.as_str()))
}

fn build(app: &Application, start: Vec<String>) {
    // Настройки поднимаем до виджетов: выставить их потом значило бы
    // дёрнуть все обработчики разом и на глазах у читателя перекрасить
    // окно из светлого в тёмное.
    let settings = Settings::load();
    // Свои цвета (#67) — до первого цвета окна: бумага читателя может быть ими.
    brevier::store::load_own_colors();
    timing::mark("window: settings read");
    // Своя строка User-Agent читателя — до первого запроса окна.
    brevier::fetch::use_readers_agent(settings.readers_agent());
    let ui = Ui {
        window: ApplicationWindow::builder()
            .application(app)
            .title("Brevier")
            .default_width(1100)
            .default_height(800)
            .build(),
        notebook: gtk::Notebook::builder().scrollable(true).build(),
        entry: gtk::Entry::builder()
            // Поисковик назван до первой буквы (#50): «address or search»
            // тестер прочёл как «адрес», поиска не заметил.
            .placeholder_text(lang::fill(
                tr("Search {engine} or type an address"),
                &[("engine", brevier::hosts::SEARCH_NAME)],
            ))
            .hexpand(true)
            .build(),
        back: gtk::Button::from_icon_name("go-previous-symbolic"),
        forward: gtk::Button::from_icon_name("go-next-symbolic"),
        history: gtk::Button::from_icon_name("document-open-recent-symbolic"),
        hints: gtk::Popover::builder()
            .autohide(false)
            .has_arrow(false)
            .position(gtk::PositionType::Bottom)
            .build(),
        hint_list: gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            // Строка подсказки фокуса не берёт: щелчок по ней не должен
            // уводить курсор из адресной строки — иначе строка теряет фокус
            // раньше, чем щелчок доходит до списка.
            .can_focus(false)
            .build(),
        quiet: Rc::new(Cell::new(false)),
        contents: gtk::ListBox::builder()
            // Выделение здесь не выбор, а «вы сейчас здесь»: строку под
            // глазами полка отмечает сама, по ходу чтения.
            .selection_mode(gtk::SelectionMode::Single)
            .build(),
        shelf: gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .width_request(TOC_MIN)
            .visible(false)
            .build(),
        shelf_view: gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build(),
        split: gtk::Paned::builder()
            .orientation(gtk::Orientation::Horizontal)
            // Лишнее место при смене размера окна достаётся статье,
            // полка держит свою ширину.
            .resize_start_child(true)
            .resize_end_child(false)
            // Ужать статью уже меры делитель не даст: мера — обещание
            // продукта, а не предпочтение читателя.
            .shrink_start_child(false)
            .shrink_end_child(false)
            .vexpand(true)
            .build(),
        shelf_width: Rc::new(Cell::new(settings.shelf_width.unwrap_or(TOC_WIDTH))),
        show_contents: gtk::ToggleButton::builder()
            .icon_name("view-list-symbolic")
            .tooltip_text(tr("Contents"))
            .active(settings.shelf)
            .sensitive(false)
            .build(),
        menu: gtk::MenuButton::builder()
            .icon_name("open-menu-symbolic")
            .tooltip_text(tr("Menu"))
            .build(),
        zoom_level: gtk::Button::builder()
            .tooltip_text(tr("Reset zoom (Ctrl+0)"))
            .visible(false)
            .build(),
        save: gtk::Button::from_icon_name("document-save-symbolic"),
        star: gtk::Button::from_icon_name("non-starred-symbolic"),
        notice: gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .hexpand(true)
            .margin_start(10)
            .margin_end(10)
            .margin_top(4)
            .margin_bottom(4)
            .visible(false)
            .build(),
        offer: gtk::Button::builder()
            .visible(false)
            .margin_end(10)
            .valign(gtk::Align::Center)
            // Справа и тогда, когда строка состояния уже погасла.
            .halign(gtk::Align::End)
            .hexpand(true)
            .build(),
        bar: gtk::DrawingArea::builder()
            .content_height(BAR_HEIGHT)
            .hexpand(true)
            .vexpand(false)
            .build(),
        search: gtk::SearchBar::builder().build(),
        needle: gtk::SearchEntry::builder()
            .placeholder_text(tr("find on page"))
            .hexpand(true)
            .build(),
        tally: gtk::Label::builder().width_chars(10).xalign(1.0).build(),
        paint: gtk::CssProvider::new(),
    };
    // Подпись над полкой. Стоит над прокруткой, а не первой строкой
    // списка: иначе она уезжает вверх вместе с оглавлением ровно тогда,
    // когда по ней сверяются.
    let shelf_title = gtk::Label::builder()
        .label(tr("Contents"))
        .xalign(0.0)
        .margin_start(10)
        .margin_end(10)
        .margin_top(8)
        .margin_bottom(8)
        .build();
    shelf_title.add_css_class("shelf-title");
    ui.shelf_view.set_child(Some(&ui.contents));
    ui.shelf.append(&shelf_title);
    ui.shelf
        .append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    ui.shelf.append(&ui.shelf_view);
    ui.shelf.add_css_class("shelf");
    ui.shelf_view.add_css_class("shelf");
    ui.contents.add_css_class("shelf");
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &ui.paint,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
    ui.notebook.set_hexpand(true);
    ui.notebook.set_vexpand(true);
    // Полоса — часть страницы, и фон у неё бумажный, а не окна.
    ui.bar.add_css_class("page");
    ui.back.set_sensitive(false);
    ui.forward.set_sensitive(false);
    ui.forward.set_tooltip_text(Some(tr("Forward (Alt+→)")));

    let new_tab_button = gtk::Button::from_icon_name("tab-new-symbolic");
    new_tab_button.set_tooltip_text(Some(tr("New tab (Ctrl+T)")));

    // Подсказки висят на самой строке, а не на окне: тогда GTK сам держит
    // их под ней при смене размера окна.
    let hint_pane = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(HINT_HEIGHT)
        .child(&ui.hint_list)
        .build();
    ui.hints.set_child(Some(&hint_pane));
    ui.hints.set_parent(&ui.entry);
    ui.hints.add_css_class("hints");
    ui.hint_list.add_css_class("hints");
    ui.history.set_tooltip_text(Some(tr("History (Ctrl+H)")));

    let header = gtk::HeaderBar::builder().build();
    header.pack_start(&ui.back);
    header.pack_start(&ui.forward);
    header.pack_start(&ui.history);
    header.pack_start(&new_tab_button);
    header.pack_end(&ui.menu);
    header.pack_end(&ui.zoom_level);
    header.pack_end(&ui.show_contents);
    header.pack_end(&ui.save);
    header.pack_end(&ui.star);
    header.set_title_widget(Some(&ui.entry));
    ui.window.set_titlebar(Some(&header));

    let find_previous = gtk::Button::from_icon_name("go-up-symbolic");
    let find_next = gtk::Button::from_icon_name("go-down-symbolic");
    find_previous.set_tooltip_text(Some(tr("Previous (Shift+Enter)")));
    find_next.set_tooltip_text(Some(tr("Next (Enter)")));
    let find_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    find_row.set_margin_start(6);
    find_row.set_margin_end(6);
    find_row.append(&ui.needle);
    find_row.append(&ui.tally);
    find_row.append(&find_previous);
    find_row.append(&find_next);
    ui.search.set_child(Some(&find_row));
    ui.search.set_show_close_button(true);
    ui.search.connect_entry(&ui.needle);

    // Полоса прогресса (#19) — под статьёй, а не под полкой: она про текст.
    let reading_side = gtk::Box::new(gtk::Orientation::Vertical, 0);
    // Ширину места под статью поле заметок (#42) узнаёт от нулевого
    // виджета рядом с ней: встать справа или под абзацами.
    let width_watch = margin::Watch::new();
    reading_side.append(&width_watch);
    reading_side.append(&ui.notebook);
    reading_side.append(&ui.bar);
    ui.notebook.set_vexpand(true);
    ui.split.set_start_child(Some(&reading_side));
    ui.split.set_end_child(Some(&ui.shelf));

    // Поиск внизу, как в браузерах: строка приходит и уходит, и двигать
    // ради неё текст незачем.
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&ui.split);
    root.append(&ui.search);
    // Строка состояния и рядом — кнопка предложения, когда оно есть.
    let status = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    status.append(&ui.notice);
    status.append(&ui.offer);
    root.append(&status);
    ui.offer.add_css_class("flat");
    ui.window.set_child(Some(&root));
    ui.notice.add_css_class("caption");
    ui.save
        .set_tooltip_text(Some(tr("Save the article (Ctrl+S)")));
    ui.star
        .set_tooltip_text(Some(tr("Keep this page (Ctrl+D)")));

    let state = Rc::new(RefCell::new(State {
        tabs: Vec::new(),
        next_id: 0,
        dark: settings.dark,
        high_contrast: settings.high_contrast,
        paper: settings.paper,
        dark_paper: settings.dark_paper,
        system_contrast: false,
        contrast_watch: None,
        colors_watch: None,
        colors_shown: None,
        images: settings.images,
        archive: settings.archive,
        plain_archive: settings.plain_archive,
        user_agent: settings.user_agent.clone(),
        own_user_agent: settings.own_user_agent,
        zoom: ZOOM_NORMAL,
        typography: settings.typography,
        store: Store::open(),
        marks: Marks::open(),
        readings: Readings::open(),
        notes: Notes::open(),
        show_notes: settings.notes,
        print: settings.print,
        printer: None,
        page_setup: None,
        last_input: Instant::now(),
        bars: Vec::new(),
        inner: None,
        offered: None,
        // Сессию поднимает и пишет первое окно процесса. Второе окно —
        // это «открой мне ещё одну ссылку», а не «вот мои вкладки».
        keeps_session: OWNS_SESSION.with(|first| first.replace(false)),
        hints: Vec::new(),
        search: Search::default(),
        shelf: Vec::new(),
    }));
    apply_theme(&ui, &state);
    follow_system_contrast(&ui, &state);
    watch_own_colors(&ui, &state);
    reading_hooks(&ui, &state);
    {
        // Дверь снаружи: по ней приезжают адреса из второго запуска.
        // Действие принадлежит окну, а не приложению, — окон бывает
        // несколько, и адрес должен попасть в то, которое открыто сейчас.
        let window = ui.window.clone();
        let ui = ui.clone();
        let state = state.clone();
        let open = gio::SimpleAction::new(OPEN_ACTION, Some(glib::VariantTy::STRING));
        open.connect_activate(move |_, text| {
            let Some(address) = text
                .and_then(glib::Variant::str)
                .and_then(|text| address::parse(text).ok())
            else {
                return;
            };
            outside_tab(&ui, &state, address);
        });
        window.add_action(&open);
    }

    // ── сцепка виджетов с действиями
    {
        let ui = ui.clone();
        let state = state.clone();
        ui.entry.clone().connect_activate(move |entry| {
            let text = entry.text().to_string();
            match address::parse(&text) {
                Ok(address) => open_current(&ui, &state, address, true),
                Err(error) => {
                    let problem = describe(&error);
                    if let Some(tab) = current(&ui, &state) {
                        show_message(&tab, problem.headline, &problem.detail, &[]);
                    }
                }
            }
        });
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        ui.back
            .clone()
            .connect_clicked(move |_| step(&ui, &state, true));
    }
    // Боковые кнопки мыши — «назад» и «вперёд», как в любом браузере (#34).
    // Восьмая и девятая: так их называют и X11, и Wayland. Каждый жест
    // слушает свою кнопку, поэтому левую и среднюю он не трогает.
    for (button, backwards) in [(8, true), (9, false)] {
        let window = ui.window.clone();
        let ui = ui.clone();
        let state = state.clone();
        let side = gtk::GestureClick::builder()
            .button(button)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        side.connect_pressed(move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            step(&ui, &state, backwards);
        });
        window.add_controller(side);
    }
    {
        // История открывается вкладкой, как `Ctrl+H` в хроме: читатель
        // пришёл за ней, не бросив того, что читает.
        let ui = ui.clone();
        let state = state.clone();
        ui.history.clone().connect_clicked(move |_| {
            new_tab(&ui, &state, Some(Address::Internal(Internal::History)));
        });
    }
    {
        // Печатают — показываем, куда он уже ходил.
        let ui = ui.clone();
        let state = state.clone();
        ui.entry
            .clone()
            .connect_changed(move |_| offer_hints(&ui, &state));
    }
    {
        // Ушли из строки — список убираем: он висит над текстом статьи.
        let ui = ui.clone();
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(move |_| ui.hints.popdown());
        ui.entry.add_controller(focus);
    }
    {
        // Выбрали строку мышью.
        let ui = ui.clone();
        let state = state.clone();
        ui.hint_list.clone().connect_row_activated(move |_, row| {
            let chosen = state.borrow().hints.get(row.index() as usize).cloned();
            if let Some(address) = chosen {
                take_hint(&ui, &state, &address);
            }
        });
    }
    {
        // Клавиши в адресной строке. Перехват до самой строки (`Capture`):
        // иначе Enter уходит в неё и открывает напечатанное, а не выбранное.
        let entry = ui.entry.clone();
        let ui = ui.clone();
        let state = state.clone();
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, _| {
            let shown = ui.hints.is_visible();
            match key {
                gtk::gdk::Key::Down if shown => walk_hints(&ui, 1),
                gtk::gdk::Key::Up if shown => walk_hints(&ui, -1),
                gtk::gdk::Key::Escape if shown => ui.hints.popdown(),
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter if shown => {
                    let chosen = ui
                        .hint_list
                        .selected_row()
                        .and_then(|row| state.borrow().hints.get(row.index() as usize).cloned());
                    match chosen {
                        Some(address) => take_hint(&ui, &state, &address),
                        // Ничего не выбрано — открывается напечатанное,
                        // и список просто уходит с дороги.
                        None => {
                            ui.hints.popdown();
                            return glib::Propagation::Proceed;
                        }
                    }
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        entry.add_controller(keys);
    }
    {
        // Всплывающее окно обязано отцепиться от строки раньше, чем строку
        // разберут: иначе GTK жалуется на виджет с ребёнком при разборке.
        let hints = ui.hints.clone();
        ui.entry.clone().connect_destroy(move |_| hints.unparent());
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        ui.forward
            .clone()
            .connect_clicked(move |_| step(&ui, &state, false));
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        new_tab_button.connect_clicked(move |_| {
            new_tab(&ui, &state, None);
        });
    }
    // Двойной щелчок по пустому месту полосы вкладок — новая вкладка, как
    // в браузерах (мейнтейнер, 10 ноября 2026). Пустое место — сама полоса
    // (узлы `tabs` и `header` блокнота): вкладка, её крестик, стрелки
    // прокрутки и страница под полосой — другие узлы, и щелчок по ним
    // остаётся их щелчком. Полосы нет, пока вкладка одна.
    {
        let notebook = ui.notebook.clone();
        let ui = ui.clone();
        let state = state.clone();
        let twice = gtk::GestureClick::builder()
            .button(gtk::gdk::BUTTON_PRIMARY)
            .build();
        twice.connect_pressed(move |gesture, presses, x, y| {
            if presses != 2 {
                return;
            }
            let empty = gesture
                .widget()
                .and_then(|notebook| notebook.pick(x, y, gtk::PickFlags::DEFAULT))
                .is_some_and(|hit| matches!(hit.css_name().as_str(), "tabs" | "header"));
            if empty {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                new_tab(&ui, &state, None);
            }
        });
        notebook.add_controller(twice);
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        ui.save
            .clone()
            .connect_clicked(move |_| ask_where_to_save(&ui, &state));
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        ui.star
            .clone()
            .connect_clicked(move |_| keep_page(&ui, &state));
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        ui.zoom_level
            .clone()
            .connect_clicked(move |_| zoom_by(&ui, &state, 0));
    }

    // ── поиск по странице
    {
        let ui = ui.clone();
        let state = state.clone();
        ui.needle.clone().connect_search_changed(move |entry| {
            find(&ui, &state, &entry.text(), true);
        });
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        ui.needle
            .clone()
            .connect_activate(move |_| step_hit(&ui, &state, true));
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        find_next.connect_clicked(move |_| step_hit(&ui, &state, true));
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        find_previous.connect_clicked(move |_| step_hit(&ui, &state, false));
    }
    {
        // Shift+Enter — назад. Отдельным контроллером: у `SearchEntry`
        // сигнал `activate` про модификаторы ничего не знает.
        let needle = ui.needle.clone();
        let ui = ui.clone();
        let state = state.clone();
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let shift = modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK);
            if shift && matches!(key, gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter) {
                step_hit(&ui, &state, false);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        needle.add_controller(keys);
    }
    {
        // Строку закрыли — подсветку убираем: жёлтые пятна в тексте
        // после поиска читать мешают.
        let ui = ui.clone();
        let state = state.clone();
        ui.search
            .clone()
            .connect_search_mode_enabled_notify(move |bar| {
                if bar.is_search_mode() {
                    find(&ui, &state, &ui.needle.text(), true);
                } else {
                    find(&ui, &state, "", true);
                    if let Some(view) = current(&ui, &state) {
                        view.grab_focus();
                    }
                }
            });
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        ui.show_contents.clone().connect_toggled(move |button| {
            ui.shelf
                .set_visible(button.is_active() && button.is_sensitive());
            fit_shelf(&ui);
            remember_settings(&ui, &state);
        });
    }
    {
        // Делитель подвинули — запоминаем ширину полки, а не позицию.
        //
        // Пока мы позицию не поставили, ею распоряжается GTK, и полка
        // у него схлопнута до `width_request`: принять это за выбор
        // читателя значит выбор потерять.
        let ui = ui.clone();
        ui.split.clone().connect_position_notify(move |split| {
            if !ui.shelf.is_visible() || !split.is_position_set() {
                return;
            }
            let width = split.width();
            if width > 0 {
                ui.shelf_width
                    .set((width - split.position()).clamp(TOC_MIN, TOC_MAX));
            }
        });
    }
    {
        // Строка полки делает одно из двух: прокручивает открытый документ
        // или уводит в другой файл проекта. Что именно — знает состояние,
        // а обработчик один на всю жизнь окна.
        let ui = ui.clone();
        let state = state.clone();
        ui.contents.clone().connect_row_activated(move |_, row| {
            let act = state
                .borrow()
                .shelf
                .get(row.index().max(0) as usize)
                .cloned();
            match act {
                Some(Row::Jump(offset) | Row::Inner(offset)) => {
                    if let Some(view) = current(&ui, &state) {
                        // Доводим прокрутку до конца, а не прыгаем один раз:
                        // пока картинки и таблицы добирают высоту, одиночный
                        // прыжок промахивается мимо заголовка — и на полке
                        // загорается соседний пункт.
                        settle(&view, offset, ANCHOR_ALIGN);
                    }
                }
                Some(Row::Open(address)) => open_current(&ui, &state, address, true),
                Some(Row::Note(note, Some(offset))) => {
                    if let Some(view) = current(&ui, &state) {
                        settle(&view, offset, ANCHOR_ALIGN);
                        // И её карточка на поле (#42) — у своей строки.
                        if let Some(margin) = article::margin_of(&view) {
                            margin.choose(note);
                        }
                    }
                }
                // Цитаты на странице больше нет: меню скажет это и даст
                // убрать заметку.
                Some(Row::Note(note, None)) => {
                    if let Some(id) = current_id(&ui, &state) {
                        note_menu(&ui, &state, id, note, row.upcast_ref(), None);
                    }
                }
                Some(Row::Header) | None => {}
            }
        });
    }
    {
        // Сигнал приходит посреди работы самого `Notebook`: страница ещё
        // добавляется или удаляется, у нового ребёнка раскладки нет. Трогать
        // виджеты в этот момент — способ получить от GTK жалобу на снимок
        // виджета без раскладки, поэтому приводим окно в порядок следующим
        // холостым ходом, когда перестройка закончится.
        let ui = ui.clone();
        let state = state.clone();
        ui.notebook.clone().connect_switch_page(move |_, _, _| {
            let ui = ui.clone();
            let state = state.clone();
            glib::idle_add_local_once(move || {
                sync(&ui, &state, None);
                wake_tab(&ui, &state);
                resume_place(&ui, &state);
                rezoom_current(&ui, &state);
                lay_current_notes(&ui, &state);
                remember_session(&ui, &state);
            });
        });
    }
    {
        // Окно переехало на экран другой плотности: картинки открытой вкладки
        // разобраны под прежнюю — перерисовать (#15). Фоновые догонят при показе.
        let ui = ui.clone();
        let state = state.clone();
        ui.window.clone().connect_scale_factor_notify(move |_| {
            rezoom_current(&ui, &state);
        });
    }

    {
        let ui = ui.clone();
        let state = state.clone();
        width_watch.set_on(move |_| lay_current_notes(&ui, &state));
    }

    keyboard(&ui, &state, app);

    // ── стартовые вкладки: по адресу на каждый аргумент
    let addresses: Vec<Address> = start
        .iter()
        .filter_map(|text| address::parse(text).ok())
        .collect();
    if addresses.is_empty() {
        // Названного адреса нет — значит окно открывают «просто так»,
        // и вернуть надо то, что в нём было. Названный адрес сессию
        // не поднимает: попросили страницу, а не вчерашний день.
        let restored = state.borrow().keeps_session && restore_session(&ui, &state);
        if !restored {
            new_tab(&ui, &state, None);
        }
    } else {
        for address in addresses {
            outside_tab(&ui, &state, address);
        }
        // Открываем первую: читатель просил их в этом порядке, а не наоборот.
        ui.notebook.set_current_page(Some(0));
    }
    timing::mark("window: tabs are in place");

    {
        // Место в тексте меняется молча, без событий, — значит последний
        // снимок надо взять ровно перед тем, как окно закроется.
        let ui = ui.clone();
        let state = state.clone();
        ui.window.clone().connect_close_request(move |_| {
            remember_session(&ui, &state);
            // Ширина полки — тоже решение читателя, но извещение о ней
            // приходит на каждый пиксель перетаскивания: писать файл там
            // значит писать его сотню раз на один жест.
            remember_settings(&ui, &state);
            glib::Propagation::Proceed
        });
    }

    watch_first_frame(&ui);
    timing::mark("window: built, presenting");
    ui.window.present();
}

/// Первый кадр окна: запомнить его время (`FIRST_FRAME`) и, если
/// идёт замер, записать веху. Способ рисования GTK выбирает при `realize`,
/// и падения в драйвере (#61) случаются там же — поэтому и он веха.
/// Дорисовал — снять пометку запуска (`drawing`).
fn watch_first_frame(ui: &Ui) {
    let ui = ui.clone();
    ui.window.clone().connect_realize(move |window| {
        if timing::on() {
            let renderer = window
                .renderer()
                .map(|renderer| renderer.type_().name().to_owned())
                .unwrap_or_else(|| "none".to_owned());
            timing::mark(&format!("window: realized, drawn by {renderer}"));
        }
        let Some(clock) = window.frame_clock() else {
            return;
        };
        let handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
        let id = clock.connect_after_paint({
            let handler = handler.clone();
            let ui = ui.clone();
            move |clock| {
                if FIRST_FRAME.get().is_none() {
                    FIRST_FRAME.set(Some(SystemTime::now()));
                    timing::mark("window: first frame drawn");
                }
                if let Some(said) = drawing::drawn() {
                    notice(&ui, said);
                }
                if let Some(id) = handler.borrow_mut().take() {
                    clock.disconnect(id);
                }
            }
        });
        handler.replace(Some(id));
    });
}

/// Отказ во вкладке: заголовок, объяснение и кнопки — копии страницы
/// (#9), «открыть снова» (#57) и системный браузер.
fn show_problem(
    ui: &Ui,
    state: &Rc<RefCell<State>>,
    id: u64,
    view: &gtk::TextView,
    problem: &Failure,
    external: &str,
) {
    // Копии (#9) открываются здесь же, во вкладке, — как ссылка.
    // Холостым ходом, а не из обработчика: открытие стирает буфер
    // с самой кнопкой, и кнопка, уничтоженная посреди своего же
    // сигнала, роняла окно (SIGSEGV).
    let mut buttons: Vec<gtk::Button> = problem
        .ways
        .iter()
        .map(|way| {
            let button = message_button(way.label);
            let (ui, state, target) = (ui.clone(), state.clone(), way.address.clone());
            button.connect_clicked(move |_| {
                let Ok(address) = address::parse(&target) else {
                    return;
                };
                // Копия — новый шаг истории; «открыть снова» (#57) — та же
                // страница, на которой вкладка и стоит.
                let here = state
                    .borrow_mut()
                    .find(id)
                    .and_then(|tab| tab.history.current().map(Address::display));
                let remember = here.as_deref() != Some(target.as_str());
                let (ui, state) = (ui.clone(), state.clone());
                glib::idle_add_local_once(move || {
                    open(&ui, &state, id, address, remember);
                });
            });
            button
        })
        .collect();
    buttons.extend(problem.offer_browser.then(|| browser_button(external)));
    show_message(view, problem.headline, &problem.detail, &buttons);
    let mut borrowed = state.borrow_mut();
    if let Some(tab) = borrowed.find(id) {
        tab.loading = false;
        tab.resume = None;
        tab.label.set_text(&clip(problem.headline, TAB_LABEL));
        tab.links.clear();
        tab.marks.clear();
        tab.anchors.clear();
        tab.shots.clear();
        tab.document = None;
    }
    drop(borrowed);
    sync(ui, state, None);
    // Вкладка с отказом — тоже открытая вкладка, и в сессии
    // ей место: читатель закрыл окно с ней и ждёт её обратно.
    remember_session(ui, state);
}

/// Открыть настройки вкладкой. Раньше это было отдельное окно; теперь —
/// страница внутри блокнота, чтобы всё жило в одном окне.
///
/// Вкладка одна: если она уже открыта, просто переключаемся на неё. Иначе
/// у окна оказались бы два экземпляра одних и тех же переключателей, а виджет
/// GTK живёт ровно в одном месте.
fn open_settings_tab(ui: &Ui, state: &Rc<RefCell<State>>) {
    if let Some(index) = state.borrow().tabs.iter().position(|tab| tab.settings) {
        ui.notebook.set_current_page(Some(index as u32));
        return;
    }

    let page = settings_page(ui, state);
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .vexpand(true)
        .child(&page)
        .build();
    // Тот же тон, что у страницы: холодная панель GTK рядом со слоновой
    // костью выдавала бы склейку из двух окон.
    scroller.add_css_class("page");
    page.add_css_class("page");

    let label = gtk::Label::builder()
        .label(tr("Settings"))
        .ellipsize(pango::EllipsizeMode::End)
        .width_chars(TAB_LABEL as i32)
        .max_width_chars(TAB_LABEL as i32)
        .build();
    let close = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .has_frame(false)
        .build();
    let corner = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    corner.append(&label);
    corner.append(&close);

    // Вкладке настроек нужен `view` как всякой вкладке, но статьи в ней нет —
    // это заглушка, которую никто не показывает. Функции, которым она без
    // разницы (сессия, масштаб, догрузка картинок), отсекают её по `settings`.
    let id = {
        let mut borrowed = state.borrow_mut();
        let id = borrowed.next_id;
        borrowed.next_id += 1;
        borrowed.tabs.push(Tab {
            id,
            view: gtk::TextView::new(),
            label: label.clone(),
            history: History::new(),
            links: Vec::new(),
            focus: None,
            marks: Vec::new(),
            leads: Vec::new(),
            anchors: Vec::new(),
            shots: Vec::new(),
            tables: Vec::new(),
            site: Vec::new(),
            feeds: Vec::new(),
            entries: Vec::new(),
            entries_for: None,
            document: None,
            generation: 0,
            loading: false,
            resume: None,
            copy: None,
            progress: None,
            fresh_visit: false,
            pending: false,
            zoom_seen: ZOOM_NORMAL,
            type_seen: Type::USUAL,
            density_seen: 1,
            paper_seen: rgb(colors(Theme::default()).paper),
            pages: HashMap::new(),
            blobs: Blobs::default(),
            settings: true,
            notes: Vec::new(),
        });
        id
    };

    let index = ui.notebook.append_page(&scroller, Some(&corner));
    ui.notebook.set_tab_reorderable(&scroller, true);
    ui.notebook.set_show_tabs(ui.notebook.n_pages() > 1);
    ui.notebook.set_current_page(Some(index));

    {
        let ui = ui.clone();
        let state = state.clone();
        close.connect_clicked(move |_| {
            let index = state.borrow().tabs.iter().position(|tab| tab.id == id);
            if let Some(index) = index {
                close_tab(&ui, &state, index);
            }
        });
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        let middle = gtk::GestureClick::builder()
            .button(gtk::gdk::BUTTON_MIDDLE)
            .build();
        middle.connect_pressed(move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let index = state.borrow().tabs.iter().position(|tab| tab.id == id);
            if let Some(index) = index {
                close_tab(&ui, &state, index);
            }
        });
        corner.add_controller(middle);
    }

    sync(ui, state, None);
}

/// Содержимое страницы настроек: переключатели того, что читатель решает раз
/// и надолго. Строится заново на каждое открытие — переключатели тут свои,
/// поэтому закрыть вкладку можно как любую другую, не разбирая виджеты руками.
///
/// У каждой настройки есть причина, которую надо объяснить строкой, — в кнопку
/// с иконкой такое не помещается, потому это страница, а не значок в панели.
fn settings_page(ui: &Ui, state: &Rc<RefCell<State>>) -> gtk::Box {
    let (dark_on, high_on, images_on, archive_on, plain_on) = {
        let borrowed = state.borrow();
        let theme = borrowed.theme();
        (
            theme.dark,
            theme.high,
            borrowed.images,
            borrowed.archive,
            borrowed.plain_archive,
        )
    };
    let keep_copies = gtk::Switch::builder()
        .valign(gtk::Align::Center)
        .active(archive_on)
        .build();
    // Простые копии (#43) — свойство архива: выключен он — выбирать нечего.
    let plain_copies = gtk::Switch::builder()
        .valign(gtk::Align::Center)
        .active(plain_on)
        .sensitive(archive_on)
        .build();
    {
        let ui = ui.clone();
        let state = state.clone();
        let plain_copies = plain_copies.clone();
        keep_copies.connect_active_notify(move |switch| {
            state.borrow_mut().archive = switch.is_active();
            plain_copies.set_sensitive(switch.is_active());
            remember_settings(&ui, &state);
        });
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        plain_copies.connect_active_notify(move |switch| {
            state.borrow_mut().plain_archive = switch.is_active();
            remember_settings(&ui, &state);
        });
    }
    let dark_mode = gtk::Switch::builder()
        .valign(gtk::Align::Center)
        .active(dark_on)
        .build();
    let high_contrast = gtk::Switch::builder()
        .valign(gtk::Align::Center)
        .active(high_on)
        .build();
    let show_images = gtk::Switch::builder()
        .valign(gtk::Align::Center)
        .active(images_on)
        .build();
    // Бумага той темы, что сейчас (#53): у светлой и тёмной — каждая своя,
    // поэтому список меняется вместе с переключателем темы.
    let tones = gtk::StringList::new(&[]);
    let paper = gtk::DropDown::builder()
        .model(&tones)
        .valign(gtk::Align::Center)
        .build();
    // Пока список перебирается под другую тему, выбор в нём скачет —
    // это не выбор читателя.
    let filling = Rc::new(Cell::new(false));
    let show_papers = {
        let tones = tones.clone();
        let paper = paper.clone();
        let state = state.clone();
        let filling = filling.clone();
        Rc::new(move || {
            let (dark, chosen) = {
                let borrowed = state.borrow();
                let theme = borrowed.theme();
                let chosen = if theme.dark {
                    theme.dark_paper
                } else {
                    theme.paper
                };
                (theme.dark, chosen)
            };
            let choices = Paper::choices(dark);
            let labels: Vec<&str> = choices.iter().map(|tone| tone.label(dark)).collect();
            filling.set(true);
            tones.splice(0, tones.n_items(), &labels);
            paper.set_selected(choices.iter().position(|tone| *tone == chosen).unwrap_or(0) as u32);
            filling.set(false);
        })
    };
    show_papers();
    {
        let ui = ui.clone();
        let state = state.clone();
        paper.connect_selected_notify(move |paper| {
            if filling.get() {
                return;
            }
            let dark = state.borrow().dark;
            let Some(&chosen) = Paper::choices(dark).get(paper.selected() as usize) else {
                return;
            };
            {
                let mut borrowed = state.borrow_mut();
                let slot = if dark {
                    &mut borrowed.dark_paper
                } else {
                    &mut borrowed.paper
                };
                if *slot == chosen {
                    return;
                }
                *slot = chosen;
            }
            apply_theme(&ui, &state);
            remember_settings(&ui, &state);
        });
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        let show_papers = show_papers.clone();
        dark_mode.connect_active_notify(move |switch| {
            state.borrow_mut().dark = switch.is_active();
            show_papers();
            apply_theme(&ui, &state);
            remember_settings(&ui, &state);
        });
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        // Тронул — выбрал: с этой минуты решает читатель, а не система.
        high_contrast.connect_active_notify(move |switch| {
            state.borrow_mut().high_contrast = Some(switch.is_active());
            apply_theme(&ui, &state);
            remember_settings(&ui, &state);
        });
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        show_images.connect_active_notify(move |switch| {
            state.borrow_mut().images = switch.is_active();
            if switch.is_active() {
                show_all_shots(&ui, &state);
            }
            remember_settings(&ui, &state);
        });
    }

    let page = gtk::Box::new(gtk::Orientation::Vertical, 12);
    page.set_margin_top(18);
    page.set_margin_bottom(18);
    page.set_margin_start(18);
    page.set_margin_end(18);

    let title = gtk::Label::builder()
        .label(tr("Reading"))
        .xalign(0.0)
        .build();
    title.add_css_class("shelf-title");
    page.append(&title);

    let rows = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    rows.add_css_class("rich-list");
    rows.append(&language_row(ui, state));
    rows.append(&setting_row(
        tr("Dark theme"),
        tr("Warm dark, in the same row as the ivory paper."),
        &dark_mode,
    ));
    rows.append(&setting_row(
        tr("Paper"),
        tr(
            "Ivory, white, grey or sepia, each with its own ink; in the dark \
         theme, warm, grey or black. Each theme keeps its own. High contrast \
         sets its own paper over any of them.",
        ),
        &paper,
    ));
    rows.append(&own_colors_row(ui, state, show_papers.clone()));
    rows.append(&setting_row(
        tr("High contrast"),
        tr(
            "Black ink on white paper, or white on black in the dark theme. \
         Until you choose, Brevier follows your system's contrast setting.",
        ),
        &high_contrast,
    ));
    rows.append(&setting_row(
        tr("Images"),
        tr(
            "Off means no decoding at all: after JavaScript is gone, the image \
         decoder is the one serious attack surface left.",
        ),
        &show_images,
    ));
    page.append(&rows);
    type_settings(ui, state, &page);
    printing_settings(ui, state, &page);

    let kept = gtk::Label::builder()
        .label(tr("History"))
        .xalign(0.0)
        .build();
    kept.add_css_class("shelf-title");
    page.append(&kept);

    // Действие, а не настройка, и место ему всё же здесь: вычистить историю
    // хотят раз в полгода, а панель шапки — для того, что нужно на каждой
    // странице. Сама страница истории на эту кнопку и показывает.
    let forget = gtk::Button::builder()
        .label(tr("Forget"))
        .valign(gtk::Align::Center)
        .build();
    forget.add_css_class("destructive-action");
    let history_rows = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    history_rows.add_css_class("rich-list");
    history_rows.append(&setting_row(
        tr("Keep a copy of every page you read"),
        tr(
            "Each article you read is kept as a Markdown file — your copy, next to \
         the page in the history — so you can read it and search it even when \
         the site is gone. Off: new pages are not kept; what is there stays.",
        ),
        &keep_copies,
    ));
    history_rows.append(&setting_row(
        tr("Keep the copies as plain files"),
        tr(
            "Plain .md files that other programs can open — Obsidian, desktop search, \
         another reader — at about twice the space. Off: compressed .md.lz4, \
         which lz4 -d opens. Copies kept before stay as they are.",
        ),
        &plain_copies,
    ));
    history_rows.append(&action_row(
        tr("Forget everything you have read"),
        tr(
            "The list at brevier:history goes away, the address bar stops \
         suggesting those pages, and the copies of what you read are deleted. \
         Bookmarks and notes, with their copies, and open tabs stay.",
        ),
        &forget,
    ));
    page.append(&history_rows);
    {
        let ui = ui.clone();
        let state = state.clone();
        forget.connect_clicked(move |_| forget_everything(&ui, &state));
    }

    developer_settings(ui, state, &page);
    page
}

/// Что идёт на бумагу вместе со статьёй. Каждое — своим переключателем,
/// всё включено: конспекту нужны заметки, но не адреса; чистовику —
/// ни то ни другое.
fn printing_settings(ui: &Ui, state: &Rc<RefCell<State>>, page: &gtk::Box) {
    let title = gtk::Label::builder()
        .label(tr("Printing"))
        .xalign(0.0)
        .build();
    title.add_css_class("shelf-title");
    page.append(&title);
    let rows = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    rows.add_css_class("rich-list");
    let chosen = state.borrow().print;
    type Choice = (&'static str, &'static str, bool, fn(&mut Printing, bool));
    let choices: [Choice; 3] = [
        (
            tr("Link addresses at the end"),
            tr(
                "On paper there is nothing to click: a link gets a small number, \
             and its address is listed under the article.",
            ),
            chosen.links,
            |print, on| print.links = on,
        ),
        (
            tr("Your notes and highlights"),
            tr(
                "Highlights stay where they are, and your notes follow the article \
             in a section of their own.",
            ),
            chosen.notes,
            |print, on| print.notes = on,
        ),
        (
            tr("Address, date and page numbers"),
            tr(
                "The first page names the address and the day, the others carry \
             the title, and every page is numbered at the bottom.",
            ),
            chosen.running,
            |print, on| print.running = on,
        ),
    ];
    for (name, why, on, set) in choices {
        let switch = gtk::Switch::builder()
            .valign(gtk::Align::Center)
            .active(on)
            .build();
        let ui = ui.clone();
        let state = state.clone();
        switch.connect_active_notify(move |switch| {
            set(&mut state.borrow_mut().print, switch.is_active());
            remember_settings(&ui, &state);
        });
        rows.append(&setting_row(name, why, &switch));
    }
    page.append(&rows);
}

/// Своя строка User-Agent — в самом низу, «для разработчиков» (мейнтейнер,
/// 3 ноября 2026, по просьбе читателя с F-Droid). Brevier называет себя
/// Brevier; включил своё — под полем предупреждение, почему мы советуем
/// не менять: сайты отличают Brevier не по одной этой строке.
fn developer_settings(ui: &Ui, state: &Rc<RefCell<State>>, page: &gtk::Box) {
    let (agent, own) = {
        let borrowed = state.borrow();
        (borrowed.user_agent.clone(), borrowed.own_user_agent)
    };
    let title = gtk::Label::builder()
        .label(tr("For developers"))
        .xalign(0.0)
        .build();
    title.add_css_class("shelf-title");
    page.append(&title);

    let switch = gtk::Switch::builder()
        .valign(gtk::Align::Center)
        .active(own)
        .build();
    let entry = gtk::Entry::builder()
        .text(&agent)
        .placeholder_text("Mozilla/5.0 (…)")
        .hexpand(true)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(8)
        .build();
    let warning = gtk::Label::builder()
        .label(tr(USER_AGENT_WARNING))
        .xalign(0.0)
        .wrap(true)
        .max_width_chars(52)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(10)
        .visible(own)
        .build();
    warning.add_css_class("caption");
    warning.add_css_class("caution");

    let rows = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    rows.add_css_class("rich-list");
    rows.append(&setting_row(
        tr("Your own User-Agent"),
        tr(
            "Brevier tells every site that it is Brevier. On, it sends the line \
         below instead.",
        ),
        &switch,
    ));
    let more = gtk::Box::new(gtk::Orientation::Vertical, 0);
    more.append(&entry);
    more.append(&warning);
    rows.append(
        &gtk::ListBoxRow::builder()
            .child(&more)
            .activatable(false)
            .build(),
    );
    page.append(&rows);

    let apply = {
        let ui = ui.clone();
        let state = state.clone();
        move || {
            let borrowed = state.borrow();
            let chosen = Settings {
                user_agent: borrowed.user_agent.clone(),
                own_user_agent: borrowed.own_user_agent,
                ..Settings::default()
            };
            brevier::fetch::use_readers_agent(chosen.readers_agent());
            drop(borrowed);
            remember_settings(&ui, &state);
        }
    };
    {
        let state = state.clone();
        let warning = warning.clone();
        let apply = apply.clone();
        switch.connect_active_notify(move |switch| {
            state.borrow_mut().own_user_agent = switch.is_active();
            warning.set_visible(switch.is_active());
            apply();
        });
    }
    {
        let state = state.clone();
        entry.connect_changed(move |entry| {
            let text = entry.text().to_string();
            // Невидимые знаки заголовком не уйдут: такую строку не берём.
            if !brevier::fetch::valid_agent(text.trim()) {
                return;
            }
            state.borrow_mut().user_agent = text.trim().to_owned();
            apply();
        });
    }
}

/// Предупреждение под своей строкой User-Agent: одно на окно и телефон.
const USER_AGENT_WARNING: &str = brevier::fetch::READERS_AGENT_WARNING;

/// Набор читателя (#4): гарнитура, кегль, мера, интерлиньяж и выключка —
/// раз и для всех сайтов. Под выбором — образец, набранный тем, что выбрано:
/// интерлиньяж «1.65» по названию не выберешь. Открытые статьи догоняют
/// набор при показе (`rezoom_current`), как ступень масштаба.
fn type_settings(ui: &Ui, state: &Rc<RefCell<State>>, page: &gtk::Box) {
    let chosen = state.borrow().typography;
    let title = gtk::Label::builder().label(tr("Type")).xalign(0.0).build();
    title.add_css_class("shelf-title");
    page.append(&title);

    let sample = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .can_focus(false)
        .wrap_mode(gtk::WrapMode::WordChar)
        .halign(gtk::Align::Start)
        .margin_start(24)
        .margin_bottom(6)
        .build();
    {
        let borrowed = state.borrow();
        tags(
            &sample.buffer(),
            borrowed.theme(),
            page_scale(&borrowed),
            &chosen,
        );
        fill_sample(&sample.buffer());
    }

    let faces: Vec<&str> = Face::ALL.iter().map(|face| face.label()).collect();
    let face = gtk::DropDown::from_strings(&faces);
    face.set_valign(gtk::Align::Center);
    face.set_selected(
        Face::ALL
            .iter()
            .position(|f| *f == chosen.face)
            .unwrap_or(0) as u32,
    );
    let sizes = outline::choices(&outline::SIZES, chosen.size);
    let size = number_choice(&sizes, chosen.size, outline::size_label);
    let measures = outline::choices(&outline::MEASURES, chosen.measure);
    let measure = number_choice(&measures, chosen.measure, outline::measure_label);
    let leadings = outline::choices(&outline::LEADINGS, chosen.leading);
    let leading = number_choice(&leadings, chosen.leading, outline::leading_label);
    let paragraphs = outline::choices(&outline::PARAGRAPHS, chosen.paragraphs);
    let spacing = number_choice(&paragraphs, chosen.paragraphs, outline::paragraphs_label);
    let justify = gtk::Switch::builder()
        .valign(gtk::Align::Center)
        .active(chosen.justify)
        .build();

    // Готовые наборы — кнопками в ряд, горит та, с которой совпадает набор;
    // свой набор не зажигает ни одной.
    let styles = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    styles.add_css_class("linked");
    styles.set_valign(gtk::Align::Center);
    let buttons: Vec<gtk::ToggleButton> = outline::STYLES
        .iter()
        .map(|style| {
            gtk::ToggleButton::builder()
                .label(style.label())
                .tooltip_text(style.description())
                .build()
        })
        .collect();
    for button in &buttons {
        if button != &buttons[0] {
            button.set_group(Some(&buttons[0]));
        }
        styles.append(button);
    }
    // Под кнопками — что за набор горит: у телефона подсказок нет, и окно
    // говорит то же строкой.
    let described = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .margin_start(24)
        .build();
    described.add_css_class("caption");
    let mark = {
        let buttons = buttons.clone();
        let described = described.clone();
        Rc::new(move |set: &Type| match set.style() {
            Some(index) => {
                buttons[index].set_active(true);
                described.set_label(outline::STYLES[index].description());
            }
            None => {
                buttons.iter().for_each(|button| button.set_active(false));
                described.set_label(tr("Your own, fine-tuned below."));
            }
        })
    };

    // Каждый выбор правит своё поле набора, проверяет, что колонка ещё
    // помещается на экран, и перенабирает образец.
    let change = {
        let ui = ui.clone();
        let state = state.clone();
        let sample = sample.clone();
        let mark = mark.clone();
        Rc::new(move |edit: &dyn Fn(&mut Type)| -> bool {
            let mut next = state.borrow().typography;
            edit(&mut next);
            let step = ZOOM_STEPS[current_zoom(&state.borrow())];
            if !fits_on_screen(&ui, step * next.scale(), &next) {
                notice(
                    &ui,
                    tr("That would not fit on this screen; a shorter line length makes room"),
                );
                return false;
            }
            state.borrow_mut().typography = next;
            remember_settings(&ui, &state);
            let borrowed = state.borrow();
            let buffer = sample.buffer();
            tags(&buffer, borrowed.theme(), page_scale(&borrowed), &next);
            sample.set_width_request(
                (f64::from(TEXT_SIZE * next.measure * page_scale(&borrowed)) * dpi() / 72.0).round()
                    as i32,
            );
            // Высоту образца GTK считает по ширине прошлого размещения и от
            // одних свойств тегов её не пересчитывает: крупный набор
            // обрезался снизу. Поэтому текст — заново, а размер — ещё раз,
            // когда новая ширина уже размещена.
            fill_sample(&buffer);
            {
                let sample = sample.clone();
                glib::idle_add_local_once(move || sample.queue_resize());
            }
            drop(borrowed);
            mark(&next);
            true
        })
    };
    change(&|_| {});

    {
        let change = change.clone();
        face.connect_selected_notify(move |face| {
            let chosen = Face::ALL[(face.selected() as usize).min(Face::ALL.len() - 1)];
            change(&|next| next.face = chosen);
        });
    }
    // Не поместилось — выбор возвращается к прежнему значению.
    let numbers = [
        (
            &size,
            sizes,
            (|next: &mut Type, value| next.size = value) as fn(&mut Type, f32),
        ),
        (&measure, measures, |next, value| next.measure = value),
        (&leading, leadings, |next, value| next.leading = value),
        (&spacing, paragraphs, |next, value| next.paragraphs = value),
    ];
    for (control, values, set) in numbers {
        let change = change.clone();
        let at = Rc::new(Cell::new(control.selected()));
        control.connect_selected_notify(move |control| {
            let index = control.selected() as usize;
            let Some(&value) = values.get(index) else {
                return;
            };
            if change(&|next| set(next, value)) {
                at.set(index as u32);
            } else {
                control.set_selected(at.get());
            }
        });
    }
    {
        let change = change.clone();
        justify.connect_active_notify(move |switch| {
            let on = switch.is_active();
            change(&|next| next.justify = on);
        });
    }
    // Готовый набор — весь разом, а не поле за полем: по дороге от одного
    // к другому колонка могла бы не поместиться. Не поместился — горит
    // прежний. Выбор под кнопками догоняет набор.
    for (style, button) in outline::STYLES.iter().zip(&buttons) {
        let change = change.clone();
        let mark = mark.clone();
        let state = state.clone();
        let (face, size, measure, leading, spacing, justify) = (
            face.clone(),
            size.clone(),
            measure.clone(),
            leading.clone(),
            spacing.clone(),
            justify.clone(),
        );
        let set = style.set;
        button.connect_toggled(move |button| {
            if !button.is_active() || state.borrow().typography == set {
                return;
            }
            if !change(&|next| *next = set) {
                mark(&state.borrow().typography);
                return;
            }
            face.set_selected(Face::ALL.iter().position(|f| *f == set.face).unwrap_or(0) as u32);
            for (control, values, value) in [
                (&size, &outline::SIZES[..], set.size),
                (&measure, &outline::MEASURES[..], set.measure),
                (&leading, &outline::LEADINGS[..], set.leading),
                (&spacing, &outline::PARAGRAPHS[..], set.paragraphs),
            ] {
                let values = outline::choices(values, value);
                if let Some(index) = values.iter().position(|v| *v == value) {
                    control.set_selected(index as u32);
                }
            }
            justify.set_active(set.justify);
        });
    }

    let rows = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    rows.add_css_class("rich-list");
    rows.append(&setting_row(
        tr("Typeface"),
        tr(
            "Noto Sans comes with Brevier and looks the same everywhere. The \
         others are whatever your system calls serif and sans.",
        ),
        &face,
    ));
    rows.append(&setting_row(
        tr("Size"),
        tr(
            "Everything grows with it: headings, indents, code. Zoom stays \
         on top, for this run only.",
        ),
        &size,
    ));
    rows.append(&setting_row(
        tr("Line length"),
        tr("Kept in ems, so a line holds the same number of letters at any size."),
        &measure,
    ));
    rows.append(&setting_row(
        tr("Line spacing"),
        tr("In parts of the size."),
        &leading,
    ));
    rows.append(&setting_row(
        tr("Paragraph spacing"),
        tr(
            "Space between paragraphs, in lines. Or none, the way books do it: \
         each new paragraph starts a little to the right instead.",
        ),
        &spacing,
    ));
    rows.append(&setting_row(
        tr("Justified text"),
        tr(
            "Even right edges. Bearable only with hyphenation, which Brevier \
         does when the page names its language.",
        ),
        &justify,
    ));

    let ready = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .build();
    ready.add_css_class("rich-list");
    ready.append(&setting_row(
        tr("Style"),
        tr(
            "Four ready-made looks; the sample below shows the one you pick. \
         Fine-tune any of them further down.",
        ),
        &styles,
    ));
    // Тонкая настройка свёрнута, пока набор — один из готовых: пять выборов
    // подряд пугают того, кому хватит кнопки. Свой набор — развёрнута.
    let fine = gtk::Expander::builder()
        .label(tr("Fine-tune"))
        .expanded(chosen.style().is_none())
        .child(&rows)
        .margin_top(6)
        .build();
    fine.add_css_class("fine-tune");
    page.append(&ready);
    page.append(&described);
    page.append(&sample);
    page.append(&fine);
}

/// Образец набора в настройках: заголовок и два абзаца, по-английски,
/// с переносами. Два — чтобы видно было и воздух между ними (#59).
fn fill_sample(buffer: &gtk::TextBuffer) {
    buffer.set_text("");
    let mut end = buffer.end_iter();
    buffer.insert_with_tags_by_name(&mut end, &format!("{}\n", tr("The type is yours")), &["h3"]);
    let [first, second] = SAMPLE.map(tr);
    buffer.insert_with_tags_by_name(
        &mut end,
        &format!("{}\n", brevier::typeset::typeset(first, "en")),
        &["body"],
    );
    buffer.insert_with_tags_by_name(
        &mut end,
        &brevier::typeset::typeset(second, "en"),
        &["body", "continued"],
    );
}

const SAMPLE: [&str; 2] = [
    marked(
        "Choose the face, the size, the length of the line and the space between lines \
         once, and every page you open is set the same way: a news site, a blog, the \
         documentation of a library.",
    ),
    marked("The site decides what to say; how it reads is up to you."),
];

/// Выбор из чисел с подписями.
/// Язык интерфейса: как в системе или свой. Окно его на ходу не меняет —
/// подписи шапки, меню и полки собраны при запуске, — новый язык приходит
/// со следующим запуском, и об этом сказано сразу.
fn language_row(ui: &Ui, state: &Rc<RefCell<State>>) -> gtk::ListBoxRow {
    let system = lang::fill(
        tr("Like the system ({language})"),
        &[("language", system_language().name())],
    );
    let mut labels = vec![system.as_str()];
    labels.extend(lang::Lang::ALL.iter().map(|language| language.name()));
    let control = gtk::DropDown::from_strings(&labels);
    control.set_valign(gtk::Align::Center);
    let at = CHOSEN_LANGUAGE
        .get()
        .and_then(|chosen| lang::Lang::ALL.iter().position(|&one| one == chosen))
        .map_or(0, |at| at + 1);
    control.set_selected(at as u32);
    {
        let ui = ui.clone();
        let state = state.clone();
        control.connect_selected_notify(move |control| {
            let chosen = (control.selected() as usize)
                .checked_sub(1)
                .and_then(|at| lang::Lang::ALL.get(at).copied());
            if chosen == CHOSEN_LANGUAGE.get() {
                return;
            }
            CHOSEN_LANGUAGE.set(chosen);
            remember_settings(&ui, &state);
            let now = chosen.unwrap_or_else(system_language);
            if now != lang::current() {
                notice(&ui, tr("Brevier will speak it from its next start"));
            }
        });
    }
    setting_row(
        tr("Language"),
        tr("Menus, buttons and Brevier's own pages. Web pages keep their own language."),
        &control,
    )
}

fn number_choice(values: &[f32], current: f32, label: fn(f32) -> String) -> gtk::DropDown {
    let labels: Vec<String> = values.iter().map(|value| label(*value)).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let control = gtk::DropDown::from_strings(&labels);
    control.set_valign(gtk::Align::Center);
    if let Some(index) = values.iter().position(|value| *value == current) {
        control.set_selected(index as u32);
    }
    control
}

/// Строка настройки: что делает, почему так и сам переключатель.
/// Строка с кнопкой вместо переключателя: то же место и тот же вид,
/// но действие, а не состояние.
fn action_row(title: &str, why: &str, button: &gtk::Button) -> gtk::ListBoxRow {
    setting_row(title, why, button)
}

fn setting_row(title: &str, why: &str, switch: &impl IsA<gtk::Widget>) -> gtk::ListBoxRow {
    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_hexpand(true);
    let name = gtk::Label::builder().label(title).xalign(0.0).build();
    let note = gtk::Label::builder()
        .label(why)
        .xalign(0.0)
        .wrap(true)
        .max_width_chars(44)
        .build();
    note.add_css_class("caption");
    text.append(&name);
    text.append(&note);

    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_margin_top(10);
    row.set_margin_bottom(10);
    row.set_margin_start(12);
    row.set_margin_end(12);
    row.append(&text);
    row.append(switch);

    gtk::ListBoxRow::builder()
        .child(&row)
        .activatable(false)
        .build()
}

/// Свои цвета (#67): не палитра в окне, а файл — здесь только где он, что
/// в нём не так и кнопка, которая заводит его с нашими цветами внутри.
fn own_colors_row(
    ui: &Ui,
    state: &Rc<RefCell<State>>,
    show_papers: Rc<dyn Fn()>,
) -> gtk::ListBoxRow {
    let path = brevier::store::own_colors_path();
    let shown_path = path
        .as_ref()
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let note = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .max_width_chars(44)
        .selectable(true)
        .build();
    note.add_css_class("caption");
    let button = gtk::Button::builder().valign(gtk::Align::Center).build();
    let show: Rc<dyn Fn()> = {
        let note = note.clone();
        let button = button.clone();
        Rc::new(move || {
            show_papers();
            match palette::own_notes() {
                None => {
                    note.set_text(&lang::fill(
                        tr(
                            "Your own colours, one per line, like “paper #1e1e2e”, under \
                            [light] or [dark], in {path}. Each section joins the \
                            papers of its theme as “Your colours”; what you leave out \
                            comes from the paper and the ink.",
                        ),
                        &[("path", &shown_path)],
                    ));
                    button.set_label(tr("Create the file"));
                    button.set_visible(true);
                }
                Some(notes) => {
                    let mut text = lang::fill(
                        tr("From {path}. Brevier reads it again whenever you save it."),
                        &[("path", &shown_path)],
                    );
                    for line in notes {
                        text.push_str("\n• ");
                        text.push_str(&line);
                    }
                    note.set_text(&text);
                    button.set_label(tr("Show the file"));
                    // Оболочка Windows отдаёт наружу только то, что Brevier
                    // показывает сам (`shell_open`), — папку ей не дать.
                    button.set_visible(cfg!(not(windows)));
                }
            }
        })
    };
    show();
    state.borrow_mut().colors_shown = Some(show.clone());
    {
        let ui = ui.clone();
        let state = state.clone();
        button.connect_clicked(move |_| {
            let Some(path) = path.clone() else {
                return;
            };
            if !path.exists() {
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if std::fs::write(&path, palette::starter(palette::Starter::Watched)).is_err() {
                    return;
                }
                // Слежка за папкой заметит и сама, но не сразу.
                reload_own_colors(&ui, &state);
            }
            #[cfg(not(windows))]
            gtk::FileLauncher::new(Some(&gio::File::for_path(&path))).open_containing_folder(
                None::<&gtk::Window>,
                gio::Cancellable::NONE,
                |_| {},
            );
        });
    }

    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.append(
        &gtk::Label::builder()
            .label(tr("Your colours"))
            .xalign(0.0)
            .build(),
    );
    text.append(&note);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.set_margin_top(10);
    row.set_margin_bottom(10);
    row.set_margin_start(12);
    row.set_margin_end(12);
    row.append(&text);
    row.append(&button);
    gtk::ListBoxRow::builder()
        .child(&row)
        .activatable(false)
        .build()
}

/// Клавиши, которые GTK сам не разбирает.
fn keyboard(ui: &Ui, state: &Rc<RefCell<State>>, app: &Application) {
    let add = |name: &str, keys: &[&str], action: gio::SimpleAction| {
        app.add_action(&action);
        app.set_accels_for_action(&format!("app.{name}"), keys);
    };

    let new = gio::SimpleAction::new("new-tab", None);
    {
        let ui = ui.clone();
        let state = state.clone();
        new.connect_activate(move |_, _| {
            new_tab(&ui, &state, None);
        });
    }
    add("new-tab", &["<Control>t"], new);

    // Масштаб страницы. Лестница и сочетания знакомые — читатель приходит
    // с ними из браузера и не разбирается заново.
    for (name, step, keys) in [
        (
            "zoom-in",
            1,
            &["<Control>plus", "<Control>equal", "<Control>KP_Add"][..],
        ),
        (
            "zoom-out",
            -1,
            &["<Control>minus", "<Control>KP_Subtract"][..],
        ),
        ("zoom-reset", 0, &["<Control>0", "<Control>KP_0"][..]),
    ] {
        let zoom = gio::SimpleAction::new(name, None);
        let ui = ui.clone();
        let state = state.clone();
        zoom.connect_activate(move |_, _| zoom_by(&ui, &state, step));
        add(name, keys, zoom);
    }

    // Назад и вперёд — `Alt+←` / `Alt+→`, как в любом браузере и как
    // на телефоне с клавиатурой (#47). Клавиши у приложения, а не у текста:
    // из строки адреса и с полки они ходят так же, как из статьи.
    for (name, backwards, key) in [
        ("back", true, "<Alt>Left"),
        ("forward", false, "<Alt>Right"),
    ] {
        let action = gio::SimpleAction::new(name, None);
        let ui = ui.clone();
        let state = state.clone();
        action.connect_activate(move |_, _| step(&ui, &state, backwards));
        add(name, &[key], action);
    }

    let close = gio::SimpleAction::new("close-tab", None);
    {
        let ui = ui.clone();
        let state = state.clone();
        close.connect_activate(move |_, _| {
            if let Some(index) = ui.notebook.current_page() {
                close_tab(&ui, &state, index as usize);
            }
        });
    }
    add("close-tab", &["<Control>w"], close);

    let history = gio::SimpleAction::new("history", None);
    {
        let ui = ui.clone();
        let state = state.clone();
        history.connect_activate(move |_, _| {
            new_tab(&ui, &state, Some(Address::Internal(Internal::History)));
        });
    }
    add("history", &["<Control>h"], history);

    // Закладки и настройки — соседи истории в выпадающем меню шапки.
    // У закладок клавиши нет намеренно: их ставят звёздочкой, а список
    // открывают из меню; у настроек — тоже, их трогают редко.
    let bookmarks = gio::SimpleAction::new("bookmarks", None);
    {
        let ui = ui.clone();
        let state = state.clone();
        bookmarks.connect_activate(move |_, _| {
            new_tab(&ui, &state, Some(Address::Internal(Internal::Bookmarks)));
        });
    }
    add("bookmarks", &[], bookmarks);

    // Заметки (#39) — тоже соседи истории: все, по страницам.
    let notes = gio::SimpleAction::new("notes", None);
    {
        let ui = ui.clone();
        let state = state.clone();
        notes.connect_activate(move |_, _| {
            new_tab(&ui, &state, Some(Address::Internal(Internal::Notes)));
        });
    }
    add("notes", &[], notes);

    // Поиск по архиву — адресом `brevier:archive?q=`: форм у Brevier нет,
    // а строка адреса уже умеет и набор, и подсказки, и Enter. Клавиша
    // ставит туда начало адреса и курсор за ним — остаётся набрать слова.
    let search_archive = gio::SimpleAction::new("search-archive", None);
    {
        let ui = ui.clone();
        search_archive.connect_activate(move |_, _| {
            ui.entry.set_text(ARCHIVE_SEARCH);
            ui.entry.grab_focus_without_selecting();
            ui.entry.set_position(-1);
        });
    }
    add("search-archive", &["<Control><Shift>f"], search_archive);

    let settings = gio::SimpleAction::new("settings", None);
    {
        let ui = ui.clone();
        let state = state.clone();
        settings.connect_activate(move |_, _| open_settings_tab(&ui, &state));
    }
    add("settings", &[], settings);

    // Проверка открытой страницы (`brevier:check/…`) — новой вкладкой:
    // отчёт читают рядом со страницей, а не вместо неё. Проверяют веб;
    // на проверке это перепроверка.
    let check = gio::SimpleAction::new("check", None);
    {
        let ui = ui.clone();
        let state = state.clone();
        check.connect_activate(move |_, _| {
            let target = ui.notebook.current_page().and_then(|index| {
                state
                    .borrow()
                    .tabs
                    .get(index as usize)?
                    .history
                    .current()
                    .and_then(Address::check)
            });
            match target {
                Some(address) => new_tab(&ui, &state, Some(address)),
                None => notice(&ui, tr("Only a web page can be checked")),
            }
        });
    }
    add("check", &[], check);

    // Перезагрузка — мимо памяти вкладки и мимо недельной копии: читатель
    // просит страницу такой, какая она на сайте сейчас. Место чтения
    // остаётся, как у браузеров.
    let reload = gio::SimpleAction::new("reload", None);
    {
        let ui = ui.clone();
        let state = state.clone();
        reload.connect_activate(move |_, _| reload_current(&ui, &state));
    }
    add("reload", &["<Control>r", "F5"], reload);

    // Заметки рядом с текстом (#42): поле справа или под абзацем. Клавиша —
    // как «показать примечания»; Ctrl+Alt+M — новая заметка к выделенному,
    // как «вставить примечание» в Word.
    let shown = gio::SimpleAction::new_stateful(
        "show-notes",
        None,
        &state.borrow().show_notes.to_variant(),
    );
    {
        let ui = ui.clone();
        let state = state.clone();
        shown.connect_activate(move |action, _| {
            let now = !state.borrow().show_notes;
            state.borrow_mut().show_notes = now;
            action.set_state(&now.to_variant());
            lay_current_notes(&ui, &state);
            remember_settings(&ui, &state);
            notice(
                &ui,
                if now {
                    tr("Notes are shown beside the text")
                } else {
                    tr("Notes are hidden; the highlights stay")
                },
            );
        });
    }
    add("show-notes", &["<Control><Shift>m"], shown);

    let write = gio::SimpleAction::new("write-note", None);
    {
        let ui = ui.clone();
        let state = state.clone();
        write.connect_activate(move |_, _| {
            if let Some(id) = current_id(&ui, &state) {
                mark_selection(&ui, &state, id, true);
            }
        });
    }
    add("write-note", &["<Control><Alt>m"], write);

    for (name, all) in [("export-notes", false), ("export-all-notes", true)] {
        let action = gio::SimpleAction::new(name, None);
        let ui = ui.clone();
        let state = state.clone();
        action.connect_activate(move |_, _| export_notes(&ui, &state, all));
        add(name, &[], action);
    }

    // Само меню под кнопкой в шапке. Сверху — про открытую страницу, под
    // чертой — места программы в том порядке, как просили: настройки,
    // история, закладки. Архива списком нет (13 октября 2026): он — история
    // плюс закладки, только с текстом, и третьим списком лишь путал; от него
    // в меню — поиск по прочитанному, а копии — ссылками в тех двух списках.
    // Между ними — заметки (#42): показать рядом с текстом и выгрузить.
    let page = gio::Menu::new();
    page.append(Some(tr("Reload")), Some("app.reload"));
    page.append(Some(tr("Print…")), Some("app.print"));
    page.append(Some(tr("Check this page")), Some("app.check"));
    let noting = gio::Menu::new();
    noting.append(
        Some(tr("Show notes beside the text")),
        Some("app.show-notes"),
    );
    noting.append(
        Some(tr("Export this page's notes…")),
        Some("app.export-notes"),
    );
    noting.append(Some(tr("Export all notes…")), Some("app.export-all-notes"));
    let places = gio::Menu::new();
    places.append(Some(tr("Settings")), Some("app.settings"));
    places.append(Some(tr("History")), Some("app.history"));
    places.append(Some(tr("Bookmarks")), Some("app.bookmarks"));
    places.append(Some(tr("Your notes")), Some("app.notes"));
    places.append(
        Some(tr("Search what you've read")),
        Some("app.search-archive"),
    );
    let menu = gio::Menu::new();
    menu.append_section(None, &page);
    menu.append_section(None, &noting);
    menu.append_section(None, &places);
    ui.menu.set_menu_model(Some(&menu));

    let focus = gio::SimpleAction::new("focus-address", None);
    {
        let ui = ui.clone();
        focus.connect_activate(move |_, _| {
            ui.entry.grab_focus();
        });
    }
    add("focus-address", &["<Control>l"], focus);

    let browser = gio::SimpleAction::new("open-in-browser", None);
    {
        let ui = ui.clone();
        let state = state.clone();
        browser.connect_activate(move |_, _| {
            // Своей страницы снаружи нет: у неё и адреса-то наружу нет
            // (`Address::external` пуст), и отдавать чужому браузеру нечего.
            let target = current_target(&ui, &state);
            match target {
                Some(target) if !open_in_system_browser(&target) => {
                    notice(&ui, tr("No other browser is registered for links"));
                }
                _ => {}
            }
        });
    }
    add("open-in-browser", &["<Control>o"], browser);

    let find_action = gio::SimpleAction::new("find", None);
    {
        let ui = ui.clone();
        find_action.connect_activate(move |_, _| {
            ui.search.set_search_mode(true);
            ui.needle.grab_focus();
            ui.needle.select_region(0, -1);
        });
    }
    add("find", &["<Control>f"], find_action);

    let keep = gio::SimpleAction::new("keep", None);
    {
        let ui = ui.clone();
        let state = state.clone();
        keep.connect_activate(move |_, _| keep_page(&ui, &state));
    }
    add("keep", &["<Control>d"], keep);

    let save = gio::SimpleAction::new("save", None);
    {
        let ui = ui.clone();
        let state = state.clone();
        save.connect_activate(move |_, _| ask_where_to_save(&ui, &state));
    }
    add("save", &["<Control>s"], save);

    // Печать: статья на бумаге набором читателя (`paper.rs`).
    let print = gio::SimpleAction::new("print", None);
    {
        let ui = ui.clone();
        let state = state.clone();
        print.connect_activate(move |_, _| print_current(&ui, &state, false));
    }
    add("print", &["<Control>p"], print);
}

/// Загрузить открытую страницу заново, из сети, на том же месте.
fn reload_current(ui: &Ui, state: &Rc<RefCell<State>>) {
    let Some(index) = ui.notebook.current_page() else {
        return;
    };
    let target = {
        let mut borrowed = state.borrow_mut();
        let Some(tab) = borrowed.tabs.get_mut(index as usize) else {
            return;
        };
        if tab.settings {
            return;
        }
        let here = top_of(&tab.view);
        tab.resume = (here > 0).then_some(here);
        tab.history
            .current()
            .cloned()
            .map(|address| (tab.id, address))
    };
    if let Some((id, address)) = target {
        open_with(ui, state, id, address, false, true);
    }
}

/// Открыть новую вкладку и, если дали адрес, сразу читать.
fn new_tab(ui: &Ui, state: &Rc<RefCell<State>>, address: Option<Address>) {
    add_tab(ui, state, address, History::new());
}

/// Вкладка под адрес из другой программы — из чата, почты, второго
/// запуска: «назад» с этой страницы гаснет, начальной за ней нет.
fn outside_tab(ui: &Ui, state: &Rc<RefCell<State>>, address: Address) {
    add_tab(ui, state, Some(address), History::from_outside());
}

fn add_tab(ui: &Ui, state: &Rc<RefCell<State>>, address: Option<Address>, history: History) {
    // Виджет статьи — свой: `GtkTextView`, который дорисовывает линейку
    // слева от цитаты. Настраиваем его уже как `TextView`, чтобы не спорить
    // с одноимёнными методами других интерфейсов GTK.
    let article = Article::new();
    article.set_rule_color(rule_color(state.borrow().theme()));
    let view: gtk::TextView = article.upcast();
    view.set_editable(false);
    view.set_cursor_visible(false);
    // По словам, а слово длиннее строки — внутри него. Одних слов мало:
    // адрес, отпечаток ключа, строка JSON в блоке кода не рвутся нигде,
    // вылезают за меру, и вид становится шире своей колонки — сначала
    // раздвигал её, а после начальной прокрутки сдвигал текст вбок, срезая
    // начала строк. Мягкие переносы по языку остаются первыми кандидатами.
    view.set_wrap_mode(gtk::WrapMode::WordChar);
    view.set_halign(gtk::Align::Center);
    view.set_top_margin(28);
    view.set_bottom_margin(80);
    {
        let borrowed = state.borrow();
        tags(
            &view.buffer(),
            borrowed.theme(),
            borrowed.typography.scale(),
            &borrowed.typography,
        );
    }
    fit_column(&view);

    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .hexpand(true)
        .vexpand(true)
        .child(&view)
        .build();

    // Страница — одного цвета целиком: и колонка текста, и поля вокруг неё.
    // Без этого поля красит тема окна, и получаются три полосы разного тона.
    view.add_css_class("page");
    scroller.add_css_class("page");

    let label = gtk::Label::builder()
        .label(tr("New tab"))
        .ellipsize(pango::EllipsizeMode::End)
        .width_chars(TAB_LABEL as i32)
        .max_width_chars(TAB_LABEL as i32)
        .build();
    let close = gtk::Button::builder()
        .icon_name("window-close-symbolic")
        .has_frame(false)
        .build();
    let corner = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    corner.append(&label);
    corner.append(&close);

    let id = {
        let mut state = state.borrow_mut();
        let id = state.next_id;
        state.next_id += 1;
        state.tabs.push(Tab {
            id,
            view: view.clone(),
            label: label.clone(),
            history,
            links: Vec::new(),
            focus: None,
            marks: Vec::new(),
            leads: Vec::new(),
            anchors: Vec::new(),
            shots: Vec::new(),
            tables: Vec::new(),
            site: Vec::new(),
            feeds: Vec::new(),
            entries: Vec::new(),
            entries_for: None,
            document: None,
            generation: 0,
            loading: false,
            resume: None,
            copy: None,
            progress: None,
            fresh_visit: false,
            pending: false,
            zoom_seen: ZOOM_NORMAL,
            type_seen: Type::USUAL,
            density_seen: 1,
            paper_seen: rgb(colors(Theme::default()).paper),
            pages: HashMap::new(),
            blobs: Blobs::default(),
            settings: false,
            notes: Vec::new(),
        });
        id
    };

    let index = ui.notebook.append_page(&scroller, Some(&corner));
    ui.notebook.set_tab_reorderable(&scroller, true);
    ui.notebook.set_show_tabs(ui.notebook.n_pages() > 1);
    ui.notebook.set_current_page(Some(index));

    {
        let ui = ui.clone();
        let state = state.clone();
        close.connect_clicked(move |_| {
            let index = state.borrow().tabs.iter().position(|tab| tab.id == id);
            if let Some(index) = index {
                close_tab(&ui, &state, index);
            }
        });
    }

    {
        // Средняя кнопка по корешку закрывает вкладку — привычка из браузеров.
        // Отдельным жестом ровно на средней кнопке: левый клик должен
        // по-прежнему доставаться блокноту и переключать вкладку.
        let ui = ui.clone();
        let state = state.clone();
        let middle = gtk::GestureClick::builder()
            .button(gtk::gdk::BUTTON_MIDDLE)
            .build();
        middle.connect_pressed(move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let index = state.borrow().tabs.iter().position(|tab| tab.id == id);
            if let Some(index) = index {
                close_tab(&ui, &state, index);
            }
        });
        corner.add_controller(middle);
    }

    if let Some(margin) = article::margin_of(&view) {
        // Поле заметок (#42): просьбы карточек — окну; высота документа
        // поменялась (догрузилась картинка, GTK досчитал строки) — карточки
        // на свои места.
        let ui = ui.clone();
        let state2 = state.clone();
        margin.set_ask(move |ask| answer_card(&ui, &state2, id, ask));
        margin.set_color(rgba(colors(state.borrow().theme()).note_rule));
        let weak = Rc::downgrade(&margin);
        scroller.vadjustment().connect_changed(move |_| {
            if let Some(margin) = weak.upgrade() {
                margin.queue();
            }
        });
    }
    {
        // Читатель прокрутил страницу — полка отмечает, куда он доехал.
        let ui = ui.clone();
        let state = state.clone();
        scroller.vadjustment().connect_value_changed(move |_| {
            if current_id(&ui, &state) == Some(id) {
                touched(&state);
                follow(&ui, &state);
                ui.bar.queue_draw();
            }
        });
    }
    {
        // Время чтения идёт, пока читатель здесь (#19): листает, жмёт
        // клавиши, водит мышью по тексту. Сами события не трогаем.
        let keys = gtk::EventControllerKey::new();
        let state2 = state.clone();
        keys.connect_key_pressed(move |_, _, _, _| {
            touched(&state2);
            glib::Propagation::Proceed
        });
        view.add_controller(keys);
        let motion = gtk::EventControllerMotion::new();
        let state2 = state.clone();
        motion.connect_motion(move |_, _, _| touched(&state2));
        view.add_controller(motion);
    }

    // ── клик по ссылке
    // Ноль значит «все кнопки»: по умолчанию жест слушает только левую,
    // и средняя до ссылки не доходила.
    let click = gtk::GestureClick::builder().button(0).build();
    {
        let ui = ui.clone();
        let state = state.clone();
        let view = view.clone();
        click.connect_released(move |gesture, _, x, y| {
            // Как в браузерах: Ctrl и средняя кнопка открывают вкладкой,
            // обычный клик уводит на страницу.
            let ctrl = gesture
                .current_event_state()
                .contains(gtk::gdk::ModifierType::CONTROL_MASK);
            let middle = gesture.current_button() == gtk::gdk::BUTTON_MIDDLE;
            let primary = gesture.current_button() == gtk::gdk::BUTTON_PRIMARY;
            if !middle && !primary {
                return;
            }
            let target = {
                let mut borrowed = state.borrow_mut();
                let Some(tab) = borrowed.find(id) else { return };
                link_at(&view, &tab.links, x, y).map(|link| link.target.clone())
            };
            if let Some(target) = target {
                follow_link(&ui, &state, id, &view, &target, ctrl || middle);
                return;
            }
            // Нажали отмеченное (#39): что сделать с заметкой. Левой кнопкой
            // и без выделения — по заметке можно и выделять.
            if !primary || view.buffer().has_selection() {
                return;
            }
            let note = {
                let mut borrowed = state.borrow_mut();
                let Some(tab) = borrowed.find(id) else { return };
                note_at(&view, &tab.notes, x, y).map(|note| note.id)
            };
            // Карточка на поле есть — щелчок выбирает её (#42), меню у неё
            // своё; нет — меню у отмеченного, как было.
            let chosen = note.is_some_and(|note| {
                article::margin_of(&view).is_some_and(|margin| margin.choose(note))
            });
            if let Some(note) = note
                && !chosen
            {
                note_menu(&ui, &state, id, note, view.upcast_ref(), Some((x, y)));
            }
        });
    }
    view.add_controller(click);

    // Выделенное — в заметку (#39): два пункта в меню текста, рядом
    // с «Копировать». Без выделения они серые.
    let note_actions = gio::SimpleActionGroup::new();
    for (name, write) in [("mark", false), ("write", true)] {
        let action = gio::SimpleAction::new(name, None);
        action.set_enabled(false);
        let ui = ui.clone();
        let state = state.clone();
        action.connect_activate(move |_, _| mark_selection(&ui, &state, id, write));
        note_actions.add_action(&action);
    }
    // Напечатать только выделенное — из того же меню (`run_print`).
    let print_selection = gio::SimpleAction::new("print-selection", None);
    print_selection.set_enabled(false);
    {
        let ui = ui.clone();
        let state = state.clone();
        print_selection.connect_activate(move |_, _| print_current(&ui, &state, true));
    }
    note_actions.add_action(&print_selection);
    view.insert_action_group("note", Some(&note_actions));
    view.buffer().connect_has_selection_notify(move |buffer| {
        for name in ["mark", "write", "print-selection"] {
            if let Some(action) = note_actions
                .lookup_action(name)
                .and_downcast::<gio::SimpleAction>()
            {
                action.set_enabled(buffer.has_selection());
            }
        }
    });
    let extra = gio::Menu::new();
    extra.append(Some(tr("Highlight")), Some("note.mark"));
    extra.append(Some(tr("Note…")), Some("note.write"));
    // Печать — и из меню правой кнопки: в браузере она там же; с выделением —
    // и только его.
    let printing = gio::Menu::new();
    printing.append(Some(tr("Print…")), Some("app.print"));
    printing.append(Some(tr("Print selection…")), Some("note.print-selection"));
    extra.append_section(None, &printing);
    view.set_extra_menu(Some(&extra));

    // Курсор над ссылкой — палец, как в любом браузере. `GtkTextView` ставит
    // себе курсор-текст сам, поэтому возвращаем его руками, когда ссылка
    // кончилась.
    let hover = gtk::EventControllerMotion::new();
    {
        let state = state.clone();
        let view = view.clone();
        // Движение мыши приходит на каждый пиксель, а смена курсора — работа
        // для сервера: трогаем, только когда ссылка появилась или кончилась.
        let was_over = Cell::new(false);
        hover.connect_motion(move |_, x, y| {
            let (over, note) = {
                let mut borrowed = state.borrow_mut();
                let Some(tab) = borrowed.find(id) else { return };
                (
                    link_at(&view, &tab.links, x, y).is_some(),
                    note_at(&view, &tab.notes, x, y).map(|note| note.id),
                )
            };
            if over != was_over.replace(over) {
                view.set_cursor_from_name(Some(if over { "pointer" } else { "text" }));
            }
            // Над отмеченным — его линия к карточке в полный цвет (#42).
            // Над самой карточкой решает она: сюда доходит и её движение.
            if in_text(&view, x)
                && let Some(margin) = article::margin_of(&view)
            {
                margin.hover(note);
            }
        });
    }
    view.add_controller(hover);

    // Наведение на ссылку — нативная подсказка с её адресом: видно, куда ведёт,
    // ещё до нажатия. То же, что строка состояния браузера, только у курсора.
    view.set_has_tooltip(true);
    {
        let state = state.clone();
        let view = view.clone();
        view.clone()
            .connect_query_tooltip(move |_, x, y, _keyboard, tooltip| {
                // GTK дёргает этот обработчик в произвольный момент — в том
                // числе изнутри `set_tooltip_text` на соседнем виджете, пока
                // мы держим `borrow_mut` в `show_document`. Поэтому `try_borrow`,
                // а не `borrow`: занят — молча пропускаем, подсказка не срочная
                // и покажется на следующем наведении.
                // Нет ссылки — приписанное к заметке (#39): его видно
                // наведением, не открывая меню.
                let target = state.try_borrow().ok().and_then(|state| {
                    state.tabs.iter().find(|tab| tab.id == id).and_then(|tab| {
                        link_at(&view, &tab.links, x as f64, y as f64)
                            .map(|link| link.target.clone())
                            .or_else(|| {
                                // Слова на поле видны и так (#42).
                                let shown = article::margin_of(&view)
                                    .is_some_and(|margin| margin.form() != Form::Hidden);
                                note_at(&view, &tab.notes, x as f64, y as f64)
                                    .filter(|note| !note.text.is_empty() && !shown)
                                    .map(|note| note.text.clone())
                            })
                    })
                });
                match target {
                    Some(target) => {
                        tooltip.set_text(Some(&target));
                        true
                    }
                    None => false,
                }
            });
    }

    // Клавиши прокрутки висят на тексте, а не на окне: иначе пробел
    // и стрелки ломали бы набор адреса в строке.
    let keys = gtk::EventControllerKey::new();
    {
        let scroller = scroller.clone();
        let ui = ui.clone();
        let state = state.clone();
        let view = view.clone();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            if modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
                return glib::Propagation::Proceed;
            }
            let adjustment = scroller.vadjustment();
            let page = adjustment.page_size();
            let step = page / 10.0;
            // Пробел в самом конце листал бы в пустоту — он открывает
            // следующую страницу, если страница её назвала (#35): та же
            // клавиша, что листала до сих пор, листает и дальше.
            let at_end = adjustment.value() + page >= adjustment.upper() - 1.0;
            if key == gtk::gdk::Key::space && at_end {
                let next = state.borrow_mut().find(id).and_then(|tab| {
                    tab.document
                        .as_ref()
                        .and_then(|document| document.next.as_ref())
                        .map(|next| next.address.clone())
                });
                if let Some(next) = next {
                    follow_link(&ui, &state, id, &view, &next, false);
                    return glib::Propagation::Stop;
                }
            }
            let to = match key {
                gtk::gdk::Key::space | gtk::gdk::Key::Page_Down => adjustment.value() + page * 0.9,
                gtk::gdk::Key::BackSpace | gtk::gdk::Key::Page_Up => {
                    adjustment.value() - page * 0.9
                }
                gtk::gdk::Key::Down => adjustment.value() + step,
                gtk::gdk::Key::Up => adjustment.value() - step,
                gtk::gdk::Key::Home => adjustment.lower(),
                gtk::gdk::Key::End => adjustment.upper(),
                _ => return glib::Propagation::Proceed,
            };
            let highest = (adjustment.upper() - page).max(adjustment.lower());
            adjustment.set_value(to.clamp(adjustment.lower(), highest));
            glib::Propagation::Stop
        });
    }
    view.add_controller(keys);

    // Ссылки с клавиатуры (#34): Tab и Shift+Tab ходят по ссылкам статьи,
    // начиная с видимых, Enter открывает, Ctrl+Enter — вкладкой, Escape
    // снимает отметку. За последней ссылкой Tab уходит дальше по окну —
    // в шапку и на полку, как в браузере.
    let link_keys = gtk::EventControllerKey::new();
    {
        let ui = ui.clone();
        let state = state.clone();
        let view = view.clone();
        link_keys.connect_key_pressed(move |_, key, _, modifiers| {
            let ctrl = modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK);
            let shift = modifiers.contains(gtk::gdk::ModifierType::SHIFT_MASK);
            let handled = match key {
                gtk::gdk::Key::Tab | gtk::gdk::Key::KP_Tab if !ctrl => {
                    move_link_focus(&state, id, &view, !shift)
                }
                gtk::gdk::Key::ISO_Left_Tab if !ctrl => move_link_focus(&state, id, &view, false),
                gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                    let target = state.borrow_mut().find(id).and_then(|tab| {
                        tab.focus
                            .and_then(|at| tab.links.get(at))
                            .map(|link| link.target.clone())
                    });
                    match target {
                        Some(target) => {
                            follow_link(&ui, &state, id, &view, &target, ctrl);
                            true
                        }
                        None => false,
                    }
                }
                gtk::gdk::Key::Escape => drop_link_focus(&state, id, &view),
                _ => false,
            };
            if handled {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }
    view.add_controller(link_keys);

    // Масштаб колесом с Ctrl, как в браузере. Шаги копим: у мыши одно
    // движение колеса это ровно единица, а тачпад сыплет долями, и без
    // накопления страница улетала бы на край лестницы от одного жеста.
    let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    {
        let ui = ui.clone();
        let state = state.clone();
        let spun = Cell::new(0.0f64);
        wheel.connect_scroll(move |controller, _, dy| {
            if !controller
                .current_event_state()
                .contains(gtk::gdk::ModifierType::CONTROL_MASK)
            {
                return glib::Propagation::Proceed;
            }
            let total = spun.get() + dy;
            if total.abs() >= 1.0 {
                spun.set(0.0);
                // Колесо от себя — ближе, как и везде.
                zoom_by(&ui, &state, if total < 0.0 { 1 } else { -1 });
            } else {
                spun.set(total);
            }
            glib::Propagation::Stop
        });
    }
    view.add_controller(wheel);

    // Копирование снимает типографские знаки: в буфере лежат мягкие переносы
    // и неразрывные пробелы, а читателю в буфер обмена нужен чистый текст.
    // После штатного копирования переписываем буфер обмена очищенным текстом
    // (`copy-clipboard`, обработчик — после умолчания). Ctrl+C и «Копировать»
    // из контекстного меню идут через тот же сигнал. Таблица в выделении
    // встаёт своим текстом на место своего знака (#10), нарисованная формула —
    // исходником (#16): штатное копирование знак объекта просто роняет,
    // и они пропадали из скопированного.
    {
        let state = state.clone();
        view.connect_closure(
            "copy-clipboard",
            true,
            glib::closure_local!(move |view: gtk::TextView| {
                if let Some((text, changed)) = selected_text(&state, &view)
                    && changed
                {
                    view.clipboard().set_text(&text);
                }
            }),
        );
    }
    keep_selection_from_primary(state, &view);

    if let Some(address) = address {
        open(ui, state, id, address, true);
    } else {
        // Пустая вкладка — не пустой экран: читатель должен узнать,
        // куда попал. `show_intro` сам зовёт `sync`.
        show_intro(ui, state, id, &view);
        ui.entry.grab_focus();
    }
}

/// Выделенное в статье — текстом для буфера обмена: таблица в выделении —
/// своим текстом на месте своего знака (#10), нарисованная формула —
/// исходником `$…$` (#16), типографские знаки сняты. Второе — отличается ли
/// это от того, что положил бы GTK сам.
fn selected_text(state: &Rc<RefCell<State>>, view: &gtk::TextView) -> Option<(String, bool)> {
    let buffer = view.buffer();
    let (start, end) = buffer.selection_bounds()?;
    // Обработчик зовётся изнутри GTK — состояние может быть занято.
    // Объект выделения: место, текст и стоит ли он своей строкой.
    let within = start.offset()..end.offset();
    let mut objects: Vec<(i32, String, bool)> = state
        .try_borrow()
        .ok()
        .and_then(|borrowed| {
            borrowed
                .tabs
                .iter()
                .find(|tab| &tab.view == view)
                .map(|tab| {
                    let tables = tab
                        .tables
                        .iter()
                        .filter(|table| within.contains(&table.at))
                        .map(|table| (table.at, table.text.clone(), true));
                    let formulas = tab.shots.iter().filter_map(|shot| {
                        let Slot::Canvas(_, at) = &shot.slot else {
                            return None;
                        };
                        let source = brevier::math::bare(&shot.alt);
                        (matches!(shot.source, Source::Formula(_))
                            && within.contains(at)
                            && !source.is_empty())
                        .then(|| (*at, format!("${source}$"), false))
                    });
                    tables.chain(formulas).collect()
                })
        })
        .unwrap_or_default();
    objects.sort_by_key(|(at, ..)| *at);
    let mut selected = String::new();
    let mut from = start;
    for (at, text, block) in &objects {
        let object = buffer.iter_at_offset(*at);
        selected.push_str(&buffer.text(&from, &object, false));
        if *block && !selected.is_empty() && !selected.ends_with('\n') {
            selected.push('\n');
        }
        selected.push_str(text);
        if *block {
            selected.push('\n');
        }
        from = buffer.iter_at_offset(at + 1);
    }
    selected.push_str(&buffer.text(&from, &end, false));
    let changed = !objects.is_empty() || brevier::typeset::marked(&selected);
    Some((brevier::typeset::plain(&selected), changed))
}

/// Выделение статьи не зависит от того, кто владеет PRIMARY. GTK отдаёт
/// выделенное в PRIMARY (вставка средней кнопкой) из самого буфера и, когда
/// PRIMARY забирает другая программа, снимает выделение в буфере. Klipper
/// с синхронизацией выделения и буфера обмена забирает его на каждый шаг
/// протаскивания — выделенное мелькало и пропадало (13 ноября 2026). Поэтому
/// буфер в PRIMARY не участвует, а текст туда кладём сами, когда выделение
/// замерло: чужой хозяин PRIMARY выделения больше не трогает, вставка
/// средней кнопкой работает — и вставляет чистый текст, как Ctrl+C.
fn keep_selection_from_primary(state: &Rc<RefCell<State>>, view: &gtk::TextView) {
    // `GtkTextView` подключает буфер к PRIMARY при `realize` и отключает при
    // `unrealize`; счёт подключений у буфера — свой. Отключаем после его
    // подключения и подключаем обратно до его отключения: счёт сходится.
    view.connect_realize(|view| {
        view.buffer()
            .remove_selection_clipboard(&view.primary_clipboard());
    });
    view.connect_unrealize(|view| {
        view.buffer()
            .add_selection_clipboard(&view.primary_clipboard());
    });
    let pending: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    let state = state.clone();
    let weak = view.downgrade();
    view.buffer().connect_mark_set(move |buffer, _, mark| {
        let selection = buffer.selection_bound();
        if mark != &buffer.get_insert() && mark != &selection {
            return;
        }
        if let Some(waiting) = pending.borrow_mut().take() {
            waiting.remove();
        }
        if !buffer.has_selection() {
            return;
        }
        let state = state.clone();
        let weak = weak.clone();
        let pending_inner = pending.clone();
        let id = glib::timeout_add_local_once(PRIMARY_SETTLE, move || {
            pending_inner.borrow_mut().take();
            let Some(view) = weak.upgrade() else { return };
            if let Some((text, _)) = selected_text(&state, &view) {
                view.primary_clipboard().set_text(&text);
            }
        });
        *pending.borrow_mut() = Some(id);
    });
}

/// Сколько выделение должно простоять, чтобы уйти в PRIMARY: протаскивание
/// шлёт шаг на каждый пиксель, и текст на каждый шаг — лишняя работа.
const PRIMARY_SETTLE: Duration = Duration::from_millis(150);

fn close_tab(ui: &Ui, state: &Rc<RefCell<State>>, index: usize) {
    if index >= state.borrow().tabs.len() {
        return;
    }
    // Уходя, записываем прочитанное (#19) и бросаем загрузку: слушать её
    // больше некому.
    let id = state.borrow().tabs[index].id;
    leave_page(state, id);
    state.borrow_mut().tabs.remove(index).generation = u64::MAX;
    ui.notebook.remove_page(Some(index as u32));

    // Окно без вкладок показывать нечем — заводим чистую.
    if state.borrow().tabs.is_empty() {
        new_tab(ui, state, None);
        // Закрыли всё до одной — это тоже решение читателя, и сессия
        // обязана стать пустой, а не помнить закрытое.
        remember_session(ui, state);
        return;
    }
    ui.notebook.set_show_tabs(ui.notebook.n_pages() > 1);
    sync(ui, state, None);
    remember_session(ui, state);
}

/// Какая вкладка открыта. Прокрутка фоновой вкладки полку не трогает.
fn current_id(ui: &Ui, state: &Rc<RefCell<State>>) -> Option<u64> {
    let index = ui.notebook.current_page()? as usize;
    state.try_borrow().ok()?.tabs.get(index).map(|tab| tab.id)
}

fn current(ui: &Ui, state: &Rc<RefCell<State>>) -> Option<gtk::TextView> {
    let index = ui.notebook.current_page()? as usize;
    state.borrow().tabs.get(index).map(|tab| tab.view.clone())
}

/// «Loading» с точками. Точка прибавляется раз в секунду до десяти
/// и начинается заново: это не индикатор доли — долю мы не знаем,
/// `ureq` синхронный и о ходе загрузки не рассказывает, — а признак жизни.
/// Большая страница едет секунды, и неподвижная надпись всё это время
/// выглядит как зависшая программа.
fn show_loading(view: &gtk::TextView, dots: usize) {
    show_message(
        view,
        &format!("{}{}", tr("Loading"), ".".repeat(dots)),
        "",
        &[],
    );
}

/// Заводить часы на время загрузки. Останавливаются сами: вкладку закрыли,
/// страница приехала или читатель ушёл на другую — во всех трёх случаях
/// показывать точки больше некому.
fn tick_loading(state: &Rc<RefCell<State>>, id: u64, generation: u64, view: gtk::TextView) {
    let state = state.clone();
    let dots = Cell::new(1usize);
    glib::timeout_add_local(Duration::from_secs(1), move || {
        let alive = state
            .borrow_mut()
            .find(id)
            .is_some_and(|tab| tab.loading && tab.generation == generation);
        if !alive {
            return glib::ControlFlow::Break;
        }
        dots.set(dots.get() % LOADING_DOTS + 1);
        show_loading(&view, dots.get());
        glib::ControlFlow::Continue
    });
}

/// Вернуть вкладку туда, где её застали в прошлый раз.
///
/// Делается, только когда вкладка на экране и уже загрузилась:
/// `GtkTextView` невидимой страницы блокнота раскладки не считает,
/// и прокрутка в ней уходит в никуда. Поэтому место ждёт своего часа
/// во вкладке (`resume`) — восстановленная вкладка, куда за весь сеанс
/// так и не заглянули, унесёт своё место в следующую сессию нетронутым.
///
/// `settle`, а не один прыжок: картинки и таблицы добирают высоту
/// не сразу, и ранний прыжок промахивается — та же причина, что и у прыжка
/// по якорю.
fn resume_place(ui: &Ui, state: &Rc<RefCell<State>>) {
    let Some(index) = ui.notebook.current_page() else {
        return;
    };
    let ready = {
        let mut borrowed = state.borrow_mut();
        let Some(tab) = borrowed.tabs.get_mut(index as usize) else {
            return;
        };
        if tab.loading || tab.document.is_none() {
            return;
        }
        match tab.resume.take() {
            Some(place) if place > 0 => Some((tab.view.clone(), place)),
            _ => None,
        }
    };
    if let Some((view, place)) = ready {
        settle(&view, place, 0.0);
    }
}

/// Отметить открытую страницу — или снять отметку.
///
/// Про внутренние страницы (сама история, сами закладки) отметки не бывает:
/// класть список в список незачем, и звёздочка на них гаснет.
fn keep_page(ui: &Ui, state: &Rc<RefCell<State>>) {
    let Some(index) = ui.notebook.current_page() else {
        return;
    };
    let page = {
        let borrowed = state.borrow();
        let Some(tab) = borrowed.tabs.get(index as usize) else {
            return;
        };
        let title = tab
            .document
            .as_ref()
            .map(|document| document.title.clone())
            .unwrap_or_default();
        tab.history
            .current()
            .filter(|address| !address.is_internal())
            .cloned()
            .map(|address| (address, title))
    };
    let Some((address, title)) = page else { return };

    let kept = {
        let mut borrowed = state.borrow_mut();
        let offset = local_offset();
        borrowed.marks.toggle(&address, &title, offset)
    };
    if kept && let Some(id) = current_id(ui, state) {
        gather_pictures(state, id);
    }
    show_star(ui, kept);
    notice(
        ui,
        if kept {
            tr("Kept — the list is at brevier:bookmarks")
        } else {
            tr("Taken off the bookmarks")
        },
    );
}

/// Страницу положили в закладки или написали к ней заметку (#42): её
/// картинки, что уже скачаны (память вкладки, недельный кэш), — в архив.
/// В фоне: это копирование файлов.
fn gather_pictures(state: &Rc<RefCell<State>>, id: u64) {
    let Some((document, held)) = state.borrow_mut().find(id).and_then(|tab| {
        let document = tab.document.clone()?;
        let held: HashMap<String, Arc<Vec<u8>>> = brevier::markdown::images(&document.markdown)
            .iter()
            .filter_map(|link| match media::resolve(&document.address, link)? {
                Source::Web(url) => tab.blobs.get(&url).map(|bytes| (url, bytes)),
                Source::File(_) | Source::Formula(_) => None,
            })
            .collect();
        Some((document, held))
    }) else {
        return;
    };
    std::thread::spawn(move || {
        brevier::pictures::gather(&document, |url| {
            held.get(url).map(|bytes| (**bytes).clone())
        });
    });
}

/// Зажечь или погасить звёздочку.
fn show_star(ui: &Ui, kept: bool) {
    ui.star.set_icon_name(if kept {
        "starred-symbolic"
    } else {
        "non-starred-symbolic"
    });
}

/// Забыть всё прочитанное — с вопросом, потому что назад это не отыграть.
fn forget_everything(ui: &Ui, state: &Rc<RefCell<State>>) {
    let dialog = gtk::AlertDialog::builder()
        .message(tr("Forget everything you have read?"))
        .detail(
            "The list of pages goes away, the address bar stops suggesting them, \
             and the copies of what you read are deleted. Bookmarks and notes, \
             with their copies, and open tabs stay.",
        )
        .buttons([tr("Cancel"), tr("Forget")])
        .cancel_button(0)
        .default_button(0)
        .modal(true)
        .build();

    let window = ui.window.clone();
    let ui = ui.clone();
    let state = state.clone();
    dialog.choose(Some(&window), gio::Cancellable::NONE, move |answer| {
        if answer != Ok(1) {
            return;
        }
        state.borrow_mut().store.forget();
        // Копии страниц — такой же след прочитанного, как журнал. Память
        // вкладок не трогаем: открытые вкладки остаются, как и обещано.
        brevier::cache::Cache::open().forget();
        // Архив — тоже след прочитанного (#8): «забыть всё» значит всё,
        // кроме копий закладок и страниц с заметками — их обещано навсегда.
        // Сами заметки читатель написал сам (#39): их не трогаем.
        brevier::archive::Archive::open().forget(&brevier::notes::lasting());
        // И что прочитано на страницах (#19): файл и счёт в открытых вкладках.
        {
            let mut borrowed = state.borrow_mut();
            borrowed.readings.forget();
            for tab in &mut borrowed.tabs {
                if let Some(progress) = tab.progress.as_mut() {
                    progress.reset();
                }
            }
        }
        update_bars(&ui, &state);
        // А вот недавнее на начальных страницах — тот же журнал, и оставить
        // его на экране значило бы не забыть.
        let starts: Vec<(u64, gtk::TextView)> = state
            .borrow()
            .tabs
            .iter()
            .filter(|tab| !tab.settings && !tab.pending && tab.history.current().is_none())
            .map(|tab| (tab.id, tab.view.clone()))
            .collect();
        for (id, view) in starts {
            show_intro(&ui, &state, id, &view);
        }
        notice(&ui, tr("The list of pages you have read is empty now"));
    });
}

/// Запомнить решения читателя: тему, картинки, полку и её ширину.
///
/// Пишут их все окна, а не одно: в отличие от сессии, это одни и те же
/// значения, и затирать друг другу тут нечего.
fn remember_settings(ui: &Ui, state: &Rc<RefCell<State>>) {
    let borrowed = state.borrow();
    Settings {
        dark: borrowed.dark,
        high_contrast: borrowed.high_contrast,
        images: borrowed.images,
        shelf: ui.show_contents.is_active(),
        shelf_width: Some(ui.shelf_width.get()),
        archive: borrowed.archive,
        plain_archive: borrowed.plain_archive,
        // Шапка, что уезжает, — у телефона (#45); у окна её нет.
        slide_bar: Settings::default().slide_bar,
        full_screen: Settings::default().full_screen,
        // Листание касанием (#55) — тоже телефона.
        turn: Settings::default().turn,
        user_agent: borrowed.user_agent.clone(),
        own_user_agent: borrowed.own_user_agent,
        notes: borrowed.show_notes,
        typography: borrowed.typography,
        paper: borrowed.paper,
        dark_paper: borrowed.dark_paper,
        print: borrowed.print,
        language: CHOSEN_LANGUAGE.get(),
    }
    .save();
}

/// Запомнить открытое: вкладки, их путь и место в тексте.
///
/// Зовётся на каждое событие, которое меняет состав окна, — открыли,
/// закрыли, перешли, переключились. Файл маленький, запись целиком, так что
/// дешевле ловить момент «читатель закрыл окно» и надёжнее его же.
fn remember_session(ui: &Ui, state: &Rc<RefCell<State>>) {
    let borrowed = state.borrow();
    if !borrowed.keeps_session {
        return;
    }
    // Вкладку настроек в сессию не пишем: это временный экран, а не место,
    // куда читатель вернётся при следующем запуске. Текущей она поэтому и
    // помечается по идентификатору, а не по индексу блокнота — иначе, стоя
    // на настройках, читатель сбил бы отметку «текущей» соседней статье.
    let current_id = ui
        .notebook
        .current_page()
        .and_then(|index| borrowed.tabs.get(index as usize))
        .map(|tab| tab.id);
    let tabs: Vec<store::Opened> = borrowed
        .tabs
        .iter()
        .filter(|tab| !tab.settings)
        .map(|tab| store::Opened {
            addresses: tab.history.entries().iter().map(Address::display).collect(),
            // Вкладка, оставленная на начальной странице, возвращается
            // на первую страницу своего пути: пустых вкладок сессия
            // не поднимает, и путь пропал бы вместе с ней.
            at: tab.history.at().unwrap_or(0),
            // Место, которое ещё не применили, старше того, что показывает
            // виджет: у вкладки, которая пока не грузилась или не была
            // на экране, он честно отвечает «ноль», и этим нулём мы бы
            // затёрли настоящее место.
            place: tab.resume.unwrap_or_else(|| top_of(&tab.view)),
            current: Some(tab.id) == current_id,
        })
        .collect();
    drop(borrowed);
    store::remember(&tabs);
}

/// Открыть заново то, что было открыто. Возвращает `false`, если сессии нет:
/// тогда заводится обычная пустая вкладка.
fn restore_session(ui: &Ui, state: &Rc<RefCell<State>>) -> bool {
    let mut opened = 0;
    let mut front = 0;
    for tab in store::session() {
        let entries: Vec<Address> = tab
            .addresses
            .iter()
            .filter_map(|text| address::parse(text).ok())
            .collect();
        let at = tab.at.min(entries.len().saturating_sub(1));
        let Some(address) = entries.get(at).cloned() else {
            continue;
        };

        // Вкладка заводится пустой, а история ставится готовой: иначе
        // «назад» после восстановления упирался бы в начальную страницу.
        new_tab(ui, state, None);
        {
            let mut borrowed = state.borrow_mut();
            // Корешок называет страницу до того, как она поедет из сети:
            // заголовок берём из журнала посещённого, а если её там нет —
            // остаётся адрес, он тоже говорящий.
            let shown = borrowed
                .store
                .title_of(&address.display())
                .map(str::to_owned)
                .unwrap_or_else(|| address.display());
            let Some(fresh) = borrowed.tabs.last_mut() else {
                continue;
            };
            fresh.history = History::restored(entries, at);
            fresh.resume = Some(tab.place);
            fresh.pending = true;
            fresh.label.set_text(&clip(&shown, TAB_LABEL));
            fresh.label.set_tooltip_text(Some(&shown));
            // Начальную страницу, которую нарисовала пустая вкладка, убираем:
            // «что это за программа» читателю, вернувшемуся к своим вкладкам,
            // не адресовано, а показывать её вместо статьи — врать. Вместе
            // с текстом уходят и её ссылки с оглавлением: смещения в пустом
            // буфере ведут в никуда.
            fresh.view.buffer().set_text("");
            fresh.links.clear();
            fresh.marks.clear();
            fresh.anchors.clear();
        }
        if tab.current {
            front = opened;
        }
        opened += 1;
    }
    if opened == 0 {
        return false;
    }
    ui.notebook.set_current_page(Some(front));
    // Грузим ровно одну — ту, которую читатель сейчас видит. Остальные
    // подождут своей очереди, и большинство её не дождётся: вкладок,
    // до которых так и не дошли руки, в сессии всегда больше половины.
    wake_tab(ui, state);
    true
}

/// Открыть вкладку, которая до сих пор была только вкладкой.
///
/// Зовётся там, где вкладка выходит на экран. Ничего не делает, если
/// страница уже есть, — значит её можно звать не разбираясь.
fn wake_tab(ui: &Ui, state: &Rc<RefCell<State>>) {
    let Some(index) = ui.notebook.current_page() else {
        return;
    };
    let waking = {
        let mut borrowed = state.borrow_mut();
        let Some(tab) = borrowed.tabs.get_mut(index as usize) else {
            return;
        };
        if !tab.pending {
            return;
        }
        tab.pending = false;
        tab.history
            .current()
            .cloned()
            .map(|address| (tab.id, address))
    };
    // В историю вкладки этот адрес уже записан — он из неё и взят.
    if let Some((id, address)) = waking {
        open(ui, state, id, address, false);
    }
}

/// Показать подсказки к напечатанному.
///
/// Список строится по журналу посещённого, порядок считает ядро
/// (`store::suggest`): совпавшее с начала хоста, потом с середины адреса,
/// потом заголовком. Здесь только показ.
fn offer_hints(ui: &Ui, state: &Rc<RefCell<State>>) {
    if ui.quiet.get() {
        return;
    }
    let typed = ui.entry.text().to_string();
    let found = state.borrow().store.suggest(&typed, HINTS);
    // Уйдёт в поиск — первой строкой это и сказано (#50). Её адрес —
    // само напечатанное: открыть его и значит искать.
    let search = address::search_row(&typed);

    while let Some(child) = ui.hint_list.first_child() {
        ui.hint_list.remove(&child);
    }
    let rows = found.len() + usize::from(search.is_some());
    if rows == 0 {
        state.borrow_mut().hints.clear();
        ui.hints.popdown();
        return;
    }

    // Открытое всплывающее окно держит ту высоту, с которой его показали:
    // строк стало меньше — под списком осталась бы пустая плита. Показываем
    // заново, но только когда число строк и правда изменилось, иначе окно
    // мигало бы на каждом нажатии.
    if ui.hints.is_visible() && rows != state.borrow().hints.len() {
        ui.hints.popdown();
    }
    if let Some(label) = &search {
        ui.hint_list.append(&search_row(label));
    }
    for hint in &found {
        ui.hint_list.append(&hint_row(hint));
    }
    // Ничего не выбрано: первое нажатие Enter обязано открыть напечатанное,
    // а не то, что программа угадала за читателя. Выбирают стрелкой.
    ui.hint_list.unselect_all();
    state.borrow_mut().hints = search
        .map(|_| typed.trim().to_owned())
        .into_iter()
        .chain(found.into_iter().map(|hint| hint.address))
        .collect();

    // Ширину берём у строки: список — её продолжение вниз, и уже неё
    // он выглядел бы чужим.
    ui.hints
        .set_size_request(ui.entry.width().max(HINT_WIDTH), -1);
    ui.hints.popup();
}

/// Строка подсказки: заголовок сверху, адрес под ним приглушённым.
/// Ровно так устроена подсказка в браузерах, и по делу: заголовок
/// вспоминается, а адрес опознаётся.
fn hint_row(hint: &Hint) -> gtk::ListBoxRow {
    let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
    column.set_margin_start(10);
    column.set_margin_end(10);
    column.set_margin_top(4);
    column.set_margin_bottom(4);

    if !hint.title.is_empty() {
        let title = gtk::Label::builder()
            .label(&hint.title)
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .build();
        column.append(&title);
    }
    let address = gtk::Label::builder()
        .label(&hint.address)
        .xalign(0.0)
        .ellipsize(pango::EllipsizeMode::Middle)
        .build();
    address.add_css_class("hint-address");
    column.append(&address);

    let row = gtk::ListBoxRow::builder().can_focus(false).build();
    row.set_child(Some(&column));
    row
}

/// Строка «Search DuckDuckGo for “…”»: одна строка текста, без адреса
/// под ней — адрес выдачи читателю ничего не скажет. Высотой — как
/// строка журнала с заголовком, чтобы список не прыгал.
fn search_row(label: &str) -> gtk::ListBoxRow {
    let text = gtk::Label::builder()
        .label(label)
        .xalign(0.0)
        .ellipsize(pango::EllipsizeMode::End)
        .margin_start(10)
        .margin_end(10)
        .margin_top(4)
        .margin_bottom(4)
        .build();
    let row = gtk::ListBoxRow::builder().can_focus(false).build();
    row.set_child(Some(&text));
    row
}

/// Шаг по списку подсказок. По кругу, как в браузере: список короткий,
/// и упираться в его край читателю незачем.
fn walk_hints(ui: &Ui, step: i32) {
    let mut rows = Vec::new();
    let mut child = ui.hint_list.first_child();
    while let Some(row) = child {
        child = row.next_sibling();
        if let Ok(row) = row.downcast::<gtk::ListBoxRow>() {
            rows.push(row);
        }
    }
    if rows.is_empty() {
        return;
    }
    let at = match ui.hint_list.selected_row() {
        Some(row) => row.index() + step,
        // Сверху вниз — с первой строки, снизу вверх — с последней.
        None if step > 0 => 0,
        None => rows.len() as i32 - 1,
    };
    let at = at.rem_euclid(rows.len() as i32) as usize;
    ui.hint_list.select_row(Some(&rows[at]));
}

/// Открыть выбранную подсказку.
fn take_hint(ui: &Ui, state: &Rc<RefCell<State>>, address: &str) {
    ui.hints.popdown();
    set_address(ui, address);
    match address::parse(address) {
        Ok(address) => open_current(ui, state, address, true),
        Err(error) => {
            let problem = describe(&error);
            if let Some(view) = current(ui, state) {
                show_message(&view, problem.headline, &problem.detail, &[]);
            }
        }
    }
}

/// Написать в адресной строке — от имени программы, а не читателя.
/// На время правки подсказки молчат: иначе каждый переход по ссылке
/// выбрасывал бы список поверх статьи.
fn set_address(ui: &Ui, text: &str) {
    ui.quiet.set(true);
    ui.entry.set_text(text);
    ui.quiet.set(false);
    mark_insecure(ui, text);
}

/// «Not secure» — только там, где это правда что-то значит.
///
/// Замочка на защищённой странице нет намеренно, и это не лень: браузеры
/// от него отказались, потому что читатель понимал его как «сайт надёжный»,
/// а означает он всего лишь «канал зашифрован». Отмечать надо обратное —
/// страницу, приехавшую по `http://`: её видит и правит любой посредник
/// по дороге.
///
/// Сайта с непроверенным сертификатом здесь быть не может вовсе: такую
/// страницу мы не открываем, а объясняем отказ целой страницей
/// (`failure.rs`). Значок ей не нужен — она сама и есть предупреждение.
fn mark_insecure(ui: &Ui, address: &str) {
    let insecure = address.starts_with("http://");
    ui.entry
        .set_primary_icon_name(insecure.then_some(INSECURE_ICON));
    ui.entry
        .set_primary_icon_tooltip_text(insecure.then_some(tr(INSECURE)));
    ui.entry.set_primary_icon_activatable(false);
    ui.entry.set_primary_icon_sensitive(false);
}

/// Смещение местных часов от UTC, в секундах. Часового пояса ядро не знает
/// и знать не должно; у окна он есть — от GLib.
fn local_offset() -> i32 {
    glib::DateTime::now_local()
        .map(|now| (now.utc_offset().0 / 1_000_000) as i32)
        .unwrap_or(0)
}

/// Чем открыть текущую страницу снаружи. Не то же, что показано в строке:
/// короткую форму `gh:owner/repo` чужой браузер не понимает, а у своей
/// страницы внешнего адреса нет вовсе.
fn current_target(ui: &Ui, state: &Rc<RefCell<State>>) -> Option<String> {
    let index = ui.notebook.current_page()? as usize;
    state
        .borrow()
        .tabs
        .get(index)?
        .history
        .current()
        .map(Address::external)
        .filter(|target| !target.is_empty())
}

fn open_current(ui: &Ui, state: &Rc<RefCell<State>>, address: Address, remember: bool) {
    let Some(index) = ui.notebook.current_page() else {
        return;
    };
    // Заимствование отпускаем до `new_tab`: в заголовке `match` оно жило бы
    // до конца `match`, и набор адреса на вкладке настроек ронял окно.
    let tab = state
        .borrow()
        .tabs
        .get(index as usize)
        .map(|tab| (tab.id, tab.settings));
    match tab {
        // На вкладке настроек статье места нет — открываем её новой вкладкой,
        // а не поверх переключателей.
        Some((_, true)) => new_tab(ui, state, Some(address)),
        Some((id, false)) => open(ui, state, id, address, remember),
        None => {}
    }
}

/// Шаг по истории текущей вкладки.
fn step(ui: &Ui, state: &Rc<RefCell<State>>, backwards: bool) {
    let Some(index) = ui.notebook.current_page() else {
        return;
    };
    let step = {
        let mut borrowed = state.borrow_mut();
        let Some(tab) = borrowed.tabs.get_mut(index as usize) else {
            return;
        };
        // Где читатель стоит на этой странице — запоминаем, пока `at` ещё
        // указывает на неё, чтобы вернуть его сюда шагом обратно.
        let here = top_of(&tab.view);
        tab.history.set_place(here);
        let moved = if backwards {
            tab.history.back()
        } else {
            tab.history.forward()
        };
        // Куда прокрутить страницу назначения, когда она приедет.
        let place = tab.history.place();
        moved.then(|| (tab.id, tab.history.current().cloned(), place))
    };
    let Some((id, address, place)) = step else {
        return;
    };
    // Назад с первой страницы — на начальную: она корень истории вкладки.
    let Some(address) = address else {
        show_start(ui, state, id);
        return;
    };
    if let Some(tab) = state.borrow_mut().find(id) {
        tab.resume = (place > 0).then_some(place);
    }
    open(ui, state, id, address, false);
}

/// Вернуть вкладку на начальную страницу (#26). Загрузку, если она шла,
/// бросаем — показывать её ответ уже некуда; полку очищаем от навигации
/// и лент прежней страницы. Точки входа проекта не трогаем: они вкладки,
/// а не страницы, и шаг «вперёд» в тот же репозиторий их не повторит.
fn show_start(ui: &Ui, state: &Rc<RefCell<State>>, id: u64) {
    let view = {
        let mut borrowed = state.borrow_mut();
        let Some(tab) = borrowed.find(id) else { return };
        tab.generation += 1;
        tab.loading = false;
        tab.resume = None;
        tab.document = None;
        tab.shots.clear();
        tab.site.clear();
        tab.feeds.clear();
        tab.label.set_text(tr("New tab"));
        tab.label.set_tooltip_text(None);
        tab.view.clone()
    };
    show_intro(ui, state, id, &view);
    remember_session(ui, state);
}

/// Открыть адрес в названной вкладке.
fn open(ui: &Ui, state: &Rc<RefCell<State>>, id: u64, address: Address, remember: bool) {
    open_with(ui, state, id, address, remember, false);
}

/// Открыть адрес; `fresh` — мимо обоих кэшей, прямо из сети (перезагрузка).
///
/// Откуда берётся страница, по порядку: память вкладки («назад/вперёд»),
/// недельная копия на диске (`brevier::cache`), сеть. Скачанное ложится
/// и в память, и на диск.
fn open_with(
    ui: &Ui,
    state: &Rc<RefCell<State>>,
    id: u64,
    address: Address,
    remember: bool,
    fresh: bool,
) {
    // Решётку в адресе запоминаем здесь: серверу её не отправляют, и в адресе
    // загруженного документа её уже не будет.
    let anchor = page::anchor_in(&address);
    // Ключ кэша — тот адрес, которым по вкладке и ходят «назад/вперёд».
    // Внутренние страницы (сама история) не кэшируем: они обязаны показывать
    // то, что на диске, а не слепок момента. Снимок Wayback (#9) — страница
    // из сети, как любая: два запроса к архиву на шаг назад ни к чему.
    let key = address.display();
    let cacheable = !matches!(address, Address::Internal(_))
        || matches!(address, Address::Internal(Internal::Wayback(_)));
    leave_page(state, id);
    let (generation, cached) = {
        let mut state = state.borrow_mut();
        let Some(tab) = state.find(id) else { return };
        tab.fresh_visit = remember && anchor.is_none();
        if remember {
            // Место на покидаемой странице — чтобы «назад» вернул сюда,
            // а не в её начало. У новой вкладки истории ещё нет, и запись
            // молча ни к чему не привяжется.
            let here = top_of(&tab.view);
            tab.history.set_place(here);
            tab.history.visit(address.clone());
            // Переход в сторону обрубает «вперёд» — вместе с ним из кэша
            // уходят страницы, до которых больше не дойти.
            prune_pages(tab);
        }
        tab.generation += 1;
        // «Назад» и «вперёд» по уже показанной странице — из памяти, без сети:
        // страница у читателя уже была, тянуть её заново незачем. Свежий заход
        // (набор адреса, клик по ссылке) кэш обходит — там читатель просит
        // именно новую загрузку.
        let cached = (!remember && cacheable && !fresh)
            .then(|| tab.pages.get(&key).cloned())
            .flatten();
        if cached.is_none() {
            tab.loading = true;
            // Корешок вкладки не мигает точками намеренно: ширина строки в нём
            // меняла бы ширину самой вкладки, и полоса корешков дёргалась бы
            // раз в секунду.
            tab.label.set_text(&clip(tr("Loading…"), TAB_LABEL));
        }
        (tab.generation, cached)
    };

    // Прошлый запуск умер посреди этой страницы (#57): сами не открываем,
    // спрашиваем. Раньше кэшей — иначе её картинки уронили бы окно снова.
    if brevier::guard::suspected(&key) {
        if let Some(view) = view_of(state, id) {
            let problem = brevier::failure::closed_last_time(&address);
            show_problem(ui, state, id, &view, &problem, &address.external());
        }
        return;
    }

    // Есть в кэше — показываем сразу, тем же трактом, что и свежую загрузку.
    if let Some(document) = cached {
        show_document(ui, state, id, &document, anchor.as_deref());
        return;
    }

    // Недельная копия на диске. Читается сразу, без потока: это один файл
    // в десятки килобайт, а «Loading…» на кадр мигал бы зря. Что страница
    // из копии, говорим строкой — это не та страница, что сейчас на сайте.
    if !fresh && let Some(copy) = brevier::cache::Cache::open().page(&address) {
        show_document(ui, state, id, &copy.document, anchor.as_deref());
        if current_id(ui, state) == Some(id) {
            notice(
                ui,
                &format!(
                    "{} Ctrl+R loads the page afresh.",
                    brevier::cache::copy_note(copy.saved)
                ),
            );
        }
        if cacheable && let Some(tab) = state.borrow_mut().find(id) {
            tab.pages.insert(key, copy.document);
        }
        return;
    }

    sync(ui, state, None);

    if let Some(view) = view_of(state, id) {
        show_loading(&view, 1);
        tick_loading(state, id, generation, view);
    }

    let ui = ui.clone();
    let state = state.clone();
    // Чем открыть это в чужом браузере — считаем до того, как адрес уедет
    // в поток загрузки: на отказе он понадобится, а его уже не будет.
    let external = address.external();
    let (archive_on, form) = {
        let borrowed = state.borrow();
        let form = if borrowed.plain_archive {
            brevier::archive::Form::Plain
        } else {
            brevier::archive::Form::Compressed
        };
        (borrowed.archive, form)
    };
    let offset = local_offset();
    let working = key.clone();
    glib::spawn_future_local(async move {
        let loaded = off_main(move || {
            // Пока страница едет и разбирается, сторож (#57) знает, какая.
            let _working = brevier::guard::opening(&working);
            // Отказ объясняем здесь же, в потоке: объяснение заглядывает
            // в архив за копией страницы (#9).
            let document = brevier::open(&address, UserAgent::Honest).map_err(|error| {
                describe_page(&error, &address, &brevier::archive::Archive::open())
            })?;
            // На диск — здесь же, в потоке: кэш сам решает, годится ли
            // документ (статья из сети — да, лента и свои страницы — нет).
            brevier::cache::Cache::open().keep(&address, &document);
            // И в архив (#8), по тому же правилу: что кладётся — решает он.
            let copy = archive_on
                .then(|| {
                    brevier::archive::Archive::open().keep_as(
                        &document,
                        &brevier::store::Stamp::now(offset),
                        form,
                    )
                })
                .flatten();
            Ok::<_, Failure>((document, copy))
        })
        .await;

        // Читатель уже ушёл на другую страницу — ответ никому не нужен.
        if state.borrow_mut().find(id).map(|tab| tab.generation) != Some(generation) {
            return;
        }
        let Some(view) = view_of(&state, id) else {
            return;
        };

        match loaded {
            Ok(Ok((document, copy))) => {
                if let Some(tab) = state.borrow_mut().find(id) {
                    tab.copy = copy;
                }
                show_document(&ui, &state, id, &document, anchor.as_deref());
                // Кладём в кэш вкладки: теперь «назад» покажет её без сети.
                if cacheable && let Some(tab) = state.borrow_mut().find(id) {
                    tab.pages.insert(key.clone(), document.clone());
                }
            }
            Ok(Err(problem)) => show_problem(&ui, &state, id, &view, &problem, &external),
            Err(_) => {
                if let Some(tab) = state.borrow_mut().find(id) {
                    tab.loading = false;
                }
                show_message(&view, tr("The load fell through"), "", &[]);
            }
        }
    });
}

/// Разложить готовый документ по вкладке и привести окно в порядок.
///
/// Общий путь для двух заходов: свежей загрузки из сети и показа из кэша
/// «назад/вперёд». Отсюда и синхронность — вся отрисовка, отметки, полка
/// и оживление картинок в одном месте, чтобы кэш и сеть вели себя одинаково.
fn show_document(
    ui: &Ui,
    state: &Rc<RefCell<State>>,
    id: u64,
    document: &Document,
    anchor: Option<&str>,
) {
    let Some(view) = view_of(state, id) else {
        return;
    };
    dress(state, &view);
    let page = render(&view, document, anchor);
    // Клавиатуру отдаём только той вкладке, которую читатель видит. Фоновая,
    // догрузившись, забирала её себе, и стрелки с пробелом переставали
    // прокручивать открытую страницу — заметно на восстановлении сессии.
    if current_id(ui, state) == Some(id) {
        view.grab_focus();
    }
    // Список ссылок показываем как есть, но говорим, что это он: читатель
    // пришёл на главную блога не читать, а выбирать.
    if document.kind == brevier::Kind::Listing {
        notice(ui, tr(LISTING));
    } else if document.served {
        // Сайт отдал markdown сам — извлечения не было, текст точный.
        notice(ui, tr(SERVED_MARKDOWN));
    }
    let mut borrowed = state.borrow_mut();
    // В историю идёт то, что открылось, и адрес итоговый — после редиректов.
    let copy = borrowed.find(id).and_then(|tab| tab.copy.take());
    borrowed.store.record_with(
        &document.address,
        &document.title,
        local_offset(),
        copy.as_deref(),
    );
    let seen = current_zoom(&borrowed);
    let typography = borrowed.typography;
    let paper = rgb(colors(borrowed.theme()).paper);
    // Прогресс чтения (#19) — у статьи, не у списка ссылок и не у своих
    // страниц. Записанное о ней поднимаем сразу: доли на полке видны с порога.
    let readable = document.kind == brevier::Kind::Article
        && !matches!(document.address, Address::Internal(_));
    let saved = readable
        .then(|| borrowed.readings.find(&document.address.display()).cloned())
        .flatten();
    let progress = readable.then(|| {
        let mut progress = Progress::new(&document.address.display(), &page.text, &page.anchors);
        if let Some(saved) = &saved {
            progress.restore(saved);
        }
        progress
    });
    let mut offered = None;
    if let Some(tab) = borrowed.find(id) {
        // Предложить продолжить — только странице, открытой заново, и без
        // якоря: «назад», сессия и ссылка на раздел ставят место сами.
        let fresh = std::mem::take(&mut tab.fresh_visit);
        if fresh
            && anchor.is_none()
            && tab.resume.is_none()
            && let (Some(progress), Some(saved)) = (&progress, &saved)
        {
            offered = reading::offer(progress, saved);
        }
        tab.progress = progress;
    }
    if let Some(tab) = borrowed.find(id) {
        tab.loading = false;
        tab.label.set_text(&clip(&document.title, TAB_LABEL));
        tab.label.set_tooltip_text(Some(&document.title));
        tab.links = page.links;
        tab.focus = None;
        tab.marks = page.marks;
        tab.leads = page.leads;
        tab.anchors = page.anchors;
        tab.shots = page.shots.clone();
        tab.tables = page.tables;
        tab.site = site_rows(&document.site);
        tab.feeds = site_rows(&document.feeds);
        tab.document = Some(document.clone());
        tab.zoom_seen = seen;
        tab.type_seen = typography;
        tab.density_seen = density(ui);
        tab.paper_seen = paper;
    }
    drop(borrowed);
    place_notes(state, id);
    lay_notes(state, id, None);
    sync(ui, state, None);
    resume_place(ui, state);
    remember_session(ui, state);
    seek_entries(ui, state, id, &document.address);
    match offered {
        Some((at, share)) if current_id(ui, state) == Some(id) => {
            offer_continue(ui, state, id, at, share);
        }
        _ => withdraw_offer(ui, state),
    }
    // Заглушки оживляем после того, как вкладка узнала про них: клик
    // по заглушке ищет вкладку по номеру.
    let eager = state.borrow().images;
    for shot in &page.shots {
        place_shot(ui, state, id, shot, None);
        // Именно в эту вкладку, а не в открытую: пока страница грузилась,
        // читатель мог уйти смотреть другую.
        if eager || matches!(shot.source, Source::Formula(_)) {
            load_shot(ui, state, id, shot);
        }
    }
    for cell in &page.cells {
        follow_cell_links(ui, state, id, cell);
    }
}

/// Выбросить из кэша страницы, до которых по истории больше не дойти.
/// Зовётся после перехода в сторону: `visit` обрубает «вперёд», и держать
/// обрубленное в памяти незачем.
fn prune_pages(tab: &mut Tab) {
    let live: Vec<String> = tab.history.entries().iter().map(Address::display).collect();
    tab.pages.retain(|key, _| live.contains(key));
}

fn view_of(state: &Rc<RefCell<State>>, id: u64) -> Option<gtk::TextView> {
    state
        .borrow()
        .tabs
        .iter()
        .find(|tab| tab.id == id)
        .map(|tab| tab.view.clone())
}

/// Привести окно в соответствие с открытой вкладкой.
fn sync(ui: &Ui, state: &Rc<RefCell<State>>, index: Option<usize>) {
    let index = index.or_else(|| ui.notebook.current_page().map(|page| page as usize));
    let Some(index) = index else { return };

    let (
        address,
        here,
        (can_back, back_home),
        can_forward,
        marks,
        entries,
        site,
        feeds,
        title,
        kept,
    ) = {
        let borrowed = state.borrow();
        let Some(tab) = borrowed.tabs.get(index) else {
            return;
        };
        // Звёздочка — про открытую страницу, а не про вкладку: гаснет
        // на внутренних (список в списке ни к чему) и на пустой.
        let open_now = tab.history.current();
        let kept = open_now
            .filter(|address| !address.is_internal())
            .map(|address| borrowed.marks.has(&address.display()));
        (
            tab.history
                .current()
                .map(Address::display)
                .unwrap_or_default(),
            tab.history.current().and_then(directory_row),
            (tab.history.can_go_back(), tab.history.at_first()),
            tab.history.can_go_forward(),
            tab.marks.clone(),
            // Точки входа — свойство вкладки, но уводят они с открытой
            // страницы проекта; на начальной их показывать не к чему.
            if open_now.is_some() {
                tab.entries.clone()
            } else {
                Vec::new()
            },
            tab.site.clone(),
            tab.feeds.clone(),
            tab.label.text().to_string(),
            kept,
        )
    };
    ui.star.set_sensitive(kept.is_some());
    show_star(ui, kept.unwrap_or(false));

    set_address(ui, &address);
    ui.back.set_sensitive(can_back);
    // Стрелка остаётся стрелкой и на первой странице вкладки; куда она
    // теперь ведёт, говорит подсказка. Погасшая (вкладка открыта снаружи)
    // на начальную не ведёт и так не подписывается.
    ui.back.set_tooltip_text(Some(if can_back && back_home {
        tr("Back to the start page (Alt+←)")
    } else {
        tr("Back (Alt+←)")
    }));
    ui.forward.set_sensitive(can_forward);

    // Ступень видна, только когда она не «как задумано»: кнопка, всегда
    // показывающая «100%», не говорит ничего и занимает место в панели.
    let step = current_zoom(&state.borrow());
    ui.zoom_level
        .set_label(&format!("{}%", (ZOOM_STEPS[step] * 100.0).round() as i32));
    ui.zoom_level.set_visible(step != ZOOM_NORMAL);
    // Общая ступень — в ней же считается ширина колонки ниже по этой функции.
    set_scale(&state.borrow());
    ui.window.set_title(Some(&if address.is_empty() {
        "Brevier".to_owned()
    } else {
        lang::fill(tr("{title} — Brevier"), &[("title", &title)])
    }));

    let (total, theme) = {
        let borrowed = state.borrow();
        let total = ui
            .notebook
            .current_page()
            .and_then(|index| borrowed.tabs.get(index as usize))
            .and_then(|tab| tab.progress.as_ref())
            .map(Progress::total)
            .unwrap_or(0);
        (total, borrowed.theme())
    };
    let noted = {
        let borrowed = state.borrow();
        index_notes(&borrowed, index)
    };
    let (shelf, bars) = fill_contents(
        &ui.contents,
        &marks,
        total,
        theme,
        &entries,
        here.as_ref(),
        &noted,
        &feeds,
        &site,
    );
    let empty = shelf.is_empty();
    {
        let mut borrowed = state.borrow_mut();
        borrowed.shelf = shelf;
        borrowed.bars = bars;
        // Полка собрана заново — вставленных вех в ней больше нет.
        borrowed.inner = None;
    }
    update_bars(ui, state);
    ui.show_contents.set_sensitive(!empty);
    ui.shelf.set_visible(ui.show_contents.is_active() && !empty);
    fit_shelf(ui);
    follow(ui, state);

    // Поиск открыт — ищем в том, что теперь на экране: подсветка и счётчик
    // принадлежат странице, а не строке ввода.
    if ui.search.is_search_mode() {
        find(ui, state, &ui.needle.text(), true);
    }
}

/// Поставить делитель так, чтобы полка вышла той ширины, какую выбрали.
///
/// Позицию GTK считает от левого края, а полка стоит у правого: держать
/// позицию значило бы отдавать полке весь прирост окна. Поэтому хранится
/// ширина, а позиция каждый раз считается заново.
fn fit_shelf(ui: &Ui) {
    let width = ui.split.width();
    if width <= 0 {
        // Окно ещё не разложено, ширины нет — считать не по чему. Первая
        // страница открывается до показа окна, и без этого возврата полка
        // так и осталась бы самой узкой, какую позволяет `width_request`.
        let ui = ui.clone();
        ui.split.clone().add_tick_callback(move |split, _| {
            if split.width() <= 0 {
                return glib::ControlFlow::Continue;
            }
            fit_shelf(&ui);
            glib::ControlFlow::Break
        });
        return;
    }
    // Полке достаётся то, чего не заняла колонка. На большой ступени
    // колонка растёт, и место кончается: тогда полка уходит целиком,
    // а не мельчает до переносов по слогам. Мера — обещание продукта,
    // полка — удобство; уступает удобство. Вернётся само, как только
    // масштаб или окно позволят.
    // Колонка — не уже, чем позволяет она сама: делитель левее её
    // наименьшей ширины GTK не пустит, а при следующем росте окна отдаст
    // прибавку полке, и та запомнится выбором читателя.
    let column = ui
        .split
        .start_child()
        .map_or(0, |side| side.measure(gtk::Orientation::Horizontal, -1).0)
        .max(column_px());
    let free = width - column;
    if free < TOC_MIN {
        ui.shelf.set_visible(false);
        return;
    }
    // Шире половины окна полки не бывает: она рядом со статьёй, а не вместо
    // неё. Снизу её держит `width_request`, и делитель туда не пустит.
    let room = TOC_MAX.min((width / 2).max(TOC_MIN)).min(free);
    ui.split
        .set_position(width - ui.shelf_width.get().clamp(TOC_MIN, room));
}

/// Отметить на полке то место страницы, где читатель сейчас.
///
/// Полка без этого отвечает только на вопрос «что на странице есть»,
/// а читателю по ходу чтения нужен и второй — «где я в ней».
fn follow(ui: &Ui, state: &Rc<RefCell<State>>) {
    if !ui.shelf.is_visible() {
        return;
    }
    let Some(page) = ui.notebook.current_page() else {
        return;
    };
    // Прокрутка приходит и посреди перестройки состояния: заём тогда занят,
    // а подсветке довольно дождаться следующего движения.
    let Ok(borrowed) = state.try_borrow() else {
        return;
    };
    let Some(tab) = borrowed.tabs.get(page as usize) else {
        return;
    };
    let view = tab.view.clone();

    // Мерим не по верхней кромке, а по той строке, куда ставит заголовок
    // прыжок по оглавлению: иначе заголовок, к которому только что перешли,
    // оказывается выше пробы и текущим не считается.
    //
    // Плюс полстроки запаса. Прыжок ставит верх заголовка ровно на линию
    // пробы, и промаха в пиксель хватает, чтобы проба попала в строку выше,
    // а на полке отметился предыдущий раздел — то самое «кликнул, а горит
    // не то».
    let seen = view.visible_rect();
    let slack = (text_px() * typeset().leading / 2.0) as i32;
    let probe = seen.y() + (f64::from(seen.height()) * ANCHOR_ALIGN) as i32 + slack;
    // Проба мимо текста — не ответ «конец документа», а «сейчас не знаю».
    // Посреди прокрутки `GtkTextView` перекладывает строки, и высота
    // документа на кадр расходится с прокруткой; считать такую пробу
    // концом значило бы подсвечивать последний пункт — он и мигал.
    let Some(place) = view.iter_at_location(0, probe) else {
        return;
    };
    let offset = place.offset();

    // Вехи раздела, где читатель (#19): ядро решает, длинный ли он, по тому,
    // сколько текста видно разом. Пока окно не разложено, экран не мерян —
    // и полку не трогаем: по крохотному «экрану» вех вышли бы сотни.
    let total = view.buffer().char_count().max(0) as usize;
    let screen = average_screen(&view, total);
    let wanted = (screen >= MIN_SCREEN)
        .then(|| {
            reading::inner_of(
                &tab.marks,
                &tab.leads,
                total,
                offset.max(0) as usize,
                screen,
            )
        })
        .flatten();
    let same = match (&borrowed.inner, &wanted) {
        (None, None) => true,
        (Some(have), Some((section, _))) => {
            have.section == *section
                && have.screen * 5 >= screen * 4
                && screen * 5 >= have.screen * 4
        }
        // Экран не мерян — оставить, что есть.
        (Some(_), None) => screen < MIN_SCREEN,
        (None, Some(_)) => false,
    };
    drop(borrowed);
    if !same {
        split_section(ui, state, wanted, screen, total);
    }
    let Ok(borrowed) = state.try_borrow() else {
        return;
    };

    let mut here = None;
    for (index, row) in borrowed.shelf.iter().enumerate() {
        match row {
            Row::Jump(at) | Row::Inner(at) if *at <= offset => here = Some(index),
            // Дальше только заголовки ниже пробы: они по порядку.
            Row::Jump(_) | Row::Inner(_) => break,
            _ => {}
        }
    }
    drop(borrowed);

    match here.and_then(|index| ui.contents.row_at_index(index as i32)) {
        // Выше первого заголовка отмечать нечего: читатель ещё во врезке.
        None => ui.contents.unselect_all(),
        Some(row) if row.is_selected() => {}
        Some(row) => {
            ui.contents.select_row(Some(&row));
            reveal(&ui.shelf_view, &row);
        }
    }
}

/// Вехи раздела, вставленные в полку под его строкой (#19).
struct Inner {
    /// Номер раздела среди строк оглавления (`Tab::marks`).
    section: usize,
    /// Знаков на экране, по которым вехи считались: окно стало заметно выше
    /// или ниже, сменился масштаб — считаем заново.
    screen: usize,
    rows: Vec<gtk::ListBoxRow>,
}

/// Меньше знаков на экране не бывает: столько видно, пока окно не разложено.
const MIN_SCREEN: usize = 200;

/// Сколько знаков на экране — в среднем по странице: знаков всего × высота
/// окна / высота текста. Не видимый кусок: тот в конце страницы короче
/// (под текстом поле), в коде с длинными строками — длиннее, и вехи раздела,
/// пересчитанные по нему на ходу, мигали — в конце лицензии CC пункты «c»
/// и «d» появлялись на миг и пропадали, а места рядом прыгали
/// (10 ноября 2026). Среднее меняется с размером окна и масштабом, а не
/// с прокруткой. `0` — окно ещё не разложено.
fn average_screen(view: &gtk::TextView, total: usize) -> usize {
    let Some(bar) = view.vadjustment() else {
        return 0;
    };
    let (seen, tall) = (bar.page_size(), bar.upper());
    if seen <= 0.0 || tall <= 0.0 {
        return 0;
    }
    (total as f64 * (seen / tall).min(1.0)).round() as usize
}

/// Поставить под строкой раздела, где читатель, его вехи (#19) и убрать
/// вехи прежнего раздела. Только у текущего: вехи всех длинных разделов
/// разом утопили бы оглавление.
///
/// Веха — строка как у вехи оглавления: начало абзаца, приглушённо, место
/// справа. Полоски прочитанного у неё нет: её показывает строка раздела,
/// а полка — про то, что на странице, не отчёт о чтении.
fn split_section(
    ui: &Ui,
    state: &Rc<RefCell<State>>,
    wanted: Option<(usize, Vec<page::Mark>)>,
    screen: usize,
    total: usize,
) {
    let Ok(mut borrowed) = state.try_borrow_mut() else {
        return;
    };
    let theme = borrowed.theme();
    if let Some(old) = borrowed.inner.take() {
        for row in &old.rows {
            ui.contents.remove(row);
        }
        borrowed.shelf.retain(|row| !matches!(row, Row::Inner(_)));
    }
    let Some((section, marks)) = wanted else {
        return;
    };
    // Строка раздела — `section`-я среди строк оглавления.
    let Some(at) = borrowed
        .shelf
        .iter()
        .enumerate()
        .filter(|(_, row)| matches!(row, Row::Jump(_)))
        .nth(section)
        .map(|(index, _)| index)
    else {
        return;
    };
    let mut rows = Vec::with_capacity(marks.len());
    for (n, mark) in marks.iter().enumerate() {
        let place = reading::place(mark.offset, total);
        let (row, label, _, _) = shelf_row_with_share(
            &mark.title,
            i32::from(mark.level.saturating_sub(1)) * 12,
            Some(&place),
            theme,
        );
        label.add_css_class("dim-label");
        let index = at + 1 + n;
        ui.contents.insert(&row, index as i32);
        borrowed.shelf.insert(index, Row::Inner(mark.offset as i32));
        rows.push(row);
    }
    borrowed.inner = Some(Inner {
        section,
        screen,
        rows,
    });
}

/// Довести отмеченную строку до глаз — и не дальше того. Полка, которая
/// прыгает на каждом повороте колеса, мешает больше, чем помогает.
fn reveal(pane: &gtk::ScrolledWindow, row: &gtk::ListBoxRow) {
    let bar = pane.vadjustment();
    let top = f64::from(row.allocation().y());
    let bottom = top + f64::from(row.height());
    if top < bar.value() {
        bar.set_value(top);
    } else if bottom > bar.value() + bar.page_size() {
        bar.set_value(bottom - bar.page_size());
    }
}

/// Тема. Кроме настройки GTK перекрашиваем страницу и свои теги: цвет бумаги,
/// ссылки и приглушённого текста — часть типографики, а не оформления окна.
fn apply_theme(ui: &Ui, state: &Rc<RefCell<State>>) {
    let theme = state.borrow().theme();
    if let Some(settings) = gtk::Settings::default() {
        set_color_scheme(&settings, theme.dark);
    }
    ui.paint.load_from_data(&page_css(theme));
    for tab in &state.borrow().tabs {
        recolor(&tab.view.buffer(), theme);
        if let Some(article) = tab.view.downcast_ref::<Article>() {
            article.set_rule_color(rule_color(theme));
            article.margin().set_color(rgba(colors(theme).note_rule));
        }
    }
    // Картинки с прозрачным легли на бумагу прежнего контраста: открытую
    // вкладку перерисовываем сразу, фоновые — при показе.
    rezoom_current(ui, state);
    lay_current_notes(ui, state);
}

/// Светлые или тёмные виджеты GTK — под тему читателя, а не системы.
///
/// С GTK 4.20 это `gtk-interface-color-scheme`. Прежний
/// `gtk-application-prefer-dark-theme` там устарел и обратно не работает:
/// включённый, он делает виджеты тёмными, а выключенный не возвращает
/// светлые (4.20.4, рантайм GNOME 49, — шапка, вкладки и настройки
/// оставались тёмными на светлой бумаге, и текст образца белым по сепии).
/// Свойство ищем по имени: окно обещает GTK 4.10, где его ещё нет.
fn set_color_scheme(settings: &gtk::Settings, dark: bool) {
    const SCHEME: &str = "gtk-interface-color-scheme";
    let value = settings
        .find_property(SCHEME)
        .and_then(|spec| glib::EnumClass::with_type(spec.value_type()))
        .and_then(|class| class.to_value_by_nick(if dark { "dark" } else { "light" }));
    match value {
        Some(value) => settings.set_property_from_value(SCHEME, &value),
        None => settings.set_gtk_application_prefer_dark_theme(dark),
    }
}

/// Высокий контраст, о котором просит система (#44): пока читатель сам
/// не выбрал, следуем ей. Linux говорит через портал оформления
/// (`org.freedesktop.appearance`, ключ `contrast`, 1 — «выше обычного»):
/// его ведут и GNOME, и KDE, и в песочнице flatpak он тот же. Ответа не
/// ждём — окно показывается сразу, контраст догоняет; ждать значило бы
/// зависеть от того, проснулся ли портал. Windows — режим высокой
/// контрастности; о его смене система говорит окну сообщением, до которого
/// GTK не пускает, поэтому переспрашиваем, когда окно снова в фокусе.
fn follow_system_contrast(ui: &Ui, state: &Rc<RefCell<State>>) {
    #[cfg(windows)]
    {
        hear_contrast(ui, state, windows_high_contrast());
        let window = ui.window.clone();
        let ui = ui.clone();
        let state = Rc::downgrade(state);
        window.connect_is_active_notify(move |window| {
            if let (true, Some(state)) = (window.is_active(), state.upgrade()) {
                hear_contrast(&ui, &state, windows_high_contrast());
            }
        });
    }
    #[cfg(not(windows))]
    {
        let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
            return;
        };
        let heard: Rc<dyn Fn(bool)> = {
            let ui = ui.clone();
            let state = Rc::downgrade(state);
            Rc::new(move |high| {
                if let Some(state) = state.upgrade() {
                    hear_contrast(&ui, &state, high);
                }
            })
        };
        let changed = heard.clone();
        let watch = bus.subscribe_to_signal(
            Some(PORTAL),
            Some(PORTAL_SETTINGS),
            Some("SettingChanged"),
            Some(PORTAL_PATH),
            Some(APPEARANCE),
            gio::DBusSignalFlags::NONE,
            move |signal| {
                let parameters = signal.parameters;
                if parameters.n_children() == 3
                    && parameters.child_value(1).str() == Some("contrast")
                    && let Some(high) = contrast_from(&parameters.child_value(2))
                {
                    changed(high);
                }
            },
        );
        state.borrow_mut().contrast_watch = Some(watch);
        read_contrast(&bus, "ReadOne", heard);
    }
}

#[cfg(not(windows))]
const PORTAL: &str = "org.freedesktop.portal.Desktop";
#[cfg(not(windows))]
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
#[cfg(not(windows))]
const PORTAL_SETTINGS: &str = "org.freedesktop.portal.Settings";
#[cfg(not(windows))]
const APPEARANCE: &str = "org.freedesktop.appearance";

/// Спросить портал о контрасте. `ReadOne` — с версии 2 интерфейса; портал
/// старше знает только `Read`, им и переспрашиваем. Ключа нет и там —
/// система молчит, остаётся обычный.
#[cfg(not(windows))]
fn read_contrast(bus: &gio::DBusConnection, method: &'static str, heard: Rc<dyn Fn(bool)>) {
    let again = bus.clone();
    bus.call(
        Some(PORTAL),
        PORTAL_PATH,
        PORTAL_SETTINGS,
        method,
        Some(&(APPEARANCE, "contrast").to_variant()),
        glib::VariantTy::new("(v)").ok(),
        gio::DBusCallFlags::NONE,
        5000,
        gio::Cancellable::NONE,
        move |reply| match reply {
            Ok(reply) => {
                if let Some(high) = contrast_from(&reply.child_value(0)) {
                    heard(high);
                }
            }
            Err(_) if method == "ReadOne" => read_contrast(&again, "Read", heard),
            Err(_) => {}
        },
    );
}

/// Значение ключа `contrast`: `u`, 1 — высокий. Приходит в варианте,
/// у старого `Read` — в варианте внутри варианта.
#[cfg(not(windows))]
fn contrast_from(value: &glib::Variant) -> Option<bool> {
    let mut value = value.clone();
    while value.is_type(glib::VariantTy::VARIANT)
        && let Some(inner) = value.as_variant()
    {
        value = inner;
    }
    value.get::<u32>().map(|contrast| contrast == 1)
}

/// Режим высокой контрастности Windows (`SPI_GETHIGHCONTRAST`).
#[cfg(windows)]
fn windows_high_contrast() -> bool {
    use std::ffi::c_void;

    #[repr(C)]
    struct HighContrast {
        size: u32,
        flags: u32,
        scheme: *mut u16,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, data: *mut c_void, ini: u32) -> i32;
    }

    const SPI_GETHIGHCONTRAST: u32 = 0x0042;
    const HCF_HIGHCONTRASTON: u32 = 0x0001;
    let mut answer = HighContrast {
        size: std::mem::size_of::<HighContrast>() as u32,
        flags: 0,
        scheme: std::ptr::null_mut(),
    };
    // Безопасно: структура той раскладки, что ждёт Windows, и её размер
    // назван в ней самой; строку схемы система не выделяет, а показывает
    // на свою.
    let done = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            answer.size,
            (&raw mut answer).cast(),
            0,
        )
    };
    done != 0 && answer.flags & HCF_HIGHCONTRASTON != 0
}

/// Система сказала, просит ли она высокий контраст. Читатель, выбравший
/// сам, этого не заметит.
/// Свои цвета (#67) живут в файле, который читатель правит своим редактором:
/// сохранил — окно перекрашивается, без перезапуска. Смотрим папку, а не файл:
/// редакторы сохраняют заменой (новый файл и переименование), и слежка
/// за самим файлом теряла бы его после первого сохранения. Событий на одно
/// сохранение несколько — перечитываем один раз, после короткой паузы.
fn watch_own_colors(ui: &Ui, state: &Rc<RefCell<State>>) {
    let Some(path) = brevier::store::own_colors_path() else {
        return;
    };
    let Some(dir) = path.parent() else {
        return;
    };
    let _ = std::fs::create_dir_all(dir);
    let Ok(monitor) = gio::File::for_path(dir)
        .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
    else {
        return;
    };
    let pending = Rc::new(Cell::new(false));
    let ui = ui.clone();
    let weak = Rc::downgrade(state);
    monitor.connect_changed(move |_, file, other, _| {
        let ours = |file: Option<&gio::File>| {
            file.and_then(|file| file.basename())
                .is_some_and(|name| name == std::ffi::OsStr::new(palette::OWN_FILE))
        };
        if !ours(Some(file)) && !ours(other) || pending.replace(true) {
            return;
        }
        let ui = ui.clone();
        let weak = weak.clone();
        let pending = pending.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            pending.set(false);
            if let Some(state) = weak.upgrade() {
                reload_own_colors(&ui, &state);
            }
        });
    });
    state.borrow_mut().colors_watch = Some(monitor);
}

fn reload_own_colors(ui: &Ui, state: &Rc<RefCell<State>>) {
    brevier::store::load_own_colors();
    apply_theme(ui, state);
    let shown = state.borrow().colors_shown.clone();
    if let Some(shown) = shown {
        shown();
    }
}

fn hear_contrast(ui: &Ui, state: &Rc<RefCell<State>>, high: bool) {
    let Ok(mut borrowed) = state.try_borrow_mut() else {
        return;
    };
    let was = borrowed.theme();
    borrowed.system_contrast = high;
    let changed = borrowed.theme() != was;
    drop(borrowed);
    if changed {
        apply_theme(ui, state);
    }
}

/// Цвет линейки цитаты: приглушённая краска вполсилы. Линейка отмечает
/// чужую речь, а не спорит с ней, поэтому берёт не цвет текста и не цвет
/// линеек таблицы, а середину между ними.
/// Краска страницы. Нужна холсту формулы: он рисует исходник сам,
/// в обход тегов буфера, и цвет ему надо дать явно.
fn ink_color(theme: Theme) -> gtk::gdk::RGBA {
    colors(theme)
        .ink
        .parse::<gtk::gdk::RGBA>()
        .unwrap_or_else(|_| gtk::gdk::RGBA::new(0.1, 0.1, 0.1, 1.0))
}

fn rule_color(theme: Theme) -> gtk::gdk::RGBA {
    let mut color = colors(theme)
        .dim
        .parse::<gtk::gdk::RGBA>()
        .unwrap_or_else(|_| gtk::gdk::RGBA::new(0.6, 0.6, 0.6, 1.0));
    color.set_alpha(0.5);
    color
}

/// Цвета страницы одной таблицей.
///
/// Красим и текст, и то, что вокруг него: колонка узкая, поля по бокам широкие,
/// и если их красит тема окна, страница получается из трёх полос разного тона.
/// Оглавлению отличаться можно — оно рядом со страницей, а не на ней.
fn page_css(theme: Theme) -> String {
    let colors = colors(theme);
    let (paper, ink, shelf) = (colors.paper, colors.ink, colors.shelf);
    let (dim, rule) = (colors.dim, colors.rule);
    let (chosen, touched) = (colors.chosen, colors.touched);
    let note_rule = colors.note_rule;
    // Предупреждение под своей строкой User-Agent — цветом чисел кода:
    // тёплый, в каждой теме с проверенным контрастом.
    let caution = colors.number;

    format!(
        // Шапка и окно — в тот же тёплый ряд, что и бумага. Иначе слоновая
        // кость соседствует с холодно-белой панелью GTK, и окно выглядит
        // склеенным из двух разных.
        //
        // Значок окна в шапке (его просит раскладка кнопок `icon:…`, так
        // у flatpak под GNOME) тема ставила вплотную к краю окна: кнопки
        // окна она сдвигает к краю на −6 px, а отступ возвращает только
        // первой кнопке — значок же не кнопка. Возвращаем и ему.
        "window, headerbar {{ background-color: {shelf}; }}\n\
         headerbar windowcontrols.start > image.icon:first-child {{ margin-left: 6px; }}\n\
         headerbar windowcontrols.end > image.icon:last-child {{ margin-right: 6px; }}\n\
         .page, .page text {{ background-color: {paper}; color: {ink}; }}\n\
         .shelf, .shelf > viewport, .shelf list, .shelf row {{ background-color: {shelf}; }}\n\
         .shelf separator {{ background-color: {rule}; }}\n\
         .shelf-title {{ color: {dim}; font-weight: 500; }}\n\
         .shelf row:hover {{ background-color: {touched}; }}\n\
         .shelf row:selected {{ background-color: {chosen}; }}\n\
         .shelf row:selected, .shelf row:selected label {{ color: {ink}; }}\n\
         .shot {{ border: 1px dashed {dim}; border-radius: 6px; padding: 20px 14px; \
                  color: {dim}; margin: 6px 0; }}\n\
         popover.hints > contents {{ background-color: {shelf}; padding: 4px 0; }}\n\
         .hints, .hints row {{ background-color: {shelf}; }}\n\
         .hints row:hover {{ background-color: {touched}; }}\n\
         .hints row:selected {{ background-color: {chosen}; }}\n\
         .hints row:selected label {{ color: {ink}; }}\n\
         .hint-address {{ color: {dim}; font-size: 0.85em; }}\n\
         .caption {{ color: {dim}; font-size: 0.85em; margin-bottom: 6px; }}\n\
         .caption.caution {{ color: {caution}; }}\n\
         .formula {{ padding: 0 2px; min-height: 0; min-width: 0; color: {dim}; }}\n\
         .table {{ margin: 10px 0 14px 0; }}\n\
         .table separator {{ background-color: {rule}; min-height: 1px; }}\n\
         .th {{ font-weight: 500; }}\n\
         .margin-note {{ background-color: {shelf}; border-left: 3px solid {note_rule}; \
                         border-radius: 0 6px 6px 0; padding: 6px 10px; }}\n\
         .margin-note.active {{ background-color: {chosen}; }}\n\
         .margin-note.editing {{ background-color: {paper}; \
                                 box-shadow: inset 0 0 0 1px {note_rule}; }}\n\
         .margin-note-said {{ color: {ink}; }}\n\
         .margin-note-field, .margin-note-field text {{ background-color: transparent; \
                                                        color: {ink}; }}\n\
         .margin-note-menu {{ min-height: 0; min-width: 0; padding: 0 2px; opacity: 0.55; }}\n\
         .margin-note-menu:hover {{ opacity: 1; }}\n\
         .margin-note-picture {{ border-radius: 3px; }}\n"
    )
}

/// Подложка ссылки под отметкой клавиатуры: цвет ссылки на пятую часть.
fn focus_color(theme: Theme) -> gtk::gdk::RGBA {
    let mut color = gtk::gdk::RGBA::parse(colors(theme).link).unwrap_or(gtk::gdk::RGBA::BLUE);
    color.set_alpha(0.22);
    color
}

fn recolor(buffer: &gtk::TextBuffer, theme: Theme) {
    let table = buffer.tag_table();
    if let Some(tag) = table.lookup("focus") {
        tag.set_property("background-rgba", focus_color(theme));
    }
    let colors = colors(theme);
    let paint = |name: &str, property: &str, value: &str| {
        if let Some(tag) = table.lookup(name) {
            tag.set_property(property, value);
        }
    };

    paint("link", "foreground", colors.link);
    paint("dim", "foreground", colors.dim);
    paint("code", "background", colors.panel);
    paint("codeblock", "paragraph-background", colors.panel);
    paint("pad", "paragraph-background", colors.panel);
    paint("kw", "foreground", colors.keyword);
    paint("lit", "foreground", colors.literal);
    paint("num", "foreground", colors.number);
    paint("com", "foreground", colors.comment);
    paint("highlight", "background", colors.note);
    if let Some(tag) = table.lookup("noted") {
        tag.set_property("underline-rgba", rgba(colors.note_rule));
    }
}

/// Цвет `#rrggbb` для свойств GTK, которые хотят `RGBA`, а не строку.
fn rgba(hex: &str) -> gtk::gdk::RGBA {
    gtk::gdk::RGBA::parse(hex).unwrap_or(gtk::gdk::RGBA::BLACK)
}

thread_local! {
    static ZOOM: Cell<f32> = const { Cell::new(1.0) };
    static TYPE: Cell<Type> = const { Cell::new(Type::USUAL) };
    /// Первое окно процесса — то, которое отвечает за сессию.
    static OWNS_SESSION: Cell<bool> = const { Cell::new(true) };
}

/// Общая ступень масштаба окна, ограниченная лестницей.
fn current_zoom(state: &State) -> usize {
    state.zoom.min(ZOOM_STEPS.len() - 1)
}

/// Приготовить вкладку к отрисовке: общая ступень, теги под неё, колонка
/// под меру. Всё, что зависит от масштаба, ставится здесь — иначе кегли,
/// картинки и сетка таблицы разъедутся между собой.
fn dress(state: &Rc<RefCell<State>>, view: &gtk::TextView) {
    let (scale, theme, typography) = {
        let borrowed = state.borrow();
        set_scale(&borrowed);
        (zoom() as f32, borrowed.theme(), borrowed.typography)
    };
    tags(&view.buffer(), theme, scale, &typography);
    fit_column(view);
}

/// Множитель всей модели: ступень масштаба поверх кегля читателя (#4).
fn page_scale(state: &State) -> f32 {
    ZOOM_STEPS[current_zoom(state)] * state.typography.scale()
}

/// Выставить окружающие масштаб и набор (`zoom`, `typeset`) под окно.
fn set_scale(state: &State) {
    set_zoom(page_scale(state));
    TYPE.with(|cell| cell.set(state.typography));
}

/// Сменить общую ступень масштаба: `step` — насколько сдвинуться по лестнице,
/// ноль возвращает к «как задумано».
fn zoom_by(ui: &Ui, state: &Rc<RefCell<State>>, step: i32) {
    let Some(index) = ui.notebook.current_page().map(|page| page as usize) else {
        return;
    };
    let was = current_zoom(&state.borrow());
    let now = if step == 0 {
        ZOOM_NORMAL
    } else {
        (was as i32 + step).clamp(0, ZOOM_STEPS.len() as i32 - 1) as usize
    };
    if now == was {
        return;
    }
    // Выше того, что помещается на экран, не поднимаемся. Колонка держит
    // меру жёстко, окно растёт вслед за ней, и на узком экране следующая
    // ступень уехала бы за край — вместе с текстом. Обещать меру и не дать
    // её увидеть хуже, чем не увеличить.
    let typography = state.borrow().typography;
    if now > was && !fits_on_screen(ui, ZOOM_STEPS[now] * typography.scale(), &typography) {
        // Мера в кеглях: строка покороче освобождает место следующей ступени.
        notice(
            ui,
            tr(
                "That step would not fit on this screen; a shorter line length in Settings makes room",
            ),
        );
        return;
    }
    state.borrow_mut().zoom = now;
    redraw(ui, state, index);
}

/// Поместится ли колонка такой ступени на экран, где стоит окно.
fn fits_on_screen(ui: &Ui, scale: f32, typography: &Type) -> bool {
    let monitor = ui.window.surface().and_then(|surface| {
        gtk::gdk::Display::default().and_then(|display| display.monitor_at_surface(&surface))
    });
    let Some(monitor) = monitor else {
        // Про экран ничего не известно — не мешаем читателю.
        return true;
    };
    let column = (f64::from(TEXT_SIZE * (typography.measure + 2.0)) * f64::from(scale) * dpi()
        / 72.0)
        .round();
    column as i32 <= monitor.geometry().width()
}

/// Перерисовать открытую страницу на новой ступени.
///
/// Текст в буфере от масштаба не зависит — от него зависят кегли, поля,
/// ширина картинок и сетка таблицы, — поэтому после перерисовки смещения
/// те же самые. На этом и держится возврат: место чтения и выделение
/// запоминаются смещениями, а не пикселями, которые как раз уехали.
fn redraw(ui: &Ui, state: &Rc<RefCell<State>>, index: usize) {
    let (id, view, document) = {
        let borrowed = state.borrow();
        let Some(tab) = borrowed.tabs.get(index) else {
            return;
        };
        (tab.id, tab.view.clone(), tab.document.clone())
    };
    // Вкладка настроек и ещё не грузившаяся: рисовать нечего. У настроек
    // своё содержимое, не статья, и масштаб к нему не применяется; неоткрытой
    // подсовывать начальную страницу нельзя — она не пустая, а неоткрытая.
    if state
        .borrow()
        .tabs
        .get(index)
        .is_some_and(|tab| tab.settings || tab.pending)
    {
        return;
    }
    // Пустая вкладка: на ней начальная страница, и у неё свой тракт.
    let Some(document) = document else {
        show_intro(ui, state, id, &view);
        return;
    };

    let buffer = view.buffer();
    let selection = buffer
        .selection_bounds()
        .map(|(from, to)| (from.offset(), to.offset()));
    let place = top_of(&view);

    dress(state, &view);
    let page = render(&view, &document, None);
    {
        let mut borrowed = state.borrow_mut();
        let seen = current_zoom(&borrowed);
        let typography = borrowed.typography;
        let paper = rgb(colors(borrowed.theme()).paper);
        if let Some(tab) = borrowed.find(id) {
            tab.links = page.links;
            tab.focus = None;
            tab.marks = page.marks;
            tab.leads = page.leads;
            tab.anchors = page.anchors;
            tab.shots = page.shots.clone();
            tab.tables = page.tables;
            tab.zoom_seen = seen;
            tab.type_seen = typography;
            tab.density_seen = density(ui);
            tab.paper_seen = paper;
        }
    }
    // Подложки заметок ушли вместе с текстом, поле — под новую меру.
    place_notes(state, id);
    lay_notes(state, id, None);
    sync(ui, state, None);

    // Картинки декодируются под меру, а мера уехала: заглушки ставим заново
    // и заново же оживляем — иначе на увеличении осталось бы мыло.
    let eager = state.borrow().images;
    for shot in &page.shots {
        place_shot(ui, state, id, shot, None);
        if eager || matches!(shot.source, Source::Formula(_)) {
            load_shot(ui, state, id, shot);
        }
    }
    for cell in &page.cells {
        follow_cell_links(ui, state, id, cell);
    }

    if let Some((from, to)) = selection {
        let (from, to) = (buffer.iter_at_offset(from), buffer.iter_at_offset(to));
        buffer.select_range(&from, &to);
    }
    settle(&view, place, 0.0);
}

/// Догнать общий масштаб на вкладке, которую только что показали. Если
/// читатель сменил ступень, пока эта вкладка была в фоне, перерисовать её
/// под новую. Место чтения держится смещением в буфере — от масштаба оно
/// не зависит, поэтому `redraw` вернёт читателя туда же. Так же догоняется
/// и плотность экрана, когда окно переехало на другой.
fn rezoom_current(ui: &Ui, state: &Rc<RefCell<State>>) {
    let Some(index) = ui.notebook.current_page().map(|page| page as usize) else {
        return;
    };
    let stale = {
        let borrowed = state.borrow();
        borrowed.tabs.get(index).is_some_and(|tab| {
            !tab.pending
                && tab.document.is_some()
                && (tab.zoom_seen != current_zoom(&borrowed)
                    || tab.type_seen != borrowed.typography
                    || tab.density_seen != density(ui)
                    || tab.paper_seen != rgb(colors(borrowed.theme()).paper))
        })
    };
    if stale {
        redraw(ui, state, index);
    }
}

/// Смещение строки у верхнего края окна: ею читатель и мерит, где он
/// в тексте.
fn top_of(view: &gtk::TextView) -> i32 {
    view.iter_at_location(0, view.visible_rect().y())
        .map(|iter| iter.offset())
        .unwrap_or_default()
}

/// Масштаб страницы, в котором рисуем прямо сейчас.
///
/// Окружающий, как и `dpi()`, и по той же причине: это свойство рисования,
/// а не аргумент. Протаскивать его через два десятка функций до разбора svg
/// значило бы переписать их все ради одного числа. Ставится перед
/// отрисовкой страницы и перед загрузкой её картинок — то есть там, где
/// известно, какой вкладке рисуем.
fn zoom() -> f64 {
    f64::from(ZOOM.with(Cell::get))
}

fn set_zoom(scale: f32) {
    ZOOM.with(|cell| cell.set(scale));
}

/// Набор читателя, под который рисуем, — окружающий по той же причине,
/// что и `zoom()`: мера и интерлиньяж нужны глубоко внутри, где вкладки
/// уже не видно.
fn typeset() -> Type {
    TYPE.with(Cell::get)
}

/// Стек потока, в котором работает ядро.
const CORE_STACK: usize = 8 * 1024 * 1024;

/// Работа ядра — вне главного потока и в потоке со своим стеком.
///
/// Пул GLib даёт потоку стек системы: на Linux восемь мегабайт, на Windows
/// меньше. Разбор страницы рекурсивен, и даже на пределе вложенности
/// (`nesting::MAX_DEPTH`) мегабайта хватает лишь вдвое, — поэтому стек
/// задаём сами, одинаковый везде. Поток пула ждёт свой, паника доходит
/// до ожидающего, как и у `spawn_blocking`.
fn off_main<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> gio::JoinHandle<T> {
    gio::spawn_blocking(move || {
        let worker = std::thread::Builder::new()
            .stack_size(CORE_STACK)
            .spawn(work)
            .expect("a thread for the core");
        match worker.join() {
            Ok(value) => value,
            Err(panic) => std::panic::resume_unwind(panic),
        }
    })
}

/// Мера в пикселях. В GTK кегль задаётся пунктами, а ширина виджета
/// пикселями; без пересчёта по разрешению в строке оказывалось бы разное
/// число знаков на разных экранах.
///
/// Масштаб входит и сюда: мера задана в кеглях, поэтому колонка растёт
/// вместе с кеглем и строка остаётся той же длины в знаках.
fn measure_px() -> i32 {
    (f64::from(TEXT_SIZE * typeset().measure) * zoom() * dpi() / 72.0).round() as i32
}

/// Колонка статьи: текст в меру и поле по бокам в кегль текста, как на
/// телефоне. В широком окне поля не видно — колонка стоит посередине;
/// нужно оно узкому: без него текст упирался в рамку окна. Поле — отступ
/// самого виджета, а не текста в нём: внутри колонки, где картинки, таблицы
/// и линейки цитат меряются мерой, ничего не сдвигается.
fn fit_column(view: &gtk::TextView) {
    let gutter = text_px().round() as i32;
    view.set_width_request(measure_px());
    view.set_right_margin(0);
    article::widen(view, 0);
    view.set_margin_start(gutter);
    view.set_margin_end(gutter);
}

/// Сколько окна занимает колонка вместе с полями.
fn column_px() -> i32 {
    measure_px() + 2 * text_px().round() as i32
}

/// Кегль текста в пикселях: поле колонки и разбор svg — MathJax печатает
/// формулы в `ex`, и они обязаны быть ростом с текст — на любой ступени.
fn text_px() -> f32 {
    (f64::from(TEXT_SIZE) * zoom() * dpi() / 72.0) as f32
}

/// Сколько пикселей экрана на точку окна. Целое: дробный масштаб GTK
/// округляет вверх, и картинка, разобранная с запасом, на экран ложится
/// уменьшенной, а не растянутой.
fn density(ui: &Ui) -> i32 {
    ui.window.scale_factor().max(1)
}

fn dpi() -> f64 {
    let dpi = gtk::Settings::for_display(&gtk::gdk::Display::default().unwrap()).gtk_xft_dpi();
    // Настройка хранится в 1024-х долях точки; 0 или -1 значит «не задано».
    if dpi > 0 {
        f64::from(dpi) / 1024.0
    } else {
        96.0
    }
}

/// Отдать адрес чужому браузеру. Отвечает, нашлось ли кому. Без внешних
/// крейтов: это GIO и две команды, а каждая зависимость в проекте про
/// безопасность стоит дороже трёх строк.
///
/// Не `xdg-open` первым делом, и это поймано на живой системе: когда
/// Brevier назначен браузером по умолчанию, `xdg-open` показывает на нас,
/// и «открыть в браузере» превращается в ещё одну вкладку Brevier — ровно
/// там, где читателю нужен настоящий браузер. Поэтому спрашиваем у системы
/// список обработчиков `https` и берём первый, который не мы; порядок
/// задаёт сама система, и первым в нём идёт её выбор по умолчанию.
///
/// `xdg-open` остаётся запасным путём. На macOS списка приложений GIO
/// не ведёт, и `open` там единственный путь; то же кольцо там возможно,
/// и это известный предел, а не недосмотр.
///
/// На Windows запасной путь — оболочка (`ShellExecuteW`), а не `cmd /C
/// start`: `cmd` читает `&` в адресе как конец команды, и ссылка со страницы
/// стала бы командой.
fn open_in_system_browser(target: &str) -> bool {
    // В песочнице наружу ведёт только портал, и спрашивать там некого:
    // список приложений — это список приложений самой песочницы, а его
    // хостовых браузеров в нём нет вовсе. Выбор делает хост, а сходить
    // к нему умеет сам GTK.
    if sandboxed() {
        gtk::UriLauncher::new(target).launch(None::<&gtk::Window>, gio::Cancellable::NONE, |_| {});
        return true;
    }

    if let Some(browser) = other_browser()
        && browser
            .launch_uris(&[target], None::<&gio::AppLaunchContext>)
            .is_ok()
    {
        return true;
    }

    #[cfg(windows)]
    {
        shell_open(target)
    }
    #[cfg(not(windows))]
    {
        let program = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        std::process::Command::new(program)
            .arg(target)
            .spawn()
            .is_ok()
    }
}

/// Отдать адрес оболочке Windows — так, как это делает там любая программа:
/// откроется браузер по умолчанию. GLib на этом месте
/// (`launch_default_for_uri`) на живой Windows отвечала отказом.
///
/// Оболочка не только открывает, но и запускает: `.exe`, `.bat`, `.lnk`
/// или чужой протокол из ссылки стали бы программой. Поэтому ей уходят
/// только адреса сайтов и файлы тех видов, что Brevier читает и показывает
/// сам.
#[cfg(windows)]
fn shell_open(target: &str) -> bool {
    use std::ffi::c_void;

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            window: *mut c_void,
            verb: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }

    const KINDS: &[&str] = &[
        ".md",
        ".markdown",
        ".rss",
        ".atom",
        ".xml",
        ".json",
        ".png",
        ".jpg",
        ".jpeg",
        ".gif",
        ".webp",
        ".svg",
        ".avif",
    ];
    let lower = target.to_ascii_lowercase();
    let web = lower.starts_with("http://") || lower.starts_with("https://");
    if !web && !KINDS.iter().any(|kind| lower.ends_with(kind)) {
        return false;
    }

    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, file) = (wide("open"), wide(target));
    // Безопасно: обе строки живут до конца вызова и кончаются нулём, прочие
    // указатели пустые, как разрешает документация. 1 — SW_SHOWNORMAL;
    // успех — ответ больше 32, так у ShellExecute заведено.
    let code = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    };
    code > 32
}

/// Живём ли мы в песочнице flatpak.
///
/// Признак её собственный и надёжный: внутри `/.flatpak-info` есть всегда,
/// снаружи не бывает. Обычную сборку это не задевает ни одной проверкой
/// сверх одной.
fn sandboxed() -> bool {
    std::path::Path::new("/.flatpak-info").exists()
}

/// Первый зарегистрированный обработчик ссылок, который не мы. Себя узнаём
/// и по ярлыку, и по бинарнику: на Windows ярлыков нет, там приложение —
/// это его exe.
fn other_browser() -> Option<gio::AppInfo> {
    let ours = format!("{APP_ID}.desktop");
    let us = |app: &gio::AppInfo| {
        app.id().is_some_and(|id| id.as_str() == ours)
            || app
                .executable()
                .file_stem()
                .is_some_and(|stem| stem.eq_ignore_ascii_case("brevier-ui"))
    };
    gio::AppInfo::all_for_type("x-scheme-handler/https")
        .into_iter()
        .find(|app| app.supports_uris() && !us(app))
}

/// Куда окно выкладывает то, что везёт в себе: гарнитуры и иконку.
///
/// Кэш, потому что это производное от бинарника: удалили — разложится
/// заново при следующем запуске.
fn unpacked() -> std::path::PathBuf {
    glib::user_cache_dir().join("brevier")
}

/// Иконка программы — в комплекте, как и гарнитуры.
const LOGO: &[u8] = include_bytes!("../../assets/brevier.svg");

/// Показать окну его иконку, ничего не устанавливая в систему.
///
/// Иконку окно берёт не из файла, а из темы значков — по имени, и имя это
/// идентификатор программы. Поэтому свою кладём в тему: выкладываем в кэш
/// (`icons/hicolor/scalable/apps/io.github.gurov.brevier.svg`) и добавляем этот
/// каталог в поиск темы. Приём тот же, что и с гарнитурами, и причина та же:
/// своё добро приложение раскладывает у себя, а не в системных каталогах.
///
/// Цена записана честно: на Wayland иконку окна выбирает не программа,
/// а композитор — по ярлыку `.desktop` и идентификатору приложения, — и без
/// установки ярлыка там останется заглушка. На X11 работает и без установки.
fn use_bundled_icon() {
    let theme = unpacked().join("icons");
    let apps = theme.join("hicolor").join("scalable").join("apps");
    let file = apps.join(format!("{APP_ID}.svg"));

    // Имя ставим всегда, даже если разложить не удалось: на машине,
    // где иконка установлена по-человечески (ярлык плюс тема значков),
    // она найдётся и без нашего кэша.
    gtk::Window::set_default_icon_name(APP_ID);

    // Перезаписываем только при расхождении: иконку меняют раз в год,
    // а запусков много.
    let same = std::fs::read(&file).is_ok_and(|bytes| bytes == LOGO);
    if !same && (std::fs::create_dir_all(&apps).is_err() || std::fs::write(&file, LOGO).is_err()) {
        return;
    }
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::IconTheme::for_display(&display).add_search_path(&theme);
    }
}

/// Гарнитуры из комплекта — в обход системной установки.
///
/// GTK берёт шрифты у fontconfig, а тот знает только про установленные.
/// Класть свои в системные каталоги приложение не вправе, поэтому
/// выкладываем их в свой кэш и подсовываем fontconfig собственный конфиг,
/// который включает системный и добавляет нашу папку. Всё остаётся
/// внутри кэша приложения.
///
/// На macOS механизм другой (`CTFontManagerRegisterFontsForURL`) — это
/// отдельная работа при упаковке.
#[cfg(not(windows))]
fn use_bundled_fonts() {
    let Some(fonts) = unpack_fonts() else {
        return;
    };
    let config = unpacked().join("fonts.conf");
    let text = format!(
        "<?xml version=\"1.0\"?>\n\
         <!DOCTYPE fontconfig SYSTEM \"fonts.dtd\">\n\
         <fontconfig>\n\
         \x20 <include ignore_missing=\"yes\">/etc/fonts/fonts.conf</include>\n\
         \x20 <dir>{}</dir>\n\
         </fontconfig>\n",
        fonts.display()
    );
    if std::fs::write(&config, text).is_err() {
        return;
    }

    // Безопасно: это самое начало `main`, потоков ещё нет, и fontconfig
    // читает переменную позже — при первой отрисовке текста.
    unsafe {
        std::env::set_var("FONTCONFIG_FILE", &config);
    }
}

/// То же на Windows. GTK там рисует текст через DirectWrite, и fontconfig
/// в этом не участвует; шрифты отдаём самой карте шрифтов Pango — той,
/// что достаётся каждому виджету. Поэтому и зовётся после подъёма GTK.
///
/// Установщик ставит наши шрифты в систему для читателя, и тогда отдавать
/// нечего: карта их уже знает. Не знает (zip, `cargo install`, чужой
/// установщик) — отдаём одной коллекцией, а не семью файлами: каждый
/// `add_font_file` стоит Pango двух перестроек карты (`ttc`).
#[cfg(windows)]
fn use_bundled_fonts() {
    use pango::prelude::FontMapExt;

    let Some(map) = gtk::Label::new(None).pango_context().font_map() else {
        return;
    };
    timing::mark("fonts: the font map is ready");
    match missing_bundled_face(&map) {
        None => {
            timing::mark("fonts: ours are installed, nothing to register");
            return;
        }
        Some(missing) if timing::on() => {
            timing::mark(&format!("fonts: not installed, {missing}"));
        }
        Some(_) => {}
    }
    let Some(file) = unpack_collection() else {
        return;
    };
    if let Err(error) = map.add_font_file(&file) {
        eprintln!("brevier-ui: the bundled fonts: {error}");
    }
    timing::mark("fonts: the bundled collection is registered");
}

/// Какого из наших начертаний (в лад с `FONTS`) карта шрифтов не знает;
/// `None` — знает все. Свой Noto Sans читателя тоже годится, если в нём
/// есть все шесть.
#[cfg(windows)]
fn missing_bundled_face(map: &pango::FontMap) -> Option<String> {
    use pango::prelude::{FontFaceExt, FontFamilyExt, FontMapExt};
    use pango::{Style, Weight};

    let wanted: [(&str, Weight, Style); 7] = [
        ("Noto Sans", Weight::Light, Style::Normal),
        ("Noto Sans", Weight::Normal, Style::Normal),
        ("Noto Sans", Weight::Normal, Style::Italic),
        ("Noto Sans", Weight::Medium, Style::Normal),
        ("Noto Sans", Weight::Bold, Style::Normal),
        ("Noto Sans", Weight::Bold, Style::Italic),
        (MONO_FAMILY, Weight::Normal, Style::Normal),
    ];
    for (name, weight, style) in wanted {
        let Some(family) = map.family(name) else {
            return Some(format!("no family {name}"));
        };
        let found = family.list_faces().iter().any(|face| {
            let description = face.describe();
            !face.is_synthesized() && description.weight() == weight && description.style() == style
        });
        if !found {
            let faces: Vec<String> = family
                .list_faces()
                .iter()
                .map(|face| face.describe().to_string())
                .collect();
            return Some(format!(
                "{name} has no {weight:?} {style:?}; it has {faces:?}"
            ));
        }
    }
    None
}

/// Выложить коллекцию наших шрифтов в кэш; отвечает её путём. Отдельные
/// файлы, что клали прежние версии, убираем.
#[cfg(windows)]
fn unpack_collection() -> Option<std::path::PathBuf> {
    let fonts = unpacked().join("fonts");
    std::fs::create_dir_all(&fonts).ok()?;
    for (name, _) in FONTS {
        let _ = std::fs::remove_file(fonts.join(name));
    }
    let bytes = ttc::collection(&FONTS.map(|(_, bytes)| bytes))?;
    let path = fonts.join("brevier.ttc");
    let stale = std::fs::metadata(&path).map(|meta| meta.len() as usize != bytes.len());
    if stale.unwrap_or(true) {
        std::fs::write(&path, bytes).ok()?;
    }
    Some(path)
}

/// Выложить гарнитуры в кэш: шрифт подключается файлом, а не байтами.
/// Отвечает папкой, когда все файлы на месте.
#[cfg(not(windows))]
fn unpack_fonts() -> Option<std::path::PathBuf> {
    let fonts = unpacked().join("fonts");
    std::fs::create_dir_all(&fonts).ok()?;
    for (name, bytes) in FONTS {
        let path = fonts.join(name);
        let stale = std::fs::metadata(&path).map(|meta| meta.len() as usize != bytes.len());
        if stale.unwrap_or(true) {
            std::fs::write(&path, bytes).ok()?;
        }
    }
    Some(fonts)
}

/// Гарнитуры, которые окно везёт в себе: Noto Sans и Noto Sans Mono (OFL).
const FONTS: [(&str, &[u8]); 7] = [
    (
        "NotoSans-Light.ttf",
        include_bytes!("../../assets/fonts/NotoSans-Light.ttf"),
    ),
    (
        "NotoSans-Regular.ttf",
        include_bytes!("../../assets/fonts/NotoSans-Regular.ttf"),
    ),
    (
        "NotoSans-Italic.ttf",
        include_bytes!("../../assets/fonts/NotoSans-Italic.ttf"),
    ),
    (
        "NotoSans-Medium.ttf",
        include_bytes!("../../assets/fonts/NotoSans-Medium.ttf"),
    ),
    (
        "NotoSans-Bold.ttf",
        include_bytes!("../../assets/fonts/NotoSans-Bold.ttf"),
    ),
    (
        "NotoSans-BoldItalic.ttf",
        include_bytes!("../../assets/fonts/NotoSans-BoldItalic.ttf"),
    ),
    (
        "NotoSansMono-Regular.ttf",
        include_bytes!("../../assets/fonts/NotoSansMono-Regular.ttf"),
    ),
];

/// Ссылка под точкой окна, если она там есть.
/// Перейти по ссылке статьи — по клику или с клавиатуры. Ссылка внутрь
/// этой же страницы — не загрузка, а прыжок по буферу: место заголовка
/// мы знаем точно. `aside` — новой вкладкой (Ctrl, средняя кнопка).
fn follow_link(
    ui: &Ui,
    state: &Rc<RefCell<State>>,
    id: u64,
    view: &gtk::TextView,
    target: &str,
    aside: bool,
) {
    let from = {
        let mut borrowed = state.borrow_mut();
        let Some(tab) = borrowed.find(id) else { return };
        let from = tab.history.current().cloned();
        let here = from.as_ref().map(Address::display);
        if !aside
            && let Some(fragment) = page::fragment_of(target, here.as_deref())
            && jump(view, &tab.anchors, &fragment)
        {
            return;
        }
        from
    };
    let Ok(address) = address::parse(target) else {
        return;
    };
    if !address::may_follow(from.as_ref(), &address) {
        notice(ui, "A page from the web can't open files on your computer");
        return;
    }
    if aside {
        new_tab(ui, state, Some(address));
    } else {
        open(ui, state, id, address, true);
    }
}

/// Отметить следующую ссылку статьи (`forward`) или предыдущую (#34).
/// Отметка на экране — шаг от неё; ушла с экрана — с того, что видно
/// сейчас. Отвечает, нашлась ли ссылка: за последней Tab уходит дальше
/// по окну.
fn move_link_focus(
    state: &Rc<RefCell<State>>,
    id: u64,
    view: &gtk::TextView,
    forward: bool,
) -> bool {
    // Под заимствованием только копия: прокрутка ниже зовёт обработчики,
    // которые сами берут состояние.
    let (links, focus) = {
        let mut borrowed = state.borrow_mut();
        let Some(tab) = borrowed.find(id) else {
            return false;
        };
        let links: Vec<(usize, usize)> = tab
            .links
            .iter()
            .map(|link| (link.start, link.end))
            .collect();
        (links, tab.focus.filter(|at| *at < tab.links.len()))
    };

    let buffer = view.buffer();
    let iter = |offset: usize| buffer.iter_at_offset(offset as i32);
    // Видно ли — по месту строки на экране, а не по смещениям: смещение
    // у края окна GTK отдаёт, только когда точка над текстом.
    let seen = view.visible_rect();
    let (top, bottom) = (seen.y(), seen.y() + seen.height());
    let line = |offset: usize| {
        let place = view.iter_location(&iter(offset));
        (place.y(), place.y() + place.height())
    };
    let on_screen = |(start, _): (usize, usize)| {
        let (above, below) = line(start);
        below > top && above < bottom
    };
    let next = match (focus.filter(|at| on_screen(links[*at])), forward) {
        (Some(at), true) => Some(at + 1).filter(|next| *next < links.len()),
        (Some(at), false) => at.checked_sub(1),
        (None, true) => links.iter().position(|&(start, _)| line(start).1 > top),
        (None, false) => links.iter().rposition(|&(start, _)| line(start).0 < bottom),
    };
    if let Some(tab) = state.borrow_mut().find(id) {
        tab.focus = next;
    }

    if let Some((start, end)) = focus.map(|at| links[at]) {
        buffer.remove_tag_by_name("focus", &iter(start), &iter(end));
    }
    let Some((start, end)) = next.map(|at| links[at]) else {
        return false;
    };
    buffer.apply_tag_by_name("focus", &iter(start), &iter(end));
    // Каретку — на ссылку: курсор не виден, но экранный чтец идёт за ней.
    buffer.place_cursor(&iter(start));
    // Докручиваем, только если ссылка видна не целиком.
    let (above, _) = line(start);
    let (_, below) = line(end.saturating_sub(1).max(start));
    if above < top || below > bottom {
        scroll_to(view, start as i32, 0.3);
    }
    true
}

/// Снять отметку со ссылки. Отвечает, была ли она.
fn drop_link_focus(state: &Rc<RefCell<State>>, id: u64, view: &gtk::TextView) -> bool {
    let range = {
        let mut borrowed = state.borrow_mut();
        let Some(tab) = borrowed.find(id) else {
            return false;
        };
        let range = tab
            .focus
            .and_then(|at| tab.links.get(at))
            .map(|link| (link.start, link.end));
        tab.focus = None;
        range
    };
    let Some((start, end)) = range else {
        return false;
    };
    let buffer = view.buffer();
    buffer.remove_tag_by_name(
        "focus",
        &buffer.iter_at_offset(start as i32),
        &buffer.iter_at_offset(end as i32),
    );
    true
}

fn link_at<'a>(
    view: &gtk::TextView,
    links: &'a [page::Link],
    x: f64,
    y: f64,
) -> Option<&'a page::Link> {
    if !in_text(view, x) {
        return None;
    }
    let (bx, by) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
    let (iter, _) = view.iter_at_position(bx, by)?;
    let offset = iter.offset() as usize;
    links
        .iter()
        .find(|link| offset >= link.start && offset < link.end)
}

/// Стереть страницу вкладки.
///
/// Виджеты страницы (кнопки отказа, рамки картинок, таблицы) снимаем
/// до того, как стирать текст, пока буфер цел. Стёртый вместе с текстом
/// виджет под указателем меняет состояние наведения у самого `GtkTextView`,
/// а тот на `state-flags-changed` читает выделение полуудалённого буфера —
/// SIGSEGV в `gtk_text_buffer_get_selection_bounds` (GTK 4.20; поймано
/// 9 октября 2026 щелчком по кнопке «Open your copy», #9). Фокус с такого
/// виджета — на сам текст: клавиши прокрутки остаются у страницы.
fn wipe(view: &gtk::TextView) {
    if view.focus_child().is_some() {
        view.grab_focus();
    }
    // Поле заметок (#42) — тоже дети текста, и их теги — в его буфере.
    if let Some(margin) = article::margin_of(view) {
        margin.clear();
    }
    let buffer = view.buffer();
    let mut at = buffer.start_iter();
    while let Some((found, after)) =
        at.forward_search("\u{FFFC}", gtk::TextSearchFlags::empty(), None)
    {
        if let Some(anchor) = found.child_anchor() {
            for widget in anchor.widgets() {
                view.remove(&widget);
            }
        }
        at = after;
    }
    buffer.set_text("");
}

/// Страница-сообщение: заголовок, объяснение и кнопки под ним — одной строкой.
fn show_message(view: &gtk::TextView, headline: &str, detail: &str, buttons: &[gtk::Button]) {
    let buffer = view.buffer();
    wipe(view);
    let mut end = buffer.end_iter();
    buffer.insert_with_tags_by_name(&mut end, headline, &["h2"]);
    if !detail.is_empty() {
        buffer.insert(&mut end, "\n\n");
        buffer.insert(&mut end, detail);
    }
    if buttons.is_empty() {
        return;
    }
    buffer.insert(&mut end, "\n\n");
    let anchor = buffer.create_child_anchor(&mut end);
    let row = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .halign(gtk::Align::Start)
        .build();
    for button in buttons {
        row.append(button);
    }
    view.add_child_at_anchor(&row, &anchor);
}

fn message_button(label: &str) -> gtk::Button {
    gtk::Button::builder().label(label).build()
}

/// Кнопка, а не только Ctrl+O: на странице, где ничего не показалось,
/// читателю нужен выход, а не память о сочетании клавиш. Что предлагать
/// её, решает ядро (`Failure::offer_browser`): при любом отказе, кроме
/// адреса, который не разобрался, — там отдавать браузеру нечего.
fn browser_button(target: &str) -> gtk::Button {
    let button = message_button(tr("Open in your browser"));
    let target = target.to_owned();
    button.connect_clicked(move |_| {
        open_in_system_browser(&target);
    });
    button
}

/// Начальная страница. Рисуется тем же трактом, что и статья: текст в ядре,
/// разметка markdown, рендерер общий. Историю и адресную строку не трогает —
/// это не открытая страница, а пустая вкладка, которой есть что сказать.
/// Недавнее в ней берётся из журнала на каждый показ.
fn show_intro(ui: &Ui, state: &Rc<RefCell<State>>, id: u64, view: &gtk::TextView) {
    let markdown = brevier::intro::page(&state.borrow().store, false);
    let document = Document {
        address: Address::Web(String::new()),
        title: brevier::intro::TITLE.to_owned(),
        markdown,
        kind: brevier::Kind::Article,
        served: false,
        site: Vec::new(),
        feeds: Vec::new(),
        lang: Some(brevier::intro::lang().to_owned()),
        next: None,
        archived: None,
    };
    dress(state, view);
    let page = render(view, &document, None);
    let mut borrowed = state.borrow_mut();
    let seen = current_zoom(&borrowed);
    let typography = borrowed.typography;
    let paper = rgb(colors(borrowed.theme()).paper);
    if let Some(tab) = borrowed.find(id) {
        tab.links = page.links;
        tab.focus = None;
        tab.marks = page.marks;
        tab.leads = page.leads;
        tab.anchors = page.anchors;
        tab.tables = page.tables;
        tab.zoom_seen = seen;
        tab.type_seen = typography;
        tab.density_seen = density(ui);
        tab.paper_seen = paper;
    }
    drop(borrowed);
    sync(ui, state, None);
}
/// Завести тег или переписать ему свойства.
///
/// Дважды тег в таблицу буфера не заводят, а масштаб страницы меняет ровно
/// те же свойства, что ставит первая отрисовка. Значит список должен быть
/// один: `tags` вызывается и на сборке вкладки, и на смене ступени.
/// Приоритет при этом остаётся от первого захода — на нём держатся
/// подпись оповещения поверх курсива цитаты и подсветка поиска поверх
/// цвета ссылки.
fn style(buffer: &gtk::TextBuffer, name: &str, properties: &[(&str, &dyn glib::value::ToValue)]) {
    if let Some(tag) = buffer.tag_table().lookup(name) {
        for (property, value) in properties {
            tag.set_property_from_value(property, &value.to_value());
        }
    } else {
        buffer.create_tag(Some(name), properties);
    }
}

/// Теги — вся типографика статьи. Кегли и интерлиньяж те же, что были
/// в прошлом интерфейсе: они живут в ядре и от тулкита не зависят.
///
/// Масштаб умножает модель целиком — кегль, воздух между строками, шкалу
/// заголовков, отступы списка и цитаты, поля блока кода. Умножить один
/// кегль значило бы развалить их между собой.
fn tags(buffer: &gtk::TextBuffer, theme: Theme, scale: f32, typography: &Type) {
    let scale = f64::from(scale);
    let px = |value: f64| (value * scale).round() as i32;
    let extra = px(f64::from((typography.leading - 1.0) * TEXT_SIZE));
    let body = f64::from(TEXT_SIZE) * scale;
    let family = typography.face.family();
    // Выключка (#6) — только абзацу прозы: у заголовка строки короткие,
    // у кода и строки стиха пробелы значимы. Пункт списка и сноска тоже
    // остаются с рваным краем: у строки с висячим отступом Pango растягивает
    // текст до края, не считая дефиса переноса, и дефис уходит за меру;
    // заодно не растягивается пробел после маркера. Последнюю строку абзаца
    // Pango не растягивает.
    let justification = if typography.justify {
        gtk::Justification::Fill
    } else {
        gtk::Justification::Left
    };

    // Под абзацем — межстрочный воздух и сверх него воздух абзаца,
    // который выбрал читатель (#59); у книжного набора его нет вовсе —
    // абзац, продолжающий прозу, начинается красной строкой (`continued`).
    style(
        buffer,
        "body",
        &[
            ("family", &family),
            ("size-points", &body),
            ("pixels-inside-wrap", &extra),
            (
                "pixels-below-lines",
                &(extra + px(f64::from(typography.paragraph_gap()))),
            ),
            ("justification", &justification),
        ],
    );
    // Отступ первой строки — у Pango это и есть `indent` абзаца; у прозы
    // другого отступа нет, спорить не с кем.
    style(
        buffer,
        "continued",
        &[("indent", &px(f64::from(typography.first_line_indent())))],
    );
    // Строфа (#21): каждая строка стиха — свой абзац буфера, и воздух между
    // ними тот же, что между строками прозы внутри абзаца. Длинная строка,
    // не влезшая в меру, переносится с висячим отступом — так перенос
    // не спутать с новой строкой стиха. Строфы разводит пустая строка,
    // её ставит модель страницы.
    style(
        buffer,
        "verse",
        &[
            ("family", &family),
            ("size-points", &body),
            ("pixels-inside-wrap", &extra),
            ("pixels-below-lines", &extra),
            ("indent", &px(-f64::from(HANG))),
        ],
    );

    for (index, ratio) in HEADINGS.iter().enumerate() {
        let name = format!("h{}", index + 1);
        style(
            buffer,
            &name,
            &[
                ("family", &family),
                ("size-points", &(body * f64::from(*ratio))),
                ("weight", &HEADING_WEIGHTS[index]),
                // Воздух сверху, а не снизу: заголовок принадлежит тому,
                // что под ним.
                ("pixels-above-lines", &(extra * 3)),
                ("pixels-below-lines", &extra),
            ],
        );
    }

    style(buffer, "em", &[("style", &pango::Style::Italic)]);
    style(buffer, "strong", &[("weight", &BOLD)]);
    let colors = colors(theme);

    // Код в строке отличается не только гарнитурой: подложка отделяет его
    // от текста там, где моноширинного мало — в одном-двух знаках.
    style(
        buffer,
        "code",
        &[
            ("family", &MONO_FAMILY),
            ("size-points", &(body * f64::from(CODE_SIZE))),
            ("background", &colors.panel),
        ],
    );
    // Блок кода — панель: подложка во всю меру, поля по краям, строки плотнее,
    // чем в тексте. `paragraph-background` красит строку целиком, поэтому
    // панель получается без единого виджета.
    style(
        buffer,
        "codeblock",
        &[
            ("family", &MONO_FAMILY),
            ("size-points", &(body * f64::from(CODE_SIZE))),
            // Блок стоит в той же мере, что и текст: левый край кода
            // ровно под первой буквой абзаца. Поле слева было бы видно
            // дважды — подложка красится от него же, и панель отъезжала
            // вправо от колонки.
            ("left-margin", &px(0.0)),
            // Отрицательный отступ у Pango — это отступ продолжению:
            // первая строка стоит у края, перенос длинной строки кода
            // уходит правее, и его видно. Строку кода не перенести нельзя —
            // колонок в буфере нет.
            ("indent", &px(-f64::from(HANG))),
            ("pixels-below-lines", &px(f64::from(CODE_GAP))),
            ("paragraph-background", &colors.panel),
        ],
    );
    // Пустая строка с той же подложкой — это поля панели сверху и снизу.
    // Пустую строку GTK сам не красит: фон ей и пустым строкам кода
    // дорисовывает виджет статьи по этому же тегу (`article.rs`, #28).
    style(
        buffer,
        "pad",
        &[
            ("size-points", &(body * f64::from(PAD_SIZE))),
            ("paragraph-background", &colors.panel),
            ("pixels-above-lines", &extra),
            ("pixels-below-lines", &extra),
        ],
    );

    style(buffer, "kw", &[("foreground", &colors.keyword)]);
    style(buffer, "lit", &[("foreground", &colors.literal)]);
    style(buffer, "num", &[("foreground", &colors.number)]);
    style(
        buffer,
        "com",
        &[
            ("foreground", &colors.comment),
            ("style", &pango::Style::Italic),
        ],
    );
    // Поле слева пошире обычного: в нём стоит линейка, которую рисует
    // виджет статьи. Уровень вложенности — свой отступ и своя линейка:
    // на треде обсуждения ответ на ответ иначе неотличим от новой реплики.
    for level in 1..=page::QUOTE_LEVELS {
        style(
            buffer,
            &format!("quote{level}"),
            &[
                ("style", &pango::Style::Italic),
                ("left-margin", &px(f64::from(INDENT) * f64::from(level))),
            ],
        );
    }

    // Список: маркер выступает влево, перенос строки встаёт под текст,
    // а не под маркер. Уровни вложенности — свой отступ каждому. Текст
    // после маркера начинается табуляцией на краю отступа (#13): Pango
    // меряет её от поля абзаца, и первое слово встаёт ровно над переносами.
    // Отступ — по ширине маркера: у номера свой, пошире.
    for level in 1..=page::LIST_LEVELS {
        for width in 0..=3 {
            let hang = px(f64::from(outline::hang(width)));
            let mut tabs = pango::TabArray::new(1, true);
            tabs.set_tab(0, pango::TabAlign::Left, hang);
            style(
                buffer,
                &page::Style::List(level, width).name(),
                &[
                    ("left-margin", &px(f64::from(INDENT) * f64::from(level))),
                    ("indent", &-hang),
                    ("tabs", &tabs),
                    ("justification", &gtk::Justification::Left),
                    // Пункты стоят плотнее абзацев: список — одна мысль,
                    // разбитая на части, а не несколько абзацев подряд.
                    ("pixels-below-lines", &(extra / 2)),
                ],
            );
        }
    }
    // Блок кода внутри цитаты или пункта (#13): только поле — то, под которым
    // стоит их текст (у пункта — правее маркера). Теги самих цитаты и пункта
    // принесли бы курсив и воздух. Заводятся после `codeblock`, чтобы их
    // поле перебило его нулевое; линейку цитаты на этих строках рисует виджет
    // статьи по тегу `rule`, у которого свойств нет вовсе.
    for level in 1..=page::QUOTE_LEVELS {
        style(
            buffer,
            &format!("inset{level}"),
            &[("left-margin", &px(f64::from(INDENT) * f64::from(level)))],
        );
        style(buffer, &format!("rule{level}"), &[]);
    }
    for level in 1..=page::LIST_LEVELS {
        for width in 0..=3 {
            style(
                buffer,
                &page::Style::ItemInset(level, width).name(),
                &[(
                    "left-margin",
                    &px(f64::from(INDENT) * f64::from(level) + f64::from(outline::hang(width))),
                )],
            );
        }
    }
    let (link, dim) = (colors.link, colors.dim);
    style(
        buffer,
        "link",
        &[
            ("underline", &pango::Underline::Single),
            ("foreground", &link),
        ],
    );
    style(buffer, "dim", &[("foreground", &dim)]);
    // Подпись оповещения: заводится после цитаты, чтобы её курсив перебить —
    // у наложенного позже тега приоритет выше.
    style(
        buffer,
        "alert",
        &[
            ("weight", &700),
            ("style", &pango::Style::Normal),
            ("size-points", &(body * f64::from(ALERT_SIZE))),
            (
                "letter-spacing",
                &px(f64::from(pango::SCALE) * f64::from(ALERT_TRACKING)),
            ),
        ],
    );

    // Метка сноски в тексте — верхним индексом: мельче и выше строки.
    // Не юникодными «¹²³», потому что номер бывает трёхзначным, а набор
    // таких знаков в гарнитурах кончается на девятке.
    style(
        buffer,
        "noteref",
        &[
            ("size-points", &(body * f64::from(NOTEREF_SIZE))),
            (
                "rise",
                &px(f64::from(pango::SCALE) * f64::from(NOTEREF_RISE)),
            ),
        ],
    );
    // Индексы — как метка сноски: мельче и выше, нижний — мельче и ниже.
    style(
        buffer,
        "sup",
        &[
            ("size-points", &(body * f64::from(NOTEREF_SIZE))),
            (
                "rise",
                &px(f64::from(pango::SCALE) * f64::from(NOTEREF_RISE)),
            ),
        ],
    );
    style(
        buffer,
        "sub",
        &[
            ("size-points", &(body * f64::from(NOTEREF_SIZE))),
            ("rise", &px(-f64::from(pango::SCALE) * f64::from(SUB_DROP))),
        ],
    );
    // Сама сноска под статьёй: мельче текста, с висячим отступом, как пункт
    // списка, — она и есть пункт списка.
    style(
        buffer,
        "note",
        &[
            ("size-points", &(body * f64::from(NOTE_SIZE))),
            ("left-margin", &px(f64::from(NOTE_INDENT))),
            ("indent", &px(-f64::from(NOTE_HANG))),
            ("justification", &gtk::Justification::Left),
            ("pixels-below-lines", &(extra / 2)),
        ],
    );

    // Заметки читателя (#39): подложка отмеченного и черта под тем, к чему
    // приписаны слова. До отметки клавиатуры и подсветки поиска: те важнее
    // в ту минуту, когда они есть, и ложатся поверх. Имя — не «note»: так
    // зовётся сноска (выше), и до 29 октября 2026 подложка была с ней одним
    // тегом — отмеченное с начала абзаца брало отступ и кегль сноски,
    // а сноски — зелёную подложку.
    style(buffer, "highlight", &[("background", &colors.note)]);
    style(
        buffer,
        "noted",
        &[
            ("underline", &pango::Underline::Single),
            ("underline-rgba", &rgba(colors.note_rule)),
        ],
    );

    // Ссылка под отметкой клавиатуры (#34): бледная подложка цвета ссылки —
    // видна, но текст не перекрикивает. До подсветки поиска: найденное
    // важнее, его и показываем поверх.
    style(buffer, "focus", &[("background-rgba", &focus_color(theme))]);

    // Подсветка поиска. Заводится последней: у тегов, наложенных позже,
    // приоритет выше, и жёлтое ложится поверх цвета ссылки.
    style(
        buffer,
        "found",
        &[("background", &FOUND), ("foreground", &FOUND_INK)],
    );
    style(
        buffer,
        "here",
        &[("background", &FOUND_HERE), ("foreground", &FOUND_INK)],
    );
}

/// Что остаётся у окна после отрисовки статьи. Ссылки, оглавление и якоря
/// приходят из модели ядра как есть; картинки и ячейки таблиц — виджеты,
/// которые окно поставило само.
struct Drawn {
    /// Текст страницы — для прогресса чтения: отпечаток и длина (#19).
    text: String,
    links: Vec<page::Link>,
    marks: Vec<page::Mark>,
    leads: Vec<page::Mark>,
    anchors: Vec<(String, usize)>,
    shots: Vec<Shot>,
    cells: Vec<gtk::Label>,
    tables: Vec<TableCells>,
}

/// Разложить статью по буферу.
///
/// Раскладывает ядро (`page::Page`), окно только переводит её в свои
/// средства: имя стиля — это имя тега, знак объекта — якорь виджета или
/// холст формулы. Оба занимают в буфере ровно один символ, как знак объекта
/// в модели, поэтому смещения модели остаются смещениями буфера. `target` —
/// якорь, уже приведённый (`page::anchor_in`).
fn render(view: &gtk::TextView, document: &Document, target: Option<&str>) -> Drawn {
    let page = page::Page::guarded(document);

    let buffer = view.buffer();
    wipe(view);

    let mut shots = Vec::new();
    let mut cells = Vec::new();
    let mut tables = Vec::new();
    let mut end = buffer.end_iter();
    let mut rest = page.text.as_str();
    let mut at = 0;
    for placed in &page.blocks {
        let (before, after) = split_chars(rest, placed.at - at);
        buffer.insert(&mut end, before);
        match &placed.block {
            // Холст, а не виджет: сотня виджетов в строках текста рвала
            // прокрутку (см. шапку `formula.rs`).
            Block::Image {
                source,
                alt,
                inline: true,
            } => {
                let canvas = Formula::new();
                let at = end.offset();
                buffer.insert_paintable(&mut end, &canvas);
                shots.push(Shot::new(source, alt, true, Slot::Canvas(canvas, at)));
            }
            Block::Image {
                source,
                alt,
                inline: false,
            } => {
                let frame = frame_at(view, &mut end);
                shots.push(Shot::new(source, alt, false, Slot::Frame(frame)));
            }
            Block::Table(table) => {
                let frame = frame_at(view, &mut end);
                frame.add_css_class("table");
                let mut own = Vec::new();
                frame.append(&grid(table, &mut own));
                tables.push(TableCells {
                    at: placed.at as i32,
                    text: table.text(),
                    cells: own.clone(),
                    // Тот же порядок, в каком `grid` ставит ячейки.
                    markup: table
                        .rows
                        .iter()
                        .flat_map(|row| row.cells.iter().map(markup_of))
                        .collect(),
                });
                cells.extend(own);
            }
        }
        rest = after.strip_prefix(page::OBJECT).unwrap_or(after);
        at = placed.at + 1;
    }
    buffer.insert(&mut end, rest);

    // Теги — по участкам модели. Приоритет тегов GTK задан порядком их
    // заведения, а не наложения, поэтому накладывать можно в любом порядке.
    let table = buffer.tag_table();
    let mut known: HashMap<page::Style, Option<gtk::TextTag>> = HashMap::new();
    for run in &page.runs {
        let from = buffer.iter_at_offset(run.start as i32);
        let to = buffer.iter_at_offset(run.end as i32);
        for style in &run.styles {
            let tag = known
                .entry(*style)
                .or_insert_with(|| table.lookup(&style.name()));
            if let Some(tag) = tag {
                buffer.apply_tag(tag, &from, &to);
            }
        }
    }

    // Новая статья начинается сначала — или с того места, на которое указывала
    // решётка в адресе. Через `idle`, потому что в момент вставки текста
    // у виджета ещё нет раскладки и прокручивать ему некуда.
    buffer.place_cursor(&buffer.start_iter());
    let offset = target
        .and_then(|want| page.anchors.iter().find(|(name, _)| name == want))
        .map(|(_, offset)| *offset as i32);
    let view = view.clone();
    glib::idle_add_local_once(move || match offset {
        Some(offset) => settle(&view, offset, ANCHOR_ALIGN),
        None => scroll_to(&view, 0, 0.0),
    });
    Drawn {
        text: page.text,
        links: page.links,
        marks: page.contents,
        leads: page.leads,
        anchors: page.anchors,
        shots,
        cells,
        tables,
    }
}

/// Разрезать строку после `count` символов: смещения модели в символах,
/// а срез у `str` — в байтах.
fn split_chars(text: &str, count: usize) -> (&str, &str) {
    let byte = text
        .char_indices()
        .nth(count)
        .map_or(text.len(), |(byte, _)| byte);
    text.split_at(byte)
}

/// Место под виджет в тексте — якорь с рамкой в меру.
///
/// Своя строка у картинки и таблицы уже есть: переводы строк вокруг знака
/// объекта ставит модель.
fn frame_at(view: &gtk::TextView, end: &mut gtk::TextIter) -> gtk::Box {
    let place = view.buffer().create_child_anchor(end);
    let frame = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .width_request(measure_px())
        .build();
    view.add_child_at_anchor(&frame, &place);
    frame
}

/// Таблица — сетка виджетов на якоре.
///
/// Текстом её не набрать: в буфере нет колонок, и раньше строки
/// склеивались палками в моноширинном — читать это нельзя. Текст таблицы
/// поэтому лежит в виджетах, а не в буфере, и поиск по странице и
/// копирование заходят в них сами (#10): `find` ищет и по ячейкам,
/// а `copy-clipboard` кладёт на место знака таблицы её текст.
fn grid(table: &page::Table, cells: &mut Vec<gtk::Label>) -> gtk::Grid {
    let columns = table
        .rows
        .iter()
        .map(|row| row.cells.len())
        .max()
        .unwrap_or(1);

    let grid = gtk::Grid::builder()
        .column_spacing(20)
        .row_spacing(7)
        .hexpand(true)
        .build();
    let mut line = 0;
    for row in &table.rows {
        for (column, content) in row.cells.iter().enumerate() {
            let cell = gtk::Label::builder()
                .wrap(true)
                .wrap_mode(pango::WrapMode::WordChar)
                .max_width_chars(30)
                .valign(gtk::Align::Start)
                .selectable(true)
                .can_focus(false)
                .build();
            cell.set_markup(&markup_of(content));
            // Выравнивание берём из самой таблицы: колонка чисел, объявленная
            // правой, должна стоять справа.
            let align = match table.alignments.get(column) {
                Some(page::Align::Right) => 1.0,
                Some(page::Align::Center) => 0.5,
                _ => 0.0,
            };
            cell.set_xalign(align);
            // Остаток меры отдаём последнему столбцу: обычно там текст,
            // а не число, и ему перенос дороже.
            cell.set_hexpand(column + 1 == columns);
            cell.add_css_class(if row.header { "th" } else { "td" });
            grid.attach(&cell, column as i32, line, 1, 1);
            cells.push(cell);
        }
        line += 1;
        if row.header {
            let rule = gtk::Separator::new(gtk::Orientation::Horizontal);
            grid.attach(&rule, 0, line, columns as i32, 1);
            line += 1;
        }
    }
    grid
}

/// Ячейка таблицы разметкой Pango: курсив, полужирный, код и ссылки.
///
/// `GtkLabel` понимает подмножество разметки и сам делает ссылки живыми —
/// иначе пришлось бы городить виджет на каждую ячейку. Участки модели плоские,
/// а разметка вложенная: стили участка идут от внешнего к внутреннему,
/// поэтому держим стопку открытых и закрываем только то, что кончилось, —
/// курсив вокруг ссылки остаётся одним `<i>`, а не рвётся на три.
fn markup_of(cell: &page::Cell) -> String {
    cell_markup(
        cell,
        &|href| format!("<a href=\"{}\">", glib::markup_escape_text(href)),
        "</a>",
        &|_| String::new(),
    )
}

/// Ячейка разметкой Pango: ссылку открывает `open_link(адрес)` и закрывает
/// `close_link`, а за ссылкой номер `n` в ячейке ставится `after_link(n)`
/// (бумага ставит туда номер сноски, `paper.rs`).
fn cell_markup(
    cell: &page::Cell,
    open_link: &dyn Fn(&str) -> String,
    close_link: &str,
    after_link: &dyn Fn(usize) -> String,
) -> String {
    // Ссылка опознаётся номером, а не адресом: две соседние ссылки
    // на одно место — всё равно две ссылки.
    let link_at = |offset: usize| {
        cell.links
            .iter()
            .position(|link| link.start <= offset && offset < link.end)
    };
    let mut out = String::new();
    let mut open: Vec<(page::Style, Option<usize>)> = Vec::new();
    // Где закрываем: номер за ссылкой — только там, где она кончилась,
    // а не там, где её разорвал курсив внутри.
    let at = Cell::new(0usize);
    let close = |out: &mut String, (style, link): &(page::Style, Option<usize>)| {
        out.push_str(match style {
            page::Style::Em => "</i>",
            page::Style::Strong => "</b>",
            page::Style::Code => "</tt>",
            page::Style::Link => close_link,
            _ => "",
        });
        if let (page::Style::Link, Some(index)) = (style, link)
            && at.get() >= cell.links[*index].end
        {
            out.push_str(&after_link(*index));
        }
    };
    for run in &cell.runs {
        at.set(run.start);
        let wanted: Vec<(page::Style, Option<usize>)> = run
            .styles
            .iter()
            .map(|style| {
                let link = (*style == page::Style::Link)
                    .then(|| link_at(run.start))
                    .flatten();
                (*style, link)
            })
            .collect();
        let common = open.iter().zip(&wanted).take_while(|(a, b)| a == b).count();
        while open.len() > common {
            let last = open.pop().unwrap();
            close(&mut out, &last);
        }
        for (style, link) in &wanted[common..] {
            match style {
                page::Style::Em => out.push_str("<i>"),
                page::Style::Strong => out.push_str("<b>"),
                page::Style::Code => out.push_str("<tt>"),
                page::Style::Link => {
                    let href = link.map_or("", |index| cell.links[index].target.as_str());
                    out.push_str(&open_link(href));
                }
                _ => {}
            }
            open.push((*style, *link));
        }
        let text: String = cell
            .text
            .chars()
            .skip(run.start)
            .take(run.end - run.start)
            .collect();
        out.push_str(&glib::markup_escape_text(&text));
    }
    at.set(usize::MAX);
    while let Some(last) = open.pop() {
        close(&mut out, &last);
    }
    out
}

/// Прокрутить к месту в буфере.
///
/// Через метку, а не через итератор: сразу после отрисовки раскладки ещё нет,
/// и `scroll_to_iter` промахивается — он меряет по тому, что успело
/// разложиться. Прокрутка к метке умеет дождаться раскладки. Метка одна
/// на буфер и переезжает с места на место: плодить их незачем.
fn scroll_to(view: &gtk::TextView, offset: i32, align: f64) {
    let buffer = view.buffer();
    let place = buffer.iter_at_offset(offset);
    let mark = match buffer.mark(JUMP) {
        Some(mark) => {
            buffer.move_mark(&mark, &place);
            mark
        }
        None => buffer.create_mark(Some(JUMP), &place, true),
    };
    view.scroll_to_mark(&mark, 0.0, true, 0.0, align);
    // Метку выравнивают и по горизонтали, а сбоку колонку не листают вовсе:
    // строка списка с отступом, поставленная к левому краю, срезала бы
    // начала строк всей колонки.
    if let Some(sideways) = view.hadjustment() {
        sideways.set_value(sideways.lower());
    }
}

/// Прокрутка, которая доводит дело до конца.
///
/// В тексте живут виджеты — картинки и таблицы, — и свой размер они получают
/// не сразу: раскладка буфера готова, а высота документа ещё растёт. Одного
/// прыжка поэтому мало, он оказывается выше цели. Повторяем несколько кадров,
/// пока высота не перестанет меняться.
fn settle(view: &gtk::TextView, offset: i32, align: f64) {
    scroll_to(view, offset, align);

    let left = Cell::new(SETTLE_FRAMES);
    let was = Cell::new(-1.0);
    let stable = Cell::new(0u8);
    view.add_tick_callback(move |view, _| {
        // Прыгаем каждый кадр, а не только когда высота изменилась: пока
        // раскладка неполная, `GtkTextView` честно уезжает к нижнему краю
        // документа, и одного удачного прыжка мало — нужен последний,
        // когда высота уже настоящая.
        scroll_to(view, offset, align);

        let height = view
            .vadjustment()
            .map(|bar| bar.upper())
            .unwrap_or_default();
        if (height - was.get()).abs() > 0.5 {
            was.set(height);
            stable.set(0);
        } else {
            stable.set(stable.get() + 1);
        }

        let left_now = left.get().saturating_sub(1);
        left.set(left_now);
        // Кончаем, когда высота устоялась несколько кадров подряд, — или
        // по исчерпании терпения: держать окно на поводке дольше нельзя,
        // читатель уже мог прокрутить страницу сам.
        if left_now == 0 || (height > 0.0 && stable.get() >= 5) {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

/// Прыгнуть к якорю — уже приведённому (`page::fragment_of`). `false`
/// значит «такого заголовка на странице нет» — тогда ссылка отрабатывает
/// как обычная.
fn jump(view: &gtk::TextView, anchors: &[(String, usize)], want: &str) -> bool {
    let Some((_, offset)) = anchors.iter().find(|(name, _)| name == want) else {
        return false;
    };
    settle(view, *offset as i32, ANCHOR_ALIGN);
    true
}

/// Показать оглавление и связать строки с местами в тексте.
/// Заполнить полку и сказать, что делает каждая её строка.
///
/// Групп пять: точки входа в документацию проекта, заметки читателя (#39),
/// оглавление открытой страницы, ленты сайта и его навигация. Проект стоит выше — ради него
/// режим репозитория и затевался, а оглавление длинное и увело бы эти
/// две-три строки под сгиб.
///
/// Группа проекта подписана всегда: её строки уводят со страницы, и знать
/// об этом читатель должен до нажатия. Оглавление подписывается только
/// под ней — в одиночку полка и так оглавление, и лишняя строка над ним
/// ничего не объясняет.
/// Полоска доли прочитанного у строки оглавления: где начинается раздел,
/// его доля и сама полоска (#19).
type ShareBar = (usize, Rc<Cell<f32>>, gtk::DrawingArea);

#[allow(clippy::too_many_arguments)]
fn fill_contents(
    list: &gtk::ListBox,
    marks: &[page::Mark],
    total: usize,
    theme: Theme,
    entries: &[Entry],
    here: Option<&Entry>,
    noted: &[Noted],
    feeds: &[Entry],
    site: &[Entry],
) -> (Vec<Row>, Vec<ShareBar>) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }

    let mut shelf: Vec<Row> = Vec::new();
    let project: Vec<&Entry> = entries.iter().chain(here).collect();

    if !project.is_empty() {
        list.append(&group(tr("In this repository")));
        shelf.push(Row::Header);
    }
    for entry in &project {
        let (row, label) = shelf_row(&entry.title, 0);
        // Куда уводит строка, читатель вправе знать до нажатия.
        label.set_tooltip_text(Some(&entry.address.display()));
        list.append(&row);
        shelf.push(Row::Open(entry.address.clone()));
    }
    // Заметки (#39) — выше оглавления: оно бывает длинным, и под ним они
    // терялись бы. Цитата — краской, приписанное — приглушённо под ней.
    if !noted.is_empty() {
        list.append(&group(tr("Your notes")));
        shelf.push(Row::Header);
    }
    for note in noted {
        let (row, label) = shelf_row(&note.quote, 0);
        label.set_margin_start(8);
        if note.place.is_none() {
            label.add_css_class("dim-label");
            label.set_tooltip_text(Some(tr("No longer on the page")));
        }
        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        column.set_hexpand(true);
        row.set_child(None::<&gtk::Widget>);
        column.append(&label);
        if !note.text.is_empty() {
            let text = gtk::Label::builder()
                .label(&note.text)
                .xalign(0.0)
                .wrap(true)
                .wrap_mode(pango::WrapMode::WordChar)
                .lines(3)
                .ellipsize(pango::EllipsizeMode::End)
                .margin_start(8)
                .margin_end(10)
                .margin_bottom(4)
                .build();
            text.add_css_class("dim-label");
            label.set_margin_bottom(0);
            column.append(&text);
        }
        // Слева — полоска цвета заметки: та же, что под текстом.
        let placed = note.place.is_some();
        let bar = gtk::DrawingArea::builder()
            .content_width(3)
            .margin_start(10)
            .margin_top(5)
            .margin_bottom(5)
            .build();
        bar.set_draw_func(move |_, cairo, width, height| {
            let colors = colors(theme);
            let [r, g, b] = rgb(if placed {
                colors.note_rule
            } else {
                colors.rule
            });
            cairo.set_source_rgb(
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
            );
            cairo.rectangle(0.0, 0.0, f64::from(width), f64::from(height));
            let _ = cairo.fill();
        });
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        line.append(&bar);
        line.append(&column);
        row.set_child(Some(&line));
        list.append(&row);
        shelf.push(Row::Note(note.id, note.place.map(|(from, _)| from)));
    }
    if (!project.is_empty() || !noted.is_empty()) && !marks.is_empty() {
        list.append(&group(tr("On this page")));
        shelf.push(Row::Header);
    }

    let mut bars: Vec<ShareBar> = Vec::new();
    for mark in marks {
        // У вехи справа — её место в тексте (#24): заголовка у неё нет,
        // и где она, иначе не понять.
        let place = (!mark.heading && total > 0).then(|| reading::place(mark.offset, total));
        let (row, label, area, share) = shelf_row_with_share(
            &mark.title,
            i32::from(mark.level.saturating_sub(1)) * 12,
            place.as_deref(),
            theme,
        );
        if !mark.heading {
            // Веха — не структура автора, а наша выжимка. Пусть это видно.
            label.add_css_class("dim-label");
        }
        list.append(&row);
        // Точное попадание: смещение в буфере, а не доля высоты.
        shelf.push(Row::Jump(mark.offset as i32));
        bars.push((mark.offset, share, area));
    }

    // Ленты сайта — между оглавлением и меню. Подписаны всегда: строка уводит
    // со страницы. Выше меню, потому что меню бывает в полсотни строк,
    // а лента — одна-две, и под ним её бы не нашли.
    if !feeds.is_empty() {
        list.append(&group(feed_group(feeds.len())));
        shelf.push(Row::Header);
    }
    for entry in feeds {
        let (row, label) = shelf_row(&entry.title, 0);
        label.set_tooltip_text(Some(&entry.address.display()));
        list.append(&row);
        shelf.push(Row::Open(entry.address.clone()));
    }

    // Навигация сайта идёт последней и всегда подписана: её строки уводят
    // со страницы, и знать об этом читатель должен до нажатия. Ниже
    // оглавления потому, что оглавление — про то, что читают сейчас,
    // а меню — про то, куда пойти потом.
    if !site.is_empty() {
        list.append(&group(tr("On this site")));
        shelf.push(Row::Header);
    }
    for entry in site {
        let (row, label) = shelf_row(&entry.title, 0);
        label.add_css_class("dim-label");
        label.set_tooltip_text(Some(&entry.address.display()));
        list.append(&row);
        shelf.push(Row::Open(entry.address.clone()));
    }

    (shelf, bars)
}

/// Подпись группы лент: так она и сказана в роадмапе — «This site has a feed».
fn feed_group(count: usize) -> &'static str {
    if count == 1 {
        tr("This site has a feed")
    } else {
        tr("This site has feeds")
    }
}

/// Навигация сайта строками полки.
///
/// Адрес разбираем нашим же разбором: ссылка на github из меню должна
/// открыться режимом репозитория, а не сырой страницей хостинга, — ровно
/// как ссылка из текста.
fn site_rows(site: &[brevier::Link]) -> Vec<Entry> {
    site.iter()
        .filter_map(|link| {
            address::parse(&link.address).ok().map(|address| Entry {
                title: link.title.clone(),
                address,
            })
        })
        .collect()
}

/// Строка «а что ещё лежит рядом» — дверь к файлам каталога.
///
/// Без неё листинг доступен только тому, кто сам напечатает адрес каталога,
/// а знать раскладку чужого репозитория читатель не обязан: именно этим
/// хостинг и помогает — списком файлов над README. Стоит строка в группе
/// проекта, потому что уводит со страницы, и ничего не стоит, пока
/// на неё не нажали: запрос к API уходит по нажатию.
///
/// На самом листинге строки нет: шаг наверх у него в тексте, а показывать
/// ссылку на себя же незачем.
fn directory_row(address: &Address) -> Option<Entry> {
    brevier::repo::directory_of(address).map(|address| Entry {
        title: tr("Files in this directory").to_owned(),
        address,
    })
}

/// Строка полки: подпись, за которой стоит работа.
///
/// Многоточие ставим только тому, что не влезло в три строки. Считать
/// знаки, как раньше, значит рубить заголовок там, где место ещё было:
/// полка теперь шире или уже по воле читателя, и сколько знаков в неё
/// войдёт, знает Pango, а не мы. Ограничение по знакам остаётся крайним
/// (`TOC_CHARS`) — на случай «заголовка» в целый абзац.
fn shelf_row(title: &str, indent: i32) -> (gtk::ListBoxRow, gtk::Label) {
    let label = gtk::Label::builder()
        .label(clip(title, TOC_CHARS))
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .ellipsize(pango::EllipsizeMode::End)
        .lines(TOC_LINES)
        .margin_top(4)
        .margin_bottom(4)
        .margin_start(10 + indent)
        .margin_end(10)
        .build();
    let row = gtk::ListBoxRow::builder().child(&label).build();
    // Строка куда-то ведёт, и курсор обязан это показать — как на ссылке.
    row.set_cursor_from_name(Some("pointer"));
    (row, label)
}

/// Строка оглавления с полоской справа: доля прочитанного в её разделе
/// (#19). Тонкая и молчит, пока раздел не начат: полка — для того, что на
/// странице, а не отчёт о чтении. У вехи перед полоской — её место, «40%»
/// (#24), как номер страницы в оглавлении книги: приглушённо, на линии первой
/// строки, цифрами одной ширины, чтобы столбец стоял ровно.
fn shelf_row_with_share(
    title: &str,
    indent: i32,
    place: Option<&str>,
    theme: Theme,
) -> (gtk::ListBoxRow, gtk::Label, gtk::DrawingArea, Rc<Cell<f32>>) {
    let (row, label) = shelf_row(title, indent);
    label.set_hexpand(true);
    let place = place.map(|place| {
        let numbers = pango::AttrList::new();
        numbers.insert(pango::AttrFontFeatures::new("tnum 1"));
        let label = gtk::Label::builder()
            .label(place)
            .xalign(1.0)
            .valign(gtk::Align::Start)
            .margin_top(4)
            .margin_end(6)
            .attributes(&numbers)
            .build();
        label.add_css_class("dim-label");
        label
    });
    let share = Rc::new(Cell::new(0.0_f32));
    let area = gtk::DrawingArea::builder()
        .content_width(3)
        .margin_end(4)
        .margin_top(6)
        .margin_bottom(6)
        .build();
    {
        let share = share.clone();
        area.set_draw_func(move |_, cairo, width, height| {
            let part = f64::from(share.get().clamp(0.0, 1.0));
            if part <= 0.0 {
                return;
            }
            let colors = colors(theme);
            let paint = |hex: &str, alpha: f64| {
                let [r, g, b] = rgb(hex);
                cairo.set_source_rgba(
                    f64::from(r) / 255.0,
                    f64::from(g) / 255.0,
                    f64::from(b) / 255.0,
                    alpha,
                );
            };
            let (w, h) = (f64::from(width), f64::from(height));
            paint(colors.rule, 1.0);
            cairo.rectangle(0.0, 0.0, w, h);
            let _ = cairo.fill();
            paint(colors.dim, 0.85);
            cairo.rectangle(0.0, 0.0, w, h * part);
            let _ = cairo.fill();
        });
    }
    // Строка — ряд: подпись и полоска; сама строка уже собрана `shelf_row`.
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.set_child(None::<&gtk::Widget>);
    line.append(&label);
    if let Some(place) = &place {
        line.append(place);
    }
    line.append(&area);
    row.set_child(Some(&line));
    (row, label, area, share)
}

/// Подпись над группой полки. Не строка: нажимать её не на что.
fn group(title: &str) -> gtk::ListBoxRow {
    let label = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .margin_top(10)
        .margin_bottom(2)
        .margin_start(10)
        .margin_end(10)
        .build();
    label.add_css_class("caption");
    label.add_css_class("dim-label");
    gtk::ListBoxRow::builder()
        .child(&label)
        .activatable(false)
        .selectable(false)
        .build()
}

/// Найти точки входа в документацию проекта — фоном.
///
/// Дюжина проб на CDN стоит около полусекунды, и платить их открытием
/// страницы незачем: статья уже на экране, полка дополнится, когда ответ
/// придёт. Ищем на проект, а не на файл: переход между файлами одного
/// репозитория пробы не повторяет.
fn seek_entries(ui: &Ui, state: &Rc<RefCell<State>>, id: u64, address: &Address) {
    let Address::Repo(repo) = address else {
        // Ушли из репозитория — проекту на полке делать нечего.
        let mut borrowed = state.borrow_mut();
        if let Some(tab) = borrowed.find(id) {
            tab.entries.clear();
            tab.entries_for = None;
        }
        return;
    };

    {
        let mut borrowed = state.borrow_mut();
        let Some(tab) = borrowed.find(id) else { return };
        if tab
            .entries_for
            .as_ref()
            .is_some_and(|known| same_project(known, repo))
        {
            return;
        }
        tab.entries.clear();
        tab.entries_for = Some(repo.clone());
    }

    let ui = ui.clone();
    let state = state.clone();
    let asked = repo.clone();
    glib::spawn_future_local(async move {
        let repo = asked.clone();
        let Ok(found) =
            off_main(move || brevier::repo::documentation(&repo, UserAgent::Honest)).await
        else {
            return;
        };

        let mut borrowed = state.borrow_mut();
        let Some(tab) = borrowed.find(id) else { return };
        // Пока искали, читатель мог уйти в другой проект или в веб.
        if !tab
            .entries_for
            .as_ref()
            .is_some_and(|now| same_project(now, &asked))
        {
            return;
        }
        tab.entries = found
            .into_iter()
            .map(|entry| Entry {
                title: entry.title,
                address: brevier::repo::entry_address(&asked, entry.path),
            })
            .collect();
        drop(borrowed);
        sync(&ui, &state, None);
    });
}

/// Тот же проект? Путь внутри репозитория различать не должен: точки входа
/// принадлежат проекту целиком.
fn same_project(a: &Repo, b: &Repo) -> bool {
    a.host == b.host && a.owner == b.owner && a.name == b.name
}

// ── картинки ────────────────────────────────────────────────────────────────

/// Заглушка на месте картинки: нажмёшь — загрузится.
///
/// По умолчанию картинки не грузятся вовсе. Это не осторожность ради
/// осторожности: после отказа от JS декодер картинок остаётся единственной
/// серьёзной поверхностью атаки, и решение открыть её принимает читатель —
/// кликом или переключателем в шапке.
fn place_shot(ui: &Ui, state: &Rc<RefCell<State>>, id: u64, shot: &Shot, trouble: Option<&str>) {
    // Формула живёт холстом в буфере: ставить в неё нечего, надо только
    // решить, чем её показывать до картинки. Исходник `{\displaystyle b}`
    // читается плохо, но лучше пустого места посреди фразы.
    if let Slot::Canvas(canvas, _) = &shot.slot {
        let drawn = matches!(shot.source, Source::Formula(_));
        let waiting = trouble.is_some() || !(state.borrow().images || drawn);
        let layout = waiting.then(|| {
            let view = view_of(state, id);
            let layout = match &view {
                Some(view) => view.create_pango_layout(Some(&page::formula(&shot.alt))),
                None => return None,
            };
            layout.set_font_description(Some(&pango::FontDescription::from_string(&format!(
                "{} {}",
                typeset().face.family(),
                TEXT_SIZE
            ))));
            Some(layout)
        });
        canvas.set_fallback(layout.flatten(), ink_color(state.borrow().theme()));
        return;
    }

    let Some(frame) = shot.slot.frame() else {
        return;
    };

    let name = if shot.alt.is_empty() {
        "image".to_owned()
    } else {
        format!("image: {}", clip(&shot.alt, 160))
    };
    let label = match trouble {
        Some(trouble) => format!("{trouble}\n{name}"),
        None => name,
    };

    let button = gtk::Button::builder()
        .label(&label)
        .has_frame(false)
        .build();
    button.add_css_class("shot");
    button.set_cursor_from_name(Some("pointer"));
    button.set_tooltip_text(Some(&shot.source.display()));
    if let Some(text) = button.child().and_downcast::<gtk::Label>() {
        text.set_wrap(true);
        text.set_max_width_chars(CAPTION_CHARS);
        text.set_justify(gtk::Justification::Center);
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        let shot = shot.clone();
        button.connect_clicked(move |_| load_shot(&ui, &state, id, &shot));
    }
    fill(frame, &button);
}

/// Загрузить все картинки открытой вкладки.
fn show_all_shots(ui: &Ui, state: &Rc<RefCell<State>>) {
    let Some(index) = ui.notebook.current_page() else {
        return;
    };
    let Some((id, shots)) = ({
        let borrowed = state.borrow();
        borrowed
            .tabs
            .get(index as usize)
            .map(|tab| (tab.id, tab.shots.clone()))
    }) else {
        return;
    };
    for shot in &shots {
        load_shot(ui, state, id, shot);
    }
}

/// Если картинка, которая только что приехала, стоит выше верхнего края окна,
/// её рост из заглушки в полный размер сдвинул бы текст под глазами читателя.
/// Тогда снимаем место чтения — вернём его `settle` после того, как картинка
/// встанет. Для картинки в окне или ниже него делать нечего: верхняя строка
/// не двигается, и трогать прокрутку значило бы драться с самим читателем.
/// Возвращаем `None` и для фоновой вкладки, и для формулы (у неё нет рамки):
/// формула растёт с кегль, а не с колонку, и рывка не даёт.
fn hold_reading_place(
    ui: &Ui,
    state: &Rc<RefCell<State>>,
    id: u64,
    shot: &Shot,
) -> Option<(gtk::TextView, i32)> {
    if current_id(ui, state) != Some(id) {
        return None;
    }
    let frame = shot.slot.frame()?;
    let view = view_of(state, id)?;
    // Верх рамки в координатах окна: отрицательный — картинка уехала выше
    // видимой области.
    let (_, y) = frame.translate_coordinates(&view, 0.0, 0.0)?;
    (y < 0.0).then(|| (view.clone(), top_of(&view)))
}

/// Скачать и показать одну картинку.
///
/// Скачивание и декодирование уходят в отдельный поток: `ureq` синхронный,
/// а схема на пол-мегабайта разбирается заметное время — окно не должно
/// вставать на ней колом. Уже скачанную картинку берём из кэша вкладки:
/// «назад» декодирует её из памяти, а не тянет из сети заново.
fn load_shot(ui: &Ui, state: &Rc<RefCell<State>>, id: u64, shot: &Shot) {
    if shot.busy.replace(true) {
        return;
    }
    // Под общую ступень: картинка ужимается до меры, а мера зависит от неё.
    set_scale(&state.borrow());
    let (generation, cached) = {
        let mut borrowed = state.borrow_mut();
        let Some(tab) = borrowed.find(id) else {
            shot.busy.set(false);
            return;
        };
        // Файловые картинки не кэшируем: диск и так рядом, тянуть нечего.
        let cached = match &shot.source {
            Source::Web(url) => tab.blobs.get(url),
            Source::File(_) | Source::Formula(_) => None,
        };
        (tab.generation, cached)
    };
    // Чья картинка (#42): у страницы, что хранится навсегда, — из архива
    // раньше сети и в архив, когда скачана.
    let page = state.borrow_mut().find(id).and_then(|tab| {
        tab.document
            .as_ref()
            .map(|document| document.address.clone())
    });

    // Заглушку «loading…» показываем только когда правда идём в сеть: из кэша
    // картинка встаёт почти в тот же кадр, и мигание заглушкой лишнее.
    if cached.is_none()
        && let Some(frame) = shot.slot.frame()
    {
        let waiting = gtk::Label::builder()
            .label(tr("loading the image…"))
            .wrap(true)
            .max_width_chars(CAPTION_CHARS)
            .build();
        waiting.add_css_class("caption");
        fill(frame, &waiting);
    }

    let source = shot.source.clone();
    let theme = state.borrow().theme();
    let (paper, ink) = match source {
        Source::Formula(_) => formula_colors(theme),
        _ => (picture_paper(theme), [0, 0, 0]),
    };
    let look = media::Look {
        width: measure_px().max(1) as u32,
        paper,
        ink,
        font_size: text_px(),
        fit: if shot.inline {
            media::Fit::Natural
        } else {
            media::Fit::Column
        },
        density: density(ui) as f32,
    };
    let ui = ui.clone();
    let state = state.clone();
    let shot = shot.clone();

    glib::spawn_future_local(async move {
        // Из кэша — только декодируем; из сети — сначала берём байты, чтобы
        // положить их в кэш, а потом декодируем. Второе значение — сырые байты
        // к сохранению (только у сетевой картинки), иначе `None`.
        let loaded = off_main(move || match cached {
            Some(bytes) => {
                let raster = media::decode(&bytes, None, look)?;
                Ok((raster, None::<Vec<u8>>))
            }
            None => {
                // Недельная копия на диске, потом сеть. На диск — только
                // то, что разобралось: битые байты хранить незачем.
                let disk = brevier::cache::Cache::open();
                let copy = match &source {
                    Source::Web(url) => disk.image(url),
                    Source::File(_) | Source::Formula(_) => None,
                };
                let from_disk = copy.is_some();
                let kept = match (&source, &page, copy.is_none()) {
                    (Source::Web(url), Some(page), true) => {
                        brevier::pictures::from_archive(page, url)
                    }
                    _ => None,
                };
                let from_archive = kept.is_some();
                let (bytes, mime) = match copy.or(kept) {
                    Some(bytes) => (bytes, None),
                    None => media::grab(&source, UserAgent::Honest)?,
                };
                let raster = media::decode(&bytes, mime.as_deref(), look)?;
                if let (Source::Web(url), Some(page)) = (&source, &page)
                    && !from_archive
                {
                    brevier::pictures::offer(page, url, &bytes);
                }
                if !from_disk
                    && !from_archive
                    && let Source::Web(url) = &source
                {
                    disk.keep_image(url, &bytes);
                }
                let keep = matches!(source, Source::Web(_)).then_some(bytes);
                Ok((raster, keep))
            }
        })
        .await;

        // Вкладку успели увести на другую страницу — рамки уже нет.
        if state.borrow_mut().find(id).map(|tab| tab.generation) != Some(generation) {
            return;
        }
        match loaded {
            Ok(Ok((raster, keep))) => {
                // Свежескачанное кладём в кэш вкладки под адресом источника.
                if let (Source::Web(url), Some(bytes)) = (&shot.source, keep)
                    && let Some(tab) = state.borrow_mut().find(id)
                {
                    tab.blobs.put(url.clone(), Arc::new(bytes));
                }
                // Картинка выше окна вырастет из заглушки в полный рост
                // и толкнёт текст под глазами — держим место чтения.
                let hold = hold_reading_place(&ui, &state, id, &shot);
                show_shot(&ui, &state, id, &shot, raster);
                if let Some((view, place)) = hold {
                    settle(&view, place, 0.0);
                }
            }
            Ok(Err(error)) => {
                shot.busy.set(false);
                place_shot(&ui, &state, id, &shot, Some(describe(&error).headline));
            }
            Err(_) => {
                shot.busy.set(false);
                place_shot(&ui, &state, id, &shot, Some(tr("The load fell through")));
            }
        }
    });
}

/// Опустить формулу на её глубину под базовой линией (#14).
///
/// `GtkTextView` ставит холст нижним краем на базовую линию, а у формулы
/// с индексом снизу или дробью часть рисунка — под ней; MathJax это
/// объявляет, ядро переводит в пиксели (`Raster::depth`). Опускаем тегом
/// `rise` на единственном знаке холста — строка расступается под вынос
/// сама, как под букву с хвостом. Тег на глубину, а не на формулу: разных
/// глубин на странице единицы, формул — сотни.
fn sink(buffer: &gtk::TextBuffer, canvas: &Formula, at: i32, depth: i32) {
    if depth <= 0 {
        return;
    }
    let from = buffer.iter_at_offset(at);
    // Страницу успели перерисовать (масштаб): на этом месте уже другой холст.
    if from.paintable().as_ref() != Some(canvas.upcast_ref::<gtk::gdk::Paintable>()) {
        return;
    }
    let mut to = from;
    to.forward_char();
    let name = format!("sink{depth}");
    let table = buffer.tag_table();
    let tag = table.lookup(&name).unwrap_or_else(|| {
        let tag = gtk::TextTag::builder()
            .name(name.as_str())
            .rise(-depth * pango::SCALE)
            .build();
        table.add(&tag);
        tag
    });
    buffer.apply_tag(&tag, &from, &to);
}

/// Бумага и краска своей формулы: она текст, а не иллюстрация, — цветом
/// текста на его бумаге. Холст потом снимает бумагу (`Formula::set_image`).
fn formula_colors(theme: Theme) -> ([u8; 3], [u8; 3]) {
    let colors = colors(theme);
    (rgb(colors.paper), rgb(colors.ink))
}

/// Показать разобранную картинку с подписью.
fn show_shot(ui: &Ui, state: &Rc<RefCell<State>>, id: u64, shot: &Shot, raster: Raster) {
    let view = view_of(state, id);
    let view = view.as_ref();
    let bytes = glib::Bytes::from_owned(raster.rgba);
    let texture = gtk::gdk::MemoryTexture::new(
        raster.width as i32,
        raster.height as i32,
        // Ядро отдаёт непрозрачный RGBA: прозрачное оно кладёт на белое ещё
        // при декодировании, иначе схема с чёрными линиями пропадала бы
        // на тёмной теме.
        gtk::gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        raster.width as usize * 4,
    );

    // Растр — в пикселях экрана, место — в точках окна (#15).
    let image = Sharp::new(texture.upcast_ref(), raster.density);

    // Формула — холст в буфере: меняем в нём картинку, виджета тут нет вовсе.
    if let Slot::Canvas(canvas, at) = &shot.slot {
        let lift = matches!(shot.source, Source::Formula(_))
            .then(|| formula_colors(state.borrow().theme()));
        canvas.set_image(&image, lift);
        let depth = (raster.depth as f32 / raster.density).round() as i32;
        if let Some(view) = view {
            sink(&view.buffer(), canvas, *at, depth);
        }
        return;
    }
    let Some(frame) = shot.slot.frame() else {
        return;
    };

    // Если картинка уже стоит в рамке — меняем холст, а не ребёнка:
    // перестройка дерева виджетов посреди кадра и есть та самая жалоба
    // GTK на снимок без раскладки.
    let picture = match frame.first_child().and_downcast::<gtk::Picture>() {
        Some(picture) => {
            picture.set_paintable(Some(&image));
            picture
        }
        None => {
            let picture = gtk::Picture::for_paintable(&image);
            fill(frame, &picture);
            // Щелчок — один на картинку, а не на каждый показ: холст в той же
            // рамке меняется при смене плотности, и второй обработчик открыл
            // бы меню дважды.
            let click = gtk::GestureClick::new();
            {
                let ui = ui.clone();
                let state = state.clone();
                let source = shot.source.clone();
                click.connect_released(move |gesture, _, x, y| {
                    if let Some(picture) = gesture.widget() {
                        picture_menu(&ui, &state, id, &source, &picture, x, y);
                    }
                });
            }
            picture.add_controller(click);
            picture
        }
    };
    picture.set_can_shrink(true);
    picture.set_size_request(image.width(), image.height());
    picture.set_cursor_from_name(Some("pointer"));
    picture.set_halign(gtk::Align::Center);
    picture.set_tooltip_text(Some(&shot.source.display()));

    if !shot.alt.is_empty() {
        // Подпись стоит под картинкой, а не под колонкой: узкая картинка
        // висит по центру, и подпись у левого поля выглядела бы чужой.
        let narrow = image.width() < measure_px();
        let caption = gtk::Label::builder()
            .label(&shot.alt)
            .wrap(true)
            .max_width_chars(CAPTION_CHARS)
            .xalign(if narrow { 0.5 } else { 0.0 })
            .justify(if narrow {
                gtk::Justification::Center
            } else {
                gtk::Justification::Left
            })
            .build();
        caption.add_css_class("caption");
        frame.append(&caption);
    }
}

/// Что сделать с картинкой (#38): сохранить себе или открыть в браузере.
/// Щелчок по картинке ждёт её саму, а не чужое окно с тем же файлом;
/// браузер — вторым пунктом.
///
/// Меню собирается на щелчок и снимается, когда закрылось: всплывающее
/// окно — ребёнок картинки, и оставленное висеть пережило бы её
/// («still has children left» при стирании страницы).
fn picture_menu(
    ui: &Ui,
    state: &Rc<RefCell<State>>,
    id: u64,
    source: &Source,
    picture: &gtk::Widget,
    x: f64,
    y: f64,
) {
    let actions = gio::SimpleActionGroup::new();
    let save = gio::SimpleAction::new("save", None);
    {
        let ui = ui.clone();
        let state = state.clone();
        let source = source.clone();
        save.connect_activate(move |_, _| ask_where_to_save_picture(&ui, &state, id, &source));
    }
    actions.add_action(&save);
    let model = gio::Menu::new();
    model.append(Some(tr("Save image…")), Some("picture.save"));
    if let Source::Web(url) = source {
        let open = gio::SimpleAction::new("open", None);
        let ui = ui.clone();
        let url = url.clone();
        open.connect_activate(move |_, _| {
            if !open_in_system_browser(&url) {
                notice(&ui, tr("No other browser is registered for links"));
            }
        });
        actions.add_action(&open);
        model.append(Some(tr("Open in your browser")), Some("picture.open"));
    }
    picture.insert_action_group("picture", Some(&actions));

    let menu = gtk::PopoverMenu::from_model(Some(&model));
    menu.set_parent(picture);
    menu.set_has_arrow(false);
    menu.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    menu.connect_closed(|menu| {
        // Пункт меню срабатывает после `closed`: снимаем на idle, иначе
        // действие ушло бы в уже отцепленное меню.
        let menu = menu.clone();
        glib::idle_add_local_once(move || menu.unparent());
    });
    menu.popup();
}

/// Спросить, куда положить картинку, и записать её байты как есть.
/// Имя — по адресу, расширение — по содержимому (`save::picture_name`);
/// байты — из памяти вкладки, в сеть только если их уже вытеснили.
fn ask_where_to_save_picture(ui: &Ui, state: &Rc<RefCell<State>>, id: u64, source: &Source) {
    let held = match source {
        Source::Web(url) => state
            .borrow_mut()
            .find(id)
            .and_then(|tab| tab.blobs.get(url)),
        Source::File(_) | Source::Formula(_) => None,
    };
    let ui = ui.clone();
    let source = source.clone();
    glib::spawn_future_local(async move {
        let wanted = source.clone();
        let bytes = match off_main(move || save::picture(&wanted, held, UserAgent::Honest)).await {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(error)) => {
                notice(
                    &ui,
                    &lang::fill(
                        tr("Not saved: {why}"),
                        &[("why", describe(&error).headline)],
                    ),
                );
                return;
            }
            Err(_) => {
                notice(&ui, tr("Not saved: the load was interrupted"));
                return;
            }
        };
        let chooser = gtk::FileDialog::builder()
            .title(tr("Save image"))
            .initial_name(save::picture_name(&source, &bytes))
            .modal(true)
            .build();
        let window = ui.window.clone();
        chooser.save(Some(&window), gio::Cancellable::NONE, move |answer| {
            let Some(path) = answer.ok().and_then(|file| file.path()) else {
                return;
            };
            match std::fs::write(&path, &bytes) {
                Ok(()) => {
                    let name = path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string());
                    notice(&ui, &lang::fill(tr("Saved as {name}"), &[("name", &name)]));
                }
                Err(_) => notice(&ui, tr("Not saved: the write was interrupted")),
            }
        });
    });
}

/// Единственный ребёнок рамки — тот, что дали.
fn fill(frame: &gtk::Box, child: &impl IsA<gtk::Widget>) {
    while let Some(old) = frame.first_child() {
        frame.remove(&old);
    }
    frame.append(child);
}

// ── сохранение ──────────────────────────────────────────────────────────────

/// Спросить, куда класть статью, и сохранить.
///
/// Имя предлагаем по документу: есть картинки — архив, нет — просто текст.
/// Читатель волен переименовать, и расширение из диалога старше нашего.
fn ask_where_to_save(ui: &Ui, state: &Rc<RefCell<State>>) {
    let Some(mut document) = current_document(ui, state) else {
        notice(ui, tr("Nothing to save yet"));
        return;
    };
    // Заметки едут в файл вместе со статьёй (#39): в конце, своим разделом,
    // а их картинки (#42) — рядом с картинками статьи.
    let attached = {
        let borrowed = state.borrow();
        let notes = borrowed.notes.of(&document.address.display());
        document.markdown = notes::appended(&document.markdown, &notes);
        save::Attached::of(&notes, &borrowed.notes)
    };

    let chooser = gtk::FileDialog::builder()
        .title(tr("Save article"))
        .initial_name(save::suggested_name(&document))
        .modal(true)
        .build();

    let window = ui.window.clone();
    let ui = ui.clone();
    // `FileDialog` сам держит себя в живых до ответа и сам зовёт обратно —
    // прежний `FileChooserNative` требовал ссылки на самого себя и разбора
    // кода ответа.
    chooser.save(Some(&window), gio::Cancellable::NONE, move |answer| {
        let Some(path) = answer.ok().and_then(|file| file.path()) else {
            return;
        };
        save_to(&ui, path, document.clone(), attached.clone());
    });
}

/// Записать статью на диск.
///
/// Картинки для архива качаются здесь же, поэтому работа уходит в отдельный
/// поток: десяток иллюстраций — это десяток сетевых запросов.
fn save_to(ui: &Ui, path: std::path::PathBuf, document: Document, attached: Vec<save::Attached>) {
    notice(ui, tr("Saving…"));
    let ui = ui.clone();

    glib::spawn_future_local(async move {
        let done =
            off_main(move || save::write_with(&path, &document, &attached, UserAgent::Honest))
                .await;

        match done {
            Ok(Ok(saved)) => {
                let name = saved
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| saved.path.display().to_string());
                let mut said = lang::fill(tr("Saved as {name}"), &[("name", &name)]);
                if saved.images > 0 {
                    said.push_str(" · ");
                    said.push_str(&trn("{n} image", "{n} images", saved.images as u64));
                }
                if saved.missed > 0 {
                    said.push_str(" · ");
                    said.push_str(&trn(
                        "{n} image could not be fetched",
                        "{n} images could not be fetched",
                        saved.missed as u64,
                    ));
                }
                notice(&ui, &said);
            }
            Ok(Err(error)) => notice(
                &ui,
                &lang::fill(
                    tr("Not saved: {why}"),
                    &[("why", describe(&error).headline)],
                ),
            ),
            Err(_) => notice(&ui, tr("Not saved: the write was interrupted")),
        }
    });
}

/// Напечатать открытую страницу (Ctrl+P). Картинки для бумаги разбираются
/// заново, в печатной плотности, и до диалога: экранные мелки для бумаги,
/// а в обработчиках печати ждать некогда.
fn print_current(ui: &Ui, state: &Rc<RefCell<State>>, only_selection: bool) {
    let Some(index) = ui.notebook.current_page() else {
        return;
    };
    let gathered = {
        let borrowed = state.borrow();
        let Some(tab) = borrowed.tabs.get(index as usize) else {
            return;
        };
        match (&tab.document, tab.settings || tab.loading) {
            (Some(document), false) => {
                let page = page::Page::guarded(document);
                // Выделенное — смещениями буфера, а они и есть смещения модели.
                let selection = tab
                    .view
                    .buffer()
                    .selection_bounds()
                    .map(|(from, to)| (from.offset() as usize, to.offset() as usize));
                let notes: Vec<notes::Note> = tab
                    .progress
                    .as_ref()
                    .map(|progress| {
                        borrowed
                            .notes
                            .of(&progress.address)
                            .into_iter()
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                let places = paper::places(&page, &notes);
                let job = paper::Job {
                    document: document.clone(),
                    page,
                    notes,
                    places,
                    selection,
                    options: borrowed.print,
                    typography: borrowed.typography,
                    high: borrowed.theme().high,
                    date: paper::today(),
                    note_pictures: borrowed.notes.pictures_dir(),
                };
                let wanted = paper::wanted(&job, borrowed.images, |url| tab.blobs.get(url));
                Some((job, wanted))
            }
            _ => None,
        }
    };
    let Some((job, wanted)) = gathered else {
        notice(ui, tr("Nothing to print yet"));
        return;
    };
    if !wanted.is_empty() {
        notice(ui, tr("Getting the pictures ready for paper…"));
    }
    let (address, measure, typography, high) = (
        job.document.address.clone(),
        job.measure(),
        job.typography,
        job.high,
    );
    let ui = ui.clone();
    let state = state.clone();
    glib::spawn_future_local(async move {
        let decoded = if wanted.is_empty() {
            Vec::new()
        } else {
            off_main(move || paper::decode(wanted, address, measure, typography, high))
                .await
                .unwrap_or_default()
        };
        notice(&ui, "");
        let has_selection = job.selection.is_some();
        let sheet = paper::Sheet::new(job, paper::pictures(decoded));
        run_print(
            &ui,
            &state,
            sheet,
            has_selection,
            only_selection && has_selection,
        );
    });
}

/// Диалог печати и сама печать. Принтер и лист запоминаются до конца
/// запуска.
///
/// Диалог — системный: GTK отдаёт печать порталу, где он есть (Flatpak,
/// а с GTK 4.22 и вне его — KDE рисует свой), на Windows — диалог Windows.
/// Поэтому своей вкладки в нём нет (портал её не принимает) и «только
/// выделенное» — своим пунктом меню (`only_selection`): выбор диапазона
/// «выделение» умеет не всякий диалог.
fn run_print(
    ui: &Ui,
    state: &Rc<RefCell<State>>,
    sheet: paper::Sheet,
    has_selection: bool,
    only_selection: bool,
) {
    let operation = gtk::PrintOperation::new();
    operation.set_job_name(sheet.title());
    // Пункты — в них же мерит бумага; лист целиком, поля ставит она сама:
    // поля принтера по умолчанию — 6 мм, колонтитулу там тесно.
    operation.set_unit(gtk::Unit::Points);
    operation.set_use_full_page(true);
    operation.set_embed_page_setup(true);
    operation.set_allow_async(true);
    operation.set_support_selection(true);
    operation.set_has_selection(has_selection);
    {
        let borrowed = state.borrow();
        if let Some(printer) = &borrowed.printer {
            operation.set_print_settings(Some(printer));
        }
        if let Some(setup) = &borrowed.page_setup {
            operation.set_default_page_setup(Some(setup));
        }
    }
    let sheet = Rc::new(RefCell::new(sheet));
    {
        let sheet = sheet.clone();
        let state = state.clone();
        operation.connect_begin_print(move |operation, context| {
            let selection = only_selection
                || operation
                    .print_settings()
                    .is_some_and(|settings| settings.print_pages() == gtk::PrintPages::Selection);
            let pages = sheet.borrow_mut().lay(context, selection);
            operation.set_n_pages(pages as i32);
            state.borrow_mut().page_setup = Some(context.page_setup());
        });
    }
    {
        let sheet = sheet.clone();
        operation.connect_draw_page(move |_, context, number| {
            sheet.borrow().draw(context, number.max(0) as usize);
        });
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        operation.connect_done(move |operation, result| match result {
            gtk::PrintOperationResult::Apply => {
                state.borrow_mut().printer = operation.print_settings();
            }
            gtk::PrintOperationResult::Error => {
                let why = operation.error().map_or_else(
                    || tr("the printer refused").to_owned(),
                    |error| error.to_string(),
                );
                notice(
                    &ui,
                    &lang::fill(tr("Not printed: {why}"), &[("why", &why.to_string())]),
                );
            }
            _ => {}
        });
    }
    if let Err(error) = operation.run(gtk::PrintOperationAction::PrintDialog, Some(&ui.window)) {
        notice(
            ui,
            &lang::fill(tr("Not printed: {why}"), &[("why", &error.to_string())]),
        );
    }
}

fn current_document(ui: &Ui, state: &Rc<RefCell<State>>) -> Option<Document> {
    let index = ui.notebook.current_page()? as usize;
    state.borrow().tabs.get(index)?.document.clone()
}

/// Строка состояния внизу окна. Сама и убирается: сообщение о сохранении
/// живёт ровно столько, сколько на него смотрят.
fn notice(ui: &Ui, said: &str) {
    ui.notice.set_text(said);
    ui.notice.set_visible(!said.is_empty());

    let label = ui.notice.clone();
    let said = said.to_owned();
    glib::timeout_add_local_once(std::time::Duration::from_secs(8), move || {
        if label.text() == said {
            label.set_text("");
            label.set_visible(false);
        }
    });
}

// ── прогресс чтения (#19) ───────────────────────────────────────────────────

/// Прогресс чтения в окне (#19): тик раз в секунду, кнопка «Continue»,
/// полоса внизу и «читатель здесь», когда окно стало активным.
fn reading_hooks(ui: &Ui, state: &Rc<RefCell<State>>) {
    {
        let ui = ui.clone();
        let state = state.clone();
        glib::timeout_add_seconds_local(1, move || {
            // Окно закрыто — и тикать некому.
            if !ui.window.is_visible() {
                return glib::ControlFlow::Break;
            }
            tick_reading(&ui, &state);
            glib::ControlFlow::Continue
        });
    }
    {
        let ui2 = ui.clone();
        let state = state.clone();
        ui.offer.connect_clicked(move |_| take_offer(&ui2, &state));
    }
    {
        let ui2 = ui.clone();
        let state = state.clone();
        ui.bar.set_draw_func(move |_, cairo, width, height| {
            draw_bar(&ui2, &state, cairo, width, height)
        });
    }
    {
        let state = state.clone();
        ui.window.connect_is_active_notify(move |window| {
            if window.is_active() {
                touched(&state);
            }
        });
    }
}

/// Уйти со страницы: записать прочитанное, если страница запомнена. Место —
/// то, что сейчас у верха окна, а не на последнем тике.
fn leave_page(state: &Rc<RefCell<State>>, id: u64) {
    let saved = {
        let mut borrowed = state.borrow_mut();
        let Some(tab) = borrowed.find(id) else { return };
        let Some(progress) = tab.progress.as_mut() else {
            return;
        };
        progress.set_place(top_of(&tab.view).max(0) as usize);
        progress
            .remembered()
            .then(|| progress.saved(store::Stamp::now(local_offset())))
    };
    if let Some(saved) = saved {
        state.borrow_mut().readings.put(saved);
    }
}

/// Предложить продолжить с прошлого места — кнопкой у строки состояния.
/// Предложение, а не прыжок: открыть страницу заново бывает и намеренно.
fn offer_continue(ui: &Ui, state: &Rc<RefCell<State>>, id: u64, at: usize, share: u32) {
    state.borrow_mut().offered = Some((id, at));
    ui.offer.set_label(&lang::fill(
        tr("Continue from {share}%"),
        &[("share", &share.to_string())],
    ));
    ui.offer.set_visible(true);
    notice(ui, tr("You have read part of this page before."));
    let button = ui.offer.clone();
    let label = lang::fill(
        tr("Continue from {share}%"),
        &[("share", &share.to_string())],
    );
    // Минута: решить, продолжать или перечитать, читатель вправе не сразу.
    // Раньше предложение уходит само — с уходом со страницы или по нажатию.
    glib::timeout_add_local_once(OFFER_FOR, move || {
        if button.label().as_deref() == Some(label.as_str()) {
            button.set_visible(false);
        }
    });
}

fn withdraw_offer(ui: &Ui, state: &Rc<RefCell<State>>) {
    if let Ok(mut borrowed) = state.try_borrow_mut() {
        borrowed.offered = None;
    }
    ui.offer.set_visible(false);
}

/// Принять предложение: туда, где читатель остановился.
fn take_offer(ui: &Ui, state: &Rc<RefCell<State>>) {
    let offered = state.borrow_mut().offered.take();
    ui.offer.set_visible(false);
    let Some((id, at)) = offered else { return };
    if let Some(view) = view_of(state, id) {
        settle(&view, at as i32, ANCHOR_ALIGN);
    }
}

/// Видимый кусок текста: смещения у верхнего и нижнего края окна.
///
/// По строкам, а не по точке: `iter_at_location` у края окна попадает в поле
/// колонки, а не в текст, и отвечает «не знаю» — подставленный тогда конец
/// буфера засчитывал прочитанным весь документ. Нижняя строка, видимая
/// не целиком, в видимое не идёт.
fn visible_range(view: &gtk::TextView) -> (usize, usize) {
    let seen = view.visible_rect();
    let (top, _) = view.line_at_y(seen.y());
    let (bottom, _) = view.line_at_y((seen.y() + seen.height() - 1).max(seen.y()));
    let (top, bottom) = (
        top.offset().max(0) as usize,
        bottom.offset().max(0) as usize,
    );
    (top, bottom.max(top))
}

/// Секунда чтения: если читатель здесь — окно активно, страницу недавно
/// трогали, — открытая страница получает тик, а полка и полоса — свежие доли.
fn tick_reading(ui: &Ui, state: &Rc<RefCell<State>>) {
    let Some(index) = ui.notebook.current_page() else {
        return;
    };
    let saved = {
        let Ok(mut borrowed) = state.try_borrow_mut() else {
            return;
        };
        let present = ui.window.is_active() && borrowed.last_input.elapsed() < PRESENT;
        let Some(tab) = borrowed.tabs.get_mut(index as usize) else {
            return;
        };
        if !present || tab.loading || tab.pending || tab.settings {
            None
        } else {
            let (from, to) = visible_range(&tab.view);
            tab.progress.as_mut().and_then(|progress| {
                progress
                    .tick(from, to, 1)
                    .then(|| progress.saved(store::Stamp::now(local_offset())))
            })
        }
    };
    if let Some(saved) = saved
        && let Ok(mut borrowed) = state.try_borrow_mut()
    {
        borrowed.readings.put(saved);
    }
    update_bars(ui, state);
}

/// Доли прочитанного — полоскам полки, и перерисовать полосу внизу.
fn update_bars(ui: &Ui, state: &Rc<RefCell<State>>) {
    ui.bar.queue_draw();
    let Some(index) = ui.notebook.current_page() else {
        return;
    };
    let Ok(borrowed) = state.try_borrow() else {
        return;
    };
    let Some(progress) = borrowed
        .tabs
        .get(index as usize)
        .and_then(|tab| tab.progress.as_ref())
    else {
        return;
    };
    let starts: Vec<usize> = borrowed.bars.iter().map(|(at, _, _)| *at).collect();
    let shares = progress.shares(&starts);
    for ((_, cell, area), share) in borrowed.bars.iter().zip(shares) {
        if (cell.get() - share).abs() > 0.001 {
            cell.set(share);
            area.queue_draw();
        }
    }
}

/// Читатель что-то сделал со страницей: время чтения снова идёт.
fn touched(state: &Rc<RefCell<State>>) {
    if let Ok(mut borrowed) = state.try_borrow_mut() {
        borrowed.last_input = Instant::now();
    }
}

/// Полоса внизу статьи: тонкая линия, докуда дошли — чуть темнее, точки —
/// начала разделов оглавления. Ненавязчиво, как в читалках книг: её видно,
/// когда ищут, и не видно, когда читают.
fn draw_bar(
    ui: &Ui,
    state: &Rc<RefCell<State>>,
    cairo: &gtk::cairo::Context,
    width: i32,
    height: i32,
) {
    let Some(index) = ui.notebook.current_page() else {
        return;
    };
    let Ok(borrowed) = state.try_borrow() else {
        return;
    };
    let Some(tab) = borrowed.tabs.get(index as usize) else {
        return;
    };
    let Some(progress) = tab.progress.as_ref() else {
        return;
    };
    let total = progress.total();
    // Страница в экран — ни пути, ни полосы.
    let Some(bar) = tab.view.vadjustment() else {
        return;
    };
    if total == 0 || bar.upper() <= bar.page_size() + 1.0 {
        return;
    }
    let (_, reached) = visible_range(&tab.view);
    let colors = colors(borrowed.theme());
    let paint = |hex: &str, alpha: f64| {
        let [r, g, b] = rgb(hex);
        cairo.set_source_rgba(
            f64::from(r) / 255.0,
            f64::from(g) / 255.0,
            f64::from(b) / 255.0,
            alpha,
        );
    };
    let margin = 12.0;
    let span = (f64::from(width) - margin * 2.0).max(1.0);
    let y = f64::from(height) / 2.0;
    let x_of = |at: usize| margin + span * (at.min(total) as f64 / total as f64);

    // Дорожка.
    paint(colors.rule, 1.0);
    cairo.set_line_width(1.0);
    cairo.move_to(margin, y.floor() + 0.5);
    cairo.line_to(margin + span, y.floor() + 0.5);
    let _ = cairo.stroke();
    // Пройденное.
    paint(colors.dim, 0.9);
    cairo.set_line_width(2.0);
    cairo.move_to(margin, y);
    cairo.line_to(x_of(reached), y);
    let _ = cairo.stroke();
    // Разделы — точками: пройденные краской пути, впереди — бледнее.
    for mark in &tab.marks {
        let passed = mark.offset <= reached;
        paint(colors.dim, if passed { 0.9 } else { 0.45 });
        cairo.arc(x_of(mark.offset), y, 1.8, 0.0, std::f64::consts::TAU);
        let _ = cairo.fill();
    }
    // Заметки (#39) — квадратиками цвета заметки, крупнее точки раздела:
    // их ищут глазами.
    paint(colors.note_rule, 1.0);
    for note in &tab.notes {
        if let Some((from, _)) = note.place {
            let x = x_of(from.max(0) as usize).round();
            cairo.rectangle(x - 2.5, y.round() - 2.5, 5.0, 5.0);
            let _ = cairo.fill();
        }
    }
}

// ── заметки (#39) ───────────────────────────────────────────────────────────

/// Заметки вкладки для полки — только когда на ней страница, а не начальная.
fn index_notes(state: &State, index: usize) -> Vec<Noted> {
    state
        .tabs
        .get(index)
        .filter(|tab| tab.history.current().is_some())
        .map(|tab| tab.notes.clone())
        .unwrap_or_default()
}

/// Найти заметки показанной статьи и закрасить их. Полка, полоса и щелчок
/// по отмеченному берут места отсюда же. Зовётся после показа страницы
/// и после каждой правки заметок. Заметки бывают там же, где прогресс
/// чтения, — у статей.
fn place_notes(state: &Rc<RefCell<State>>, id: u64) {
    let Some(view) = view_of(state, id) else {
        return;
    };
    let buffer = view.buffer();
    let (start, end) = buffer.bounds();
    buffer.remove_tag_by_name("highlight", &start, &end);
    buffer.remove_tag_by_name("noted", &start, &end);
    let list: Vec<notes::Note> = {
        let mut borrowed = state.borrow_mut();
        let address = borrowed.find(id).and_then(|tab| {
            tab.progress
                .as_ref()
                .map(|progress| progress.address.clone())
        });
        match address {
            Some(address) => borrowed.notes.of(&address).into_iter().cloned().collect(),
            None => Vec::new(),
        }
    };
    let mut noted: Vec<Noted> = Vec::new();
    if !list.is_empty() {
        // Текст буфера с объектами — ровно текст модели страницы.
        let text = buffer.slice(&start, &end, true);
        let notes: Vec<&notes::Note> = list.iter().collect();
        for (spot, note) in notes::place(&text, &notes).into_iter().zip(&list) {
            noted.push(Noted {
                id: note.id,
                place: spot.place.map(|(from, to)| (from as i32, to as i32)),
                quote: notes::preview(&note.quote),
                text: note.text.clone(),
                pictures: note.pictures.clone(),
            });
        }
        noted.sort_by_key(|note| note.place.map_or(i32::MAX, |(from, _)| from));
        for note in &noted {
            let Some((from, to)) = note.place else {
                continue;
            };
            let (from, to) = (buffer.iter_at_offset(from), buffer.iter_at_offset(to));
            buffer.apply_tag_by_name("highlight", &from, &to);
            if !note.text.is_empty() {
                buffer.apply_tag_by_name("noted", &from, &to);
            }
        }
    }
    if let Some(tab) = state.borrow_mut().find(id) {
        tab.notes = noted;
    }
}

/// Заметки поменялись: закрасить заново, поле, полка и полоса — следом.
fn after_notes(ui: &Ui, state: &Rc<RefCell<State>>, id: u64) {
    after_notes_with(ui, state, id, None);
}

/// То же, а `fresh` — только что заведённая заметка: её карточка на поле
/// встаёт и пустой, с курсором (#42).
fn after_notes_with(ui: &Ui, state: &Rc<RefCell<State>>, id: u64, fresh: Option<u64>) {
    place_notes(state, id);
    lay_notes(state, id, fresh);
    if current_id(ui, state) == Some(id) {
        sync(ui, state, None);
        ui.bar.queue_draw();
    }
}

// ── поле заметок (#42) ──────────────────────────────────────────────────────

/// Ширина карточки сбоку, в кеглях текста: около 30 знаков её кегля.
/// Уже не стоит — поле перестаёт помещаться рядом с полкой в окне 1400.
const MARGIN_CARD: f32 = 12.0;
/// Справа от карточки — узкая полоса, а не поле колонки: у карточки свои
/// поля, а место нужнее ей.
const MARGIN_END: i32 = 8;
/// Кегль слов заметки — доля кегля текста: это поля, а не текст.
const MARGIN_TYPE: f64 = 0.82;

/// Размеры и вид поля под нынешние ступень, набор и тему.
fn margin_room(state: &State, view: &gtk::TextView) -> margin::Room {
    set_scale(state);
    let text = text_px();
    margin::Room {
        text: measure_px(),
        gap: text.round() as i32,
        card: (text * MARGIN_CARD).round() as i32,
        points: f64::from(TEXT_SIZE) * zoom() * MARGIN_TYPE,
        family: state.typography.face.family().to_owned(),
        paper: picture_paper(state.theme()),
        density: view.scale_factor().max(1) as f32,
        font_px: text,
    }
}

/// Где показывать заметки вкладки: решает настройка, а потом место.
/// Справа — если влезают колонка с полями и поле; иначе — под абзацем:
/// колонку уже меры не ужимаем, полку не прячем.
fn margin_form(state: &State, view: &gtk::TextView, room: &margin::Room) -> Form {
    if !state.show_notes {
        return Form::Hidden;
    }
    let room_for = view.parent().map_or(0, |scroller| scroller.width());
    let gutter = text_px().round() as i32;
    if room_for >= measure_px() + gutter + room.gap + room.card + MARGIN_END {
        Form::Side
    } else {
        Form::Under
    }
}

/// Колонка под форму поля: сбоку виджет шире на поле, а текст — той же
/// меры, поле справа — правое поле самого текста. Шире — только
/// естественной шириной (`article::widen`): наименьшая остаётся мерой.
fn fit_margin(view: &gtk::TextView, room: &margin::Room, form: Form) {
    let panel = if form == Form::Side {
        room.gap + room.card
    } else {
        0
    };
    if view.right_margin() != panel {
        article::widen(view, panel);
        view.set_right_margin(panel);
        view.set_margin_end(if form == Form::Side {
            MARGIN_END
        } else {
            text_px().round() as i32
        });
    }
}

/// Показать заметки вкладки на поле. Карточка — у заметки со словами или
/// картинкой и местом на странице; просто отметка остаётся подложкой.
fn lay_notes(state: &Rc<RefCell<State>>, id: u64, fresh: Option<u64>) {
    let Some(view) = view_of(state, id) else {
        return;
    };
    let Some(margin) = article::margin_of(&view) else {
        return;
    };
    // Карточка в правке остаётся, даже пустая: новая заметка без слов
    // иначе пропала бы при первой же перекладке — а первая заметка
    // страницы её и вызывает, раздвигая колонку под поле.
    let editing = margin.editing();
    let (cards, room, form) = {
        let borrowed = state.borrow();
        let Some(tab) = borrowed.tabs.iter().find(|tab| tab.id == id) else {
            return;
        };
        let room = margin_room(&borrowed, &view);
        let mut form = if tab.progress.is_some() && tab.history.current().is_some() {
            margin_form(&borrowed, &view, &room)
        } else {
            Form::Hidden
        };
        let cards: Vec<margin::Card> = tab
            .notes
            .iter()
            .filter(|note| note.says() || Some(note.id) == fresh || Some(note.id) == editing)
            .filter_map(|note| {
                Some(margin::Card {
                    id: note.id,
                    place: note.place?,
                    text: note.text.clone(),
                    pictures: note
                        .pictures
                        .iter()
                        .filter_map(|name| Some((name.clone(), borrowed.notes.picture(name)?)))
                        .collect(),
                })
            })
            .collect();
        // Без карточек поля нет: колонка стоит посередине, как на любой
        // странице без заметок, и сдвигается, только когда есть что
        // показать.
        if cards.is_empty() {
            form = Form::Hidden;
        }
        (cards, room, form)
    };
    fit_margin(&view, &room, form);
    margin.show(cards, form, room, fresh);
}

/// Поле открытой вкладки — заново: сменилась ширина окна, тема, вкладка.
fn lay_current_notes(ui: &Ui, state: &Rc<RefCell<State>>) {
    if let Some(id) = current_id(ui, state) {
        lay_notes(state, id, None);
    }
}

/// Ответить карточке поля.
fn answer_card(ui: &Ui, state: &Rc<RefCell<State>>, id: u64, ask: Ask) {
    match ask {
        Ask::Edit(note, words) => {
            state.borrow_mut().notes.edit(note, &words);
            after_notes(ui, state, id);
        }
        Ask::Remove(note) => {
            state.borrow_mut().notes.remove(note);
            after_notes(ui, state, id);
            notice(ui, tr("Note removed"));
        }
        Ask::Attach(_, bytes) if bytes.is_empty() => {
            notice(ui, tr("There is no picture to paste"));
        }
        Ask::Attach(note, bytes) => attach_picture(ui, state, id, note, bytes),
        Ask::AttachFile(note, path) => attach_file(ui, state, id, note, path),
        Ask::Pick(note) => pick_picture(ui, state, id, note),
        Ask::Detach(note, name) => {
            state.borrow_mut().notes.detach(note, &name);
            after_notes(ui, state, id);
            notice(ui, tr("Picture removed"));
        }
        Ask::Show(path) => show_picture(ui, state, &path),
    }
}

/// Самая большая картинка, которую вообще читаем с диска для заметки:
/// больше — это уже не картинка к абзацу, а что-то не то.
const PICTURE_FILE: u64 = 64 * 1024 * 1024;

/// Картинку — в заметку: уменьшить, если совсем большая, и положить.
/// Разбор картинки — не в главном потоке.
fn attach_picture(ui: &Ui, state: &Rc<RefCell<State>>, id: u64, note: u64, bytes: Vec<u8>) {
    let ui = ui.clone();
    let state = state.clone();
    glib::spawn_future_local(async move {
        let fitted = off_main(move || notes::fitted(&bytes, media::Shrink::WINDOW)).await;
        let fitted = match fitted {
            Ok(Ok(fitted)) => fitted,
            Ok(Err(unkept)) => return notice(&ui, unkept.headline()),
            Err(_) => return notice(&ui, notes::Unkept::NotAPicture.headline()),
        };
        let kept = state.borrow_mut().notes.attach(note, &fitted);
        match kept {
            Ok(_) => {
                after_notes(&ui, &state, id);
                notice(&ui, tr("Picture added to the note"));
            }
            Err(unkept) => notice(&ui, unkept.headline()),
        }
    });
}

/// Картинку из файла — в заметку.
fn attach_file(ui: &Ui, state: &Rc<RefCell<State>>, id: u64, note: u64, path: std::path::PathBuf) {
    let ui = ui.clone();
    let state = state.clone();
    glib::spawn_future_local(async move {
        let read = off_main(move || {
            let size = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
            if size > PICTURE_FILE {
                return Err(notes::Unkept::TooLarge);
            }
            std::fs::read(&path).map_err(|_| notes::Unkept::Nowhere)
        })
        .await;
        match read {
            Ok(Ok(bytes)) => attach_picture(&ui, &state, id, note, bytes),
            Ok(Err(unkept)) => notice(&ui, unkept.headline()),
            Err(_) => notice(&ui, notes::Unkept::Nowhere.headline()),
        }
    });
}

/// Выбрать картинку к заметке диалогом.
fn pick_picture(ui: &Ui, state: &Rc<RefCell<State>>, id: u64, note: u64) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(tr("Pictures")));
    for kind in ["image/png", "image/jpeg", "image/gif", "image/webp"] {
        filter.add_mime_type(kind);
    }
    for pattern in ["*.png", "*.jpg", "*.jpeg", "*.gif", "*.webp"] {
        filter.add_pattern(pattern);
    }
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let chooser = gtk::FileDialog::builder()
        .title(tr("Add a picture to the note"))
        .filters(&filters)
        .default_filter(&filter)
        .modal(true)
        .build();
    let ui2 = ui.clone();
    let state = state.clone();
    chooser.open(Some(&ui.window), gio::Cancellable::NONE, move |answer| {
        if let Some(path) = answer.ok().and_then(|file| file.path()) {
            attach_file(&ui2, &state, id, note, path);
        }
    });
}

/// Картинка заметки крупно — отдельным окном поверх, Escape или щелчок
/// закрывают. Разбирает её ядро, как и всё остальное: декодеры свои.
fn show_picture(ui: &Ui, state: &Rc<RefCell<State>>, path: &std::path::Path) {
    let (width, height) = (ui.window.width().max(400), ui.window.height().max(300));
    let window = gtk::Window::builder()
        .title(tr("Your picture"))
        .transient_for(&ui.window)
        .modal(true)
        .default_width(width * 4 / 5)
        .default_height(height * 4 / 5)
        .build();
    window.add_css_class("page");
    // Мельче окна — как есть: растянутая картинка — мыло.
    let picture = gtk::Picture::builder()
        .can_shrink(true)
        .content_fit(gtk::ContentFit::ScaleDown)
        .build();
    picture.add_css_class("page");
    window.set_child(Some(&picture));
    let keys = gtk::EventControllerKey::new();
    {
        let window = window.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                window.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    window.add_controller(keys);
    let click = gtk::GestureClick::new();
    {
        let window = window.clone();
        click.connect_released(move |_, _, _, _| window.close());
    }
    picture.add_controller(click);
    window.present();

    let look = media::Look {
        width: (width * 4 / 5).max(1) as u32,
        paper: picture_paper(state.borrow().theme()),
        ink: [0, 0, 0],
        font_size: text_px(),
        fit: media::Fit::Column,
        density: density(ui) as f32,
    };
    let path = path.to_path_buf();
    glib::spawn_future_local(async move {
        let raster = off_main(move || {
            let bytes = std::fs::read(&path).map_err(brevier::Error::Convert)?;
            media::decode(&bytes, None, look)
        })
        .await;
        if let Ok(Ok(raster)) = raster {
            let texture = gtk::gdk::MemoryTexture::new(
                raster.width as i32,
                raster.height as i32,
                gtk::gdk::MemoryFormat::R8g8b8a8,
                &glib::Bytes::from_owned(raster.rgba),
                raster.width as usize * 4,
            );
            picture.set_paintable(Some(&Sharp::new(texture.upcast_ref(), raster.density)));
        }
    });
}

/// Выгрузить заметки (#42): открытой страницы или все. Имя и вид файла
/// предлагает ядро (`save::notes_name`); `.zip` — по файлу на страницу,
/// `.md` — картинки в папку `images/` рядом.
fn export_notes(ui: &Ui, state: &Rc<RefCell<State>>, all: bool) {
    let addresses: Vec<String> = {
        let borrowed = state.borrow();
        if all {
            // Свежие страницы — первыми, как на странице заметок.
            let mut addresses: Vec<String> = Vec::new();
            for note in borrowed.notes.all().iter().rev() {
                if !addresses.contains(&note.address) {
                    addresses.push(note.address.clone());
                }
            }
            addresses
        } else {
            let index = ui.notebook.current_page().map(|page| page as usize);
            index
                .and_then(|index| borrowed.tabs.get(index))
                .and_then(|tab| tab.progress.as_ref())
                .map(|progress| progress.address.clone())
                .filter(|address| !borrowed.notes.of(address).is_empty())
                .into_iter()
                .collect()
        }
    };
    if addresses.is_empty() {
        notice(
            ui,
            if all {
                tr("No notes yet")
            } else {
                tr("No notes on this page")
            },
        );
        return;
    }
    let name = {
        let borrowed = state.borrow();
        let pages: Vec<Vec<&notes::Note>> = addresses
            .iter()
            .map(|address| borrowed.notes.of(address))
            .collect();
        save::notes_name(&pages)
    };
    let chooser = gtk::FileDialog::builder()
        .title(if all {
            tr("Export all notes")
        } else {
            tr("Export the notes")
        })
        .initial_name(name)
        .modal(true)
        .build();
    let ui2 = ui.clone();
    chooser.save(Some(&ui.window), gio::Cancellable::NONE, move |answer| {
        let Some(path) = answer.ok().and_then(|file| file.path()) else {
            return;
        };
        notice(&ui2, tr("Exporting…"));
        let ui = ui2.clone();
        let addresses = addresses.clone();
        glib::spawn_future_local(async move {
            // Заметки — с диска, как их записало окно: состояние окна
            // в другой поток не уходит.
            let done = off_main(move || {
                let store = Notes::open();
                let pages: Vec<Vec<&notes::Note>> = addresses
                    .iter()
                    .map(|address| store.of(address))
                    .filter(|page| !page.is_empty())
                    .collect();
                save::notes(&path, &pages, &store)
            })
            .await;
            match done {
                Ok(Ok(saved)) => {
                    let name = saved
                        .path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let mut said = lang::fill(tr("Notes exported as {name}"), &[("name", &name)]);
                    if saved.images > 0 {
                        said.push_str(" · ");
                        said.push_str(&trn("{n} picture", "{n} pictures", saved.images as u64));
                    }
                    notice(&ui, &said);
                }
                Ok(Err(error)) => {
                    notice(
                        &ui,
                        &lang::fill(
                            tr("Not exported: {why}"),
                            &[("why", describe(&error).headline)],
                        ),
                    );
                }
                Err(_) => notice(&ui, tr("Not exported: the write was interrupted")),
            }
        });
    });
}

/// Точка окна — над текстом, а не над полем заметок справа (#42): там
/// строка «продолжается» до карточки, и ближайшим знаком вышла бы
/// ссылка в конце строки.
fn in_text(view: &gtk::TextView, x: f64) -> bool {
    x < f64::from(view.width() - view.right_margin())
}

/// Заметка под точкой окна: нажатое отмеченное.
fn note_at<'a>(view: &gtk::TextView, notes: &'a [Noted], x: f64, y: f64) -> Option<&'a Noted> {
    if !in_text(view, x) {
        return None;
    }
    let (bx, by) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
    let (iter, _) = view.iter_at_position(bx, by)?;
    let offset = iter.offset();
    notes.iter().find(|note| {
        note.place
            .is_some_and(|(from, to)| offset >= from && offset < to)
    })
}

/// Выделенное — в заметку. `write` — спросить слова, иначе просто отметить.
fn mark_selection(ui: &Ui, state: &Rc<RefCell<State>>, id: u64, write: bool) {
    let Some(view) = view_of(state, id) else {
        return;
    };
    let buffer = view.buffer();
    let Some((from, to)) = buffer.selection_bounds() else {
        notice(ui, notes::Refusal::Empty.headline());
        return;
    };
    let page = {
        let mut borrowed = state.borrow_mut();
        borrowed.find(id).and_then(|tab| {
            let address = tab.progress.as_ref()?.address.clone();
            let title = tab
                .document
                .as_ref()
                .map(|document| document.title.clone())
                .unwrap_or_default();
            Some((address, title))
        })
    };
    let Some((address, title)) = page else {
        notice(ui, tr("Notes are kept for articles"));
        return;
    };
    let (start, end) = buffer.bounds();
    let text = buffer.slice(&start, &end, true);
    let (from, to) = (from.offset(), to.offset());
    let selection = match notes::select(&text, from as usize, to as usize) {
        Ok(selection) => selection,
        Err(refusal) => {
            notice(ui, refusal.headline());
            return;
        }
    };
    // Выделение снимаем: отмеченное видно своей подложкой.
    buffer.place_cursor(&buffer.iter_at_offset(to));
    // Поле заметок включено (#42), пусть пока и без карточек, — слова пишут
    // прямо в карточке на нём, как примечание в Word: пустая заметка встаёт
    // с курсором.
    let on_margin = write && article::margin_of(&view).is_some() && state.borrow().show_notes;
    if on_margin {
        let note = state.borrow_mut().notes.add(
            &address,
            &title,
            selection,
            "",
            store::Stamp::now(local_offset()),
        );
        gather_pictures(state, id);
        after_notes_with(ui, state, id, Some(note));
        return;
    }
    let keep = {
        let ui = ui.clone();
        let state = state.clone();
        move |words: String| {
            state.borrow_mut().notes.add(
                &address,
                &title,
                selection.clone(),
                &words,
                store::Stamp::now(local_offset()),
            );
            gather_pictures(&state, id);
            after_notes(&ui, &state, id);
            notice(
                &ui,
                if words.trim().is_empty() {
                    tr("Highlighted · it is on the shelf")
                } else {
                    tr("Note kept · it is on the shelf")
                },
            );
        }
    };
    if write {
        let place = range_rect(&view, to);
        ask_note_text(view.upcast_ref(), place, "", tr("Note"), keep);
    } else {
        keep(String::new());
    }
}

/// Где в окне конец отмеченного: туда встаёт окно со словами.
fn range_rect(view: &gtk::TextView, to: i32) -> gtk::gdk::Rectangle {
    let place = view.iter_location(&view.buffer().iter_at_offset(to));
    let (x, y) = view.buffer_to_window_coords(gtk::TextWindowType::Widget, place.x(), place.y());
    gtk::gdk::Rectangle::new(x, y, 1, place.height().max(1))
}

/// Спросить слова к заметке. Пустые — тоже ответ: заметка станет отметкой.
/// Окно — всплывающее у отмеченного, а не диалог посреди экрана: пишут
/// о том, что рядом. Ctrl+Enter — то же, что «Keep»; щелчок мимо — отмена.
fn ask_note_text(
    parent: &gtk::Widget,
    place: gtk::gdk::Rectangle,
    initial: &str,
    title: &str,
    done: impl Fn(String) + 'static,
) {
    let popover = gtk::Popover::new();
    popover.set_parent(parent);
    popover.set_pointing_to(Some(&place));
    let column = gtk::Box::new(gtk::Orientation::Vertical, 8);
    column.set_margin_top(4);
    column.set_margin_bottom(4);
    column.set_margin_start(4);
    column.set_margin_end(4);
    let heading = gtk::Label::builder().label(title).xalign(0.0).build();
    heading.add_css_class("dim-label");
    let field = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .top_margin(6)
        .bottom_margin(6)
        .left_margin(6)
        .right_margin(6)
        .build();
    field.buffer().set_text(initial);
    let scroller = gtk::ScrolledWindow::builder()
        .child(&field)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(72)
        .max_content_height(220)
        .propagate_natural_height(true)
        .build();
    scroller.add_css_class("frame");
    // Ширина — явно: без горизонтальной прокрутки `min_content_width`
    // не действует, и поле сжималось до пары слов.
    scroller.set_size_request(320, -1);
    let cancel = gtk::Button::with_label(tr("Cancel"));
    let keep = gtk::Button::with_label(tr("Keep"));
    keep.add_css_class("suggested-action");
    keep.set_tooltip_text(Some("Ctrl+Enter"));
    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    buttons.set_halign(gtk::Align::End);
    buttons.append(&cancel);
    buttons.append(&keep);
    column.append(&heading);
    column.append(&scroller);
    column.append(&buttons);
    popover.set_child(Some(&column));

    let done = Rc::new(done);
    {
        let popover = popover.clone();
        let field = field.clone();
        keep.connect_clicked(move |_| {
            let buffer = field.buffer();
            let words = buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), false)
                .to_string();
            popover.popdown();
            done(words);
        });
    }
    {
        let popover = popover.clone();
        cancel.connect_clicked(move |_| popover.popdown());
    }
    let keys = gtk::EventControllerKey::new();
    {
        let keep = keep.clone();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let enter = matches!(key, gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter);
            if enter && modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
                keep.emit_clicked();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    field.add_controller(keys);
    popover.connect_closed(|popover| {
        // Кнопка срабатывает после `closed`: снимаем на idle.
        let popover = popover.clone();
        glib::idle_add_local_once(move || popover.unparent());
    });
    popover.popup();
    field.grab_focus();
}

/// Что сделать с заметкой: переписать слова или убрать. `point` — где
/// щёлкнули по тексту; со строки полки меню встаёт у самой строки.
fn note_menu(
    ui: &Ui,
    state: &Rc<RefCell<State>>,
    id: u64,
    note: u64,
    parent: &gtk::Widget,
    point: Option<(f64, f64)>,
) {
    let Some(found) = state
        .borrow()
        .tabs
        .iter()
        .find(|tab| tab.id == id)
        .and_then(|tab| tab.notes.iter().find(|known| known.id == note).cloned())
    else {
        return;
    };
    let place = match point {
        Some((x, y)) => gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1),
        None => gtk::gdk::Rectangle::new(0, 0, parent.width().max(1), parent.height().max(1)),
    };
    let popover = gtk::Popover::new();
    popover.set_parent(parent);
    popover.set_pointing_to(Some(&place));
    let column = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let mut said = if found.text.is_empty() {
        format!("“{}”", found.quote)
    } else {
        found.text.clone()
    };
    if found.place.is_none() {
        said = lang::fill(tr("No longer on the page: {note}"), &[("note", &said)]);
    }
    let caption = gtk::Label::builder()
        .label(&said)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .max_width_chars(40)
        .margin_top(4)
        .margin_bottom(6)
        .margin_start(8)
        .margin_end(8)
        .build();
    if found.text.is_empty() {
        caption.add_css_class("dim-label");
    }
    column.append(&caption);
    let item = |label: &str| {
        let text = gtk::Label::builder().label(label).xalign(0.0).build();
        let button = gtk::Button::builder().child(&text).has_frame(false).build();
        column.append(&button);
        button
    };
    let edit = item(if found.text.is_empty() {
        tr("Add a note…")
    } else {
        tr("Edit the note…")
    });
    let picture = item(tr("Add a picture…"));
    let remove = item(tr("Remove"));
    popover.set_child(Some(&column));
    {
        let ui = ui.clone();
        let state = state.clone();
        let popover = popover.clone();
        picture.connect_clicked(move |_| {
            popover.popdown();
            pick_picture(&ui, &state, id, note);
        });
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        let popover = popover.clone();
        let parent = parent.clone();
        let words = found.text.clone();
        edit.connect_clicked(move |_| {
            popover.popdown();
            let ui = ui.clone();
            let state = state.clone();
            let title = if words.is_empty() {
                tr("Note")
            } else {
                tr("Edit the note")
            };
            ask_note_text(&parent, place, &words, title, move |words| {
                state.borrow_mut().notes.edit(note, &words);
                after_notes(&ui, &state, id);
            });
        });
    }
    {
        let ui = ui.clone();
        let state = state.clone();
        let popover = popover.clone();
        remove.connect_clicked(move |_| {
            popover.popdown();
            state.borrow_mut().notes.remove(note);
            after_notes(&ui, &state, id);
            notice(&ui, tr("Note removed"));
        });
    }
    popover.connect_closed(|popover| {
        let popover = popover.clone();
        glib::idle_add_local_once(move || popover.unparent());
    });
    popover.popup();
}

// ── поиск по странице ───────────────────────────────────────────────────────

/// Найти всё и встать на ближайшее совпадение.
///
/// `restart` значит «читатель поменял запрос»: тогда ищем от того места,
/// которое он видит, а не от начала документа.
fn find(ui: &Ui, state: &Rc<RefCell<State>>, needle: &str, restart: bool) {
    let Some(view) = current(ui, state) else {
        return;
    };
    let buffer = view.buffer();
    let (start, end) = buffer.bounds();
    buffer.remove_tag_by_name("found", &start, &end);
    buffer.remove_tag_by_name("here", &start, &end);

    let tables = current_tables(ui, state);
    let hits = if needle.is_empty() {
        Vec::new()
    } else {
        hits_of(&buffer, &tables, &current_formulas(ui, state), needle)
    };
    for hit in &hits {
        if let Hit::Text(from, to) = *hit {
            buffer.apply_tag_by_name(
                "found",
                &buffer.iter_at_offset(from),
                &buffer.iter_at_offset(to),
            );
        }
    }
    mark_cells(&tables, &hits, None);
    mark_formulas(ui, state, &hits, None);

    let at = if restart {
        first_visible(&view, &tables, &hits)
    } else {
        state.borrow().search.at.min(hits.len().saturating_sub(1))
    };
    {
        let mut borrowed = state.borrow_mut();
        borrowed.search.hits = hits;
        borrowed.search.at = at;
    }

    let empty = state.borrow().search.hits.is_empty();
    if empty && !needle.is_empty() {
        ui.needle.add_css_class("error");
        ui.tally.set_text(tr("no matches"));
    } else {
        ui.needle.remove_css_class("error");
        ui.tally.set_text("");
    }
    show_hit(ui, state, &view);
}

/// Шаг по совпадениям, по кругу: дойдя до низа, поиск начинает сверху.
fn step_hit(ui: &Ui, state: &Rc<RefCell<State>>, forward: bool) {
    let Some(view) = current(ui, state) else {
        return;
    };
    {
        let mut borrowed = state.borrow_mut();
        let total = borrowed.search.hits.len();
        if total == 0 {
            return;
        }
        let at = borrowed.search.at;
        borrowed.search.at = if forward {
            (at + 1) % total
        } else {
            (at + total - 1) % total
        };
    }
    show_hit(ui, state, &view);
}

/// Подсветить то совпадение, на котором стоим, и подвести к нему страницу.
fn show_hit(ui: &Ui, state: &Rc<RefCell<State>>, view: &gtk::TextView) {
    let buffer = view.buffer();
    let (start, end) = buffer.bounds();
    buffer.remove_tag_by_name("here", &start, &end);

    let (total, at, hit) = {
        let borrowed = state.borrow();
        (
            borrowed.search.hits.len(),
            borrowed.search.at,
            borrowed.search.hits.get(borrowed.search.at).copied(),
        )
    };
    let Some(hit) = hit else { return };

    ui.tally.set_text(&lang::fill(
        tr("{at} of {total}"),
        &[("at", &(at + 1).to_string()), ("total", &total.to_string())],
    ));
    let hits = state.borrow().search.hits.clone();
    let tables = current_tables(ui, state);
    mark_cells(&tables, &hits, Some(hit));
    mark_formulas(ui, state, &hits, Some(hit));
    // Треть экрана сверху: совпадение нужно видеть в контексте, а не в самом
    // верху окна.
    match hit {
        Hit::Text(from, to) => {
            buffer.apply_tag_by_name(
                "here",
                &buffer.iter_at_offset(from),
                &buffer.iter_at_offset(to),
            );
            scroll_to(view, from, 0.3);
        }
        Hit::Formula(at) => scroll_to(view, at, 0.3),
        Hit::Cell { table, cell, .. } => {
            let Some(table) = tables.get(table) else {
                return;
            };
            match table.cells.get(cell) {
                Some(label) => scroll_to_widget(view, label, table.at, 0.3),
                None => scroll_to(view, table.at, 0.3),
            }
        }
    }
}

/// Совпадения по порядку документа: в тексте буфера, в ячейках таблиц —
/// ячейки там, где знак их таблицы, — и в нарисованных формулах (#16):
/// формула находится по тому, что на ней видно (`math::seen`), и совпадение —
/// её знак целиком. Знак объекта в поиске по тексту не участвует, поэтому
/// с совпадением в тексте ни ячейка, ни формула место не делят.
fn hits_of(
    buffer: &gtk::TextBuffer,
    tables: &[TableCells],
    formulas: &[(i32, String)],
    needle: &str,
) -> Vec<Hit> {
    let (start, end) = buffer.bounds();
    // `slice`, а не `text`: `text` выкидывает знаки объектов, и после каждой
    // картинки или таблицы подсветка съезжала на знак влево. В срезе знак
    // остаётся, смещения совпадают с буфером, а `page::hits` его пропускает.
    let full = buffer.slice(&start, &end, true);
    let mut hits: Vec<Hit> = page::hits(&full, needle)
        .into_iter()
        .map(|(from, to)| Hit::Text(from as i32, to as i32))
        .collect();
    for (index, table) in tables.iter().enumerate() {
        for (number, label) in table.cells.iter().enumerate() {
            for (from, to) in page::hits(&label.text(), needle) {
                hits.push(Hit::Cell {
                    table: index,
                    cell: number,
                    from,
                    to,
                });
            }
        }
    }
    for (at, seen) in formulas {
        if !page::hits(seen, needle).is_empty() {
            hits.push(Hit::Formula(*at));
        }
    }
    // Порядок внутри одной таблицы — порядок, в котором ячейки добавлены:
    // сортировка устойчивая.
    hits.sort_by_key(|hit| hit.at(tables));
    hits
}

/// Подсветить найденные формулы: холст красит находку сам (`Formula::set_mark`),
/// фон тега под ним не виден.
fn mark_formulas(ui: &Ui, state: &Rc<RefCell<State>>, hits: &[Hit], here: Option<Hit>) {
    let Some(id) = current_id(ui, state) else {
        return;
    };
    let canvases: Vec<(Formula, i32)> = {
        let mut borrowed = state.borrow_mut();
        let Some(tab) = borrowed.find(id) else {
            return;
        };
        tab.shots
            .iter()
            .filter_map(|shot| match &shot.slot {
                Slot::Canvas(canvas, at) => Some((canvas.clone(), *at)),
                Slot::Frame(_) => None,
            })
            .collect()
    };
    for (canvas, at) in canvases {
        let hit = Hit::Formula(at);
        let mark = if here == Some(hit) {
            Some(rgba(FOUND_HERE))
        } else if hits.contains(&hit) {
            Some(rgba(FOUND))
        } else {
            None
        };
        canvas.set_mark(mark);
    }
}

/// Нарисованные формулы открытой вкладки: где их знак и что на них видно.
fn current_formulas(ui: &Ui, state: &Rc<RefCell<State>>) -> Vec<(i32, String)> {
    let Some(id) = current_id(ui, state) else {
        return Vec::new();
    };
    let mut borrowed = state.borrow_mut();
    let Some(tab) = borrowed.find(id) else {
        return Vec::new();
    };
    tab.shots
        .iter()
        .filter(|shot| matches!(shot.source, Source::Formula(_)))
        .filter_map(|shot| match &shot.slot {
            Slot::Canvas(_, at) => Some((*at, brevier::math::seen(&shot.alt))),
            _ => None,
        })
        .collect()
}

/// Таблицы открытой вкладки.
fn current_tables(ui: &Ui, state: &Rc<RefCell<State>>) -> Vec<TableCells> {
    let Some(id) = current_id(ui, state) else {
        return Vec::new();
    };
    state
        .borrow_mut()
        .find(id)
        .map(|tab| tab.tables.clone())
        .unwrap_or_default()
}

/// Подсветить найденное в ячейках таблиц — атрибутами Pango, теми же
/// цветами, что тег `found` и `here` в тексте. Атрибуты ложатся поверх
/// разметки ячейки, не вместо неё.
fn mark_cells(tables: &[TableCells], hits: &[Hit], here: Option<Hit>) {
    let mut lists: HashMap<(usize, usize), pango::AttrList> = HashMap::new();
    for hit in hits {
        let Hit::Cell {
            table,
            cell,
            from,
            to,
        } = *hit
        else {
            continue;
        };
        let Some(label) = tables.get(table).and_then(|table| table.cells.get(cell)) else {
            continue;
        };
        let text = label.text();
        let byte = |at: usize| {
            text.char_indices()
                .nth(at)
                .map_or(text.len(), |(byte, _)| byte) as u32
        };
        let (start, end) = (byte(from), byte(to));
        let background = if here == Some(*hit) {
            FOUND_HERE
        } else {
            FOUND
        };
        let list = lists.entry((table, cell)).or_default();
        for (hex, back) in [(background, true), (FOUND_INK, false)] {
            let [r, g, b] = rgb(hex);
            let (r, g, b) = (u16::from(r) * 257, u16::from(g) * 257, u16::from(b) * 257);
            let mut attribute = if back {
                pango::AttrColor::new_background(r, g, b)
            } else {
                pango::AttrColor::new_foreground(r, g, b)
            };
            attribute.set_start_index(start);
            attribute.set_end_index(end);
            list.insert(attribute);
        }
    }
    // Каждый раз — с исходной разметки. GTK 4.22, раскладывая метку,
    // вливает её атрибуты в список, разобранный из разметки, и снять их потом
    // нечем: ни `None`, ни пустой список, ни та же разметка ещё раз (её GTK
    // сравнивает со старой и не разбирает) — подсветка первой набранной буквы
    // висела до смены страницы. Пустая строка, а за ней разметка, разбирают
    // ячейку заново; ссылки живы — обработчик висит на самой метке.
    for (index, table) in tables.iter().enumerate() {
        for (number, label) in table.cells.iter().enumerate() {
            let list = lists.get(&(index, number));
            if list.is_none() && label.attributes().is_none() {
                continue;
            }
            if let Some(markup) = table.markup.get(number) {
                label.set_markup("");
                label.set_markup(markup);
            }
            label.set_attributes(list);
        }
    }
}

/// Подвести ячейку на долю высоты окна. Сначала — к самой таблице, меткой:
/// дальняя часть страницы ещё не разложена, и у ячейки там нет места, а
/// метка дождётся раскладки. Потом, кадр за кадром, — пока ячейка
/// не получит своё место: тогда к ней точно, если таблица выше экрана.
fn scroll_to_widget(view: &gtk::TextView, widget: &gtk::Label, table: i32, align: f64) {
    scroll_to(view, table, align);
    let widget = widget.clone();
    let left = Cell::new(SETTLE_FRAMES);
    view.add_tick_callback(move |view, _| {
        left.set(left.get().saturating_sub(1));
        let point = (widget.width() > 0)
            .then(|| widget.compute_point(view, &gtk::graphene::Point::new(0.0, 0.0)))
            .flatten();
        let (Some(point), Some(vertical)) = (point, view.vadjustment()) else {
            return if left.get() == 0 {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            };
        };
        let (_, y) = view.window_to_buffer_coords(
            gtk::TextWindowType::Widget,
            point.x() as i32,
            point.y() as i32,
        );
        let top = f64::from(y) - vertical.page_size() * align;
        vertical.set_value(top.clamp(vertical.lower(), vertical.upper() - vertical.page_size()));
        glib::ControlFlow::Break
    });
}

/// Первое совпадение, которое читатель уже видит или увидит ниже.
fn first_visible(view: &gtk::TextView, tables: &[TableCells], hits: &[Hit]) -> usize {
    let top = view.visible_rect();
    let offset = view
        .iter_at_location(top.x(), top.y())
        .map(|iter| iter.offset())
        .unwrap_or(0);
    hits.iter()
        .position(|hit| hit.at(tables) >= offset)
        .unwrap_or(0)
}

/// Ссылка в ячейке ведёт туда же, куда вела бы в тексте.
fn follow_cell_links(ui: &Ui, state: &Rc<RefCell<State>>, id: u64, cell: &gtk::Label) {
    let ui = ui.clone();
    let state = state.clone();
    cell.connect_activate_link(move |_, target| {
        let jumped = {
            let mut borrowed = state.borrow_mut();
            match borrowed.find(id) {
                Some(tab) => {
                    let here = tab.history.current().map(Address::display);
                    let view = tab.view.clone();
                    page::fragment_of(target, here.as_deref())
                        .is_some_and(|fragment| jump(&view, &tab.anchors, &fragment))
                }
                None => false,
            }
        };
        if !jumped && let Ok(address) = address::parse(target) {
            open(&ui, &state, id, address, true);
        }
        glib::Propagation::Stop
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_window_answers_about_itself_in_the_terminal() {
        assert!(matches!(answer(&args(&["--help"])), Some(Ok(_))));
        assert!(matches!(answer(&args(&["-V"])), Some(Ok(_))));
        // Адреса — не вопрос к программе, на них открывают вкладки.
        assert!(answer(&args(&["https://e.com/a", "gh:o/n"])).is_none());
        assert!(answer(&args(&[])).is_none());
        // А опечатка в ключе — не адрес: вкладка с «not a URL» врала бы
        // читателю про причину.
        assert!(matches!(answer(&args(&["--dark"])), Some(Err(_))));
    }
}
