pub(super) fn tokenize(source: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {}
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut closed = false;
                while let Some(c) = chars.next() {
                    if c == '*' && chars.peek() == Some(&'/') {
                        chars.next();
                        closed = true;
                        break;
                    }
                }
                if !closed {
                    return Err("unterminated comment".into());
                }
            }
            ':' | '{' | '}' | ';' | '(' | ')' | '[' | ']' | ',' | '=' | '?' => {
                tokens.push(c.to_string())
            }
            '"' => {
                let mut literal = String::from('"');
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some(c) => literal.push(c),
                        None => return Err("unterminated string".into()),
                    }
                }
                literal.push('"');
                tokens.push(literal);
            }
            '.' if chars.clone().take(2).eq(['.', '.']) => {
                chars.next();
                chars.next();
                tokens.push("...".into());
            }
            c if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') => {
                let mut word = c.to_string();
                // `.` continues a word (`1.5`) unless it starts `...`.
                while let Some(&next) = chars.peek() {
                    let continues = next.is_ascii_alphanumeric()
                        || next == '_'
                        || (next == '.' && !starts_ellipsis(&chars));
                    if !continues {
                        break;
                    }
                    word.push(next);
                    chars.next();
                }
                tokens.push(word);
            }
            _ => return Err(format!("unsupported IDL character: {c}")),
        }
    }
    Ok(tokens)
}

/// Whether the next three characters are `...`.
fn starts_ellipsis(chars: &std::iter::Peekable<std::str::Chars>) -> bool {
    chars.clone().take(3).eq(['.', '.', '.'])
}

pub(super) struct Tokens<'a> {
    tokens: std::iter::Peekable<std::slice::Iter<'a, String>>,
}

impl<'a> Tokens<'a> {
    pub(super) fn new(tokens: &'a [String]) -> Self {
        Self {
            tokens: tokens.iter().peekable(),
        }
    }

    pub(super) fn peek(&mut self) -> Option<&'a str> {
        self.tokens.peek().map(|t| t.as_str())
    }

    pub(super) fn next(&mut self) -> Option<&'a str> {
        self.tokens.next().map(|t| t.as_str())
    }

    pub(super) fn eat(&mut self, expected: &str) -> bool {
        let found = self.peek() == Some(expected);
        if found {
            self.next();
        }
        found
    }

    pub(super) fn expect(&mut self, expected: &str) -> Result<(), String> {
        match self.next() {
            Some(token) if token == expected => Ok(()),
            token => Err(format!("expected {expected:?}, got {token:?}")),
        }
    }

    pub(super) fn identifier(&mut self) -> Result<String, String> {
        match self.next() {
            Some(token) if token.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') => {
                // A leading underscore escapes a keyword (WebIDL §2.2).
                Ok(token.strip_prefix('_').unwrap_or(token).into())
            }
            token => Err(format!("expected identifier, got {token:?}")),
        }
    }
}
