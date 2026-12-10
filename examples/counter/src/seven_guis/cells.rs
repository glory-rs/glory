use std::collections::{HashMap, HashSet};

// ---------------------------------------------------------------------------
// Data model
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct Sheet {
    raw: HashMap<(usize, usize), String>,
}

impl Sheet {
    fn get_raw(&self, row: usize, col: usize) -> &str {
        self.raw.get(&(row, col)).map(|s| s.as_str()).unwrap_or("")
    }

    fn evaluate(&self, row: usize, col: usize) -> String {
        self.evaluate_inner(row, col, &mut HashSet::new())
    }

    fn evaluate_inner(
        &self,
        row: usize,
        col: usize,
        visiting: &mut HashSet<(usize, usize)>,
    ) -> String {
        if !visiting.insert((row, col)) {
            return "#CYCLE".to_string();
        }
        let raw = self.get_raw(row, col);
        let result = if let Some(formula) = raw.strip_prefix('=') {
            match eval_expr(self, formula.trim(), visiting) {
                Some(v) => {
                    // Show integers without a decimal point for cleanliness
                    if v.fract() == 0.0 && v.abs() < 1e15 {
                        format!("{}", v as i64)
                    } else {
                        format!("{}", v)
                    }
                }
                None => "#ERR".to_string(),
            }
        } else {
            raw.to_string()
        };
        visiting.remove(&(row, col));
        result
    }
}

// ---------------------------------------------------------------------------
// Tokenizer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Num(f64),
    CellRef(usize, usize), // (row, col)
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    LParen,
    RParen,
    Colon,
    Comma,
}

fn tokenize(input: &str) -> Option<Vec<Token>> {
    let chars: Vec<char> = input.chars().collect();
    let mut pos = 0;
    let mut tokens = Vec::new();

    while pos < chars.len() {
        let ch = chars[pos];
        match ch {
            ' ' | '\t' => {
                pos += 1;
            }
            '+' => {
                tokens.push(Token::Plus);
                pos += 1;
            }
            '-' => {
                tokens.push(Token::Minus);
                pos += 1;
            }
            '*' => {
                tokens.push(Token::Star);
                pos += 1;
            }
            '/' => {
                tokens.push(Token::Slash);
                pos += 1;
            }
            '(' => {
                tokens.push(Token::LParen);
                pos += 1;
            }
            ')' => {
                tokens.push(Token::RParen);
                pos += 1;
            }
            ':' => {
                tokens.push(Token::Colon);
                pos += 1;
            }
            ',' => {
                tokens.push(Token::Comma);
                pos += 1;
            }
            '0'..='9' | '.' => {
                // Parse a number
                let start = pos;
                while pos < chars.len() && (chars[pos].is_ascii_digit() || chars[pos] == '.') {
                    pos += 1;
                }
                let num_str: String = chars[start..pos].iter().collect();
                let v: f64 = num_str.parse().ok()?;
                tokens.push(Token::Num(v));
            }
            'A'..='Z' | 'a'..='z' => {
                // Could be a cell ref (e.g. A0, B3, Z25) or an ident (e.g. SUM)
                let start = pos;
                // Collect leading letters
                while pos < chars.len() && chars[pos].is_ascii_alphabetic() {
                    pos += 1;
                }
                let letters: String = chars[start..pos].iter().collect();
                // If followed by digits, treat as a cell reference
                if pos < chars.len() && chars[pos].is_ascii_digit() {
                    let num_start = pos;
                    while pos < chars.len() && chars[pos].is_ascii_digit() {
                        pos += 1;
                    }
                    let digits: String = chars[num_start..pos].iter().collect();
                    let col = col_from_letters(&letters)?;
                    let row: usize = digits.parse().ok()?;
                    tokens.push(Token::CellRef(row, col));
                } else {
                    tokens.push(Token::Ident(letters));
                }
            }
            _ => return None,
        }
    }
    Some(tokens)
}

