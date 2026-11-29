//! Parser and evaluator for interactive Lotus formulas.

use std::collections::{BTreeMap, HashMap, HashSet, btree_map};
use std::fmt;
use std::ops::{Range, RangeInclusive};

use crate::sheet::{Address, Cell, CellContent, Names, range_name};

use crate::sheet::CellRange as SheetRange;
use functions::*;

mod functions;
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
    ScalarFunction(&'static ScalarFunction, Vec<Expr>),
    Aggregate(Aggregate, Vec<Argument>),
    Choose(Vec<Expr>),
    RangeFunction(RangeFunction, Vec<Argument>),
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

struct ScalarFunction {
    name: &'static str,
    opcode: u8,
    arity: u8,
    evaluate: ScalarEvaluator,
}

enum ScalarEvaluator {
    Values(fn(&[CalcValue]) -> Option<CalcValue>),
    NumericUnary(fn(f64) -> f64),
    Predicate(fn(&CalcValue) -> bool),
}

impl ScalarFunction {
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
            evaluate: ScalarEvaluator::Values(evaluate),
        }
    }

    const fn numeric_unary(name: &'static str, opcode: u8, evaluate: fn(f64) -> f64) -> Self {
        Self {
            name,
            opcode,
            arity: 1,
            evaluate: ScalarEvaluator::NumericUnary(evaluate),
        }
    }

    const fn predicate(name: &'static str, opcode: u8, test: fn(&CalcValue) -> bool) -> Self {
        Self {
            name,
            opcode,
            arity: 1,
            evaluate: ScalarEvaluator::Predicate(test),
        }
    }

    fn apply(&self, operands: impl Iterator<Item = Operand>) -> CalcValue {
        let mut values = [const { CalcValue::Err }; 4];
        for (slot, operand) in values.iter_mut().zip(operands) {
            *slot = match operand {
                Operand::Blank if self.name == "@VALUE" => CalcValue::Text(String::new()),
                operand => operand.value(),
            };
        }
        let values = &values[..usize::from(self.arity)];
        if let ScalarEvaluator::Predicate(test) = self.evaluate {
            return Number(f64::from(test(&values[0])));
        }
        if values.contains(&CalcValue::Err) {
            return CalcValue::Err;
        }
        if values.contains(&CalcValue::Na) {
            return CalcValue::Na;
        }
        match self.evaluate {
            ScalarEvaluator::NumericUnary(op) => match values {
                [Number(n)] => CalcValue::finite(op(*n)),
                _ => CalcValue::Err,
            },
            ScalarEvaluator::Values(evaluate) => evaluate(values).unwrap_or(CalcValue::Err),
            ScalarEvaluator::Predicate(_) => unreachable!(),
        }
    }
}

use CalcValue::{Number, Text};

