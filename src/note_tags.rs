//! OneNote's note tags, shown as a symbol in front of the text they are on.
//! Vaults show their tasks the same way.
use crate::odt::Font;

pub const TO_DO: char = '\u{2610}';
pub const DONE: char = '\u{2611}';
const OTHER: char = '\u{1f3f7}';

/// The tags Wordpad++ makes from a symbol typed or inserted in front of a
/// paragraph: OneNote's shape and name for it, and the tag's number.
const NEW: [(char, u16, &str); 7] = [
    (TO_DO, 3, "To Do"),
    ('\u{2605}', 13, "Important"),
    ('\u{2753}', 15, "Question"),
    ('\u{2757}', 17, "Critical"),
    ('\u{1f4a1}', 21, "Idea"),
    ('\u{260e}', 18, "Phone number"),
    ('\u{1f3e0}', 23, "Address"),
];
/// The shapes that have a symbol of their own ([MS-ONE] 2.3.86).
const SHAPES: &[(&[u16], char)] = &[
    (&[13, 34, 40, 54, 61, 75], '\u{2605}'),
    (&[14, 89, 90, 91, 92, 93], '\u{1f6a9}'),
    (&[15, 111], '\u{2753}'),
    (&[17], '\u{2757}'),
    (&[16, 59, 60, 80], '\u{27a1}'),
    (&[18, 110, 118], '\u{260e}'),
    (&[19, 120, 139], '\u{1f4c5}'),
    (&[20], '\u{23f0}'),
    (&[21], '\u{1f4a1}'),
    (&[22], '\u{1f4cc}'),
    (&[23], '\u{1f3e0}'),
    (&[24], '\u{1f4ac}'),
    (&[25], '\u{1f642}'),
    (&[26], '\u{1f3c5}'),
    (&[27], '\u{1f511}'),
    (&[35, 55, 76], '\u{2714}'),
    (&[46, 47, 67, 68, 87, 88], '\u{2716}'),
    (&[41, 62, 82], '\u{2600}'),
    (&[44, 65, 85], '\u{2602}'),
    (&[38, 42, 58, 63, 79, 83, 39, 81], '\u{1f3af}'),
    (&[106, 107, 108], '\u{2709}'),
    (&[109], '\u{1f4f1}'),
    (&[112], '\u{1f4ce}'),
    (&[113], '\u{2639}'),
    (&[114, 115], '\u{1f464}'),
    (&[116], '\u{1f465}'),
    (&[117], '\u{1f514}'),
    (&[119], '\u{1f339}'),
    (&[121], '\u{1f3b5}'),
    (&[122], '\u{1f3ac}'),
    (&[123], '\u{275d}'),
    (&[124, 125], '\u{1f310}'),
    (&[126], '\u{1f4bb}'),
    (&[127], '\u{2708}'),
    (&[128], '\u{1f697}'),
    (&[130], '\u{1f4ca}'),
    (&[131], '\u{1f512}'),
    (&[132, 133], '\u{1f4d6}'),
    (&[134], '\u{1f4c4}'),
    (&[129, 135], '\u{1f50d}'),
    (&[136], '\u{270f}'),
    (&[137, 138], '\u{1f4b2}'),
    (&[140], '\u{26a1}'),
    (&[141], '\u{2601}'),
    (&[142], '\u{2764}'),
    (&[143], '\u{1f33b}'),
];

fn is_box(shape: u16) -> bool {
    matches!(shape, 1..=12 | 28 | 30 | 32 | 48 | 50 | 52 | 69 | 71 | 73 | 94..=99)
}
/// The symbol for a tag; None for those that only color the text.
pub fn symbol(shape: u16, done: bool) -> Option<char> {
    if is_box(shape) {
        return Some(if done { DONE } else { TO_DO });
    }
    if shape == 0 {
        return None;
    }
    Some(SHAPES.iter().find(|s| s.0.contains(&shape)).map_or(OTHER, |s| s.1))
}
/// The shape, name and number of the tag made from a symbol.
pub fn new_tag(symbol: char) -> Option<(u16, &'static str, u16)> {
    let symbol = if symbol == DONE { TO_DO } else { symbol };
    NEW.iter().position(|t| t.0 == symbol).map(|i| (NEW[i].1, NEW[i].2, i as u16))
}
/// The other state of a check box.
pub fn toggled(c: char) -> Option<char> {
    match c {
        TO_DO => Some(DONE),
        DONE => Some(TO_DO),
        _ => None,
    }
}
/// Whether the character at `at` in a paragraph is a check box of its tags.
pub fn box_at(text: &str, at: usize) -> bool {
    let mut chars = text.chars().skip(at);
    let c = chars.next();
    c.and_then(toggled).is_some() && matches!(chars.next(), None | Some(' ')) && bare(&text.chars().take(at).collect::<String>()).is_empty()
}
/// What pressing a tag's button does to a paragraph, as OneNote does it:
/// characters to delete from a place in it and what to put there. A check
/// box is added, then checked, then taken off; others are put on or off.
pub fn press(text: &str, symbol: char) -> (usize, usize, String) {
    let front = text.chars().count() - bare(text).chars().count();
    match text.chars().take(front).position(|c| same(c, symbol)) {
        Some(at) if text.chars().nth(at) == Some(TO_DO) => (at, 1, DONE.into()),
        Some(at) => (at, 2.min(text.chars().count() - at), String::new()),
        None => (0, 0, format!("{symbol} ")),
    }
}
/// Whether two symbols stand for the same tag, checked or not.
pub fn same(a: char, b: char) -> bool {
    a == b || toggled(a) == Some(b)
}

/// The symbols in front of a text, as the text to put there.
pub fn prefix(symbols: impl Iterator<Item = char>) -> String {
    symbols.flat_map(|c| [c, ' ']).collect()
}
/// Takes the tags off the front of a paragraph: those it `had`, and those
/// new ones are made from.
pub fn take(runs: &[(Font, String)], had: &[char]) -> (Vec<char>, Vec<(Font, String)>) {
    let mut left = had.to_vec();
    let mut tags = vec![];
    let mut runs = runs.to_vec();
    loop {
        let text: String = runs.iter().take_while(|r| r.0.attachment.is_none()).flat_map(|r| r.1.chars()).take(3).collect();
        let mut chars = text.chars();
        let Some(c) = chars.next() else { break };
        let known = left.iter().position(|l| same(*l, c));
        if known.is_none() && new_tag(c).is_none() {
            break;
        }
        let next = chars.next();
        // Emoji can come with a mark asking for their color form.
        let mark = next == Some('\u{fe0f}');
        let after = if mark { chars.next() } else { next };
        if !matches!(after, None | Some(' ' | '\u{a0}')) {
            break;
        }
        if let Some(i) = known {
            left.remove(i);
        }
        tags.push(c);
        let mut drop = 1 + mark as usize + after.is_some() as usize;
        for r in &mut runs {
            while drop > 0 && !r.1.is_empty() {
                r.1.remove(0);
                drop -= 1;
            }
        }
    }
    (tags, runs)
}

/// A text without the symbols of tags in front of it, whichever they are.
pub fn bare(mut text: &str) -> &str {
    loop {
        let mut chars = text.chars();
        let known = |c: char| matches!(c, TO_DO | DONE | OTHER) || SHAPES.iter().any(|s| s.1 == c);
        match (chars.next(), chars.next()) {
            (Some(c), None | Some(' ')) if known(c) => text = chars.as_str(),
            _ => return text,
        }
    }
}
