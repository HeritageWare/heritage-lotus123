use std::path::Path;
use std::process::Command;

use heritage_lotus123::formula::CalcValue;
use heritage_lotus123::sheet::{Address, CellContent, Sheet};
use heritage_lotus123::wk1::{Cell, Error, FormulaCache, Value, Worksheet};

const DEMO: &[u8] = include_bytes!("../fixtures/demo.wk1");
const INTEGER_OFFSET: usize = 18;
const LABEL_OFFSET: usize = 29;
const NUMBER_OFFSET: usize = 45;
const FORMULA_OFFSET: usize = 62;
const FORMULA_TOKEN_OFFSET: usize = FORMULA_OFFSET + 4 + 15;

#[test]
fn lists_supported_cells_and_preserves_record_metadata() {
    let sheet = Worksheet::parse(DEMO).unwrap();
    assert_eq!(sheet.record_count(), 9);
    assert_eq!(sheet.skipped_count(), 1);
    assert_eq!(
        sheet.cells(),
        [
            Cell {
                row: 0,
                column: 0,
                format: 0,
                value: Value::Integer(-42),
            },
            Cell {
                row: 1,
                column: 1,
                format: 0x75,
                value: Value::Label {
                    prefix: b'\'',
                    bytes: b"CAFE\x82",
                },
            },
            Cell {
                row: 0,
                column: 2,
                format: 0x02,
                value: Value::Number {
                    bits: (-12.375_f64).to_bits(),
                },
            },
            Cell {
                row: 0,
                column: 3,
                format: 0x02,
                value: Value::Formula {
                    cached_bits: 1.5_f64.to_bits(),
                    tokens: b"\x05\x06\0\x05\x04\0\x0c\x03",
                },
            },
            Cell {
                row: 0,
                column: 4,
                format: 0x02,
                value: Value::Formula {
                    cached_bits: 0x7FF0_0000_0000_0000,
                    tokens: b"\x05\x01\0\x05\0\0\x0c\x03",
                },
            },
            Cell {
                row: 0,
                column: 5,
                format: 0x02,
                value: Value::Formula {
                    cached_bits: 0xFFF0_0000_0000_0000,
                    tokens: b"\x1f\x03",
                },
            },
        ],
    );
}

#[test]
fn rejects_unsupported_versions_and_malformed_records() {
    let mut bytes = DEMO.to_vec();
    bytes[4] = 0x04;
    assert_eq!(
        Worksheet::parse(&bytes).unwrap_err(),
        Error::UnsupportedVersion(0x0404)
    );

    assert!(matches!(
        Worksheet::parse(&DEMO[..3]),
        Err(Error::Record { .. })
    ));
    assert!(matches!(
        Worksheet::parse(&DEMO[..DEMO.len() - 4]),
        Err(Error::MissingEnd)
    ));

    let mut bytes = DEMO.to_vec();
    bytes[INTEGER_OFFSET + 2..INTEGER_OFFSET + 4].copy_from_slice(&u16::MAX.to_le_bytes());
    assert!(matches!(
        Worksheet::parse(&bytes),
        Err(Error::Record {
            offset: INTEGER_OFFSET,
            ..
        })
    ));

    let mut bytes = DEMO.to_vec();
    let column = INTEGER_OFFSET + 5;
    bytes[column..column + 2].copy_from_slice(&256_u16.to_le_bytes());
    assert!(matches!(
        Worksheet::parse(&bytes),
        Err(Error::Record {
            offset: INTEGER_OFFSET,
            ..
        })
    ));

    let mut bytes = DEMO.to_vec();
    bytes[NUMBER_OFFSET - 1] = b'!';
    assert!(matches!(
        Worksheet::parse(&bytes),
        Err(Error::Record {
            offset: LABEL_OFFSET,
            ..
        })
    ));

    let mut bytes = DEMO.to_vec();
    bytes.push(0);
    assert!(matches!(
        Worksheet::parse(&bytes),
        Err(Error::Record { .. })
    ));
}

#[test]
fn reads_number_bits_and_validates_the_payload_length() {
    let mut bytes = DEMO.to_vec();
    let length_offset = NUMBER_OFFSET + 2;
    let bits_offset = NUMBER_OFFSET + 4 + 5;
    let bits_end = bits_offset + 8;

    for bits in [(-0.0_f64).to_bits(), 0x7FF8_0000_0000_0042] {
        bytes[bits_offset..bits_end].copy_from_slice(&bits.to_le_bytes());
        let sheet = Worksheet::parse(&bytes).unwrap();
        assert_eq!(sheet.cells()[2].value, Value::Number { bits });
    }

    bytes[length_offset..length_offset + 2].copy_from_slice(&12_u16.to_le_bytes());
    bytes.remove(bits_end - 1);
    assert_eq!(
        Worksheet::parse(&bytes).unwrap_err(),
        Error::Record {
            offset: NUMBER_OFFSET,
            reason: "invalid number cell length",
        }
    );
}

#[test]
fn reads_formula_cache_bits_and_opaque_tokens() {
    let mut bytes = DEMO.to_vec();
    let cached = FORMULA_OFFSET + 4 + 5;
    let bits = 0x7ff8_0000_0000_0042_u64;
    bytes[cached..cached + 8].copy_from_slice(&bits.to_le_bytes());
    bytes[FORMULA_TOKEN_OFFSET] = 0xff;
    let sheet = Worksheet::parse(&bytes).unwrap();
    assert_eq!(
        sheet.cells()[3].value,
        Value::Formula {
            cached_bits: bits,
            tokens: b"\xff\x06\0\x05\x04\0\x0c\x03",
        }
    );
    assert_eq!(FormulaCache::from_bits(bits), FormulaCache::Binary64(bits));
}

