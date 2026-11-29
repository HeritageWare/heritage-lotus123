//! Shared terminal and headless interaction for the 80×25 worksheet.

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};

use heritage_dos_console::{
    Attr, COLS, CodePage, Color, ConsoleBackend, KeyCode, KeyEvent, ROWS, ScreenBuffer,
};

use crate::formula::CalcValue;
use crate::print::{Margin, PrintFile, PrintSettings};
use crate::query::Query;
use crate::sheet::{
    Address, COLUMNS, CellContent, CellRange, CombineMode, Format, MAX_DECIMALS, MAX_WIDTH,
    ROWS as SHEET_ROWS, Recalculation, Sheet, WorksheetTitles, XtractMode, range_name,
};

mod graph;
mod worksheet_macro;
use graph::{GraphSettings, GraphTitle, GraphType};
use worksheet_macro::MacroRun;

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
    pending_save: Option<WorksheetSave>,
    modified: bool,
    address: Address,
    range_anchor: Option<Address>,
    left: u16,
    top: u16,
    menus: Vec<MenuCursor>,
    mode: Mode,
    notice: String,
    error: Option<String>,
    sort: SortSettings,
    query: Query,
    graph: GraphSettings,
    macro_run: Option<MacroRun>,
    print: PrintSettings,
    print_file: Option<PrintFile>,
    done: bool,
}

impl Session {
    pub fn new(sheet: Sheet, file: Option<PathBuf>) -> Self {
        let mut session = Self {
            sheet,
            file,
            pending_save: None,
            modified: false,
            address: Address::default(),
            range_anchor: None,
            left: 0,
            top: 0,
            menus: Vec::new(),
            mode: Mode::Ready,
            notice: String::new(),
            error: None,
            sort: SortSettings::default(),
            query: Query::default(),
            graph: GraphSettings::default(),
            macro_run: None,
            print: PrintSettings::default(),
            print_file: None,
            done: false,
        };
        session.navigate(KeyCode::Home);
        session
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
        if matches!(self.mode, Mode::Graph) {
            self.close_menu();
            return;
        }
        if key.modifiers.ctrl && matches!(key.code, KeyCode::Char('c' | 'C')) {
            self.close_menu();
            self.error = None;
            self.done = true;
            return;
        }
        if key.modifiers.ctrl {
            return;
        }
        if self.error.is_some() {
            if matches!(key.code, KeyCode::Esc | KeyCode::Enter) {
                self.error = None;
            }
            return;
        }
        if key.modifiers.alt {
            if matches!(self.mode, Mode::Ready)
                && let KeyCode::Char(ch) = key.code
                && ch.is_ascii_alphabetic()
            {
                self.notice.clear();
                self.start_macro(ch);
            }
            return;
        }
        self.notice.clear();
        if key.modifiers.shift
            && is_arrow(key.code)
            && matches!(self.mode, Mode::Ready | Mode::Menu)
        {
            self.range_anchor.get_or_insert(self.address);
            self.navigate(key.code);
            return;
        }
        match std::mem::take(&mut self.mode) {
            Mode::Ready => self.ready_key(key.code),
            Mode::Menu => self.menu_key(key.code),
            Mode::Input(entry) => self.input_key(entry, key.code),
            Mode::Files(files) => self.files_key(files, key.code),
            Mode::QueryFind(results) => self.query_find_key(results, key.code),
            Mode::Graph => unreachable!(),
        }
    }

    fn ready_key(&mut self, code: KeyCode) {
        use KeyCode::*;

        match code {
            Up | Down | Left | Right | Home | PageUp | PageDown | Tab | BackTab => {
                self.range_anchor = None;
                self.navigate(code);
            }
            F(2) => {
                self.range_anchor = None;
                let content = self
                    .sheet
                    .cell(self.address)
                    .and_then(|cell| cell.content.as_ref());
                let (text, opaque, formula) = match content {
                    Some(CellContent::Formula { source, .. }) if source.is_empty() => {
                        (String::new(), true, false)
                    }
                    Some(content @ CellContent::Formula { .. }) => (content.raw(), false, true),
                    Some(content) => (content.raw(), false, false),
                    None => (String::new(), false, false),
                };
                self.mode = Mode::Input(Entry::new(
                    Prompt::Cell(EntryMode::Edit { opaque, formula }),
                    &text,
                ));
            }
            F(9) => {
                self.modified |= self.sheet.calculation_pending();
                self.sheet.calculate();
                if self.sheet.recalculation() == Recalculation::Automatic {
                    self.notice = "CALC".to_owned();
                }
            }
            F(10) => self.mode = Mode::Graph,
            Esc => self.range_anchor = None,
            Delete => {
                self.modified |= self.sheet.cell(self.address).is_some();
                self.sheet.erase_cell(self.address);
                self.range_anchor = None;
            }
            Char('/') => {
                self.menus.push(MenuCursor::new(ROOT));
                self.mode = Mode::Menu;
            }
            Char(ch @ ('0'..='9' | '+' | '-' | '.' | '(' | '@')) => {
                self.range_anchor = None;
                self.mode =
                    Mode::Input(Entry::new(Prompt::Cell(EntryMode::Value), &ch.to_string()));
            }
            Char(ch) if ch.is_alphabetic() || matches!(ch, '\'' | '"' | '^' | '<' | '>' | '=') => {
                self.range_anchor = None;
                self.mode =
                    Mode::Input(Entry::new(Prompt::Cell(EntryMode::Label), &ch.to_string()));
            }
            _ => {}
        }
    }

