//! Takes the macros out of C++ that a parser without a preprocessor stumbles over. What is
//! taken out becomes spaces, so every offset and line stays what it was.

use std::ops::Range;

/// `source` without the macros that hide the declaration they are in, which are recognized by
/// where they stand.
pub(crate) fn readable(source: &str) -> String {
    let tokens = tokens(source);
    let mut out = Blanked::new(source);
    for at in 0..tokens.len() {
        out.replace_found(names_in_front_of_types(source, &tokens, at), b"");
        out.replace_found(annotations(source, &tokens, at), b"");
        out.replace_found(names_behind_if(source, &tokens, at), b"");
        out.replace_found(test_arguments(source, &tokens, at), b"");
        out.replace_found(template_parameters(source, &tokens, at), b"int");
    }
    out.text()
}

/// `source` without the macros that stand where a modifier would, or alone, or open a block
/// of a function: `FMT_CONSTEXPR auto size()`, `FMT_BEGIN_NAMESPACE`,
/// `CATCH_TRY { ... } CATCH_ANON(Failure&) { ... }`.
pub(crate) fn without_modifiers(source: &str) -> String {
    let tokens = tokens(source);
    let mut out = Blanked::new(source);
    for at in 0..tokens.len() {
        if !is_macro(source, &tokens[at]) {
            continue;
        }
        let is_start = match at.checked_sub(1).map(|i| &tokens[i]) {
            Some(before) => {
                matches!(
                    before.kind,
                    Kind::Word | Kind::Mark(b';' | b'{' | b'}' | b'>' | b':')
                ) || is_alone(source, &tokens[at])
            }
            None => true,
        };
        let is_plain = tokens
            .get(at + 1)
            .is_none_or(|t| t.kind != Kind::Mark(b'('));
        let end = if is_plain {
            at
        } else {
            closing(&tokens, at + 1)
        };
        let is_modifier = match tokens.get(end + 1) {
            Some(next) if next.kind == Kind::Word => {
                !matches!(next.text(source), "else" | "while" | "operator")
            }
            Some(next) if next.kind == Kind::Mark(b'{') => {
                is_plain
                    || at.checked_sub(1).is_some_and(|before| {
                        let before = &tokens[before];
                        before.kind == Kind::Mark(b'}')
                            && !source[before.range.end..tokens[at].range.start].contains('\n')
                    })
            }
            Some(_) => false,
            None => true,
        };
        let whole = Token {
            kind: Kind::Word,
            range: tokens[at].range.start..tokens[end].range.end,
        };
        if is_start && (is_modifier || (is_plain && is_alone(source, &whole))) {
            out.replace(whole.range, b"");
        }
    }
    out.text()
}

/// `source` without its conditional directives (`#if`, `#else`, `#endif` and the like). A
/// condition can't be parsed when a directive splits it in the middle, and the damage runs
/// on: the statement swallows the closing braces behind it, and the functions there are
/// lost. Without the directives every branch is read, as if all the macros were defined.
pub(crate) fn without_conditional_directives(source: &str) -> String {
    const CONDITIONALS: [&str; 8] = [
        "if", "ifdef", "ifndef", "elif", "elifdef", "elifndef", "else", "endif",
    ];
    let mut out = Blanked::new(source);
    let mut continued = false;
    let mut start = 0;
    for line in source.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        let directive = body.trim_start().strip_prefix('#').is_some_and(|rest| {
            let rest = rest.trim_start();
            let end = rest.find(|c: char| !is_word(c)).unwrap_or(rest.len());
            CONDITIONALS.contains(&&rest[..end])
        });
        if directive || continued {
            out.replace(start..start + body.len(), b"");
            continued = body.ends_with('\\');
        }
        start += line.len();
    }
    out.text()
}

/// Whether a name is written the way macros are: `LEVELDB_EXPORT`.
pub(crate) fn is_macro_name(name: &str) -> bool {
    name.len() > 2
        && name.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
        && name.contains(|c: char| c.is_ascii_uppercase())
        && !name.contains(|c: char| c.is_lowercase())
}

/// Whether a macro of this name declares a test: `TEST_F`, `TEMPLATE_TEST_CASE`, `SCENARIO`.
pub(crate) fn is_test_name(name: &str) -> bool {
    is_macro_name(name) && (name.contains("TEST") || name.contains("SCENARIO"))
}

/// The macro in `class LEVELDB_EXPORT Slice {`. With it, the whole class reads as a function.
fn names_in_front_of_types(source: &str, tokens: &[Token], at: usize) -> Option<Range<usize>> {
    let keyword = tokens[at].text(source);
    let is_name = is_macro(source, tokens.get(at + 1)?);
    if !matches!(keyword, "class" | "struct" | "union" | "enum") || !is_name {
        return None;
    }
    let end = match tokens.get(at + 2)?.kind {
        Kind::Mark(b'(') => closing(tokens, at + 2),
        _ => at + 1,
    };
    let name = tokens.get(end + 1)?;
    let behind = tokens.get(end + 2)?;
    let is_type = name.kind == Kind::Word
        && name.text(source) != "final"
        && (matches!(behind.kind, Kind::Mark(b'{' | b':' | b'<'))
            || behind.text(source) == "final");
    is_type.then(|| tokens[at + 1].range.start..tokens[end].range.end)
}

