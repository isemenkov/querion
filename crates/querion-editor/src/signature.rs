//! Signature help: the active parameter found in the label, and the
//! popup's text.

use std::ops;

use querion_config::Languages;
use querion_core::position::Encoding;

use crate::markup::{Markup, Role};
use crate::popup::Doc;

/// A string to find in the signature's label, or a `[start, end)` pair
/// of its code units in the synced encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParameterLabel {
    Text(String),
    Offsets(u32, u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameter {
    pub label: ParameterLabel,
    pub documentation: Option<Doc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub label: String,
    pub documentation: Option<Doc>,
    pub parameters: Vec<Parameter>,
    /// Overrides the help's for this signature.
    pub active_parameter: Option<usize>,
}

/// A language server's signature help, at least one signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureHelp {
    pub signatures: Vec<Signature>,
    pub active_signature: Option<usize>,
    pub active_parameter: Option<usize>,
}

/// The bytes of `label` a parameter label names; a string is its first
/// match, offsets are code units of `encoding`.
#[must_use]
pub fn parameter_bytes(
    label: &str,
    parameter: &ParameterLabel,
    encoding: Encoding,
) -> Option<ops::Range<usize>> {
    match parameter {
        ParameterLabel::Text(text) if !text.is_empty() => {
            label.find(text.as_str()).map(|at| at..at + text.len())
        }
        ParameterLabel::Text(_) => None,
        &ParameterLabel::Offsets(start, end) => {
            let byte = |units: u32| {
                let mut count = 0;
                for (at, c) in label.char_indices() {
                    if count >= units as usize {
                        return Some(at);
                    }
                    count += match encoding {
                        Encoding::Utf8 => c.len_utf8(),
                        Encoding::Utf16 => c.len_utf16(),
                        Encoding::Utf32 => 1,
                    };
                }
                (count >= units as usize).then_some(label.len())
            };
            let (start, end) = (byte(start)?, byte(end)?);
            (start <= end).then_some(start..end)
        }
    }
}

impl SignatureHelp {
    /// The active parameter of the signature `n`.
    #[must_use]
    pub fn active_parameter_of(&self, n: usize) -> Option<usize> {
        self.signatures
            .get(n)
            .and_then(|signature| signature.active_parameter)
            .or(self.active_parameter)
    }

    /// The popup's text for signature `n`: its label with the active
    /// parameter marked, `n/m` with several signatures, then its
    /// documentation and the parameter's.
    #[must_use]
    pub fn markup(&self, n: usize, encoding: Encoding, languages: &Languages) -> Markup {
        let mut markup = Markup::default();
        let Some(signature) = self.signatures.get(n) else {
            return markup;
        };
        let active = self
            .active_parameter_of(n)
            .and_then(|p| signature.parameters.get(p));
        let bytes = active.and_then(|p| parameter_bytes(&signature.label, &p.label, encoding));
        let label = &signature.label;
        let mut pieces = match bytes {
            Some(bytes) => vec![
                (label[..bytes.start].to_owned(), Role::Code),
                (label[bytes.clone()].to_owned(), Role::Active),
                (label[bytes.end..].to_owned(), Role::Code),
            ],
            None => vec![(label.clone(), Role::Code)],
        };
        pieces.retain(|(text, _)| !text.is_empty());
        if self.signatures.len() > 1 {
            pieces.push((format!("  {}/{}", n + 1, self.signatures.len()), Role::Dim));
        }
        markup.push_paragraph(pieces);
        let docs = [
            signature.documentation.as_ref(),
            active.and_then(|p| p.documentation.as_ref()),
        ];
        for doc in docs.into_iter().flatten() {
            markup.append(doc.markup(languages));
        }
        markup
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markup::RoleSpan;

    fn offsets(start: u32, end: u32) -> ParameterLabel {
        ParameterLabel::Offsets(start, end)
    }

    #[test]
    fn offsets_count_units_of_the_encoding() {
        let label = "fn f(é: u8, b: u8)";
        assert_eq!(&label[5..11], "é: u8");
        assert_eq!(
            parameter_bytes(label, &offsets(5, 11), Encoding::Utf8),
            Some(5..11)
        );
        assert_eq!(
            parameter_bytes(label, &offsets(5, 10), Encoding::Utf16),
            Some(5..11)
        );
        assert_eq!(
            parameter_bytes(label, &offsets(12, 17), Encoding::Utf16),
            Some(13..18)
        );
        assert_eq!(
            parameter_bytes(label, &offsets(13, 18), Encoding::Utf8),
            Some(13..18)
        );
        assert_eq!(
            parameter_bytes(label, &offsets(5, 99), Encoding::Utf8),
            None
        );
        assert_eq!(parameter_bytes(label, &offsets(6, 5), Encoding::Utf8), None);
        assert_eq!(
            parameter_bytes(
                label,
                &ParameterLabel::Text("b: u8".to_owned()),
                Encoding::Utf8
            ),
            Some(13..18)
        );
        assert_eq!(
            parameter_bytes(
                label,
                &ParameterLabel::Text("zz".to_owned()),
                Encoding::Utf8
            ),
            None
        );
    }

    fn help() -> SignatureHelp {
        let parameter = |label: &str, doc: Option<&str>| Parameter {
            label: ParameterLabel::Text(label.to_owned()),
            documentation: doc.map(|text| Doc {
                markdown: false,
                text: text.to_owned(),
            }),
        };
        SignatureHelp {
            signatures: vec![
                Signature {
                    label: "f(a, b)".to_owned(),
                    documentation: Some(Doc {
                        markdown: true,
                        text: "Does *f*.".to_owned(),
                    }),
                    parameters: vec![parameter("a", None), parameter("b", Some("The b."))],
                    active_parameter: None,
                },
                Signature {
                    label: "f()".to_owned(),
                    documentation: None,
                    parameters: Vec::new(),
                    active_parameter: Some(0),
                },
            ],
            active_signature: None,
            active_parameter: Some(1),
        }
    }

    #[test]
    fn the_active_parameter_is_marked_and_documented() {
        let markup = help().markup(0, Encoding::Utf8, &Languages::builtin());
        let rows = markup.rows(40);
        let shown: Vec<&str> = rows.iter().map(|row| row.text.as_str()).collect();
        assert_eq!(shown, ["f(a, b)  1/2", "", "Does f.", "", "The b."]);
        assert_eq!(
            rows[0].spans,
            [
                RoleSpan {
                    bytes: 0..5,
                    role: Role::Code
                },
                RoleSpan {
                    bytes: 5..6,
                    role: Role::Active
                },
                RoleSpan {
                    bytes: 6..7,
                    role: Role::Code
                },
                RoleSpan {
                    bytes: 7..12,
                    role: Role::Dim
                },
            ]
        );
        let other = help().markup(1, Encoding::Utf8, &Languages::builtin());
        let rows = other.rows(40);
        assert_eq!(rows[0].text, "f()  2/2");
        assert_eq!(help().active_parameter_of(1), Some(0));
        assert!(
            help()
                .markup(5, Encoding::Utf8, &Languages::builtin())
                .is_empty()
        );
    }
}
