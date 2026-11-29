//! Execution of label cells addressed by a worksheet macro name.

use super::{Entry, Mode, Prompt, Session};
use crate::formula::CalcValue;
use crate::sheet::{Address, CellContent, CellRange};

use heritage_dos_console::{KeyCode, KeyEvent};

const STEP_LIMIT: usize = 10_000;

pub(super) struct MacroRun {
    address: Address,
    source: String,
    offset: usize,
    steps: usize,
}

enum Flow {
    Continue,
    NextRow,
    Branch(Address),
    Input(Entry),
    Quit,
}

enum Token<'a> {
    Key(KeyCode),
    Command(&'a str),
}

impl MacroRun {
    fn load_row(&mut self, session: &Session) -> bool {
        let Some(CellContent::Label { text, .. }) = session
            .sheet
            .cell(self.address)
            .and_then(|cell| cell.content.as_ref())
        else {
            return false;
        };
        self.source.clone_from(text);
        self.offset = 0;
        !text.is_empty()
    }

    fn next(&mut self) -> Result<Token<'_>, String> {
        let remaining = &self.source[self.offset..];
        let ch = remaining.chars().next().unwrap();
        self.offset += ch.len_utf8();
        match ch {
            '~' => Ok(Token::Key(KeyCode::Enter)),
            '{' => {
                let mut quoted = false;
                let command = &remaining[1..];
                let end = command
                    .char_indices()
                    .find_map(|(index, ch)| {
                        if ch == '"' {
                            quoted = !quoted;
                        }
                        (ch == '}' && !quoted).then_some(index)
                    })
                    .ok_or("Unclosed macro command")?;
                self.offset += end + 1;
                Ok(Token::Command(&command[..end]))
            }
            _ => Ok(Token::Key(KeyCode::Char(ch))),
        }
    }
}

impl Session {
    pub(super) fn start_macro(&mut self, key: char) {
        let name = format!("\\{}", key.to_ascii_uppercase());
        let Some(range) = self.sheet.named_range(&name) else {
            self.error = Some(format!("Macro {name} is undefined"));
            return;
        };
        let mut run = MacroRun {
            address: range.endpoints().0,
            source: String::new(),
            offset: 0,
            steps: 0,
        };
        if run.load_row(self) {
            self.run_macro(run);
        }
    }

    pub(super) fn run_macro(&mut self, mut run: MacroRun) {
        while !self.done {
            if run.steps == STEP_LIMIT {
                self.error = Some(format!("Macro step limit ({STEP_LIMIT}) exceeded"));
                return;
            }
            run.steps += 1;
            let step = if run.offset == run.source.len() {
                Ok(Flow::NextRow)
            } else {
                run.next().and_then(|token| self.macro_token(token))
            };
            match step {
                Ok(Flow::Continue) => continue,
                Ok(Flow::Quit) => return,
                Ok(Flow::Branch(address)) => run.address = address,
                Ok(Flow::NextRow) => {
                    let Some(next) = Address::new(run.address.col(), run.address.row() + 1) else {
                        return;
                    };
                    run.address = next;
                }
                Ok(Flow::Input(entry)) => {
                    self.mode = Mode::Input(entry);
                    self.macro_run = Some(run);
                    return;
                }
                Err(error) => {
                    self.error = Some(format!("Macro {}: {error}", run.address));
                    return;
                }
            }
            if !run.load_row(self) {
                return;
            }
        }
    }

    fn macro_token(&mut self, token: Token<'_>) -> Result<Flow, String> {
        let code = match token {
            Token::Key(code) => code,
            Token::Command(text) => {
                let text = text.trim();
                let (name, args) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
                let name = name.to_ascii_uppercase();
                let args = args.trim();

                if let Some(code) = command_key(&name)
                    && args.is_empty()
                {
                    code
                } else {
                    return self.macro_command(&name, args);
                }
            }
        };
        self.key(KeyEvent::key(code));
        match &self.error {
            Some(error) => Err(error.clone()),
            None => Ok(Flow::Continue),
        }
    }

    fn macro_command(&mut self, command: &str, args: &str) -> Result<Flow, String> {
        match command {
            "QUIT" if args.is_empty() => return Ok(Flow::Quit),
            "BRANCH" => return Ok(Flow::Branch(self.macro_range(args)?.endpoints().0)),
            "IF" => match self.macro_evaluate(args)? {
                CalcValue::Number(n) if n != 0.0 => {}
                CalcValue::Number(_) | CalcValue::Text(_) => return Ok(Flow::NextRow),
                _ => return Err("IF expression returned an error".to_owned()),
            },
            "LET" => {
                let (target, expression) =
                    args.split_once(',').ok_or("Use LET target, expression")?;
                let address = self.macro_target(target)?;
                let value = self.macro_evaluate(expression)?;
                self.sheet
                    .assign(address, value)
                    .map_err(|_| "LET expression returned an error")?;
                self.modified = true;
            }
            "BLANK" => {
                let range = self.macro_range(args)?;
                self.sheet.erase_range(range);
                self.modified = true;
            }
            "GETNUMBER" | "GETLABEL" => {
                let (prompt, target) = args.rsplit_once(',').ok_or("Enter a prompt and target")?;
                let target = self.macro_target(target)?;
                let prompt = prompt.trim();
                let message = prompt
                    .strip_prefix('"')
                    .and_then(|text| text.strip_suffix('"'))
                    .map_or_else(|| prompt.to_owned(), |text| text.replace("\"\"", "\""));
                let mut entry = Entry::new(
                    Prompt::MacroInput {
                        target,
                        numeric: command == "GETNUMBER",
                    },
                    "",
                );
                entry.detail = message;
                return Ok(Flow::Input(entry));
            }
            _ => return Err(format!("Unknown macro command {command}")),
        }
        Ok(Flow::Continue)
    }

    fn macro_range(&self, text: &str) -> Result<CellRange, String> {
        self.sheet
            .resolve_range(text)
            .ok_or_else(|| format!("Unknown macro target {}", text.trim()))
    }

    fn macro_target(&self, text: &str) -> Result<Address, String> {
        let (first, last) = self.macro_range(text)?.endpoints();
        (first == last)
            .then_some(first)
            .ok_or_else(|| "Macro target must be a single cell".to_owned())
    }

    fn macro_evaluate(&self, text: &str) -> Result<CalcValue, String> {
        self.sheet.evaluate(text).map_err(|error| error.to_string())
    }
}

fn command_key(command: &str) -> Option<KeyCode> {
    use KeyCode::*;
    Some(match command {
        "HOME" => Home,
        "UP" => Up,
        "DOWN" => Down,
        "LEFT" => Left,
        "RIGHT" => Right,
        "PGUP" => PageUp,
        "PGDN" => PageDown,
        "EDIT" => F(2),
        "CALC" => F(9),
        "ESC" => Esc,
        "BS" => Backspace,
        "DEL" => Delete,
        _ => return None,
    })
}
