use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{fs, io};

use heritage_dos_console::{COLS, Color, HeadlessBackend, ROWS, parse_scripted_keys};
use heritage_lotus123::sheet::{Address, Sheet};
use heritage_lotus123::tui::Session;
use heritage_lotus123::wk1::{Value, Worksheet};

const FIXTURE: &[u8] = include_bytes!("../fixtures/demo.wk1");
const EXE: &str = env!("CARGO_BIN_EXE_heritage-lotus123");

struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "lotus-replay-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, data: impl AsRef<[u8]>) {
        fs::write(self.0.join(name), data).unwrap();
    }

    fn run(&self, script: &str, file: Option<&str>) -> Vec<String> {
        self.write("keys.txt", script);
        let output = Command::new(EXE)
            .current_dir(&self.0)
            .args(["--headless-keys", "keys.txt"])
            .args(file)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(output.stderr.is_empty());
        let lines = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert_eq!(lines.len(), ROWS + 1);
        assert!(
            lines[..ROWS]
                .iter()
                .all(|line| line.chars().count() == COLS)
        );
        lines
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        match fs::remove_dir_all(&self.0) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => eprintln!("Cannot remove test workspace. {error}"),
        }
    }
}

#[test]
fn displays_the_dos_layout_attributes_and_input_cursor() {
    let mut backend =
        HeadlessBackend::with_keys(parse_scripted_keys("/\nRIGHT\nESC\nTEXT:12").unwrap());
    Session::new(Sheet::default(), None)
        .run(&mut backend)
        .unwrap();
    let blank = &backend.frames()[0];
    let lines = blank.render_text_lines();
    assert!(lines[0].starts_with("A1:"));
    assert!(lines[0].ends_with("READY"));
    assert_eq!(blank.cell(0, COLS - 1).unwrap().attr.bg(), Color::LightCyan);
    assert_eq!(blank.cell(3, 0).unwrap().attr.bg(), Color::Cyan);
    assert_eq!(blank.cell(4, 5).unwrap().attr.bg(), Color::LightGray);
    assert_eq!(blank.cell(4, 14).unwrap().attr.bg(), Color::Black);
    assert_eq!(lines[4].get(..4), Some("   1"));
    assert_eq!(lines[23].get(..4), Some("  20"));
    assert_eq!(lines[24].trim_end(), "Untitled");

    let menu = &backend.frames()[1];
    assert_eq!(
        menu.render_text_lines()[1].trim_end(),
        "Worksheet  Range  Copy  Move  File  Print  Graph  Data  System  Quit"
    );
    assert_eq!(menu.cell(1, 0).unwrap().attr.bg(), Color::LightGray);
    let range = &backend.frames()[2];
    assert_eq!(range.cell(1, 11).unwrap().attr.bg(), Color::LightGray);
    assert_eq!(
        range.render_text_lines()[2].trim_end(),
        "Erase  Format  Label  Name  Value  Transpose"
    );

    let entry = backend.last_frame().unwrap();
    assert!(entry.render_text_lines()[0].ends_with("VALUE"));
    assert_eq!(entry.render_text_lines()[1].trim_end(), "12");
    assert_eq!(entry.cursor(), (1, 2, true));
}

#[test]
fn edits_imported_cells_and_recalculates_live_formulas() {
    let workspace = Workspace::new();
    workspace.write("demo.wk1", FIXTURE);
    let lines = workspace.run(
        concat!(
            "F2\nHOME\nDELETE\nDELETE\nDELETE\nTEXT:8\nDOWN\nENTER\nDOWN\n",
            "TEXT:-A1/2\nRIGHT\nTEXT:@SUM(A1..A2)\nENTER\n",
            "HOME\nTEXT:10\nENTER\nF9"
        ),
        Some("demo.wk1"),
    );
    assert!(lines[0].starts_with("A1: (F0) 10"));
    assert!(lines[0].ends_with("READY"));
    assert_eq!(&lines[4][5..14], "       10");
    assert_eq!(&lines[4][23..32], "   -12.38");
    assert_eq!(&lines[4][32..41], "     1.50");
    assert_eq!(&lines[4][41..50], "      ERR");
    assert_eq!(&lines[4][50..59], "       NA");
    assert_eq!(&lines[5][5..14], "       -5");
    assert_eq!(&lines[5][14..23], "        5");
    assert_eq!(lines[24].trim_end(), "demo.wk1  CALC");
    assert_eq!(fs::read(workspace.0.join("demo.wk1")).unwrap(), FIXTURE);
}

#[test]
fn replaces_a_cached_wk1_formula_through_f2() {
    let workspace = Workspace::new();
    let mut fixture = FIXTURE.to_vec();
    fixture[81] = 0xff;
    workspace.write("demo.wk1", &fixture);
    let lines = workspace.run("RIGHT\nRIGHT\nRIGHT\nF2\nENTER", Some("demo.wk1"));
    assert!(lines[0].starts_with("D1: (F2) 1.5"));
    assert_eq!(&lines[4][32..41], "     1.50");

    let lines = workspace.run(
        "RIGHT\nRIGHT\nRIGHT\nF2\nTEXT:+A1*2\nENTER",
        Some("demo.wk1"),
    );
    assert!(lines[0].starts_with("D1: (F2) +A1*2"));
    assert_eq!(&lines[4][32..41], "   -84.00");
    assert_eq!(fs::read(workspace.0.join("demo.wk1")).unwrap(), fixture);
}

#[test]
fn exposes_raw_formula_text_errors_and_circular_state() {
    let workspace = Workspace::new();
    let lines = workspace.run(
        "TEXT:@NA\nRIGHT\nTEXT:+A1*2\nRIGHT\nTEXT:+1/0\nENTER\nLEFT",
        None,
    );
    assert!(lines[0].starts_with("B1: +A1*2"));
    assert_eq!(&lines[4][5..32], "       NA       NA      ERR");
    let lines = workspace.run("TEXT:+B1\nRIGHT\nTEXT:+A1\nENTER", None);
    assert_eq!(&lines[4][5..23], "      ERR      ERR");
    assert_eq!(lines[24].trim_end(), "Untitled  CIRC");

    let lines = workspace.run("TEXT:+1*\nENTER", None);
    assert!(lines[0].ends_with("ERROR"));
    assert!(lines[24].contains("Invalid or unsupported formula"));
    let lines = workspace.run("TEXT:+1*\nENTER\nESC\nTEXT:3\nENTER", None);
    assert!(lines[0].starts_with("A1: +1*3"));
    assert_eq!(&lines[4][5..14], "        3");
}

#[test]
fn scrolls_pages_and_supports_width_format_and_label_alignment() {
    let workspace = Workspace::new();
    let lines = workspace.run("TAB\nPGDN", None);
    assert!(lines[0].starts_with("I21:"));
    assert_eq!(&lines[4][..4], "  21");
    assert_eq!(&lines[23][..4], "  40");
    let lines = workspace.run("TAB\nPGDN\nBACKTAB\nPGUP", None);
    assert!(lines[0].starts_with("A1:"));

    let lines = workspace.run(
        concat!(
            "TEXT:/wgc\nTEXT:10\nENTER\nTEXT:/wcs\nTEXT:12\nENTER\n",
            "TEXT:.125\nENTER\nTEXT:/rfp\nENTER\nRIGHT\n",
            "TEXT:label\nENTER\nTEXT:/rlr"
        ),
        None,
    );
    assert!(lines[0].starts_with("B1: \"label"));
    assert!(lines[0].contains("Width 10"));
    assert_eq!(&lines[4][5..17], "      12.50%");
    assert_eq!(&lines[4][17..27], "     label");

    let lines = workspace.run(
        "TEXT:1.25\nENTER\nTEXT:/rff\n3\nENTER\nRIGHT\nTEXT:3\nENTER\nTEXT:/rfc\nENTER",
        None,
    );
    assert!(lines[0].starts_with("B1: (C2) 3"));
    assert_eq!(&lines[4][5..23], "    1.250    $3.00");
}

#[test]
fn retrieves_and_lists_wk1_worksheets_and_recovers_from_file_errors() {
    let workspace = Workspace::new();
    workspace.write("broken.WK1", b"invalid");
    workspace.write("demo.wk1", FIXTURE);
    workspace.write("ignored.txt", b"ignored");
    let lines = workspace.run("TEXT:/fr", None);
    assert!(lines[0].ends_with("FILES"));
    assert_eq!(lines[4].trim_end(), "broken.WK1");
    assert_eq!(lines[5].trim_end(), "demo.wk1");
    assert!(lines[6].trim().is_empty());
    assert!(workspace.run("TEXT:/fr\nENTER", None)[24].contains("Cannot retrieve broken.WK1"));

    let lines = workspace.run("TEXT:/fr\nENTER\nESC\nDOWN\nENTER", None);
    assert!(lines[0].starts_with("A1: (F0) -42"));
    assert_eq!(lines[24].trim_end(), "demo.wk1");
    let lines = workspace.run("TEXT:/fl\nDOWN\nENTER", None);
    assert!(lines[0].ends_with("FILES"));
    assert_eq!(lines[24].trim_end(), "Untitled");
}

