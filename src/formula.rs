//! Parser and evaluator for interactive Lotus formulas.

use std::collections::{BTreeMap, HashMap, HashSet, btree_map};
use std::fmt;
use std::ops::{Range, RangeInclusive};

use crate::sheet::{Address, Cell, CellContent};

#[path = "wk1_rpn.rs"]
mod wk1_rpn;

const MAX_TOKENS: usize = 256;
const MAX_SOURCE_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CalcValue {
    Number(f64),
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
            error => error,
        }
    }

    fn binary(self, other: Self, op: fn(f64, f64) -> f64) -> Self {
        match (self, other) {
            (Self::Err, _) | (_, Self::Err) => Self::Err,
            (Self::Na, _) | (_, Self::Na) => Self::Na,
            (Self::Number(a), Self::Number(b)) => Self::finite(op(a, b)),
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
}

impl Formula {
    pub(crate) fn parse(source: &str) -> Result<Self, ParseError> {
        let tokens = tokenize(source)?;
        let mut parser = Parser {
            source,
            tokens: tokens.into_iter().peekable(),
            references: Vec::new(),
        };
        let root = parser.expression(0)?;
        if parser.peek().is_some() {
            return Err(ParseError);
        }
        Ok(Self {
            root,
            references: parser.references,
        })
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
    Text(String),
    Reference(Option<Reference>),
    Group(Box<Expr>),
    Unary(Unary, Box<Expr>),
    Binary(Binary, Box<Expr>, Box<Expr>),
    If(Box<Expr>, Box<Expr>, Box<Expr>),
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
        value.unary(match self {
            Self::Plus => |n| n,
            Self::Minus => |n| -n,
            Self::Abs => f64::abs,
            Self::Int => f64::trunc,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Binary {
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
            Self::Equal
            | Self::NotEqual
            | Self::Less
            | Self::LessEqual
            | Self::Greater
            | Self::GreaterEqual => 1,
            Self::Add | Self::Sub => 2,
            Self::Mul | Self::Div => 3,
            Self::Pow => 5,
            Self::Round => unreachable!(),
        }
    }

    fn apply(self, a: CalcValue, b: CalcValue) -> CalcValue {
        a.binary(
            b,
            match self {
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
            b'A'..=b'Z' | b'a'..=b'z' | b'$' => {
                while bytes
                    .get(offset)
                    .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'$')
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
            Kind::Text => Expr::Text(
                self.source[span][1..]
                    .strip_suffix('"')
                    .unwrap()
                    .replace("\"\"", "\""),
            ),
            Kind::Reference => Expr::Reference(Some(self.reference(span)?)),
            Kind::InvalidRef => Expr::Reference(None),
            Kind::Operator(Binary::Add) => Expr::Unary(Unary::Plus, Box::new(self.expression(4)?)),
            Kind::Operator(Binary::Sub) => Expr::Unary(Unary::Minus, Box::new(self.expression(4)?)),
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
            _ => return Err(ParseError),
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
    Aggregate(Box<AggregateTask<'a>>),
}

pub(crate) fn recalculate(
    cells: &BTreeMap<Address, Cell>,
    formulas: &BTreeMap<Address, Formula>,
) -> (HashMap<Address, CalcValue>, bool) {
    let mut calculator = Calculator {
        cells,
        formulas,
        cached: HashMap::with_capacity(formulas.len()),
        active: HashSet::new(),
        circular: false,
        tasks: Vec::new(),
        values: Vec::new(),
    };
    for &address in formulas.keys() {
        if !calculator.cached.contains_key(&address) {
            calculator.calculate(address);
        }
    }
    (calculator.cached, calculator.circular)
}

struct Calculator<'a> {
    cells: &'a BTreeMap<Address, Cell>,
    formulas: &'a BTreeMap<Address, Formula>,
    cached: HashMap<Address, CalcValue>,
    active: HashSet<Address>,
    circular: bool,
    tasks: Vec<Task<'a>>,
    values: Vec<CalcValue>,
}

impl<'a> Calculator<'a> {
    fn calculate(&mut self, address: Address) {
        self.tasks.push(Task::Visit(address));
        while let Some(task) = self.tasks.pop() {
            let value = match task {
                Task::Visit(address) => {
                    self.visit(address);
                    continue;
                }
                Task::Cache(address) => {
                    self.cached.insert(address, *self.values.last().unwrap());
                    self.active.remove(&address);
                    continue;
                }
                Task::Evaluate(expr) => {
                    self.evaluate(expr);
                    continue;
                }
                Task::Unary(op) => op.apply(self.values.pop().unwrap()),
                Task::Binary(op) => {
                    let right = self.values.pop().unwrap();
                    op.apply(self.values.pop().unwrap(), right)
                }
                Task::If(yes, no) => match self.values.pop().unwrap() {
                    CalcValue::Number(value) => {
                        self.tasks
                            .push(Task::Evaluate(if value != 0.0 { yes } else { no }));
                        continue;
                    }
                    error => error,
                },
                Task::Aggregate(mut aggregate) => {
                    aggregate.values.add(self.values.pop().unwrap());
                    self.advance_aggregate(aggregate);
                    continue;
                }
            };
            self.values.push(value);
        }
        self.values.clear();
    }

    fn visit(&mut self, address: Address) {
        let value = if let Some(value) = self.cached.get(&address) {
            *value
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
                Some(CellContent::Formula { cached, .. }) => *cached,
                _ => CalcValue::Number(0.0),
            }
        };
        self.values.push(value);
    }

    fn evaluate(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Value(value) => self.values.push(*value),
            Expr::Reference(Some(reference)) => self.tasks.push(Task::Visit(reference.address)),
            Expr::Reference(None) | Expr::Text(_) => self.values.push(CalcValue::Err),
            Expr::Group(expr) => self.tasks.push(Task::Evaluate(expr)),
            Expr::Unary(op, expr) => {
                self.tasks.push(Task::Unary(*op));
                self.tasks.push(Task::Evaluate(expr));
            }
            Expr::Binary(op, lhs, rhs) => {
                if let Some(value) = self.compare_text(*op, lhs, rhs) {
                    self.values.push(value);
                    return;
                }
                self.tasks.push(Task::Binary(*op));
                self.tasks.push(Task::Evaluate(rhs));
                self.tasks.push(Task::Evaluate(lhs));
            }
            Expr::If(condition, yes, no) => {
                self.tasks.push(Task::If(yes, no));
                self.tasks.push(Task::Evaluate(condition));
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

    fn compare_text(&self, op: Binary, lhs: &Expr, rhs: &Expr) -> Option<CalcValue> {
        let a = self.text_operand(lhs);
        let b = self.text_operand(rhs);
        let (a, b) = match (a, b) {
            (None, None) => return None,
            (Some(a), Some(b)) => (a, b),
            _ => return None,
        };
        let value = match op {
            Binary::Equal => a == b,
            Binary::NotEqual => a != b,
            Binary::Less => a < b,
            Binary::LessEqual => a <= b,
            Binary::Greater => a > b,
            Binary::GreaterEqual => a >= b,
            _ => return None,
        };
        Some(CalcValue::Number(f64::from(value)))
    }

    fn text_operand<'b>(&'b self, expr: &'b Expr) -> Option<&'b str> {
        match expr.ungrouped() {
            Expr::Text(text) => Some(text),
            Expr::Reference(Some(reference)) => {
                match self.cells.get(&reference.address)?.content.as_ref()? {
                    CellContent::Label { text, .. } => Some(text),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    // One continuation per aggregate keeps evaluation bounded even for overlapping ranges.
    fn advance_aggregate(&mut self, mut aggregate: Box<AggregateTask<'a>>) {
        let Some(task) = aggregate.next(self.cells) else {
            self.values.push(aggregate.values.result());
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
    fn next(&mut self, cells: &'a BTreeMap<Address, Cell>) -> Option<Task<'a>> {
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
            match self.args.next()? {
                Argument::Scalar(expr)
                    if matches!(self.values.function, Aggregate::Count)
                        && matches!(expr.ungrouped(), Expr::Reference(Some(_)) | Expr::Text(_)) =>
                {
                    // A single address is an argument even when its cell is blank.
                    self.values.count += 1;
                }
                Argument::Scalar(expr) => return Some(Task::Evaluate(expr)),
                Argument::InvalidRange => self.values.add(CalcValue::Err),
                Argument::Cells(first, last) => {
                    let (first, last) = (first.address, last.address);
                    let left = first.col().min(last.col());
                    let right = first.col().max(last.col());
                    let start = Address::new(left, first.row().min(last.row())).unwrap();
                    let end = Address::new(right, first.row().max(last.row())).unwrap();
                    self.range = Some(CellRange {
                        columns: left..=right,
                        cells: cells.range(start..=end),
                        include_labels: matches!(self.values.function, Aggregate::Count),
                    });
                }
            }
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