    fn active_range(&self) -> CellRange {
        CellRange::new(self.range_anchor.unwrap_or(self.address), self.address)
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
                col = self.sheet.titles.columns.end;
                row = self.sheet.titles.rows.end;
                self.left = col;
                self.top = row;
            }
            PageUp => {
                let page = self.scrollable_rows();
                row = row.saturating_sub(page);
                self.top = self.top.saturating_sub(page);
            }
            PageDown => {
                let page = self.scrollable_rows();
                row = (row + page).min(SHEET_ROWS - 1);
                self.top = (self.top + page).min(SHEET_ROWS - page);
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
                let mut width = self.title_width();
                while let Some(previous) = (0..self.left)
                    .rev()
                    .find(|col| !self.sheet.titles.columns.contains(col))
                {
                    let next = usize::from(self.sheet.column_width(previous));
                    if width + next > GRID_WIDTH {
                        break;
                    }
                    width += next;
                    self.left = previous;
                }
                col = self.left;
            }
            _ => return,
        }
        self.select(Address::new(col, row).unwrap());
    }

    fn select(&mut self, address: Address) {
        self.address = address;
        let col = address.col();
        let selected_width = if self.sheet.titles.columns.contains(&col) {
            0
        } else {
            usize::from(self.sheet.column_width(col))
        };
        if self.title_width() + selected_width > GRID_WIDTH {
            self.sheet.titles.columns = 0..0;
        }
        if self.sheet.titles.rows.len() >= usize::from(VISIBLE_ROWS) {
            self.sheet.titles.rows = 0..0;
        }
        if !self.sheet.titles.columns.contains(&col) {
            self.left = self.left.min(col);
            let mut width = self.title_width();
            for visible in (self.left..=col)
                .rev()
                .filter(|col| !self.sheet.titles.columns.contains(col))
            {
                width += usize::from(self.sheet.column_width(visible));
                if width > GRID_WIDTH {
                    self.left = visible + 1;
                    break;
                }
            }
        }
        let row = address.row();
        if !self.sheet.titles.rows.contains(&row) {
            let earliest = (0..=row)
                .rev()
                .filter(|row| !self.sheet.titles.rows.contains(row))
                .nth(usize::from(self.scrollable_rows() - 1))
                .unwrap_or(0);
            self.top = self.top.clamp(earliest, row);
        }
        if self.sheet.titles.columns.contains(&self.left) {
            self.left = self.sheet.titles.columns.end;
        }
        if self.sheet.titles.rows.contains(&self.top) {
            self.top = self.sheet.titles.rows.end;
        }
    }

    fn scrollable_rows(&self) -> u16 {
        VISIBLE_ROWS - self.sheet.titles.rows.len() as u16
    }

    fn title_width(&self) -> usize {
        self.sheet
            .titles
            .columns
            .clone()
            .map(|col| usize::from(self.sheet.column_width(col)))
            .sum()
    }

    fn visible_rows(&self) -> impl Iterator<Item = u16> {
        title_and_scroll(&self.sheet.titles.rows, self.top, SHEET_ROWS)
            .take(usize::from(VISIBLE_ROWS))
    }

    fn visible_columns(&self) -> impl Iterator<Item = (u16, usize, usize)> {
        title_and_scroll(&self.sheet.titles.columns, self.left, COLUMNS).scan(
            GUTTER,
            |left, col| {
                let width = usize::from(self.sheet.column_width(col));
                let start = *left;
                *left += width;
                (*left <= COLS).then_some((col, start, width))
            },
        )
    }

    fn set_titles(&mut self, command: TitleCommand) {
        let old = &self.sheet.titles;
        let rows = title_range(&old.rows, self.top, self.address.row());
        let columns = title_range(&old.columns, self.left, self.address.col());
        let titles = match command {
            TitleCommand::Both => WorksheetTitles { rows, columns },
            TitleCommand::Horizontal => WorksheetTitles {
                rows,
                ..WorksheetTitles::default()
            },
            TitleCommand::Vertical => WorksheetTitles {
                columns,
                ..WorksheetTitles::default()
            },
            TitleCommand::Clear => WorksheetTitles::default(),
        };
        if self.top == old.rows.end && titles.rows.is_empty() {
            self.top = old.rows.start;
        }
        if self.left == old.columns.end && titles.columns.is_empty() {
            self.left = old.columns.start;
        }
        self.modified |= *old != titles;
        self.sheet.titles = titles;
        self.select(self.address);
        self.close_menu();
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
            KeyCode::F(10) => self.mode = Mode::Graph,
            KeyCode::Char('.') if std::ptr::eq(menu.items, RANGE) => {
                self.prompt(Prompt::Selection);
            }
            KeyCode::Esc => {
                if std::ptr::eq(menu.items, REPLACE) {
                    self.pending_save = None;
                }
                if std::ptr::eq(menu.items, PRINT_REPLACE) || std::ptr::eq(menu.items, PRINT_FILE) {
                    self.print_file = None;
                }
                self.menus.pop();
                if self.menus.is_empty() {
                    self.mode = Mode::Ready;
                }
            }
            KeyCode::Char(ch) if ch.is_ascii_alphanumeric() => {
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
            Action::Prompt(prompt) => self.prompt(prompt),
            Action::Files(retrieve) => match FilePicker::open(retrieve) {
                Ok(files) => self.mode = Mode::Files(files),
                Err(error) => self.error = Some(format!("Cannot list WK1 files. {error}")),
            },
            Action::EraseRange => {
                self.sheet.erase_range(self.active_range());
                self.finish_change();
            }
            Action::Titles(command) => self.set_titles(command),
            Action::Recalculation(mode) => {
                self.modified |= self.sheet.recalculation() != mode;
                self.sheet.set_recalculation(mode);
                self.close_menu();
            }
            Action::EraseSheet => {
                self.sheet.erase_all();
                self.file = None;
                self.sort = SortSettings::default();
                self.query = Query::default();
                self.graph = GraphSettings::default();
                self.print = PrintSettings::default();
                self.navigate(KeyCode::Home);
                self.finish_change();
            }
            Action::FormatGeneral => {
                self.sheet
                    .format_range(self.active_range(), Format::General);
                self.finish_change();
            }
            Action::AlignLabel(prefix) => {
                self.sheet.align_range(self.active_range(), prefix);
                self.finish_change();
            }
            Action::Replace => {
                let save = self.pending_save.take().unwrap();
                match self.save(&save, true) {
                    Ok(()) => self.close_menu(),
                    Err(error) => {
                        self.pending_save = Some(save);
                        self.error = Some(error);
                    }
                }
            }
            Action::SortReset => {
                self.sort = SortSettings::default();
                self.notice = "Sort settings reset".to_owned();
            }
            Action::SortDirection(descending) => {
                let (slot, col) = self.sort.pending_key.take().unwrap();
                self.sort.keys[slot as usize] = Some((col, descending));
                self.menus.pop();
            }
            Action::SortGo => match self.sort_rows() {
                Ok(()) => self.finish_change(),
                Err(error) => self.error = Some(error),
            },
            Action::NameReset => {
                self.sheet.reset_names();
                self.finish_change();
            }
            Action::QueryReset => {
                self.query = Query::default();
                self.notice = "Query settings reset".to_owned();
            }
            Action::QueryExtract => match self.query.extract(&mut self.sheet) {
                Ok(count) => {
                    self.modified = true;
                    self.notice = format!("Extracted {count} records");
                }
                Err(error) => self.error = Some(error),
            },
            Action::QueryFind => match self.query.matches(&self.sheet) {
                Ok(records) if records.is_empty() => self.notice = "No matching records".to_owned(),
                Ok(records) => self.show_query_result(FindResults { records, index: 0 }),
                Err(error) => self.error = Some(error),
            },
            Action::GraphType(kind) => {
                self.graph.kind = kind;
                self.menus.pop();
            }
            Action::GraphReset => {
                self.graph = GraphSettings::default();
                self.notice = "Graph settings reset".to_owned();
            }
            Action::GraphView => self.mode = Mode::Graph,
            Action::PrintPrinter => {
                self.menus.push(MenuCursor::new(PRINT_PRINTER));
                self.notice = "Hardware printer output is out of scope".to_owned();
            }
            Action::PrintUnavailable => {
                self.notice = format!(
                    "{} is unavailable in v0.1. Hardware printer is out of scope",
                    item.name
                );
                self.close_menu();
            }
            Action::PrintConfirm(replace) => {
                self.menus.pop();
                if replace {
                    self.menus.push(MenuCursor::new(PRINT_FILE));
                } else {
                    self.print_file = None;
                }
            }
            Action::PrintClear(setting) => {
                match setting {
                    PrintClear::All => self.print = PrintSettings::default(),
                    PrintClear::Range => self.print.range = None,
                    PrintClear::Format => self.print.format.reset_margins(),
                }
                self.menus.pop();
            }
            Action::PrintGo => {
                let file = self.print_file.as_mut().unwrap();
                let name = filename(&file.path).into_owned();
                match file.write(&self.sheet, &self.print) {
                    Ok(()) => self.notice = format!("Printed {name}"),
                    Err(error) => self.error = Some(format!("Cannot print {name}. {error}")),
                }
            }
            Action::Back => {
                self.menus.pop();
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

    fn prompt(&mut self, prompt: Prompt) {
        let text = match prompt {
            Prompt::Width { global: false } => {
                self.sheet.column_width(self.address.col()).to_string()
            }
            Prompt::Width { global: true } => "9".to_owned(),
            Prompt::Decimals(format) => format
                .precision(self.sheet.cell(self.address).map(|cell| cell.format))
                .to_string(),
            Prompt::Save => self
                .file
                .as_deref()
                .map_or_else(String::new, |file| file.to_string_lossy().into_owned()),
            Prompt::SortRange => self
                .sort
                .range
                .or_else(|| self.range_anchor.map(|_| self.active_range()))
                .map_or_else(String::new, |range| range.to_string()),
            Prompt::SortKey(slot) => self.sort.keys[slot as usize]
                .map_or_else(String::new, |(col, _)| {
                    Address::new(col, 0).unwrap().column_name()
                }),
            Prompt::ValueSource { .. } => self.active_range().to_string(),
            Prompt::TableRange => self
                .range_anchor
                .map_or_else(String::new, |_| self.active_range().to_string()),
            Prompt::GraphRange(series) => self.graph.ranges[series]
                .or_else(|| self.range_anchor.map(|_| self.active_range()))
                .map_or_else(String::new, |range| range.to_string()),
            Prompt::GraphTitle(title) => self.graph.titles[title as usize].clone(),
            Prompt::PrintRange => self
                .print
                .range
                .or_else(|| self.range_anchor.map(|_| self.active_range()))
                .map_or_else(String::new, |range| range.to_string()),
            Prompt::NameLabels { .. } => self.active_range().to_string(),
            Prompt::FillRange | Prompt::DistributionValues => self
                .range_anchor
                .map_or_else(String::new, |_| self.active_range().to_string()),
            Prompt::QueryRange(kind) => kind
                .get(&mut self.query)
                .or_else(|| self.range_anchor.map(|_| self.active_range()))
                .map_or_else(String::new, |range| range.to_string()),
            Prompt::PrintHeader => self.print.format.header.clone(),
            Prompt::PrintFooter => self.print.format.footer.clone(),
            Prompt::PrintMargin(margin) => margin.get(&self.print.format).to_string(),
            _ => String::new(),
        };
        self.mode = Mode::Input(Entry::prefilled(prompt, &text));
    }

    fn finish_change(&mut self) {
        self.modified = true;
        self.range_anchor = None;
        self.close_menu();
    }

    fn close_menu(&mut self) {
        self.menus.clear();
        self.pending_save = None;
        self.print_file = None;
        self.mode = Mode::Ready;
    }

    fn input_key(&mut self, mut entry: Entry, code: KeyCode) {
        use KeyCode::*;

        let arrow = is_arrow(code);
        let pointing = entry.point.is_some();
        if (arrow && (pointing || entry.expects_point())) || (pointing && code == Char('.')) {
            if entry.replace_on_type {
                entry.text.clear();
                entry.cursor = 0;
                entry.replace_on_type = false;
            }
            let point = entry.point.get_or_insert(Point {
                origin: (self.address, self.left, self.top),
                anchor: None,
                start: entry.cursor,
                end: entry.cursor,
            });
            if arrow {
                self.navigate(code);
            } else {
                point.anchor.get_or_insert(self.address);
            }
            let reference = point.anchor.map_or_else(
                || self.address.to_string(),
                |start| format!("{start}..{}", self.address),
            );
            entry.text.splice(point.start..point.end, reference.chars());
            point.end = point.start + reference.len();
            entry.cursor = point.end;
            entry.changed = true;
            self.mode = Mode::Input(entry);
            return;
        }
        if let Some(point) = entry.point.take() {
            (self.address, self.left, self.top) = point.origin;
        }
        if code == Esc {
            if matches!(entry.prompt, Prompt::MacroInput { .. }) {
                self.macro_run = None;
            }
            if !self.menus.is_empty() {
                self.mode = Mode::Menu;
            }
            return;
        }

        let enter = code == Enter || (arrow && entry.prompt.is_new_cell());
        if enter {
            match self.submit(&entry) {
                Ok(Mode::Ready) => {
                    self.close_menu();
                    if arrow {
                        self.navigate(code);
                    }
                    if matches!(entry.prompt, Prompt::MacroInput { .. })
                        && let Some(run) = self.macro_run.take()
                    {
                        self.run_macro(run);
                    }
                    return;
                }
                Ok(mode) => {
                    self.mode = mode;
                    return;
                }
                Err(error) => self.error = Some(error),
            }
        } else {
            entry.edit(code);
        }
        self.mode = Mode::Input(entry);
    }

    fn submit(&mut self, entry: &Entry) -> Result<Mode, String> {
        let text = entry.text.iter().collect::<String>();
        match entry.prompt {
            Prompt::Cell(mode) => {
                if matches!(mode, EntryMode::Edit { .. }) && !entry.changed {
                    return Ok(Mode::Ready);
                }
                if text.is_empty() {
                    if !matches!(mode, EntryMode::Edit { opaque: true, .. }) {
                        self.modified |= self.sheet.cell(self.address).is_some();
                        self.sheet.erase_cell(self.address);
                    }
                } else {
                    if !matches!(mode, EntryMode::Edit { formula: true, .. })
                        || self.sheet.enter_formula(self.address, &text).is_err()
                    {
                        self.sheet
                            .enter(self.address, &text)
                            .map_err(|error| error.to_string())?;
                    }
                    self.modified = true;
                }
            }
            Prompt::MacroInput {
                target, numeric, ..
            } => {
                let value = if numeric {
                    CalcValue::Number(parse_finite(&text)?)
                } else {
                    CalcValue::Text(text)
                };
                self.sheet
                    .assign(target, value)
                    .map_err(|error| error.to_string())?;
                self.modified = true;
            }
            Prompt::NameCreate => {
                let name =
                    range_name(&text).ok_or("Enter a valid range name (up to 16 characters)")?;
                let mut next =
                    Entry::prefilled(Prompt::NameRange, &self.active_range().to_string());
                next.detail = name;
                return Ok(Mode::Input(next));
            }
            Prompt::NameRange => {
                let range = self.resolve_range(&text)?;
                self.sheet
                    .define_name(&entry.detail, range)
                    .map_err(|error| error.to_string())?;
                self.modified = true;
                self.range_anchor = None;
            }
            Prompt::NameDelete => {
                if !self.sheet.delete_name(&text) {
                    return Err("Unknown range name".to_owned());
                }
                self.modified = true;
            }
            Prompt::NameLabels { dx, dy } => {
                let range = self.resolve_range(&text)?;
                let count = self.sheet.name_from_labels(range, dx, dy);
                self.modified |= count != 0;
                self.range_anchor = None;
                self.notice = format!("Defined {count} names");
            }
            Prompt::FillRange => {
                let range = self.resolve_range(&text)?;
                return Ok(Mode::Input(Entry::prefilled(Prompt::FillStart(range), "0")));
            }
            Prompt::FillStart(range) => {
                let start = parse_finite(&text)?;
                return Ok(Mode::Input(Entry::prefilled(
                    Prompt::FillStep(range, start),
                    "1",
                )));
            }
            Prompt::FillStep(range, start) => {
                let step = parse_finite(&text)?;
                if step == 0.0 {
                    return Err("Step must be nonzero".to_owned());
                }
                return Ok(Mode::Input(Entry::prefilled(
                    Prompt::FillStop(range, start, step),
                    "8191",
                )));
            }
            Prompt::FillStop(range, start, step) => {
                let stop = parse_finite(&text)?;
                self.sheet.fill(range, start, step, stop);
                self.modified = true;
                self.range_anchor = None;
                self.notice = "Filled".to_owned();
            }
            Prompt::QueryRange(kind) => {
                let range = self.resolve_range(&text)?;
                let (first, last) = range.endpoints();
                if matches!(kind, QueryRange::Output) && first.row() != last.row() {
                    return Err("Output must be a single header row".to_owned());
                }
                *kind.get(&mut self.query) = Some(range);
                return Ok(Mode::Menu);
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
                self.modified = true;
            }
            Prompt::Decimals(format) => {
                let decimals = text
                    .trim()
                    .parse::<u8>()
                    .ok()
                    .filter(|n| *n <= MAX_DECIMALS)
                    .ok_or_else(|| format!("Enter a decimal count from 0 to {MAX_DECIMALS}"))?;
                self.sheet
                    .format_range(self.active_range(), format.format(decimals));
                self.range_anchor = None;
                self.modified = true;
            }
            Prompt::Transfer { moving } => {
                if text.contains("..") {
                    let source = parse_range(&text)?;
                    return Ok(Mode::Input(Entry::new(
                        Prompt::TransferTo { moving, source },
                        "",
                    )));
                }
                self.transfer(self.active_range(), &text, moving)?;
            }
            Prompt::TransferTo { moving, source } => self.transfer(source, &text, moving)?,
            Prompt::ValueSource { transpose } => {
                let source = self.resolve_range(&text)?;
                let destination = if transpose {
                    String::new()
                } else {
                    source.endpoints().0.to_string()
                };
                return Ok(Mode::Input(Entry::prefilled(
                    Prompt::ValueTo { transpose, source },
                    &destination,
                )));
            }
            Prompt::ValueTo { transpose, source } => {
                let target = self.resolve_range(&text)?.endpoints().0;
                self.sheet
                    .copy_values(source, target, transpose)
                    .map_err(|_| "Destination extends beyond the worksheet".to_owned())?;
                self.select(target);
                self.modified = true;
                self.range_anchor = None;
            }
            Prompt::TableRange => {
                let table = self.resolve_range(&text)?;
                let (first, last) = table.endpoints();
                if first.col() == last.col() || first.row() == last.row() {
                    return Err("Table range needs at least two rows and two columns".to_owned());
                }
                return Ok(Mode::Input(Entry::new(Prompt::TableInput(table), "")));
            }
            Prompt::TableInput(table) => {
                let (first, last) = self.resolve_range(&text)?.endpoints();
                if first != last {
                    return Err("Input Cell 1 must be a single cell".to_owned());
                }
                self.sheet.data_table_one(table, first)?;
                self.modified = true;
                self.range_anchor = None;
                self.notice = "Calculated data table".to_owned();
            }
            Prompt::Selection => {
                let (first, last) = parse_range(&text)?.endpoints();
                self.range_anchor = Some(first);
                self.select(last);
                return Ok(Mode::Menu);
            }
            Prompt::Save => {
                let path = if !entry.changed
                    && let Some(file) = &self.file
                {
                    file.clone()
                } else {
                    let text = text.trim();
                    if text.is_empty() {
                        return Err("Enter a WK1 filename".to_owned());
                    }
                    let mut path = PathBuf::from(text);
                    if path.extension().is_none() {
                        path.set_extension("wk1");
                    }
                    path
                };
                return self.confirm_save(WorksheetSave {
                    path,
                    extracted: None,
                });
            }
            Prompt::CombineRange(mode) => {
                if CellRange::parse(&text).is_none() && range_name(&text).is_none() {
                    return Err("Enter a source range or range name".to_owned());
                }
                let mut next = Entry::new(Prompt::CombineFilename(mode), "");
                next.detail = text;
                return Ok(Mode::Input(next));
            }
            Prompt::CombineFilename(mode) => {
                let path = local_wk1_path(&text)?;
                let error = |error: &dyn std::fmt::Display| {
                    format!("Cannot combine {}. {error}", filename(&path))
                };
                if !fs::symlink_metadata(&path)
                    .map_err(|err| error(&err))?
                    .is_file()
                {
                    return Err(error(&"Choose a regular WK1 file in the working directory"));
                }
                let range = (!entry.detail.is_empty()).then_some(entry.detail.as_str());
                let changed = self
                    .sheet
                    .combine_file(&path, range, self.address, mode)
                    .map_err(|err| error(&err))?;
                self.modified |= changed;
                self.range_anchor = None;
                self.notice = format!("Combined {}", filename(&path));
            }
            Prompt::XtractFilename(mode) => {
                let path = local_wk1_path(&text)?;
                let mut next =
                    Entry::prefilled(Prompt::XtractRange(mode), &self.active_range().to_string());
                next.detail = path.into_os_string().into_string().unwrap();
                return Ok(Mode::Input(next));
            }
            Prompt::XtractRange(mode) => {
                let range = self.resolve_range(&text)?;
                let extracted = self
                    .sheet
                    .xtract(range, mode)
                    .map_err(|_| "Cannot relocate formulas in the extracted range".to_owned())?;
                return self.confirm_save(WorksheetSave {
                    path: PathBuf::from(&entry.detail),
                    extracted: Some(extracted),
                });
            }
            Prompt::DistributionValues => {
                let values = self.resolve_range(&text)?;
                return Ok(Mode::Input(Entry::new(
                    Prompt::DistributionBins(values),
                    "",
                )));
            }
            Prompt::DistributionBins(values) => {
                let bins = self.resolve_range(&text)?;
                self.sheet.data_distribution(values, bins)?;
                self.modified = true;
                self.range_anchor = None;
                self.notice = "Calculated distribution".to_owned();
            }
            Prompt::PrintFilename => {
                let file = PrintFile::open(&text)?;
                let menu = if file.replace {
                    PRINT_REPLACE
                } else {
                    PRINT_FILE
                };
                self.print_file = Some(file);
                self.menus.push(MenuCursor::new(menu));
                return Ok(Mode::Menu);
            }
            Prompt::PrintRange => {
                self.print.range = Some(parse_range(&text)?);
                return Ok(Mode::Menu);
            }
            Prompt::PrintHeader => {
                self.print.format.header = text;
                return Ok(Mode::Menu);
            }
            Prompt::PrintFooter => {
                self.print.format.footer = text;
                return Ok(Mode::Menu);
            }
            Prompt::PrintMargin(margin) => {
                margin.set(&mut self.print.format, &text)?;
                return Ok(Mode::Menu);
            }
            Prompt::SortRange => {
                self.sort.range = Some(self.resolve_range(&text)?);
                return Ok(Mode::Menu);
            }
            Prompt::SortKey(slot) => {
                let parts: Vec<_> = text.split_whitespace().collect();
                if parts.is_empty() && matches!(slot, SortKeySlot::Secondary) {
                    self.sort.keys[slot as usize] = None;
                    return Ok(Mode::Menu);
                }
                let [key, args @ ..] = parts.as_slice() else {
                    return Err("Enter a key column from A to IV".to_owned());
                };
                let col = Address::from_names(key, "1")
                    .or_else(|| Address::parse(key))
                    .ok_or_else(|| "Enter a key column from A to IV".to_owned())?
                    .col();
                match args {
                    [] => {
                        self.sort.pending_key = Some((slot, col));
                        self.menus.push(MenuCursor::new(SORT_ORDER));
                    }
                    [order] if order.eq_ignore_ascii_case("a") => {
                        self.sort.keys[slot as usize] = Some((col, false));
                    }
                    [order] if order.eq_ignore_ascii_case("d") => {
                        self.sort.keys[slot as usize] = Some((col, true));
                    }
                    _ => return Err("Enter A for ascending or D for descending".to_owned()),
                }
                return Ok(Mode::Menu);
            }
            Prompt::GraphRange(series) => {
                self.graph.ranges[series] = if text.trim().is_empty() {
                    None
                } else {
                    let range = self.resolve_range(&text)?;
                    let (first, last) = range.endpoints();
                    if first.col() != last.col() && first.row() != last.row() {
                        return Err("Graph ranges must be a single row or column".to_owned());
                    }
                    Some(range)
                };
                return Ok(Mode::Menu);
            }
            Prompt::GraphTitle(title) => {
                self.graph.titles[title as usize] = text;
                return Ok(Mode::Menu);
            }
        }
        Ok(Mode::Ready)
    }

    fn transfer(&mut self, source: CellRange, text: &str, moving: bool) -> Result<(), String> {
        let target =
            Address::parse(text).ok_or_else(|| "Enter a cell from A1 to IV8192".to_owned())?;
        self.sheet
            .transfer_range(source, target, moving)
            .map_err(|_| "Cannot transfer this range to the destination".to_owned())?;
        self.select(target);
        self.range_anchor = None;
        self.modified = true;
        Ok(())
    }

    fn confirm_save(&mut self, save: WorksheetSave) -> Result<Mode, String> {
        match fs::symlink_metadata(&save.path) {
            Ok(metadata) if metadata.is_dir() => {
                return Err("Enter a filename, not a directory".to_owned());
            }
            Ok(metadata) if save.extracted.is_some() && !metadata.is_file() => {
                return Err("Choose a regular WK1 file in the working directory".to_owned());
            }
            Ok(_) => {
                self.pending_save = Some(save);
                self.menus.push(MenuCursor::new(REPLACE));
                return Ok(Mode::Menu);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => self.save(&save, false)?,
            Err(error) => return Err(save.error(error)),
        }
        Ok(Mode::Ready)
    }

    fn save(&mut self, save: &WorksheetSave, replace: bool) -> Result<(), String> {
        if let Some(extracted) = &save.extracted {
            extracted
                .save(&save.path, replace)
                .map_err(|error| save.error(error))?;
            self.notice = format!("Extracted {}", filename(&save.path));
        } else {
            self.sheet
                .save(&save.path, replace)
                .map_err(|error| save.error(error))?;
            self.file = Some(save.path.clone());
            self.modified = false;
            self.notice = "Saved".to_owned();
        }
        Ok(())
    }

    fn sort_rows(&mut self) -> Result<(), String> {
        let range = self
            .sort
            .range
            .ok_or_else(|| "Set Data-Range before sorting".to_owned())?;
        let [primary, secondary] = self.sort.keys;
        let primary = primary.ok_or_else(|| "Set Primary-Key before sorting".to_owned())?;
        if !range.contains_column(primary.0) {
            return Err("Primary-Key must be inside Data-Range".to_owned());
        }
        if secondary.is_some_and(|(col, _)| !range.contains_column(col)) {
            return Err("Secondary-Key must be inside Data-Range".to_owned());
        }
        self.sheet
            .sort_by_keys(range, primary, secondary)
            .map_err(|error| error.to_string())?;
        self.notice = "Sorted".to_owned();
        Ok(())
    }

    fn resolve_range(&self, text: &str) -> Result<CellRange, String> {
        self.sheet
            .resolve_range(text)
            .ok_or_else(|| "Enter a cell, range, or defined name".to_owned())
    }

    fn query_find_key(&mut self, mut results: FindResults, key: KeyCode) {
        match key {
            KeyCode::Esc | KeyCode::Enter => {
                self.mode = Mode::Menu;
                return;
            }
            KeyCode::Up => results.index = results.index.saturating_sub(1),
            KeyCode::Down => results.index = (results.index + 1).min(results.records.len() - 1),
            _ => {}
        }
        self.show_query_result(results);
    }

    fn show_query_result(&mut self, results: FindResults) {
        self.range_anchor = None;
        self.select(results.records[results.index]);
        self.notice = format!("Match {} of {}", results.index + 1, results.records.len());
        self.mode = Mode::QueryFind(results);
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
                            self.modified = false;
                            self.range_anchor = None;
                            self.sort = SortSettings::default();
                            self.query = Query::default();
                            self.graph = GraphSettings::default();
                            self.print = PrintSettings::default();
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
        screen.set_cursor_visible(false);
        if matches!(self.mode, Mode::Graph) {
            self.graph.draw(&self.sheet, &mut screen);
            return screen;
        }
        self.draw_status(&mut screen);
        self.draw_control_panel(&mut screen);
        if let Mode::Files(files) = &self.mode {
            files.draw(&mut screen);
        } else {
            self.draw_grid(&mut screen);
        }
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
                Mode::Input(entry) if entry.point.is_some() => "POINT",
                Mode::Input(entry) => entry.prompt.mode(),
                Mode::Files(_) => "FILES",
                Mode::QueryFind(_) => "FIND",
                Mode::Graph => unreachable!(),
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
            Mode::Menu => {
                let menu = self.menus.last().unwrap();
                menu.draw(screen);
                if std::ptr::eq(menu.items, QUIT) && self.modified {
                    let help = if menu.selected == 0 {
                        "Return to the modified worksheet."
                    } else {
                        "Exit and discard unsaved changes."
                    };
                    screen.write_str(2, 0, help, TEXT);
                }
            }
            Mode::Files(files) => {
                let help = if files.retrieve {
                    "Select a WK1 worksheet to retrieve with Enter. Esc returns to File."
                } else {
                    "WK1 worksheets in the current directory. Esc returns to File."
                };
                screen.write_str(2, 0, help, TEXT);
            }
            Mode::QueryFind(_) => {
                screen.write_str(
                    2,
                    0,
                    "Up and Down find records. Enter or Esc returns to Query.",
                    TEXT,
                );
            }
            _ => {}
        }
    }

    fn draw_grid(&self, screen: &mut ScreenBuffer) {
        screen.clear_region(HEADING, 0, HEADING, COLS - 1, HEADER);
        screen.clear_region(FIRST_ROW, 0, STATUS - 1, GUTTER - 1, HEADER);

        for (offset, row) in self.visible_rows().enumerate() {
            screen.write_str(FIRST_ROW + offset, 0, &format!("{:>4}", row + 1), HEADER);
        }

        let selection = match &self.mode {
            Mode::Input(entry) => entry
                .point
                .as_ref()
                .and_then(|point| point.anchor)
                .map_or_else(
                    || self.active_range(),
                    |anchor| CellRange::new(anchor, self.address),
                ),
            _ => self.active_range(),
        };
        for (col, start, width) in self.visible_columns() {
            let heading = Address::new(col, 0).unwrap().column_name();
            let heading: String = heading.chars().take(width).collect();
            screen.write_str(
                HEADING,
                start + (width - heading.len()) / 2,
                &heading,
                HEADER,
            );
            for (offset, row) in self.visible_rows().enumerate() {
                let address = Address::new(col, row).unwrap();
                let row = FIRST_ROW + offset;
                let attr = if selection.contains(address) {
                    screen.clear_region(row, start, row, start + width - 1, SELECTED);
                    if address == self.address {
                        screen.set_cursor(row, start);
                    }
                    SELECTED
                } else {
                    TEXT
                };
                if let Some(cell) = self.sheet.cell(address)
                    && let Some((text, padding)) = cell.display_field(width)
                {
                    screen.write_str(row, start + padding, &text, attr);
                }
            }
        }
    }

    fn draw_status(&self, screen: &mut ScreenBuffer) {
        screen.clear_region(STATUS, 0, STATUS, COLS - 1, HEADER);
        let name = self.file.as_deref().map_or("Untitled".into(), filename);
        let message = self.error.as_deref().unwrap_or(&self.notice);
        let mut status = String::new();
        if self.sheet.is_circular() {
            status.push_str("  CIRC");
        }
        if self.sheet.calculation_pending() {
            status.push_str("  CALC");
        }
        if message.is_empty() {
            let name = name.chars().take(COLS - status.len()).collect::<String>();
            screen.write_str(STATUS, 0, &format!("{name}{status}"), HEADER);
        } else {
            let name = name.chars().take(23).collect::<String>();
            screen.write_str(STATUS, 0, &format!("{name}{status}  {message}"), HEADER);
        }
    }
}

#[derive(Clone, Copy)]
enum TitleCommand {
    Both,
    Horizontal,
    Vertical,
    Clear,
}

fn title_range(current: &Range<u16>, start: u16, end: u16) -> Range<u16> {
    let start = if current.contains(&end) || start == current.end {
        current.start
    } else {
        start
    };
    if start < end { start..end } else { 0..0 }
}

fn title_and_scroll(titles: &Range<u16>, start: u16, end: u16) -> impl Iterator<Item = u16> {
    titles
        .clone()
        .chain((start..end).filter(|index| !titles.contains(index)))
}

fn filename(path: &Path) -> std::borrow::Cow<'_, str> {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
}

fn local_wk1_path(name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    let mut path = PathBuf::from(name);
    if name.contains(['\\', ':', '\0'])
        || !matches!(path.components().next(), Some(Component::Normal(part)) if part == OsStr::new(name))
    {
        return Err("Enter a WK1 filename in the working directory".to_owned());
    }
    match path.extension() {
        None => {
            path.set_extension("wk1");
        }
        Some(ext) if ext.eq_ignore_ascii_case("wk1") => {}
        Some(_) => return Err("Use the .wk1 filename extension".to_owned()),
    }
    Ok(path)
}

fn is_arrow(code: KeyCode) -> bool {
    matches!(
        code,
        KeyCode::Up | KeyCode::Down | KeyCode::Left | KeyCode::Right
    )
}

fn parse_range(text: &str) -> Result<CellRange, String> {
    CellRange::parse(text).ok_or_else(|| "Enter a cell or range such as A1..C4".to_owned())
}

fn parse_finite(text: &str) -> Result<f64, String> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .ok_or_else(|| "Enter a finite number".to_owned())
}

