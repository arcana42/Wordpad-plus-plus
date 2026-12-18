//! Running page content is kept separate from the continuous editing surface.
use crate::odt::{Block, Text};
use std::sync::Arc;

// Neither character can occur as literal text in an XML 1.0 document.
pub const PAGE: char = '\u{1}';
pub const TOTAL: char = '\u{2}';

pub fn field(instruction: &str) -> Option<char> {
    match instruction
        .split_whitespace()
        .next()?
        .to_ascii_uppercase()
        .as_str()
    {
        "PAGE" => Some(PAGE),
        "NUMPAGES" => Some(TOTAL),
        _ => None,
    }
}
pub type Variants = [Option<Arc<Text>>; 3];
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Parts {
    // Default, first page, even pages. Some(empty) explicitly suppresses a variant.
    pub header: Variants,
    pub start: Option<usize>,
}
impl Parts {
    pub fn present(&self) -> bool {
        self.header.iter().any(Option::is_some)
    }
    pub fn get(&self, first: bool, number: usize) -> Option<&Text> {
        let variants = &self.header;
        let index = if first && variants[1].is_some() {
            1
        } else if number.is_multiple_of(2) {
            2
        } else {
            0
        };
        variants[index].as_deref().or(variants[0].as_deref())
    }
    pub fn summary(&self) -> Option<(String, u16)> {
        let doc = self.get(true, self.start.unwrap_or(1))?;
        let mut words = Vec::new();
        let mut align = 1;
        for b in doc.iter().take(8) {
            let mut add = |p: &crate::odt::Paragraph| {
                if words.is_empty() {
                    align = p.layout.align;
                }
                if !p.extra.images.is_empty() {
                    words.push("▧".into());
                }
                let mut line = String::new();
                for (_, s) in &p.runs {
                    line.extend(s.chars().take(240));
                    if line.len() > 240 {
                        break;
                    }
                }
                if !line.trim().is_empty() {
                    words.push(line);
                }
            };
            match b {
                Block::Para(p) => add(p),
                Block::Table(t) => {
                    for p in t.rows.iter().flatten().flatten().take(8) {
                        add(p)
                    }
                }
            }
        }
        let value = words
            .join("    ")
            .replace(PAGE, &self.start.unwrap_or(1).to_string())
            .replace('\t', "    ");
        (!value.is_empty()).then_some((value, align))
    }
}