#[test]
fn copies_moves_clears_and_quits_through_the_ring_menu() {
    let workspace = Workspace::new();
    let lines = workspace.run(
        concat!(
            "TEXT:2\nRIGHT\nTEXT:3\nRIGHT\nTEXT:+A1+$A$1\nENTER\n",
            "TEXT:/cD1\nENTER\nTEXT:/mE1\nENTER"
        ),
        None,
    );
    assert!(lines[0].starts_with("E1: +B1+$A$1"));
    assert_eq!(&lines[4][23..50], "        4                 5");

    let lines = workspace.run("TEXT:7\nENTER\nTEXT:/wen\nRIGHT\nTEXT:^X\nENTER", None);
    assert_eq!(&lines[4][5..23], "        7    X    ");
    let lines = workspace.run("TEXT:7\nENTER\nTEXT:/wey", None);
    assert_eq!(lines[24].trim_end(), "Untitled");
    assert!(lines[4][5..].trim().is_empty());
    let lines = workspace.run("TEXT:7\nRIGHT\nTEXT:8\nENTER\nDELETE\nLEFT\nTEXT:/re", None);
    assert!(lines[4][5..].trim().is_empty());

    let lines = workspace.run("TEXT:7\nENTER\n/\nLEFT\nENTER\nRIGHT\nENTER\nDELETE", None);
    assert!(lines[0].ends_with("READY"));
    assert_eq!(&lines[4][5..14], "        7");
}

#[test]
fn unsupported_commands_report_their_status_and_escape_backs_out() {
    let workspace = Workspace::new();
    for (script, name) in [("/ppr", "Range"), ("/gs", "Save"), ("/sd", "DOS")] {
        let lines = workspace.run(&format!("TEXT:{script}"), None);
        assert!(lines[0].ends_with("READY"));
        assert!(lines[24].contains(&format!("{name} is unavailable in v0.1")));
    }
    let lines = workspace.run("TEXT:/rf\nESC", None);
    assert_eq!(
        lines[1].trim_end(),
        "Erase  Format  Label  Name  Value  Transpose"
    );
    assert_eq!(lines[2].trim_end(), "Fixed  General  Currency  Percent");
}

#[test]
fn help_remains_byte_for_byte_compatible() {
    let expected = concat!(
        "Usage:\n  heritage-lotus123 wk1 inspect <file.wk1>\n",
        "  heritage-lotus123 wk1 cells <file.wk1>\n",
        "  heritage-lotus123 wk1 formulas <file.wk1>\n\n",
        "Supported profile: WK1 version 0x0406, integer, number, label, and formula cell records.\n"
    );
    for flag in ["--help", "-h"] {
        let output = Command::new(EXE).arg(flag).output().unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert_eq!(output.stdout, expected.as_bytes());
    }
}

fn rpn_workbook() -> Vec<u8> {
    fn record(bytes: &mut Vec<u8>, opcode: u16, payload: &[u8]) {
        bytes.extend(opcode.to_le_bytes());
        bytes.extend(u16::try_from(payload.len()).unwrap().to_le_bytes());
        bytes.extend(payload);
    }

    let mut bytes = Vec::new();
    record(&mut bytes, 0, &[0x06, 0x04]);
    record(&mut bytes, 6, &[0, 0, 0, 0, 2, 0, 0, 0]);
    record(&mut bytes, 0x0d, &[0x00, 0, 0, 0, 0, 8, 0]);
    record(
        &mut bytes,
        0x10,
        &[
            0x02, 1, 0, 0, 0, // B1, fixed to two decimals.
            0, 0, 0, 0, 0, 0, 0x10, 0xc0, // -4.0
            11, 0, 1, 0xff, 0x80, 0, 0x80, 8, 5, 2, 0, 0x0c, 3, // -A1/2
        ],
    );
    record(
        &mut bytes,
        0x10,
        &[
            0xa3, 2, 0, 0, 0, 0x42, 0, 0, 0, 0, 0, 0xf8, 0x7f, 2, 0, 0xff, 3,
        ],
    );
    record(&mut bytes, 1, &[]);
    bytes
}

#[test]
fn wk1_rpn_recalculates_after_an_import_and_file_save_round_trips() {
    let workspace = Workspace::new();
    let original = rpn_workbook();
    workspace.write("rpn.wk1", &original);
    let prefilled = workspace.run("TEXT:/fs", Some("rpn.wk1"));
    assert_eq!(prefilled[1].trim_end(), "rpn.wk1");
    let loaded = workspace.run("RIGHT\nF2", Some("rpn.wk1"));
    assert!(loaded[0].starts_with("B1: (F2) -A1/2"));
    assert_eq!(loaded[1].trim_end(), "-A1/2");

    let edit_and_save = concat!(
        "TEXT:12\nENTER\nRIGHT\nTEXT:/wcs\nTEXT:11\nENTER\n",
        "DOWN\nTEXT:@SUM(A1..A2)\nENTER\n",
        "TEXT:/fs\nENTER\n",
    );
    let confirm = workspace.run(edit_and_save, Some("rpn.wk1"));
    assert_eq!(confirm[1].trim_end(), "Cancel  Replace");
    assert_eq!(fs::read(workspace.0.join("rpn.wk1")).unwrap(), original);

    let cancelled = workspace.run(
        &format!("{edit_and_save}C\nTEXT:/q\nRIGHT"),
        Some("rpn.wk1"),
    );
    assert!(cancelled[2].starts_with("Exit and discard unsaved changes."));
    assert_eq!(fs::read(workspace.0.join("rpn.wk1")).unwrap(), original);

    let replaced = workspace.run(&format!("{edit_and_save}R"), Some("rpn.wk1"));
    assert_eq!(replaced[24].trim_end(), "rpn.wk1  Saved");
    assert_eq!(&replaced[4][14..25], "      -6.00");
    assert_eq!(&replaced[5][14..25], "         12");
    let saved = fs::read(workspace.0.join("rpn.wk1")).unwrap();
    let sheet = Worksheet::parse(&saved).unwrap();
    assert_eq!(
        &saved[..25],
        &[
            0, 0, 2, 0, 6, 4, // BOF
            6, 0, 8, 0, 0, 0, 0, 0, 2, 0, 1, 0, // Dimensions
            8, 0, 3, 0, 1, 0, 11, // Column B width
        ]
    );
    let formulas: Vec<_> = sheet
        .cells()
        .iter()
        .filter(|cell| matches!(cell.value, Value::Formula { .. }))
        .collect();
    assert_eq!(formulas[0].format, 2);
    assert_eq!(
        formulas[0].value,
        Value::Formula {
            cached_bits: (-6.0_f64).to_bits(),
            tokens: &[1, 0xff, 0x80, 0, 0x80, 8, 5, 2, 0, 0x0c, 3],
        }
    );
    assert_eq!(formulas[1].format, 0xa3);
    assert_eq!(
        formulas[1].value,
        Value::Formula {
            cached_bits: 0x7ff8_0000_0000_0042,
            tokens: &[0xff, 3],
        }
    );
    assert_eq!(formulas[2].format, 0x71);
    assert_eq!(
        formulas[2].value,
        Value::Formula {
            cached_bits: 12.0_f64.to_bits(),
            tokens: &[2, 0xff, 0xbf, 0xff, 0xbf, 0xff, 0xbf, 0, 0x80, 0x50, 1, 3],
        }
    );

    let reopened = workspace.run("RIGHT\nDOWN\nF2", Some("rpn.wk1"));
    assert_eq!(reopened[1].trim_end(), "@SUM(A1..A2)");
    assert!(reopened[0].contains("Width 11"));
    let quit = workspace.run(
        "TEXT:/fs\nTEXT:copy\nENTER\nTEXT:/q\nRIGHT\nENTER\nDELETE",
        Some("rpn.wk1"),
    );
    assert!(quit[0].ends_with("READY"));
    assert_eq!(&quit[4][5..14], "       12");
    assert_eq!(quit[24].trim_end(), "copy.wk1");
    assert_eq!(fs::read(workspace.0.join("copy.wk1")).unwrap(), saved);
}

#[test]
fn file_save_failure_leaves_destination_and_pending_edits_intact() {
    let workspace = Workspace::new();
    workspace.write("existing.wk1", b"previous file");
    let lines = workspace.run(
        "TEXT:漢\nENTER\nTEXT:/fs\nTEXT:existing.wk1\nENTER\nR",
        None,
    );
    assert!(lines[0].ends_with("ERROR"));
    assert!(lines[24].contains("text outside CP437"));
    assert_eq!(
        fs::read(workspace.0.join("existing.wk1")).unwrap(),
        b"previous file"
    );
    assert!(fs::read_dir(&workspace.0).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")
    }));
}

#[test]
fn file_combine_copies_entire_file_and_named_range_at_the_pointer() {
    let workspace = Workspace::new();
    workspace.run(
        concat!(
            "RIGHT\nDOWN\nTEXT:8\nENTER\n",
            "TEXT:/rnc\nTEXT:SOURCE_VALUE\nENTER\nTEXT:B2\nENTER\n",
            "TEXT:/rnc\nTEXT:SOURCE_BLOCK\nENTER\nTEXT:B2..C2\nENTER\n",
            "RIGHT\nTEXT:+SOURCE_VALUE+B2\nRIGHT\nTEXT:Source label\nENTER\n",
            "TEXT:/fs\nTEXT:source.WK1\nENTER"
        ),
        None,
    );
    for (scope, label) in [
        ("e\n", "Source la"),
        ("n\nTEXT:source_block\nENTER\n", "Keep"),
    ] {
        let lines = workspace.run(
            &format!(
                concat!(
                    "RIGHT\nDOWN\nTEXT:3\nENTER\n",
                    "RIGHT\nRIGHT\nDOWN\nDOWN\nTEXT:Old\nRIGHT\nTEXT:0\nRIGHT\nTEXT:Keep\nENTER\n",
                    "LEFT\nLEFT\nTEXT:/fcc{scope}TEXT:source.WK1\nENTER\nRIGHT"
                ),
                scope = scope
            ),
            None,
        );
        assert!(lines[0].starts_with("E4: +$B$2+D4"), "{}", lines[0]);
        assert_eq!(lines[7][32..41].trim(), "8");
        assert_eq!(lines[7][41..50].trim(), "11");
        assert_eq!(lines[7][50..59].trim(), label);
    }
}