struct FindResults {
    records: Vec<Address>,
    index: usize,
}

#[derive(Clone, Copy)]
enum QueryRange {
    Input,
    Criterion,
    Output,
}

impl QueryRange {
    fn get(self, query: &mut Query) -> &mut Option<CellRange> {
        match self {
            Self::Input => &mut query.input,
            Self::Criterion => &mut query.criterion,
            Self::Output => &mut query.output,
        }
    }
}

#[derive(Default)]
struct SortSettings {
    range: Option<CellRange>,
    keys: [Option<(u16, bool)>; 2],
    pending_key: Option<(SortKeySlot, u16)>,
}

#[derive(Clone, Copy)]
enum SortKeySlot {
    Primary,
    Secondary,
}

#[derive(Default)]
enum Mode {
    #[default]
    Ready,
    Menu,
    Input(Entry),
    Files(FilePicker),
    QueryFind(FindResults),
    Graph,
}

#[derive(Clone, Copy)]
enum EntryMode {
    Value,
    Label,
    Edit { opaque: bool, formula: bool },
}

#[derive(Clone, Copy)]
enum Prompt {
    Cell(EntryMode),
    Width { global: bool },
    Decimals(DecimalFormat),
    Transfer { moving: bool },
    TransferTo { moving: bool, source: CellRange },
    ValueSource { transpose: bool },
    ValueTo { transpose: bool, source: CellRange },
    Selection,
    Save,
    CombineRange(CombineMode),
    CombineFilename(CombineMode),
    XtractFilename(XtractMode),
    XtractRange(XtractMode),
    DistributionValues,
    DistributionBins(CellRange),
    PrintFilename,
    PrintRange,
    PrintHeader,
    PrintFooter,
    PrintMargin(Margin),
    SortRange,
    SortKey(SortKeySlot),
    TableRange,
    TableInput(CellRange),
    GraphRange(usize),
    GraphTitle(GraphTitle),
    NameCreate,
    NameRange,
    NameDelete,
    NameLabels { dx: i16, dy: i16 },
    FillRange,
    FillStart(CellRange),
    FillStep(CellRange, f64),
    FillStop(CellRange, f64, f64),
    QueryRange(QueryRange),
    MacroInput { target: Address, numeric: bool },
}