const SCALAR_FUNCTIONS: &[ScalarFunction] = &[
    ScalarFunction::numeric_unary("@SQRT", 0x23, f64::sqrt),
    ScalarFunction::numeric_unary("@LOG", 0x24, f64::log10),
    ScalarFunction::numeric_unary("@LN", 0x25, f64::ln),
    ScalarFunction::new("@PI", 0x26, 0, |_| Some(Number(std::f64::consts::PI))),
    ScalarFunction::numeric_unary("@SIN", 0x27, f64::sin),
    ScalarFunction::numeric_unary("@COS", 0x28, f64::cos),
    ScalarFunction::numeric_unary("@TAN", 0x29, f64::tan),
    ScalarFunction::numeric_unary("@EXP", 0x2e, f64::exp),
    ScalarFunction::new("@MOD", 0x2f, 2, |args| match args {
        [Number(x), Number(y)] if *y != 0.0 => Some(Number(x % y)),
        _ => None,
    }),
    ScalarFunction::predicate("@ISNA", 0x31, |arg| *arg == CalcValue::Na),
    ScalarFunction::predicate("@ISERR", 0x32, |arg| *arg == CalcValue::Err),
    ScalarFunction::new("@FALSE", 0x33, 0, |_| Some(Number(0.0))),
    ScalarFunction::new("@TRUE", 0x34, 0, |_| Some(Number(1.0))),
    ScalarFunction::new("@RAND", 0x35, 0, |_| Some(Number(random()))),
    ScalarFunction::new("@DATE", 0x36, 3, date),
    ScalarFunction::new("@NOW", 0x37, 0, |_| Some(Number(now()))),
    ScalarFunction::new("@PMT", 0x38, 3, payment),
    ScalarFunction::new("@PV", 0x39, 3, present_value),
    ScalarFunction::new("@FV", 0x3a, 3, future_value),
    ScalarFunction::new("@DAY", 0x3c, 1, |args| date_part(args, |_, _, day| day)),
    ScalarFunction::new("@MONTH", 0x3d, 1, |args| {
        date_part(args, |_, month, _| month)
    }),
    ScalarFunction::new("@YEAR", 0x3e, 1, |args| {
        date_part(args, |year, _, _| year - 1900)
    }),
    ScalarFunction::new("@TIME", 0x40, 3, time),
    ScalarFunction::new("@HOUR", 0x41, 1, |args| time_part(args, |secs| secs / 3600)),
    ScalarFunction::new("@MINUTE", 0x42, 1, |args| {
        time_part(args, |secs| secs / 60 % 60)
    }),
    ScalarFunction::new("@SECOND", 0x43, 1, |args| time_part(args, |secs| secs % 60)),
    ScalarFunction::predicate("@ISNUMBER", 0x44, |arg| !matches!(arg, Text(_))),
    ScalarFunction::predicate("@ISSTRING", 0x45, |arg| matches!(arg, Text(_))),
    ScalarFunction::new("@DATEVALUE", 0x4d, 1, date_value),
    ScalarFunction::new("@SLN", 0x77, 3, straight_line),
    ScalarFunction::new("@SYD", 0x78, 4, sum_of_years),
    ScalarFunction::new("@DDB", 0x79, 4, double_declining),
    ScalarFunction::new("@LENGTH", 0x46, 1, |args| match args {
        [Text(s)] => Some(Number(s.chars().count() as f64)),
        _ => None,
    }),
    ScalarFunction::new("@VALUE", 0x47, 1, |args| match args {
        [Text(s)] => Some(CalcValue::finite(parse_number(s)?)),
        _ => None,
    }),
    ScalarFunction::new("@STRING", 0x48, 2, |args| match args {
        [Number(n), Number(decimals)] => {
            let digits = count(*decimals)?;
            (digits <= usize::from(crate::sheet::MAX_DECIMALS))
                .then(|| Text(format!("{n:.digits$}")))
        }
        _ => None,
    }),
    ScalarFunction::new("@MID", 0x49, 3, |args| match args {
        [Text(s), Number(start), Number(n)] => Some(Text(
            s.chars().skip(count(*start)?).take(count(*n)?).collect(),
        )),
        _ => None,
    }),
    ScalarFunction::new("@FIND", 0x4c, 3, |args| match args {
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
    ScalarFunction::new("@REPEAT", 0x65, 2, |args| match args {
        [Text(s), Number(n)] => {
            let n = count(*n)?;
            (s.len().checked_mul(n)? <= MAX_TEXT_BYTES).then(|| Text(s.repeat(n)))
        }
        _ => None,
    }),
    ScalarFunction::new("@UPPER", 0x66, 1, |args| match args {
        [Text(s)] => Some(CalcValue::text(s.to_uppercase())),
        _ => None,
    }),
    ScalarFunction::new("@LOWER", 0x67, 1, |args| match args {
        [Text(s)] => Some(CalcValue::text(s.to_lowercase())),
        _ => None,
    }),
    ScalarFunction::new("@LEFT", 0x68, 2, |args| match args {
        [Text(s), Number(n)] => Some(Text(s.chars().take(count(*n)?).collect())),
        _ => None,
    }),
    ScalarFunction::new("@RIGHT", 0x69, 2, |args| match args {
        [Text(s), Number(n)] => {
            let start = s.chars().count().saturating_sub(count(*n)?);
            Some(Text(s.chars().skip(start).collect()))
        }
        _ => None,
    }),
    ScalarFunction::new("@PROPER", 0x6b, 1, |args| match args {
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
    ScalarFunction::new("@TRIM", 0x6d, 1, |args| match args {
        [Text(s)] => Some(Text(
            s.split(' ')
                .filter(|word| !word.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
        )),
        _ => None,
    }),
    ScalarFunction::new("@EXACT", 0x71, 2, |args| match args {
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
    Var,
    Std,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RangeFunction {
    VLookup,
    Npv,
    Irr,
    HLookup,
    Index,
    Cols,
    Rows,
}

const RANGE_FUNCTIONS: &[(RangeFunction, &str, u8)] = &[
    (RangeFunction::VLookup, "@VLOOKUP", 0x55),
    (RangeFunction::Npv, "@NPV", 0x56),
    (RangeFunction::Irr, "@IRR", 0x59),
    (RangeFunction::HLookup, "@HLOOKUP", 0x5a),
    (RangeFunction::Index, "@INDEX", 0x62),
    (RangeFunction::Cols, "@COLS", 0x63),
    (RangeFunction::Rows, "@ROWS", 0x64),
];

impl RangeFunction {
    fn named(name: &str) -> Option<Self> {
        RANGE_FUNCTIONS
            .iter()
            .find_map(|&(function, candidate, _)| (candidate == name).then_some(function))
    }

    fn arity(self) -> u8 {
        match self {
            Self::VLookup | Self::HLookup | Self::Index => 3,
            Self::Irr | Self::Npv => 2,
            Self::Cols | Self::Rows => 1,
        }
    }

    fn range_arg(self) -> u8 {
        match self {
            Self::VLookup | Self::HLookup | Self::Irr | Self::Npv => 1,
            Self::Index | Self::Cols | Self::Rows => 0,
        }
    }
}

struct AggregateValues {
    function: Aggregate,
    sum: f64,
    min: f64,
    max: f64,
    count: u32,
    variance: Variance,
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
            variance: Variance::default(),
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
                if matches!(self.function, Aggregate::Var | Aggregate::Std) {
                    self.variance.add(n, self.count);
                }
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
                Aggregate::Var => self.variance.population(self.count),
                Aggregate::Std => self.variance.population(self.count).sqrt(),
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

        if let Some(function) = SCALAR_FUNCTIONS
            .iter()
            .find(|function| function.name == name && function.arity == 0)
        {
            if self.take(Kind::Open) {
                self.expect(Kind::Close)?;
            }
            return Ok(Expr::ScalarFunction(function, Vec::new()));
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
            "@VAR" => self.aggregate(Aggregate::Var)?,
            "@STD" => self.aggregate(Aggregate::Std)?,
            "@CHOOSE" => {
                let mut args = vec![self.expression(0)?];
                self.expect(Kind::Comma)?;
                loop {
                    args.push(self.expression(0)?);
                    if !self.take(Kind::Comma) {
                        break;
                    }
                }
                Expr::Choose(args)
            }
            _ if let Some(function) = RangeFunction::named(&name) => {
                let mut args = Vec::with_capacity(usize::from(function.arity()));
                for index in 0..function.arity() {
                    if index > 0 {
                        self.expect(Kind::Comma)?;
                    }
                    args.push(if index == function.range_arg() {
                        self.argument()?
                    } else {
                        Argument::Scalar(self.expression(0)?)
                    });
                }
                Expr::RangeFunction(function, args)
            }
            _ => {
                let function = SCALAR_FUNCTIONS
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
                Expr::ScalarFunction(function, args)
            }
        };
        self.expect(Kind::Close)?;
        Ok(expr)
    }

    fn aggregate(&mut self, function: Aggregate) -> Result<Expr, ParseError> {
        let mut args = Vec::new();
        loop {
            args.push(self.argument()?);
            if !self.take(Kind::Comma) {
                return Ok(Expr::Aggregate(function, args));
            }
        }
    }

    fn argument(&mut self) -> Result<Argument, ParseError> {
        let expr = self.expression(0)?;
        if !self.take(Kind::Range) {
            return Ok(Argument::Scalar(expr));
        }
        let Expr::Reference(first) = expr.ungrouped() else {
            return Err(ParseError);
        };
        let (kind, span) = self.tokens.next().ok_or(ParseError)?;
        let last = match kind {
            Kind::Reference => Some(self.reference(span)?),
            Kind::InvalidRef => None,
            _ => return Err(ParseError),
        };
        Ok(match (*first, last) {
            (Some(first), Some(last)) => Argument::Cells(first, last),
            _ => Argument::InvalidRange,
        })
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

impl Argument {
    fn as_range(&self, names: &Names) -> Option<SheetRange> {
        match self {
            Self::Cells(first, last) => Some(SheetRange::new(first.address, last.address)),
            Self::Scalar(expr) => match expr.ungrouped() {
                Expr::Reference(Some(reference)) => {
                    Some(SheetRange::new(reference.address, reference.address))
                }
                Expr::Name(name) => names.get(name).copied(),
                _ => None,
            },
            Self::InvalidRange => None,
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
    ScalarFunction(&'static ScalarFunction),
    Aggregate(Box<AggregateTask<'a>>),
    Choose(&'a [Expr]),
    RangeFunction(RangeFunction, SheetRange),
    Lookup(LookupTask),
    CashFlows(Box<CashFlowTask<'a>>),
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

pub(crate) fn calculate_table_row(
    cells: &BTreeMap<Address, Cell>,
    formulas: &BTreeMap<Address, Formula>,
    names: &Names,
    input: (Address, CalcValue),
    headers: &[Address],
) -> Vec<CalcValue> {
    let mut calculator = Calculator::new(cells, formulas, names, HashMap::from([input]));
    headers
        .iter()
        .map(|&header| calculator.run(Task::Visit(header)))
        .collect()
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
                Task::ScalarFunction(function) => {
                    let start = self.values.len() - usize::from(function.arity);
                    function.apply(self.values.drain(start..))
                }
                Task::Aggregate(mut aggregate) => {
                    aggregate.values.add(self.pop_value());
                    self.advance_aggregate(aggregate);
                    continue;
                }
                Task::Choose(options) => match self.pop_value() {
                    Number(index) => {
                        if let Some(expr) = count(index).and_then(|index| options.get(index)) {
                            self.tasks.push(Task::Evaluate(expr));
                            continue;
                        }
                        CalcValue::Err
                    }
                    Text(_) => CalcValue::Err,
                    error => error,
                },
                Task::RangeFunction(function, range) => {
                    let start = self.values.len() - usize::from(function.arity() - 1);
                    self.apply_range(function, range, start);
                    continue;
                }
                Task::Lookup(lookup) => {
                    let value = self.values.pop().unwrap();
                    self.advance_lookup(lookup, value);
                    continue;
                }
                Task::CashFlows(mut flows) => {
                    match self.pop_value() {
                        Number(number) if number != 0.0 => {
                            flows.values.push((flows.period, number))
                        }
                        Number(_) | Text(_) => {}
                        error => {
                            flows.error = match flows.error {
                                Some(CalcValue::Err) => Some(CalcValue::Err),
                                _ => Some(error),
                            }
                        }
                    }
                    self.advance_cash_flows(flows);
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
            Expr::ScalarFunction(function, args) => {
                self.tasks.push(Task::ScalarFunction(function));
                self.tasks.extend(args.iter().rev().map(Task::Evaluate));
            }
            Expr::Choose(args) => {
                self.tasks.push(Task::Choose(&args[1..]));
                self.tasks.push(Task::Evaluate(&args[0]));
            }
            Expr::RangeFunction(function, args) => {
                let range_arg = usize::from(function.range_arg());
                let Some(range) = args[range_arg].as_range(self.names) else {
                    self.values.push(Operand::Value(CalcValue::Err));
                    return;
                };
                self.tasks.push(Task::RangeFunction(*function, range));
                for (index, arg) in args.iter().enumerate().rev() {
                    if index != range_arg {
                        let Argument::Scalar(expr) = arg else {
                            unreachable!()
                        };
                        self.tasks.push(Task::Evaluate(expr));
                    }
                }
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

    fn apply_range(&mut self, function: RangeFunction, range: SheetRange, start: usize) {
        let mut values = [const { CalcValue::Err }; 2];
        for (slot, operand) in values.iter_mut().zip(self.values.drain(start..)) {
            *slot = operand.value();
        }
        let args = &values[..usize::from(function.arity() - 1)];
        let (first, last) = range.endpoints();
        let width = last.col() - first.col() + 1;
        let height = last.row() - first.row() + 1;
        let value = match (function, args) {
            _ if args.contains(&CalcValue::Err) => CalcValue::Err,
            _ if args.contains(&CalcValue::Na) => CalcValue::Na,
            (RangeFunction::Cols, []) => Number(f64::from(width)),
            (RangeFunction::Rows, []) => Number(f64::from(height)),
            (RangeFunction::Index, [Number(col), Number(row)]) => {
                if let Some((col, row)) = offset(*col, width).zip(offset(*row, height)) {
                    self.tasks.push(Task::Visit(
                        Address::new(first.col() + col, first.row() + row).unwrap(),
                    ));
                    return;
                }
                CalcValue::Err
            }
            (RangeFunction::VLookup | RangeFunction::HLookup, [Number(key), Number(index)]) => {
                let vertical = matches!(function, RangeFunction::VLookup);
                let (depth, breadth) = if vertical {
                    (height, width)
                } else {
                    (width, height)
                };
                if let Some(index) = offset(*index, breadth) {
                    self.visit_lookup(LookupTask {
                        first,
                        key: *key,
                        vertical,
                        depth,
                        index,
                        position: 0,
                        best: None,
                    });
                    return;
                }
                CalcValue::Err
            }
            (RangeFunction::Npv | RangeFunction::Irr, [Number(rate)]) if *rate > -1.0 => {
                self.advance_cash_flows(Box::new(CashFlowTask {
                    rate: *rate,
                    irr: matches!(function, RangeFunction::Irr),
                    first,
                    width,
                    range: CellRange::new(self.cells, range, false),
                    values: Vec::new(),
                    error: None,
                    period: 0,
                }));
                return;
            }
            _ => CalcValue::Err,
        };
        self.values.push(Operand::Value(value));
    }

    fn visit_lookup(&mut self, lookup: LookupTask) {
        let address = lookup.address(lookup.position, 0);
        self.tasks.push(Task::Lookup(lookup));
        self.tasks.push(Task::Visit(address));
    }

    fn advance_lookup(&mut self, mut lookup: LookupTask, value: Operand) {
        match value {
            Operand::Value(error @ (CalcValue::Err | CalcValue::Na)) => {
                self.values.push(Operand::Value(error));
                return;
            }
            Operand::Value(Number(n)) if n >= lookup.key => {
                if n == lookup.key {
                    lookup.best = Some(lookup.position);
                }
                self.finish_lookup(&lookup);
                return;
            }
            Operand::Value(Number(_)) => lookup.best = Some(lookup.position),
            _ => {}
        }
        lookup.position += 1;
        if lookup.position < lookup.depth {
            self.visit_lookup(lookup);
        } else {
            self.finish_lookup(&lookup);
        }
    }

    fn finish_lookup(&mut self, lookup: &LookupTask) {
        if let Some(best) = lookup.best {
            self.tasks
                .push(Task::Visit(lookup.address(best, lookup.index)));
        } else {
            self.values.push(Operand::Value(CalcValue::Err));
        }
    }

    fn advance_cash_flows(&mut self, mut flows: Box<CashFlowTask<'a>>) {
        if let Some(address) = flows.range.next() {
            let row = i32::from(address.row() - flows.first.row());
            let col = i32::from(address.col() - flows.first.col());
            flows.period = row * i32::from(flows.width) + col;
            self.tasks.push(Task::CashFlows(flows));
            self.tasks.push(Task::Visit(address));
            return;
        }
        let result = flows.error.unwrap_or_else(|| {
            if flows.irr {
                internal_rate(flows.rate, &flows.values)
            } else {
                net_present_value(flows.rate, &flows.values)
            }
        });
        self.values.push(Operand::Value(result));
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

fn offset(index: f64, length: u16) -> Option<u16> {
    count(index)
        .filter(|&index| index < usize::from(length))
        .map(|index| index as u16)
}

struct LookupTask {
    first: Address,
    key: f64,
    vertical: bool,
    depth: u16,
    index: u16,
    position: u16,
    best: Option<u16>,
}

impl LookupTask {
    fn address(&self, position: u16, offset: u16) -> Address {
        let (col, row) = if self.vertical {
            (offset, position)
        } else {
            (position, offset)
        };
        Address::new(self.first.col() + col, self.first.row() + row).unwrap()
    }
}

struct CashFlowTask<'a> {
    rate: f64,
    irr: bool,
    first: Address,
    width: u16,
    range: CellRange<'a>,
    values: Vec<(i32, f64)>,
    error: Option<CalcValue>,
    period: i32,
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
            self.range = Some(CellRange::new(cells, range, count));
        }
    }
}

struct CellRange<'a> {
    columns: RangeInclusive<u16>,
    cells: btree_map::Range<'a, Address, Cell>,
    include_labels: bool,
}

impl<'a> CellRange<'a> {
    fn new(cells: &'a BTreeMap<Address, Cell>, range: SheetRange, include_labels: bool) -> Self {
        let (first, last) = range.endpoints();
        Self {
            columns: first.col()..=last.col(),
            cells: cells.range(first..=last),
            include_labels,
        }
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet::Sheet;

    fn check(sheet: &Sheet, cases: &[(&str, CalcValue)]) {
        for (source, expected) in cases {
            let actual = sheet
                .evaluate(source)
                .unwrap_or_else(|_| panic!("{source}"));
            match (&actual, expected) {
                (Number(a), Number(b)) => {
                    assert!(
                        (a - b).abs() <= b.abs().max(1.0) * 1e-10,
                        "{source}: {a} != {b}"
                    );
                }
                _ => assert_eq!(&actual, expected, "{source}"),
            }
        }
    }

    fn sheet_with(cells: &[(&str, &str)]) -> Sheet {
        let mut sheet = Sheet::default();
        for &(address, value) in cells {
            sheet
                .enter(Address::parse(address).unwrap(), value)
                .unwrap();
        }
        sheet
    }

    #[test]
    fn stage_4f_math_and_population_statistics() {
        let sheet = sheet_with(&[("A1", "1000000001"), ("A3", "1000000003"), ("A4", "Label")]);
        check(
            &sheet,
            &[
                ("@VAR(A1..A4,1000000002)", Number(2.0 / 3.0)),
                ("@STD(2,4,4,4,5,5,7,9)", Number(2.0)),
                ("@VAR(42)", Number(0.0)),
                ("@STD(A4..A5)", CalcValue::Err),
                ("@VAR(A1..A5,@NA)", CalcValue::Na),
                ("@MOD(-9,4)", Number(-1.0)),
                ("@MOD(9,-4)", Number(1.0)),
                ("@MOD(9,0)", CalcValue::Err),
                ("@SQRT(81)", Number(9.0)),
                ("@SQRT(-1)", CalcValue::Err),
                ("@EXP(@LN(7))", Number(7.0)),
                ("@LOG(1000)", Number(3.0)),
                ("@LN(0)", CalcValue::Err),
                ("@SIN(@PI/2)+@COS(@PI())+@TAN(0)", Number(0.0)),
                ("@ABS(-5)+@INT(-2.7)+@ROUND(1.25,1)", Number(4.3)),
            ],
        );
    }

    #[test]
    fn stage_4f_logical_types_and_zero_based_choose() {
        let sheet = sheet_with(&[("A1", "Label"), ("A2", "@ERR"), ("A3", "@NA")]);
        check(
            &sheet,
            &[
                ("@TRUE+@FALSE()", Number(1.0)),
                ("@ISERR(A2)+@ISNA(A3)", Number(2.0)),
                ("@ISERR(A3)+@ISNA(A2)", Number(0.0)),
                ("@ISNUMBER(A1)+@ISNUMBER(A4)", Number(1.0)),
                ("@ISSTRING(@UPPER(A1))+@ISSTRING(A2)", Number(1.0)),
                ("@CHOOSE(1,@ERR,@LOWER(A1),@NA)", Text("label".to_owned())),
                ("@CHOOSE(0,15,20)", Number(15.0)),
                ("@CHOOSE(2,15,20)", CalcValue::Err),
                ("@CHOOSE(@NA,15)", CalcValue::Na),
            ],
        );
        assert!(Formula::parse("@CHOOSE(0)").is_err());
        assert!(Formula::parse("@PI(1)").is_err());
    }

    #[test]
    fn stage_4f_date_epoch_leap_convention_and_time() {
        check(
            &Sheet::default(),
            &[
                ("@DATE(0,1,1)", Number(1.0)),
                ("@DATE(0,2,28)", Number(59.0)),
                ("@DATE(0,2,29)", Number(60.0)),
                ("@DATE(0,3,1)", Number(61.0)),
                ("@DATE(1,2,29)", CalcValue::Err),
                ("@DATE(199,12,31)", Number(73_050.0)),
                ("@DATE(200,1,1)", CalcValue::Err),
                ("@DATEVALUE(\"29-Feb-00\")", Number(60.0)),
                ("@DATEVALUE(\"2000-02-29\")", Number(36_585.0)),
                ("@DATEVALUE(\"9/11/89\")", Number(32_762.0)),
                ("@DATEVALUE(\"2/30/89\")", CalcValue::Err),
                ("@YEAR(36585.5)", Number(100.0)),
                ("@MONTH(60.9)*100+@DAY(60.9)", Number(229.0)),
                ("@DAY(73051)", CalcValue::Err),
                ("@TIME(12,0,0)", Number(0.5)),
                ("@TIME(24,0,0)", CalcValue::Err),
                ("@HOUR(60+@TIME(13,45,18))", Number(13.0)),
                ("@MINUTE(60+@TIME(13,45,18))", Number(45.0)),
                ("@SECOND(73050+@TIME(13,45,18))", Number(18.0)),
                ("@SECOND(@TIME(23,59,59))", Number(59.0)),
            ],
        );
    }

    #[test]
    fn stage_4f_now_and_rand_return_numbers_in_range() {
        let sheet = Sheet::default();
        let before = now();
        let Number(clock) = sheet.evaluate("@NOW()").unwrap() else {
            panic!("expected a serial date");
        };
        assert!((before..=now()).contains(&clock));
        for _ in 0..16 {
            let Number(sample) = sheet.evaluate("@RAND").unwrap() else {
                panic!("expected a random number");
            };
            assert!((0.0..1.0).contains(&sample));
        }
    }

    #[test]
    fn stage_4f_financial_functions_and_sparse_cash_flows() {
        let sheet = sheet_with(&[
            ("A1", "-100"),
            ("A3", "121"),
            ("B1", "100"),
            ("B2", "60"),
            ("C1", "-100"),
            ("C2", "230"),
            ("C3", "-132"),
            ("D1", "@NA"),
        ]);
        check(
            &sheet,
            &[
                ("@NPV(0.1,B1..B2)", Number(100.0 / 1.1 + 60.0 / 1.21)),
                ("@NPV(.1,A1..A3)", Number(0.0)),
                ("@NPV(-1,A1..A3)", CalcValue::Err),
                ("@NPV(.1,D1)", CalcValue::Na),
                ("@IRR(.2,A1..A3)", Number(0.1)),
                ("@IRR(.08,C1..C3)", Number(0.1)),
                ("@IRR(.23,C1..C3)", Number(0.2)),
                ("@IRR(.1,B1..B2)", CalcValue::Err),
                (
                    "@PMT(8000,.14/12,36)",
                    Number(8000.0 * (0.14 / 12.0) / (1.0 - (1.0_f64 + 0.14 / 12.0).powi(-36))),
                ),
                ("@PMT(1000,0,4)", Number(250.0)),
                ("@PV(100,0,4)", Number(400.0)),
                ("@PV(@PMT(5000,.05,5),.05,5)", Number(5000.0)),
                ("@FV(100,.1,2)", Number(210.0)),
                ("@FV(100,0,0)", Number(0.0)),
                ("@SLN(1000,100,5)", Number(180.0)),
                ("@SLN(1000,100,0)", CalcValue::Err),
                ("@SYD(1000,100,5,1)", Number(300.0)),
                ("@DDB(10000,1200,8,5)", Number(791.015625)),
                ("@DDB(1000,800,5,1)", Number(200.0)),
                ("@DDB(1000,800,5,2)", Number(0.0)),
            ],
        );
    }

    #[test]
    fn stage_4f_reference_functions_resolve_ranges_and_only_visit_selected_cells() {
        let mut sheet = sheet_with(&[
            ("A1", "10"),
            ("A2", "20"),
            ("A3", "30"),
            ("B1", "50"),
            ("B2", "North"),
            ("B3", "@NA"),
            ("C1", "70"),
            ("C2", "+A2*3"),
        ]);
        sheet
            .define_name("TABLE", SheetRange::parse("A1..C3").unwrap())
            .unwrap();
        check(
            &sheet,
            &[
                ("@VLOOKUP(25,TABLE,1)", Text("North".to_owned())),
                ("@VLOOKUP(30,A1..C3,1)", CalcValue::Na),
                ("@VLOOKUP(9,TABLE,1)", CalcValue::Err),
                ("@VLOOKUP(40,TABLE,0)", Number(30.0)),
                ("@HLOOKUP(75,TABLE,1)", Number(60.0)),
                ("@HLOOKUP(50,TABLE,1)", Text("North".to_owned())),
                ("@INDEX(TABLE,2,1)", Number(60.0)),
                ("@INDEX(A1..C3,3,0)", CalcValue::Err),
                ("@INDEX(A1,0,0)", Number(10.0)),
                ("@COLS(C3..A1)+@ROWS(TABLE)", Number(6.0)),
                ("@ROWS(A1..IV8192)", Number(8192.0)),
                ("@COLS(D1)", Number(1.0)),
            ],
        );
        sheet
            .enter(Address::parse("C3").unwrap(), "@INDEX(TABLE,1,1)")
            .unwrap();
        assert!(!sheet.is_circular());
        sheet
            .enter(Address::parse("C3").unwrap(), "@INDEX(TABLE,2,2)")
            .unwrap();
        assert!(sheet.is_circular());
    }
}
