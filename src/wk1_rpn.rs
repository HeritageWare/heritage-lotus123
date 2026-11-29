//! Formula bytecode for the WK1 0x0406 profile.

use std::collections::HashMap;

use heritage_dos_console::{CodePage, decode_byte};

use super::{
    Aggregate, Argument, Binary, CalcValue, Expr, Formula, MAX_SOURCE_BYTES, MAX_TOKENS,
    ParseError, RANGE_FUNCTIONS, Reference, SCALAR_FUNCTIONS, SIGN_PRECEDENCE, Unary,
};
use crate::sheet::{Address, COLUMNS, CellRange, Names, ROWS};
use crate::wk1::{encode_text, small_integer};

const NUMBER: u8 = 0x00;
const CELL: u8 = 0x01;
const RANGE: u8 = 0x02;
const END: u8 = 0x03;
const GROUP: u8 = 0x04;
const INTEGER: u8 = 0x05;
const STRING: u8 = 0x06;
const NEGATIVE: u8 = 0x08;
const CONCAT: u8 = 0x16;
const POSITIVE: u8 = 0x17;
const NA: u8 = 0x1f;
const ERR: u8 = 0x20;
const ABS: u8 = 0x21;
const INT: u8 = 0x22;
const IF: u8 = 0x3b;
const ROUND: u8 = 0x3f;
const CHOOSE: u8 = 0x30;
const AGGREGATES: &[(Aggregate, &str, u8)] = &[
    (Aggregate::Sum, "@SUM", 0x50),
    (Aggregate::Avg, "@AVG", 0x51),
    (Aggregate::Count, "@COUNT", 0x52),
    (Aggregate::Min, "@MIN", 0x53),
    (Aggregate::Max, "@MAX", 0x54),
    (Aggregate::Var, "@VAR", 0x57),
    (Aggregate::Std, "@STD", 0x58),
];

const OPERATORS: [(Binary, &str); 11] = [
    (Binary::Add, "+"),
    (Binary::Sub, "-"),
    (Binary::Mul, "*"),
    (Binary::Div, "/"),
    (Binary::Pow, "^"),
    (Binary::Equal, "="),
    (Binary::NotEqual, "<>"),
    (Binary::LessEqual, "<="),
    (Binary::GreaterEqual, ">="),
    (Binary::Less, "<"),
    (Binary::Greater, ">"),
];
const FIRST_OPERATOR: u8 = 0x09;

#[derive(Default)]
pub(crate) struct NamedReferences<'a>(HashMap<CellRange, Option<&'a str>>);

impl<'a> NamedReferences<'a> {
    pub(crate) fn new(names: &'a Names) -> Self {
        let mut references = HashMap::with_capacity(names.len());
        for (name, &range) in names {
            if !name.starts_with('\\') {
                references
                    .entry(range)
                    .and_modify(|name| *name = None)
                    .or_insert(Some(name.as_str()));
            }
        }
        Self(references)
    }

    fn lookup(&self, first: Reference, last: Reference) -> Option<&str> {
        if first.fixed_col && first.fixed_row && last.fixed_col && last.fixed_row {
            self.0
                .get(&CellRange::new(first.address, last.address))
                .copied()
                .flatten()
        } else {
            None
        }
    }
}

impl Formula {
    pub(crate) fn from_wk1(
        tokens: &[u8],
        origin: Address,
        names: &NamedReferences<'_>,
    ) -> Result<(String, Self), ParseError> {
        let source = Decoder {
            tokens,
            origin,
            names,
            stack: Vec::new(),
        }
        .decode()?;
        let formula = Self::parse(&source)?;
        Ok((source, formula))
    }

    pub(crate) fn to_wk1(&self, origin: Address, names: &Names) -> Result<Vec<u8>, ParseError> {
        let mut tokens = Vec::new();
        emit(&self.root, origin, names, &mut tokens)?;
        tokens.push(END);
        Ok(tokens)
    }
}

struct Infix {
    text: String,
    precedence: u8,
}

impl Infix {
    fn atom(text: String) -> Self {
        Self {
            text,
            precedence: u8::MAX,
        }
    }

    fn number(number: f64) -> Result<Self, ParseError> {
        if !number.is_finite() {
            return Err(ParseError);
        }
        let mut text = number.to_string();
        if text.len() > 24 {
            text = format!("{number:e}");
        }
        Ok(Self {
            text,
            precedence: if number.is_sign_negative() {
                SIGN_PRECEDENCE
            } else {
                u8::MAX
            },
        })
    }