impl Prompt {
    fn is_new_cell(self) -> bool {
        matches!(self, Self::Cell(EntryMode::Value | EntryMode::Label))
    }

    fn mode(self) -> &'static str {
        match self {
            Self::Cell(EntryMode::Edit { .. }) => "EDIT",
            Self::Cell(EntryMode::Label) | Self::MacroInput { numeric: false, .. } => "LABEL",
            _ => "VALUE",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::Cell(EntryMode::Edit { opaque: true, .. }) => {
                "Imported formula cache. Type a replacement, or press Esc to cancel."
            }
            Self::Cell(EntryMode::Edit { opaque: false, .. }) => {
                "Edit cell contents. Enter accepts, Esc cancels."
            }
            Self::Cell(_) => "Enter or an arrow key accepts, Esc cancels.",
            Self::MacroInput { .. } => "Enter a response, or press Esc to stop the macro.",
            Self::NameCreate => "Enter a range name or macro name such as SALES or \\A.",
            Self::NameRange => "Enter the cell or range for the name.",
            Self::NameDelete => "Enter the range name to delete.",
            Self::NameLabels { .. } => "Enter the cell or range containing the labels.",
            Self::FillRange => "Fill range. Enter a rectangle such as A1..C4.",
            Self::FillStart(_) => "Start. Enter the first number.",
            Self::FillStep(..) => "Step. Enter the increment between numbers.",
            Self::FillStop(..) => "Stop. Enter the inclusive limit.",
            Self::QueryRange(QueryRange::Input) => {
                "Enter the database range, including field headers."
            }
            Self::QueryRange(QueryRange::Criterion) => {
                "Enter the criteria range, including field headers."
            }
            Self::QueryRange(QueryRange::Output) => "Enter the output header row range.",
            Self::Width { global: false } => {
                "Set column width (1 to 75). Enter accepts, Esc cancels."
            }
            Self::Width { global: true } => {
                "Set all column widths (1 to 75). Enter accepts, Esc cancels."
            }
            Self::Decimals(_) => "Number of decimal places (0 to 15). Enter accepts, Esc cancels.",
            Self::Transfer { .. } => "Enter a destination cell or type a source range first.",
            Self::TransferTo { .. } => "Enter the top-left destination cell.",
            Self::ValueSource { .. } => "From. Enter the source cell or range.",
            Self::ValueTo { .. } => "To. Enter the top-left destination cell.",
            Self::Selection => "Enter a cell or range to select, such as A1..C4.",
            Self::Save => "Enter a WK1 filename to save.",
            Self::CombineRange(_) => "Enter the source range or range name in the file on disk.",
            Self::CombineFilename(_) => "Enter the source WK1 filename.",
            Self::XtractFilename(_) => "Enter a WK1 filename for the extracted range.",
            Self::XtractRange(_) => "Enter the cell, range, or name to extract.",
            Self::DistributionValues => "Values-Range. Enter the data to count.",
            Self::DistributionBins(_) => "Bin-Range. Enter a column of ascending numeric limits.",
            Self::PrintFilename => "Enter a report filename. The default extension is .prn.",
            Self::PrintRange => "Enter a cell or range to print, such as A1..D10.",
            Self::PrintHeader => {
                "Enter header text. # inserts a page number, @ a date, and | aligns."
            }
            Self::PrintFooter => {
                "Enter footer text. # inserts a page number, @ a date, and | aligns."
            }
            Self::PrintMargin(Margin::Left) => "Enter the left margin in columns.",
            Self::PrintMargin(Margin::Right) => {
                "Enter the right margin in columns from the left edge."
            }
            Self::PrintMargin(Margin::Top) => "Enter the top margin in lines.",
            Self::PrintMargin(Margin::Bottom) => "Enter the bottom margin in lines.",
            Self::PrintMargin(Margin::PageLength) => "Enter the page length in lines.",
            Self::SortRange => "Enter the data range, such as A2..C5.",
            Self::SortKey(_) => "Enter a column, optionally followed by A or D, such as B D.",
            Self::TableRange => "Table Range. Enter the range with input values and formulas.",
            Self::TableInput(_) => "Input Cell 1. Enter the variable cell outside the table range.",
            Self::GraphRange(_) => "Enter a single row or column of graph data.",
            Self::GraphTitle(_) => "Enter the title text.",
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
    // Text carried from another prompt, or the question for a macro input command.
    detail: String,
    text: Vec<char>,
    cursor: usize,
    replace_on_type: bool,
    changed: bool,
    point: Option<Point>,
}

struct Point {
    origin: (Address, u16, u16),
    anchor: Option<Address>,
    start: usize,
    end: usize,
}

impl Entry {
    fn new(prompt: Prompt, text: &str) -> Self {
        let text: Vec<_> = text.chars().collect();
        let cursor = text.len();
        Self {
            prompt,
            detail: String::new(),
            text,
            cursor,
            replace_on_type: false,
            changed: false,
            point: None,
        }
    }