#[test]
fn file_combine_adds_and_subtracts_in_both_scopes() {
    let workspace = Workspace::new();
    workspace.run(
        concat!(
            "DOWN\nRIGHT\nTEXT:2\nRIGHT\nTEXT:+B2*3\nRIGHT\nTEXT:9\nRIGHT\nTEXT:12\nRIGHT\nTEXT:99\nENTER\n",
            "TEXT:/rnc\nTEXT:COUNTS\nENTER\nTEXT:B2..E2\nENTER\n",
            "TEXT:/fs\nTEXT:source\nENTER"
        ),
        None,
    );
    for (mode, scope, expected) in [
        ('a', "e\n", ["12", "6", "Keep", "12", "99"]),
        (
            'a',
            "n\nTEXT:COUNTS\nENTER\n",
            ["12", "6", "Keep", "12", ""],
        ),
        ('s', "e\n", ["8", "-6", "Keep", "8", "-99"]),
        ('s', "n\nTEXT:B2..E2\nENTER\n", ["8", "-6", "Keep", "8", ""]),
    ] {
        let lines = workspace.run(
            &format!(concat!(
                "RIGHT\nDOWN\nTEXT:10\nENTER\nRIGHT\nRIGHT\nTEXT:Keep\nRIGHT\nTEXT:+B2\nENTER\n",
                "LEFT\nLEFT\nLEFT\nTEXT:/fc{mode}{scope}TEXT:source\nENTER"
            ), mode = mode, scope = scope),
            None,
        );
        assert!(lines[0].starts_with("B2:"), "{}", lines[0]);
        for (start, value) in (14..59).step_by(9).zip(expected) {
            assert_eq!(lines[5][start..start + 9].trim(), value);
        }
    }
}

#[test]
fn file_combine_rejects_invalid_input_and_can_retry_at_the_same_pointer() {
    let workspace = Workspace::new();
    workspace.write("broken.wk1", b"invalid");
    workspace.write("good.wk1", FIXTURE);
    for (name, message) in [
        ("../good.wk1", "in the working directory"),
        ("good.txt", "Use the .wk1 filename extension"),
        ("broken.wk1", "Cannot combine broken.wk1"),
    ] {
        let lines = workspace.run(
            &format!("TEXT:17\nENTER\nTEXT:/fcce\nTEXT:{name}\nENTER"),
            None,
        );
        assert!(lines[0].starts_with("A1: 17"));
        assert!(lines[0].ends_with("ERROR"));
        assert!(lines[24].contains(message), "{}", lines[24]);
    }
    let lines = workspace.run(
        "TEXT:17\nENTER\nTEXT:/fccn\nTEXT:UNKNOWN\nENTER\nTEXT:good\nENTER",
        None,
    );
    assert!(lines[0].starts_with("A1: 17"));
    assert!(lines[24].contains("Unknown source cell range or name"));

    let lines = workspace.run(
        concat!(
            "RIGHT\nTEXT:17\nENTER\nTEXT:/fcce\nTEXT:invalid\nENTER\nESC\nHOME\n",
            "DELETE\nDELETE\nDELETE\nDELETE\nDELETE\nDELETE\nDELETE\nTEXT:good\nENTER"
        ),
        None,
    );
    assert!(lines[0].starts_with("B1: (F0) -42"), "{}", lines[0]);
    assert!(lines[24].contains("Combined good.wk1"));
}

#[test]
fn file_xtract_formulas_reopens_with_rebased_references() {
    let workspace = Workspace::new();
    let lines = workspace.run(
        concat!(
            "RIGHT\nRIGHT\nDOWN\nDOWN\nTEXT:5\nRIGHT\nTEXT:+C3*2\nRIGHT\nTEXT:Label\nENTER\n",
            "TEXT:/fs\nTEXT:original\nENTER\n",
            "TEXT:/fxf\nTEXT:formulas\nENTER\nTEXT:C3..E3\nENTER"
        ),
        None,
    );
    assert!(lines[0].starts_with("E3: 'Label"));
    assert!(lines[24].contains("original.wk1"));
    assert!(lines[24].contains("Extracted formulas.wk1"));
    let lines = workspace.run("TEXT:/fr\nENTER\nTEXT:7\nENTER\nRIGHT", None);
    assert!(lines[0].starts_with("B1: +A1*2"), "{}", lines[0]);
    assert_eq!(lines[4][14..23].trim(), "14");
    assert_eq!(lines[4][23..32].trim(), "Label");

    let bytes = fs::read(workspace.0.join("formulas.wk1")).unwrap();
    let wk1 = Worksheet::parse(&bytes).unwrap();
    assert_eq!(wk1.cells().len(), 3);
    assert!(matches!(wk1.cells()[1].value, Value::Formula { .. }));
}

#[test]
fn file_xtract_values_round_trips_as_static_workbook_cells() {
    let workspace = Workspace::new();
    let lines = workspace.run(
        concat!(
            "RIGHT\nDOWN\nTEXT:5\nRIGHT\nTEXT:+B2*2\nRIGHT\nTEXT:+\"café\"\nENTER\n",
            "TEXT:/fxv\nTEXT:values.WK1\nENTER\nTEXT:B2..D2\nENTER\nTEXT:/q"
        ),
        None,
    );
    assert!(lines[2].contains("modified worksheet"));
    let bytes = fs::read(workspace.0.join("values.WK1")).unwrap();
    let wk1 = Worksheet::parse(&bytes).unwrap();
    assert_eq!(wk1.cells().len(), 3);
    assert_eq!(wk1.cells()[1].value, Value::Integer(10));
    assert!(matches!(
        wk1.cells()[2].value,
        Value::Label {
            bytes: b"caf\x82",
            ..
        }
    ));

    let lines = workspace.run(
        "RIGHT\nDOWN\nTEXT:/fcce\nTEXT:values.WK1\nENTER\nTEXT:7\nENTER\nRIGHT",
        None,
    );
    assert!(lines[0].starts_with("C2: 10"));
    assert!(lines[5].contains("café"));
}

#[test]
fn file_xtract_confirms_replacement_and_keeps_the_previous_file_on_failure() {
    let workspace = Workspace::new();
    workspace.write("existing.wk1", FIXTURE);
    let lines = workspace.run("TEXT:9\nENTER\nTEXT:/fxv\nTEXT:../outside\nENTER", None);
    assert!(lines[24].contains("in the working directory"));
    let lines = workspace.run(
        "TEXT:9\nENTER\nTEXT:/fxv\nTEXT:existing\nENTER\nENTER\nC",
        None,
    );
    assert!(lines[0].starts_with("A1: 9"));
    let lines = workspace.run(
        "TEXT:漢\nENTER\nTEXT:/fxv\nTEXT:existing\nENTER\nENTER\nR",
        None,
    );
    assert!(lines[24].contains("text outside CP437"));
    assert_eq!(fs::read(workspace.0.join("existing.wk1")).unwrap(), FIXTURE);

    let lines = workspace.run(
        "TEXT:9\nENTER\nTEXT:/fxv\nTEXT:existing\nENTER\nENTER\nR",
        None,
    );
    assert!(lines[24].contains("Extracted existing.wk1"));
    let lines = workspace.run("TEXT:/fr\nENTER", None);
    assert!(lines[0].starts_with("A1: 9"));
}

#[test]
fn data_distribution_uses_named_values_and_pointed_bins_with_an_overflow_row() {
    let workspace = Workspace::new();
    let setup = concat!(
        "TEXT:-2\nDOWN\nTEXT:0\nDOWN\nTEXT:5\nDOWN\nTEXT:10\nDOWN\nTEXT:+A4+1\nDOWN\nTEXT:Ignore\nENTER\n",
        "TEXT:/rnc\nTEXT:SCORES\nENTER\nTEXT:A1..A7\nENTER\n",
        "HOME\nRIGHT\nRIGHT\nTEXT:0\nDOWN\nTEXT:10\nENTER\nHOME\nRIGHT\n",
    );
    let lines = workspace.run(
        &format!("{setup}TEXT:/dd\nTEXT:SCORES\nENTER\nRIGHT\n.\nDOWN\nENTER"),
        None,
    );
    assert!(lines[0].starts_with("B1:"));
    for (row, count) in lines[4..7].iter().zip(["2", "2", "1"]) {
        assert_eq!(row[32..41].trim(), count);
    }
    assert!(lines[24].contains("Calculated distribution"));

    let lines = workspace.run(
        &format!("{setup}TEXT:/dd\nTEXT:SCORES\nENTER\nTEXT:C1..D1\nENTER"),
        None,
    );
    assert!(lines[24].contains("Bin-Range must be a single column"));
    assert!(lines[4][32..41].trim().is_empty());
}