    fn operand(self, min_precedence: u8) -> String {
        if self.precedence < min_precedence {
            format!("({})", self.text)
        } else {
            self.text
        }
    }
}

struct Decoder<'a> {
    tokens: &'a [u8],
    origin: Address,
    names: &'a NamedReferences<'a>,
    stack: Vec<Infix>,
}

impl Decoder<'_> {
    fn decode(mut self) -> Result<String, ParseError> {
        for _ in 0..=MAX_TOKENS {
            let [opcode] = self.read()?;
            let value = match opcode {
                END if self.tokens.is_empty() && self.stack.len() == 1 => {
                    return Ok(self.pop()?.text);
                }
                NUMBER => Infix::number(f64::from_le_bytes(self.read()?))?,
                INTEGER => Infix::number(f64::from(i16::from_le_bytes(self.read()?)))?,
                STRING => Infix::atom(self.string()?),
                CELL => {
                    let reference = self.reference()?;
                    Infix::atom(
                        self.names
                            .lookup(reference, reference)
                            .map_or_else(|| reference.shifted(0, 0), str::to_owned),
                    )
                }
                RANGE => {
                    let first = self.reference()?;
                    let last = self.reference()?;
                    let name = (first.address != last.address)
                        .then(|| self.names.lookup(first, last))
                        .flatten();
                    Infix::atom(name.map_or_else(
                        || format!("{}..{}", first.shifted(0, 0), last.shifted(0, 0)),
                        str::to_owned,
                    ))
                }
                GROUP => Infix::atom(format!("({})", self.pop()?.text)),
                NEGATIVE | POSITIVE => {
                    let sign = if opcode == NEGATIVE { '-' } else { '+' };
                    Infix {
                        text: format!("{sign}{}", self.pop()?.operand(SIGN_PRECEDENCE)),
                        precedence: SIGN_PRECEDENCE,
                    }
                }
                FIRST_OPERATOR..=0x13 | CONCAT => {
                    let (op, symbol) = if opcode == CONCAT {
                        (Binary::Concat, "&")
                    } else {
                        OPERATORS[usize::from(opcode - FIRST_OPERATOR)]
                    };
                    let precedence = op.precedence();
                    let right = self
                        .pop()?
                        .operand(precedence + u8::from(op != Binary::Pow));
                    let left = self
                        .pop()?
                        .operand(precedence + u8::from(op == Binary::Pow));
                    Infix {
                        text: format!("{left}{symbol}{right}"),
                        precedence,
                    }
                }
                NA => Infix::atom("@NA".to_owned()),
                ERR => Infix::atom("@ERR".to_owned()),
                ABS => self.function("@ABS", 1)?,
                INT => self.function("@INT", 1)?,
                IF => self.function("@IF", 3)?,
                ROUND => self.function("@ROUND", 2)?,
                CHOOSE => {
                    let [count] = self.read()?;
                    self.function("@CHOOSE", count)?
                }
                0x50..=0x54 | 0x57 | 0x58 => {
                    let [count] = self.read()?;
                    let (_, name, _) = AGGREGATES
                        .iter()
                        .find(|&&(_, _, code)| code == opcode)
                        .ok_or(ParseError)?;
                    self.function(name, count)?
                }
                _ if let Some(&(function, name, _)) =
                    RANGE_FUNCTIONS.iter().find(|&&(_, _, code)| code == opcode) =>
                {
                    self.function(name, function.arity())?
                }
                _ => {
                    let function = SCALAR_FUNCTIONS
                        .iter()
                        .find(|function| function.opcode == opcode)
                        .ok_or(ParseError)?;
                    self.function(function.name, function.arity)?
                }
            };
            if value.text.len() > MAX_SOURCE_BYTES {
                return Err(ParseError);
            }
            self.stack.push(value);
        }
        Err(ParseError)
    }

    fn read<const N: usize>(&mut self) -> Result<[u8; N], ParseError> {
        let (bytes, rest) = self.tokens.split_first_chunk().ok_or(ParseError)?;
        self.tokens = rest;
        Ok(*bytes)
    }

    fn pop(&mut self) -> Result<Infix, ParseError> {
        self.stack.pop().ok_or(ParseError)
    }

    fn reference(&mut self) -> Result<Reference, ParseError> {
        let col = u16::from_le_bytes(self.read()?);
        let row = u16::from_le_bytes(self.read()?);
        let (col, fixed_col) = coordinate(col, self.origin.col(), COLUMNS).ok_or(ParseError)?;
        let (row, fixed_row) = coordinate(row, self.origin.row(), ROWS).ok_or(ParseError)?;
        let address = Address::new(col, row).ok_or(ParseError)?;
        Ok(Reference {
            address,
            fixed_col,
            fixed_row,
        })
    }

    fn string(&mut self) -> Result<String, ParseError> {
        let end = self
            .tokens
            .iter()
            .position(|&byte| byte == 0)
            .ok_or(ParseError)?;
        if end > MAX_SOURCE_BYTES {
            return Err(ParseError);
        }
        let bytes = &self.tokens[..end];
        self.tokens = &self.tokens[end + 1..];
        let text: String = bytes
            .iter()
            .map(|&byte| decode_byte(CodePage::Cp437, byte))
            .collect();
        Ok(format!("\"{}\"", text.replace('"', "\"\"")))
    }

    fn function(&mut self, name: &str, count: u8) -> Result<Infix, ParseError> {
        if count == 0 {
            return Ok(Infix::atom(name.to_owned()));
        }
        let start = self
            .stack
            .len()
            .checked_sub(usize::from(count))
            .ok_or(ParseError)?;
        let mut text = name.to_owned();
        text.push('(');
        for (index, arg) in self.stack.drain(start..).enumerate() {
            if index > 0 {
                text.push(',');
            }
            text.push_str(&arg.text);
        }
        text.push(')');
        Ok(Infix::atom(text))
    }
}

