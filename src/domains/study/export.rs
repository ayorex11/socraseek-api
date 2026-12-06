//! Download of a study set as a Word document (Q&A revision notes). Paid feature: the
//! entitlement check lives in `service::export`, never in the client.

use anyhow::{Context, Result};
use docx_rs::{AlignmentType, Docx, Paragraph, Run};

use super::models::CardRow;

pub struct ExportCard {
    pub topic: String,
    pub question: String,
    pub answer: String,
    pub deeper_question: String,
    pub deeper_answer: String,
}

impl From<CardRow> for ExportCard {
    fn from(r: CardRow) -> Self {
        Self {
            topic: r.topic,
            question: r.question,
            answer: r.answer,
            deeper_question: r.deeper_question,
            deeper_answer: r.deeper_answer,
        }
    }
}

const GREEN: &str = "1E7E46";

fn heading(text: &str, size_half_pts: usize, color: &str) -> Paragraph {
    Paragraph::new()
        .add_run(Run::new().add_text(text).bold().size(size_half_pts).color(color))
        .style("Normal")
}

/// "- item" lines become bullets; everything else is a normal paragraph.
fn answer_paragraphs(answer: &str) -> Vec<Paragraph> {
    answer
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| match l.strip_prefix("- ") {
            Some(item) => Paragraph::new()
                .add_run(Run::new().add_text(format!("\u{2022}  {item}")))
                .indent(Some(480), None, None, None),
            None => Paragraph::new().add_run(Run::new().add_text(l)),
        })
        .collect()
}

pub fn build_docx(title: &str, cards: Vec<ExportCard>) -> Result<Vec<u8>> {
    let mut doc = Docx::new()
        .add_paragraph(
            Paragraph::new()
                .add_run(Run::new().add_text(title).bold().size(40).color(GREEN))
                .align(AlignmentType::Left),
        )
        .add_paragraph(
            Paragraph::new().add_run(
                Run::new()
                    .add_text("Q&A revision notes - made with SocraSeek. Cover the answer, say it out loud, then check.")
                    .italic()
                    .color("6B7785"),
            ),
        )
        .add_paragraph(Paragraph::new());

    let mut topic: Option<String> = None;
    let mut n = 0;
    for c in cards {
        if topic.as_deref() != Some(c.topic.as_str()) {
            doc = doc.add_paragraph(Paragraph::new()).add_paragraph(heading(&c.topic, 30, GREEN));
            topic = Some(c.topic.clone());
        }
        n += 1;
        doc = doc.add_paragraph(
            Paragraph::new()
                .add_run(Run::new().add_text(format!("Q{n}. ")).bold().color(GREEN))
                .add_run(Run::new().add_text(&c.question).bold()),
        );
        doc = doc.add_paragraph(Paragraph::new().add_run(Run::new().add_text("Answer").bold().color("6B7785")));
        for p in answer_paragraphs(&c.answer) {
            doc = doc.add_paragraph(p);
        }
        if !c.deeper_question.trim().is_empty() {
            doc = doc.add_paragraph(
                Paragraph::new()
                    .add_run(Run::new().add_text("Think further: ").italic().color(GREEN))
                    .add_run(Run::new().add_text(&c.deeper_question).italic()),
            );
            for p in answer_paragraphs(&c.deeper_answer) {
                doc = doc.add_paragraph(p);
            }
        }
        doc = doc.add_paragraph(Paragraph::new());
    }

    let mut buf = std::io::Cursor::new(Vec::new());
    doc.build().pack(&mut buf).context("packing docx")?;
    Ok(buf.into_inner())
}

/// A filename that is safe in a Content-Disposition header on every platform.
pub fn safe_filename(title: &str) -> String {
    let s: String = title
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let s = s.trim().trim_matches('_');
    let s: String = s.chars().take(80).collect();
    if s.is_empty() { "study-set".into() } else { format!("{s} - SocraSeek Q&A").replace('&', "and") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_a_zip_with_the_content() {
        let bytes = build_docx(
            "Cyber Law",
            vec![ExportCard {
                topic: "Intro".into(),
                question: "What is X?".into(),
                answer: "- one\n- two".into(),
                deeper_question: "Why?".into(),
                deeper_answer: "Because.".into(),
            }],
        )
        .unwrap();
        assert_eq!(&bytes[..2], b"PK");
        assert!(bytes.len() > 1000);
    }

    #[test]
    fn filenames_are_safe() {
        assert_eq!(safe_filename("a/b\\c:\"d\"\r\n"), "a_b_c__d - SocraSeek Q&A".replace('&', "and"));
        assert_eq!(safe_filename("///"), "study-set");
        assert!(!safe_filename(&"x".repeat(500)).contains('\n'));
    }
}