#[test]
fn point_mode_builds_a_range_formula_with_arrows_and_period() {
    let keys = parse_scripted_keys(concat!(
        "TEXT:2\nDOWN\nTEXT:3\nDOWN\nTEXT:4\nENTER\nHOME\nRIGHT\n",
        "TEXT:@SUM(\nLEFT\n.\nDOWN\nDOWN\n)\nENTER"
    ))
    .unwrap();
    let mut backend = HeadlessBackend::with_keys(keys);
    Session::new(Sheet::default(), None)
        .run(&mut backend)
        .unwrap();
    let frames = backend.frames();
    let point = &frames[frames.len() - 3];
    let lines = point.render_text_lines();
    assert!(lines[0].starts_with("A3:"));
    assert!(lines[0].ends_with("POINT"));
    assert_eq!(lines[1].trim_end(), "@SUM(A1..A3");
    assert_eq!(point.cell(6, 5).unwrap().attr.bg(), Color::LightGray);
    let value = frames[frames.len() - 2].render_text_lines();
    assert!(value[0].starts_with("B1:"));
    assert!(value[0].ends_with("VALUE"));
    assert_eq!(value[1].trim_end(), "@SUM(A1..A3)");
    let ready = frames.last().unwrap().render_text_lines();
    assert!(ready[0].starts_with("B1: @SUM(A1..A3)"));
    assert_eq!(&ready[4][14..23], "        9");

    let workspace = Workspace::new();
    let confirmed = workspace.run("TEXT:4\nRIGHT\n+\nLEFT\nENTER", None);
    assert!(confirmed[0].starts_with("B1: +A1"));
    let cancelled = workspace.run("RIGHT\n+\nLEFT\nESC", None);
    assert!(cancelled[0].starts_with("B1:"));
    assert!(cancelled[0].ends_with("READY"));
}

#[test]
fn range_copy_and_move_shift_only_relative_references_on_copy() {
    let workspace = Workspace::new();
    let lines = workspace.run(
        concat!(
            "TEXT:2\nRIGHT\nTEXT:+A1+$A$1\nENTER\n",
            "HOME\nDOWN\nTEXT:3\nRIGHT\nTEXT:+A2+$A$1\nENTER\n",
            "TEXT:/cA1..B2\nENTER\nTEXT:C1\nENTER\nRIGHT\n",
        ),
        None,
    );
    assert!(lines[0].starts_with("D1: +C1+$A$1"));
    assert_eq!(&lines[4][5..41], "        2        4        2        4");
    assert_eq!(&lines[5][5..41], "        3        5        3        5");

    let lines = workspace.run(
        concat!(
            "TEXT:2\nRIGHT\nTEXT:+A1+$A$1\nENTER\n",
            "HOME\nSHIFT+RIGHT\nTEXT:/mB1\nENTER\nRIGHT",
        ),
        None,
    );
    assert!(lines[0].starts_with("C1: +A1+$A$1"));
    assert_eq!(&lines[4][5..32], "                 2        0");
}

#[test]
fn range_menu_formats_aligns_and_erases_rectangles() {
    let workspace = Workspace::new();
    let inputs = concat!(
        "TEXT:1.25\nRIGHT\nTEXT:2.5\nENTER\n",
        "HOME\nDOWN\nTEXT:alpha\nRIGHT\nTEXT:beta\nENTER\n"
    );
    let lines = workspace.run(
        &format!("{inputs}TEXT:/r.A1..B1\nENTER\nTEXT:fc\nENTER\nTEXT:/r.A2..B2\nENTER\nTEXT:lr"),
        None,
    );
    assert_eq!(&lines[4][5..23], "    $1.25    $2.50");
    assert_eq!(&lines[5][5..23], "    alpha     beta");

    let lines = workspace.run(&format!("{inputs}TEXT:/r.A1..B2\nENTER\nE"), None);
    assert!(lines[4][5..23].trim().is_empty());
    assert!(lines[5][5..23].trim().is_empty());
}

#[test]
fn data_sort_orders_rows_and_recalculates_formulas_in_both_directions() {
    let workspace = Workspace::new();
    let input = concat!(
        "RIGHT\nRIGHT\nRIGHT\nTEXT:+B2\nENTER\nHOME\nDOWN\n",
        "TEXT:3\nRIGHT\nTEXT:30\nRIGHT\nTEXT:+A2+B2\nENTER\n",
        "DOWN\nLEFT\nLEFT\nTEXT:1\nRIGHT\nTEXT:10\nRIGHT\nTEXT:+A3+B3\nENTER\n",
        "DOWN\nLEFT\nLEFT\nTEXT:4\nRIGHT\nTEXT:40\nRIGHT\nTEXT:+A4+B4\nENTER\n",
        "DOWN\nLEFT\nLEFT\nTEXT:2\nRIGHT\nTEXT:20\nRIGHT\nTEXT:+A5+B5\nENTER\n",
        "HOME\nTEXT:/dsdA2..C5\nENTER\nTEXT:pa\nENTER\n",
    );
    let ascending = workspace.run(&format!("{input}A\nG"), None);
    assert_eq!(&ascending[4][32..41], "       10");
    assert_eq!(&ascending[5][5..32], "        1       10       11");
    assert_eq!(&ascending[6][5..32], "        2       20       22");
    assert_eq!(&ascending[7][5..32], "        3       30       33");
    assert_eq!(&ascending[8][5..32], "        4       40       44");

    let descending = workspace.run(&format!("{input}D\nG"), None);
    assert_eq!(&descending[4][32..41], "       40");
    assert_eq!(&descending[5][5..32], "        4       40       44");
    assert_eq!(&descending[8][5..32], "        1       10       11");

    let reset = workspace.run(&format!("{input}D\nR\nG"), None);
    assert!(reset[0].ends_with("ERROR"));
    assert!(reset[24].contains("Set Data-Range before sorting"));
}

fn replay_sheet(entries: &[(&str, &str)], script: &str) -> HeadlessBackend {
    let mut sheet = Sheet::default();
    for &(address, text) in entries {
        sheet.enter(Address::parse(address).unwrap(), text).unwrap();
    }
    let mut backend = HeadlessBackend::with_keys(parse_scripted_keys(script).unwrap());
    Session::new(sheet, None).run(&mut backend).unwrap();
    backend
}

#[test]
fn stage_5i_data_sort_secondary_key_breaks_primary_ties() {
    let backend = replay_sheet(
        &[
            ("A1", "east"),
            ("B1", "2"),
            ("C1", "+B1*10"),
            ("A2", "west"),
            ("B2", "9"),
            ("C2", "+B2*10"),
            ("A3", "east"),
            ("B3", "4"),
            ("C3", "+B3*10"),
            ("D1", "+C1"),
        ],
        "TEXT:/dsdA1..C3\nENTER\nTEXT:pA1 A\nENTER\nTEXT:sB2\nENTER\nD\nG\nRIGHT\nRIGHT",
    );
    let lines = backend.last_frame().unwrap().render_text_lines();
    assert!(lines[0].starts_with("C1: +B1*10"));
    assert_eq!(&lines[4][5..41], "east             4       40       40");
    assert_eq!(&lines[5][5..32], "east             2       20");
    assert_eq!(&lines[6][5..32], "west             9       90");
}

#[test]
fn stage_5i_range_value_copies_static_numeric_and_text_results() {
    let backend = replay_sheet(
        &[
            ("A1", "3"),
            ("B1", "+A1*2"),
            ("C1", "+\"n=\"&@STRING(A1,0)"),
        ],
        "SHIFT+RIGHT\nSHIFT+RIGHT\nTEXT:/rv\nENTER\nTEXT:E1\nENTER\nHOME\nTEXT:8\nENTER\nRIGHT\nRIGHT\nRIGHT\nRIGHT\nRIGHT",
    );
    let lines = backend.last_frame().unwrap().render_text_lines();
    assert!(lines[0].starts_with("F1: 6"));
    assert_eq!(&lines[4][5..32], "        8       16n=8      ");
    assert_eq!(&lines[4][41..68], "        3        6n=3      ");
}

#[test]
fn stage_5i_range_transpose_copies_a_rectangle_by_value() {
    let backend = replay_sheet(
        &[
            ("A1", "North"),
            ("B1", "2"),
            ("C1", "+B1*3"),
            ("A2", "South"),
            ("C2", "5"),
        ],
        "TEXT:/rtA1..C2\nENTER\nTEXT:E2\nENTER\nHOME\nRIGHT\nTEXT:7\nENTER",
    );
    let lines = backend.last_frame().unwrap().render_text_lines();
    assert_eq!(&lines[4][23..32], "       21");
    assert_eq!(&lines[5][41..59], "North    South    ");
    assert_eq!(&lines[6][41..59], "        2         ");
    assert_eq!(&lines[7][41..59], "        6        5");
}

#[test]
fn stage_5i_data_table_one_uses_all_headers_and_restores_input() {
    let backend = replay_sheet(
        &[
            ("B1", "+E1*E1"),
            ("C1", "+E1+10"),
            ("A2", "2"),
            ("A3", "4"),
            ("E1", "9"),
        ],
        "TEXT:/dt1A1..C3\nENTER\nTEXT:E1\nENTER",
    );
    let lines = backend.last_frame().unwrap().render_text_lines();
    assert!(lines[0].ends_with("READY"));
    assert!(lines[24].contains("Calculated data table"));
    assert_eq!(&lines[4][14..50], "       81       19                 9");
    assert_eq!(&lines[5][5..32], "        2        4       12");
    assert_eq!(&lines[6][5..32], "        4       16       14");
}

