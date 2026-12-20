use crate::command_icons::Symbol;
use crate::search::{ResultAction, SearchProvider, SearchResult};

pub struct Calculator;

impl SearchProvider for Calculator {
    fn search(&self, query: &str, results: &mut Vec<SearchResult>) {
        let query = query.trim();
        let Some(value) = evaluate(query) else {
            return;
        };
        results.push(SearchResult {
            title: value.clone(),
            subtitle: query.into(),
            icon: None,
            symbol: Symbol::Calculator,
            kind: "Calculator",
            score: u32::MAX,
            usage_id: None,
            usage: Default::default(),
            action: ResultAction::Copy(value),
        });
    }
}

fn evaluate(query: &str) -> Option<String> {
    if query.len() > 512 {
        return None;
    }
    let mut parser = Parser {
        rest: query,
        has_operation: false,
    };
    let value = parser.expression()?;
    if !parser.rest.trim().is_empty() || !parser.has_operation || !value.is_finite() {
        return None;
    }
    if value == 0. {
        return Some("0".into());
    }

    // Round off binary floating-point artifacts while keeping 15 significant digits.
    let rounded = format!("{value:.14e}").parse::<f64>().ok()?;
    Some(if !rounded.is_finite() || rounded == 0. {
        format!("{value:e}")
    } else if (1e-6..1e15).contains(&rounded.abs()) {
        rounded.to_string()
    } else {
        format!("{rounded:e}")
    })
}

struct Parser<'a> {
    rest: &'a str,
    has_operation: bool,
}

impl Parser<'_> {
    fn peek(&mut self) -> Option<char> {
        self.rest = self.rest.trim_start();
        self.rest.chars().next()
    }

    fn consume(&mut self, token: char) {
        self.rest = &self.rest[token.len_utf8()..];
    }

    fn expression(&mut self) -> Option<f64> {
        let mut value = self.product()?;
        while let Some(operator @ ('+' | '-' | '−')) = self.peek() {
            self.consume(operator);
            self.has_operation = true;
            let right = self.product()?;
            value = if operator == '+' {
                value + right
            } else {
                value - right
            };
        }
        Some(value)
    }

    fn product(&mut self) -> Option<f64> {
        let mut value = self.operand()?;
        while let Some(operator @ ('*' | '×' | '/' | '÷')) = self.peek() {
            self.consume(operator);
            self.has_operation = true;
            let right = self.operand()?;
            value = match operator {
                '*' | '×' => value * right,
                _ if right == 0. => return None,
                _ => value / right,
            };
        }
        Some(value)
    }

    fn operand(&mut self) -> Option<f64> {
        match self.peek()? {
            sign @ ('-' | '−' | '+') => {
                self.consume(sign);
                let value = self.operand()?;
                Some(if sign == '+' { value } else { -value })
            }
            '(' => {
                self.consume('(');
                let value = self.expression()?;
                if self.peek()? != ')' {
                    return None;
                }
                self.consume(')');
                Some(value)
            }
            _ => {
                let end = self
                    .rest
                    .bytes()
                    .take_while(|byte| byte.is_ascii_digit() || *byte == b'.')
                    .count();
                let (number, rest) = self.rest.split_at(end);
                self.rest = rest;
                number.parse::<f64>().ok().filter(|value| value.is_finite())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_complete_arithmetic_and_prepares_copy_action() {
        let mut results = Vec::new();
        Calculator.search("2+2", &mut results);
        assert_eq!(results[0].title, "4");
        assert!(matches!(&results[0].action, ResultAction::Copy(value) if value == "4"));

        for (query, result) in [
            ("2+3*4", "14"),
            ("-(2+3) × 4 ÷ 2", "-10"),
            ("0.1 + .2", "0.3"),
            ("3--2", "5"),
        ] {
            assert_eq!(evaluate(query).as_deref(), Some(result));
        }

        for query in ["", "2026", "1+", "2(3+4)", "1/0", "(2+3", "2+3 Chrome"] {
            assert_eq!(evaluate(query), None);
        }
    }
}
