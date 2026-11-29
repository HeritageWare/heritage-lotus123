//! Shared terminal and headless interaction for the 80×25 worksheet.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use heritage_dos_console::{
    Attr, COLS, CodePage, Color, ConsoleBackend, KeyCode, KeyEvent, ROWS, ScreenBuffer,
};

use crate::formula::CalcValue;
use crate::sheet::{
    Address, COLUMNS, CellContent, Format, MAX_DECIMALS, MAX_WIDTH, ROWS as SHEET_ROWS, Sheet,
};

const HEADING: usize = 3;
const FIRST_ROW: usize = HEADING + 1;
const STATUS: usize = ROWS - 1;
const VISIBLE_ROWS: u16 = (STATUS - FIRST_ROW) as u16;
const GUTTER: usize = 5;
const GRID_WIDTH: usize = COLS - GUTTER;
const ENTRY_LIMIT: usize = 512;

const TEXT: Attr = Attr::new(Color::LightGray, Color::Black);
const HEADER: Attr = Attr::new(Color::Black, Color::Cyan);
const SELECTED: Attr = Attr::new(Color::Black, Color::LightGray);
const INDICATOR: Attr = Attr::new(Color::Black, Color::LightCyan);
const ERROR: Attr = Attr::new(Color::White, Color::Red);

/// The interactive state shared by terminal sessions and scripted replay.
pub struct Session {
    sheet: Sheet,
    file: Option<PathBuf>,
    address: Address,
    left: u16,
    top: u16,
    menus: Vec<MenuCursor>,
    mode: Mode,
    notice: String,
    error: Option<String>,
    done: bool,
}

impl Session {
    pub fn new(sheet: Sheet, file: Option<PathBuf>) -> Self {
        Self {
            sheet,
            file,
            address: Address::default(),
            left: 0,
            top: 0,
            menus: Vec::new(),
            mode: Mode::Ready,
            notice: String::new(),
            error: None,
            done: false,
        }
    }

    pub fn run(&mut self, backend: &mut impl ConsoleBackend) -> io::Result<()> {
        backend.present(&self.screen())?;
        while !self.done {
            let Some(key) = backend.read_key(None)? else {
                break;
            };
            self.key(key);
            backend.present(&self.screen())?;
        }
        Ok(())
    }

    fn key(&mut self, key: KeyEvent) {
        if key.modifiers.ctrl && matches!(key.code, KeyCode::Char('c' | 'C')) {
            self.close_menu();
            self.error = None;
            self.done = true;
            return;
        }
        if key.modifiers.ctrl || key.modifiers.alt {
            return;
        }
        if self.error.is_some() {
            if matches!(key.code, KeyCode::Esc | KeyCode::Enter) {
                self.error = None;
            }
            return;
        }
        self.notice.clear();
        match std::mem::take(&mut self.mode) {
            Mode::Ready => self.ready_key(key.code),
            Mode::Menu => self.menu_key(key.code),
            Mode::Input(entry) => self.input_key(entry, key.code),
            Mode::Files(files) => self.files_key(files, key.code),
        }
    }

    fn ready_key(&mut self, code: KeyCode) {
        use KeyCode::*;

        match code {
            Up | Down | Left | Right | Home | PageUp | PageDown | Tab | BackTab => {
                self.navigate(code);
            }
            F(2) => {
                let content = self
                    .sheet
                    .cell(self.address)
                    .and_then(|cell| cell.content.as_ref());
                let (text, opaque) = match content {
                    Some(CellContent::Formula { source, .. }) if source.is_empty() => {
                        (String::new(), true)
                    }
                    Some(content) => (content.raw(), false),
                    None => (String::new(), false),
                };
                self.mode =
                    Mode::Input(Entry::new(Prompt::Cell(EntryMode::Edit { opaque }), &text));
            }
            F(9) => {
                self.sheet.calculate();
                self.notice = "CALC".to_owned();
            }
            Delete => self.sheet.erase_cell(self.address),
            Char('/') => {
                self.menus.push(MenuCursor::new(ROOT));
                self.mode = Mode::Menu;
            }
            Char(ch @ ('0'..='9' | '+' | '-' | '.' | '(' | '@')) => {
                self.mode =
                    Mode::Input(Entry::new(Prompt::Cell(EntryMode::Value), &ch.to_string()));
            }
            Char(ch) if ch.is_alphabetic() || matches!(ch, '\'' | '"' | '^') => {
                self.mode =
                    Mode::Input(Entry::new(Prompt::Cell(EntryMode::Label), &ch.to_string()));
            }
            _ => {}
        }
    }

