//! Bounded record inspection for the Lotus WK1 version 0x0406 profile.

use std::error::Error as StdError;
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::Path;

const BOF: u16 = 0x0000;
const EOF: u16 = 0x0001;
const INTEGER: u16 = 0x000D;
const NUMBER: u16 = 0x000E;
const LABEL: u16 = 0x000F;
const FORMULA: u16 = 0x0010;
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
            0x7FF0_0000_0000_0000 => Self::Error,
            0xFFF0_0000_0000_0000 => Self::NotAvailable,
            _ => Self::Binary64(bits),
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
        };
        while !rest.is_empty() {
            if sheet.records == MAX_RECORDS {
                return Err(Error::Limit("100,000 records"));
            }
            let offset = input.len() - rest.len();
            let (tag, payload, next) = record(rest, offset)?;
            sheet.records += 1;
            match tag {
                BOF => return Err(invalid(offset, "unexpected second BOF")),
                EOF if payload.is_empty() && next.is_empty() => return Ok(sheet),
                EOF => return Err(invalid(offset, "unexpected bytes at or after EOF")),
                INTEGER | NUMBER | LABEL | FORMULA => sheet.cells.push(cell(tag, payload, offset)?),
                _ => sheet.skipped += 1,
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