/// Convert a column letter string (A, B, …, Z) to a 0-based index.
/// Only single-letter columns (A–Z) are supported.
fn col_from_letters(s: &str) -> Option<usize> {
    if s.len() == 1 {
        let b = s.as_bytes()[0].to_ascii_uppercase();
        if b.is_ascii_uppercase() {
            return Some((b as usize) - (b'A' as usize));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Recursive-descent parser / evaluator
// ---------------------------------------------------------------------------

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    sheet: &'a Sheet,
    visiting: &'a mut HashSet<(usize, usize)>,
}

impl<'a> Parser<'a> {
    fn new(
        tokens: &'a [Token],
        sheet: &'a Sheet,
        visiting: &'a mut HashSet<(usize, usize)>,
    ) -> Self {
        Parser {
            tokens,
            pos: 0,
            sheet,
            visiting,
        }
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn consume(&mut self) -> Option<&Token> {
        let t = self.tokens.get(self.pos);
        self.pos += 1;
        t
    }

    /// expr = term (('+' | '-') term)*
    fn parse_expr(&mut self) -> Option<f64> {
        let mut val = self.parse_term()?;
        loop {
            match self.peek() {
                Some(Token::Plus) => {
                    self.consume();
                    val += self.parse_term()?;
                }
                Some(Token::Minus) => {
                    self.consume();
                    val -= self.parse_term()?;
                }
                _ => break,
            }
        }
        Some(val)
    }

    /// term = unary (('*' | '/') unary)*
    fn parse_term(&mut self) -> Option<f64> {
        let mut val = self.parse_unary()?;
        loop {
            match self.peek() {
                Some(Token::Star) => {
                    self.consume();
                    val *= self.parse_unary()?;
                }
                Some(Token::Slash) => {
                    self.consume();
                    let divisor = self.parse_unary()?;
                    if divisor == 0.0 {
                        return None;
                    }
                    val /= divisor;
                }
                _ => break,
            }
        }
        Some(val)
    }

    /// unary = '-' unary | factor
    fn parse_unary(&mut self) -> Option<f64> {
        if self.peek() == Some(&Token::Minus) {
            self.consume();
            return Some(-self.parse_factor()?);
        }
        self.parse_factor()
    }

    /// factor = '(' expr ')' | SUM '(' cellref ':' cellref ')' | cellref | number
    fn parse_factor(&mut self) -> Option<f64> {
        match self.peek().cloned() {
            Some(Token::LParen) => {
                self.consume(); // '('
                let val = self.parse_expr()?;
                match self.consume() {
                    Some(Token::RParen) => Some(val),
                    _ => None,
                }
            }
            Some(Token::Ident(name)) => {
                self.consume();
                let upper = name.to_uppercase();
                match upper.as_str() {
                    "SUM" => self.parse_sum(),
                    _ => None,
                }
            }
            Some(Token::CellRef(row, col)) => {
                self.consume();
                // Evaluate the referenced cell, converting its display value to f64
                let cell_val = self.sheet.evaluate_inner(row, col, self.visiting);
                cell_val.trim().parse::<f64>().ok()
            }
            Some(Token::Num(v)) => {
                self.consume();
                Some(v)
            }
            _ => None,
        }
    }

    /// Parses: '(' CellRef ':' CellRef ')'  and returns the sum
    fn parse_sum(&mut self) -> Option<f64> {
        match self.consume() {
            Some(Token::LParen) => {}
            _ => return None,
        }
        let (r1, c1) = match self.consume() {
            Some(Token::CellRef(r, c)) => (*r, *c),
            _ => return None,
        };
        match self.consume() {
            Some(Token::Colon) => {}
            _ => return None,
        }
        let (r2, c2) = match self.consume() {
            Some(Token::CellRef(r, c)) => (*r, *c),
            _ => return None,
        };
        match self.consume() {
            Some(Token::RParen) => {}
            _ => return None,
        }

        let row_min = r1.min(r2);
        let row_max = r1.max(r2);
        let col_min = c1.min(c2);
        let col_max = c1.max(c2);

        let mut sum = 0.0f64;
        for r in row_min..=row_max {
            for c in col_min..=col_max {
                let cell_val = self.sheet.evaluate_inner(r, c, self.visiting);
                if let Ok(v) = cell_val.trim().parse::<f64>() {
                    sum += v;
                }
                // non-numeric cells contribute 0 (silently ignored)
            }
        }
        Some(sum)
    }
}

fn eval_expr(sheet: &Sheet, expr: &str, visiting: &mut HashSet<(usize, usize)>) -> Option<f64> {
    let tokens = tokenize(expr)?;
    let mut parser = Parser::new(&tokens, sheet, visiting);
    let result = parser.parse_expr()?;
    // Ensure all tokens were consumed
    if parser.pos != parser.tokens.len() {
        return None;
    }
    Some(result)
}

// ---------------------------------------------------------------------------
// Component
// ---------------------------------------------------------------------------

const COLS: usize = 26;
const ROWS: usize = 26;

fn col_label(c: usize) -> String {
    ((b'A' + c as u8) as char).to_string()
}

pub(crate) fn mount(scope: &glory::Scope) -> glory::ui::Result {
    use glory::prelude::*;
    use glory::render::Event;
    use glory::ui::events::commit;

    use super::tasks::{action, field, section};

    const PAGE: usize = 8;
    let sheet = scope.cage(Sheet::default());
    let selected = scope.cage((0, 0));
    let edit = scope.cage(String::new());
    let first = scope.cage(0usize);
    let lines = first.map(|start| (*start..(*start + PAGE).min(ROWS)).collect::<Vec<_>>());
    let editor = field("Cell value or formula", edit, move |value| {
        edit.revise(|v| *v = value)
    })
    .on(commit, move |event| {
        if let Event::Commit { value, .. } = event {
            sheet.revise(|model| {
                model.raw.insert(selected.get_untracked(), value);
            });
        }
    });
    let grid = col().class("cells").fill((
        row().class("cell-line").fill(
            std::iter::once(String::from("Row"))
                .chain((0..COLS).map(col_label))
                .map(|name| text().class("cell").content(name))
                .collect::<Vec<_>>(),
        ),
        each(lines).key(|line| *line).children(move |entry| {
            let line = *entry.key();
            row()
                .class("cell-line")
                .fill(text().class("cell").content(line.to_string()))
                .fill(
                    (0..COLS)
                        .map(|column| {
                            let cell = (line, column);
                            action(
                                sheet.map(move |model| model.evaluate(line, column)),
                                move || {
                                    selected.revise(|value| *value = cell);
                                    let raw =
                                        sheet.with(|model| model.get_raw(line, column).to_owned());
                                    edit.revise(|value| *value = raw);
                                },
                            )
                            .class("cell")
                            .name(format!(
                                "{}{}",
                                col_label(column),
                                line
                            ))
                        })
                        .collect::<Vec<_>>(),
                )
        }),
    ));
    section(
        scope,
        "Cells",
        (
            row().fill((
                action("Previous rows", move || {
                    first.revise(|v| *v = v.saturating_sub(PAGE))
                }),
                action("Next rows", move || {
                    first.revise(|v| {
                        if *v + PAGE < ROWS {
                            *v += PAGE;
                        }
                    })
                }),
                text().content(selected.map(|(row, col)| format!("{}{} =", col_label(*col), row))),
                editor,
                action("Save", move || {
                    sheet.revise(|model| {
                        model
                            .raw
                            .insert(selected.get_untracked(), edit.get_untracked());
                    });
                }),
            )),
            view()
                .style(Style::new().overflow_x(glory::style::Overflow::Auto))
                .fill(grid),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::Sheet;
    #[test]
    fn evaluates_references_arithmetic_and_ranges() {
        let mut sheet = Sheet::default();
        sheet.raw.insert((0, 0), "2".to_owned());
        sheet.raw.insert((1, 0), "5".to_owned());
        sheet.raw.insert((0, 1), "=SUM(A0:A1) * 2".to_owned());
        assert_eq!(sheet.evaluate(0, 1), "14");
    }
}
