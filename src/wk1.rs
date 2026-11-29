//! Bounded record inspection and writing for the Lotus WK1 version 0x0406 profile.

use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::fmt;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use heritage_dos_console::{CodePage, encode_char};

use crate::formula::{CalcValue, ParseError};
use crate::sheet::{Address, DEFAULT_WIDTH, Sheet};

const BOF: u16 = 0x0000;
const EOF: u16 = 0x0001;
const DIMENSIONS: u16 = 0x0006;
const COLW1: u16 = 0x0008;
const BLANK: u16 = 0x000C;
const INTEGER: u16 = 0x000D;
const NUMBER: u16 = 0x000E;
const LABEL: u16 = 0x000F;
const FORMULA: u16 = 0x0010;
const STRING: u16 = 0x0021;
const STRING_WK1: u16 = 0x0033;
const NONNUMERIC_CACHE: u64 = 0x7FF0_0000_0000_0000;
const MAX_RECORDS: usize = 100_000;

/// The WK1 version word in this profile's opening record.
pub const VERSION: u16 = 0x0406;

/// Maximum supported input size.
pub const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;

/// Read a regular WK1 input with a bounded allocation.
pub fn read_file(path: &Path) -> Result<Vec<u8>, Box<dyn StdError>> {
    let metadata = path.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES as u64 {
        return Err("input must be a regular file of at most 16 MiB".into());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Limit(&'static str),
    Header(&'static str),
    UnsupportedVersion(u16),
    Record { offset: usize, reason: &'static str },
    MissingEnd,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Limit(reason) => write!(f, "WK1 limit exceeded: {reason}"),
            Self::Header(reason) => write!(f, "invalid WK1 opening record: {reason}"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported Lotus worksheet version 0x{version:04X}")
            }
            Self::Record { offset, reason } => {
                write!(f, "invalid WK1 record at byte {offset}: {reason}")
            }
            Self::MissingEnd => write!(f, "missing WK1 end record"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Debug, PartialEq, Eq)]
pub struct Cell<'a> {
    /// Zero-based row from the cell record.
    pub row: u16,
    /// Zero-based column from the cell record.
    pub column: u16,
    /// Original format byte.
    pub format: u8,
    pub value: Value<'a>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Value<'a> {
    Integer(i16),
    /// Original IEEE 754 binary64 bits. Use `f64::from_bits` to obtain the value.
    Number {
        bits: u64,
    },
    Label {
        prefix: u8,
        bytes: &'a [u8],
    },
    Formula {
        /// Original bits of the stored binary64 result.
        cached_bits: u64,
        /// Framed formula bytes in their original order.
        tokens: &'a [u8],
    },
}

/// Interpretation of a WK1 formula cache. The cell retains its original bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormulaCache {
    Binary64(u64),
    Error,
    NotAvailable,
}

impl FormulaCache {
    /// Classify the exact WK1 cache sentinels for `ERR` and `NA`.
    pub fn from_bits(bits: u64) -> Self {
        match bits {
            NONNUMERIC_CACHE => Self::Error,
            0xFFF0_0000_0000_0000 => Self::NotAvailable,
            _ => Self::Binary64(bits),
        }
    }

    fn to_bits(value: &CalcValue) -> u64 {
        match value {
            CalcValue::Number(n) => n.to_bits(),
            CalcValue::Err | CalcValue::Text(_) => NONNUMERIC_CACHE,
            CalcValue::Na => 0xFFF0_0000_0000_0000,
        }
    }
}

impl fmt::Display for FormulaCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Binary64(bits) => write!(f, "{:?}", f64::from_bits(bits)),
            Self::Error => f.write_str("ERR"),
            Self::NotAvailable => f.write_str("NA"),
        }
    }
}

#[derive(Debug)]
pub struct Worksheet<'a> {
    records: usize,
    skipped: usize,
    cells: Vec<Cell<'a>>,
    formula_strings: BTreeMap<usize, &'a [u8]>,
    pub(crate) widths: BTreeMap<u16, u8>,
    pub(crate) blank_formats: BTreeMap<Address, u8>,
}

