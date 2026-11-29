//! Formatted text reports for Print File.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Component, PathBuf};

use chrono::Local;

use crate::sheet::{Address, CellContent, CellRange, Sheet};
use crate::wk1::encode_text;

const PAGE_TEXT_GAP: usize = 2;

pub(crate) struct PrintFile {
    pub path: PathBuf,
    pub replace: bool,
}

impl PrintFile {
    pub fn open(name: &str) -> Result<Self, String> {
        let name = name.trim();
        let mut path = PathBuf::from(name);
        if name.contains(['\\', ':'])
            || !matches!(path.components().next(), Some(Component::Normal(part)) if part == OsStr::new(name))
        {
            return Err("Enter a report filename in the working directory".to_owned());
        }
        if path.extension().is_none() {
            path.set_extension("prn");
        }
        let replace = match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() => true,
            Ok(_) => return Err("The report filename must identify a regular file".to_owned()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.to_string()),
        };
        Ok(Self { path, replace })
    }

    pub fn write(&mut self, sheet: &Sheet, settings: &PrintSettings) -> io::Result<()> {
        let range = settings
            .range
            .ok_or_else(|| io::Error::other("Set Range before printing"))?;
        let report = Report::new(sheet, range, &settings.format)?;
        let date = Local::now().format("%d-%b-%y").to_string();
        crate::write_atomic(&self.path, self.replace, |file| {
            let mut writer = BufWriter::new(file);
            report.write(&mut writer, &date)?;
            writer.flush()
        })?;
        self.replace = true;
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct PrintSettings {
    pub range: Option<CellRange>,
    pub format: PrintFormat,
}

pub(crate) struct PrintFormat {
    pub header: String,
    pub footer: String,
    pub border_columns: Option<CellRange>,
    pub border_rows: Option<CellRange>,
    pub cell_formulas: bool,
    pub formatted: bool,
    margins: Margins,
}

impl Default for PrintFormat {
    fn default() -> Self {
        Self {
            header: String::new(),
            footer: String::new(),
            border_columns: None,
            border_rows: None,
            cell_formulas: false,
            formatted: true,
            margins: Margins {
                left: 4,
                right: 76,
                top: 2,
                bottom: 2,
                length: 66,
            },
        }
    }
}

impl PrintFormat {
    pub fn clear_margins(&mut self) {
        self.margins = Margins {
            left: 0,
            right: 1000,
            top: 0,
            bottom: 0,
            length: self.margins.length,
        };
    }

    pub fn clear_borders(&mut self) {
        self.border_columns = None;
        self.border_rows = None;
    }

    pub fn reset_page_layout(&mut self) {
        self.margins = Self::default().margins;
    }
}

struct Margins {
    left: usize,
    right: usize,
    top: usize,
    bottom: usize,
    length: usize,
}

#[derive(Clone, Copy)]
pub(crate) enum Margin {
    Left,
    Right,
    Top,
    Bottom,
    PageLength,
}

impl Margin {
    pub fn get(self, format: &PrintFormat) -> usize {
        let margins = &format.margins;
        match self {
            Self::Left => margins.left,
            Self::Right => margins.right,
            Self::Top => margins.top,
            Self::Bottom => margins.bottom,
            Self::PageLength => margins.length,
        }
    }

    pub fn set(self, format: &mut PrintFormat, text: &str) -> Result<(), String> {
        let range = match self {
            Self::Left | Self::Right => 0..=1000,
            Self::Top | Self::Bottom => 0..=240,
            Self::PageLength => 1..=1000,
        };
        let value = text
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|value| range.contains(value))
            .ok_or_else(|| format!("Enter a number from {} to {}", range.start(), range.end()))?;
        let margins = &mut format.margins;
        match self {
            Self::Left => margins.left = value,
            Self::Right => margins.right = value,
            Self::Top => margins.top = value,
            Self::Bottom => margins.bottom = value,
            Self::PageLength => margins.length = value,
        }
        Ok(())
    }
}

struct Report<'a> {
    sheet: &'a Sheet,
    range: CellRange,
    format: &'a PrintFormat,
    width: usize,
    height: Option<usize>,
}

