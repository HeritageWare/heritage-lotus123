//! Parser and evaluator for interactive Lotus formulas.

use std::collections::{BTreeMap, HashMap, HashSet, btree_map};
use std::fmt;
use std::ops::{Range, RangeInclusive};

use crate::sheet::{Address, Cell, CellContent, Names, range_name};

use crate::sheet::CellRange as SheetRange;
pub(crate) use wk1_rpn::NamedReferences;

#[path = "wk1_rpn.rs"]
mod wk1_rpn;

const MAX_TOKENS: usize = 256;
const MAX_SOURCE_BYTES: usize = 4096;
const MAX_TEXT_BYTES: usize = 4096;
const SIGN_PRECEDENCE: u8 = 4;

#[derive(Clone, Debug, PartialEq)]
pub enum CalcValue {
    Number(f64),
    Text(String),
    Err,
    Na,
}

impl CalcValue {
    fn finite(value: f64) -> Self {
        if value.is_finite() {
            Self::Number(value)
        } else {
            Self::Err
        }
    }

    fn unary(self, op: fn(f64) -> f64) -> Self {
        match self {
            Self::Number(value) => Self::finite(op(value)),
            Self::Text(_) => Self::finite(op(0.0)),
            error => error,
        }
    }

    fn binary(self, other: Self, op: fn(f64, f64) -> f64) -> Self {
        match (self, other) {
            (Self::Err, _) | (_, Self::Err) => Self::Err,
            (Self::Na, _) | (_, Self::Na) => Self::Na,
            (Self::Number(a), Self::Number(b)) => Self::finite(op(a, b)),
            (Self::Number(a), Self::Text(_)) => Self::finite(op(a, 0.0)),
            (Self::Text(_), Self::Number(b)) => Self::finite(op(0.0, b)),
            (Self::Text(_), Self::Text(_)) => Self::finite(op(0.0, 0.0)),
        }
    }

    fn text(value: String) -> Self {
        if value.len() <= MAX_TEXT_BYTES {
            Self::Text(value)
        } else {
            Self::Err
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ParseError;

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Invalid or unsupported formula")
    }
}

impl std::error::Error for ParseError {}

#[derive(Clone, Copy)]
struct Reference {
    address: Address,
    fixed_col: bool,
    fixed_row: bool,
}

impl Reference {
    fn parse(text: &str) -> Option<Self> {
        let fixed_col = text.starts_with('$');
        let text = text.strip_prefix('$').unwrap_or(text);
        let row_start = text.bytes().position(|byte| !byte.is_ascii_alphabetic())?;
        let (column, row) = text.split_at(row_start);
        let fixed_row = row.starts_with('$');
        let row = row.strip_prefix('$').unwrap_or(row);
        Some(Self {
            address: Address::from_names(column, row)?,
            fixed_col,
            fixed_row,
        })
    }

