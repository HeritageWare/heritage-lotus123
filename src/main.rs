use std::error::Error;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::Path;
use std::process::ExitCode;

use heritage_lotus123::wk1::{FormulaCache, MAX_FILE_BYTES, VERSION, Value, Worksheet};

const USAGE: &str = "Usage:\n  heritage-lotus123 wk1 inspect <file.wk1>\n  heritage-lotus123 wk1 cells <file.wk1>\n  heritage-lotus123 wk1 formulas <file.wk1>\n\nSupported profile: WK1 version 0x0406, integer, number, label, and formula cell records.";

enum Command<'a> {
    Help,
    Inspect(&'a Path),
    Cells(&'a Path),
    Formulas(&'a Path),
}

fn parse_args(args: &[OsString]) -> Option<Command<'_>> {
    match args {
        [] => Some(Command::Help),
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
        _ => None,
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let Some(command) = parse_args(&args) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let mut out = BufWriter::new(io::stdout().lock());
    match run(command, &mut out).and_then(|()| Ok(out.flush()?)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("heritage-lotus123: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command<'_>, out: &mut impl Write) -> Result<(), Box<dyn Error>> {
    let path = match command {
        Command::Help => {
            writeln!(out, "{USAGE}")?;
            return Ok(());
        }
        Command::Inspect(path) | Command::Cells(path) | Command::Formulas(path) => path,
    };
    let metadata = path.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES as u64 {
        return Err("input must be a regular file of at most 16 MiB".into());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    let sheet = Worksheet::parse(&bytes)?;

    match command {
        Command::Inspect(_) => inspect(&sheet, out)?,
        Command::Cells(_) => cells(&sheet, out)?,
        Command::Formulas(_) => formulas(&sheet, out)?,
        Command::Help => unreachable!(),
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
    for cell in sheet.cells() {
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
                writeln!(out, "formula\t\t{}", FormulaCache::from_bits(cached_bits))?
            }
            Value::Label { prefix, bytes } => {
                write!(out, "label\t{prefix:02X}\t")?;
                for &byte in bytes {
                    match byte {
                        b'\\' => write!(out, "\\\\")?,
                        b' '..=b'~' => out.write_all(&[byte])?,
                        _ => write!(out, "\\x{byte:02x}")?,
                    }
                }
                writeln!(out)?;
            }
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
