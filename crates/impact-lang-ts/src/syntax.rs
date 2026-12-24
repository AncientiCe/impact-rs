//! Syntax that the grammar doesn't know, and that would cost it the rest of the file.

/// `source` written as the grammar knows it, with everything still at the same place:
///
/// - `<out T>` and `<in T>` without `out` and `in`
/// - `export type * from` without `type`
/// - a `;` in front of a line that begins with type parameters. The grammar takes
///   `<T>(..): X` below another call signature for more of that one's type. Only in a file
///   that can't have JSX, where such a line can be a tag.
pub(crate) fn as_known(source: &str, is_plain: bool) -> String {
    let mut known = String::with_capacity(source.len());
    for line in source.split_inclusive('\n') {
        let rest = line.trim_start_matches(' ');
        let indent = line.len() - rest.len();
        if is_plain && indent > 0 && rest.starts_with('<') {
            known.push_str(&" ".repeat(indent - 1));
            known.push(';');
        } else {
            known.push_str(&" ".repeat(indent));
        }
        match rest.strip_prefix("export type *") {
            Some(rest) => {
                known.push_str("export      *");
                known.push_str(rest);
            }
            None => push_without_variance(rest, &mut known),
        }
    }
    known
}

fn push_without_variance(line: &str, known: &mut String) {
    let mut rest = line;
    while let Some(next) = rest.chars().next() {
        let modifier = ["in ", "out "].into_iter().find(|m| rest.starts_with(m));
        let named = modifier.map_or("", |m| &rest[m.len()..]);
        let is_modifier = named.starts_with(|c: char| c.is_alphabetic() || c == '$')
            && (known.trim_end().ends_with(['<', ','])
                || known.trim_end_matches(' ').ends_with('\n'));
        let len = match modifier.filter(|_| is_modifier) {
            Some(modifier) => {
                known.push_str(&" ".repeat(modifier.len()));
                modifier.len()
            }
            None => {
                known.push(next);
                next.len_utf8()
            }
        };
        rest = &rest[len..];
    }
}