#[test]
fn pairs_only_adjacent_string_records_at_the_formula_address() {
    fn push_record(file: &mut Vec<u8>, opcode: u16, payload: &[u8]) {
        file.extend(opcode.to_le_bytes());
        file.extend((payload.len() as u16).to_le_bytes());
        file.extend(payload);
    }

    let mut bytes = DEMO[..6].to_vec();
    let mut formula = vec![0x71, 0, 0, 0, 0];
    formula.extend(0x7ff0_0000_0000_0000_u64.to_le_bytes());
    formula.extend([2, 0, 0xff, 3]);
    push_record(&mut bytes, 0x10, &formula);
    push_record(&mut bytes, 0x21, b"\x71\0\0\0\0Caf\x82\0");
    formula[1] = 1;
    push_record(&mut bytes, 0x10, &formula);
    push_record(&mut bytes, 0x21, b"\x71\x02\0\0\0Wrong column\0");
    formula[1] = 2;
    push_record(&mut bytes, 0x10, &formula);
    push_record(&mut bytes, 0x21, b"\x71\x02\0\0\0Missing terminator");
    formula[1] = 3;
    push_record(&mut bytes, 0x10, &formula);
    push_record(&mut bytes, 0x12, b"intervening record");
    push_record(&mut bytes, 0x21, b"\x71\x03\0\0\0Too late\0");
    formula[1] = 4;
    push_record(&mut bytes, 0x10, &formula);
    push_record(&mut bytes, 0x33, b"\x71\x04\0\0\0\0");
    push_record(&mut bytes, 1, &[]);

    let worksheet = Worksheet::parse(&bytes).unwrap();
    assert_eq!(worksheet.cells().len(), 5);
    assert_eq!(worksheet.skipped_count(), 6);
    assert_eq!(worksheet.formula_text(0), Some(b"Caf\x82".as_slice()));
    for index in 1..4 {
        assert_eq!(worksheet.formula_text(index), None);
    }
    assert_eq!(worksheet.formula_text(4), Some(b"".as_slice()));
    let sheet = Sheet::from_wk1(&worksheet);
    let cache = |col| match &sheet.cell(Address::new(col, 0).unwrap()).unwrap().content {
        Some(CellContent::Formula { cached, .. }) => cached,
        other => panic!("Expected a formula, got {other:?}"),
    };
    assert_eq!(cache(0), &CalcValue::Text("Café".to_owned()));
    assert_eq!(cache(1), &CalcValue::Err);
    assert_eq!(cache(4), &CalcValue::Text(String::new()));
}

#[test]
fn rejects_formula_records_with_inconsistent_framing() {
    for length in [7_u16, 9] {
        let mut bytes = DEMO.to_vec();
        bytes[FORMULA_TOKEN_OFFSET - 2..FORMULA_TOKEN_OFFSET]
            .copy_from_slice(&length.to_le_bytes());
        assert_eq!(
            Worksheet::parse(&bytes).unwrap_err(),
            Error::Record {
                offset: FORMULA_OFFSET,
                reason: "formula token length does not match payload",
            }
        );
    }

    let mut bytes = DEMO.to_vec();
    let payload = FORMULA_OFFSET + 4;
    bytes[FORMULA_OFFSET + 2..payload].copy_from_slice(&14_u16.to_le_bytes());
    bytes.drain(payload + 14..FORMULA_TOKEN_OFFSET + 8);
    assert_eq!(
        Worksheet::parse(&bytes).unwrap_err(),
        Error::Record {
            offset: FORMULA_OFFSET,
            reason: "truncated formula header",
        }
    );
}

#[test]
fn cli_inspects_the_fixture_and_escapes_label_bytes() {
    let exe = env!("CARGO_BIN_EXE_heritage-lotus123");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/demo.wk1");
    let inspect = Command::new(exe)
        .args(["wk1", "inspect"])
        .arg(&fixture)
        .output()
        .unwrap();
    assert!(inspect.status.success());
    assert_eq!(
        String::from_utf8(inspect.stdout).unwrap(),
        "format\tWK1\nversion\t0406\nrecords\t9\nskipped-records\t1\nlisted-cells\t6\n",
    );

    let cells = Command::new(exe)
        .args(["wk1", "cells"])
        .arg(&fixture)
        .output()
        .unwrap();
    assert!(cells.status.success());
    assert_eq!(
        String::from_utf8(cells.stdout).unwrap(),
        concat!(
            "row\tcolumn\tformat\tkind\tprefix\tvalue\n",
            "1\t1\t00\tinteger\t\t-42\n",
            "2\t2\t75\tlabel\t27\tCAFE\\x82\n",
            "1\t3\t02\tnumber\t\t-12.375\n",
            "1\t4\t02\tformula\t\t1.5\n",
            "1\t5\t02\tformula\t\tERR\n",
            "1\t6\t02\tformula\t\tNA\n",
        ),
    );

    let formulas = Command::new(exe)
        .args(["wk1", "formulas"])
        .arg(&fixture)
        .output()
        .unwrap();
    assert!(formulas.status.success());
    assert_eq!(
        String::from_utf8(formulas.stdout).unwrap(),
        concat!(
            "row\tcolumn\tformat\tcached-bits\ttokens\n",
            "1\t4\t02\t3FF8000000000000\t0506000504000C03\n",
            "1\t5\t02\t7FF0000000000000\t0501000500000C03\n",
            "1\t6\t02\tFFF0000000000000\t1F03\n",
        ),
    );
}