    fn navigate(&mut self, code: KeyCode) {
        use KeyCode::*;

        let mut col = self.address.col();
        let mut row = self.address.row();
        match code {
            Up => row = row.saturating_sub(1),
            Down => row = (row + 1).min(SHEET_ROWS - 1),
            Left => col = col.saturating_sub(1),
            Right => col = (col + 1).min(COLUMNS - 1),
            Home => {
                col = 0;
                row = 0;
                self.left = 0;
                self.top = 0;
            }
            PageUp => {
                row = row.saturating_sub(VISIBLE_ROWS);
                self.top = self.top.saturating_sub(VISIBLE_ROWS);
            }
            PageDown => {
                row = (row + VISIBLE_ROWS).min(SHEET_ROWS - 1);
                self.top = (self.top + VISIBLE_ROWS).min(SHEET_ROWS - VISIBLE_ROWS);
            }
            Tab => {
                if let Some((last, _, _)) = self.visible_columns().last()
                    && last + 1 < COLUMNS
                {
                    col = last + 1;
                    self.left = col;
                }
            }
            BackTab => {
                let mut width = 0;
                while self.left > 0 {
                    let next = usize::from(self.sheet.column_width(self.left - 1));
                    if width + next > GRID_WIDTH {
                        break;
                    }
                    width += next;
                    self.left -= 1;
                }
                col = self.left;
            }
            _ => return,
        }
        self.select(Address::new(col, row).unwrap());
    }

    fn select(&mut self, address: Address) {
        self.address = address;
        self.left = self.left.min(address.col());
        let width = (self.left..=address.col())
            .map(|col| usize::from(self.sheet.column_width(col)))
            .sum::<usize>();
        let mut width = width;
        while width > GRID_WIDTH {
            width -= usize::from(self.sheet.column_width(self.left));
            self.left += 1;
        }
        self.top = self.top.clamp(
            (address.row() + 1).saturating_sub(VISIBLE_ROWS),
            address.row(),
        );
    }

    fn visible_columns(&self) -> impl Iterator<Item = (u16, usize, usize)> {
        (self.left..COLUMNS).scan(GUTTER, |left, col| {
            let width = usize::from(self.sheet.column_width(col));
            let start = *left;
            *left += width;
            (*left <= COLS).then_some((col, start, width))
        })
    }

    fn menu_key(&mut self, code: KeyCode) {
        self.mode = Mode::Menu;
        let menu = self.menus.last_mut().unwrap();
        match code {
            KeyCode::Left => {
                menu.selected = (menu.selected + menu.items.len() - 1) % menu.items.len()
            }
            KeyCode::Right => menu.selected = (menu.selected + 1) % menu.items.len(),
            KeyCode::Enter => self.choose_menu_item(),
            KeyCode::Esc => {
                self.menus.pop();
                if self.menus.is_empty() {
                    self.mode = Mode::Ready;
                }
            }
            KeyCode::Char(ch) if ch.is_ascii_alphabetic() => {
                if let Some(index) = menu
                    .items
                    .iter()
                    .position(|item| item.name.as_bytes()[0].eq_ignore_ascii_case(&(ch as u8)))
                {
                    menu.selected = index;
                    self.choose_menu_item();
                }
            }
            _ => {}
        }
    }

