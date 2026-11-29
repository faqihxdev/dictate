//! Fits a transcript to the text around the cursor. Gemini writes every dictation
//! as a sentence of its own: no leading space, a capital first letter and a final
//! full stop. Inserted into the middle of a sentence, none of those belong.

/// The text just before and after the cursor, or around the selection it replaces.
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct Around {
    pub before: String,
    pub after: String,
}

/// How many characters to read on each side of the cursor.
pub const BEFORE: usize = 40;
pub const AFTER: usize = 3;

#[derive(PartialEq, Debug)]
enum Position {
    SentenceStart,
    MidSentence,
    /// After a colon or something unrecognised: the transcript's capital stays.
    Unsure,
}

pub fn fit(text: &str, around: &Around, names: &[String]) -> String {
    let text = text.trim();
    let Some(first) = text.chars().next() else { return String::new() };
    let mut out = match position(&around.before) {
        Position::SentenceStart => capitalize(text),
        Position::MidSentence if may_lowercase(text, names) => lowercase_first(text),
        _ => text.to_string(),
    };

    if needs_space_before(&around.before) && !",.;:!?)]}”’…".contains(first) {
        out.insert(0, ' ');
    }

    let next = around.after.chars().next();
    let next_on_line = around.after.chars().find(|c| *c != ' ' && *c != '\t' && *c != '\u{a0}');
    // Also before the sentence's own ending, as when adding words just before its full stop.
    let continues = next_on_line.is_some_and(|c| c.is_lowercase() || c.is_ascii_digit() || ",;:).!?…".contains(c));
    if continues && out.ends_with('.') && !out.ends_with("..") {
        out.pop();
    }
    if next.is_some_and(|c| c.is_alphanumeric()) {
        out.push(' ');
    }
    out
}

fn position(before: &str) -> Position {
    let trimmed = before.trim_end();
    if trimmed.is_empty() || before[trimmed.len()..].contains('\n') {
        return Position::SentenceStart;
    }
    let line = trimmed.rsplit('\n').next().unwrap_or(trimmed).trim_start();
    // A list or heading marker alone on its line: "- ", "* ", "• ", "# ".
    if matches!(line, "-" | "*" | "•" | "#" | "##" | "###" | ">") {
        return Position::SentenceStart;
    }
    let last = trimmed.trim_end_matches(['"', '\'', '”', '’', ')', ']']).chars().next_back();
    match last {
        None => Position::Unsure,
        Some('.' | '!' | '?' | '…') => Position::SentenceStart,
        Some(':') => Position::Unsure,
        Some(c) if c.is_alphanumeric() || ",;-–—".contains(c) => Position::MidSentence,
        // An opening quote or bracket: "(", "“", or a quote after a space.
        Some(_) => Position::Unsure,
    }
}

fn needs_space_before(before: &str) -> bool {
    let mut chars = before.chars().rev();
    match chars.next() {
        None => false,
        Some(c) if c.is_whitespace() => false,
        Some('(' | '[' | '{' | '“' | '‘' | '«' | '/' | '@' | '#') => false,
        // A straight quote opens when nothing or a space comes before it.
        Some('"' | '\'') => chars.next().is_some_and(|c| !c.is_whitespace() && !"([{".contains(c)),
        Some(_) => true,
    }
}

/// Gemini capitalises every first word, so a capital alone doesn't mark a name.
/// Words with other capitals (GitHub, NASA), "I" and dictionary terms keep theirs.
fn may_lowercase(text: &str, names: &[String]) -> bool {
    let word: String = text.split_whitespace().next().unwrap_or("").chars().take_while(|c| c.is_alphanumeric() || *c == '\'' || *c == '’').collect();
    let mut chars = word.chars();
    let Some(first) = chars.next() else { return false };
    if !first.is_uppercase() || chars.any(|c| c.is_uppercase()) {
        return false;
    }
    if word == "I" || word.starts_with("I'") || word.starts_with("I’") {
        return false;
    }
    // A term counts when the text starts with its first word as a whole word, so
    // "Gemini's", "Node.js" and "C++" keep their capitals too.
    !names.iter().filter_map(|name| name.split_whitespace().next()).any(|term| {
        text.strip_prefix(term).is_some_and(|rest| !rest.starts_with(char::is_alphanumeric))
    })
}

fn lowercase_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_lowercase().chain(chars).collect()).unwrap_or_default()
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(before: &str, after: &str, text: &str) -> String {
        fit(text, &Around { before: before.into(), after: after.into() }, &["Claude Code".into(), "Gemini".into()])
    }

    #[test]
    fn empty_field_is_unchanged() {
        assert_eq!(at("", "", "Hello there."), "Hello there.");
    }

    #[test]
    fn spaces_after_a_word_but_not_after_a_space() {
        assert_eq!(at("Hello there.", "", "How are you?"), " How are you?");
        assert_eq!(at("Hello there. ", "", "How are you?"), "How are you?");
        assert_eq!(at("Hello there.\n", "", "how are you?"), "How are you?");
    }

    #[test]
    fn continues_a_sentence_in_lowercase() {
        assert_eq!(at("I think", "", "That works."), " that works.");
        assert_eq!(at("I think ", "", "That works."), "that works.");
        assert_eq!(at("Yes, and", "", "I agree."), " I agree.");
        assert_eq!(at("we use", "", "GitHub for that."), " GitHub for that.");
        assert_eq!(at("ask", "", "Gemini about it."), " Gemini about it.");
    }

    #[test]
    fn drops_the_full_stop_when_the_sentence_carries_on() {
        assert_eq!(at("I think ", " works well.", "The new build."), "the new build");
        assert_eq!(at("I think ", "works", "The new build."), "the new build ");
        assert_eq!(at("Done. ", "The rest", "All fixed."), "All fixed. ");
        assert_eq!(at("Wait", "...", "Really?"), " really?");
        assert_eq!(at("I think it works", ".", "Really well."), " really well");
        assert_eq!(at("Are you sure", "?", "About that."), " about that");
    }

    #[test]
    fn dictionary_terms_keep_capitals_with_suffixes_and_symbols() {
        let at = |before: &str, text: &str, names: &[&str]| {
            let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
            fit(text, &Around { before: before.into(), after: String::new() }, &names)
        };
        assert_eq!(at("I read ", "Gemini's output.", &["Gemini"]), "Gemini's output.");
        assert_eq!(at("we use ", "Node.js here.", &["Node.js"]), "Node.js here.");
        assert_eq!(at("written in ", "C++.", &["C++"]), "C++.");
        assert_eq!(at("I read ", "Geminis.", &["Gemini"]), "geminis.");
    }

    #[test]
    fn opening_marks_take_no_space() {
        assert_eq!(at("see (", "", "The docs."), "The docs.");
        assert_eq!(at("he said \"", "", "Okay."), "Okay.");
        assert_eq!(at("word\"", "", "Next."), " next.");
        assert_eq!(at("Note:", "", "Bring a pen."), " Bring a pen.");
    }

    #[test]
    fn list_markers_start_a_sentence() {
        assert_eq!(at("Shopping\n- ", "", "milk."), "Milk.");
        assert_eq!(at("1. ", "", "first item."), "First item.");
    }
}
