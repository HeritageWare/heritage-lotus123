//! Criteria compilation and record selection for Data Query.

use std::cmp::Ordering;

use crate::formula::CalcValue;
use crate::sheet::{Address, CellContent, CellRange, Sheet};

#[derive(Default)]
pub(crate) struct Query {
    pub input: Option<CellRange>,
    pub criterion: Option<CellRange>,
    pub output: Option<CellRange>,
}

impl Query {
    pub fn matches(&self, sheet: &Sheet) -> Result<Vec<Address>, String> {
        let input = self.input.ok_or("Set Input before querying")?;
        let (first, last) = input.endpoints();
        let headers = headers(sheet, input)?;
        let mut criteria = Vec::new();
        if let Some(range) = self.criterion {
            let columns = fields(sheet, range, &headers)?;
            let (start, end) = range.endpoints();
            for row in start.row() + 1..=end.row() {
                let mut conditions = Vec::new();
                for (col, &field) in (start.col()..).zip(&columns) {
                    let address = Address::new(col, row).unwrap();
                    if let Some(test) = Condition::read(sheet, address, field)? {
                        conditions.push(test);
                    }
                }
                if !conditions.is_empty() {
                    criteria.push(conditions);
                }
            }
        }
        Ok((first.row() + 1..=last.row())
            .filter(|&row| {
                criteria.is_empty()
                    || criteria
                        .iter()
                        .any(|tests| tests.iter().all(|test| test.matches(sheet, row)))
            })
            .map(|row| Address::new(first.col(), row).unwrap())
            .collect())
    }

    pub fn extract(&self, sheet: &mut Sheet) -> Result<usize, String> {
        let output = self.output.ok_or("Set Output before extracting")?;
        let input = self.input.ok_or("Set Input before querying")?;
        let columns = fields(sheet, output, &headers(sheet, input)?)?;
        let matches = self.matches(sheet)?;
        sheet.extract_values(output, &matches, &columns)?;
        Ok(matches.len())
    }
}

fn content(sheet: &Sheet, address: Address) -> Option<&CellContent> {
    sheet.cell(address)?.content.as_ref()
}

fn headers(sheet: &Sheet, range: CellRange) -> Result<Vec<(u16, &str)>, String> {
    let (first, last) = range.endpoints();
    (first.col()..=last.col())
        .map(|col| {
            let address = Address::new(col, first.row()).unwrap();
            match content(sheet, address) {
                Some(
                    CellContent::Label { text, .. }
                    | CellContent::Formula {
                        cached: CalcValue::Text(text),
                        ..
                    },
                ) if !text.is_empty() => Ok((col, text.as_str())),
                _ => Err(format!("Enter a field header in {address}")),
            }
        })
        .collect()
}

fn fields(sheet: &Sheet, range: CellRange, input: &[(u16, &str)]) -> Result<Vec<u16>, String> {
    headers(sheet, range)?
        .into_iter()
        .map(|(_, name)| {
            let mut matches = input
                .iter()
                .filter_map(|&(col, header)| name.eq_ignore_ascii_case(header).then_some(col));
            match (matches.next(), matches.next()) {
                (Some(col), None) => Ok(col),
                (None, _) => Err(format!("Unknown Input field {name}")),
                _ => Err(format!("Ambiguous Input field {name}")),
            }
        })
        .collect()
}

struct Condition {
    column: u16,
    operator: Comparison,
    value: CalcValue,
}

impl Condition {
    fn read(sheet: &Sheet, address: Address, column: u16) -> Result<Option<Self>, String> {
        let (operator, value) = match content(sheet, address) {
            Some(
                CellContent::Number(n)
                | CellContent::Formula {
                    cached: CalcValue::Number(n),
                    ..
                },
            ) if n.is_finite() => (Comparison::Equal, CalcValue::Number(*n)),
            Some(
                CellContent::Label { text, .. }
                | CellContent::Formula {
                    cached: CalcValue::Text(text),
                    ..
                },
            ) => {
                let Some((operator, rhs)) = Comparison::parse(text.trim_start()) else {
                    return Ok(Some(Self {
                        column,
                        operator: Comparison::Equal,
                        value: CalcValue::Text(text.clone()),
                    }));
                };
                let rhs = rhs.trim();
                let value = if rhs.starts_with('"') {
                    sheet
                        .evaluate(rhs)
                        .map_err(|_| format!("Invalid criterion in {address}"))?
                } else if let Ok(number) = rhs.parse::<f64>()
                    && number.is_finite()
                {
                    CalcValue::Number(number)
                } else {
                    CalcValue::Text(rhs.to_owned())
                };
                (operator, value)
            }
            None => return Ok(None),
            _ => return Err(format!("Invalid criterion in {address}")),
        };
        Ok(Some(Self {
            column,
            operator,
            value,
        }))
    }