    fn choose_menu_item(&mut self) {
        let menu = self.menus.last().unwrap();
        let item = menu.items[menu.selected];
        match item.action {
            Action::Submenu(items) => self.menus.push(MenuCursor::new(items)),
            Action::Prompt(prompt) => {
                let text = match prompt {
                    Prompt::Width { global: false } => {
                        self.sheet.column_width(self.address.col()).to_string()
                    }
                    Prompt::Width { global: true } => "9".to_owned(),
                    Prompt::Decimals(format) => format
                        .precision(self.sheet.cell(self.address).map(|cell| cell.format))
                        .to_string(),
                    _ => String::new(),
                };
                let mut entry = Entry::new(prompt, &text);
                entry.replace_on_type = !text.is_empty();
                self.mode = Mode::Input(entry);
            }
            Action::Files(retrieve) => match FilePicker::open(retrieve) {
                Ok(files) => self.mode = Mode::Files(files),
                Err(error) => self.error = Some(format!("Cannot list WK1 files. {error}")),
            },
            Action::EraseCell => {
                self.sheet.erase_cell(self.address);
                self.close_menu();
            }
            Action::EraseSheet => {
                self.sheet.erase_all();
                self.file = None;
                self.navigate(KeyCode::Home);
                self.close_menu();
            }
            Action::FormatGeneral => {
                self.sheet.set_format(self.address, Format::General);
                self.close_menu();
            }
            Action::AlignLabel(prefix) => {
                self.sheet.align_label(self.address, prefix);
                self.close_menu();
            }
            Action::Cancel => self.close_menu(),
            Action::Quit => {
                self.close_menu();
                self.done = true;
            }
            Action::Unavailable => {
                self.notice = format!("{} is unavailable in v0.1", item.name);
                self.close_menu();
            }
        }
    }

    fn close_menu(&mut self) {
        self.menus.clear();
        self.mode = Mode::Ready;
    }

    fn input_key(&mut self, mut entry: Entry, code: KeyCode) {
        use KeyCode::*;

        if code == Esc {
            if !self.menus.is_empty() {
                self.mode = Mode::Menu;
            }
            return;
        }

        let arrow = matches!(code, Up | Down | Left | Right);
        let enter = code == Enter || (arrow && entry.prompt.is_new_cell());
        if enter {
            match self.submit(&entry) {
                Ok(()) => {
                    self.close_menu();
                    if arrow {
                        self.navigate(code);
                    }
                    return;
                }
                Err(error) => self.error = Some(error),
            }
        } else {
            entry.edit(code);
        }
        self.mode = Mode::Input(entry);
    }

    fn submit(&mut self, entry: &Entry) -> Result<(), String> {
        let text = entry.text.iter().collect::<String>();
        match entry.prompt {
            Prompt::Cell(mode) => {
                if matches!(mode, EntryMode::Edit { .. }) && !entry.changed {
                    return Ok(());
                }
                if text.is_empty() {
                    if !matches!(mode, EntryMode::Edit { opaque: true }) {
                        self.sheet.erase_cell(self.address);
                    }
                } else {
                    self.sheet
                        .enter(self.address, &text)
                        .map_err(|error| error.to_string())?;
                }
            }
            Prompt::Width { global } => {
                let width = text
                    .trim()
                    .parse::<u8>()
                    .ok()
                    .filter(|w| (1..=MAX_WIDTH).contains(w))
                    .ok_or_else(|| format!("Enter a column width from 1 to {MAX_WIDTH}"))?;
                if global {
                    self.sheet.set_global_width(width);
                } else {
                    self.sheet.set_column_width(self.address.col(), width);
                }
                self.select(self.address);
            }
            Prompt::Decimals(format) => {
                let decimals = text
                    .trim()
                    .parse::<u8>()
                    .ok()
                    .filter(|n| *n <= MAX_DECIMALS)
                    .ok_or_else(|| format!("Enter a decimal count from 0 to {MAX_DECIMALS}"))?;
                self.sheet.set_format(self.address, format.format(decimals));
            }
            Prompt::Transfer { moving } => {
                let target = Address::parse(&text)
                    .ok_or_else(|| "Enter a cell from A1 to IV8192".to_owned())?;
                self.sheet
                    .transfer(self.address, target, moving)
                    .map_err(|error| error.to_string())?;
                self.select(target);
            }
        }
        Ok(())
    }