impl<'a> Worksheet<'a> {
    pub fn parse(input: &'a [u8]) -> Result<Self, Error> {
        if input.len() > MAX_FILE_BYTES {
            return Err(Error::Limit("16 MiB input size"));
        }

        let (tag, payload, mut rest) = record(input, 0)?;
        let (BOF, [lo, hi]) = (tag, payload) else {
            return Err(Error::Header("expected a two-byte BOF payload"));
        };
        let version = u16::from_le_bytes([*lo, *hi]);
        if version != VERSION {
            return Err(Error::UnsupportedVersion(version));
        }
        let mut sheet = Self {
            records: 1,
            skipped: 0,
            cells: Vec::new(),
            formula_strings: BTreeMap::new(),
            widths: BTreeMap::new(),
            blank_formats: BTreeMap::new(),
        };
        let mut previous_formula = None;
        while !rest.is_empty() {
            if sheet.records == MAX_RECORDS {
                return Err(Error::Limit("100,000 records"));
            }
            let offset = input.len() - rest.len();
            let (tag, payload, next) = record(rest, offset)?;
            let preceding_formula = previous_formula.take();
            sheet.records += 1;
            match tag {
                BOF => return Err(invalid(offset, "unexpected second BOF")),
                EOF if payload.is_empty() && next.is_empty() => return Ok(sheet),
                EOF => return Err(invalid(offset, "unexpected bytes at or after EOF")),
                INTEGER | NUMBER | LABEL | FORMULA => {
                    let cell = cell(tag, payload, offset)?;
                    sheet
                        .blank_formats
                        .remove(&Address::new(cell.column, cell.row).unwrap());
                    if tag == FORMULA {
                        previous_formula = Some(sheet.cells.len());
                    }
                    sheet.cells.push(cell);
                }
                _ => {
                    // Keep the inspection counts restricted to its original cell profile.
                    sheet.skipped += 1;
                    match (tag, payload) {
                        (STRING | STRING_WK1, [_, cl, ch, rl, rh, bytes @ .., 0]) => {
                            if let Some(index) = preceding_formula {
                                let formula = &sheet.cells[index];
                                if formula.column == u16::from_le_bytes([*cl, *ch])
                                    && formula.row == u16::from_le_bytes([*rl, *rh])
                                    && !bytes.contains(&0)
                                {
                                    sheet.formula_strings.insert(index, bytes);
                                }
                            }
                        }
                        (COLW1, [lo, hi, width]) => {
                            let col = u16::from_le_bytes([*lo, *hi]);
                            if col < crate::sheet::COLUMNS {
                                sheet.widths.insert(col, *width);
                            }
                        }
                        (BLANK, [format, col_lo, col_hi, row_lo, row_hi]) => {
                            if let Some(address) = Address::new(
                                u16::from_le_bytes([*col_lo, *col_hi]),
                                u16::from_le_bytes([*row_lo, *row_hi]),
                            ) {
                                sheet.blank_formats.insert(address, *format);
                            }
                        }
                        _ => {}
                    }
                }
            }
            rest = next;
        }
        Err(Error::MissingEnd)
    }

    /// Number of framed records, including BOF and EOF.
    pub fn record_count(&self) -> usize {
        self.records
    }

    /// Number of framed records outside the supported cell profile.
    pub fn skipped_count(&self) -> usize {
        self.skipped
    }

    /// Supported cell records in file order.
    pub fn cells(&self) -> &[Cell<'a>] {
        &self.cells
    }

    /// Original CP437 bytes from a string cache paired with a formula in `cells()`.
    pub fn formula_text(&self, cell_index: usize) -> Option<&'a [u8]> {
        self.formula_strings.get(&cell_index).copied()
    }
}

fn invalid(offset: usize, reason: &'static str) -> Error {
    Error::Record { offset, reason }
}

fn record(input: &[u8], offset: usize) -> Result<(u16, &[u8], &[u8]), Error> {
    let [tag_lo, tag_hi, len_lo, len_hi, tail @ ..] = input else {
        return Err(invalid(offset, "truncated record header"));
    };
    let tag = u16::from_le_bytes([*tag_lo, *tag_hi]);
    let len = usize::from(u16::from_le_bytes([*len_lo, *len_hi]));
    let (payload, rest) = tail
        .split_at_checked(len)
        .ok_or_else(|| invalid(offset, "truncated record payload"))?;
    Ok((tag, payload, rest))
}

fn cell(tag: u16, payload: &[u8], offset: usize) -> Result<Cell<'_>, Error> {
    let [format, col_lo, col_hi, row_lo, row_hi, tail @ ..] = payload else {
        return Err(invalid(offset, "truncated cell location"));
    };
    let row = u16::from_le_bytes([*row_lo, *row_hi]);
    let column = u16::from_le_bytes([*col_lo, *col_hi]);
    if row >= 8192 || column >= 256 {
        return Err(invalid(offset, "cell location outside the supported grid"));
    }

    let value = match (tag, tail) {
        (INTEGER, [lo, hi]) => Value::Integer(i16::from_le_bytes([*lo, *hi])),
        (INTEGER, _) => return Err(invalid(offset, "invalid integer cell length")),
        (NUMBER, bytes) => Value::Number {
            bits: u64::from_le_bytes(
                bytes
                    .try_into()
                    .map_err(|_| invalid(offset, "invalid number cell length"))?,
            ),
        },
        (LABEL, [prefix, bytes @ .., 0]) if !bytes.contains(&0) => Value::Label {
            prefix: *prefix,
            bytes,
        },
        (LABEL, _) => {
            return Err(invalid(
                offset,
                "expected a label prefix and a final zero byte",
            ));
        }
        (FORMULA, bytes) => {
            let Some((cached, [len_lo, len_hi, tokens @ ..])) = bytes.split_first_chunk::<8>()
            else {
                return Err(invalid(offset, "truncated formula header"));
            };
            let token_length = usize::from(u16::from_le_bytes([*len_lo, *len_hi]));
            if token_length != tokens.len() {
                return Err(invalid(
                    offset,
                    "formula token length does not match payload",
                ));
            }
            Value::Formula {
                cached_bits: u64::from_le_bytes(*cached),
                tokens,
            }
        }
        _ => unreachable!("cell opcodes are checked by the worksheet parser"),
    };
    Ok(Cell {
        row,
        column,
        format: *format,
        value,
    })
}