    fn shifted(self, dx: i32, dy: i32) -> String {
        let col = i32::from(self.address.col()) + if self.fixed_col { 0 } else { dx };
        let row = i32::from(self.address.row()) + if self.fixed_row { 0 } else { dy };
        let address = u16::try_from(col)
            .ok()
            .zip(u16::try_from(row).ok())
            .and_then(|(col, row)| Address::new(col, row));
        match address {
            Some(address) => format!(
                "{}{}{}{}",
                if self.fixed_col { "$" } else { "" },
                address.column_name(),
                if self.fixed_row { "$" } else { "" },
                address.row() + 1,
            ),
            None => "#REF!".to_owned(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Formula {
    root: Expr,
    references: Vec<(Range<usize>, Reference)>,
    uses_names: bool,
}

impl Formula {
    pub(crate) fn parse(source: &str) -> Result<Self, ParseError> {
        let tokens = tokenize(source)?;
        let mut parser = Parser {
            source,
            tokens: tokens.into_iter().peekable(),
            references: Vec::new(),
            uses_names: false,
        };
        let root = parser.expression(0)?;
        if parser.peek().is_some() {
            return Err(ParseError);
        }
        Ok(Self {
            root,
            references: parser.references,
            uses_names: parser.uses_names,
        })
    }

    pub(crate) fn uses_names(&self) -> bool {
        self.uses_names
    }

    pub(crate) fn evaluate(&self, cells: &BTreeMap<Address, Cell>, names: &Names) -> CalcValue {
        Calculator::new(cells, &BTreeMap::new(), names, HashMap::new())
            .run(Task::Evaluate(&self.root))
    }

    pub(crate) fn copy_source(&self, source: &str, from: Address, to: Address) -> String {
        let dx = i32::from(to.col()) - i32::from(from.col());
        let dy = i32::from(to.row()) - i32::from(from.row());
        let mut result = String::new();
        let mut rest = 0;
        for (span, reference) in &self.references {
            result.push_str(&source[rest..span.start]);
            result.push_str(&reference.shifted(dx, dy));
            rest = span.end;
        }
        result.push_str(&source[rest..]);
        result
    }
}

#[derive(Clone)]
enum Expr {
    Value(CalcValue),
    Reference(Option<Reference>),
    Name(String),
    Group(Box<Expr>),
    Unary(Unary, Box<Expr>),
    Binary(Binary, Box<Expr>, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
    TextFunction(&'static TextFunction, Vec<Expr>),
    Aggregate(Aggregate, Vec<Argument>),
}

#[derive(Clone)]
enum Argument {
    Scalar(Expr),
    Cells(Reference, Reference),
    InvalidRange,
}

#[derive(Clone, Copy)]
enum Unary {
    Plus,
    Minus,
    Abs,
    Int,
}

impl Unary {
    fn apply(self, value: CalcValue) -> CalcValue {
        match self {
            Self::Plus => match value {
                CalcValue::Number(n) => CalcValue::finite(n),
                _ => value,
            },
            Self::Minus => value.unary(|n| -n),
            Self::Abs => value.unary(f64::abs),
            Self::Int => value.unary(f64::trunc),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Binary {
    Concat,
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Round,
}

impl Binary {
    fn precedence(self) -> u8 {
        match self {
            Self::Concat => 0,
            Self::Equal
            | Self::NotEqual
            | Self::Less
            | Self::LessEqual
            | Self::Greater
            | Self::GreaterEqual => 1,
            Self::Add | Self::Sub => SIGN_PRECEDENCE - 2,
            Self::Mul | Self::Div => SIGN_PRECEDENCE - 1,
            Self::Pow => SIGN_PRECEDENCE + 1,
            Self::Round => unreachable!(),
        }
    }

    fn apply(self, a: CalcValue, b: CalcValue) -> CalcValue {
        use CalcValue::{Err, Na, Number, Text};

        if self == Self::Concat {
            return match (a, b) {
                (Text(mut a), Text(b)) if a.len() + b.len() <= MAX_TEXT_BYTES => {
                    a.push_str(&b);
                    Text(a)
                }
                (Err, _) | (_, Err) => Err,
                (Na, _) | (_, Na) => Na,
                _ => Err,
            };
        }
        if let (Text(a), Text(b)) = (&a, &b) {
            let result = match self {
                Self::Equal => Some(a == b),
                Self::NotEqual => Some(a != b),
                Self::Less => Some(a < b),
                Self::LessEqual => Some(a <= b),
                Self::Greater => Some(a > b),
                Self::GreaterEqual => Some(a >= b),
                _ => None,
            };
            if let Some(result) = result {
                return Number(f64::from(result));
            }
        }
        self.numeric(a, b)
    }

    fn numeric(self, a: CalcValue, b: CalcValue) -> CalcValue {
        a.binary(
            b,
            match self {
                Self::Concat => unreachable!(),
                Self::Add => |a, b| a + b,
                Self::Sub => |a, b| a - b,
                Self::Mul => |a, b| a * b,
                Self::Div => |a, b| a / b,
                Self::Pow => f64::powf,
                Self::Equal => |a, b| f64::from(a == b),
                Self::NotEqual => |a, b| f64::from(a != b),
                Self::Less => |a, b| f64::from(a < b),
                Self::LessEqual => |a, b| f64::from(a <= b),
                Self::Greater => |a, b| f64::from(a > b),
                Self::GreaterEqual => |a, b| f64::from(a >= b),
                Self::Round => |a, b| {
                    let digits = b.trunc();
                    let scale = 10_f64.powf(digits.abs());
                    if digits < 0.0 {
                        if scale.is_finite() {
                            (a / scale).round() * scale
                        } else {
                            0.0_f64.copysign(a)
                        }
                    } else if (a * scale).is_finite() {
                        (a * scale).round() / scale
                    } else {
                        a
                    }
                },
            },
        )
    }
}

struct TextFunction {
    name: &'static str,
    opcode: u8,
    arity: u8,
    evaluate: fn(&[CalcValue]) -> Option<CalcValue>,
}

impl TextFunction {
    const fn new(
        name: &'static str,
        opcode: u8,
        arity: u8,
        evaluate: fn(&[CalcValue]) -> Option<CalcValue>,
    ) -> Self {
        Self {
            name,
            opcode,
            arity,
            evaluate,
        }
    }

    fn apply(&self, operands: impl Iterator<Item = Operand>) -> CalcValue {
        let mut values = [CalcValue::Err, CalcValue::Err, CalcValue::Err];
        for (slot, operand) in values.iter_mut().zip(operands) {
            *slot = match operand {
                Operand::Blank if self.name == "@VALUE" => CalcValue::Text(String::new()),
                operand => operand.value(),
            };
        }
        let values = &values[..usize::from(self.arity)];
        if values.contains(&CalcValue::Err) {
            return CalcValue::Err;
        }
        if values.contains(&CalcValue::Na) {
            return CalcValue::Na;
        }
        (self.evaluate)(values).unwrap_or(CalcValue::Err)
    }
}

use CalcValue::{Number, Text};

const TEXT_FUNCTIONS: &[TextFunction] = &[
    TextFunction::new("@LENGTH", 0x46, 1, |args| match args {
        [Text(s)] => Some(Number(s.chars().count() as f64)),
        _ => None,
    }),
    TextFunction::new("@VALUE", 0x47, 1, |args| match args {
        [Text(s)] => Some(CalcValue::finite(parse_number(s)?)),
        _ => None,
    }),
    TextFunction::new("@STRING", 0x48, 2, |args| match args {
        [Number(n), Number(decimals)] => {
            let digits = count(*decimals)?;
            (digits <= usize::from(crate::sheet::MAX_DECIMALS))
                .then(|| Text(format!("{n:.digits$}")))
        }
        _ => None,
    }),
    TextFunction::new("@MID", 0x49, 3, |args| match args {
        [Text(s), Number(start), Number(n)] => Some(Text(
            s.chars().skip(count(*start)?).take(count(*n)?).collect(),
        )),
        _ => None,
    }),
    TextFunction::new("@FIND", 0x4c, 3, |args| match args {
        [Text(needle), Text(s), Number(start)] => {
            let start = count(*start)?;
            let byte = if start == 0 {
                0
            } else {
                let (index, ch) = s.char_indices().nth(start - 1)?;
                index + ch.len_utf8()
            };
            let pos = s[byte..].find(needle)?;
            Some(Number((start + s[byte..byte + pos].chars().count()) as f64))
        }
        _ => None,
    }),
    TextFunction::new("@REPEAT", 0x65, 2, |args| match args {
        [Text(s), Number(n)] => {
            let n = count(*n)?;
            (s.len().checked_mul(n)? <= MAX_TEXT_BYTES).then(|| Text(s.repeat(n)))
        }
        _ => None,
    }),
    TextFunction::new("@UPPER", 0x66, 1, |args| match args {
        [Text(s)] => Some(CalcValue::text(s.to_uppercase())),
        _ => None,
    }),
    TextFunction::new("@LOWER", 0x67, 1, |args| match args {
        [Text(s)] => Some(CalcValue::text(s.to_lowercase())),
        _ => None,
    }),
    TextFunction::new("@LEFT", 0x68, 2, |args| match args {
        [Text(s), Number(n)] => Some(Text(s.chars().take(count(*n)?).collect())),
        _ => None,
    }),
    TextFunction::new("@RIGHT", 0x69, 2, |args| match args {
        [Text(s), Number(n)] => {
            let start = s.chars().count().saturating_sub(count(*n)?);
            Some(Text(s.chars().skip(start).collect()))
        }
        _ => None,
    }),
    TextFunction::new("@PROPER", 0x6b, 1, |args| match args {
        [Text(s)] => {
            let mut result = String::new();
            let mut first = true;
            for ch in s.chars() {
                if first {
                    result.extend(ch.to_uppercase());
                } else {
                    result.extend(ch.to_lowercase());
                }
                first = !ch.is_alphabetic();
            }
            Some(CalcValue::text(result))
        }
        _ => None,
    }),
    TextFunction::new("@TRIM", 0x6d, 1, |args| match args {
        [Text(s)] => Some(Text(
            s.split(' ')
                .filter(|word| !word.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
        )),
        _ => None,
    }),
    TextFunction::new("@EXACT", 0x71, 2, |args| match args {
        [Text(a), Text(b)] => Some(Number(f64::from(a == b))),
        _ => None,
    }),
];

fn count(n: f64) -> Option<usize> {
    (n.is_finite() && n >= 0.0 && n.fract() == 0.0).then_some(n as usize)
}

fn parse_number(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() {
        return Some(0.0);
    }
    let (sign, text) = match text.as_bytes()[0] {
        b'+' => (1.0, &text[1..]),
        b'-' => (-1.0, &text[1..]),
        b'(' => (-1.0, text.strip_prefix('(')?.strip_suffix(')')?),
        _ => (1.0, text),
    };
    let text = text.strip_prefix('$').unwrap_or(text);
    let (text, scale) = text.strip_suffix('%').map_or((text, 1.0), |n| (n, 100.0));
    let number = if let Some((whole, fraction)) = text.split_once(' ') {
        let whole = whole.parse::<u64>().ok()?;
        whole as f64 + parse_fraction(fraction)?
    } else if text.contains('/') {
        parse_fraction(text)?
    } else {
        let number = if let Some((whole, fraction)) = text.split_once('.') {
            format!("{}.{}", ungroup_number(whole)?, fraction)
        } else {
            ungroup_number(text)?
        };
        if !number
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_digit() || *b == b'.')
        {
            return None;
        }
        number.parse::<f64>().ok()?
    };
    Some(sign * number / scale)
}

fn parse_fraction(text: &str) -> Option<f64> {
    let (numerator, denominator) = text.split_once('/')?;
    Some(numerator.parse::<u64>().ok()? as f64 / denominator.parse::<u64>().ok()? as f64)
}

fn ungroup_number(text: &str) -> Option<String> {
    if !text.contains(',') {
        return Some(text.to_owned());
    }
    let (first, rest) = text.split_once(',')?;
    (!first.is_empty()
        && first.len() <= 3
        && first.bytes().all(|b| b.is_ascii_digit())
        && rest
            .split(',')
            .all(|group| group.len() == 3 && group.bytes().all(|b| b.is_ascii_digit())))
    .then(|| text.replace(',', ""))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Aggregate {
    Sum,
    Avg,
    Min,
    Max,
    Count,
}

struct AggregateValues {
    function: Aggregate,
    sum: f64,
    min: f64,
    max: f64,
    count: u32,
    error: Option<CalcValue>,
}

impl AggregateValues {
    fn new(function: Aggregate) -> Self {
        Self {
            function,
            sum: 0.0,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            count: 0,
            error: None,
        }
    }

    fn add(&mut self, value: CalcValue) {
        match value {
            CalcValue::Err => self.error = Some(CalcValue::Err),
            CalcValue::Na => {
                self.error.get_or_insert(CalcValue::Na);
            }
            CalcValue::Number(n) => {
                self.sum += n;
                self.min = self.min.min(n);
                self.max = self.max.max(n);
                self.count += 1;
            }
            CalcValue::Text(_) if self.function == Aggregate::Count => self.count += 1,
            CalcValue::Text(_) => {}
        }
    }

    fn result(self) -> CalcValue {
        self.error.unwrap_or_else(|| {
            CalcValue::finite(match self.function {
                Aggregate::Sum => self.sum,
                Aggregate::Avg => self.sum / f64::from(self.count),
                Aggregate::Min if self.count > 0 => self.min,
                Aggregate::Max if self.count > 0 => self.max,
                Aggregate::Min | Aggregate::Max => 0.0,
                Aggregate::Count => f64::from(self.count),
            })
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Number,
    Text,
    Reference,
    InvalidRef,
    Function,
    Operator(Binary),
    Open,
    Close,
    Comma,
    Range,
}

fn tokenize(source: &str) -> Result<Vec<(Kind, Range<usize>)>, ParseError> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(ParseError);
    }
    let bytes = source.as_bytes();
    let mut offset = 0;
    let mut tokens = Vec::new();
    while let Some(&byte) = bytes.get(offset) {
        let start = offset;
        offset += 1;
        let kind = match byte {
            b if b.is_ascii_whitespace() => continue,
            b'0'..=b'9' | b'.' if bytes.get(start..start + 2) != Some(b"..") => {
                offset = start;
                while bytes.get(offset).is_some_and(u8::is_ascii_digit) {
                    offset += 1;
                }
                if bytes.get(offset) == Some(&b'.') && bytes.get(offset + 1) != Some(&b'.') {
                    offset += 1;
                    while bytes.get(offset).is_some_and(u8::is_ascii_digit) {
                        offset += 1;
                    }
                }
                if matches!(bytes.get(offset), Some(b'E' | b'e')) {
                    offset += 1;
                    if matches!(bytes.get(offset), Some(b'+' | b'-')) {
                        offset += 1;
                    }
                    while bytes.get(offset).is_some_and(u8::is_ascii_digit) {
                        offset += 1;
                    }
                }
                Kind::Number
            }
            b'A'..=b'Z' | b'a'..=b'z' | b'_' | b'$' => {
                while bytes
                    .get(offset)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(*b, b'$' | b'_'))
                {
                    offset += 1;
                }
                Kind::Reference
            }
            b'#' if bytes.get(start..start + 5) == Some(b"#REF!") => {
                offset = start + 5;
                Kind::InvalidRef
            }
            b'@' => {
                while bytes.get(offset).is_some_and(u8::is_ascii_alphabetic) {
                    offset += 1;
                }
                Kind::Function
            }
            b'+' => Kind::Operator(Binary::Add),
            b'&' => Kind::Operator(Binary::Concat),
            b'-' => Kind::Operator(Binary::Sub),
            b'*' => Kind::Operator(Binary::Mul),
            b'/' => Kind::Operator(Binary::Div),
            b'^' => Kind::Operator(Binary::Pow),
            b'=' => Kind::Operator(Binary::Equal),
            b'<' | b'>' => {
                let operator = match (byte, bytes.get(offset)) {
                    (b'<', Some(b'=')) => Binary::LessEqual,
                    (b'>', Some(b'=')) => Binary::GreaterEqual,
                    (b'<', Some(b'>')) => Binary::NotEqual,
                    (b'<', _) => Binary::Less,
                    _ => Binary::Greater,
                };
                if matches!(
                    operator,
                    Binary::LessEqual | Binary::GreaterEqual | Binary::NotEqual
                ) {
                    offset += 1;
                }
                Kind::Operator(operator)
            }
            b'(' => Kind::Open,
            b')' => Kind::Close,
            b',' => Kind::Comma,
            b'"' => {
                loop {
                    offset += bytes
                        .get(offset..)
                        .ok_or(ParseError)?
                        .iter()
                        .position(|&byte| byte == b'"')
                        .ok_or(ParseError)?
                        + 1;
                    if bytes.get(offset) != Some(&b'"') {
                        break;
                    }
                    offset += 1;
                }
                Kind::Text
            }
            b'.' if bytes.get(offset) == Some(&b'.') => {
                offset += 1;
                Kind::Range
            }
            _ => return Err(ParseError),
        };
        tokens.push((kind, start..offset));
        if tokens.len() > MAX_TOKENS {
            return Err(ParseError);
        }
    }
    Ok(tokens)
}

struct Parser<'a> {
    source: &'a str,
    tokens: std::iter::Peekable<std::vec::IntoIter<(Kind, Range<usize>)>>,
    references: Vec<(Range<usize>, Reference)>,
    uses_names: bool,
}

impl Parser<'_> {
    fn peek(&mut self) -> Option<Kind> {
        self.tokens.peek().map(|(kind, _)| *kind)
    }

    fn take(&mut self, kind: Kind) -> bool {
        self.tokens.next_if(|(next, _)| *next == kind).is_some()
    }

    fn expect(&mut self, kind: Kind) -> Result<(), ParseError> {
        self.take(kind).then_some(()).ok_or(ParseError)
    }

    fn expression(&mut self, min_precedence: u8) -> Result<Expr, ParseError> {
        let (kind, span) = self.tokens.next().ok_or(ParseError)?;
        let mut expr = match kind {
            Kind::Number => {
                let number = self.source[span].parse::<f64>().map_err(|_| ParseError)?;
                Expr::Value(CalcValue::finite(number))
            }
            Kind::Text => Expr::Value(CalcValue::Text(
                self.source[span][1..]
                    .strip_suffix('"')
                    .unwrap()
                    .replace("\"\"", "\""),
            )),
            Kind::Reference => {
                let text = &self.source[span.clone()];
                if let Some(reference) = Reference::parse(text) {
                    self.references.push((span, reference));
                    Expr::Reference(Some(reference))
                } else {
                    self.uses_names = true;
                    Expr::Name(range_name(text).ok_or(ParseError)?)
                }
            }
            Kind::InvalidRef => Expr::Reference(None),
            Kind::Operator(Binary::Add) => {
                Expr::Unary(Unary::Plus, Box::new(self.expression(SIGN_PRECEDENCE)?))
            }
            Kind::Operator(Binary::Sub) => {
                Expr::Unary(Unary::Minus, Box::new(self.expression(SIGN_PRECEDENCE)?))
            }
            Kind::Open => {
                let expr = self.expression(0)?;
                self.expect(Kind::Close)?;
                Expr::Group(Box::new(expr))
            }
            Kind::Function => self.function(span)?,
            _ => return Err(ParseError),
        };
        while let Some(Kind::Operator(op)) = self.peek() {
            let precedence = op.precedence();
            if precedence < min_precedence {
                break;
            }
            self.tokens.next();
            let rhs = self.expression(precedence + u8::from(op != Binary::Pow))?;
            expr = Expr::Binary(op, Box::new(expr), Box::new(rhs));
        }
        Ok(expr)
    }

    fn reference(&mut self, span: Range<usize>) -> Result<Reference, ParseError> {
        let reference = Reference::parse(&self.source[span.clone()]).ok_or(ParseError)?;
        self.references.push((span, reference));
        Ok(reference)
    }

    fn function(&mut self, span: Range<usize>) -> Result<Expr, ParseError> {
        let name = self.source[span].to_ascii_uppercase();
        let constant = match name.as_str() {
            "@ERR" => Some(CalcValue::Err),
            "@NA" => Some(CalcValue::Na),
            _ => None,
        };
        if let Some(value) = constant {
            if self.take(Kind::Open) {
                self.expect(Kind::Close)?;
            }
            return Ok(Expr::Value(value));
        }

        self.expect(Kind::Open)?;
        let expr = match name.as_str() {
            "@ABS" => Expr::Unary(Unary::Abs, Box::new(self.expression(0)?)),
            "@INT" => Expr::Unary(Unary::Int, Box::new(self.expression(0)?)),
            "@ROUND" => {
                let value = self.expression(0)?;
                self.expect(Kind::Comma)?;
                Expr::Binary(
                    Binary::Round,
                    Box::new(value),
                    Box::new(self.expression(0)?),
                )
            }
            "@IF" => {
                let condition = self.expression(0)?;
                self.expect(Kind::Comma)?;
                let yes = self.expression(0)?;
                self.expect(Kind::Comma)?;
                Expr::If(
                    Box::new(condition),
                    Box::new(yes),
                    Box::new(self.expression(0)?),
                )
            }
            "@SUM" => self.aggregate(Aggregate::Sum)?,
            "@AVG" => self.aggregate(Aggregate::Avg)?,
            "@MIN" => self.aggregate(Aggregate::Min)?,
            "@MAX" => self.aggregate(Aggregate::Max)?,
            "@COUNT" => self.aggregate(Aggregate::Count)?,
            _ => {
                let function = TEXT_FUNCTIONS
                    .iter()
                    .find(|function| function.name == name)
                    .ok_or(ParseError)?;
                let mut args = Vec::with_capacity(usize::from(function.arity));
                for index in 0..function.arity {
                    if index > 0 {
                        self.expect(Kind::Comma)?;
                    }
                    args.push(self.expression(0)?);
                }
                Expr::TextFunction(function, args)
            }
        };
        self.expect(Kind::Close)?;
        Ok(expr)
    }

    fn aggregate(&mut self, function: Aggregate) -> Result<Expr, ParseError> {
        let mut args = Vec::new();
        loop {
            let expr = self.expression(0)?;
            let arg = if self.take(Kind::Range) {
                let Expr::Reference(first) = expr.ungrouped() else {
                    return Err(ParseError);
                };
                let (kind, span) = self.tokens.next().ok_or(ParseError)?;
                let last = match kind {
                    Kind::Reference => Some(self.reference(span)?),
                    Kind::InvalidRef => None,
                    _ => return Err(ParseError),
                };
                match (*first, last) {
                    (Some(first), Some(last)) => Argument::Cells(first, last),
                    _ => Argument::InvalidRange,
                }
            } else {
                Argument::Scalar(expr)
            };
            args.push(arg);
            if !self.take(Kind::Comma) {
                return Ok(Expr::Aggregate(function, args));
            }
        }
    }
}

impl Expr {
    fn ungrouped(&self) -> &Self {
        match self {
            Self::Group(expr) => expr.ungrouped(),
            _ => self,
        }
    }
}

enum Task<'a> {
    Visit(Address),
    Cache(Address),
    Evaluate(&'a Expr),
    Unary(Unary),
    Binary(Binary),
    If(&'a Expr, &'a Expr),
    TextFunction(&'static TextFunction),
    Aggregate(Box<AggregateTask<'a>>),
}

enum Operand {
    Blank,
    Value(CalcValue),
}

impl Operand {
    fn value(self) -> CalcValue {
        match self {
            Self::Blank => CalcValue::Number(0.0),
            Self::Value(value) => value,
        }
    }
}

pub(crate) fn recalculate(
    cells: &BTreeMap<Address, Cell>,
    formulas: &BTreeMap<Address, Formula>,
    names: &Names,
    cached: HashMap<Address, CalcValue>,
) -> (HashMap<Address, CalcValue>, bool) {
    let mut calculator = Calculator::new(cells, formulas, names, cached);
    for &address in formulas.keys() {
        if !calculator.cached.contains_key(&address) {
            calculator.run(Task::Visit(address));
        }
    }
    (calculator.cached, calculator.circular)
}

struct Calculator<'a> {
    cells: &'a BTreeMap<Address, Cell>,
    formulas: &'a BTreeMap<Address, Formula>,
    names: &'a Names,
    cached: HashMap<Address, CalcValue>,
    active: HashSet<Address>,
    circular: bool,
    tasks: Vec<Task<'a>>,
    values: Vec<Operand>,
}

impl<'a> Calculator<'a> {
    fn new(
        cells: &'a BTreeMap<Address, Cell>,
        formulas: &'a BTreeMap<Address, Formula>,
        names: &'a Names,
        cached: HashMap<Address, CalcValue>,
    ) -> Self {
        Self {
            cells,
            formulas,
            names,
            cached,
            active: HashSet::new(),
            circular: false,
            tasks: Vec::new(),
            values: Vec::new(),
        }
    }

    fn run(&mut self, first: Task<'a>) -> CalcValue {
        self.tasks.push(first);
        while let Some(task) = self.tasks.pop() {
            let value = match task {
                Task::Visit(address) => {
                    self.visit(address);
                    continue;
                }
                Task::Cache(address) => {
                    let value = self.pop_value();
                    self.values.push(Operand::Value(value.clone()));
                    self.cached.insert(address, value);
                    self.active.remove(&address);
                    continue;
                }
                Task::Evaluate(expr) => {
                    self.evaluate(expr);
                    continue;
                }
                Task::Unary(op) => op.apply(self.pop_value()),
                Task::Binary(op) => {
                    let right = self.pop_value();
                    op.apply(self.pop_value(), right)
                }
                Task::If(yes, no) => match self.pop_value() {
                    CalcValue::Number(n) if n != 0.0 => {
                        self.tasks.push(Task::Evaluate(yes));
                        continue;
                    }
                    CalcValue::Number(_) | CalcValue::Text(_) => {
                        self.tasks.push(Task::Evaluate(no));
                        continue;
                    }
                    error => error,
                },
                Task::TextFunction(function) => {
                    let start = self.values.len() - usize::from(function.arity);
                    function.apply(self.values.drain(start..))
                }
                Task::Aggregate(mut aggregate) => {
                    aggregate.values.add(self.pop_value());
                    self.advance_aggregate(aggregate);
                    continue;
                }
            };
            self.values.push(Operand::Value(value));
        }
        self.pop_value()
    }

    fn pop_value(&mut self) -> CalcValue {
        self.values.pop().unwrap().value()
    }

    fn visit(&mut self, address: Address) {
        let value = if let Some(value) = self.cached.get(&address) {
            value.clone()
        } else if let Some(formula) = self.formulas.get(&address) {
            if self.active.insert(address) {
                self.tasks.push(Task::Cache(address));
                self.tasks.push(Task::Evaluate(&formula.root));
                return;
            }
            self.circular = true;
            CalcValue::Err
        } else {
            match self
                .cells
                .get(&address)
                .and_then(|cell| cell.content.as_ref())
            {
                Some(CellContent::Number(value)) => CalcValue::finite(*value),
                Some(CellContent::Label { text, .. }) => CalcValue::Text(text.clone()),
                Some(CellContent::Formula { cached, .. }) => cached.clone(),
                None => {
                    self.values.push(Operand::Blank);
                    return;
                }
            }
        };
        self.values.push(Operand::Value(value));
    }

    fn evaluate(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Value(value) => self.values.push(Operand::Value(value.clone())),
            Expr::Reference(Some(reference)) => self.tasks.push(Task::Visit(reference.address)),
            Expr::Reference(None) => self.values.push(Operand::Value(CalcValue::Err)),
            Expr::Name(name) => match self.names.get(name).map(|range| range.endpoints()) {
                Some((first, last)) if first == last => self.tasks.push(Task::Visit(first)),
                _ => self.values.push(Operand::Value(CalcValue::Err)),
            },
            Expr::Group(expr) => self.tasks.push(Task::Evaluate(expr)),
            Expr::Unary(op, expr) => {
                self.tasks.push(Task::Unary(*op));
                self.tasks.push(Task::Evaluate(expr));
            }
            Expr::Binary(op, lhs, rhs) => {
                self.tasks.push(Task::Binary(*op));
                self.tasks.push(Task::Evaluate(rhs));
                self.tasks.push(Task::Evaluate(lhs));
            }
            Expr::If(condition, yes, no) => {
                self.tasks.push(Task::If(yes, no));
                self.tasks.push(Task::Evaluate(condition));
            }
            Expr::TextFunction(function, args) => {
                self.tasks.push(Task::TextFunction(function));
                self.tasks.extend(args.iter().rev().map(Task::Evaluate));
            }
            Expr::Aggregate(function, args) => {
                let aggregate = Box::new(AggregateTask {
                    values: AggregateValues::new(*function),
                    args: args.iter(),
                    range: None,
                });
                self.advance_aggregate(aggregate);
            }
        }
    }

    // One continuation per aggregate keeps evaluation bounded even for overlapping ranges.
    fn advance_aggregate(&mut self, mut aggregate: Box<AggregateTask<'a>>) {
        let Some(task) = aggregate.next(self.cells, self.names) else {
            self.values.push(Operand::Value(aggregate.values.result()));
            return;
        };
        self.tasks.push(Task::Aggregate(aggregate));
        self.tasks.push(task);
    }
}

struct AggregateTask<'a> {
    values: AggregateValues,
    args: std::slice::Iter<'a, Argument>,
    range: Option<CellRange<'a>>,
}

impl<'a> AggregateTask<'a> {
    fn next(&mut self, cells: &'a BTreeMap<Address, Cell>, names: &Names) -> Option<Task<'a>> {
        loop {
            if let Some(range) = &mut self.range
                && let Some(address) = range.next()
            {
                if matches!(self.values.function, Aggregate::Count) {
                    self.values.count += 1;
                    continue;
                }
                return Some(Task::Visit(address));
            }
            self.range = None;
            let count = self.values.function == Aggregate::Count;
            let range = match self.args.next()? {
                Argument::Scalar(expr) => match expr.ungrouped() {
                    Expr::Reference(Some(_)) if count => {
                        // A single address is an argument even when its cell is blank.
                        self.values.count += 1;
                        continue;
                    }
                    Expr::Name(name) => {
                        let Some(&range) = names.get(name) else {
                            self.values.add(CalcValue::Err);
                            continue;
                        };
                        let (first, last) = range.endpoints();
                        if first == last {
                            if count {
                                self.values.count += 1;
                                continue;
                            }
                            return Some(Task::Visit(first));
                        }
                        range
                    }
                    _ => return Some(Task::Evaluate(expr)),
                },
                Argument::InvalidRange => {
                    self.values.add(CalcValue::Err);
                    continue;
                }
                Argument::Cells(first, last) => SheetRange::new(first.address, last.address),
            };
            let (first, last) = range.endpoints();
            self.range = Some(CellRange {
                columns: first.col()..=last.col(),
                cells: cells.range(first..=last),
                include_labels: count,
            });
        }
    }
}

struct CellRange<'a> {
    columns: RangeInclusive<u16>,
    cells: btree_map::Range<'a, Address, Cell>,
    include_labels: bool,
}

impl CellRange<'_> {
    fn next(&mut self) -> Option<Address> {
        self.cells.find_map(|(&address, cell)| {
            let content = match cell.content {
                Some(CellContent::Label { .. }) => self.include_labels,
                Some(_) => true,
                None => false,
            };
            (content && self.columns.contains(&address.col())).then_some(address)
        })
    }
}