    fn files_key(&mut self, mut files: FilePicker, code: KeyCode) {
        use KeyCode::*;

        match code {
            Esc => {
                self.mode = Mode::Menu;
                return;
            }
            Enter if files.retrieve => {
                if let Some(path) = files.paths.get(files.selected) {
                    match Sheet::load(path) {
                        Ok(sheet) => {
                            self.sheet = sheet;
                            self.file = Some(path.clone());
                            self.navigate(Home);
                            self.close_menu();
                            return;
                        }
                        Err(error) => {
                            self.error =
                                Some(format!("Cannot retrieve {}. {error}", filename(path)));
                        }
                    }
                }
            }
            Up => files.selected = files.selected.saturating_sub(1),
            Down => files.selected = (files.selected + 1).min(files.last()),
            Home => files.selected = 0,
            End => files.selected = files.last(),
            PageUp => files.selected = files.selected.saturating_sub(usize::from(VISIBLE_ROWS)),
            PageDown => {
                files.selected = (files.selected + usize::from(VISIBLE_ROWS)).min(files.last())
            }
            _ => {}
        }
        files.top = files.top.clamp(
            (files.selected + 1).saturating_sub(usize::from(VISIBLE_ROWS)),
            files.selected,
        );
        self.mode = Mode::Files(files);
    }

    fn screen(&self) -> ScreenBuffer {
        let mut screen = ScreenBuffer::new(CodePage::Cp437);
        screen.clear(TEXT);
        self.draw_status(&mut screen);
        self.draw_control_panel(&mut screen);
        if let Mode::Files(files) = &self.mode {
            files.draw(&mut screen);
        } else {
            self.draw_grid(&mut screen);
        }
        screen.set_cursor_visible(false);
        if let Mode::Input(entry) = &self.mode
            && self.error.is_none()
        {
            entry.draw(&mut screen);
        }
        screen
    }

    fn draw_control_panel(&self, screen: &mut ScreenBuffer) {
        const WIDTH_AT: usize = 63;
        let mode = if self.error.is_some() {
            "ERROR"
        } else {
            match &self.mode {
                Mode::Ready => "READY",
                Mode::Menu => "MENU",
                Mode::Input(entry) => entry.prompt.mode(),
                Mode::Files(_) => "FILES",
            }
        };
        let cell = self.sheet.cell(self.address);
        let content = cell
            .and_then(|cell| cell.content.as_ref())
            .map_or_else(String::new, CellContent::raw);
        let format = cell.map_or(Format::General, |cell| cell.format);
        let mut readout = format!("{}:", self.address);
        if format != Format::General {
            readout.push_str(&format!(" ({})", format.indicator()));
        }
        if !content.is_empty() {
            readout.push(' ');
            readout.push_str(&content);
        }
        let readout = readout.chars().take(WIDTH_AT - 1).collect::<String>();
        screen.write_str(0, 0, &readout, TEXT);
        screen.write_str(
            0,
            WIDTH_AT,
            &format!("Width {}", self.sheet.column_width(self.address.col())),
            TEXT,
        );
        screen.write_str(
            0,
            COLS - mode.len(),
            mode,
            if self.error.is_some() {
                ERROR
            } else {
                INDICATOR
            },
        );

        match &self.mode {
            Mode::Menu => self.menus.last().unwrap().draw(screen),
            Mode::Files(files) => {
                let help = if files.retrieve {
                    "Select a WK1 worksheet to retrieve with Enter. Esc returns to File."
                } else {
                    "WK1 worksheets in the current directory. Esc returns to File."
                };
                screen.write_str(2, 0, help, TEXT);
            }
            _ => {}
        }
    }