#[test]
fn stage_5i_graph_menu_titles_and_f10_show_the_same_dos_preview() {
    let backend = replay_sheet(
        &[
            ("A1", "Jan"),
            ("A2", "Feb"),
            ("A3", "Mar"),
            ("B1", "2"),
            ("B2", "-3"),
            ("B3", "4"),
            ("C1", "3"),
            ("C2", "2"),
            ("C3", "+B3+1"),
        ],
        concat!(
            "TEXT:/gtbxA1..A3\nENTER\nTEXT:aB1..B3\nENTER\nTEXT:bC1..C3\nENTER\n",
            "TEXT:otfQuarterly sales\nENTER\nTEXT:sPlan and actual\nENTER\nTEXT:xQuarter\nENTER\n",
            "TEXT:yRevenue\nENTER\nTEXT:qqv\nRIGHT\nF10\nTEXT:z\nTEXT:/grv\nESC"
        ),
    );
    let previews: Vec<_> = backend
        .frames()
        .iter()
        .map(|frame| (frame, frame.render_text_lines()))
        .filter(|(_, lines)| lines[0].starts_with('╔'))
        .collect();
    let [(first_frame, first), (_, shortcut), (_, reset)] = previews.as_slice() else {
        panic!("expected graph menu, F10, and reset preview frames");
    };
    assert_eq!(first, shortcut);
    assert_eq!(first.len(), ROWS);
    assert!(first.iter().all(|line| line.chars().count() == COLS));
    assert!(first[0].contains("Bar"));
    assert!(first[1].contains("Quarterly sales"));
    assert!(first[2].contains("Plan and actual"));
    assert!(first[3].contains("Revenue"));
    assert!(first[4..18].iter().any(|line| line.contains('█')));
    assert!(first[4..18].iter().any(|line| line.contains('▓')));
    assert!(first[19].contains("Jan") && first[19].contains("Mar"));
    assert!(first[20].contains("Quarter"));
    assert!(first[23].contains("Press any key"));
    assert!(first[24].ends_with('╝'));
    assert!(!first_frame.cursor().2);
    assert!(reset[0].contains("Line"));
    assert!(reset[12].contains("Set a numeric data range"));
    assert!(!reset[1].contains("Quarterly sales"));
    let ready = backend.last_frame().unwrap().render_text_lines();
    assert!(ready[0].starts_with("A1: 'Jan") && ready[0].ends_with("READY"));
}

#[test]
fn stage_5i_graph_type_and_series_menus_switch_the_preview() {
    let backend = replay_sheet(
        &[
            ("A1", "2"),
            ("A2", "6"),
            ("B1", "4"),
            ("B2", "2"),
            ("C1", "1"),
            ("C2", "3"),
        ],
        concat!(
            "TEXT:/gtlxA1..A2\nENTER\nTEXT:aB1..B2\nENTER\nTEXT:fC1..C2\nENTER\n",
            "V\nESC\nTEXT:/gtxv\nESC\nTEXT:/gtsv\nESC\nTEXT:/gtpv"
        ),
    );
    let previews: Vec<_> = backend
        .frames()
        .iter()
        .map(|frame| frame.render_text_lines())
        .filter(|lines| lines[0].starts_with('╔'))
        .collect();
    let [line, xy, stacked, pie] = previews.as_slice() else {
        panic!("expected four previews from the graph type menu");
    };
    assert!(line[0].contains("Line") && line[21].contains("+ F"));
    assert!(xy[0].contains("XY") && xy[19].contains('2') && xy[19].contains('6'));
    assert!(stacked[0].contains("Stacked-Bar"));
    assert!(stacked[4..18].iter().any(|row| row.contains("++++")));
    assert!(pie[0].contains("Pie") && pie[4].contains("66.7%"));
}

#[test]
fn file_save_writes_cp437_labels_numbers_and_formatted_blanks() {
    let workspace = Workspace::new();
    let lines = workspace.run(
        concat!(
            "TEXT:1.25\nRIGHT\nTEXT:^Café\nENTER\n",
            "RIGHT\nTEXT:/rfp\nTEXT:3\nENTER\n",
            "TEXT:/fs\nTEXT:typed\nENTER",
        ),
        None,
    );
    assert_eq!(lines[24].trim_end(), "typed.wk1  Saved");
    let bytes = fs::read(workspace.0.join("typed.wk1")).unwrap();
    let workbook = Worksheet::parse(&bytes).unwrap();
    assert_eq!(workbook.cells().len(), 2);
    assert_eq!(
        workbook.cells()[0].value,
        Value::Number {
            bits: 1.25_f64.to_bits()
        }
    );
    assert_eq!(workbook.cells()[1].format, 0x75);
    assert_eq!(
        workbook.cells()[1].value,
        Value::Label {
            prefix: b'^',
            bytes: b"Caf\x82"
        }
    );
    assert_eq!(
        &bytes[bytes.len() - 13..],
        &[0x0c, 0, 5, 0, 0x33, 2, 0, 0, 0, 1, 0, 0, 0]
    );

    let lines = workspace.run("RIGHT\nRIGHT\nTEXT:.5\nENTER", Some("typed.wk1"));
    assert!(lines[0].starts_with("C1: (P3) 0.5"));
    assert_eq!(
        lines[4].chars().skip(23).take(9).collect::<String>(),
        "  50.000%"
    );
    assert!(
        Sheet::default()
            .save(&workspace.0.join("typed.wk1"), false)
            .is_err()
    );
    assert_eq!(fs::read(workspace.0.join("typed.wk1")).unwrap(), bytes);
}

#[test]
fn string_formulas_recalculate_in_the_grid_and_round_trip_through_file_save() {
    let workspace = Workspace::new();
    let setup = concat!(
        "TEXT:/wcs\nTEXT:12\nENTER\n",
        "TEXT:plum\nRIGHT\nTEXT:12.5\nENTER\nHOME\nDOWN\n",
        "TEXT:+\"Item: \"&A1\nDOWN\nTEXT:@UPPER(A1)&\"!\"\nDOWN\n",
        "TEXT:@MID(A1,0,2)\nDOWN\nTEXT:@STRING(B1,2)\nDOWN\n",
        "TEXT:@VALUE(A5)\nDOWN\nTEXT:@IF(B1>1,A3,\"low\")\nENTER\n",
    );
    let column = |line: &str| line.chars().skip(5).take(12).collect::<String>();
    let before = workspace.run(setup, None);
    assert_eq!(column(&before[5]), "Item: plum  ");
    assert_eq!(column(&before[10]), "PLUM!       ");
    let after = workspace.run(
        &format!("{setup}HOME\nTEXT:café\nRIGHT\nTEXT:.5\nENTER\nHOME\nDOWN\nTEXT:/fs\nTEXT:strings\nENTER"),
        None,
    );
    assert!(after[0].starts_with("A2: +\"Item: \"&A1"));
    assert_eq!(column(&after[5]), "Item: café  ");
    assert_eq!(column(&after[6]), "CAFÉ!       ");
    assert_eq!(column(&after[7]), "ca          ");
    assert_eq!(column(&after[8]), "0.50        ");
    assert_eq!(column(&after[9]), "         0.5");
    assert_eq!(column(&after[10]), "low         ");
    assert_eq!(after[24].trim_end(), "strings.wk1  Saved");

    let bytes = fs::read(workspace.0.join("strings.wk1")).unwrap();
    let worksheet = Worksheet::parse(&bytes).unwrap();
    assert_eq!(worksheet.formula_text(2), Some(b"Item: caf\x82".as_slice()));
    assert_eq!(
        worksheet.cells()[2].value,
        Value::Formula {
            cached_bits: 0x7ff0_0000_0000_0000,
            tokens: b"\x06Item: \0\x17\x01\0\x80\xff\xbf\x16\x03",
        }
    );
    let mut string_records = Vec::new();
    let mut previous = None;
    let mut rest = bytes.as_slice();
    while let [lo, hi, len_lo, len_hi, tail @ ..] = rest {
        let opcode = u16::from_le_bytes([*lo, *hi]);
        let (payload, next) = tail.split_at(usize::from(u16::from_le_bytes([*len_lo, *len_hi])));
        if opcode == 0x21 {
            let (prev_opcode, prev_payload): (u16, &[u8]) = previous.unwrap();
            assert_eq!(prev_opcode, 0x10);
            assert_eq!(payload[..5], prev_payload[..5]);
            string_records.push(&payload[5..]);
        }
        previous = Some((opcode, payload));
        rest = next;
    }
    assert_eq!(
        string_records,
        [
            b"Item: caf\x82\0".as_slice(),
            b"CAF\x90!\0",
            b"ca\0",
            b"0.50\0",
            b"low\0"
        ]
    );
    let output = Command::new(EXE)
        .current_dir(&workspace.0)
        .args(["wk1", "cells", "strings.wk1"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("2\t1\t71\tformula\t\tItem: caf\\x82\n")
    );
    let reopened = workspace.run("DOWN\nF2", Some("strings.wk1"));
    assert_eq!(reopened[1].trim_end(), "+\"Item: \"&A1");
    assert_eq!(column(&reopened[5]), "Item: café  ");
    let changed = workspace.run("TEXT:lime\nRIGHT\nTEXT:2\nENTER", Some("strings.wk1"));
    assert_eq!(column(&changed[5]), "Item: lime  ");
    assert_eq!(column(&changed[10]), "LIME!       ");
}

#[test]
fn print_file_exports_a_formatted_range_and_returns_to_ready() {
    let workspace = Workspace::new();
    let sheet = concat!(
        "TEXT:/wcs\nTEXT:8\nENTER\nTEXT:^Tea\nRIGHT\nTEXT:12.5\nENTER\n",
        "TEXT:/rff\nTEXT:2\nENTER\nRIGHT\nTEXT:+\"Ready\"\nENTER\n",
        "HOME\nDOWN\nTEXT:\"Pie\nRIGHT\nTEXT:7\nENTER\n",
    );
    let settings = concat!(
        "R\nTEXT:A1..C2\nENTER\n",
        "TEXT:oh\nTEXT:Left|Report|Page #\nENTER\n",
        "F\nTEXT:Footer||Done\nENTER\n",
        "TEXT:ml\nTEXT:1\nENTER\nR\nTEXT:32\nENTER\n",
        "T\nTEXT:1\nENTER\nB\nTEXT:1\nENTER\nP\nTEXT:10\nENTER\n",
        "TEXT:qqg\n",
    );
    let line = workspace.run(
        &format!("{sheet}TEXT:/pf\nTEXT:report\nENTER\n{settings}"),
        None,
    );
    assert_eq!(line[1].trim_end(), "Range  Options  Clear  Go  Quit");
    assert_eq!(line[24].trim_end(), "Untitled  Printed report.prn");
    let expected = concat!(
        "\r\n Left        Report       Page 1\r\n\r\n\r\n",
        "   Tea       12.50Ready\r\n      Pie        7\r\n",
        "\r\n\r\n Footer                     Done\r\n\r\n",
    );
    assert_eq!(
        fs::read(workspace.0.join("report.prn")).unwrap(),
        expected.as_bytes()
    );
    let line = workspace.run(
        &format!("{sheet}TEXT:/pf\nTEXT:report.txt\nENTER\n{settings}Q"),
        None,
    );
    assert!(line[0].ends_with("READY"));
    assert_eq!(
        fs::read(workspace.0.join("report.txt")).unwrap(),
        expected.as_bytes()
    );
}

#[test]
fn print_file_checks_scope_confirmation_and_atomic_replacement() {
    let workspace = Workspace::new();
    workspace.write("report.prn", b"Existing report");
    for name in ["../report", "/report", "sub/report", "C:\\report"] {
        let lines = workspace.run(&format!("TEXT:/pf\nTEXT:{name}\nENTER"), None);
        assert!(lines[24].contains("Enter a report filename in the working directory"));
    }
    let confirm = "TEXT:/pf\nTEXT:report\nENTER\n";
    let lines = workspace.run(confirm, None);
    assert_eq!(lines[1].trim_end(), "Cancel  Replace");
    workspace.run(&format!("{confirm}C"), None);
    assert_eq!(
        fs::read(workspace.0.join("report.prn")).unwrap(),
        b"Existing report"
    );

    let replace = format!("{confirm}R\nR\nTEXT:A1\nENTER\nG");
    let lines = workspace.run(&format!("TEXT:漢\nENTER\n{replace}"), None);
    assert!(lines[24].contains("Report contains text outside CP437"));
    assert_eq!(
        fs::read(workspace.0.join("report.prn")).unwrap(),
        b"Existing report"
    );
    workspace.run(&format!("TEXT:Café\nENTER\n{replace}"), None);
    let report = fs::read(workspace.0.join("report.prn")).unwrap();
    assert!(report.windows(8).any(|line| line == b"    Caf\x82"));
    assert_eq!(fs::read_dir(&workspace.0).unwrap().count(), 2);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("report.prn", workspace.0.join("link.prn")).unwrap();
        let lines = workspace.run("TEXT:/pf\nTEXT:link\nENTER", None);
        assert!(lines[24].contains("The report filename must identify a regular file"));
        assert_eq!(fs::read(workspace.0.join("report.prn")).unwrap(), report);
    }
}