impl<'a> Report<'a> {
    fn new(sheet: &'a Sheet, range: CellRange, format: &'a PrintFormat) -> io::Result<Self> {
        let margins = &format.margins;
        let width = margins
            .right
            .checked_sub(margins.left)
            .filter(|&width| width > 0)
            .ok_or_else(|| io::Error::other("Right margin must be greater than Left"))?;
        let height = if format.formatted {
            Some(
                margins
                    .length
                    .checked_sub(margins.top + margins.bottom + 2 * (1 + PAGE_TEXT_GAP))
                    .filter(|&height| height > 0)
                    .ok_or_else(|| {
                        io::Error::other("Page length leaves no room for worksheet rows")
                    })?,
            )
        } else {
            None
        };
        Ok(Self {
            sheet,
            range,
            format,
            width,
            height,
        })
    }

    fn bands(&self) -> io::Result<Vec<Vec<(u16, usize)>>> {
        let borders: Vec<_> = self
            .format
            .border_columns
            .into_iter()
            .flat_map(|range| {
                let (first, last) = range.endpoints();
                first.col()..=last.col()
            })
            .map(|col| (col, usize::from(self.sheet.column_width(col))))
            .collect();
        let border_width: usize = borders.iter().map(|&(_, width)| width).sum();
        let available = self
            .width
            .checked_sub(border_width)
            .filter(|&width| width > 0)
            .ok_or_else(|| {
                io::Error::other("Column borders leave no room for worksheet columns")
            })?;
        let (first, last) = self.range.endpoints();
        let mut bands = vec![borders.clone()];
        let mut remaining = available;
        for col in first.col()..=last.col() {
            let column_width = usize::from(self.sheet.column_width(col));
            if column_width > available {
                let name = Address::new(col, 0).unwrap().column_name();
                let message = if borders.is_empty() {
                    format!("Column {name} is wider than the page")
                } else {
                    format!("Column {name} does not fit beside borders")
                };
                return Err(io::Error::other(message));
            }
            if column_width > remaining {
                bands.push(borders.clone());
                remaining = available;
            }
            bands.last_mut().unwrap().push((col, column_width));
            remaining -= column_width;
        }
        Ok(bands)
    }

    fn write(&self, out: &mut impl Write, date: &str) -> io::Result<()> {
        let mut page = 0;
        if self.format.cell_formulas {
            return self.write_pages(
                out,
                date,
                &mut page,
                &[],
                self.formula_lines(),
                |out, line| self.write_line(out, &line),
            );
        }
        let border_rows: Vec<_> = self
            .format
            .border_rows
            .into_iter()
            .flat_map(|range| {
                let (first, last) = range.endpoints();
                first.row()..=last.row()
            })
            .collect();
        let (first, last) = self.range.endpoints();
        for band in self.bands()? {
            self.write_pages(
                out,
                date,
                &mut page,
                &border_rows,
                first.row()..=last.row(),
                |out, row| self.write_row(out, row, &band),
            )?;
        }
        Ok(())
    }

    fn formula_lines(&self) -> impl Iterator<Item = String> {
        self.sheet
            .cells()
            .filter(|&(address, _)| self.range.contains(address))
            .flat_map(|(address, cell)| {
                use std::fmt::Write as _;

                let metadata = self.sheet.metadata(address);
                let protected = metadata
                    .and_then(|metadata| metadata.format)
                    .is_some_and(|format| format & 0x80 != 0);
                let protection = if protected { 'P' } else { 'U' };
                let mut line = format!("{address}: [{}] {protection}", cell.format.indicator());
                if let Some(content) = &cell.content {
                    line.push(' ');
                    match content {
                        CellContent::Formula { source, .. } if source.is_empty() => {
                            line.push_str("[WK1 tokens]");
                            if let Some(tokens) =
                                metadata.and_then(|metadata| metadata.tokens.as_ref())
                            {
                                for byte in tokens {
                                    write!(line, " {byte:02X}").unwrap();
                                }
                            }
                        }
                        _ => line.push_str(&content.raw()),
                    }
                }
                let chars: Vec<_> = line.chars().collect();
                chars
                    .chunks(self.width)
                    .map(|chunk| chunk.iter().collect())
                    .collect::<Vec<_>>()
            })
    }

