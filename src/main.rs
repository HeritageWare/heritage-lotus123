use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::process::ExitCode;

use heritage_dos_console::{CrosstermBackend, HeadlessBackend, parse_scripted_keys};
use heritage_lotus123::sheet::Sheet;
use heritage_lotus123::tui::Session;
use heritage_lotus123::wk1::{FormulaCache, VERSION, Value, Worksheet, read_file};

const USAGE: &str = "Usage:\n  heritage-lotus123 wk1 inspect <file.wk1>\n  heritage-lotus123 wk1 cells <file.wk1>\n  heritage-lotus123 wk1 formulas <file.wk1>\n\nSupported profile: WK1 version 0x0406, integer, number, label, and formula cell records.";

enum Command<'a> {
    Help,
    Interactive(Option<&'a Path>),
    Headless(&'a Path, Option<&'a Path>),
    Inspect(&'a Path),
    Cells(&'a Path),
    Formulas(&'a Path),
}

fn parse_args(args: &[OsString]) -> Option<Command<'_>> {
    match args {
        [] => Some(Command::Interactive(None)),
        [arg] if arg == "--help" || arg == "-h" => Some(Command::Help),
        [wk1, inspect, path] if wk1 == "wk1" && inspect == "inspect" => {
            Some(Command::Inspect(Path::new(path)))
        }
        [wk1, cells, path] if wk1 == "wk1" && cells == "cells" => {
            Some(Command::Cells(Path::new(path)))
        }
        [wk1, formulas, path] if wk1 == "wk1" && formulas == "formulas" => {
            Some(Command::Formulas(Path::new(path)))
        }
        [run] if run == "run" => Some(Command::Interactive(None)),
        [run, path] if run == "run" && is_path(path) => {
            Some(Command::Interactive(Some(Path::new(path))))
        }
        [flag, keys] if flag == "--headless-keys" && is_path(keys) => {
            Some(Command::Headless(Path::new(keys), None))
        }
        [flag, keys, path] if flag == "--headless-keys" && is_path(keys) && is_path(path) => {
            Some(Command::Headless(Path::new(keys), Some(Path::new(path))))
        }
        [path] if path != "wk1" && is_path(path) => {
            Some(Command::Interactive(Some(Path::new(path))))
        }
        _ => None,
    }
}

fn is_path(arg: &OsString) -> bool {
    !arg.as_encoded_bytes().starts_with(b"-")
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let Some(command) = parse_args(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let result = match command {
        Command::Interactive(file) => interactive(file),
        command => {
            let mut out = BufWriter::new(io::stdout().lock());
            run(command, &mut out).and_then(|()| Ok(out.flush()?))
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("heritage-lotus123: {error}");
            ExitCode::FAILURE
        }
    }
}

fn session(file: Option<&Path>) -> Result<Session, Box<dyn Error>> {
    let sheet = file.map(Sheet::load).transpose()?.unwrap_or_default();
    Ok(Session::new(sheet, file.map(Path::to_path_buf)))
}

fn interactive(file: Option<&Path>) -> Result<(), Box<dyn Error>> {
    let mut session = session(file)?;
    let mut backend = CrosstermBackend::enter()?;
    session.run(&mut backend)?;
    Ok(())
}

fn run(command: Command<'_>, out: &mut impl Write) -> Result<(), Box<dyn Error>> {
    let path = match command {
        Command::Help => {
            writeln!(out, "{USAGE}")?;
            return Ok(());
        }
        Command::Headless(keys, file) => {
            let keys = parse_scripted_keys(&fs::read_to_string(keys)?)?;
            let mut backend = HeadlessBackend::with_keys(keys);
            session(file)?.run(&mut backend)?;
            return writeln!(out, "{}", backend.last_frame().unwrap().render_snapshot())
                .map_err(Into::into);
        }
        Command::Inspect(path) | Command::Cells(path) | Command::Formulas(path) => path,
        Command::Interactive(_) => unreachable!(),
    };
    let bytes = read_file(path)?;
    let sheet = Worksheet::parse(&bytes)?;

    match command {
        Command::Inspect(_) => inspect(&sheet, out)?,
        Command::Cells(_) => cells(&sheet, out)?,
        Command::Formulas(_) => formulas(&sheet, out)?,
        Command::Help | Command::Interactive(_) | Command::Headless(..) => unreachable!(),
    }
    Ok(())
}

fn inspect(sheet: &Worksheet<'_>, out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "format\tWK1")?;
    writeln!(out, "version\t{VERSION:04X}")?;
    writeln!(out, "records\t{}", sheet.record_count())?;
    writeln!(out, "skipped-records\t{}", sheet.skipped_count())?;
    writeln!(out, "listed-cells\t{}", sheet.cells().len())
}

fn cells(sheet: &Worksheet<'_>, out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "row\tcolumn\tformat\tkind\tprefix\tvalue")?;
    for (index, cell) in sheet.cells().iter().enumerate() {
        write!(
            out,
            "{}\t{}\t{:02X}\t",
            cell.row + 1,
            cell.column + 1,
            cell.format
        )?;
        match cell.value {
            Value::Integer(value) => writeln!(out, "integer\t\t{value}")?,
            Value::Number { bits } => writeln!(out, "number\t\t{:?}", f64::from_bits(bits))?,
            Value::Formula { cached_bits, .. } => {
                write!(out, "formula\t\t")?;
                if let Some(bytes) = sheet.formula_text(index) {
                    escaped_bytes(bytes, out)?;
                    writeln!(out)?;
                } else {
                    writeln!(out, "{}", FormulaCache::from_bits(cached_bits))?;
                }
            }
            Value::Label { prefix, bytes } => {
                write!(out, "label\t{prefix:02X}\t")?;
                escaped_bytes(bytes, out)?;
                writeln!(out)?;
            }
        }
    }
    Ok(())
}

fn escaped_bytes(bytes: &[u8], out: &mut impl Write) -> io::Result<()> {
    for &byte in bytes {
        match byte {
            b'\\' => write!(out, "\\\\")?,
            b' '..=b'~' => out.write_all(&[byte])?,
            _ => write!(out, "\\x{byte:02x}")?,
        }
    }
    Ok(())
}

fn formulas(sheet: &Worksheet<'_>, out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "row\tcolumn\tformat\tcached-bits\ttokens")?;
    for cell in sheet.cells() {
        if let Value::Formula {
            cached_bits,
            tokens,
        } = cell.value
        {
            write!(
                out,
                "{}\t{}\t{:02X}\t{cached_bits:016X}\t",
                cell.row + 1,
                cell.column + 1,
                cell.format
            )?;
            for byte in tokens {
                write!(out, "{byte:02X}")?;
            }
            writeln!(out)?;
        }
    }
    Ok(())
}