    fn draw_grid(&self, screen: &mut ScreenBuffer) {
        screen.clear_region(HEADING, 0, HEADING, COLS - 1, HEADER);
        screen.clear_region(FIRST_ROW, 0, STATUS - 1, GUTTER - 1, HEADER);

        for offset in 0..VISIBLE_ROWS {
            let row = self.top + offset;
            screen.write_str(
                FIRST_ROW + usize::from(offset),
                0,
                &format!("{:>4}", row + 1),
                HEADER,
            );
        }

        for (col, start, width) in self.visible_columns() {
            let heading = Address::new(col, 0).unwrap().column_name();
            let heading: String = heading.chars().take(width).collect();
            screen.write_str(
                HEADING,
                start + (width - heading.len()) / 2,
                &heading,
                HEADER,
            );
            for offset in 0..VISIBLE_ROWS {
                let address = Address::new(col, self.top + offset).unwrap();
                let row = FIRST_ROW + usize::from(offset);
                let attr = if address == self.address {
                    screen.clear_region(row, start, row, start + width - 1, SELECTED);
                    screen.set_cursor(row, start);
                    SELECTED
                } else {
                    TEXT
                };
                if let Some(cell) = self.sheet.cell(address)
                    && let Some(content) = &cell.content
                {
                    let (text, padding) = match content {
                        CellContent::Label { prefix, text } => {
                            let text = text.chars().take(width).collect::<String>();
                            let spare = width - text.chars().count();
                            let padding = match prefix {
                                '"' => spare,
                                '^' => spare / 2,
                                _ => 0,
                            };
                            (text, padding)
                        }
                        CellContent::Number(n) => {
                            numeric(cell.format, CalcValue::Number(*n), width)
                        }
                        CellContent::Formula { cached, .. } => numeric(cell.format, *cached, width),
                    };
                    screen.write_str(row, start + padding, &text, attr);
                }
            }
        }
    }

    fn draw_status(&self, screen: &mut ScreenBuffer) {
        screen.clear_region(STATUS, 0, STATUS, COLS - 1, HEADER);
        let name = self.file.as_deref().map_or("Untitled".into(), filename);
        let message = self.error.as_deref().unwrap_or(&self.notice);
        let circular = if self.sheet.is_circular() {
            "  CIRC"
        } else {
            ""
        };
        if message.is_empty() {
            let name = name.chars().take(COLS - circular.len()).collect::<String>();
            screen.write_str(STATUS, 0, &format!("{name}{circular}"), HEADER);
        } else {
            let name = name.chars().take(23).collect::<String>();
            screen.write_str(STATUS, 0, &format!("{name}{circular}  {message}"), HEADER);
        }
    }
}

fn numeric(format: Format, value: CalcValue, width: usize) -> (String, usize) {
    let text = format.display(value);
    if text.len() <= width {
        let padding = width - text.len();
        (text, padding)
    } else {
        ("*".repeat(width), 0)
    }
}

fn filename(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
}

#[derive(Default)]
enum Mode {
    #[default]
    Ready,
    Menu,
    Input(Entry),
    Files(FilePicker),
}

#[derive(Clone, Copy)]
enum EntryMode {
    Value,
    Label,
    Edit { opaque: bool },
}

#[derive(Clone, Copy)]
enum Prompt {
    Cell(EntryMode),
    Width { global: bool },
    Decimals(DecimalFormat),
    Transfer { moving: bool },
}

impl Prompt {
    fn is_new_cell(self) -> bool {
        matches!(self, Self::Cell(EntryMode::Value | EntryMode::Label))
    }

    fn mode(self) -> &'static str {
        match self {
            Self::Cell(EntryMode::Edit { .. }) => "EDIT",
            Self::Cell(EntryMode::Label) => "LABEL",
            _ => "VALUE",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::Cell(EntryMode::Edit { opaque: true }) => {
                "Imported formula cache. Type a replacement, or press Esc to cancel."
            }
            Self::Cell(EntryMode::Edit { opaque: false }) => {
                "Edit cell contents. Enter accepts, Esc cancels."
            }
            Self::Cell(_) => "Enter or an arrow key accepts, Esc cancels.",
            Self::Width { global: false } => {
                "Set column width (1 to 75). Enter accepts, Esc cancels."
            }
            Self::Width { global: true } => {
                "Set all column widths (1 to 75). Enter accepts, Esc cancels."
            }
            Self::Decimals(_) => "Number of decimal places (0 to 15). Enter accepts, Esc cancels.",
            Self::Transfer { moving: false } => "Copy to which cell? Enter a destination address.",
            Self::Transfer { moving: true } => "Move to which cell? Enter a destination address.",
        }
    }
}

