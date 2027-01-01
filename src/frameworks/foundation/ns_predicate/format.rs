/*
 * This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/.
 */
//! The syntax of predicate format strings.
//!
//! https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/Predicates/Articles/pSyntax.html

use std::rc::Rc;

use super::{
    release_expr, release_node, Arguments, Comparison, Expr, Node, Operator,
    NSAllPredicateModifier, NSAndPredicateType, NSAnyPredicateModifier,
    NSCaseInsensitivePredicateOption, NSCompoundPredicateType,
    NSDiacriticInsensitivePredicateOption, NSDirectPredicateModifier, NSNormalizedPredicateOption,
    NSNotPredicateType, NSOrPredicateType,
};
use crate::frameworks::foundation::ns_string;
use crate::objc::{id, msg_class, nil, release, retain};
use crate::Environment;

#[derive(Clone, PartialEq, Debug)]
enum Token {
    /// A keyword or part of a key path.
    Word(String),
    /// A key path that can't be a keyword: `%K` or `#word`.
    Key(String),
    Variable(String),
    Text(String),
    Integer(i64),
    Float(f64),
    /// The object for a conversion such as `%@`. The parser doesn't own it.
    Object(id),
    Symbol(&'static str),
}

/// Longer symbols come first.
const SYMBOLS: &[&str] = &[
    "**", "==", "=<", "=>", "<=", ">=", "<>", "!=", "&&", "||", "=", "<", ">", "!", "(", ")", "{",
    "}", "[", "]", ",", "+", "-", "*", "/", ".",
];

/// `argument` gets the length modifier and the type of each conversion.
fn tokenize(format: &str, mut argument: impl FnMut(&str) -> Token) -> Option<Vec<Token>> {
    fn word_length(text: &str) -> usize {
        text.find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(text.len())
    }
    let mut tokens = Vec::new();
    let mut rest = format.trim_start();
    while let Some(first) = rest.chars().next() {
        let after = &rest[first.len_utf8()..];
        match first {
            '"' | '\'' => {
                let mut text = String::new();
                let mut chars = after.char_indices();
                let end = loop {
                    match chars.next()? {
                        (index, c) if c == first => break index + 1,
                        (_, '\\') => match chars.next()?.1 {
                            'n' => text.push('\n'),
                            't' => text.push('\t'),
                            'r' => text.push('\r'),
                            c => text.push(c),
                        },
                        (_, c) => text.push(c),
                    }
                };
                tokens.push(Token::Text(text));
                rest = &after[end..];
            }
            '%' => {
                let end = after.find(|c: char| !matches!(c, 'l' | 'q' | 'h' | 'z'))?;
                let end = end + after[end..].chars().next()?.len_utf8();
                tokens.push(argument(&after[..end]));
                rest = &after[end..];
            }
            '$' => {
                let end = word_length(after);
                tokens.push(Token::Variable(after[..end].to_string()));
                rest = &after[end..];
            }
            '#' => {
                let end = word_length(after);
                tokens.push(Token::Key(after[..end].to_string()));
                rest = &after[end..];
            }
            '0'..='9' => {
                let digits = |text: &str| {
                    text.find(|c: char| !c.is_ascii_digit())
                        .unwrap_or(text.len())
                };
                if let Some(hex) = rest.strip_prefix("0x") {
                    let end = hex
                        .find(|c: char| !c.is_ascii_hexdigit())
                        .unwrap_or(hex.len());
                    tokens.push(Token::Integer(i64::from_str_radix(&hex[..end], 16).ok()?));
                    rest = &hex[end..];
                } else {
                    let mut end = digits(rest);
                    let mut float = false;
                    if rest[end..].starts_with('.') && digits(&rest[end + 1..]) != 0 {
                        end += 1 + digits(&rest[end + 1..]);
                        float = true;
                    }
                    if let Some(exponent) = rest[end..].strip_prefix(['e', 'E']) {
                        let sign = exponent.starts_with(['+', '-']) as usize;
                        let length = digits(&exponent[sign..]);
                        if length != 0 {
                            end += 1 + sign + length;
                            float = true;
                        }
                    }
                    tokens.push(match rest[..end].parse() {
                        Ok(integer) if !float => Token::Integer(integer),
                        _ => Token::Float(rest[..end].parse().ok()?),
                    });
                    rest = &rest[end..];
                }
            }
            // @count and the like are parts of a key path.
            _ if first.is_alphabetic() || matches!(first, '_' | '@') => {
                let mut end = first.len_utf8() + word_length(after);
                // The names of functions can contain colons.
                while rest[end..].starts_with(':') {
                    end += 1;
                    end += word_length(&rest[end..]);
                }
                tokens.push(Token::Word(rest[..end].to_string()));
                rest = &rest[end..];
            }
            _ => {
                let symbol = SYMBOLS.iter().find(|&&symbol| rest.starts_with(symbol))?;
                tokens.push(Token::Symbol(symbol));
                rest = &rest[symbol.len()..];
            }
        }
        rest = rest.trim_start();
    }
    Some(tokens)
}

/// Words that need a `#` to be a key.
const RESERVED: &[&str] = &[
    "AND",
    "OR",
    "IN",
    "NOT",
    "ALL",
    "ANY",
    "SOME",
    "NONE",
    "LIKE",
    "CASEINSENSITIVE",
    "CI",
    "MATCHES",
    "CONTAINS",
    "BEGINSWITH",
    "ENDSWITH",
    "BETWEEN",
];
/// Words for a value, which need a `#` to be a key too.
const VALUES: &[&str] = &["SELF", "NIL", "NULL", "TRUE", "FALSE", "YES", "NO"];

/// A key path the way a format string spells it.
pub(super) fn quoted_key_path(path: &str) -> String {
    let first = path.split('.').next().unwrap_or_default();
    let first = first.to_ascii_uppercase();
    if RESERVED.contains(&&*first) || VALUES.contains(&&*first) {
        format!("#{path}")
    } else {
        path.to_string()
    }
}

struct Parser<'a> {
    env: &'a mut Environment,
    tokens: Vec<Token>,
    position: usize,
}

