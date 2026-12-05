//! Snippet syntax, the LSP one that completion items may be written in,
//! made plain: tabstops dropped, placeholders and variables replaced by
//! their default, with the cursor at the final stop.

/// Snippet syntax as plain text, as completion inserted it before
/// tabstops: tabstops dropped, placeholders and variables replaced by
/// their default, the first of a choice kept; with the char offset of the
/// first `$0`, if there is one.
#[must_use]
pub fn plain(snippet: &str) -> (String, Option<usize>) {
    let nodes = Parser::new(snippet).nodes(false);
    let mut out = Out::default();
    let mut cursor = None;
    plain_nodes(&nodes, &mut out, &mut cursor);
    (out.text, cursor)
}

#[derive(Debug, Clone)]
enum Node {
    Text(String),
    Stop {
        index: u32,
        body: Option<Vec<Self>>,
        choices: Option<Vec<String>>,
    },
    Var {
        body: Option<Vec<Self>>,
    },
}

struct Parser {
    chars: Vec<char>,
    at: usize,
}

impl Parser {
    fn new(snippet: &str) -> Self {
        Self {
            chars: snippet.chars().collect(),
            at: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn nodes(&mut self, nested: bool) -> Vec<Node> {
        let mut nodes = Vec::new();
        let mut text = String::new();
        while let Some(c) = self.peek() {
            match c {
                '\\' if self
                    .chars
                    .get(self.at + 1)
                    .is_some_and(|next| matches!(next, '$' | '}' | '\\' | ',' | '|')) =>
                {
                    text.push(self.chars[self.at + 1]);
                    self.at += 2;
                }
                '}' if nested => break,
                '$' => {
                    self.at += 1;
                    match self.dollar() {
                        Node::Text(more) => text.push_str(&more),
                        node => {
                            if !text.is_empty() {
                                nodes.push(Node::Text(std::mem::take(&mut text)));
                            }
                            nodes.push(node);
                        }
                    }
                }
                c => {
                    text.push(c);
                    self.at += 1;
                }
            }
        }
        if !text.is_empty() {
            nodes.push(Node::Text(text));
        }
        nodes
    }

    fn take_while(&mut self, keep: impl Fn(char) -> bool) -> String {
        self.at = self.at.min(self.chars.len());
        let start = self.at;
        while self.peek().is_some_and(&keep) {
            self.at += 1;
        }
        self.chars[start..self.at].iter().collect()
    }

    fn stop(index: &str, body: Option<Vec<Node>>, choices: Option<Vec<String>>) -> Node {
        Node::Stop {
            index: index.parse().unwrap_or(u32::MAX),
            body,
            choices,
        }
    }

    /// After a `$`.
    fn dollar(&mut self) -> Node {
        match self.peek() {
            Some(c) if c.is_ascii_digit() => {
                let index = self.take_while(|c| c.is_ascii_digit());
                Self::stop(&index, None, None)
            }
            Some('{') => {
                self.at += 1;
                let tabstop = self.peek().is_some_and(|c| c.is_ascii_digit());
                let id = if tabstop {
                    self.take_while(|c| c.is_ascii_digit())
                } else {
                    self.take_while(|c| c.is_ascii_alphanumeric() || c == '_')
                };
                if id.is_empty() {
                    return Node::Text("${".to_owned());
                }
                let (body, choices) = match self.peek() {
                    Some('}') => {
                        self.at += 1;
                        (None, None)
                    }
                    Some(':') => {
                        self.at += 1;
                        let body = self.nodes(true);
                        self.at += 1;
                        (Some(body), None)
                    }
                    Some('|') => {
                        self.at += 1;
                        let choices = self.choices();
                        if self.peek() == Some('}') {
                            self.at += 1;
                        }
                        (None, Some(choices))
                    }
                    Some('/') => {
                        self.at += 1;
                        self.skip_transform();
                        (None, None)
                    }
                    _ => {
                        while self.peek().is_some_and(|c| c != '}') {
                            self.at += 1;
                        }
                        self.at += 1;
                        return Node::Text(String::new());
                    }
                };
                if tabstop {
                    Self::stop(&id, body, choices)
                } else {
                    let body = choices
                        .map(|choices| {
                            vec![Node::Text(choices.into_iter().next().unwrap_or_default())]
                        })
                        .or(body);
                    Node::Var { body }
                }
            }
            Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                self.take_while(|c| c.is_ascii_alphanumeric() || c == '_');
                Node::Var { body: None }
            }
            _ => Node::Text("$".to_owned()),
        }
    }

    /// After a transform's first `/`: its regex, its format, whose
    /// `${…}` may hold a `/`, its options and the closing `}`.
    fn skip_transform(&mut self) {
        let mut slashes = 0;
        while let Some(c) = self.peek() {
            self.at += 1;
            match c {
                '\\' => self.at += 1,
                '/' => {
                    slashes += 1;
                    if slashes == 2 {
                        break;
                    }
                }
                '$' if slashes == 1 && self.peek() == Some('{') => {
                    while let Some(c) = self.peek() {
                        self.at += 1;
                        if c == '}' {
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
        while self.peek().is_some_and(|c| c != '}') {
            self.at += 1;
        }
        self.at += 1;
    }

    /// The options of a choice, after its `|` and through its closing
    /// `|`.
    fn choices(&mut self) -> Vec<String> {
        let mut choices = vec![String::new()];
        while let Some(c) = self.peek() {
            self.at += 1;
            match c {
                '\\' => {
                    if let Some(next) = self.peek() {
                        if let Some(choice) = choices.last_mut() {
                            choice.push(next);
                        }
                        self.at += 1;
                    }
                }
                ',' => choices.push(String::new()),
                '|' => break,
                c => {
                    if let Some(choice) = choices.last_mut() {
                        choice.push(c);
                    }
                }
            }
        }
        choices
    }
}

#[derive(Default)]
struct Out {
    text: String,
    len: usize,
}

impl Out {
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.len += text.chars().count();
    }
}

fn plain_nodes(nodes: &[Node], out: &mut Out, cursor: &mut Option<usize>) {
    for node in nodes {
        match node {
            Node::Text(text) => out.push(text),
            Node::Stop {
                index,
                body,
                choices,
                ..
            } => {
                if *index == 0 && cursor.is_none() {
                    *cursor = Some(out.len);
                }
                if let Some(body) = body {
                    plain_nodes(body, out, cursor);
                } else if let Some(first) = choices.as_ref().and_then(|c| c.first()) {
                    out.push(first);
                }
            }
            Node::Var { body, .. } => {
                if let Some(body) = body {
                    plain_nodes(body, out, cursor);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn plain_text_is_as_before_tabstops() {
        assert_eq!(plain("foo($1)$0"), ("foo()".to_owned(), Some(5)));
        assert_eq!(plain("$1 ${1:x}"), (" x".to_owned(), None));
        assert_eq!(plain("$VAR ${VAR:d}"), (" d".to_owned(), None));
    }

    fn piece() -> impl Strategy<Value = String> {
        prop_oneof![
            "[a-c \n\t]{0,3}",
            (0_u8..4).prop_map(|n| format!("${n}")),
            (0_u8..4).prop_map(|n| format!("${{{n}}}")),
            (0_u8..4).prop_map(|n| format!("${{{n}:")),
            (0_u8..4).prop_map(|n| format!("${{{n}|a,b\\,c|}}")),
            (0_u8..4).prop_map(|n| format!("${{{n}/x/y/}}")),
            Just("}".to_owned()),
            Just("$".to_owned()),
            Just("${".to_owned()),
            Just("\\".to_owned()),
            Just("\\$".to_owned()),
            Just("\\}".to_owned()),
            Just("$VAR".to_owned()),
            Just("${VAR:".to_owned()),
            Just("${VAR}".to_owned()),
        ]
    }

    fn snippet_text() -> impl Strategy<Value = String> {
        prop::collection::vec(piece(), 0..8).prop_map(|pieces| pieces.concat())
    }

    proptest! {
        #[test]
        fn plain_matches_the_old_flattening(text in snippet_text()) {
            prop_assert_eq!(plain(&text), old::plain_snippet(&text));
        }
    }

    /// `plain_snippet` as change 050 wrote it, before tabstops.
    mod old {
        pub(super) fn plain_snippet(snippet: &str) -> (String, Option<usize>) {
            let chars: Vec<char> = snippet.chars().collect();
            let mut out = String::new();
            let mut cursor = None;
            let mut at = 0;
            parse_snippet(&chars, &mut at, &mut out, &mut cursor, false);
            (out, cursor)
        }

        fn parse_snippet(
            chars: &[char],
            at: &mut usize,
            out: &mut String,
            cursor: &mut Option<usize>,
            nested: bool,
        ) {
            while let Some(&c) = chars.get(*at) {
                match c {
                    '\\' if chars
                        .get(*at + 1)
                        .is_some_and(|next| matches!(next, '$' | '}' | '\\' | ',' | '|')) =>
                    {
                        out.push(chars[*at + 1]);
                        *at += 2;
                    }
                    '}' if nested => return,
                    '$' => {
                        *at += 1;
                        dollar(chars, at, out, cursor);
                    }
                    _ => {
                        out.push(c);
                        *at += 1;
                    }
                }
            }
        }

        /// After a `$`.
        fn dollar(chars: &[char], at: &mut usize, out: &mut String, cursor: &mut Option<usize>) {
            let digits = |at: &mut usize| {
                let start = *at;
                while chars.get(*at).is_some_and(char::is_ascii_digit) {
                    *at += 1;
                }
                chars[start..*at].iter().collect::<String>()
            };
            let name = |at: &mut usize| {
                let start = *at;
                while chars
                    .get(*at)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
                {
                    *at += 1;
                }
                chars[start..*at].iter().collect::<String>()
            };
            match chars.get(*at) {
                Some(c) if c.is_ascii_digit() => {
                    if digits(at) == "0" && cursor.is_none() {
                        *cursor = Some(out.chars().count());
                    }
                }
                Some('{') => {
                    *at += 1;
                    let tabstop = chars.get(*at).is_some_and(char::is_ascii_digit);
                    let id = if tabstop { digits(at) } else { name(at) };
                    if id.is_empty() {
                        out.push_str("${");
                        return;
                    }
                    if tabstop && id == "0" && cursor.is_none() {
                        *cursor = Some(out.chars().count());
                    }
                    match chars.get(*at) {
                        Some('}') => *at += 1,
                        Some(':') => {
                            *at += 1;
                            parse_snippet(chars, at, out, cursor, true);
                            *at += 1;
                        }
                        Some('|') => {
                            *at += 1;
                            let mut first = String::new();
                            let mut in_first = true;
                            while let Some(&c) = chars.get(*at) {
                                *at += 1;
                                match c {
                                    '\\' => {
                                        if let Some(&next) = chars.get(*at) {
                                            if in_first {
                                                first.push(next);
                                            }
                                            *at += 1;
                                        }
                                    }
                                    ',' => in_first = false,
                                    '|' => break,
                                    c if in_first => first.push(c),
                                    _ => {}
                                }
                            }
                            out.push_str(&first);
                            if chars.get(*at) == Some(&'}') {
                                *at += 1;
                            }
                        }
                        _ => {
                            while chars.get(*at).is_some_and(|c| *c != '}') {
                                *at += 1;
                            }
                            *at += 1;
                        }
                    }
                }
                Some(c) if c.is_ascii_alphabetic() || *c == '_' => {
                    name(at);
                }
                _ => out.push('$'),
            }
        }
    }
}