    fn write_pages<T: Clone, W: Write>(
        &self,
        out: &mut W,
        date: &str,
        page: &mut usize,
        repeated: &[T],
        body: impl Iterator<Item = T>,
        mut render: impl FnMut(&mut W, T) -> io::Result<()>,
    ) -> io::Result<()> {
        let Some(height) = self.height else {
            for item in repeated.iter().cloned().chain(body) {
                render(out, item)?;
            }
            return Ok(());
        };
        let capacity = height
            .checked_sub(repeated.len())
            .filter(|&capacity| capacity > 0)
            .ok_or_else(|| io::Error::other("Row borders leave no room for worksheet rows"))?;
        let margins = &self.format.margins;
        let mut body = body.peekable();
        while body.peek().is_some() {
            *page += 1;
            let page = page.to_string();
            blank_lines(out, margins.top)?;
            self.write_line(
                out,
                page_text(&self.format.header, self.width, &page, date).trim_end_matches(' '),
            )?;
            blank_lines(out, PAGE_TEXT_GAP)?;
            for item in repeated.iter().cloned() {
                render(out, item)?;
            }
            let mut count = 0;
            for item in body.by_ref().take(capacity) {
                render(out, item)?;
                count += 1;
            }
            blank_lines(out, capacity - count + PAGE_TEXT_GAP)?;
            self.write_line(
                out,
                page_text(&self.format.footer, self.width, &page, date).trim_end_matches(' '),
            )?;
            blank_lines(out, margins.bottom)?;
        }
        Ok(())
    }

    fn write_row(&self, out: &mut impl Write, row: u16, band: &[(u16, usize)]) -> io::Result<()> {
        let mut line = String::new();
        let mut spaces = 0;
        for &(col, width) in band {
            let address = Address::new(col, row).unwrap();
            let Some((text, offset)) = self
                .sheet
                .cell(address)
                .and_then(|cell| cell.display_field(width))
            else {
                spaces += width;
                continue;
            };
            line.extend(std::iter::repeat_n(' ', spaces + offset));
            line.push_str(&text);
            spaces = width - offset - text.chars().count();
        }
        self.write_line(out, line.trim_end_matches(' '))
    }

    fn write_line(&self, out: &mut impl Write, text: &str) -> io::Result<()> {
        if !text.is_empty() {
            let bytes = encode_text(text)
                .map_err(|_| io::Error::other("Report contains text outside CP437"))?;
            out.write_all(&vec![b' '; self.format.margins.left])?;
            out.write_all(&bytes)?;
        }
        out.write_all(b"\r\n")
    }
}

fn blank_lines(out: &mut impl Write, count: usize) -> io::Result<()> {
    for _ in 0..count {
        out.write_all(b"\r\n")?;
    }
    Ok(())
}

