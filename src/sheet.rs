//! Sparse in-memory worksheet and import of supported WK1 cells.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fmt;
use std::ops::Range;
use std::path::Path;

use heritage_dos_console::{CodePage, decode_byte};

use crate::formula::{self, CalcValue, Formula, ParseError};
use crate::wk1::{self, FormulaCache, Value, Worksheet};

pub const COLUMNS: u16 = 256;
pub const ROWS: u16 = 8192;
pub const DEFAULT_WIDTH: u8 = 9;
pub const MAX_WIDTH: u8 = (heritage_dos_console::COLS - 5) as u8;
pub const MAX_DECIMALS: u8 = 15;

/// A zero-based grid address ordered by row, then column.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Address {
    row: u16,
    col: u16,
}

impl Address {
    pub fn new(col: u16, row: u16) -> Option<Self> {
        (col < COLUMNS && row < ROWS).then_some(Self { row, col })
    }

    pub fn col(self) -> u16 {
        self.col
    }

    pub fn row(self) -> u16 {
        self.row
    }

    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let row_start = text.bytes().position(|byte| !byte.is_ascii_alphabetic())?;
        let (col, row) = text.split_at(row_start);
        Self::from_names(col, row)
    }

    pub(crate) fn from_names(col: &str, row: &str) -> Option<Self> {
        if col.is_empty()
            || col.len() > 2
            || !col.bytes().all(|byte| byte.is_ascii_alphabetic())
            || !row.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        let col = col.bytes().fold(0, |index, byte| {
            26 * index + u16::from(byte.to_ascii_uppercase() - b'A' + 1)
        });
        Self::new(col - 1, row.parse::<u16>().ok()?.checked_sub(1)?)
    }

    pub fn column_name(self) -> String {
        let mut index = self.col;
        let last = (b'A' + (index % 26) as u8) as char;
        if index < 26 {
            return last.to_string();
        }
        index = index / 26 - 1;
        let first = (b'A' + index as u8) as char;
        format!("{first}{last}")
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.column_name(), self.row + 1)
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct CellRange {
    first: Address,
    last: Address,
}

impl CellRange {
    pub fn new(a: Address, b: Address) -> Self {
        Self {
            first: Address::new(a.col().min(b.col()), a.row().min(b.row())).unwrap(),
            last: Address::new(a.col().max(b.col()), a.row().max(b.row())).unwrap(),
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (first, last) = text.split_once("..").unwrap_or((text, text));
        Some(Self::new(Address::parse(first)?, Address::parse(last)?))
    }

    pub fn contains(self, address: Address) -> bool {
        (self.first.row()..=self.last.row()).contains(&address.row())
            && self.contains_column(address.col())
    }

    pub fn contains_column(self, col: u16) -> bool {
        (self.first.col()..=self.last.col()).contains(&col)
    }

    pub(crate) fn endpoints(self) -> (Address, Address) {
        (self.first, self.last)
    }

    pub(crate) fn addresses(self) -> impl Iterator<Item = Address> {
        (self.first.row()..=self.last.row()).flat_map(move |row| {
            (self.first.col()..=self.last.col()).map(move |col| Address::new(col, row).unwrap())
        })
    }

    fn at(self, first: Address) -> Option<Self> {
        Some(Self::new(first, self.shift_to(self.last, first)?))
    }

    fn shift_to(self, address: Address, target: Address) -> Option<Address> {
        Address::new(
            target.col() + (address.col() - self.first.col()),
            target.row() + (address.row() - self.first.row()),
        )
    }
}

pub(crate) type Names = BTreeMap<String, CellRange>;

pub(crate) const NAME_BYTES: usize = 16;

pub(crate) fn range_name(text: &str) -> Option<String> {
    let text = text.trim();
    let bytes = text.as_bytes();
    let macro_name = matches!(bytes, [b'\\', letter] if letter.is_ascii_alphabetic());
    let identifier = matches!(bytes.first(), Some(b'A'..=b'Z' | b'a'..=b'z' | b'_'))
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        && !bytes
            .iter()
            .position(u8::is_ascii_digit)
            .is_some_and(|start| {
                start <= 2
                    && bytes[..start].iter().all(u8::is_ascii_alphabetic)
                    && bytes[start..].iter().all(u8::is_ascii_digit)
            });
    (bytes.len() <= NAME_BYTES && (macro_name || identifier)).then(|| text.to_ascii_uppercase())
}

impl fmt::Display for CellRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}..{}", self.first, self.last)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Format {
    #[default]
    General,
    Fixed(u8),
    Currency(u8),
    Percent(u8),
}

impl Format {
    fn from_wk1(format: u8) -> Self {
        let decimals = format & 0x0f;
        match (format & 0x70) >> 4 {
            0 => Self::Fixed(decimals),
            2 => Self::Currency(decimals),
            3 => Self::Percent(decimals),
            _ => Self::General,
        }
    }

    pub(crate) fn to_wk1(self, label: bool) -> u8 {
        match self {
            Self::General if label => 0x75,
            Self::General => 0x71,
            Self::Fixed(n) => n.min(MAX_DECIMALS),
            Self::Currency(n) => 0x20 | n.min(MAX_DECIMALS),
            Self::Percent(n) => 0x30 | n.min(MAX_DECIMALS),
        }
    }

    pub fn indicator(self) -> String {
        match self {
            Self::General => "G".to_owned(),
            Self::Fixed(decimals) => format!("F{decimals}"),
            Self::Currency(decimals) => format!("C{decimals}"),
            Self::Percent(decimals) => format!("P{decimals}"),
        }
    }

    pub fn display(self, value: CalcValue) -> String {
        self.display_value(&value)
    }

