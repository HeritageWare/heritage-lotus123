//! Formatted text reports for Print File.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Component, PathBuf};

use chrono::Local;

use crate::sheet::{Address, CellRange, Sheet};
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
    margins: Margins,
}

impl Default for PrintFormat {
    fn default() -> Self {
        Self {
            header: String::new(),
            footer: String::new(),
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
    pub fn reset_margins(&mut self) {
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
    height: usize,
    bands: Vec<Vec<(u16, usize)>>,
}

impl<'a> Report<'a> {
    fn new(sheet: &'a Sheet, range: CellRange, format: &'a PrintFormat) -> io::Result<Self> {
        let margins = &format.margins;
        let width = margins
            .right
            .checked_sub(margins.left)
            .filter(|&width| width > 0)
            .ok_or_else(|| io::Error::other("Right margin must be greater than Left"))?;
        let height = margins
            .length
            .checked_sub(margins.top + margins.bottom + 2 * (1 + PAGE_TEXT_GAP))
            .filter(|&height| height > 0)
            .ok_or_else(|| io::Error::other("Page length leaves no room for worksheet rows"))?;
        let (first, last) = range.endpoints();
        let mut bands = vec![Vec::new()];
        let mut remaining = width;
        for col in first.col()..=last.col() {
            let column_width = usize::from(sheet.column_width(col));
            if column_width > width {
                let name = Address::new(col, 0).unwrap().column_name();
                return Err(io::Error::other(format!(
                    "Column {name} is wider than the page"
                )));
            }
            if column_width > remaining {
                bands.push(Vec::new());
                remaining = width;
            }
            bands.last_mut().unwrap().push((col, column_width));
            remaining -= column_width;
        }
        Ok(Self {
            sheet,
            range,
            format,
            width,
            height,
            bands,
        })
    }

    fn write(&self, out: &mut impl Write, date: &str) -> io::Result<()> {
        let margins = &self.format.margins;
        let (first, last) = self.range.endpoints();
        let rows = first.row()..=last.row();
        let mut page = 0;
        for band in &self.bands {
            for start in rows.clone().step_by(self.height) {
                page += 1;
                let page = page.to_string();
                let end = (*rows.end()).min(start + self.height as u16 - 1);
                blank_lines(out, margins.top)?;
                self.write_line(
                    out,
                    &page_text(&self.format.header, self.width, &page, date),
                )?;
                blank_lines(out, PAGE_TEXT_GAP)?;
                for row in start..=end {
                    self.write_row(out, row, band)?;
                }
                blank_lines(
                    out,
                    self.height - usize::from(end - start + 1) + PAGE_TEXT_GAP,
                )?;
                self.write_line(
                    out,
                    &page_text(&self.format.footer, self.width, &page, date),
                )?;
                blank_lines(out, margins.bottom)?;
            }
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
        self.write_line(out, &line)
    }

    fn write_line(&self, out: &mut impl Write, text: &str) -> io::Result<()> {
        let text = text.trim_end_matches(' ');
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
}
