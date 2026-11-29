//! Worksheet viewports and split window navigation.

use std::ops::Range;

use heritage_dos_console::{COLS, KeyCode, ScreenBuffer};

use super::{FIRST_ROW, HEADER, HEADING, Mode, SELECTED, STATUS, Session, TEXT};
use crate::sheet::{Address, COLUMNS, CellRange, ROWS, WorksheetTitles};

const GUTTER: usize = 5;

#[derive(Clone, Copy, Default)]
pub(super) struct Viewport {
    pub address: Address,
    pub left: u16,
    pub top: u16,
}

#[derive(Clone, Copy)]
pub(super) struct Window {
    split: Split,
    other: Viewport,
    second_active: bool,
    synced: bool,
}

impl Window {
    fn grids(self) -> (Grid, Grid) {
        let [first, second] = self.split.grids();
        if self.second_active {
            (second, first)
        } else {
            (first, second)
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum WindowCommand {
    Horizontal,
    Vertical,
    Sync,
    Unsync,
    Clear,
}

#[derive(Clone, Copy)]
enum Split {
    Horizontal(usize),
    Vertical(usize),
}

impl Split {
    fn grids(self) -> [Grid; 2] {
        match self {
            Self::Horizontal(at) => [
                Grid { bottom: at, ..FULL },
                Grid {
                    heading: at,
                    ..FULL
                },
            ],
            Self::Vertical(at) => [Grid { right: at, ..FULL }, Grid { left: at, ..FULL }],
        }
    }
}

#[derive(Clone, Copy)]
struct Grid {
    heading: usize,
    bottom: usize,
    left: usize,
    right: usize,
}

const FULL: Grid = Grid {
    heading: HEADING,
    bottom: STATUS,
    left: 0,
    right: COLS,
};

impl Grid {
    fn rows(self) -> u16 {
        (self.bottom - self.heading - 1) as u16
    }

    fn width(self) -> usize {
        self.right - self.left - GUTTER
    }
}

impl Session {
    pub(super) fn set_window(&mut self, command: WindowCommand) -> Result<(), &'static str> {
        let split = match command {
            WindowCommand::Clear => {
                self.window = None;
                self.select(self.view.address);
                return Ok(());
            }
            WindowCommand::Sync | WindowCommand::Unsync => {
                if let Some(window) = &mut self.window {
                    window.synced = matches!(command, WindowCommand::Sync);
                    self.select(self.view.address);
                }
                return Ok(());
            }
            WindowCommand::Horizontal | WindowCommand::Vertical if self.window.is_some() => {
                return Err("Clear the current split before opening another window");
            }
            WindowCommand::Horizontal => {
                let row = self.view.address.row();
                let offset = self
                    .visible_rows(self.view, FULL)
                    .position(|visible| visible == row)
                    .filter(|&offset| offset > 0)
                    .ok_or("Move the cell pointer below the first visible row")?;
                Split::Horizontal((FIRST_ROW + offset).min(STATUS - 2))
            }
            WindowCommand::Vertical => {
                let col = self.view.address.col();
                let at = self
                    .visible_columns(self.view, FULL)
                    .find_map(|(visible, start, _)| (visible == col).then_some(start))
                    .filter(|&start| start > GUTTER)
                    .ok_or("Move the cell pointer right of the first visible column")?;
                Split::Vertical(at.min(COLS - GUTTER - 1))
            }
        };

        let [first, second] = split.grids();
        let mut other = self.view;
        match split {
            Split::Horizontal(_) => {
                let row = self.visible_rows(other, first).last().unwrap();
                other.address = Address::new(other.address.col(), row).unwrap();
                self.view.top = self.view.address.row();
            }
            Split::Vertical(_) => {
                let (col, _, _) = self.visible_columns(other, first).last().unwrap();
                other.address = Address::new(col, other.address.row()).unwrap();
                self.view.left = self.view.address.col();
            }
        }
        self.view = self.fit_view(self.view, second);
        self.window = Some(Window {
            split,
            other,
            second_active: true,
            synced: true,
        });
        Ok(())
    }

    pub(super) fn switch_window(&mut self) {
        if let Some(window) = &mut self.window {
            std::mem::swap(&mut self.view, &mut window.other);
            window.second_active = !window.second_active;
        }
    }

    fn grid(&self) -> Grid {
        self.window.map_or(FULL, |window| window.grids().0)
    }

    pub(super) fn navigate(&mut self, code: KeyCode) {
        use KeyCode::*;

        let grid = self.grid();
        let titles = self.pane_titles(grid);
        let page = grid.rows() - titles.rows.len() as u16;
        let mut col = self.view.address.col();
        let mut row = self.view.address.row();
        match code {
            Up => row = row.saturating_sub(1),
            Down => row = (row + 1).min(ROWS - 1),
            Left => col = col.saturating_sub(1),
            Right => col = (col + 1).min(COLUMNS - 1),
            Home => {
                col = titles.columns.end;
                row = titles.rows.end;
                self.view.left = col;
                self.view.top = row;
            }
            PageUp => {
                row = row.saturating_sub(page);
                self.view.top = self.view.top.saturating_sub(page);
            }
            PageDown => {
                row = (row + page).min(ROWS - 1);
                self.view.top = (self.view.top + page).min(ROWS - page);
            }
            Tab => {
                if let Some((last, _, _)) = self.visible_columns(self.view, grid).last()
                    && last + 1 < COLUMNS
                {
                    col = last + 1;
                    self.view.left = col;
                }
            }
            BackTab => {
                let available = grid.width() - self.title_width(&titles.columns);
                let mut width = 0;
                while let Some(previous) = (0..self.view.left)
                    .rev()
                    .find(|col| !titles.columns.contains(col))
                {
                    let next = self.column_width(previous).min(available);
                    if width + next > available {
                        break;
                    }
                    width += next;
                    self.view.left = previous;
                }
                col = self.view.left;
            }
            _ => return,
        }
        self.select(Address::new(col, row).unwrap());
    }

    pub(super) fn select(&mut self, address: Address) {
        self.view.address = address;
        if self.window.is_none() {
            let titles = &self.sheet.titles;
            let col = address.col();
            let selected_width = if titles.columns.contains(&col) {
                0
            } else {
                self.column_width(col)
            };
            if self.title_width(&titles.columns) + selected_width > FULL.width() {
                self.sheet.titles.columns = 0..0;
            }
            if self.sheet.titles.rows.len() >= usize::from(FULL.rows()) {
                self.sheet.titles.rows = 0..0;
            }
        }
        self.view = self.fit_view(self.view, self.grid());
        if let Some(mut window) = self.window {
            let (_, grid) = window.grids();
            let mut other = self.fit_view(window.other, grid);
            if window.synced {
                match window.split {
                    Split::Horizontal(_) => {
                        other.left = self.view.left;
                        if !self
                            .visible_columns(other, grid)
                            .any(|(col, _, _)| col == other.address.col())
                        {
                            other.address =
                                Address::new(address.col(), other.address.row()).unwrap();
                        }
                    }
                    Split::Vertical(_) => {
                        other.top = self.view.top;
                        if !self
                            .visible_rows(other, grid)
                            .any(|row| row == other.address.row())
                        {
                            other.address =
                                Address::new(other.address.col(), address.row()).unwrap();
                        }
                    }
                }
            }
            window.other = other;
            self.window = Some(window);
        }
    }

    fn fit_view(&self, mut view: Viewport, grid: Grid) -> Viewport {
        let titles = self.pane_titles(grid);
        let col = view.address.col();
        if !titles.columns.contains(&col) {
            view.left = view.left.min(col);
            let available = grid.width() - self.title_width(&titles.columns);
            let mut width = 0;
            for visible in (view.left..=col)
                .rev()
                .filter(|col| !titles.columns.contains(col))
            {
                width += self.column_width(visible).min(available);
                if width > available {
                    view.left = visible + 1;
                    break;
                }
            }
        }
        let row = view.address.row();
        if !titles.rows.contains(&row) {
            let scrollable = usize::from(grid.rows()) - titles.rows.len();
            let earliest = (0..=row)
                .rev()
                .filter(|row| !titles.rows.contains(row))
                .nth(scrollable - 1)
                .unwrap_or(0);
            view.top = view.top.clamp(earliest, row);
        }
        if titles.columns.contains(&view.left) {
            view.left = titles.columns.end;
        }
        if titles.rows.contains(&view.top) {
            view.top = titles.rows.end;
        }
        view
    }

    fn pane_titles(&self, grid: Grid) -> WorksheetTitles {
        let mut titles = self.sheet.titles.clone();
        if self.title_width(&titles.columns) >= grid.width() {
            titles.columns = 0..0;
        }
        if titles.rows.len() >= usize::from(grid.rows()) {
            titles.rows = 0..0;
        }
        titles
    }

    fn column_width(&self, col: u16) -> usize {
        usize::from(self.sheet.column_width(col))
    }

    fn title_width(&self, titles: &Range<u16>) -> usize {
        titles.clone().map(|col| self.column_width(col)).sum()
    }

    fn visible_rows(&self, view: Viewport, grid: Grid) -> impl Iterator<Item = u16> {
        title_and_scroll(self.pane_titles(grid).rows, view.top, ROWS).take(usize::from(grid.rows()))
    }

    fn visible_columns(
        &self,
        view: Viewport,
        grid: Grid,
    ) -> impl Iterator<Item = (u16, usize, usize)> {
        let titles = self.pane_titles(grid).columns;
        let available = grid.width() - self.title_width(&titles);
        title_and_scroll(titles.clone(), view.left, COLUMNS).scan(
            grid.left + GUTTER,
            move |left, col| {
                let mut width = self.column_width(col);
                if !titles.contains(&col) {
                    width = width.min(available);
                }
                let start = *left;
                *left += width;
                (*left <= grid.right).then_some((col, start, width))
            },
        )
    }

    pub(super) fn draw_grid(&self, screen: &mut ScreenBuffer) {
        let selection = match &self.mode {
            Mode::Input(entry) => entry
                .point
                .as_ref()
                .and_then(|point| point.anchor)
                .map_or_else(
                    || self.active_range(),
                    |anchor| CellRange::new(anchor, self.view.address),
                ),
            _ => self.active_range(),
        };
        if let Some(window) = self.window {
            let (active, other) = window.grids();
            let (current_number, other_number) = if window.second_active {
                ("2", "1")
            } else {
                ("1", "2")
            };
            self.draw_pane(screen, window.other, other, None);
            screen.write_str(other.heading, other.left, other_number, HEADER);
            self.draw_pane(screen, self.view, active, Some(selection));
            screen.write_str(active.heading, active.left, current_number, SELECTED);
        } else {
            self.draw_pane(screen, self.view, FULL, Some(selection));
        }
    }

    fn draw_pane(
        &self,
        screen: &mut ScreenBuffer,
        view: Viewport,
        grid: Grid,
        selection: Option<CellRange>,
    ) {
        screen.clear_region(
            grid.heading,
            grid.left,
            grid.heading,
            grid.right - 1,
            HEADER,
        );
        screen.clear_region(
            grid.heading + 1,
            grid.left,
            grid.bottom - 1,
            grid.left + GUTTER - 1,
            HEADER,
        );
        let rows: Vec<_> = self.visible_rows(view, grid).collect();

        for (offset, row) in rows.iter().enumerate() {
            screen.write_str(
                grid.heading + 1 + offset,
                grid.left,
                &format!("{:>4}", row + 1),
                HEADER,
            );
        }
        for (col, start, width) in self.visible_columns(view, grid) {
            let heading = Address::new(col, 0).unwrap().column_name();
            let heading: String = heading.chars().take(width).collect();
            screen.write_str(
                grid.heading,
                start + (width - heading.len()) / 2,
                &heading,
                HEADER,
            );
            for (offset, &row) in rows.iter().enumerate() {
                let address = Address::new(col, row).unwrap();
                let row = grid.heading + 1 + offset;
                let attr = if selection.is_some_and(|range| range.contains(address)) {
                    screen.clear_region(row, start, row, start + width - 1, SELECTED);
                    if address == view.address {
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
}

fn title_and_scroll(titles: Range<u16>, start: u16, end: u16) -> impl Iterator<Item = u16> {
    titles
        .clone()
        .chain((start..end).filter(move |index| !titles.contains(index)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet::{MAX_WIDTH, Sheet};

    #[test]
    fn stage_8f_horizontal_window_handles_last_visible_row() {
        let mut session = Session::new(Sheet::default(), None);
        session.select(Address::parse("A20").unwrap());
        session.set_window(WindowCommand::Horizontal).unwrap();
        let window = session.window.unwrap();
        let (lower, upper) = window.grids();
        assert_eq!(lower.rows(), 1);
        assert_eq!(upper.rows(), 18);
        assert_eq!(
            session
                .visible_rows(session.view, lower)
                .collect::<Vec<_>>(),
            [19]
        );
        assert_eq!(window.other.address, Address::parse("A18").unwrap());
        session.navigate(KeyCode::Down);
        assert_eq!(session.view.top, 20);
        assert_eq!(session.window.unwrap().other.top, 0);
    }

    #[test]
    fn stage_8f_vertical_window_keeps_overwide_columns_selectable() {
        let mut sheet = Sheet::default();
        sheet.set_column_width(0, 74);
        sheet.set_column_width(2, MAX_WIDTH);
        sheet.set_column_width(1, 1);
        let mut session = Session::new(sheet, None);
        session.select(Address::parse("B1").unwrap());
        session.set_window(WindowCommand::Vertical).unwrap();
        let (right, left) = session.window.unwrap().grids();
        assert_eq!(right.width(), 1);
        assert_eq!(left.width(), 69);
        session.navigate(KeyCode::Right);
        assert_eq!(
            session
                .visible_columns(session.view, right)
                .collect::<Vec<_>>(),
            [(2, 79, 1)]
        );
        session.switch_window();
        assert_eq!(session.view.address, Address::parse("A1").unwrap());
        session.set_window(WindowCommand::Clear).unwrap();
        assert_eq!(
            session.visible_columns(session.view, FULL).next(),
            Some((0, 5, 74))
        );
    }

    #[test]
    fn stage_8f_window_commands_validate_split_without_losing_current_view() {
        let mut session = Session::new(Sheet::default(), None);
        assert!(session.set_window(WindowCommand::Horizontal).is_err());
        assert!(session.set_window(WindowCommand::Vertical).is_err());
        session.navigate(KeyCode::Down);
        session.set_window(WindowCommand::Horizontal).unwrap();
        assert!(session.set_window(WindowCommand::Vertical).is_err());
        assert_eq!(session.view.address, Address::parse("A2").unwrap());
        session.switch_window();
        assert_eq!(session.view.address, Address::parse("A1").unwrap());
    }
}