#[test]
fn print_file_clear_resets_range_and_format_independently() {
    let workspace = Workspace::new();
    let script = concat!(
        "TEXT:Tea\nENTER\nTEXT:/pf\nTEXT:report\nENTER\n",
        "R\nTEXT:A1\nENTER\nTEXT:oh\nTEXT:Header\nENTER\n",
        "TEXT:ml\nTEXT:0\nENTER\nTEXT:qq",
    );
    let lines = workspace.run(&format!("{script}\nTEXT:crg"), None);
    assert!(lines[24].contains("Set Range before printing"));
    assert!(!workspace.0.join("report.prn").exists());
    workspace.run(&format!("{script}\nTEXT:cfg"), None);
    let report = fs::read_to_string(workspace.0.join("report.prn")).unwrap();
    assert_eq!(report.lines().nth(2), Some("    Header"));
    assert_eq!(report.lines().nth(5), Some("    Tea"));
    let script = script.replace("TEXT:report", "TEXT:cleared");
    workspace.run(&format!("{script}\nTEXT:car\nTEXT:A1\nENTER\nG"), None);
    let cleared = fs::read_to_string(workspace.0.join("cleared.prn")).unwrap();
    assert_eq!(cleared.lines().nth(2), Some(""));
    assert_eq!(cleared.lines().nth(5), Some("    Tea"));
}

#[test]
fn stage_8f_print_file_repeats_and_clears_page_borders() {
    let workspace = Workspace::new();
    let script = concat!(
        "TEXT:/wgc\nTEXT:6\nENTER\n",
        "TEXT:Corner\nRIGHT\nTEXT:First\nRIGHT\nTEXT:Second\nENTER\n",
        "HOME\nDOWN\nTEXT:R2\nRIGHT\nTEXT:X2\nRIGHT\nTEXT:Y2\nENTER\n",
        "HOME\nDOWN\nDOWN\nTEXT:R3\nRIGHT\nTEXT:X3\nRIGHT\nTEXT:Y3\nENTER\n",
        "TEXT:/pf\nTEXT:report\nENTER\nR\nTEXT:B2..C3\nENTER\n",
        "TEXT:oh\nTEXT:L|#|R\nENTER\nF\nTEXT:||#\nENTER\n",
        "TEXT:mnr\nTEXT:12\nENTER\nTEXT:qp\nTEXT:8\nENTER\n",
        "TEXT:bc\nTEXT:A\nENTER\nR\nTEXT:1\nENTER\nTEXT:qqg",
    );
    let screen = workspace.run(script, None);
    assert!(screen[24].contains("Printed report.prn"), "{}", screen[24]);
    let report = fs::read_to_string(workspace.0.join("report.prn")).unwrap();
    let lines = report.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 32);
    for (page, (border, data)) in [
        ("CornerFirst", "R2    X2"),
        ("CornerFirst", "R3    X3"),
        ("CornerSecond", "R2    Y2"),
        ("CornerSecond", "R3    Y3"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(lines[8 * page], format!("L    {}     R", page + 1));
        assert_eq!(lines[8 * page + 3], border);
        assert_eq!(lines[8 * page + 4], data);
        assert_eq!(lines[8 * page + 7], format!("{:>12}", page + 1));
    }

    let script = script.replace("TEXT:report", "TEXT:cleared");
    workspace.run(&format!("{script}\nTEXT:cbg"), None);
    let cleared = fs::read_to_string(workspace.0.join("cleared.prn")).unwrap();
    assert_eq!(cleared.lines().count(), 8);
    assert_eq!(cleared.lines().nth(3), Some("X2    Y2"));
    assert_eq!(cleared.lines().nth(4), Some("X3    Y3"));
}

#[test]
fn stage_8f_print_file_combines_and_switches_other_modes() {
    let workspace = Workspace::new();
    let script = concat!(
        "TEXT:12.5\nENTER\nTEXT:/rfc\nTEXT:2\nENTER\n",
        "RIGHT\nTEXT:+A1*2\nENTER\nHOME\nDOWN\nTEXT:^Tea\nENTER\n",
        "TEXT:/pf\nTEXT:raw\nENTER\nR\nTEXT:A1..B2\nENTER\n",
        "TEXT:oh\nTEXT:Inventory #\nENTER\nF\nTEXT:||End #\nENTER\n",
        "TEXT:mnqo\n",
    );
    let options = workspace.run(script, None);
    assert_eq!(
        options[1].trim_end(),
        "As-Displayed  Cell-Formulas  Formatted  Unformatted  Quit"
    );
    let screen = workspace.run(
        &format!(
            "{script}TEXT:couqgq/pf\nTEXT:values\nENTER\nTEXT:ooaqgq/pf\nTEXT:paged\nENTER\nTEXT:oocofqg"
        ),
        None,
    );
    assert!(screen[24].contains("Printed paged.prn"));
    assert_eq!(
        fs::read(workspace.0.join("raw.prn")).unwrap(),
        b"A1: [C2] U 12.5\r\nB1: [G] U +A1*2\r\nA2: [G] U ^Tea\r\n"
    );
    assert_eq!(
        fs::read(workspace.0.join("values.prn")).unwrap(),
        b"   $12.50       25\r\n   Tea\r\n"
    );
    let paged = fs::read_to_string(workspace.0.join("paged.prn")).unwrap();
    assert_eq!(paged.lines().count(), 66);
    assert_eq!(paged.lines().next(), Some("Inventory 1"));
    assert_eq!(paged.lines().nth(4), Some("B1: [G] U +A1*2"));
    assert!(paged.lines().last().unwrap().ends_with("End 1"));
}

#[test]
fn range_names_and_named_formulas_survive_file_save_and_retrieve() {
    let workspace = Workspace::new();
    let lines = workspace.run(
        concat!(
            "TEXT:2\nDOWN\nTEXT:3\nDOWN\nTEXT:4\nENTER\nHOME\nRIGHT\n",
            "TEXT:/rnc\nTEXT:sales\nENTER\nTEXT:A1..A3\nENTER\n",
            "TEXT:@SUM(SaLeS)\nENTER\n",
            "TEXT:/rnc\nTEXT:tax_rate\nENTER\nTEXT:A2\nENTER\n",
            "DOWN\nTEXT:+TAX_RATE*A1\nENTER\n",
            "TEXT:/fs\nTEXT:names\nENTER\n",
            "TEXT:/fr\nENTER\nRIGHT\nF2",
        ),
        None,
    );
    assert_eq!(lines[1].trim_end(), "@SUM(SALES)");
    assert_eq!(&lines[4][14..23], "        9");
    assert_eq!(&lines[5][14..23], "        6");
    let bytes = fs::read(workspace.0.join("names.wk1")).unwrap();
    let record = b"\x0b\0\x18\0SALES\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x02\0";
    assert!(bytes.windows(record.len()).any(|window| window == record));

    let lines = workspace.run(
        concat!(
            "TEXT:/rnc\nTEXT:SALES\nENTER\nTEXT:A2..A3\nENTER\n",
            "TEXT:8\nENTER\n",
            "TEXT:/rnd\nTEXT:TAX_RATE\nENTER"
        ),
        Some("names.wk1"),
    );
    assert_eq!(&lines[4][14..23], "        7");
    assert_eq!(&lines[5][14..23], "      ERR");

    let lines = workspace.run("TEXT:/rnr", Some("names.wk1"));
    assert_eq!(&lines[4][14..23], "      ERR");
}

