//! The messages of the program in the language of the person.
//!
//! In the code they are all in English, and `tr` looks for each one in the same
//! file where Slint finds the texts of the window. Only the window changes the
//! language: the command line stays in English, like its options.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;

/// The name of the folder in `lang`. It is not `pt_BR` because Slint would not
/// find out that the decimals have a comma.
pub const PORTUGUESE: &str = "pt";
pub const ENGLISH: &str = "en";
static TRANSLATIONS: LazyLock<HashMap<&str, &str>> =
    LazyLock::new(|| read(include_str!("../lang/pt/LC_MESSAGES/stickark.po")));
static IN_PORTUGUESE: AtomicBool = AtomicBool::new(false);

/// Changes the language: "en" or "pt". There must be a window already.
pub fn use_language(code: &str) -> Result<()> {
    slint::select_bundled_translation(code)?;
    IN_PORTUGUESE.store(code == PORTUGUESE, Ordering::Relaxed);
    Ok(())
}

/// Translates a message.
pub fn tr(message: &'static str) -> &'static str {
    if !IN_PORTUGUESE.load(Ordering::Relaxed) {
        return message;
    }
    TRANSLATIONS.get(message).copied().unwrap_or(message)
}

/// Translates a message and then replaces each `{}` with a value.
pub fn tr_with(message: &'static str, values: &[&dyn Display]) -> String {
    fill(tr(message), values)
}

/// A number with one digit after the comma, or the point.
pub fn decimal(value: f64) -> String {
    let text = format!("{value:.1}");
    if IN_PORTUGUESE.load(Ordering::Relaxed) {
        text.replace('.', ",")
    } else {
        text
    }
}

fn fill(message: &str, values: &[&dyn Display]) -> String {
    let mut pieces = message.split("{}");
    let mut text = pieces.next().unwrap_or_default().to_string();
    for (value, piece) in values.iter().zip(pieces) {
        text += &format!("{value}{piece}");
    }
    text
}

/// Reads a file of translations, where each message is in a single line:
///
/// ```text
/// msgid "Remove"
/// msgstr "Remover"
/// ```
fn read(file: &str) -> HashMap<&str, &str> {
    let mut message = "";
    let mut translations = HashMap::new();
    for line in file.lines() {
        if let Some(text) = inside(line, "msgid") {
            message = text;
        } else if let Some(text) = inside(line, "msgstr") {
            translations.insert(message, text);
        }
    }
    translations
}

/// The text between quotes in a line that starts with `name`.
fn inside<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    line.strip_prefix(name)?
        .strip_prefix(" \"")?
        .strip_suffix('"')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::fs;

    /// These come from Slint itself: the menu of its text fields, and the
    /// credits.
    const FROM_SLINT: [&str; 3] = ["Redo", "Select All", "Version {}"];

    /// The first text after each `call` in the files of a folder.
    fn texts_in(folder: &str, call: &str) -> HashSet<String> {
        let mut texts = HashSet::new();
        for file in fs::read_dir(folder).unwrap() {
            let code = fs::read_to_string(file.unwrap().path()).unwrap();
            let code = code.split("#[cfg(test)]").next().unwrap();
            for rest in code.split(call).skip(1) {
                let text = rest.trim_start().strip_prefix('"');
                texts.extend(text.map(|text| text.split('"').next().unwrap().to_string()));
            }
        }
        texts
    }

    #[test]
    fn everything_is_translated() {
        let mut texts = texts_in("ui", "@tr(");
        assert!(texts.len() > 60);
        texts.extend(texts_in("src", "tr("));
        texts.extend(texts_in("src", "tr_with("));
        texts.extend(FROM_SLINT.map(String::from));

        let translated: HashSet<String> = TRANSLATIONS
            .keys()
            .filter(|text| !text.is_empty())
            .map(|text| text.to_string())
            .collect();
        let missing: Vec<_> = texts.difference(&translated).collect();
        assert!(missing.is_empty(), "without translation: {missing:#?}");
        let unused: Vec<_> = translated.difference(&texts).collect();
        assert!(unused.is_empty(), "no longer in the program: {unused:#?}");
    }

    #[test]
    fn translations_have_the_same_blanks() {
        for (message, translation) in TRANSLATIONS.iter() {
            let blanks = |text: &str| text.matches("{}").count();
            assert_eq!(blanks(message), blanks(translation), "{message}");
            // `read` does not understand these
            assert!(message.is_empty() || !(message.contains('\\') || translation.contains('\\')));
        }
    }

    #[test]
    fn fills_the_blanks_in_order() {
        assert_eq!(fill("from {} to {}", &[&2, &"three"]), "from 2 to three");
        assert_eq!(fill("nothing", &[]), "nothing");
    }

    #[test]
    fn without_a_window_everything_is_in_english() {
        assert_eq!(tr("the pack is empty"), "the pack is empty");
        assert_eq!(decimal(1.25), "1.2");
    }
}