#[derive(Clone, Copy)]
enum DecimalFormat {
    Fixed,
    Currency,
    Percent,
}

impl DecimalFormat {
    fn precision(self, format: Option<Format>) -> u8 {
        match (self, format) {
            (Self::Fixed, Some(Format::Fixed(n)))
            | (Self::Currency, Some(Format::Currency(n)))
            | (Self::Percent, Some(Format::Percent(n))) => n,
            _ => 2,
        }
    }

    fn format(self, decimals: u8) -> Format {
        match self {
            Self::Fixed => Format::Fixed(decimals),
            Self::Currency => Format::Currency(decimals),
            Self::Percent => Format::Percent(decimals),
        }
    }
}

struct Entry {
    prompt: Prompt,
    text: Vec<char>,
    cursor: usize,
    replace_on_type: bool,
    changed: bool,
}

impl Entry {
    fn new(prompt: Prompt, text: &str) -> Self {
        let text: Vec<_> = text.chars().collect();
        let cursor = text.len();
        Self {
            prompt,
            text,
            cursor,
            replace_on_type: false,
            changed: false,
        }
    }

    fn edit(&mut self, code: KeyCode) {
        use KeyCode::*;

        match code {
            Char(ch) if !ch.is_control() => {
                if self.replace_on_type {
                    self.text.clear();
                    self.cursor = 0;
                }
                if self.text.len() < ENTRY_LIMIT {
                    self.text.insert(self.cursor, ch);
                    self.cursor += 1;
                    self.changed = true;
                }
            }
            Left => self.cursor = self.cursor.saturating_sub(1),
            Right => self.cursor = (self.cursor + 1).min(self.text.len()),
            Home => self.cursor = 0,
            End => self.cursor = self.text.len(),
            Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.text.remove(self.cursor);
                self.changed = true;
            }
            Delete if self.cursor < self.text.len() => {
                self.text.remove(self.cursor);
                self.changed = true;
            }
            _ => return,
        }
        self.replace_on_type = false;
    }

    fn draw(&self, screen: &mut ScreenBuffer) {
        let start = self.cursor.saturating_sub(COLS - 1);
        let text = self.text.iter().skip(start).take(COLS).collect::<String>();
        screen.write_str(1, 0, &text, TEXT);
        screen.write_str(2, 0, self.prompt.help(), TEXT);
        screen.set_cursor(1, self.cursor - start);
        screen.set_cursor_visible(true);
    }
}

struct FilePicker {
    retrieve: bool,
    paths: Vec<PathBuf>,
    selected: usize,
    top: usize,
}

impl FilePicker {
    fn open(retrieve: bool) -> io::Result<Self> {
        let mut paths = Vec::new();
        for item in fs::read_dir(".")? {
            let path = item?.path();
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(OsStr::new("wk1")))
                && path.is_file()
            {
                paths.push(path);
            }
        }
        paths.sort_unstable();
        Ok(Self {
            retrieve,
            paths,
            selected: 0,
            top: 0,
        })
    }

    fn last(&self) -> usize {
        self.paths.len().saturating_sub(1)
    }

    fn draw(&self, screen: &mut ScreenBuffer) {
        screen.clear_region(HEADING, 0, HEADING, COLS - 1, HEADER);
        screen.write_str(HEADING, 0, "WK1 files", HEADER);
        if self.paths.is_empty() {
            screen.write_str(FIRST_ROW, 0, "No WK1 files in the current directory", TEXT);
        }
        for (index, path) in self
            .paths
            .iter()
            .enumerate()
            .skip(self.top)
            .take(usize::from(VISIBLE_ROWS))
        {
            let row = FIRST_ROW + index - self.top;
            let attr = if index == self.selected {
                screen.clear_region(row, 0, row, COLS - 1, SELECTED);
                screen.set_cursor(row, 0);
                SELECTED
            } else {
                TEXT
            };
            screen.write_str(row, 0, &filename(path), attr);
        }
    }
}