fn page_text(template: &str, width: usize, page: &str, date: &str) -> String {
    if template.is_empty() {
        return String::new();
    }
    let mut line = vec![' '; width];
    for (index, part) in template.splitn(3, '|').enumerate() {
        let text = part.replace('#', page).replace('@', date);
        let len = text.chars().count().min(width);
        let offset = match index {
            0 => 0,
            1 => (width - len) / 2,
            _ => width - len,
        };
        for (ch, cell) in text.chars().zip(&mut line[offset..]) {
            *cell = ch;
        }
    }
    line.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paginates_rows_and_columns_and_expands_local_date_and_page_fields() {
        let mut sheet = Sheet::default();
        for (name, text) in [("A1", "First"), ("A3", "Third"), ("B1", "1"), ("B3", "3")] {
            sheet.enter(Address::parse(name).unwrap(), text).unwrap();
        }
        let format = PrintFormat {
            header: "Page #".to_owned(),
            footer: "@".to_owned(),
            margins: Margins {
                left: 0,
                right: 10,
                top: 0,
                bottom: 0,
                length: 8,
            },
            ..PrintFormat::default()
        };
        let report = Report::new(&sheet, CellRange::parse("A1..B3").unwrap(), &format).unwrap();
        let mut bytes = Vec::new();
        report.write(&mut bytes, "29-Nov-26").unwrap();
        let output = String::from_utf8(bytes).unwrap();
        let lines: Vec<_> = output.lines().collect();
        assert_eq!(lines.len(), 32);
        for (page, body) in ["First", "Third", "        1", "        3"]
            .into_iter()
            .enumerate()
        {
            assert_eq!(lines[page * 8], format!("Page {}", page + 1));
            assert_eq!(lines[page * 8 + 3], body);
            assert_eq!(lines[page * 8 + 7], "29-Nov-26");
        }
    }

    #[test]
    fn stage_8f_page_fields_expand_into_three_aligned_sections() {
        assert_eq!(
            page_text("Inventory|@|Page #", 29, "12", "29-Nov-26"),
            "Inventory 29-Nov-26   Page 12"
        );
        assert_eq!(page_text("||#", 4, "12", ""), "  12");
    }

    #[test]
    fn stage_8f_row_and_column_borders_repeat_with_the_corner_on_every_page() {
        let mut sheet = Sheet::default();
        sheet.set_global_width(3);
        for (name, text) in [
            ("A1", "TL"),
            ("B1", "X"),
            ("C1", "Y"),
            ("A2", "R2"),
            ("B2", "B2"),
            ("C2", "C2"),
            ("A3", "R3"),
            ("B3", "B3"),
            ("C3", "C3"),
        ] {
            sheet.enter(Address::parse(name).unwrap(), text).unwrap();
        }
        let mut format = PrintFormat {
            header: "#".to_owned(),
            border_columns: CellRange::parse("A8"),
            border_rows: CellRange::parse("I1"),
            ..PrintFormat::default()
        };
        format.clear_margins();
        Margin::Right.set(&mut format, "6").unwrap();
        Margin::PageLength.set(&mut format, "8").unwrap();
        let range = CellRange::parse("B2..C3").unwrap();
        let mut bytes = Vec::new();
        Report::new(&sheet, range, &format)
            .unwrap()
            .write(&mut bytes, "")
            .unwrap();
        let output = String::from_utf8(bytes).unwrap();
        let lines = output.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 32);
        for (index, (border, body)) in [
            ("TL X", "R2 B2"),
            ("TL X", "R3 B3"),
            ("TL Y", "R2 C2"),
            ("TL Y", "R3 C3"),
        ]
        .into_iter()
        .enumerate()
        {
            let page = index * 8;
            assert_eq!(lines[page], (index + 1).to_string());
            assert_eq!(lines[page + 3], border);
            assert_eq!(lines[page + 4], body);
        }

        Margin::PageLength.set(&mut format, "7").unwrap();
        let report = Report::new(&sheet, range, &format).unwrap();
        assert_eq!(
            report.write(&mut Vec::new(), "").unwrap_err().to_string(),
            "Row borders leave no room for worksheet rows"
        );
        format.formatted = false;
        let mut bytes = Vec::new();
        Report::new(&sheet, range, &format)
            .unwrap()
            .write(&mut bytes, "")
            .unwrap();
        assert_eq!(
            bytes,
            b"TL X\r\nR2 B2\r\nR3 B3\r\nTL Y\r\nR2 C2\r\nR3 C3\r\n"
        );

        format.clear_borders();
        format.formatted = true;
        assert!(
            Report::new(&sheet, range, &format)
                .unwrap()
                .write(&mut Vec::new(), "")
                .is_ok()
        );
    }

    #[test]
    fn stage_8f_formula_listing_ignores_borders_and_preserves_raw_source_when_wrapping() {
        let mut sheet = Sheet::default();
        for (name, text) in [("A1", "7"), ("B1", "+ A1 * 2"), ("B2", "'Outside")] {
            sheet.enter(Address::parse(name).unwrap(), text).unwrap();
        }
        let mut format = PrintFormat {
            header: "Ignored Header".to_owned(),
            footer: "Ignored Footer".to_owned(),
            border_columns: CellRange::parse("A1..Z1"),
            border_rows: CellRange::parse("A1..A99"),
            cell_formulas: true,
            formatted: false,
            ..PrintFormat::default()
        };
        Margin::Left.set(&mut format, "1").unwrap();
        Margin::Right.set(&mut format, "13").unwrap();
        Margin::PageLength.set(&mut format, "1").unwrap();
        let report = Report::new(&sheet, CellRange::parse("A1..B1").unwrap(), &format).unwrap();
        let mut bytes = Vec::new();
        report.write(&mut bytes, "").unwrap();
        assert_eq!(bytes, b" A1: [G] U 7\r\n B1: [G] U + \r\n A1 * 2\r\n");
    }

    #[test]
    fn stage_8f_no_margins_preserves_page_length() {
        let mut format = PrintFormat::default();
        Margin::PageLength.set(&mut format, "37").unwrap();
        format.clear_margins();
        assert_eq!(Margin::Left.get(&format), 0);
        assert_eq!(Margin::Right.get(&format), 1000);
        assert_eq!(Margin::Top.get(&format), 0);
        assert_eq!(Margin::Bottom.get(&format), 0);
        assert_eq!(Margin::PageLength.get(&format), 37);
        format.reset_page_layout();
        assert_eq!(Margin::Left.get(&format), 4);
        assert_eq!(Margin::Right.get(&format), 76);
        assert_eq!(Margin::PageLength.get(&format), 66);
    }
}