    fn prefilled(prompt: Prompt, text: &str) -> Self {
        let mut entry = Self::new(prompt, text);
        entry.replace_on_type = !text.is_empty();
        entry
    }

    fn expects_point(&self) -> bool {
        if matches!(
            self.prompt,
            Prompt::ValueSource { .. }
                | Prompt::ValueTo { .. }
                | Prompt::SortRange
                | Prompt::SortKey(_)
                | Prompt::TableRange
                | Prompt::TableInput(_)
                | Prompt::GraphRange(_)
                | Prompt::XtractRange(_)
                | Prompt::DistributionValues
                | Prompt::DistributionBins(_)
        ) {
            return !self.changed;
        }
        if !matches!(self.prompt, Prompt::Cell(EntryMode::Value)) {
            return false;
        }
        let prefix = &self.text[..self.cursor];
        if prefix.iter().filter(|&&ch| ch == '"').count() % 2 != 0 {
            return false;
        }
        let Some(end) = prefix.iter().rposition(|ch| !ch.is_whitespace()) else {
            return false;
        };
        match prefix[end] {
            '+' | '-' | '*' | '/' | '^' | '&' | '(' | ',' | '=' | '<' | '>' => true,
            '.' => prefix[..=end].ends_with(&['.', '.']),
            _ => false,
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
        let help = if self.point.is_some() {
            "Use arrows to point, period to anchor a range, or Enter to accept."
        } else if matches!(self.prompt, Prompt::MacroInput { .. }) && !self.detail.is_empty() {
            &self.detail
        } else {
            self.prompt.help()
        };
        screen.write_str(2, 0, help, TEXT);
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

struct WorksheetSave {
    path: PathBuf,
    extracted: Option<Sheet>,
}

impl WorksheetSave {
    fn error(&self, error: impl std::fmt::Display) -> String {
        let command = if self.extracted.is_some() {
            "extract"
        } else {
            "save"
        };
        format!("Cannot {command} {}. {error}", filename(&self.path))
    }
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
    EraseRange,
    EraseSheet,
    Titles(TitleCommand),
    Recalculation(Recalculation),
    FormatGeneral,
    AlignLabel(char),
    Replace,
    SortReset,
    SortDirection(bool),
    SortGo,
    GraphType(GraphType),
    GraphReset,
    GraphView,
    NameReset,
    QueryReset,
    QueryExtract,
    QueryFind,
    PrintPrinter,
    PrintUnavailable,
    PrintConfirm(bool),
    PrintClear(PrintClear),
    PrintGo,
    Back,
    Cancel,
    Quit,
    Unavailable,
}

#[derive(Clone, Copy)]
enum PrintClear {
    All,
    Range,
    Format,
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
        "Column  Global  Erase  Titles",
        Action::Submenu(WORKSHEET),
    ),
    MenuItem::new(
        "Range",
        "Erase  Format  Label  Name  Value  Transpose",
        Action::Submenu(RANGE),
    ),
    MenuItem::new(
        "Copy",
        "Copy a cell or range to a destination.",
        Action::Prompt(Prompt::Transfer { moving: false }),
    ),
    MenuItem::new(
        "Move",
        "Move a cell or range to a destination.",
        Action::Prompt(Prompt::Transfer { moving: true }),
    ),
    MenuItem::new(
        "File",
        "Retrieve  Save  Combine  Xtract  List  Delete",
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
        "Column-Width  Recalculation",
        Action::Submenu(&[
            MenuItem::new(
                "Column-Width",
                "Set the width of all columns.",
                Action::Prompt(Prompt::Width { global: true }),
            ),
            MenuItem::new(
                "Recalculation",
                "Automatic  Manual",
                Action::Submenu(&[
                    MenuItem::new(
                        "Automatic",
                        "Recalculate formulas after edits.",
                        Action::Recalculation(Recalculation::Automatic),
                    ),
                    MenuItem::new(
                        "Manual",
                        "Recalculate formulas when you press F9.",
                        Action::Recalculation(Recalculation::Manual),
                    ),
                ]),
            ),
        ]),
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
    MenuItem::new(
        "Titles",
        "Both  Horizontal  Vertical  Clear",
        Action::Submenu(&[
            MenuItem::new(
                "Both",
                "Keep rows above and columns to the left visible.",
                Action::Titles(TitleCommand::Both),
            ),
            MenuItem::new(
                "Horizontal",
                "Keep rows above the cell pointer visible.",
                Action::Titles(TitleCommand::Horizontal),
            ),
            MenuItem::new(
                "Vertical",
                "Keep columns to the left of the cell pointer visible.",
                Action::Titles(TitleCommand::Vertical),
            ),
            MenuItem::new(
                "Clear",
                "Release worksheet titles.",
                Action::Titles(TitleCommand::Clear),
            ),
        ]),
    ),
];

static RANGE: &[MenuItem] = &[
    MenuItem::new(
        "Erase",
        "Erase the selected cells. Press period to enter a range.",
        Action::EraseRange,
    ),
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
                "Align the selected labels on the left.",
                Action::AlignLabel('\''),
            ),
            MenuItem::new(
                "Right",
                "Align the selected labels on the right.",
                Action::AlignLabel('"'),
            ),
            MenuItem::new(
                "Center",
                "Center the selected labels.",
                Action::AlignLabel('^'),
            ),
        ]),
    ),
    MenuItem::new(
        "Name",
        "Create  Delete  Reset  Labels",
        Action::Submenu(RANGE_NAME),
    ),
    MenuItem::new(
        "Value",
        "Copy the current values of a range.",
        Action::Prompt(Prompt::ValueSource { transpose: false }),
    ),
    MenuItem::new(
        "Transpose",
        "Swap rows and columns while copying the current values of a range.",
        Action::Prompt(Prompt::ValueSource { transpose: true }),
    ),
];