fn coordinate(word: u16, origin: u16, size: u16) -> Option<(u16, bool)> {
    if word & 0x8000 == 0 {
        return Some((word, true));
    }
    fn resolve(word: u16, origin: u16, modulus: u16, size: u16) -> Option<u16> {
        let bits = word & (modulus - 1);
        let signed = i32::from(bits) - i32::from(if bits < modulus / 2 { 0 } else { modulus });
        let target = u16::try_from(i32::from(origin) + signed).ok()?;
        (target < size).then_some(target)
    }
    // Some WK1 writers use only the coordinate's grid bits for negative offsets.
    let target =
        resolve(word, origin, 0x4000, size).or_else(|| resolve(word, origin, size, size))?;
    Some((target, false))
}

fn emit(expr: &Expr, origin: Address, names: &Names, out: &mut Vec<u8>) -> Result<(), ParseError> {
    match expr {
        Expr::Value(CalcValue::Number(n)) => {
            if let Some(value) = small_integer(*n) {
                out.push(INTEGER);
                out.extend(value.to_le_bytes());
            } else {
                out.push(NUMBER);
                out.extend(n.to_le_bytes());
            }
        }
        Expr::Value(CalcValue::Text(text)) => {
            out.push(STRING);
            out.extend(encode_text(text)?);
            out.push(0);
        }
        Expr::Value(CalcValue::Err) | Expr::Reference(None) => out.push(ERR),
        Expr::Value(CalcValue::Na) => out.push(NA),
        Expr::Reference(Some(reference)) => {
            out.push(CELL);
            emit_reference(*reference, origin, out);
        }
        Expr::Name(name) => emit_name(name, origin, names, out, false),
        Expr::Group(expr) => {
            emit(expr, origin, names, out)?;
            out.push(GROUP);
        }
        Expr::Unary(op, expr) => {
            emit(expr, origin, names, out)?;
            out.push(match op {
                Unary::Minus => NEGATIVE,
                Unary::Plus => POSITIVE,
                Unary::Abs => ABS,
                Unary::Int => INT,
            });
        }
        Expr::Binary(op, left, right) => {
            emit(left, origin, names, out)?;
            emit(right, origin, names, out)?;
            let opcode = match op {
                Binary::Concat => CONCAT,
                Binary::Round => ROUND,
                _ => {
                    FIRST_OPERATOR
                        + OPERATORS
                            .iter()
                            .position(|(candidate, _)| candidate == op)
                            .unwrap() as u8
                }
            };
            out.push(opcode);
        }
        Expr::If(condition, yes, no) => {
            emit(condition, origin, names, out)?;
            emit(yes, origin, names, out)?;
            emit(no, origin, names, out)?;
            out.push(IF);
        }
        Expr::ScalarFunction(function, args) => {
            for arg in args {
                emit(arg, origin, names, out)?;
            }
            out.push(function.opcode);
        }
        Expr::Choose(args) => {
            for arg in args {
                emit(arg, origin, names, out)?;
            }
            out.extend([CHOOSE, u8::try_from(args.len()).map_err(|_| ParseError)?]);
        }
        Expr::RangeFunction(function, args) => {
            for (index, arg) in args.iter().enumerate() {
                if index == usize::from(function.range_arg()) {
                    emit_argument(arg, origin, names, out)?;
                } else {
                    let Argument::Scalar(expr) = arg else {
                        unreachable!()
                    };
                    emit(expr, origin, names, out)?;
                }
            }
            let (_, _, opcode) = RANGE_FUNCTIONS
                .iter()
                .find(|(candidate, _, _)| candidate == function)
                .unwrap();
            out.push(*opcode);
        }
        Expr::Aggregate(function, args) => {
            for arg in args {
                emit_argument(arg, origin, names, out)?;
            }
            let (_, _, opcode) = AGGREGATES
                .iter()
                .find(|(candidate, _, _)| candidate == function)
                .unwrap();
            out.extend([*opcode, u8::try_from(args.len()).map_err(|_| ParseError)?]);
        }
    }
    Ok(())
}