#[test]
fn range_name_labels_uses_each_of_the_four_directions() {
    let workspace = Workspace::new();
    for (direction, name, target) in [
        ("R", "SALES", "C2"),
        ("D", "SALES", "B3"),
        ("L", "SALES", "A2"),
        ("U", "SALES", "B1"),
    ] {
        let lines = workspace.run(
            &format!(
                "DOWN\nRIGHT\nTEXT:{name}\nENTER\nTEXT:/rnl{direction}\nENTER\nTEXT:/fs\nTEXT:{direction}\nENTER"
            ),
            None,
        );
        assert!(lines[24].contains("Saved"));
        let sheet = Sheet::load(&workspace.0.join(format!("{direction}.wk1"))).unwrap();
        assert_eq!(
            sheet.named_range(name),
            heritage_lotus123::sheet::CellRange::parse(target)
        );
    }
}

#[test]
fn worksheet_macro_dispatches_keys_and_branches_through_named_cells_after_retrieve() {
    let workspace = Workspace::new();
    let lines = workspace.run(
        concat!(
            "RIGHT\nRIGHT\n",
            "TEXT:'{HOME}{LET A1,2}{IF A1>5}{LET A1,999}\nDOWN\n",
            "TEXT:'{IF A1=2}{BRANCH GO_ROW}{LET A1,888}\nDOWN\n",
            "TEXT:'{LET A1,777}{QUIT}\nDOWN\n",
            "TEXT:'{LET A1,A1*3}{RIGHT}+A1*2~{CALC}{QUIT}\nDOWN\n",
            "TEXT:'{LET A1,666}\nENTER\n",
            "TEXT:/rnc\nTEXT:\\A\nENTER\nTEXT:C1\nENTER\n",
            "TEXT:/rnc\nTEXT:GO_ROW\nENTER\nTEXT:C4\nENTER\n",
            "TEXT:/fs\nTEXT:macro\nENTER\nTEXT:/fr\nENTER\n",
            "ALT+A",
        ),
        None,
    );
    assert!(lines[0].starts_with("B1: +A1*2"));
    assert_eq!(&lines[4][5..23], "        6       12");
    assert_eq!(lines[24].trim_end(), "macro.wk1  CALC");
}

#[test]
fn worksheet_macro_prompts_recover_from_invalid_input_and_can_be_cancelled() {
    let workspace = Workspace::new();
    let source = concat!(
        "RIGHT\nRIGHT\n",
        "TEXT:'{GETNUMBER \"How many?\", A1}{GETLABEL \"Item, please\", B1}{BLANK A1}{QUIT}\nENTER\n",
        "TEXT:/rnc\nTEXT:\\P\nENTER\nTEXT:C1\nENTER\nALT+P\n",
    );
    let lines = workspace.run(source, None);
    assert_eq!(lines[2].trim_end(), "How many?");
    let lines = workspace.run(&format!("{source}TEXT:bad\nENTER"), None);
    assert!(lines[0].ends_with("ERROR"));
    assert!(lines[24].contains("Enter a finite number"));
    let lines = workspace.run(&format!("{source}TEXT:42\nENTER"), None);
    assert_eq!(lines[2].trim_end(), "Item, please");
    assert_eq!(&lines[4][5..14], "       42");
    let lines = workspace.run(&format!("{source}TEXT:42\nENTER\nESC\nF9"), None);
    assert!(lines[0].ends_with("READY"));
    assert_eq!(&lines[4][5..23], "       42         ");
    let lines = workspace.run(&format!("{source}TEXT:42\nENTER\nTEXT:pears\nENTER"), None);
    assert_eq!(&lines[4][5..23], "         pears    ");
}

#[test]
fn worksheet_macro_stops_cycles_and_accepts_keys_after_the_error() {
    let workspace = Workspace::new();
    let source = concat!(
        "TEXT:'{BRANCH A1}\nENTER\n",
        "TEXT:/rnc\nTEXT:\\Z\nENTER\nTEXT:A1\nENTER\nALT+Z\n",
    );
    let lines = workspace.run(source, None);
    assert!(lines[0].ends_with("ERROR"));
    assert!(lines[24].contains("Macro step limit (10000) exceeded"));
    let lines = workspace.run(&format!("{source}ESC\nRIGHT\nTEXT:7\nENTER"), None);
    assert!(lines[0].starts_with("B1: 7"));
    assert!(lines[0].ends_with("READY"));
}

#[test]
fn worksheet_macro_reuses_edit_navigation_and_slash_menu_keys() {
    let workspace = Workspace::new();
    let lines = workspace.run(
        concat!(
            "RIGHT\nRIGHT\n",
            "TEXT:'{HOME}10~{EDIT}{BS}2~{DOWN}{RIGHT}8~{DEL}{UP}{LEFT}{PGDN}{PGUP}/r.A2..B2~e{ESC}\nDOWN\n",
            "TEXT:123\nDOWN\nTEXT:'{LET A1,999}\nENTER\n",
            "TEXT:/rnc\nTEXT:\\K\nENTER\nTEXT:C1\nENTER\nALT+K",
        ),
        None,
    );
    assert_eq!(&lines[4][5..14], "       12");
    assert_eq!(&lines[5][5..23], "                  ");
    assert!(lines[0].ends_with("READY"));
}

#[test]
fn data_fill_uses_defaults_and_recalculates_after_inclusive_descending_fill() {
    let workspace = Workspace::new();
    let lines = workspace.run("TEXT:/df\nTEXT:A1..B3\nENTER\nENTER\nENTER\nENTER", None);
    assert_eq!(&lines[4][5..23], "        0        1");
    assert_eq!(&lines[5][5..23], "        2        3");
    assert_eq!(&lines[6][5..23], "        4        5");

    let lines = workspace.run(
        concat!(
            "RIGHT\nRIGHT\nTEXT:@SUM(A1..B3)\nENTER\n",
            "TEXT:/df\nTEXT:A1..B3\nENTER\nTEXT:8\nENTER\nTEXT:-2\nENTER\nTEXT:2\nENTER",
        ),
        None,
    );
    assert_eq!(&lines[4][5..32], "        8        6       20");
    assert_eq!(&lines[5][5..23], "        4        2");
    assert_eq!(&lines[6][5..23], "                  ");
}

#[test]
fn data_query_extracts_selected_columns_and_find_steps_through_and_or_matches() {
    let workspace = Workspace::new();
    let sheet = concat!(
        "TEXT:Item\nRIGHT\nTEXT:Zone\nRIGHT\nTEXT:Total\nENTER\n",
        "DOWN\nLEFT\nLEFT\nTEXT:Apple\nRIGHT\nTEXT:East\nRIGHT\nTEXT:125\nENTER\n",
        "DOWN\nLEFT\nLEFT\nTEXT:Banana\nRIGHT\nTEXT:East\nRIGHT\nTEXT:30\nENTER\n",
        "DOWN\nLEFT\nLEFT\nTEXT:Cherry\nRIGHT\nTEXT:West\nRIGHT\nTEXT:120\nENTER\n",
        "DOWN\nLEFT\nLEFT\nTEXT:Date\nRIGHT\nTEXT:West\nRIGHT\nTEXT:+100+40\nENTER\n",
        "HOME\nRIGHT\nRIGHT\nRIGHT\nTEXT:Zone\nRIGHT\nTEXT:Total\nRIGHT\n",
        "TEXT:Total\nRIGHT\nTEXT:Item\nRIGHT\nTEXT:@SUM(F2..F5)\nENTER\n",
        "DOWN\nLEFT\nTEXT:Old\nLEFT\nTEXT:999\nLEFT\nTEXT:>100\nLEFT\nTEXT:East\nENTER\n",
        "DOWN\nTEXT:West\nRIGHT\nTEXT:'>=140\nENTER\n",
        "DOWN\nRIGHT\nTEXT:999\nRIGHT\nTEXT:Stale\nENTER\n",
        "TEXT:/dqi\nTEXT:A1..C5\nENTER\n",
        "C\nTEXT:D1..E3\nENTER\nO\nTEXT:F1..G1\nENTER\n",
    );
    let lines = workspace.run(&format!("{sheet}E"), None);
    assert_eq!(&lines[5][50..68], "      125Apple    ");
    assert_eq!(&lines[6][50..68], "      140Date     ");
    assert_eq!(&lines[7][50..68], "                  ");
    assert_eq!(&lines[4][68..77], "      265");
    assert!(lines[24].contains("Extracted 2 records"));

    let lines = workspace.run(&format!("{sheet}F"), None);
    assert!(lines[0].starts_with("A2: 'Apple"));
    assert!(lines[0].ends_with("FIND"));
    let lines = workspace.run(&format!("{sheet}F\nDOWN\nDOWN"), None);
    assert!(lines[0].starts_with("A5: 'Date"));
    assert!(lines[24].contains("Match 2 of 2"));
    let lines = workspace.run(&format!("{sheet}F\nDOWN\nUP\nENTER"), None);
    assert!(lines[0].starts_with("A2: 'Apple"));
    assert!(lines[0].ends_with("MENU"));
    let lines = workspace.run(&format!("{sheet}F\nESC\nR\nF"), None);
    assert!(lines[24].contains("Set Input before querying"));
    let lines = workspace.run(&format!("{sheet}F\nESC\nQ"), None);
    assert!(lines[0].ends_with("READY"));
}