    fn display_value(self, value: &CalcValue) -> String {
        let n = match value {
            CalcValue::Err => return "ERR".to_owned(),
            CalcValue::Na => return "NA".to_owned(),
            CalcValue::Text(text) => return text.clone(),
            CalcValue::Number(n) => n,
        };
        match self {
            Self::General => n.to_string(),
            Self::Fixed(decimals) => format!("{n:.precision$}", precision = usize::from(decimals)),
            Self::Currency(decimals) => {
                let sign = if n.is_sign_negative() { "-" } else { "" };
                format!(
                    "{sign}${:.precision$}",
                    n.abs(),
                    precision = usize::from(decimals)
                )
            }
            Self::Percent(decimals) => {
                format!(
                    "{:.precision$}%",
                    n * 100.0,
                    precision = usize::from(decimals)
                )
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum CellContent {
    Number(f64),
    Label {
        prefix: char,
        text: String,
    },
    /// An empty source denotes an imported formula with an opaque token stream.
    Formula {
        source: String,
        cached: CalcValue,
    },
}

impl CellContent {
    pub fn raw(&self) -> String {
        match self {
            Self::Number(value) => value.to_string(),
            Self::Label { prefix, text } => format!("{prefix}{text}"),
            Self::Formula { source, cached } if source.is_empty() => {
                Format::General.display_value(cached)
            }
            Self::Formula { source, .. } => source.clone(),
        }
    }

    pub(crate) fn value(&self) -> CalcValue {
        match self {
            Self::Number(value) => CalcValue::Number(*value),
            Self::Label { text, .. } => CalcValue::Text(text.clone()),
            Self::Formula { cached, .. } => cached.clone(),
        }
    }

    fn numeric_value(&self) -> Option<f64> {
        match self {
            Self::Number(value)
            | Self::Formula {
                cached: CalcValue::Number(value),
                ..
            } if value.is_finite() => Some(*value),
            _ => None,
        }
    }

    fn frozen(&self) -> (Self, Option<Formula>) {
        match self {
            Self::Formula { cached, .. } => Self::from_value(cached.clone()),
            _ => (self.clone(), None),
        }
    }

    fn from_value(value: CalcValue) -> (Self, Option<Formula>) {
        match value {
            CalcValue::Number(n) => (Self::Number(n), None),
            CalcValue::Text(text) => (Self::Label { prefix: '\'', text }, None),
            error => {
                // WK1 represents worksheet errors as formula results.
                let source = if error == CalcValue::Na {
                    "@NA"
                } else {
                    "@ERR"
                };
                (
                    Self::Formula {
                        source: source.to_owned(),
                        cached: error,
                    },
                    Some(Formula::parse(source).unwrap()),
                )
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    pub content: Option<CellContent>,
    pub format: Format,
}

impl Cell {
    /// Return the visible characters and their offset within the column.
    pub(crate) fn display_field(&self, width: usize) -> Option<(String, usize)> {
        let (text, alignment) = match self.content.as_ref()? {
            CellContent::Label { prefix, text } => (text.as_str(), *prefix),
            CellContent::Formula {
                cached: CalcValue::Text(text),
                ..
            } => (text.as_str(), '\''),
            content => {
                let text = match content {
                    CellContent::Number(n) => self.format.display(CalcValue::Number(*n)),
                    CellContent::Formula { cached, .. } => self.format.display_value(cached),
                    CellContent::Label { .. } => unreachable!(),
                };
                return Some(if text.len() <= width {
                    let offset = width - text.len();
                    (text, offset)
                } else {
                    ("*".repeat(width), 0)
                });
            }
        };
        let text: String = text.chars().take(width).collect();
        let spare = width - text.chars().count();
        let offset = match alignment {
            '"' => spare,
            '^' => spare / 2,
            _ => 0,
        };
        Some((text, offset))
    }
}

#[derive(Clone, Default)]
pub(crate) struct CellMetadata {
    pub format: Option<u8>,
    pub prefix: Option<u8>,
    pub tokens: Option<Vec<u8>>,
}

/// Controls when edits refresh formula results.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Recalculation {
    #[default]
    Automatic,
    Manual,
}

#[derive(Clone, Copy)]
pub(crate) enum CombineMode {
    Copy,
    Add,
    Subtract,
}

#[derive(Clone, Copy)]
pub(crate) enum XtractMode {
    Formulas,
    Values,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct WorksheetTitles {
    pub rows: Range<u16>,
    pub columns: Range<u16>,
}

pub struct Sheet {
    cells: BTreeMap<Address, Cell>,
    formulas: BTreeMap<Address, Formula>,
    metadata: BTreeMap<Address, CellMetadata>,
    widths: [u8; COLUMNS as usize],
    pub(crate) names: Names,
    pub(crate) titles: WorksheetTitles,
    circular: bool,
    recalculation: Recalculation,
    calculation_pending: bool,
}

impl Default for Sheet {
    fn default() -> Self {
        Self {
            cells: BTreeMap::new(),
            formulas: BTreeMap::new(),
            metadata: BTreeMap::new(),
            widths: [DEFAULT_WIDTH; COLUMNS as usize],
            names: Names::new(),
            titles: WorksheetTitles::default(),
            circular: false,
            recalculation: Recalculation::Automatic,
            calculation_pending: false,
        }
    }
}

impl Sheet {
    pub fn load(path: &Path) -> Result<Self, Box<dyn Error>> {
        let bytes = wk1::read_file(path)?;
        let sheet = Worksheet::parse(&bytes)?;
        Ok(Self::from_wk1(&sheet))
    }

    pub fn from_wk1(worksheet: &Worksheet<'_>) -> Self {
        Self::import_wk1(worksheet, &formula::NamedReferences::new(&worksheet.names))
    }

    fn import_wk1(
        worksheet: &Worksheet<'_>,
        named_references: &formula::NamedReferences<'_>,
    ) -> Self {
        let mut sheet = Self {
            names: worksheet.names.clone(),
            titles: worksheet.titles.clone(),
            recalculation: worksheet.recalculation,
            ..Self::default()
        };
        let mut string_caches = HashMap::new();
        for (&col, &width) in &worksheet.widths {
            sheet.set_column_width(col, if width == 0 { DEFAULT_WIDTH } else { width });
        }
        for (index, cell) in worksheet.cells().iter().enumerate() {
            let address = Address::new(cell.column, cell.row).unwrap();
            let mut meta = CellMetadata {
                format: Some(cell.format),
                ..CellMetadata::default()
            };
            sheet.formulas.remove(&address);
            string_caches.remove(&address);
            let content = match cell.value {
                Value::Integer(value) => CellContent::Number(f64::from(value)),
                Value::Number { bits } => CellContent::Number(f64::from_bits(bits)),
                Value::Label { prefix, bytes } => {
                    meta.prefix = Some(prefix);
                    CellContent::Label {
                        prefix: match prefix {
                            b'"' => '"',
                            b'^' => '^',
                            _ => '\'',
                        },
                        text: bytes
                            .iter()
                            .map(|&byte| decode_byte(CodePage::Cp437, byte))
                            .collect(),
                    }
                }
                Value::Formula {
                    cached_bits,
                    tokens,
                } => {
                    meta.tokens = Some(tokens.to_vec());
                    let source = if let Ok((source, formula)) =
                        Formula::from_wk1(tokens, address, named_references)
                    {
                        if formula.uses_names() {
                            meta.tokens = None;
                        }
                        sheet.formulas.insert(address, formula);
                        source
                    } else {
                        String::new()
                    };
                    let cached = match worksheet.formula_text(index) {
                        Some(bytes) => {
                            let text = bytes
                                .iter()
                                .map(|&byte| decode_byte(CodePage::Cp437, byte))
                                .collect();
                            let value = CalcValue::Text(text);
                            string_caches.insert(address, value.clone());
                            value
                        }
                        None => match FormulaCache::from_bits(cached_bits) {
                            FormulaCache::Binary64(bits) => CalcValue::Number(f64::from_bits(bits)),
                            FormulaCache::Error => CalcValue::Err,
                            FormulaCache::NotAvailable => CalcValue::Na,
                        },
                    };
                    CellContent::Formula { source, cached }
                }
            };
            sheet.cells.insert(
                address,
                Cell {
                    content: Some(content),
                    format: Format::from_wk1(cell.format),
                },
            );
            sheet.metadata.insert(address, meta);
        }
        for (&address, &format) in &worksheet.blank_formats {
            sheet.formulas.remove(&address);
            string_caches.remove(&address);
            sheet.cells.insert(
                address,
                Cell {
                    content: None,
                    format: Format::from_wk1(format),
                },
            );
            sheet.metadata.insert(
                address,
                CellMetadata {
                    format: Some(format),
                    ..CellMetadata::default()
                },
            );
        }
        if sheet.recalculation == Recalculation::Automatic {
            sheet.calculate_with_caches(string_caches);
        }
        sheet
    }

    pub fn save(&self, path: &Path, replace: bool) -> Result<(), Box<dyn Error>> {
        wk1::write_file(self, path, replace)
    }

    pub(crate) fn cells(&self) -> impl Iterator<Item = (Address, &Cell)> {
        self.cells.iter().map(|(&address, cell)| (address, cell))
    }

    pub(crate) fn used_range(&self) -> Option<CellRange> {
        let first_row = self.cells.first_key_value()?.0.row();
        let last_row = self.cells.last_key_value()?.0.row();
        let (first_col, last_col) = self
            .cells
            .keys()
            .fold((COLUMNS - 1, 0), |(first, last), address| {
                (first.min(address.col()), last.max(address.col()))
            });
        Some(CellRange::new(
            Address::new(first_col, first_row).unwrap(),
            Address::new(last_col, last_row).unwrap(),
        ))
    }

    pub(crate) fn metadata(&self, address: Address) -> Option<&CellMetadata> {
        self.metadata.get(&address)
    }

    pub(crate) fn formula(&self, address: Address) -> Option<&Formula> {
        self.formulas.get(&address)
    }

    pub fn cell(&self, address: Address) -> Option<&Cell> {
        self.cells.get(&address)
    }

    pub fn named_range(&self, name: &str) -> Option<CellRange> {
        self.names.get(&range_name(name)?).copied()
    }

    pub(crate) fn resolve_range(&self, text: &str) -> Option<CellRange> {
        CellRange::parse(text).or_else(|| self.named_range(text))
    }

    pub fn define_name(&mut self, name: &str, range: CellRange) -> Result<(), ParseError> {
        self.names
            .insert(range_name(name).ok_or(ParseError)?, range);
        self.after_edit();
        Ok(())
    }

    pub fn delete_name(&mut self, name: &str) -> bool {
        if range_name(name).is_some_and(|name| self.names.remove(&name).is_some()) {
            self.after_edit();
            true
        } else {
            false
        }
    }

    pub fn reset_names(&mut self) {
        self.names.clear();
        self.after_edit();
    }

    pub(crate) fn name_from_labels(&mut self, range: CellRange, dx: i16, dy: i16) -> usize {
        let definitions: Vec<_> = self
            .addresses_in(range)
            .into_iter()
            .filter_map(|address| {
                let Some(CellContent::Label { text, .. }) = &self.cells[&address].content else {
                    return None;
                };
                let target = Address::new(
                    address.col().checked_add_signed(dx)?,
                    address.row().checked_add_signed(dy)?,
                )?;
                Some((range_name(text)?, CellRange::new(target, target)))
            })
            .collect();
        let count = definitions.len();
        self.names.extend(definitions);
        self.after_edit();
        count
    }

    pub(crate) fn evaluate(&self, expression: &str) -> Result<CalcValue, ParseError> {
        Ok(Formula::parse(expression)?.evaluate(&self.cells, &self.names))
    }

    pub(crate) fn assign(&mut self, address: Address, value: CalcValue) -> Result<(), ParseError> {
        let content = match value {
            CalcValue::Number(n) if n.is_finite() => CellContent::Number(n),
            CalcValue::Text(text) => CellContent::Label { prefix: '\'', text },
            _ => return Err(ParseError),
        };
        self.set_content(address, content, None);
        self.after_edit();
        Ok(())
    }

    pub(crate) fn fill(&mut self, range: CellRange, start: f64, step: f64, stop: f64) {
        let steps_to_stop = (stop - start) / step;
        let last = steps_to_stop.round();
        // Decimal inputs can move an integral step count by one binary64 position.
        let at_integral_step =
            last >= 1.0 && (last.next_down()..=last.next_up()).contains(&steps_to_stop);
        for (index, address) in range.addresses().enumerate() {
            let value = if index == 0 {
                start
            } else if at_integral_step && index as f64 == last {
                stop
            } else {
                step.mul_add(index as f64, start)
            };
            if !value.is_finite() || (step > 0.0 && value > stop) || (step < 0.0 && value < stop) {
                break;
            }
            self.set_content(address, CellContent::Number(value), None);
            if value == stop {
                break;
            }
        }
        self.after_edit();
    }

    pub(crate) fn extract_values(
        &mut self,
        output: CellRange,
        records: &[Address],
        columns: &[u16],
    ) -> Result<(), String> {
        let (first, last) = output.endpoints();
        let Some(start) = Address::new(first.col(), first.row() + 1) else {
            return if records.is_empty() {
                Ok(())
            } else {
                Err("Query results extend beyond row 8192".to_owned())
            };
        };
        if usize::from(ROWS - start.row()) < records.len() {
            return Err("Query results extend beyond row 8192".to_owned());
        }

        let mut cells = Vec::new();
        for (index, record) in records.iter().enumerate() {
            for (col, &field) in (first.col()..).zip(columns) {
                let from = Address::new(field, record.row()).unwrap();
                let Some(cell) = self.cells.get(&from) else {
                    continue;
                };
                let Some(content) = &cell.content else {
                    continue;
                };
                let (content, formula) = content.frozen();
                cells.push(RelocatedCell {
                    address: Address::new(col, start.row() + index as u16).unwrap(),
                    cell: Cell {
                        content: Some(content),
                        format: cell.format,
                    },
                    formula,
                    metadata: None,
                });
            }
        }
        self.clear_range(CellRange::new(
            start,
            Address::new(last.col(), ROWS - 1).unwrap(),
        ));
        self.place(cells);
        self.after_edit();
        Ok(())
    }

    pub fn column_width(&self, col: u16) -> u8 {
        self.widths[usize::from(col)]
    }

    pub fn set_column_width(&mut self, col: u16, width: u8) {
        self.widths[usize::from(col)] = width.clamp(1, MAX_WIDTH);
    }

    pub fn set_global_width(&mut self, width: u8) {
        self.widths.fill(width.clamp(1, MAX_WIDTH));
    }

    pub fn set_format(&mut self, address: Address, format: Format) {
        let cell = self.cells.entry(address).or_default();
        cell.format = format;
        if format == Format::General && cell.content.is_none() {
            self.cells.remove(&address);
            self.metadata.remove(&address);
        } else if let Some(original) = self
            .metadata
            .get_mut(&address)
            .and_then(|meta| meta.format.as_mut())
        {
            let label = matches!(cell.content, Some(CellContent::Label { .. }));
            *original = (*original & 0x80) | format.to_wk1(label);
        }
    }

    pub fn format_range(&mut self, range: CellRange, format: Format) {
        if format == Format::General {
            for address in self.addresses_in(range) {
                self.set_format(address, format);
            }
        } else {
            for row in range.first.row()..=range.last.row() {
                for col in range.first.col()..=range.last.col() {
                    self.set_format(Address::new(col, row).unwrap(), format);
                }
            }
        }
    }

    pub fn align_label(&mut self, address: Address, alignment: char) {
        if matches!(alignment, '\'' | '"' | '^')
            && let Some(CellContent::Label { prefix, .. }) = self
                .cells
                .get_mut(&address)
                .and_then(|cell| cell.content.as_mut())
        {
            *prefix = alignment;
            if let Some(meta) = self.metadata.get_mut(&address) {
                meta.prefix = None;
            }
        }
    }

    pub fn align_range(&mut self, range: CellRange, alignment: char) {
        for address in self.addresses_in(range) {
            self.align_label(address, alignment);
        }
    }

    pub fn enter(&mut self, address: Address, input: &str) -> Result<(), ParseError> {
        let first = input.chars().next().ok_or(ParseError)?;
        let (content, formula) = match first {
            '\'' | '"' | '^' => (
                CellContent::Label {
                    prefix: first,
                    text: input[first.len_utf8()..].to_owned(),
                },
                None,
            ),
            first if first.is_alphabetic() || matches!(first, '<' | '>' | '=') => (
                CellContent::Label {
                    prefix: '\'',
                    text: input.to_owned(),
                },
                None,
            ),
            _ => match input.trim().parse::<f64>() {
                Ok(value) if value.is_finite() => (CellContent::Number(value), None),
                _ => {
                    let formula = Formula::parse(input)?;
                    (
                        CellContent::Formula {
                            source: input.to_owned(),
                            cached: self.pending_formula_value(address),
                        },
                        Some(formula),
                    )
                }
            },
        };

        self.set_content(address, content, formula);
        self.after_edit();
        Ok(())
    }

    pub(crate) fn enter_formula(
        &mut self,
        address: Address,
        source: &str,
    ) -> Result<(), ParseError> {
        let formula = Formula::parse(source)?;
        self.set_content(
            address,
            CellContent::Formula {
                source: source.to_owned(),
                cached: self.pending_formula_value(address),
            },
            Some(formula),
        );
        self.after_edit();
        Ok(())
    }

    fn pending_formula_value(&self, address: Address) -> CalcValue {
        if let Some(CellContent::Formula { cached, .. }) =
            self.cell(address).and_then(|cell| cell.content.as_ref())
        {
            cached.clone()
        } else {
            CalcValue::Number(0.0)
        }
    }

    fn set_content(&mut self, address: Address, content: CellContent, formula: Option<Formula>) {
        let label = matches!(content, CellContent::Label { .. });
        self.cells.entry(address).or_default().content = Some(content);
        if let Some(meta) = self.metadata.get_mut(&address) {
            if let Some(format) = &mut meta.format
                && (*format & 0x7f) == 0x75
                && !label
            {
                *format = (*format & 0x80) | Format::General.to_wk1(false);
            }
            meta.tokens = None;
            meta.prefix = None;
        }
        self.formulas.remove(&address);
        if let Some(formula) = formula {
            self.formulas.insert(address, formula);
        }
    }

    pub fn erase_cell(&mut self, address: Address) {
        self.remove(address);
        self.after_edit();
    }

    pub fn erase_range(&mut self, range: CellRange) {
        self.clear_range(range);
        self.after_edit();
    }

    fn addresses_in(&self, range: CellRange) -> Vec<Address> {
        self.cells
            .range(range.first..=range.last)
            .filter_map(|(&address, _)| range.contains_column(address.col()).then_some(address))
            .collect()
    }

    fn clear_range(&mut self, range: CellRange) {
        for address in self.addresses_in(range) {
            self.remove(address);
        }
    }

    fn remove(&mut self, address: Address) {
        self.cells.remove(&address);
        self.formulas.remove(&address);
        self.metadata.remove(&address);
    }

    pub fn erase_all(&mut self) {
        *self = Self::default();
    }

    /// Copy a single cell with relative references, or move it with its original formula.
    pub fn transfer(&mut self, from: Address, to: Address, moving: bool) -> Result<(), ParseError> {
        self.transfer_range(CellRange::new(from, from), to, moving)
    }

    pub fn transfer_range(
        &mut self,
        from: CellRange,
        to: Address,
        moving: bool,
    ) -> Result<(), ParseError> {
        let target = from.at(to).ok_or(ParseError)?;
        if from == target {
            return Ok(());
        }
        let cells = self.relocate_range(from, to, !moving)?;
        if moving {
            self.clear_range(from);
        }
        self.clear_range(target);
        self.place(cells);
        self.after_edit();
        Ok(())
    }

    pub fn copy_values(
        &mut self,
        source: CellRange,
        target: Address,
        transpose: bool,
    ) -> Result<(), ParseError> {
        let destination = |address: Address| {
            let col = address.col() - source.first.col();
            let row = address.row() - source.first.row();
            let (col, row) = if transpose { (row, col) } else { (col, row) };
            Address::new(target.col() + col, target.row() + row)
        };
        let output = CellRange::new(target, destination(source.last).ok_or(ParseError)?);
        let cells = self
            .addresses_in(source)
            .into_iter()
            .map(|address| self.relocate_value(address, destination(address).unwrap()))
            .collect();
        self.clear_range(output);
        self.place(cells);
        self.after_edit();
        Ok(())
    }

    pub(crate) fn combine_file(
        &mut self,
        path: &Path,
        range: Option<&str>,
        target: Address,
        mode: CombineMode,
    ) -> Result<bool, Box<dyn Error>> {
        let bytes = wk1::read_file(path)?;
        let worksheet = Worksheet::parse(&bytes)?;
        // WK1 stores named operands as absolute coordinates. Combine leaves the destination names alone.
        let source = Self::import_wk1(&worksheet, &formula::NamedReferences::default());
        let range = match range {
            Some(text) => Some(
                source
                    .resolve_range(text)
                    .ok_or("Unknown source cell range or name")?,
            ),
            None => source.used_range(),
        };
        let Some(range) = range else {
            return Ok(false);
        };
        Ok(self.combine(&source, range, target, mode)?)
    }

    fn combine(
        &mut self,
        source: &Self,
        range: CellRange,
        target: Address,
        mode: CombineMode,
    ) -> Result<bool, String> {
        range
            .at(target)
            .ok_or("Combined range extends beyond the worksheet")?;
        let mut incoming = Vec::new();
        for from in source.addresses_in(range) {
            let Some(content) = &source.cells[&from].content else {
                continue;
            };
            let to = range.shift_to(from, target).unwrap();
            let cell = match mode {
                CombineMode::Copy => source
                    .relocate(from, to, true)
                    .map_err(|_| format!("Cannot copy the formula in {from}"))?,
                CombineMode::Add | CombineMode::Subtract => {
                    let Some(value) = content.numeric_value() else {
                        continue;
                    };
                    let previous = match self.cell(to).and_then(|cell| cell.content.as_ref()) {
                        None => 0.0,
                        Some(CellContent::Number(n)) => *n,
                        _ => continue,
                    };
                    let result = match mode {
                        CombineMode::Subtract => previous - value,
                        _ => previous + value,
                    };
                    if !result.is_finite() {
                        return Err(format!("Combined value in {to} is out of range"));
                    }
                    RelocatedCell {
                        address: to,
                        cell: Cell {
                            content: Some(CellContent::Number(result)),
                            format: source.cells[&from].format,
                        },
                        formula: None,
                        metadata: source.metadata(from).and_then(|meta| meta.format).map(
                            |format| CellMetadata {
                                format: Some(format),
                                ..CellMetadata::default()
                            },
                        ),
                    }
                }
            };
            incoming.push(cell);
        }
        if incoming.is_empty() {
            return Ok(false);
        }
        self.place(incoming);
        self.after_edit();
        Ok(true)
    }

    pub(crate) fn xtract(&self, range: CellRange, mode: XtractMode) -> Result<Self, ParseError> {
        let origin = Address::default();
        let mut output = Self {
            recalculation: self.recalculation,
            ..Self::default()
        };
        for (to, from) in (0..).zip(range.first.col()..=range.last.col()) {
            output.set_column_width(to, self.column_width(from));
        }
        for (name, range_name) in &self.names {
            if range.contains(range_name.first) && range.contains(range_name.last) {
                let first = range.shift_to(range_name.first, origin).unwrap();
                let last = range.shift_to(range_name.last, origin).unwrap();
                output
                    .names
                    .insert(name.clone(), CellRange::new(first, last));
            }
        }
        let cells = match mode {
            XtractMode::Formulas => self.relocate_range(range, origin, true)?,
            XtractMode::Values => self
                .addresses_in(range)
                .into_iter()
                .map(|from| self.relocate_value(from, range.shift_to(from, origin).unwrap()))
                .collect(),
        };
        output.place(cells);
        if output.recalculation == Recalculation::Automatic && matches!(mode, XtractMode::Formulas)
        {
            output.calculate();
        }
        Ok(output)
    }

    pub(crate) fn data_distribution(
        &mut self,
        values: CellRange,
        bins: CellRange,
    ) -> Result<(), String> {
        let (first, last) = bins.endpoints();
        if first.col() != last.col() {
            return Err("Bin-Range must be a single column".to_owned());
        }
        let column = first.col() + 1;
        let overflow = last.row() + 1;
        Address::new(column, overflow).ok_or("Distribution results extend beyond the worksheet")?;

        let mut thresholds = Vec::new();
        for address in bins.addresses() {
            let threshold = self
                .cell(address)
                .and_then(|cell| cell.content.as_ref())
                .and_then(CellContent::numeric_value)
                .ok_or_else(|| format!("Enter a numeric bin in {address}"))?;
            if thresholds
                .last()
                .is_some_and(|&previous| previous >= threshold)
            {
                return Err("Bin-Range values must be in strictly ascending order".to_owned());
            }
            thresholds.push(threshold);
        }

        let mut counts = vec![0u32; thresholds.len() + 1];
        for address in self.addresses_in(values) {
            if let Some(value) = self.cells[&address]
                .content
                .as_ref()
                .and_then(CellContent::numeric_value)
            {
                let bin = thresholds.partition_point(|&threshold| threshold < value);
                counts[bin] += 1;
            }
        }
        for (row, count) in (first.row()..=overflow).zip(counts) {
            self.set_content(
                Address::new(column, row).unwrap(),
                CellContent::Number(f64::from(count)),
                None,
            );
        }
        self.after_edit();
        Ok(())
    }

    pub fn data_table_one(&mut self, table: CellRange, input: Address) -> Result<(), String> {
        let (first, last) = table.endpoints();
        if first.col() == last.col() || first.row() == last.row() {
            return Err("Table range needs at least two rows and two columns".to_owned());
        }
        if table.contains(input) {
            return Err("Input Cell 1 must be outside the table range".to_owned());
        }
        let headers: Vec<_> = (first.col() + 1..=last.col())
            .map(|col| Address::new(col, first.row()).unwrap())
            .collect();
        if let Some(header) = headers
            .iter()
            .find(|addr| !self.formulas.contains_key(addr))
        {
            return Err(format!("Enter an editable formula in {header}"));
        }

        let mut results = Vec::new();
        let original = self.cells.remove(&input);
        for row in first.row() + 1..=last.row() {
            let source = Address::new(first.col(), row).unwrap();
            let value = self
                .cells
                .get(&source)
                .and_then(|cell| cell.content.as_ref());
            let value = value.map_or(CalcValue::Number(0.0), CellContent::value);
            let (content, _) = CellContent::from_value(value.clone());
            // The temporary cell lets sparse range functions see a formerly blank input.
            self.cells.insert(
                input,
                Cell {
                    content: Some(content),
                    format: Format::General,
                },
            );
            results.push(formula::calculate_table_row(
                &self.cells,
                &self.formulas,
                &self.names,
                (input, value),
                &headers,
            ));
        }
        self.cells.remove(&input);
        if let Some(original) = original {
            self.cells.insert(input, original);
        }

        for (row, values) in (first.row() + 1..=last.row()).zip(results) {
            for (header, value) in headers.iter().zip(values) {
                let (content, formula) = CellContent::from_value(value);
                self.set_content(Address::new(header.col(), row).unwrap(), content, formula);
            }
        }
        self.after_edit();
        Ok(())
    }

    fn relocate_range(
        &self,
        range: CellRange,
        target: Address,
        shift: bool,
    ) -> Result<Vec<RelocatedCell>, ParseError> {
        self.addresses_in(range)
            .into_iter()
            .map(|from| self.relocate(from, range.shift_to(from, target).unwrap(), shift))
            .collect()
    }

    fn relocate_value(&self, from: Address, to: Address) -> RelocatedCell {
        let mut cell = self.cells[&from].clone();
        let mut metadata = self.metadata.get(&from).cloned();
        let mut formula = None;
        if let Some(content @ CellContent::Formula { .. }) = &cell.content {
            let (value, constant_error) = content.frozen();
            cell.content = Some(value);
            formula = constant_error;
            if let Some(meta) = &mut metadata {
                meta.tokens = None;
                meta.prefix = None;
            }
        }
        RelocatedCell {
            address: to,
            cell,
            formula,
            metadata,
        }
    }

    fn relocate(
        &self,
        from: Address,
        to: Address,
        shift: bool,
    ) -> Result<RelocatedCell, ParseError> {
        let mut cell = self.cells[&from].clone();
        let mut formula = self.formulas.get(&from).cloned();
        let mut metadata = self.metadata.get(&from).cloned();
        if from != to
            && let (Some(parsed), Some(CellContent::Formula { source, .. })) =
                (&formula, &mut cell.content)
        {
            if shift {
                *source = parsed.copy_source(source, from, to);
                formula = Some(Formula::parse(source)?);
            }
            if let Some(meta) = &mut metadata {
                meta.tokens = None;
            }
        }
        Ok(RelocatedCell {
            address: to,
            cell,
            formula,
            metadata,
        })
    }

    fn place(&mut self, cells: Vec<RelocatedCell>) {
        for RelocatedCell {
            address,
            cell,
            formula,
            metadata,
        } in cells
        {
            self.remove(address);
            self.cells.insert(address, cell);
            if let Some(formula) = formula {
                self.formulas.insert(address, formula);
            }
            if let Some(metadata) = metadata {
                self.metadata.insert(address, metadata);
            }
        }
    }

    pub fn sort(
        &mut self,
        range: CellRange,
        column: u16,
        descending: bool,
    ) -> Result<(), ParseError> {
        self.sort_by_keys(range, (column, descending), None)
    }

    pub fn sort_by_keys(
        &mut self,
        range: CellRange,
        primary: (u16, bool),
        secondary: Option<(u16, bool)>,
    ) -> Result<(), ParseError> {
        if !range.contains_column(primary.0)
            || secondary.is_some_and(|(col, _)| !range.contains_column(col))
        {
            return Err(ParseError);
        }
        let first = range.first.row();
        let mut rows: Vec<_> = (first..=range.last.row())
            .map(|row| {
                let key = |col| SortKey::from(self.cell(Address::new(col, row).unwrap()));
                (row, key(primary.0), secondary.map(|(col, _)| key(col)))
            })
            .collect();
        rows.sort_by(|(_, a, a_second), (_, b, b_second)| {
            a.compare(b, primary.1)
                .then_with(|| match (a_second, b_second, secondary) {
                    (Some(a), Some(b), Some((_, descending))) => a.compare(b, descending),
                    _ => Ordering::Equal,
                })
        });
        let mut destinations = vec![0; rows.len()];
        for (index, (old_row, ..)) in rows.into_iter().enumerate() {
            destinations[usize::from(old_row - first)] = first + index as u16;
        }
        let cells = self
            .addresses_in(range)
            .into_iter()
            .map(|address| {
                let row = destinations[usize::from(address.row() - first)];
                self.relocate(address, Address::new(address.col(), row).unwrap(), true)
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.clear_range(range);
        self.place(cells);
        self.after_edit();
        Ok(())
    }

    pub fn recalculation(&self) -> Recalculation {
        self.recalculation
    }

    pub fn set_recalculation(&mut self, mode: Recalculation) {
        let was_manual = self.recalculation == Recalculation::Manual;
        self.recalculation = mode;
        if was_manual && mode == Recalculation::Automatic {
            self.calculate();
        }
    }

    pub fn calculation_pending(&self) -> bool {
        self.calculation_pending
    }

    fn after_edit(&mut self) {
        match self.recalculation {
            Recalculation::Automatic => self.calculate(),
            Recalculation::Manual => self.calculation_pending = true,
        }
    }

    pub fn calculate(&mut self) {
        self.calculate_with_caches(HashMap::with_capacity(self.formulas.len()));
    }

    fn calculate_with_caches(&mut self, caches: HashMap<Address, CalcValue>) {
        let (results, circular) =
            formula::recalculate(&self.cells, &self.formulas, &self.names, caches);
        self.circular = circular;
        self.calculation_pending = false;
        for (address, result) in results {
            if let Some(CellContent::Formula { cached, .. }) = self
                .cells
                .get_mut(&address)
                .and_then(|cell| cell.content.as_mut())
            {
                *cached = result;
            }
        }
    }

    pub fn is_circular(&self) -> bool {
        self.circular
    }
}

struct RelocatedCell {
    address: Address,
    cell: Cell,
    formula: Option<Formula>,
    metadata: Option<CellMetadata>,
}

enum SortKey {
    Number(f64),
    Text(String),
    Error,
    Blank,
}

impl SortKey {
    fn from(cell: Option<&Cell>) -> Self {
        match cell.and_then(|cell| cell.content.as_ref()) {
            Some(
                CellContent::Number(n)
                | CellContent::Formula {
                    cached: CalcValue::Number(n),
                    ..
                },
            ) => Self::Number(*n),
            Some(
                CellContent::Label { text, .. }
                | CellContent::Formula {
                    cached: CalcValue::Text(text),
                    ..
                },
            ) => Self::Text(text.to_ascii_uppercase()),
            Some(CellContent::Formula { .. }) => Self::Error,
            None => Self::Blank,
        }
    }

    fn compare(&self, other: &Self, descending: bool) -> Ordering {
        let order = match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.total_cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Blank, Self::Blank) | (Self::Error, Self::Error) => Ordering::Equal,
            (Self::Blank, _) => return Ordering::Greater,
            (_, Self::Blank) => return Ordering::Less,
            (Self::Number(_), _) | (_, Self::Error) => Ordering::Less,
            _ => Ordering::Greater,
        };
        if descending { order.reverse() } else { order }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address(name: &str) -> Address {
        Address::parse(name).unwrap()
    }

    fn value(sheet: &Sheet, name: &str) -> CalcValue {
        sheet
            .cell(address(name))
            .and_then(|cell| cell.content.as_ref())
            .unwrap_or_else(|| panic!("expected content in {name}"))
            .value()
    }

    fn put(sheet: &mut Sheet, name: &str, input: &str) {
        sheet.enter(address(name), input).unwrap();
    }

    #[test]
    fn file_combine_copy_rebases_mixed_references_and_keeps_cells_under_gaps() {
        let mut source = Sheet::default();
        put(&mut source, "B2", "8");
        put(&mut source, "C2", "+B2+$A$1+B$2+$B2");
        put(&mut source, "E2", "\"Source");
        source.set_format(address("B2"), Format::Currency(1));

        let mut target = Sheet::default();
        for (cell, entry) in [
            ("A1", "4"),
            ("F2", "5"),
            ("B4", "6"),
            ("F4", "'old"),
            ("G4", "@NA"),
            ("H4", "'keep"),
            ("I4", "+1"),
            ("J4", "+G4"),
        ] {
            put(&mut target, cell, entry);
        }
        let range = source.used_range().unwrap();
        assert_eq!(range, CellRange::parse("B2..E2").unwrap());
        target
            .combine(&source, range, address("F4"), CombineMode::Copy)
            .unwrap();

        assert_eq!(value(&target, "F4"), CalcValue::Number(8.0));
        assert_eq!(
            target.cell(address("F4")).unwrap().format,
            Format::Currency(1)
        );
        assert_eq!(
            target
                .cell(address("G4"))
                .unwrap()
                .content
                .as_ref()
                .unwrap()
                .raw(),
            "+F4+$A$1+F$2+$B4"
        );
        assert_eq!(value(&target, "G4"), CalcValue::Number(23.0));
        assert_eq!(value(&target, "H4"), CalcValue::Text("keep".to_owned()));
        assert_eq!(value(&target, "I4"), CalcValue::Text("Source".to_owned()));
        assert!(target.formula(address("I4")).is_none());
        assert_eq!(value(&target, "J4"), CalcValue::Number(23.0));

        put(&mut target, "IV1", "10");
        assert!(
            target
                .combine(&source, range, address("IV1"), CombineMode::Copy)
                .is_err()
        );
        assert_eq!(value(&target, "IV1"), CalcValue::Number(10.0));
    }

    #[test]
    fn file_combine_arithmetic_uses_numeric_sources_and_keeps_target_labels_and_formulas() {
        let mut source = Sheet::default();
        for (cell, entry) in [
            ("B2", "2"),
            ("C2", "+B2*3"),
            ("D2", "9"),
            ("E2", "9"),
            ("F2", "'7"),
            ("G2", "@NA"),
        ] {
            put(&mut source, cell, entry);
        }
        let range = CellRange::parse("B2..G2").unwrap();
        for (mode, sign) in [(CombineMode::Add, 1.0), (CombineMode::Subtract, -1.0)] {
            let mut target = Sheet::default();
            for (cell, entry) in [
                ("A1", "10"),
                ("C1", "'keep"),
                ("D1", "+A1"),
                ("E1", "7"),
                ("F1", "8"),
            ] {
                put(&mut target, cell, entry);
            }
            target.combine(&source, range, address("A1"), mode).unwrap();
            assert_eq!(value(&target, "A1"), CalcValue::Number(10.0 + sign * 2.0));
            assert_eq!(value(&target, "B1"), CalcValue::Number(sign * 6.0));
            assert_eq!(value(&target, "C1"), CalcValue::Text("keep".to_owned()));
            assert!(target.formula(address("D1")).is_some());
            assert_eq!(value(&target, "D1"), value(&target, "A1"));
            assert_eq!(value(&target, "E1"), CalcValue::Number(7.0));
            assert_eq!(value(&target, "F1"), CalcValue::Number(8.0));
        }
    }

    #[test]
    fn file_combine_arithmetic_overflow_leaves_prior_cells_intact() {
        let mut source = Sheet::default();
        let mut target = Sheet::default();
        put(&mut source, "A1", "1");
        put(&mut target, "A1", "5");
        put(&mut source, "B1", "1E308");
        put(&mut target, "B1", "1E308");
        let range = source.used_range().unwrap();
        assert!(
            target
                .combine(&source, range, address("A1"), CombineMode::Add)
                .is_err()
        );
        assert_eq!(value(&target, "A1"), CalcValue::Number(5.0));
        assert_eq!(value(&target, "B1"), CalcValue::Number(1E308));
    }

    #[test]
    fn file_xtract_formulas_rebases_the_selection_and_its_contained_names() {
        let mut sheet = Sheet::default();
        put(&mut sheet, "C3", "4");
        put(&mut sheet, "C4", "5");
        put(&mut sheet, "D3", "+C3+$A$1");
        put(&mut sheet, "D4", "+B2");
        put(&mut sheet, "A1", "9");
        sheet
            .define_name("TOTALS", CellRange::parse("C3..C4").unwrap())
            .unwrap();
        sheet
            .define_name("OUTSIDE", CellRange::parse("A1").unwrap())
            .unwrap();
        put(&mut sheet, "E3", "@SUM(TOTALS)");
        sheet.set_column_width(2, 17);
        sheet.set_format(address("E4"), Format::Fixed(3));

        let range = CellRange::parse("C3..E4").unwrap();
        let mut output = sheet.xtract(range, XtractMode::Formulas).unwrap();
        assert_eq!(output.column_width(0), 17);
        assert_eq!(
            output.cell(address("C2")),
            Some(&Cell {
                content: None,
                format: Format::Fixed(3)
            })
        );
        assert_eq!(output.named_range("TOTALS"), CellRange::parse("A1..A2"));
        assert!(output.named_range("OUTSIDE").is_none());
        assert_eq!(
            output
                .cell(address("B1"))
                .unwrap()
                .content
                .as_ref()
                .unwrap()
                .raw(),
            "+A1+$A$1"
        );
        assert_eq!(value(&output, "B1"), CalcValue::Number(8.0));
        assert_eq!(value(&output, "B2"), CalcValue::Err);
        assert_eq!(value(&output, "C1"), CalcValue::Number(9.0));
        put(&mut output, "A1", "6");
        assert_eq!(value(&output, "B1"), CalcValue::Number(12.0));
        assert_eq!(value(&output, "C1"), CalcValue::Number(11.0));
        assert_eq!(value(&sheet, "D3"), CalcValue::Number(13.0));
    }

    #[test]
    fn file_xtract_values_freezes_numbers_text_and_errors_using_the_current_cache() {
        let mut sheet = Sheet::default();
        for (cell, entry) in [
            ("B2", "2"),
            ("C2", "+B2*3"),
            ("D2", "+\"café\""),
            ("E2", "@NA"),
            ("F2", "+1/0"),
        ] {
            put(&mut sheet, cell, entry);
        }
        sheet.set_recalculation(Recalculation::Manual);
        put(&mut sheet, "B2", "4");
        let range = CellRange::parse("B2..F2").unwrap();
        let mut output = sheet.xtract(range, XtractMode::Values).unwrap();
        output.calculate();
        assert_eq!(value(&output, "A1"), CalcValue::Number(4.0));
        assert_eq!(value(&output, "B1"), CalcValue::Number(6.0));
        assert!(output.formula(address("B1")).is_none());
        assert_eq!(value(&output, "C1"), CalcValue::Text("café".to_owned()));
        assert!(output.formula(address("C1")).is_none());
        assert_eq!(value(&output, "D1"), CalcValue::Na);
        assert_eq!(value(&output, "E1"), CalcValue::Err);
        assert!(sheet.calculation_pending());
    }

    #[test]
    fn data_distribution_counts_inclusive_thresholds_using_a_snapshot() {
        let mut sheet = Sheet::default();
        for (cell, entry) in [
            ("A1", "-2"),
            ("B1", "0"),
            ("C1", "9"),
            ("D1", "10"),
            ("E1", "+D1+1"),
            ("A2", "'5"),
            ("B2", "+\"5\""),
            ("C2", "@ERR"),
            ("A3", "10"),
            ("D2", "0"),
            ("D3", "+D2+10"),
            ("D4", "30"),
            ("F1", "+E2+E3"),
        ] {
            put(&mut sheet, cell, entry);
        }
        // The first two output cells are also inside Values-Range.
        let values = CellRange::parse("A1..E3").unwrap();
        let bins = CellRange::parse("D2..D4").unwrap();
        sheet.data_distribution(values, bins).unwrap();
        for (cell, count) in [
            ("E2", 3.0),
            ("E3", 4.0),
            ("E4", 1.0),
            ("E5", 0.0),
            ("F1", 7.0),
        ] {
            assert_eq!(value(&sheet, cell), CalcValue::Number(count));
        }
    }

    #[test]
    fn data_distribution_rejects_invalid_bins_without_writing_results() {
        let mut sheet = Sheet::default();
        put(&mut sheet, "A1", "3");
        put(&mut sheet, "C1", "5");
        put(&mut sheet, "C2", "5");
        put(&mut sheet, "C3", "'invalid");
        put(&mut sheet, "D1", "77");
        let values = CellRange::parse("A1").unwrap();
        for bins in ["C1..C2", "C2..C3", "C4", "C1..D1", "IV1", "C8192"] {
            assert!(
                sheet
                    .data_distribution(values, CellRange::parse(bins).unwrap())
                    .is_err(),
                "{bins}"
            );
            assert_eq!(value(&sheet, "D1"), CalcValue::Number(77.0));
            assert!(sheet.cell(address("D2")).is_none());
        }
    }

    #[test]
    fn stage_5i_sort_secondary_breaks_ties_and_preserves_formula_references() {
        let mut sheet = Sheet::default();
        for (row, group, rank, label) in [
            (2, "'Beta", "1", "'first"),
            (3, "'alpha", "5", "'first tie"),
            (4, "'ALPHA", "2", "'last"),
            (5, "'alpha", "5", "'second tie"),
        ] {
            put(&mut sheet, &format!("A{row}"), group);
            put(&mut sheet, &format!("B{row}"), rank);
            put(&mut sheet, &format!("C{row}"), label);
            put(&mut sheet, &format!("D{row}"), &format!("+$B{row}+B$2"));
        }
        put(&mut sheet, "E1", "+D2");
        let range = CellRange::parse("A2..D5").unwrap();
        assert!(
            sheet
                .sort_by_keys(range, (0, false), Some((4, true)))
                .is_err()
        );
        assert_eq!(value(&sheet, "A2"), CalcValue::Text("Beta".to_owned()));
        sheet
            .sort_by_keys(range, (0, false), Some((1, true)))
            .unwrap();

        for (row, label) in [
            (2, "first tie"),
            (3, "second tie"),
            (4, "last"),
            (5, "first"),
        ] {
            assert_eq!(
                value(&sheet, &format!("C{row}")),
                CalcValue::Text(label.to_owned())
            );
            let content = sheet
                .cell(address(&format!("D{row}")))
                .unwrap()
                .content
                .as_ref()
                .unwrap();
            assert_eq!(content.raw(), format!("+$B{row}+B$2"));
        }
        assert_eq!(value(&sheet, "E1"), CalcValue::Number(10.0));
    }

    #[test]
    fn stage_5i_range_value_snapshots_overlap_and_manual_caches() {
        let mut sheet = Sheet::default();
        put(&mut sheet, "A1", "2");
        put(&mut sheet, "B1", "+A1*2");
        put(&mut sheet, "C1", "+\"N=\"&@STRING(B1,0)");
        put(&mut sheet, "E1", "99");
        sheet.set_format(address("B1"), Format::Currency(2));
        sheet.set_recalculation(Recalculation::Manual);
        put(&mut sheet, "A1", "10");
        sheet
            .copy_values(CellRange::parse("A1..D1").unwrap(), address("B1"), false)
            .unwrap();
        sheet.calculate();

        assert_eq!(value(&sheet, "B1"), CalcValue::Number(10.0));
        assert_eq!(
            sheet.cell(address("C1")),
            Some(&Cell {
                content: Some(CellContent::Number(4.0)),
                format: Format::Currency(2),
            })
        );
        assert_eq!(
            sheet.cell(address("D1")).unwrap().content,
            Some(CellContent::Label {
                prefix: '\'',
                text: "N=4".to_owned(),
            })
        );
        assert!(sheet.cell(address("E1")).is_none());
    }

    #[test]
    fn stage_5i_transpose_moves_formats_and_freezes_formula_results() {
        let mut sheet = Sheet::default();
        put(&mut sheet, "A1", "^Café");
        put(&mut sheet, "B1", "4");
        put(&mut sheet, "C1", "+B1+1");
        put(&mut sheet, "A2", "@UPPER(A1)");
        put(&mut sheet, "C2", "@NA");
        sheet.set_format(address("B2"), Format::Percent(0));
        let source = CellRange::parse("A1..C2").unwrap();
        assert!(sheet.copy_values(source, address("IV8191"), true).is_err());
        assert!(sheet.cell(address("IV8191")).is_none());
        sheet.copy_values(source, address("E2"), true).unwrap();
        put(&mut sheet, "B1", "9");

        assert_eq!(value(&sheet, "C1"), CalcValue::Number(10.0));
        assert_eq!(
            sheet
                .cell(address("E2"))
                .unwrap()
                .content
                .as_ref()
                .unwrap()
                .raw(),
            "^Café"
        );
        assert_eq!(value(&sheet, "F2"), CalcValue::Text("CAFÉ".to_owned()));
        assert_eq!(value(&sheet, "E3"), CalcValue::Number(4.0));
        assert_eq!(
            sheet.cell(address("F3")),
            Some(&Cell {
                content: None,
                format: Format::Percent(0)
            })
        );
        assert_eq!(value(&sheet, "E4"), CalcValue::Number(5.0));
        assert_eq!(value(&sheet, "F4"), CalcValue::Na);
    }

    #[test]
    fn stage_5i_table_uses_each_scenario_for_direct_and_range_dependencies() {
        let mut sheet = Sheet::default();
        for (cell, input) in [
            ("E2", "5"),
            ("E3", "@SUM(E1..E2)"),
            ("B1", "+E3*2"),
            ("C1", "@IF(@ISSTRING(E1),E1,@STRING(E1,0))"),
            ("A2", "2"),
            ("A3", "4"),
            ("A4", "trial"),
            ("D2", "+B2+1"),
        ] {
            put(&mut sheet, cell, input);
        }
        let range = CellRange::parse("A1..C4").unwrap();
        assert!(sheet.data_table_one(range, address("C2")).is_err());
        assert_eq!(value(&sheet, "B1"), CalcValue::Number(10.0));
        sheet.data_table_one(range, address("E1")).unwrap();
        assert!(sheet.cell(address("E1")).is_none());
        assert_eq!(value(&sheet, "E3"), CalcValue::Number(5.0));
        assert_eq!(value(&sheet, "B2"), CalcValue::Number(14.0));
        assert_eq!(value(&sheet, "B3"), CalcValue::Number(18.0));
        assert_eq!(value(&sheet, "B4"), CalcValue::Number(10.0));
        assert_eq!(value(&sheet, "C2"), CalcValue::Text("2".to_owned()));
        assert_eq!(value(&sheet, "C4"), CalcValue::Text("trial".to_owned()));
        assert_eq!(value(&sheet, "D2"), CalcValue::Number(15.0));
        put(&mut sheet, "E2", "12");
        assert_eq!(value(&sheet, "B1"), CalcValue::Number(24.0));
        assert_eq!(value(&sheet, "B2"), CalcValue::Number(14.0));
    }

    #[test]
    fn stage_5i_table_preserves_original_input_formula_with_manual_recalculation() {
        let mut sheet = Sheet::default();
        put(&mut sheet, "E1", "+E2+3");
        put(&mut sheet, "E2", "6");
        put(&mut sheet, "B1", "+10/E1");
        put(&mut sheet, "A2", "0");
        put(&mut sheet, "A3", "2");
        sheet.set_recalculation(Recalculation::Manual);
        put(&mut sheet, "E2", "7");
        sheet
            .data_table_one(CellRange::parse("A1..B3").unwrap(), address("E1"))
            .unwrap();

        assert_eq!(value(&sheet, "E1"), CalcValue::Number(9.0));
        assert_eq!(value(&sheet, "B2"), CalcValue::Err);
        assert_eq!(value(&sheet, "B3"), CalcValue::Number(5.0));
        assert!(sheet.calculation_pending());
        sheet.calculate();
        assert_eq!(value(&sheet, "E1"), CalcValue::Number(10.0));
        assert_eq!(value(&sheet, "B1"), CalcValue::Number(1.0));
        assert_eq!(value(&sheet, "B2"), CalcValue::Err);
    }

    #[test]
    fn stage_4f_manual_edits_preserve_caches_until_recalculation() {
        let mut sheet = Sheet::default();
        put(&mut sheet, "A1", "3");
        put(&mut sheet, "B1", "@STRING(A1,0)");
        put(&mut sheet, "C1", "@VALUE(B1)*2");
        sheet.set_recalculation(Recalculation::Manual);
        assert!(!sheet.calculation_pending());

        sheet.fill(CellRange::parse("A1..A2").unwrap(), 5.0, 1.0, 6.0);
        put(&mut sheet, "B1", "@STRING(A2,0)");
        put(&mut sheet, "C2", "@ROWS(A1..A2)");
        assert!(sheet.calculation_pending());
        assert_eq!(value(&sheet, "B1"), CalcValue::Text("3".to_owned()));
        assert_eq!(value(&sheet, "C1"), CalcValue::Number(6.0));
        assert_eq!(value(&sheet, "C2"), CalcValue::Number(0.0));

        sheet.calculate();
        assert!(!sheet.calculation_pending());
        assert_eq!(value(&sheet, "B1"), CalcValue::Text("6".to_owned()));
        assert_eq!(value(&sheet, "C1"), CalcValue::Number(12.0));
        assert_eq!(value(&sheet, "C2"), CalcValue::Number(2.0));

        put(&mut sheet, "A2", "8");
        sheet.set_recalculation(Recalculation::Automatic);
        assert!(!sheet.calculation_pending());
        assert_eq!(value(&sheet, "C1"), CalcValue::Number(16.0));
        sheet.erase_cell(address("A2"));
        assert_eq!(value(&sheet, "C1"), CalcValue::Number(0.0));
    }

    #[test]
    fn named_references_stay_fixed_in_copies_and_recalculate_on_name_changes() {
        let mut sheet = Sheet::default();
        put(&mut sheet, "A1", "3");
        put(&mut sheet, "B1", "+RATE*A1");
        assert_eq!(value(&sheet, "B1"), CalcValue::Err);

        sheet
            .define_name("RATE", CellRange::parse("A1").unwrap())
            .unwrap();
        assert_eq!(value(&sheet, "B1"), CalcValue::Number(9.0));
        sheet.transfer(address("B1"), address("B2"), false).unwrap();
        put(&mut sheet, "A2", "4");
        assert_eq!(value(&sheet, "B2"), CalcValue::Number(12.0));

        sheet
            .define_name("RATE", CellRange::parse("B1").unwrap())
            .unwrap();
        assert!(sheet.is_circular());
        sheet
            .define_name("RATE", CellRange::parse("A1..A2").unwrap())
            .unwrap();
        assert!(!sheet.is_circular());
        assert_eq!(value(&sheet, "B1"), CalcValue::Err);
        put(&mut sheet, "C1", "@SUM(RATE)");
        assert_eq!(value(&sheet, "C1"), CalcValue::Number(7.0));

        assert!(
            sheet
                .define_name("a1", CellRange::parse("A2").unwrap())
                .is_err()
        );
        assert!(sheet.delete_name("rate"));
        assert_eq!(value(&sheet, "C1"), CalcValue::Err);
    }

    #[test]
    fn data_fill_includes_decimal_stop_and_keeps_cells_afterward() {
        let mut sheet = Sheet::default();
        put(&mut sheet, "A5", "99");
        let range = CellRange::parse("A1..A5").unwrap();
        sheet.fill(range, 0.0, 0.1, 0.3);
        assert_eq!(value(&sheet, "A4"), CalcValue::Number(0.3));
        assert_eq!(value(&sheet, "A5"), CalcValue::Number(99.0));
        sheet.fill(range, 0.3, -0.1, 0.0);
        assert_eq!(value(&sheet, "A4"), CalcValue::Number(0.0));
        assert_eq!(value(&sheet, "A5"), CalcValue::Number(99.0));
    }

    #[test]
    fn uses_the_full_lotus_grid() {
        for col in 0..COLUMNS {
            let address = Address::new(col, ROWS - 1).unwrap();
            assert_eq!(Address::parse(&address.to_string()), Some(address));
        }
        assert_eq!(address("iv8192").to_string(), "IV8192");
        for outside in ["IW1", "A8193", "A0", "A+1", "A", "1", "$A1"] {
            assert_eq!(Address::parse(outside), None, "{outside}");
        }
    }

    #[test]
    fn imports_wk1_caches_and_can_replace_an_opaque_formula() {
        let worksheet = Worksheet::parse(include_bytes!("../fixtures/demo.wk1")).unwrap();
        let mut sheet = Sheet::from_wk1(&worksheet);
        assert_eq!(value(&sheet, "A1"), CalcValue::Number(-42.0));
        assert_eq!(value(&sheet, "D1"), CalcValue::Number(1.5));
        assert_eq!(value(&sheet, "E1"), CalcValue::Err);
        assert_eq!(value(&sheet, "F1"), CalcValue::Na);
        assert_eq!(sheet.cell(address("C1")).unwrap().format, Format::Fixed(2));
        assert_eq!(
            sheet.cell(address("B2")).unwrap().content,
            Some(CellContent::Label {
                prefix: '\'',
                text: "CAFEé".into()
            })
        );
        put(&mut sheet, "D2", "+D1*2");
        put(&mut sheet, "E2", "+E1+1");
        put(&mut sheet, "F2", "+F1+1");
        assert_eq!(value(&sheet, "D2"), CalcValue::Number(3.0));
        assert_eq!(value(&sheet, "E2"), CalcValue::Err);
        assert_eq!(value(&sheet, "F2"), CalcValue::Na);
        put(&mut sheet, "D1", "+A1/2");
        assert_eq!(value(&sheet, "D2"), CalcValue::Number(-42.0));
        assert_eq!(value(&sheet, "E1"), CalcValue::Err);
        assert_eq!(value(&sheet, "F1"), CalcValue::Na);
    }

    #[test]
    fn evaluates_arithmetic_functions_and_sparse_rectangular_ranges() {
        let mut sheet = Sheet::default();
        for (name, input) in [
            ("A1", "8"),
            ("A2", "-A1/2"),
            ("B2", "4"),
            ("B3", "'text"),
            ("C2", "100"),
        ] {
            put(&mut sheet, name, input);
        }
        for (input, expected) in [
            ("+A1*2", 16.0),
            ("-a1/2", -4.0),
            ("(A1+B2)/A1", 1.5),
            ("+A1+10", 18.0),
            ("+1.5E-1+.25", 0.4),
            ("@SUM(A1..A2)", 4.0),
            ("@SUM(B3..A1, 2)", 10.0),
            ("@AVG(A1..B3)", 8.0 / 3.0),
            ("@MIN(A1..B3)", -4.0),
            ("@MAX(A1..B3)", 8.0),
            ("@COUNT(A1..B3)", 4.0),
            ("@COUNT(B3,A3,9)", 3.0),
            ("@ABS(A2)", 4.0),
            ("@INT(-2.5)", -2.0),
            ("@ROUND(1.234,2)", 1.23),
            ("@ROUND(-156,-1)", -160.0),
            ("@IF($A$1>=8,5,@ERR)", 5.0),
            ("@IF(A1<>8,@NA,6)", 6.0),
            ("+-2^2", -4.0),
        ] {
            put(&mut sheet, "D1", input);
            assert_eq!(value(&sheet, "D1"), CalcValue::Number(expected), "{input}");
        }
        assert!(sheet.enter(address("D1"), "@SUM(A1..)").is_err());
        assert_eq!(value(&sheet, "D1"), CalcValue::Number(-4.0));
    }

    #[test]
    fn evaluates_string_functions_and_recalculates_typed_dependencies() {
        let mut sheet = Sheet::default();
        put(&mut sheet, "A1", "'Café");
        put(&mut sheet, "A2", "12.5");
        for (source, expected) in [
            ("+\"Item: \"&A1", "Item: Café"),
            ("@LEFT(A1,3)", "Caf"),
            ("@RIGHT(A1,2)", "fé"),
            ("@MID(A1,0,2)", "Ca"),
            ("@MID(A1,3,10)", "é"),
            ("@MID(A1,4,1)", ""),
            ("@UPPER(A1)&\"!\"", "CAFÉ!"),
            ("@LOWER(A1)", "café"),
            ("@PROPER(\"354-a BABCOCK\")", "354-A Babcock"),
            ("@TRIM(\"  one   two  \")", "one two"),
            ("@REPEAT(@RIGHT(A1,1),3)", "ééé"),
            ("@STRING(A2,2)", "12.50"),
            ("@IF(A2>=10,A1,@ERR)", "Café"),
        ] {
            put(&mut sheet, "B1", source);
            assert_eq!(
                value(&sheet, "B1"),
                CalcValue::Text(expected.to_owned()),
                "{source}"
            );
        }
        for (source, expected) in [
            ("@LENGTH(A1)", 4.0),
            ("@FIND(\"o\",\"écho echo\",4)", 8.0),
            ("@VALUE(\" ($1,234.50) \")", -1234.50),
            ("@VALUE(\"49 3/4\")", 49.75),
            ("@VALUE(\"85%\")", 0.85),
            ("@VALUE(\"4.567E2\")", 456.7),
            ("@VALUE(A3)", 0.0),
            ("@EXACT(A1,\"café\")", 0.0),
            ("@EXACT(A1,\"Café\")", 1.0),
            ("@IF(0,@ERR,@VALUE(@STRING(A2,2)))", 12.5),
            ("@COUNT(A1..B1)", 2.0),
        ] {
            put(&mut sheet, "C1", source);
            let actual = value(&sheet, "C1");
            let CalcValue::Number(actual) = actual else {
                panic!("{source}: {actual:?}")
            };
            assert!((actual - expected).abs() < 1e-12, "{source}: {actual}");
        }
        for source in [
            "@FIND(\"CAFÉ\",A1,0)",
            "@REPEAT(A1,10000000000)",
            "@MID(A1,-1,2)",
            "@STRING(A2,16)",
            "@VALUE(\"3 + 7\")",
            "@VALUE(A2)",
            "+\"text\"&A2",
        ] {
            put(&mut sheet, "C1", source);
            assert_eq!(value(&sheet, "C1"), CalcValue::Err, "{source}");
        }
        put(&mut sheet, "C1", "@UPPER(B1)");
        put(&mut sheet, "D1", "@IF(A2>10,C1,0)");
        put(&mut sheet, "E1", "@COUNT(B1..C1)");
        put(&mut sheet, "A1", "'plum");
        assert_eq!(value(&sheet, "D1"), CalcValue::Text("PLUM".to_owned()));
        assert_eq!(value(&sheet, "E1"), CalcValue::Number(2.0));
        put(&mut sheet, "A2", "5");
        assert_eq!(value(&sheet, "D1"), CalcValue::Number(0.0));
        assert_eq!(value(&sheet, "B1"), CalcValue::Err);
    }

    #[test]
    fn recalculates_errors_and_circular_references_after_edits() {
        let mut sheet = Sheet::default();
        put(&mut sheet, "A1", "@NA");
        put(&mut sheet, "A2", "@SUM(A1..A1)");
        put(&mut sheet, "A3", "+A2*2");
        assert_eq!(value(&sheet, "A3"), CalcValue::Na);
        put(&mut sheet, "B1", "@COUNT(A1..A3)");
        assert_eq!(value(&sheet, "B1"), CalcValue::Number(3.0));
        put(&mut sheet, "A1", "+1/0");
        assert_eq!(value(&sheet, "A3"), CalcValue::Err);
        put(&mut sheet, "A1", "+A3");
        assert!(sheet.is_circular());
        assert_eq!(value(&sheet, "A1"), CalcValue::Err);
        assert_eq!(value(&sheet, "A2"), CalcValue::Err);
        assert_eq!(value(&sheet, "A3"), CalcValue::Err);
        put(&mut sheet, "A1", "@IF(1,4,A3)");
        assert!(!sheet.is_circular());
        assert_eq!(value(&sheet, "A3"), CalcValue::Number(8.0));
        sheet.erase_cell(address("A1"));
        assert_eq!(value(&sheet, "A3"), CalcValue::Number(0.0));
    }

    #[test]
    fn evaluates_a_dependency_chain_across_all_rows() {
        let mut sheet = Sheet::default();
        for row in 0..ROWS - 1 {
            let address = Address::new(0, row).unwrap();
            let source = format!("+A{}+1", row + 2);
            sheet
                .formulas
                .insert(address, Formula::parse(&source).unwrap());
            sheet.cells.insert(
                address,
                Cell {
                    content: Some(CellContent::Formula {
                        source,
                        cached: CalcValue::Err,
                    }),
                    format: Format::General,
                },
            );
        }
        put(&mut sheet, "A8192", "1");
        assert_eq!(value(&sheet, "A1"), CalcValue::Number(8192.0));
        put(&mut sheet, "A8192", "+A1");
        assert!(sheet.is_circular());
        assert_eq!(value(&sheet, "A1"), CalcValue::Err);
    }

    #[test]
    fn copy_shifts_relative_references_and_move_keeps_formula_text() {
        let mut sheet = Sheet::default();
        for (name, input) in [("A1", "2"), ("B1", "3"), ("A2", "5"), ("B2", "7")] {
            put(&mut sheet, name, input);
        }
        put(&mut sheet, "C1", "+A1+$A1+A$1+$A$1");
        sheet.set_format(address("C1"), Format::Fixed(2));
        sheet.transfer(address("C1"), address("D2"), false).unwrap();
        assert_eq!(sheet.cell(address("D2")).unwrap().format, Format::Fixed(2));
        assert_eq!(
            sheet
                .cell(address("D2"))
                .unwrap()
                .content
                .as_ref()
                .unwrap()
                .raw(),
            "+B2+$A2+B$1+$A$1"
        );
        assert_eq!(value(&sheet, "D2"), CalcValue::Number(17.0));
        sheet.transfer(address("D2"), address("D3"), true).unwrap();
        assert!(sheet.cell(address("D2")).is_none());
        assert_eq!(value(&sheet, "D3"), CalcValue::Number(17.0));

        put(&mut sheet, "C1", "@SUM(A1..B1)");
        sheet.transfer(address("C1"), address("B1"), false).unwrap();
        assert_eq!(
            sheet
                .cell(address("B1"))
                .unwrap()
                .content
                .as_ref()
                .unwrap()
                .raw(),
            "@SUM(#REF!..A1)"
        );
        assert_eq!(value(&sheet, "B1"), CalcValue::Err);
    }
}