const RANGE_NAME: &[MenuItem] = &[
    MenuItem::new(
        "Create",
        "Define a name for a cell or range.",
        Action::Prompt(Prompt::NameCreate),
    ),
    MenuItem::new(
        "Delete",
        "Delete a range name.",
        Action::Prompt(Prompt::NameDelete),
    ),
    MenuItem::new("Reset", "Delete every range name.", Action::NameReset),
    MenuItem::new(
        "Labels",
        "Name adjacent cells from labels.",
        Action::Submenu(&[
            MenuItem::new(
                "Right",
                "Name the cells to the right.",
                Action::Prompt(Prompt::NameLabels { dx: 1, dy: 0 }),
            ),
            MenuItem::new(
                "Down",
                "Name the cells below.",
                Action::Prompt(Prompt::NameLabels { dx: 0, dy: 1 }),
            ),
            MenuItem::new(
                "Left",
                "Name the cells to the left.",
                Action::Prompt(Prompt::NameLabels { dx: -1, dy: 0 }),
            ),
            MenuItem::new(
                "Up",
                "Name the cells above.",
                Action::Prompt(Prompt::NameLabels { dx: 0, dy: -1 }),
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
    MenuItem::new(
        "Save",
        "Save the worksheet to a WK1 file.",
        Action::Prompt(Prompt::Save),
    ),
    MenuItem::new("Combine", "Copy  Add  Subtract", Action::Submenu(COMBINE)),
    MenuItem::new("Xtract", "Formulas  Values", Action::Submenu(XTRACT)),
    MenuItem::new(
        "List",
        "List WK1 worksheets in the current directory.",
        Action::Files(false),
    ),
    MenuItem::unavailable("Delete"),
];

const COMBINE: &[MenuItem] = &[
    MenuItem::new(
        "Copy",
        "Copy source cells into the worksheet.",
        Action::Submenu(&combine_items(CombineMode::Copy)),
    ),
    MenuItem::new(
        "Add",
        "Add numeric source values.",
        Action::Submenu(&combine_items(CombineMode::Add)),
    ),
    MenuItem::new(
        "Subtract",
        "Subtract numeric source values.",
        Action::Submenu(&combine_items(CombineMode::Subtract)),
    ),
];

const fn combine_items(mode: CombineMode) -> [MenuItem; 2] {
    [
        MenuItem::new(
            "Entire-File",
            "Use all data in the source WK1 file.",
            Action::Prompt(Prompt::CombineFilename(mode)),
        ),
        MenuItem::new(
            "Named/Specified-Range",
            "Use a range in the source WK1 file.",
            Action::Prompt(Prompt::CombineRange(mode)),
        ),
    ]
}

const XTRACT: &[MenuItem] = &[
    MenuItem::new(
        "Formulas",
        "Save a range with formulas adjusted to its new location.",
        Action::Prompt(Prompt::XtractFilename(XtractMode::Formulas)),
    ),
    MenuItem::new(
        "Values",
        "Save a range with current formula results.",
        Action::Prompt(Prompt::XtractFilename(XtractMode::Values)),
    ),
];

static REPLACE: &[MenuItem] = &[
    MenuItem::new("Cancel", "Keep the existing file.", Action::Cancel),
    MenuItem::new("Replace", "Replace the existing file.", Action::Replace),
];

const PRINT: &[MenuItem] = &[
    MenuItem::new(
        "Printer",
        "Hardware printer output is out of scope.",
        Action::PrintPrinter,
    ),
    MenuItem::new(
        "File",
        "Write a formatted report to a file.",
        Action::Prompt(Prompt::PrintFilename),
    ),
    MenuItem::new("Quit", "Return to the worksheet.", Action::Cancel),
];

const PRINT_PRINTER: &[MenuItem] = &[
    print_unavailable("Range"),
    print_unavailable("Line"),
    print_unavailable("Page"),
    print_unavailable("Options"),
    print_unavailable("Go"),
    MenuItem::new("Quit", "Return to the worksheet.", Action::Cancel),
];

const fn print_unavailable(name: &'static str) -> MenuItem {
    MenuItem::new(
        name,
        "Hardware printer output is out of scope.",
        Action::PrintUnavailable,
    )
}

static PRINT_REPLACE: &[MenuItem] = &[
    MenuItem::new(
        "Cancel",
        "Keep the existing report.",
        Action::PrintConfirm(false),
    ),
    MenuItem::new(
        "Replace",
        "Replace the existing report when you choose Go.",
        Action::PrintConfirm(true),
    ),
];

static PRINT_FILE: &[MenuItem] = &[
    MenuItem::new(
        "Range",
        "Set the worksheet range to print.",
        Action::Prompt(Prompt::PrintRange),
    ),
    MenuItem::new(
        "Options",
        "Header  Footer  Margins  Quit",
        Action::Submenu(PRINT_OPTIONS),
    ),
    MenuItem::new("Clear", "All  Range  Format", Action::Submenu(PRINT_CLEAR)),
    MenuItem::new("Go", "Write the report to the print file.", Action::PrintGo),
    MenuItem::new("Quit", "Return to the worksheet.", Action::Cancel),
];

const PRINT_OPTIONS: &[MenuItem] = &[
    MenuItem::new(
        "Header",
        "Set the header for each page.",
        Action::Prompt(Prompt::PrintHeader),
    ),
    MenuItem::new(
        "Footer",
        "Set the footer for each page.",
        Action::Prompt(Prompt::PrintFooter),
    ),
    MenuItem::new(
        "Margins",
        "Left  Right  Top  Bottom  Pg-Length  Quit",
        Action::Submenu(PRINT_MARGINS),
    ),
    MenuItem::new("Quit", "Return to Print File.", Action::Back),
];

const PRINT_MARGINS: &[MenuItem] = &[
    MenuItem::new(
        "Left",
        "Set the left margin.",
        Action::Prompt(Prompt::PrintMargin(Margin::Left)),
    ),
    MenuItem::new(
        "Right",
        "Set the right margin.",
        Action::Prompt(Prompt::PrintMargin(Margin::Right)),
    ),
    MenuItem::new(
        "Top",
        "Set the top margin.",
        Action::Prompt(Prompt::PrintMargin(Margin::Top)),
    ),
    MenuItem::new(
        "Bottom",
        "Set the bottom margin.",
        Action::Prompt(Prompt::PrintMargin(Margin::Bottom)),
    ),
    MenuItem::new(
        "Pg-Length",
        "Set the page length.",
        Action::Prompt(Prompt::PrintMargin(Margin::PageLength)),
    ),
    MenuItem::new("Quit", "Return to Options.", Action::Back),
];

const PRINT_CLEAR: &[MenuItem] = &[
    MenuItem::new(
        "All",
        "Clear the range and restore all print defaults.",
        Action::PrintClear(PrintClear::All),
    ),
    MenuItem::new(
        "Range",
        "Clear the print range.",
        Action::PrintClear(PrintClear::Range),
    ),
    MenuItem::new(
        "Format",
        "Restore default margins and page length.",
        Action::PrintClear(PrintClear::Format),
    ),
];

const GRAPH: &[MenuItem] = &[
    MenuItem::new(
        "Type",
        "Line  Bar  XY  Stacked-Bar  Pie",
        Action::Submenu(GRAPH_TYPE),
    ),
    MenuItem::new(
        "X",
        "Set category labels or numeric X values for XY.",
        Action::Prompt(Prompt::GraphRange(0)),
    ),
    graph_series("A", 1),
    graph_series("B", 2),
    graph_series("C", 3),
    graph_series("D", 4),
    graph_series("E", 5),
    graph_series("F", 6),
    MenuItem::new("Reset", "Restore all graph defaults.", Action::GraphReset),
    MenuItem::new(
        "View",
        "Display the current graph. Press any key to return.",
        Action::GraphView,
    ),
    MenuItem::unavailable("Save"),
    MenuItem::new("Options", "Titles  Quit", Action::Submenu(GRAPH_OPTIONS)),
    MenuItem::unavailable("Name"),
    MenuItem::new("Quit", "Return to the worksheet.", Action::Cancel),
];

const fn graph_series(name: &'static str, index: usize) -> MenuItem {
    MenuItem::new(
        name,
        "Set the numeric data for this series.",
        Action::Prompt(Prompt::GraphRange(index)),
    )
}

const GRAPH_TYPE: &[MenuItem] = &[
    MenuItem::new(
        "Line",
        "Connect values by category.",
        Action::GraphType(GraphType::Line),
    ),
    MenuItem::new(
        "Bar",
        "Draw adjacent bars for each category.",
        Action::GraphType(GraphType::Bar),
    ),
    MenuItem::new(
        "XY",
        "Plot each series against the numeric X range.",
        Action::GraphType(GraphType::Xy),
    ),
    MenuItem::new(
        "Stacked-Bar",
        "Stack series values by category.",
        Action::GraphType(GraphType::StackedBar),
    ),
    MenuItem::new(
        "Pie",
        "Draw slices from positive values in series A.",
        Action::GraphType(GraphType::Pie),
    ),
];

const GRAPH_OPTIONS: &[MenuItem] = &[
    MenuItem::new(
        "Titles",
        "First  Second  X-Axis  Y-Axis",
        Action::Submenu(GRAPH_TITLES),
    ),
    MenuItem::new("Quit", "Return to Graph.", Action::Back),
];

const GRAPH_TITLES: &[MenuItem] = &[
    MenuItem::new(
        "First",
        "Set the first title line.",
        Action::Prompt(Prompt::GraphTitle(GraphTitle::First)),
    ),
    MenuItem::new(
        "Second",
        "Set the second title line.",
        Action::Prompt(Prompt::GraphTitle(GraphTitle::Second)),
    ),
    MenuItem::new(
        "X-Axis",
        "Set the horizontal axis title.",
        Action::Prompt(Prompt::GraphTitle(GraphTitle::X)),
    ),
    MenuItem::new(
        "Y-Axis",
        "Set the vertical axis title.",
        Action::Prompt(Prompt::GraphTitle(GraphTitle::Y)),
    ),
    MenuItem::new("Quit", "Return to Graph Options.", Action::Back),
];

const DATA: &[MenuItem] = &[
    MenuItem::new(
        "Query",
        "Find or extract database records.",
        Action::Submenu(QUERY),
    ),
    MenuItem::new(
        "Sort",
        "Sort worksheet rows by a key column.",
        Action::Submenu(SORT),
    ),
    MenuItem::new("Table", "1  2", Action::Submenu(DATA_TABLE)),
    MenuItem::new(
        "Distribution",
        "Count values in bins.",
        Action::Prompt(Prompt::DistributionValues),
    ),
    MenuItem::new(
        "Fill",
        "Fill a range with a numeric sequence.",
        Action::Prompt(Prompt::FillRange),
    ),
    MenuItem::unavailable("Matrix"),
    MenuItem::unavailable("Parse"),
];

const DATA_TABLE: &[MenuItem] = &[
    MenuItem::new(
        "1",
        "Calculate a table for one input cell.",
        Action::Prompt(Prompt::TableRange),
    ),
    MenuItem::unavailable("2"),
];

const QUERY: &[MenuItem] = &[
    MenuItem::new(
        "Input",
        "Set the database table range.",
        Action::Prompt(Prompt::QueryRange(QueryRange::Input)),
    ),
    MenuItem::new(
        "Criterion",
        "Set the criteria range.",
        Action::Prompt(Prompt::QueryRange(QueryRange::Criterion)),
    ),
    MenuItem::new(
        "Output",
        "Set the output field headers.",
        Action::Prompt(Prompt::QueryRange(QueryRange::Output)),
    ),
    MenuItem::new(
        "Extract",
        "Copy matching records to the output range.",
        Action::QueryExtract,
    ),
    MenuItem::new(
        "Find",
        "Visit the records that match the criteria.",
        Action::QueryFind,
    ),
    MenuItem::new("Reset", "Clear the query settings.", Action::QueryReset),
    MenuItem::new("Quit", "Return to the worksheet.", Action::Cancel),
];

const SORT: &[MenuItem] = &[
    MenuItem::new(
        "Data-Range",
        "Set the rectangle to sort.",
        Action::Prompt(Prompt::SortRange),
    ),
    MenuItem::new(
        "Primary-Key",
        "Set the key column and sort direction.",
        Action::Prompt(Prompt::SortKey(SortKeySlot::Primary)),
    ),
    MenuItem::new(
        "Secondary-Key",
        "Set an optional key to break primary order ties.",
        Action::Prompt(Prompt::SortKey(SortKeySlot::Secondary)),
    ),
    MenuItem::new("Reset", "Clear the sort settings.", Action::SortReset),
    MenuItem::new("Go", "Sort the data range.", Action::SortGo),
    MenuItem::new("Quit", "Return to the worksheet.", Action::Cancel),
];

const SORT_ORDER: &[MenuItem] = &[
    MenuItem::new(
        "Ascending",
        "Sort by increasing values.",
        Action::SortDirection(false),
    ),
    MenuItem::new(
        "Descending",
        "Sort by decreasing values.",
        Action::SortDirection(true),
    ),
];

const SYSTEM: &[MenuItem] = &[MenuItem::unavailable("DOS")];

static QUIT: &[MenuItem] = &[
    MenuItem::new("No", "Return to the worksheet.", Action::Cancel),
    MenuItem::new("Yes", "Exit Lotus 1-2-3.", Action::Quit),
];