fn start<'a>(
    env: &'a mut Environment,
    format: &str,
    mut arguments: Arguments,
) -> Option<Parser<'a>> {
    let tokens = tokenize(format, |conversion| {
        let object = arguments.next(env, conversion);
        if conversion == "K" {
            Token::Key(ns_string::to_rust_string(env, object).into_owned())
        } else {
            Token::Object(object)
        }
    })?;
    Some(Parser {
        env,
        tokens,
        position: 0,
    })
}

pub(super) fn parse_predicate(
    env: &mut Environment,
    format: &str,
    arguments: Arguments,
) -> Option<Rc<Node>> {
    let mut parser = start(env, format, arguments)?;
    let node = parser.or()?;
    if parser.position != parser.tokens.len() {
        release_node(parser.env, node);
        return None;
    }
    Some(node)
}

pub(super) fn parse_expression(
    env: &mut Environment,
    format: &str,
    arguments: Arguments,
) -> Option<Rc<Expr>> {
    let mut parser = start(env, format, arguments)?;
    let expr = parser.expression()?;
    if parser.position != parser.tokens.len() {
        release_expr(parser.env, expr);
        return None;
    }
    Some(expr)
}

impl Parser<'_> {
    fn symbol(&mut self, symbol: &str) -> bool {
        let found = matches!(self.tokens.get(self.position), Some(Token::Symbol(s)) if *s == symbol);
        self.position += found as usize;
        found
    }

    fn keyword(&mut self, keyword: &str) -> bool {
        let found = matches!(self.tokens.get(self.position), Some(Token::Word(word))
            if word.eq_ignore_ascii_case(keyword));
        self.position += found as usize;
        found
    }

    fn or(&mut self) -> Option<Rc<Node>> {
        self.compound(NSOrPredicateType, "||", "OR", Self::and)
    }

    fn and(&mut self) -> Option<Rc<Node>> {
        self.compound(NSAndPredicateType, "&&", "AND", Self::not)
    }

    fn compound(
        &mut self,
        type_: NSCompoundPredicateType,
        symbol: &str,
        keyword: &str,
        part: fn(&mut Self) -> Option<Rc<Node>>,
    ) -> Option<Rc<Node>> {
        let mut parts = vec![part(self)?];
        while self.symbol(symbol) || self.keyword(keyword) {
            let Some(next) = part(self) else {
                for part in parts {
                    release_node(self.env, part);
                }
                return None;
            };
            parts.push(next);
        }
        Some(if parts.len() == 1 {
            parts.remove(0)
        } else {
            Rc::new(Node::Compound(type_, parts))
        })
    }

    fn not(&mut self) -> Option<Rc<Node>> {
        if self.symbol("!") || self.keyword("NOT") {
            let part = self.not()?;
            return Some(Rc::new(Node::Compound(NSNotPredicateType, vec![part])));
        }
        if self.keyword("TRUEPREDICATE") {
            return Some(Rc::new(Node::Constant(true)));
        }
        if self.keyword("FALSEPREDICATE") {
            return Some(Rc::new(Node::Constant(false)));
        }
        // A parenthesis can be around a predicate or a value.
        let start = self.position;
        if self.symbol("(") {
            if let Some(node) = self.or() {
                if self.symbol(")") {
                    return Some(node);
                }
                release_node(self.env, node);
            }
            self.position = start;
        }
        self.comparison()
    }

    fn comparison(&mut self) -> Option<Rc<Node>> {
        let mut negated = false;
        let modifier = if self.keyword("ANY") || self.keyword("SOME") {
            NSAnyPredicateModifier
        } else if self.keyword("ALL") {
            NSAllPredicateModifier
        } else if self.keyword("NONE") {
            negated = true;
            NSAnyPredicateModifier
        } else {
            NSDirectPredicateModifier
        };
        let left = self.expression()?;
        let Some((operator, options)) = self.operator() else {
            release_expr(self.env, left);
            return None;
        };
        let Some(right) = self.expression() else {
            release_expr(self.env, left);
            return None;
        };
        let node = Rc::new(Node::Comparison(Comparison {
            left,
            right,
            operator,
            modifier,
            options,
        }));
        Some(if negated {
            Rc::new(Node::Compound(NSNotPredicateType, vec![node]))
        } else {
            node
        })
    }

    fn operator(&mut self) -> Option<(Operator, u32)> {
        let operator = match self.tokens.get(self.position)? {
            Token::Symbol("=" | "==") => Operator::Equal,
            Token::Symbol("!=" | "<>") => Operator::NotEqual,
            Token::Symbol("<") => Operator::Less,
            Token::Symbol("<=" | "=<") => Operator::LessOrEqual,
            Token::Symbol(">") => Operator::Greater,
            Token::Symbol(">=" | "=>") => Operator::GreaterOrEqual,
            Token::Word(word) => match &*word.to_ascii_uppercase() {
                "MATCHES" => Operator::Matches,
                "LIKE" => Operator::Like,
                "BEGINSWITH" => Operator::BeginsWith,
                "ENDSWITH" => Operator::EndsWith,
                "CONTAINS" => Operator::Contains,
                "IN" => Operator::In,
                "BETWEEN" => Operator::Between,
                _ => return None,
            },
            _ => return None,
        };
        self.position += 1;
        let mut options = 0;
        if self.symbol("[") {
            let Some(Token::Word(letters)) = self.tokens.get(self.position) else {
                return None;
            };
            for letter in letters.chars() {
                options |= match letter {
                    'c' | 'C' => NSCaseInsensitivePredicateOption,
                    'd' | 'D' => NSDiacriticInsensitivePredicateOption,
                    'n' | 'N' => NSNormalizedPredicateOption,
                    // Compare according to the locale
                    'l' | 'L' => 0,
                    _ => return None,
                };
            }
            self.position += 1;
            if !self.symbol("]") {
                return None;
            }
        }
        Some((operator, options))
    }

    fn expression(&mut self) -> Option<Rc<Expr>> {
        self.binary(&[("+", "add:to:"), ("-", "from:subtract:")], |parser| {
            parser.binary(&[("*", "multiply:by:"), ("/", "divide:by:")], |parser| {
                parser.binary(&[("**", "raise:toPower:")], Self::unary)
            })
        })
    }

    /// Operators with the same precedence.
    fn binary(
        &mut self,
        operators: &[(&str, &str)],
        part: fn(&mut Self) -> Option<Rc<Expr>>,
    ) -> Option<Rc<Expr>> {
        let mut left = part(self)?;
        loop {
            let function = operators
                .iter()
                .find(|&&(symbol, _)| self.symbol(symbol))
                .map(|&(_, function)| function);
            let Some(function) = function else {
                return Some(left);
            };
            let Some(right) = part(self) else {
                release_expr(self.env, left);
                return None;
            };
            left = Rc::new(Expr::Function(function.to_string(), vec![left, right]));
        }
    }

    fn unary(&mut self) -> Option<Rc<Expr>> {
        if !self.symbol("-") {
            return self.postfix();
        }
        match self.tokens.get(self.position) {
            Some(&Token::Integer(value)) => {
                self.position += 1;
                let number: id = msg_class![self.env; NSNumber numberWithLongLong:(-value)];
                Some(self.constant(number))
            }
            Some(&Token::Float(value)) => {
                self.position += 1;
                let number: id = msg_class![self.env; NSNumber numberWithDouble:(-value)];
                Some(self.constant(number))
            }
            _ => {
                let value = self.unary()?;
                Some(Rc::new(Expr::Function("negate:".to_string(), vec![value])))
            }
        }
    }

    fn constant(&mut self, value: id) -> Rc<Expr> {
        retain(self.env, value);
        Rc::new(Expr::Constant(value))
    }

    fn text(&mut self, text: &str) -> Rc<Expr> {
        Rc::new(Expr::Constant(ns_string::from_rust_string(
            self.env,
            text.to_string(),
        )))
    }

    /// A value and the `.key` and `[index]` that follow it.
    fn postfix(&mut self) -> Option<Rc<Expr>> {
        let mut value = self.primary()?;
        loop {
            if self.symbol(".") {
                let (Some(Token::Word(key)) | Some(Token::Key(key))) =
                    self.tokens.get(self.position).cloned()
                else {
                    release_expr(self.env, value);
                    return None;
                };
                self.position += 1;
                value = match &*value {
                    Expr::Evaluated => Rc::new(Expr::KeyPath(key)),
                    Expr::KeyPath(path) => Rc::new(Expr::KeyPath(format!("{path}.{key}"))),
                    _ => {
                        let key = self.text(&key);
                        Rc::new(Expr::Function(
                            "valueForKeyPath:".to_string(),
                            vec![value, key],
                        ))
                    }
                };
            } else if self.symbol("[") {
                let index = ["FIRST", "LAST", "SIZE"]
                    .into_iter()
                    .find(|keyword| self.keyword(keyword));
                let index = match index {
                    Some(keyword) => Some(self.text(keyword)),
                    None => self.expression(),
                };
                let Some(index) = index else {
                    release_expr(self.env, value);
                    return None;
                };
                value = Rc::new(Expr::Function(
                    "objectFrom:withIndex:".to_string(),
                    vec![value, index],
                ));
                if !self.symbol("]") {
                    release_expr(self.env, value);
                    return None;
                }
            } else {
                return Some(value);
            }
        }
    }

    /// Expressions until the closing symbol.
    fn list(&mut self, end: &str) -> Option<Vec<Rc<Expr>>> {
        let mut parts = Vec::new();
        if self.symbol(end) {
            return Some(parts);
        }
        loop {
            let part = self.expression();
            let complete = part.is_some();
            parts.extend(part);
            if complete && self.symbol(end) {
                return Some(parts);
            }
            if !complete || !self.symbol(",") {
                for part in parts {
                    release_expr(self.env, part);
                }
                return None;
            }
        }
    }

    fn primary(&mut self) -> Option<Rc<Expr>> {
        if self.symbol("(") {
            let value = self.expression()?;
            if !self.symbol(")") {
                release_expr(self.env, value);
                return None;
            }
            return Some(value);
        }
        if self.symbol("{") {
            return Some(Rc::new(Expr::Aggregate(self.list("}")?)));
        }
        let token = self.tokens.get(self.position)?.clone();
        self.position += 1;
        Some(match token {
            Token::Text(text) => self.text(&text),
            Token::Object(object) => self.constant(object),
            Token::Integer(value) => {
                let number: id = msg_class![self.env; NSNumber numberWithLongLong:value];
                self.constant(number)
            }
            Token::Float(value) => {
                let number: id = msg_class![self.env; NSNumber numberWithDouble:value];
                self.constant(number)
            }
            Token::Variable(name) => Rc::new(Expr::Variable(name)),
            Token::Key(path) => Rc::new(Expr::KeyPath(path)),
            Token::Word(word) => {
                if self.symbol("(") {
                    let arguments = self.list(")")?;
                    return Some(Rc::new(Expr::Function(word, arguments)));
                }
                let keyword = word.to_ascii_uppercase();
                if RESERVED.contains(&&*keyword) {
                    return None;
                }
                match &*keyword {
                    "SELF" => Rc::new(Expr::Evaluated),
                    "NIL" | "NULL" => Rc::new(Expr::Constant(nil)),
                    "TRUE" | "YES" => {
                        let number: id = msg_class![self.env; NSNumber numberWithBool:true];
                        self.constant(number)
                    }
                    "FALSE" | "NO" => {
                        let number: id = msg_class![self.env; NSNumber numberWithBool:false];
                        self.constant(number)
                    }
                    _ => Rc::new(Expr::KeyPath(word)),
                }
            }
            Token::Symbol(_) => return None,
        })
    }
}

#[test]
fn predicate_tokens() {
    let mut conversions = Vec::new();
    let tokens = tokenize(
        "a.@count>=-1.5e2 && #in LIKE[cd]'it\\'s %@' OR x == %lld",
        |conversion| {
            conversions.push(conversion.to_string());
            Token::Integer(7)
        },
    )
    .unwrap();
    let word = |text: &str| Token::Word(text.to_string());
    assert_eq!(
        tokens,
        [
            word("a"),
            Token::Symbol("."),
            word("@count"),
            Token::Symbol(">="),
            Token::Symbol("-"),
            Token::Float(150.0),
            Token::Symbol("&&"),
            Token::Key("in".to_string()),
            word("LIKE"),
            Token::Symbol("["),
            word("cd"),
            Token::Symbol("]"),
            Token::Text("it's %@".to_string()),
            word("OR"),
            word("x"),
            Token::Symbol("=="),
            Token::Integer(7),
        ]
    );
    assert_eq!(conversions, ["lld"]);
    assert_eq!(tokenize("a == 'open", |_| unreachable!()), None);
}
