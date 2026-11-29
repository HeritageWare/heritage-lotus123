use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{fs, io};

use heritage_dos_console::{COLS, Color, HeadlessBackend, ROWS, parse_scripted_keys};
use heritage_lotus123::sheet::Sheet;
use heritage_lotus123::tui::Session;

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
        "Erase  Format  Label"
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
    workspace.write("demo.wk1", FIXTURE);
    let lines = workspace.run("RIGHT\nRIGHT\nRIGHT\nF2\nENTER", Some("demo.wk1"));
    assert!(lines[0].starts_with("D1: (F2) 1.5"));
    assert_eq!(&lines[4][32..41], "     1.50");

    let lines = workspace.run(
        "RIGHT\nRIGHT\nRIGHT\nF2\nTEXT:+A1*2\nENTER",
        Some("demo.wk1"),
    );
    assert!(lines[0].starts_with("D1: (F2) +A1*2"));
    assert_eq!(&lines[4][32..41], "   -84.00");
    assert_eq!(fs::read(workspace.0.join("demo.wk1")).unwrap(), FIXTURE);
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
    for (script, name) in [
        ("/ppr", "Range"),
        ("/gv", "View"),
        ("/ds", "Sort"),
        ("/sd", "DOS"),
        ("/fs", "Save"),
    ] {
        let lines = workspace.run(&format!("TEXT:{script}"), None);
        assert!(lines[0].ends_with("READY"));
        assert!(lines[24].contains(&format!("{name} is unavailable in v0.1")));
    }
    let lines = workspace.run("TEXT:/rf\nESC", None);
    assert_eq!(lines[1].trim_end(), "Erase  Format  Label");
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