    fn matches(&self, sheet: &Sheet, row: u16) -> bool {
        let record = content(sheet, Address::new(self.column, row).unwrap());
        let order = match (record, &self.value) {
            (
                Some(
                    CellContent::Number(n)
                    | CellContent::Formula {
                        cached: CalcValue::Number(n),
                        ..
                    },
                ),
                CalcValue::Number(rhs),
            ) => n.partial_cmp(rhs),
            (
                Some(
                    CellContent::Label { text, .. }
                    | CellContent::Formula {
                        cached: CalcValue::Text(text),
                        ..
                    },
                ),
                CalcValue::Text(rhs),
            ) => Some(text.cmp(rhs)),
            _ => None,
        };
        order.is_some_and(|order| self.operator.matches(order))
    }
}

#[derive(Clone, Copy)]
enum Comparison {
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
}

impl Comparison {
    fn parse(text: &str) -> Option<(Self, &str)> {
        [
            ("<>", Self::NotEqual),
            ("<=", Self::LessEqual),
            (">=", Self::GreaterEqual),
            ("=", Self::Equal),
            ("<", Self::Less),
            (">", Self::Greater),
        ]
        .into_iter()
        .find_map(|(prefix, operator)| text.strip_prefix(prefix).map(|rhs| (operator, rhs)))
    }

    fn matches(self, order: Ordering) -> bool {
        match self {
            Self::Equal => order.is_eq(),
            Self::NotEqual => order.is_ne(),
            Self::Less => order.is_lt(),
            Self::LessEqual => order.is_le(),
            Self::Greater => order.is_gt(),
            Self::GreaterEqual => order.is_ge(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_query_filters_typed_values_and_validates_output_before_mutation() {
        let mut sheet = Sheet::default();
        for (address, input) in [
            ("A1", "Item"),
            ("B1", "Total"),
            ("A2", "Plum"),
            ("B2", "5"),
            ("A3", "plum"),
            ("B3", "10"),
            ("A4", "Pear"),
            ("B4", "20"),
            ("A5", "Peach"),
            ("D1", "Total"),
            ("D2", "'<>5"),
            ("F8192", "Total"),
            ("F1", "Item"),
            ("F2", "Stale"),
        ] {
            sheet
                .enter(Address::parse(address).unwrap(), input)
                .unwrap();
        }

        let mut query = Query {
            input: CellRange::parse("A1..B5"),
            criterion: CellRange::parse("D1..D2"),
            output: CellRange::parse("F8192"),
        };
        assert_eq!(
            query.matches(&sheet).unwrap(),
            [Address::parse("A3").unwrap(), Address::parse("A4").unwrap()]
        );
        assert_eq!(
            query.extract(&mut sheet).unwrap_err(),
            "Query results extend beyond row 8192"
        );
        assert_eq!(
            content(&sheet, Address::parse("F2").unwrap())
                .unwrap()
                .raw(),
            "'Stale"
        );

        sheet.enter(Address::parse("D1").unwrap(), "Item").unwrap();
        sheet.enter(Address::parse("D2").unwrap(), "plum").unwrap();
        assert_eq!(
            query.matches(&sheet).unwrap(),
            [Address::parse("A3").unwrap()]
        );

        sheet
            .enter(Address::parse("D2").unwrap(), "missing")
            .unwrap();
        query.output = CellRange::parse("F1");
        assert_eq!(query.extract(&mut sheet).unwrap(), 0);
        assert!(content(&sheet, Address::parse("F2").unwrap()).is_none());
    }
}