/// The macro in `void Lock() EXCLUSIVE_LOCKS_REQUIRED(mutex_) {` and in
/// `int count_ GUARDED_BY(mutex_);`. With it, the macro reads as the function.
fn annotations(source: &str, tokens: &[Token], at: usize) -> Option<Range<usize>> {
    if !is_macro(source, &tokens[at]) {
        return None;
    }
    let end = match tokens.get(at + 1)?.kind {
        Kind::Mark(b'(') => closing(tokens, at + 1),
        _ => at,
    };
    let behind = tokens.get(end + 1)?;
    let is_end =
        matches!(behind.kind, Kind::Mark(b'{' | b';' | b'=' | b':')) || is_macro(source, behind);
    if !is_end {
        return None;
    }
    let mut before = at.checked_sub(1)?;
    // Past the annotations and qualifiers in front of it.
    loop {
        let token = &tokens[before];
        if matches!(
            token.text(source),
            "const" | "override" | "final" | "noexcept"
        ) {
            before = before.checked_sub(1)?;
        } else if token.kind == Kind::Mark(b')') {
            let name = opening(tokens, before)?.checked_sub(1)?;
            let word = tokens[name].text(source);
            if is_macro_name(word) && name > 0 && tokens[name - 1].kind == Kind::Mark(b')') {
                before = name - 1;
                continue;
            }
            let is_function = tokens[name].kind == Kind::Word
                && !is_macro_name(word)
                && !matches!(word, "if" | "for" | "while" | "switch" | "catch" | "return");
            let is_operator = name > 0 && tokens[name - 1].text(source) == "operator";
            return (is_function || is_operator)
                .then(|| tokens[at].range.start..tokens[end].range.end);
        } else {
            break;
        }
    }
    // A variable has a type and a name in front of the macro.
    let (name, of) = (&tokens[at - 1], &tokens[at.checked_sub(2)?]);
    let is_type = matches!(of.kind, Kind::Mark(b'>' | b'*' | b'&'))
        || (of.kind == Kind::Word && !is_keyword(of.text(source)));
    let is_variable = end > at
        && matches!(behind.kind, Kind::Mark(b';' | b'='))
        && name.kind == Kind::Word
        && !is_keyword(name.text(source))
        && is_type;
    is_variable.then(|| tokens[at].range.start..tokens[end].range.end)
}

/// The macro in `if FMT_CONSTEXPR (is_big<T>()) {`.
fn names_behind_if(source: &str, tokens: &[Token], at: usize) -> Option<Range<usize>> {
    let is_condition = tokens[at.checked_sub(1)?].text(source) == "if"
        && is_macro(source, &tokens[at])
        && tokens.get(at + 1)?.kind == Kind::Mark(b'(');
    is_condition.then(|| tokens[at].range.clone())
}

/// What stands between the parentheses of `TEST_CASE("opens a block") {`. Without it that
/// reads as a function.
fn test_arguments(source: &str, tokens: &[Token], at: usize) -> Option<Range<usize>> {
    let is_start = at == 0 || matches!(tokens[at - 1].kind, Kind::Mark(b'}' | b';' | b'{' | b')'));
    if !is_start || !is_test_name(tokens[at].text(source)) {
        return None;
    }
    if tokens.get(at + 1)?.kind != Kind::Mark(b'(') {
        return None;
    }
    let end = closing(tokens, at + 1);
    (tokens.get(end + 1)?.kind == Kind::Mark(b'{'))
        .then(|| tokens[at + 1].range.end..tokens[end].range.start)
}

/// The macro in `template <typename T, FMT_ENABLE_IF(is_integral<T>::value)>`, which stands
/// for a whole parameter.
fn template_parameters(source: &str, tokens: &[Token], at: usize) -> Option<Range<usize>> {
    let opens = matches!(
        tokens.get(at.checked_sub(1)?)?.kind,
        Kind::Mark(b',' | b'<')
    );
    if !opens || !is_macro(source, &tokens[at]) {
        return None;
    }
    if tokens.get(at + 1)?.kind != Kind::Mark(b'(') {
        return None;
    }
    let end = closing(tokens, at + 1);
    if !matches!(tokens.get(end + 1)?.kind, Kind::Mark(b'>' | b',')) {
        return None;
    }
    let mut depth = 0_usize;
    for (index, token) in tokens[..at].iter().enumerate().rev() {
        match token.kind {
            Kind::Mark(b'>' | b')') => depth += 1,
            Kind::Mark(b'<' | b'(') if depth > 0 => depth -= 1,
            Kind::Mark(b'<') => {
                let is_template = index > 0 && tokens[index - 1].text(source) == "template";
                return is_template.then(|| tokens[at].range.start..tokens[end].range.end);
            }
            Kind::Mark(b';' | b'{' | b'}' | b'(') => return None,
            _ => {}
        }
    }
    None
}

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "const"
            | "static"
            | "constexpr"
            | "inline"
            | "extern"
            | "mutable"
            | "return"
            | "else"
            | "new"
            | "typename"
            | "throw"
            | "case"
            | "goto"
            | "using"
            | "typedef"
    )
}

