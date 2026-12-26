//! What the programs that write a document or a presentation read of
//! Markdown: the marks within a line, the lines of lists and of tables.

/// How a stretch of a line is set.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Type {
    /// Bold.
    pub bold: bool,
    /// Italic.
    pub italic: bool,
    /// In the type of a program's text.
    pub code: bool,
    /// Struck through.
    pub struck: bool,
}

/// A stretch of a line in one type.
#[derive(Debug, PartialEq, Eq)]
pub struct Span {
    /// Its text; a line break in it is one in the document.
    pub text: String,
    /// How it is set.
    pub how: Type,
    /// The address it links to, if it is a link.
    pub link: Option<String>,
}

/// The text of a line as stretches, by what Markdown marks in it:
/// `**bold**`, `*italic*`, `` `code` ``, `~~struck~~`, `[text](address)`,
/// and `\` before a character that stands for itself. A mark that is not
/// closed is text.
pub fn spans(text: &str, base: Type) -> Vec<Span> {
    let chars: Vec<char> = text.chars().collect();
    let mut all: Vec<Span> = Vec::new();
    let mut how = base;
    let mut plain = String::new();
    let mut i = 0;
    let mut end = |plain: &mut String, how: Type, link: Option<String>| {
        if !plain.is_empty() {
            all.push(Span {
                text: std::mem::take(plain),
                how,
                link,
            });
        }
    };
    // Whether `mark` stands again after `from`, to close what it opens.
    let closes = |mark: &[char], from: usize| {
        (from..chars.len().saturating_sub(mark.len() - 1))
            .any(|at| chars[at..at + mark.len()] == *mark && chars[at - 1] != '\\')
    };
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let before = i.checked_sub(1).map(|at| chars[at]);
        if how.code && c != '`' {
            plain.push(c);
            i += 1;
            continue;
        }
        match c {
            '\\' if next.is_some_and(|n| n.is_ascii_punctuation()) => {
                plain.push(next.unwrap_or(c));
                i += 2;
                continue;
            }
            '`' if how.code || closes(&['`'], i + 1) => {
                end(&mut plain, how, None);
                how.code = !how.code;
            }
            '*' if next == Some('*')
                && (how.bold || (closes(&['*', '*'], i + 2) && chars.get(i + 2) != Some(&' '))) =>
            {
                end(&mut plain, how, None);
                how.bold = !how.bold;
                i += 1;
            }
            '~' if next == Some('~') && (how.struck || closes(&['~', '~'], i + 2)) => {
                end(&mut plain, how, None);
                how.struck = !how.struck;
                i += 1;
            }
            // A mark of emphasis opens before a word and closes after one;
            // within a word `_` is a character of a name and `*` a sign of
            // multiplication.
            '*' | '_'
                if (how.italic
                    && before.is_some_and(|b| !b.is_whitespace())
                    && (c == '*' || !next.is_some_and(char::is_alphanumeric)))
                    || (!how.italic
                        && next.is_some_and(|n| !n.is_whitespace() && n != c)
                        && !before.is_some_and(char::is_alphanumeric)
                        && closes(&[c], i + 1)) =>
            {
                end(&mut plain, how, None);
                how.italic = !how.italic;
            }
            '[' => {
                // [text](address)
                let close = (i + 1..chars.len()).find(|&at| chars[at] == ']');
                let last = close
                    .filter(|&at| chars.get(at + 1) == Some(&'('))
                    .and_then(|at| (at + 2..chars.len()).find(|&e| chars[e] == ')'));
                match (close, last) {
                    (Some(close), Some(last)) if close > i + 1 && last > close + 2 => {
                        end(&mut plain, how, None);
                        let mut shown: String = chars[i + 1..close].iter().collect();
                        let address: String = chars[close + 2..last].iter().collect();
                        end(&mut shown, how, Some(address.trim().to_string()));
                        i = last;
                    }
                    _ => plain.push(c),
                }
            }
            c => plain.push(c),
        }
        i += 1;
    }
    end(&mut plain, how, None);
    all
}

/// The cells of a line of a table.
pub fn cells(line: &str) -> Vec<String> {
    let inner = line.trim().trim_start_matches('|');
    let inner = inner
        .strip_suffix('|')
        .filter(|i| !i.ends_with('\\'))
        .unwrap_or(inner);
    let mut all = vec![String::new()];
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                if let Some(cell) = all.last_mut() {
                    cell.push('|');
                }
                chars.next();
            }
            '|' => all.push(String::new()),
            c => {
                if let Some(cell) = all.last_mut() {
                    cell.push(c);
                }
            }
        }
    }
    all.iter().map(|cell| cell.trim().to_string()).collect()
}

/// A line of a list: its indent, whether it is numbered, its text.
pub fn item(line: &str) -> Option<(usize, bool, &str)> {
    let indent = line
        .chars()
        .take_while(|c| c.is_whitespace())
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum();
    let rest = line.trim_start();
    if let Some(text) = ["- ", "* ", "+ "].iter().find_map(|m| rest.strip_prefix(m)) {
        return Some((indent, false, text.trim()));
    }
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let after = rest.get(digits..)?;
    let text = after
        .strip_prefix(". ")
        .or_else(|| after.strip_prefix(") "))?;
    (1..=9)
        .contains(&digits)
        .then_some((indent, true, text.trim()))
}