pub(crate) fn small_integer(value: f64) -> Option<i16> {
    let integer = value as i16;
    (f64::from(integer).to_bits() == value.to_bits()).then_some(integer)
}

pub(crate) fn encode_text(text: &str) -> Result<Vec<u8>, ParseError> {
    text.chars()
        .map(|ch| {
            encode_char(CodePage::Cp437, ch)
                .filter(|&byte| byte != 0)
                .ok_or(ParseError)
        })
        .collect()
}

pub(crate) fn write_file(
    sheet: &Sheet,
    path: &Path,
    replace: bool,
) -> Result<(), Box<dyn StdError>> {
    let bytes = encode(sheet)?;
    Ok(crate::write_atomic(path, replace, |file| {
        file.write_all(&bytes)
    })?)
}

fn encode(sheet: &Sheet) -> Result<Vec<u8>, Box<dyn StdError>> {
    use crate::sheet::{COLUMNS, CellContent};

    let mut output = Encoder::default();
    output.record(BOF, &VERSION.to_le_bytes())?;
    let mut dimensions = [0xffff; 4];
    if let Some((first, _)) = sheet.cells().next() {
        dimensions = [first.col(), first.row(), first.col(), first.row()];
        for (address, _) in sheet.cells() {
            dimensions[0] = dimensions[0].min(address.col());
            dimensions[2] = dimensions[2].max(address.col());
            dimensions[3] = dimensions[3].max(address.row());
        }
    }
    output.record(DIMENSIONS, &dimensions.map(u16::to_le_bytes).concat())?;

    for column in 0..COLUMNS {
        let width = sheet.column_width(column);
        if width != DEFAULT_WIDTH {
            let [lo, hi] = column.to_le_bytes();
            output.record(COLW1, &[lo, hi, width])?;
        }
    }
    for (address, cell) in sheet.cells() {
        let meta = sheet.metadata(address);
        let format = meta.and_then(|meta| meta.format).unwrap_or_else(|| {
            cell.format
                .to_wk1(matches!(cell.content, Some(CellContent::Label { .. })))
        });
        let [col_lo, col_hi] = address.col().to_le_bytes();
        let [row_lo, row_hi] = address.row().to_le_bytes();
        let mut payload = vec![format, col_lo, col_hi, row_lo, row_hi];
        let opcode = match &cell.content {
            Some(CellContent::Number(n)) => {
                if let Some(integer) = small_integer(*n) {
                    payload.extend(integer.to_le_bytes());
                    INTEGER
                } else {
                    payload.extend(n.to_le_bytes());
                    NUMBER
                }
            }
            Some(CellContent::Label { prefix, text }) => {
                payload.push(meta.and_then(|meta| meta.prefix).unwrap_or(*prefix as u8));
                payload.extend(
                    encode_text(text)
                        .map_err(|_| format!("{address} contains text outside CP437"))?,
                );
                payload.push(0);
                LABEL
            }
            Some(CellContent::Formula { cached, .. }) => {
                let encoded;
                let tokens = if let Some(tokens) = meta.and_then(|meta| meta.tokens.as_deref()) {
                    tokens
                } else {
                    encoded = sheet
                        .formula(address)
                        .ok_or(ParseError)
                        .and_then(|formula| formula.to_wk1(address))
                        .map_err(|_| format!("Cannot encode the formula in {address}"))?;
                    &encoded
                };
                let length =
                    u16::try_from(tokens.len()).map_err(|_| Error::Limit("formula tokens"))?;
                payload.extend(FormulaCache::to_bits(cached).to_le_bytes());
                payload.extend(length.to_le_bytes());
                payload.extend(tokens);
                FORMULA
            }
            None => BLANK,
        };
        output.record(opcode, &payload)?;
        if let Some(CellContent::Formula {
            cached: CalcValue::Text(text),
            ..
        }) = &cell.content
        {
            payload.truncate(5);
            payload.extend(
                encode_text(text)
                    .map_err(|_| format!("{address} contains a formula result outside CP437"))?,
            );
            payload.push(0);
            output.record(STRING, &payload)?;
        }
    }
    output.record(EOF, &[])?;
    Ok(output.bytes)
}

#[derive(Default)]
struct Encoder {
    bytes: Vec<u8>,
    records: usize,
}

impl Encoder {
    fn record(&mut self, opcode: u16, payload: &[u8]) -> Result<(), Error> {
        if self.records >= MAX_RECORDS {
            return Err(Error::Limit("100,000 records"));
        }
        if self.bytes.len() + 4 + payload.len() > MAX_FILE_BYTES {
            return Err(Error::Limit("16 MiB output size"));
        }
        let size = u16::try_from(payload.len()).map_err(|_| Error::Limit("record length"))?;
        self.bytes.extend(opcode.to_le_bytes());
        self.bytes.extend(size.to_le_bytes());
        self.bytes.extend(payload);
        self.records += 1;
        Ok(())
    }
}