fn emit_argument(
    arg: &Argument,
    origin: Address,
    names: &Names,
    out: &mut Vec<u8>,
) -> Result<(), ParseError> {
    match arg {
        Argument::Scalar(expr) => match expr.ungrouped() {
            Expr::Name(name) => emit_name(name, origin, names, out, true),
            _ => emit(expr, origin, names, out)?,
        },
        Argument::Cells(first, last) => {
            out.push(RANGE);
            emit_reference(*first, origin, out);
            emit_reference(*last, origin, out);
        }
        Argument::InvalidRange => out.push(ERR),
    }
    Ok(())
}

fn emit_name(name: &str, origin: Address, names: &Names, out: &mut Vec<u8>, aggregate: bool) {
    let Some((first, last)) = names.get(name).map(|range| range.endpoints()) else {
        out.push(ERR);
        return;
    };
    let absolute = |address| Reference {
        address,
        fixed_col: true,
        fixed_row: true,
    };
    if first == last {
        out.push(CELL);
        emit_reference(absolute(first), origin, out);
    } else if aggregate {
        out.push(RANGE);
        emit_reference(absolute(first), origin, out);
        emit_reference(absolute(last), origin, out);
    } else {
        out.push(ERR);
    }
}

fn emit_reference(reference: Reference, origin: Address, out: &mut Vec<u8>) {
    fn word(target: u16, origin: u16, fixed: bool) -> u16 {
        if fixed {
            target
        } else {
            0x8000 | (target.wrapping_sub(origin) & 0x3fff)
        }
    }
    out.extend(word(reference.address.col(), origin.col(), reference.fixed_col).to_le_bytes());
    out.extend(word(reference.address.row(), origin.row(), reference.fixed_row).to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet::{CellContent, Sheet};

    fn origin() -> Address {
        Address::parse("B2").unwrap()
    }

    #[test]
    fn wk1_rpn_decodes_signed_constants_and_mixed_references() {
        let (text, _) =
            Formula::from_wk1(&[5, 0, 0x80, 3], origin(), &NamedReferences::default()).unwrap();
        assert_eq!(text, "-32768");
        let (text, _) = Formula::from_wk1(
            &[1, 0, 0, 0xff, 0xbf, 3],
            origin(),
            &NamedReferences::default(),
        )
        .unwrap();
        assert_eq!(text, "$A1");
        let (text, _) = Formula::from_wk1(
            &[1, 1, 0x80, 0, 0, 3],
            origin(),
            &NamedReferences::default(),
        )
        .unwrap();
        assert_eq!(text, "C$1");
        let tokens = Formula::parse("+IV8192+$A$1")
            .unwrap()
            .to_wk1(origin(), &Names::new())
            .unwrap();
        let (text, _) = Formula::from_wk1(&tokens, origin(), &NamedReferences::default()).unwrap();
        assert_eq!(text, "+IV8192+$A$1");
    }

    #[test]
    fn wk1_rpn_uses_standard_operator_opcodes_and_restores_grouping() {
        for (source, opcode) in [
            ("2+3", 0x09),
            ("2-3", 0x0a),
            ("2*3", 0x0b),
            ("2/3", 0x0c),
            ("2^3", 0x0d),
            ("2=3", 0x0e),
            ("2<>3", 0x0f),
            ("2<=3", 0x10),
            ("2>=3", 0x11),
            ("2<3", 0x12),
            ("2>3", 0x13),
        ] {
            let bytes = [5, 2, 0, 5, 3, 0, opcode, 3];
            let (text, formula) =
                Formula::from_wk1(&bytes, origin(), &NamedReferences::default()).unwrap();
            assert_eq!(text, source);
            assert_eq!(formula.to_wk1(origin(), &Names::new()).unwrap(), bytes);
        }
        let (text, _) = Formula::from_wk1(
            &[5, 2, 0, 5, 3, 0, 5, 4, 0, 0x0a, 0x0a, 0x17, 3],
            origin(),
            &NamedReferences::default(),
        )
        .unwrap();
        assert_eq!(text, "+(2-(3-4))");
        let (text, _) =
            Formula::from_wk1(&[5, 2, 0, 4, 8, 3], origin(), &NamedReferences::default()).unwrap();
        assert_eq!(text, "-(2)");
    }

    #[test]
    fn wk1_rpn_round_trips_functions_and_cp437_string_literals() {
        for (source, opcode, count) in [
            ("@NA", 0x1f, None),
            ("@ERR", 0x20, None),
            ("@ABS(-A1)", 0x21, None),
            ("@INT(1.25)", 0x22, None),
            ("@IF(A1=\"D\"\"é\",1,2)", 0x3b, None),
            ("@ROUND(A1,2)", 0x3f, None),
            ("@SUM(A1..A3,2)", 0x50, Some(2)),
            ("@AVG(A1..A3)", 0x51, Some(1)),
            ("@COUNT(A1..A3)", 0x52, Some(1)),
            ("@MIN(A1..A3)", 0x53, Some(1)),
            ("@MAX(A1..A3)", 0x54, Some(1)),
        ] {
            let formula = Formula::parse(source).unwrap();
            let tokens = formula.to_wk1(origin(), &Names::new()).unwrap();
            if let Some(count) = count {
                assert!(tokens.ends_with(&[opcode, count, 3]));
            } else {
                assert!(tokens.ends_with(&[opcode, 3]));
            }
            let (decoded, _) =
                Formula::from_wk1(&tokens, origin(), &NamedReferences::default()).unwrap();
            assert_eq!(decoded, source);
        }

        let a1 = Address::parse("A1").unwrap();
        let mut sheet = Sheet::default();
        sheet.enter(a1, "'D\"é").unwrap();
        sheet
            .enter_formula(origin(), "@IF(A1=\"D\"\"é\",1,2)")
            .unwrap();
        let result = |sheet: &Sheet| match &sheet.cell(origin()).unwrap().content {
            Some(CellContent::Formula { cached, .. }) => cached.clone(),
            _ => panic!("expected a formula"),
        };
        assert_eq!(result(&sheet), CalcValue::Number(1.0));
        sheet.enter(a1, "'different label").unwrap();
        assert_eq!(result(&sheet), CalcValue::Number(2.0));
    }

    #[test]
    fn wk1_rpn_rejects_incomplete_or_unsupported_token_streams() {
        for tokens in [
            &[][..],
            &[3],
            &[5, 1],
            &[6, b'A'],
            &[1, 0, 0, 0],
            &[0x09, 3],
            &[5, 1, 0, 5, 2, 0, 3],
            &[0x50, 2, 3],
            &[0xff, 3],
            &[0x1f, 3, 0],
        ] {
            assert!(
                Formula::from_wk1(tokens, origin(), &NamedReferences::default()).is_err(),
                "{tokens:?}"
            );
        }
    }

    #[test]
    fn wk1_rpn_stage_4f_function_opcodes_and_arities() {
        for (source, suffix) in [
            ("@SQRT(A1)", &[0x23, END][..]),
            ("@LOG(A1)", &[0x24, END]),
            ("@LN(A1)", &[0x25, END]),
            ("@PI", &[0x26, END]),
            ("@SIN(A1)", &[0x27, END]),
            ("@COS(A1)", &[0x28, END]),
            ("@TAN(A1)", &[0x29, END]),
            ("@EXP(A1)", &[0x2e, END]),
            ("@MOD(A1,7)", &[0x2f, END]),
            ("@CHOOSE(A1,1,2)", &[0x30, 3, END]),
            ("@ISNA(A1)", &[0x31, END]),
            ("@ISERR(A1)", &[0x32, END]),
            ("@FALSE", &[0x33, END]),
            ("@TRUE", &[0x34, END]),
            ("@RAND", &[0x35, END]),
            ("@DATE(0,2,29)", &[0x36, END]),
            ("@NOW", &[0x37, END]),
            ("@PMT(A1,B1,C1)", &[0x38, END]),
            ("@PV(A1,B1,C1)", &[0x39, END]),
            ("@FV(A1,B1,C1)", &[0x3a, END]),
            ("@DAY(A1)", &[0x3c, END]),
            ("@MONTH(A1)", &[0x3d, END]),
            ("@YEAR(A1)", &[0x3e, END]),
            ("@TIME(A1,B1,C1)", &[0x40, END]),
            ("@HOUR(A1)", &[0x41, END]),
            ("@MINUTE(A1)", &[0x42, END]),
            ("@SECOND(A1)", &[0x43, END]),
            ("@ISNUMBER(A1)", &[0x44, END]),
            ("@ISSTRING(A1)", &[0x45, END]),
            ("@DATEVALUE(A1)", &[0x4d, END]),
            ("@VLOOKUP(12,A1..B3,1)", &[0x55, END]),
            ("@NPV(B1,A1..A3)", &[0x56, END]),
            ("@VAR(A1..A3,2)", &[0x57, 2, END]),
            ("@STD(A1..A3)", &[0x58, 1, END]),
            ("@IRR(B1,A1..A3)", &[0x59, END]),
            ("@HLOOKUP(A1,B3..C4,1)", &[0x5a, END]),
            ("@INDEX(A1..B3,1,2)", &[0x62, END]),
            ("@COLS(A1..B3)", &[0x63, END]),
            ("@ROWS(A1..B3)", &[0x64, END]),
            ("@SLN(A1,B1,C1)", &[0x77, END]),
            ("@SYD(A1,B1,C1,D1)", &[0x78, END]),
            ("@DDB(A1,B1,C1,D1)", &[0x79, END]),
        ] {
            let tokens = Formula::parse(source)
                .unwrap()
                .to_wk1(origin(), &Names::new())
                .unwrap();
            assert!(tokens.ends_with(suffix), "{source}");
            let (decoded, _) =
                Formula::from_wk1(&tokens, origin(), &NamedReferences::default()).unwrap();
            assert_eq!(decoded, source);
        }
    }

    #[test]
    fn wk1_rpn_round_trips_text_operators_and_functions() {
        for (source, opcode) in [
            ("+\"Café\"&A1", 0x16),
            ("@LENGTH(A1)", 0x46),
            ("@VALUE(A1)", 0x47),
            ("@STRING(A1,2)", 0x48),
            ("@MID(A1,0,1)", 0x49),
            ("@FIND(\"x\",A1,0)", 0x4c),
            ("@REPEAT(A1,2)", 0x65),
            ("@UPPER(A1)", 0x66),
            ("@LOWER(A1)", 0x67),
            ("@LEFT(A1,1)", 0x68),
            ("@RIGHT(A1,1)", 0x69),
            ("@PROPER(A1)", 0x6b),
            ("@TRIM(A1)", 0x6d),
            ("@EXACT(A1,\"Café\")", 0x71),
        ] {
            let tokens = Formula::parse(source)
                .unwrap()
                .to_wk1(origin(), &Names::new())
                .unwrap();
            assert!(tokens.ends_with(&[opcode, END]), "{source}");
            let (decoded, _) =
                Formula::from_wk1(&tokens, origin(), &NamedReferences::default()).unwrap();
            assert_eq!(decoded, source);
        }
        let (source, _) = Formula::from_wk1(
            b"\x06a\0\x06b\0\x16\x06ab\0\x0e\x03",
            origin(),
            &NamedReferences::default(),
        )
        .unwrap();
        assert_eq!(source, "(\"a\"&\"b\")=\"ab\"");
    }
}