fn is_macro(source: &str, token: &Token) -> bool {
    token.kind == Kind::Word && is_macro_name(token.text(source))
}

/// Whether nothing else is on its lines.
fn is_alone(source: &str, token: &Token) -> bool {
    let before = source[..token.range.start].rsplit('\n').next();
    let behind = source[token.range.end..].split('\n').next();
    before.is_none_or(|b| b.trim().is_empty()) && behind.is_none_or(|b| b.trim().is_empty())
}

/// The bracket closing the one at `open`, or the last token.
fn closing(tokens: &[Token], open: usize) -> usize {
    let mut depth = 0_usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token.kind {
            Kind::Mark(b'(') => depth += 1,
            Kind::Mark(b')') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index;
                }
            }
            _ => {}
        }
    }
    tokens.len().saturating_sub(1)
}

fn opening(tokens: &[Token], close: usize) -> Option<usize> {
    let mut depth = 0_usize;
    for (index, token) in tokens[..=close].iter().enumerate().rev() {
        match token.kind {
            Kind::Mark(b')') => depth += 1,
            Kind::Mark(b'(') => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Word,
    /// A number, a string or a character.
    Literal,
    Mark(u8),
}

struct Token {
    kind: Kind,
    range: Range<usize>,
}

impl Token {
    fn text<'a>(&self, source: &'a str) -> &'a str {
        source.get(self.range.clone()).unwrap_or_default()
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The tokens of `source`, without comments and preprocessor lines.
fn tokens(source: &str) -> Vec<Token> {
    let mut found: Vec<Token> = Vec::new();
    let mut at = 0;
    let mut is_line_start = true;
    while let Some(c) = source[at..].chars().next() {
        let rest = &source[at..];
        let mut add = |kind: Kind, length: usize| {
            found.push(Token {
                kind,
                range: at..at + length,
            });
            length
        };
        let length = match c {
            '\n' => {
                is_line_start = true;
                at += 1;
                continue;
            }
            _ if c.is_whitespace() => {
                at += c.len_utf8();
                continue;
            }
            '#' if is_line_start => directive_length(rest),
            '/' if rest.starts_with("//") => rest.find('\n').unwrap_or(rest.len()),
            '/' if rest.starts_with("/*") => rest.find("*/").map_or(rest.len(), |end| end + 2),
            '"' | '\'' => add(Kind::Literal, quoted_length(rest, c)),
            _ if c.is_ascii_digit() => {
                let end = rest.find(|c: char| !is_word(c) && c != '\'' && c != '.');
                add(Kind::Literal, end.unwrap_or(rest.len()))
            }
            _ if is_word(c) => {
                let end = rest.find(|c: char| !is_word(c)).unwrap_or(rest.len());
                let is_raw = matches!(&rest[..end], "R" | "LR" | "uR" | "UR" | "u8R");
                match rest[end..].strip_prefix('"').filter(|_| is_raw) {
                    Some(raw) => add(Kind::Literal, end + 1 + raw_length(raw)),
                    None => add(Kind::Word, end),
                }
            }
            _ if c.is_ascii() => add(Kind::Mark(c as u8), 1),
            _ => c.len_utf8(),
        };
        is_line_start = false;
        at += length;
    }
    found
}

/// The length of a preprocessor line and the lines it continues on.
fn directive_length(rest: &str) -> usize {
    let mut length = 0;
    for line in rest.split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        length += body.len();
        if !body.ends_with('\\') {
            break;
        }
        length += line.len() - body.len();
    }
    length
}

fn quoted_length(rest: &str, quote: char) -> usize {
    let mut is_escaped = false;
    for (index, c) in rest.char_indices().skip(1) {
        match c {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '\n' => return index,
            _ if c == quote => return index + 1,
            _ => {}
        }
    }
    rest.len()
}

/// The length of `end(text)end"`, which starts behind the quote.
fn raw_length(raw: &str) -> usize {
    let Some(open) = raw.find('(') else {
        return raw.len();
    };
    let close = format!("){}\"", &raw[..open]);
    raw.find(&close).map_or(raw.len(), |at| at + close.len())
}

/// A copy of a text with parts of it written over.
struct Blanked {
    bytes: Vec<u8>,
}

impl Blanked {
    fn new(source: &str) -> Self {
        Self {
            bytes: source.as_bytes().to_vec(),
        }
    }

    fn replace_found(&mut self, range: Option<Range<usize>>, with: &[u8]) {
        if let Some(range) = range {
            self.replace(range, with);
        }
    }

    fn replace(&mut self, range: Range<usize>, with: &[u8]) {
        for (index, byte) in self.bytes[range].iter_mut().enumerate() {
            if !matches!(byte, b'\n' | b'\r') {
                *byte = with.get(index).copied().unwrap_or(b' ');
            }
        }
    }

    fn text(self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }
}
