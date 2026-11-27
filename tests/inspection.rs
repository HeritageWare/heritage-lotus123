use std::path::Path;
use std::process::Command;

use heritage_lotus123::wk1::{Cell, Error, Value, Worksheet};

const DEMO: &[u8] = include_bytes!("../fixtures/demo.wk1");
const INTEGER_OFFSET: usize = 18;
const LABEL_OFFSET: usize = 29;
const NUMBER_OFFSET: usize = 45;

#[test]
fn lists_supported_cells_and_preserves_record_metadata() {
    let sheet = Worksheet::parse(DEMO).unwrap();
    assert_eq!(sheet.record_count(), 6);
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
        "format\tWK1\nversion\t0406\nrecords\t6\nskipped-records\t1\nlisted-cells\t3\n",
    );

    let cells = Command::new(exe)
        .args(["wk1", "cells"])
        .arg(&fixture)
        .output()
        .unwrap();
    assert!(cells.status.success());
    assert_eq!(
        String::from_utf8(cells.stdout).unwrap(),
        "row\tcolumn\tformat\tkind\tprefix\tvalue\n1\t1\t00\tinteger\t\t-42\n2\t2\t75\tlabel\t27\tCAFE\\x82\n1\t3\t02\tnumber\t\t-12.375\n",
    );
}