#[test]
fn stage_4f_worksheet_titles_pin_both_axes_until_cleared() {
    let workspace = Workspace::new();
    let session = concat!(
        "TEXT:Corner\nRIGHT\nTEXT:Header\nDOWN\nLEFT\nTEXT:Row\nRIGHT\n",
        "TEXT:/wtb\nPGDN\nTAB",
    );
    let pinned = workspace.run(session, None);
    assert!(pinned[0].starts_with("I21:"));
    assert_eq!(&pinned[4][..4], "   1");
    assert!(pinned[4][5..14].starts_with("Corner"));
    assert_eq!(&pinned[5][..4], "  21");
    assert_eq!(pinned[3][5..14].trim(), "A");
    assert_eq!(pinned[3][14..23].trim(), "I");

    let cleared = workspace.run(&format!("{session}\nTEXT:/wtc"), None);
    assert_eq!(&cleared[4][..4], "  21");
    assert_eq!(cleared[3][5..14].trim(), "I");
}

#[test]
fn stage_4f_worksheet_titles_support_each_axis_and_retrieve() {
    let workspace = Workspace::new();
    let horizontal = workspace.run("DOWN\nRIGHT\nTEXT:/wth\nPGDN\nTAB", None);
    assert_eq!(&horizontal[4][..4], "   1");
    assert_eq!(horizontal[3][5..14].trim(), "I");

    let vertical = workspace.run("DOWN\nRIGHT\nTEXT:/wtv\nPGDN\nTAB", None);
    assert_eq!(&vertical[4][..4], "  21");
    assert_eq!(vertical[3][5..14].trim(), "A");

    workspace.run(
        concat!(
            "TAB\nPGDN\nRIGHT\nDOWN\nTEXT:/wtb\n",
            "TEXT:/fs\nTEXT:titles\nENTER"
        ),
        None,
    );
    let retrieved = workspace.run("PGDN\nTAB", Some("titles.wk1"));
    assert_eq!(&retrieved[4][..4], "  21");
    assert_eq!(&retrieved[5][..4], "  41");
    assert_eq!(retrieved[3][5..14].trim(), "I");
    assert_eq!(retrieved[3][14..23].trim(), "Q");
}

#[test]
fn stage_8f_horizontal_window_syncs_columns_and_clears_to_the_active_pane() {
    let workspace = Workspace::new();
    let split = "DOWN\nDOWN\nDOWN\nTEXT:/wwh";
    let screen = workspace.run(split, None);
    assert!(screen[0].starts_with("A4:"));
    assert!(screen[3].starts_with('1'));
    assert!(screen[7].starts_with('2'));
    assert_eq!(&screen[6][..4], "   3");
    assert_eq!(&screen[8][..4], "   4");

    let sync = format!("{split}\nF6\nTAB");
    let screen = workspace.run(&sync, None);
    assert!(screen[0].starts_with("I3:"));
    assert_eq!(screen[3][5..14].trim(), "I");
    assert_eq!(screen[7][5..14].trim(), "I");

    let independent = format!("{sync}\nTEXT:/wwu\nTAB\nF6\nPGDN");
    let screen = workspace.run(&independent, None);
    assert!(screen[0].starts_with("I20:"));
    assert_eq!(screen[3][5..14].trim(), "Q");
    assert_eq!(screen[7][5..14].trim(), "I");
    assert_eq!(&screen[4][..4], "   1");
    assert_eq!(&screen[8][..4], "  20");

    let sync_again = format!("{independent}\nF6\nTEXT:/wws");
    let screen = workspace.run(&sync_again, None);
    assert!(screen[0].starts_with("Q3:"));
    assert_eq!(screen[7][5..14].trim(), "Q");

    let screen = workspace.run(&format!("{sync_again}\nF6\nTEXT:/wwc\nF6"), None);
    assert!(screen[0].starts_with("Q20:"));
    assert_eq!(screen[3][5..14].trim(), "Q");
    assert_eq!(&screen[4][..4], "  20");
    assert_eq!(&screen[7][..4], "  23");
}

#[test]
fn stage_8f_vertical_window_syncs_rows_and_highlights_only_the_active_pane() {
    let mut backend = HeadlessBackend::with_keys(
        parse_scripted_keys("RIGHT\nRIGHT\nTEXT:/wwv\nF6\nPGDN\nTEXT:/wwu\nPGDN\nF6").unwrap(),
    );
    Session::new(Sheet::default(), None)
        .run(&mut backend)
        .unwrap();
    let frames = backend.frames();
    let split = &frames[6];
    let lines = split.render_text_lines();
    assert!(lines[0].starts_with("C1:"));
    assert_eq!(lines[3][5..14].trim(), "A");
    assert_eq!(lines[3][28..37].trim(), "C");
    assert_eq!(split.cell(4, 14).unwrap().attr.bg(), Color::Black);
    assert_eq!(split.cell(4, 28).unwrap().attr.bg(), Color::LightGray);

    let synced = &frames[8];
    let lines = synced.render_text_lines();
    assert!(lines[0].starts_with("B21:"));
    assert_eq!(&lines[4][..4], "  21");
    assert_eq!(&lines[4][23..27], "  21");
    assert_eq!(synced.cell(4, 14).unwrap().attr.bg(), Color::LightGray);
    assert_eq!(synced.cell(4, 28).unwrap().attr.bg(), Color::Black);

    let independent = frames.last().unwrap().render_text_lines();
    assert!(independent[0].starts_with("C21:"));
    assert_eq!(&independent[4][..4], "  41");
    assert_eq!(&independent[4][23..27], "  21");
}

#[test]
fn stage_8f_window_switch_in_point_mode_references_the_other_pane() {
    let workspace = Workspace::new();
    let screen = workspace.run(
        "DOWN\nDOWN\nTEXT:7\nENTER\nDOWN\nTEXT:/wwh\n+\nDOWN\nF6\nENTER",
        None,
    );
    assert!(screen[0].starts_with("A4: +A3"));
    assert!(screen[0].ends_with("READY"));
    assert_eq!(screen[8][5..14].trim(), "7");
}

#[test]
fn stage_4f_manual_recalculation_holds_results_until_f9_or_automatic() {
    let workspace = Workspace::new();
    let session = concat!(
        "TEXT:9\nRIGHT\nTEXT:@SQRT(A1)\nENTER\nTEXT:/wgrm\n",
        "LEFT\nTEXT:49\nENTER\nRIGHT",
    );
    let pending = workspace.run(session, None);
    assert_eq!(pending[4][14..23].trim(), "3");
    assert_eq!(pending[24].trim_end(), "Untitled  CALC");

    let calculated = workspace.run(&format!("{session}\nF9"), None);
    assert_eq!(calculated[4][14..23].trim(), "7");
    assert_eq!(calculated[24].trim_end(), "Untitled");

    let automatic = workspace.run(
        &format!("{session}\nTEXT:/wgra\nLEFT\nTEXT:81\nENTER"),
        None,
    );
    assert_eq!(automatic[4][14..23].trim(), "9");
    assert_eq!(automatic[24].trim_end(), "Untitled");

    workspace.run(&format!("{session}\nTEXT:/fs\nTEXT:manual\nENTER"), None);
    let retrieved = workspace.run("TEXT:81\nENTER\nRIGHT", Some("manual.wk1"));
    assert_eq!(retrieved[4][14..23].trim(), "3");
    assert_eq!(retrieved[24].trim_end(), "manual.wk1  CALC");
    let calculated = workspace.run("F9", Some("manual.wk1"));
    assert_eq!(calculated[4][14..23].trim(), "7");
    assert_eq!(calculated[24].trim_end(), "manual.wk1");
}

#[test]
fn stage_4f_wk1_lookup_and_date_formulas_remain_live_after_retrieve() {
    let workspace = Workspace::new();
    let saved = workspace.run(
        concat!(
            "TEXT:10\nDOWN\nTEXT:20\nRIGHT\nTEXT:@DATE(0,2,29)\nUP\n",
            "TEXT:@DATEVALUE(\"28-Feb-00\")\nRIGHT\n",
            "TEXT:@DAY(@VLOOKUP(20,A1..B2,1))\nENTER\n",
            "TEXT:/fs\nTEXT:functions\nENTER",
        ),
        None,
    );
    assert_eq!(saved[4][23..32].trim(), "29");
    let bytes = fs::read(workspace.0.join("functions.wk1")).unwrap();
    let worksheet = Worksheet::parse(&bytes).unwrap();
    let formula = worksheet
        .cells()
        .iter()
        .find(|cell| cell.column == 2 && cell.row == 0)
        .unwrap();
    assert!(matches!(
        formula.value,
        Value::Formula { tokens, .. } if tokens.ends_with(&[0x55, 0x3c, 0x03])
    ));

    let edited = workspace.run(
        "DOWN\nRIGHT\nTEXT:@DATE(0,3,1)\nENTER\nUP\nRIGHT",
        Some("functions.wk1"),
    );
    assert!(edited[0].contains("@DAY(@VLOOKUP(20,A1..B2,1))"));
    assert_eq!(edited[4][23..32].trim(), "1");
}