#[derive(Clone, Copy)]
enum Action {
    Submenu(&'static [MenuItem]),
    Prompt(Prompt),
    Files(bool),
    EraseCell,
    EraseSheet,
    FormatGeneral,
    AlignLabel(char),
    Cancel,
    Quit,
    Unavailable,
}

#[derive(Clone, Copy)]
struct MenuItem {
    name: &'static str,
    help: &'static str,
    action: Action,
}

impl MenuItem {
    const fn new(name: &'static str, help: &'static str, action: Action) -> Self {
        Self { name, help, action }
    }

    const fn unavailable(name: &'static str) -> Self {
        Self::new(name, "Unavailable in v0.1", Action::Unavailable)
    }
}

struct MenuCursor {
    items: &'static [MenuItem],
    selected: usize,
}

impl MenuCursor {
    fn new(items: &'static [MenuItem]) -> Self {
        Self { items, selected: 0 }
    }

    fn draw(&self, screen: &mut ScreenBuffer) {
        let mut col = 0;
        for (index, item) in self.items.iter().enumerate() {
            let attr = if index == self.selected {
                SELECTED
            } else {
                TEXT
            };
            screen.write_str(1, col, item.name, attr);
            col += item.name.len() + 2;
        }
        screen.write_str(2, 0, self.items[self.selected].help, TEXT);
    }
}

const ROOT: &[MenuItem] = &[
    MenuItem::new(
        "Worksheet",
        "Column  Global  Erase",
        Action::Submenu(WORKSHEET),
    ),
    MenuItem::new("Range", "Erase  Format  Label", Action::Submenu(RANGE)),
    MenuItem::new(
        "Copy",
        "Copy the current cell to a destination.",
        Action::Prompt(Prompt::Transfer { moving: false }),
    ),
    MenuItem::new(
        "Move",
        "Move the current cell to a destination.",
        Action::Prompt(Prompt::Transfer { moving: true }),
    ),
    MenuItem::new(
        "File",
        "Retrieve  Save  Combine  Extract  List  Delete",
        Action::Submenu(FILE),
    ),
    MenuItem::new("Print", "Printer  File  Quit", Action::Submenu(PRINT)),
    MenuItem::new(
        "Graph",
        "Type  X  A  B  C  D  E  F  Reset  View  Save  Options  Name  Quit",
        Action::Submenu(GRAPH),
    ),
    MenuItem::new(
        "Data",
        "Query  Sort  Table  Distribution  Fill  Matrix  Parse",
        Action::Submenu(DATA),
    ),
    MenuItem::new(
        "System",
        "Access DOS system commands.",
        Action::Submenu(SYSTEM),
    ),
    MenuItem::new("Quit", "Quit the worksheet session.", Action::Submenu(QUIT)),
];

const WORKSHEET: &[MenuItem] = &[
    MenuItem::new(
        "Column",
        "Set-Width",
        Action::Submenu(&[MenuItem::new(
            "Set-Width",
            "Set the active column width.",
            Action::Prompt(Prompt::Width { global: false }),
        )]),
    ),
    MenuItem::new(
        "Global",
        "Column-Width",
        Action::Submenu(&[MenuItem::new(
            "Column-Width",
            "Set the width of all columns.",
            Action::Prompt(Prompt::Width { global: true }),
        )]),
    ),
    MenuItem::new(
        "Erase",
        "Erase the worksheet.",
        Action::Submenu(&[
            MenuItem::new("No", "Keep the worksheet.", Action::Cancel),
            MenuItem::new(
                "Yes",
                "Erase all cells and reset the worksheet.",
                Action::EraseSheet,
            ),
        ]),
    ),
];

const RANGE: &[MenuItem] = &[
    MenuItem::new("Erase", "Erase the active cell.", Action::EraseCell),
    MenuItem::new(
        "Format",
        "Fixed  General  Currency  Percent",
        Action::Submenu(&[
            MenuItem::new(
                "Fixed",
                "Use fixed decimal places.",
                Action::Prompt(Prompt::Decimals(DecimalFormat::Fixed)),
            ),
            MenuItem::new(
                "General",
                "Use the general number format.",
                Action::FormatGeneral,
            ),
            MenuItem::new(
                "Currency",
                "Display a currency symbol and decimal places.",
                Action::Prompt(Prompt::Decimals(DecimalFormat::Currency)),
            ),
            MenuItem::new(
                "Percent",
                "Display the number as a percentage.",
                Action::Prompt(Prompt::Decimals(DecimalFormat::Percent)),
            ),
        ]),
    ),
    MenuItem::new(
        "Label",
        "Left  Right  Center",
        Action::Submenu(&[
            MenuItem::new(
                "Left",
                "Align the active label on the left.",
                Action::AlignLabel('\''),
            ),
            MenuItem::new(
                "Right",
                "Align the active label on the right.",
                Action::AlignLabel('"'),
            ),
            MenuItem::new(
                "Center",
                "Center the active label.",
                Action::AlignLabel('^'),
            ),
        ]),
    ),
];

const FILE: &[MenuItem] = &[
    MenuItem::new(
        "Retrieve",
        "Load a WK1 worksheet from the current directory.",
        Action::Files(true),
    ),
    MenuItem::unavailable("Save"),
    MenuItem::unavailable("Combine"),
    MenuItem::unavailable("Extract"),
    MenuItem::new(
        "List",
        "List WK1 worksheets in the current directory.",
        Action::Files(false),
    ),
    MenuItem::unavailable("Delete"),
];

const PRINT: &[MenuItem] = &[
    MenuItem::new(
        "Printer",
        "Range  Line  Page  Options  Go  Quit",
        Action::Submenu(PRINT_TARGET),
    ),
    MenuItem::new(
        "File",
        "Range  Line  Page  Options  Go  Quit",
        Action::Submenu(PRINT_TARGET),
    ),
    MenuItem::new("Quit", "Return to the worksheet.", Action::Cancel),
];

const PRINT_TARGET: &[MenuItem] = &[
    MenuItem::unavailable("Range"),
    MenuItem::unavailable("Line"),
    MenuItem::unavailable("Page"),
    MenuItem::unavailable("Options"),
    MenuItem::unavailable("Go"),
    MenuItem::new("Quit", "Return to the worksheet.", Action::Cancel),
];

const GRAPH: &[MenuItem] = &[
    MenuItem::unavailable("Type"),
    MenuItem::unavailable("X"),
    MenuItem::unavailable("A"),
    MenuItem::unavailable("B"),
    MenuItem::unavailable("C"),
    MenuItem::unavailable("D"),
    MenuItem::unavailable("E"),
    MenuItem::unavailable("F"),
    MenuItem::unavailable("Reset"),
    MenuItem::unavailable("View"),
    MenuItem::unavailable("Save"),
    MenuItem::unavailable("Options"),
    MenuItem::unavailable("Name"),
    MenuItem::new("Quit", "Return to the worksheet.", Action::Cancel),
];

const DATA: &[MenuItem] = &[
    MenuItem::unavailable("Query"),
    MenuItem::unavailable("Sort"),
    MenuItem::unavailable("Table"),
    MenuItem::unavailable("Distribution"),
    MenuItem::unavailable("Fill"),
    MenuItem::unavailable("Matrix"),
    MenuItem::unavailable("Parse"),
];

const SYSTEM: &[MenuItem] = &[MenuItem::unavailable("DOS")];

const QUIT: &[MenuItem] = &[
    MenuItem::new("No", "Return to the worksheet.", Action::Cancel),
    MenuItem::new("Yes", "Exit Lotus 1-2-3.", Action::Quit),
];
