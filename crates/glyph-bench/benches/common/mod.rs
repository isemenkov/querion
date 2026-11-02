use glyph_core::Rope;
use glyph_core::grapheme::next_grapheme_boundary;

const MB: usize = 1_000_000;
const GB: usize = 1_000 * MB;
const SEED: u64 = 0x9E37_79B9_7F4A_7C15;
const MAX_LINE: usize = 120;
const ASCII: &[u8] =
    b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_    (){}[];:=,.<>+-*/&|!'#";
const WIDE: [&str; 7] = [
    "\u{e9}",
    "\u{436}",
    "\u{20ac}",
    "\u{4e2d}",
    "\u{1d11e}",
    "e\u{301}",
    "\u{1f469}\u{200d}\u{1f4bb}",
];
const COMBINING: char = '\u{301}';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Input {
    Multi1M,
    Multi100M,
    Multi1G,
    Line1G,
    Cluster10M,
}

impl Input {
    pub(crate) const ALL: [Self; 5] = [
        Self::Multi1M,
        Self::Multi100M,
        Self::Multi1G,
        Self::Line1G,
        Self::Cluster10M,
    ];

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Multi1M => "multi_1m",
            Self::Multi100M => "multi_100m",
            Self::Multi1G => "multi_1g",
            Self::Line1G => "line_1g",
            Self::Cluster10M => "cluster_10m",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|input| input.name() == name)
    }

    pub(crate) const fn target_bytes(self) -> usize {
        match self {
            Self::Multi1M => MB,
            Self::Multi100M => 100 * MB,
            Self::Multi1G | Self::Line1G => GB,
            Self::Cluster10M => 10 * MB,
        }
    }

    pub(crate) const fn is_multi_line(self) -> bool {
        matches!(self, Self::Multi1M | Self::Multi100M | Self::Multi1G)
    }
}

#[derive(Debug)]
pub(crate) struct Generated {
    pub(crate) text: String,
    pub(crate) line_breaks: usize,
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % n as u64).unwrap_or_default()
    }
}

/// Deterministic text for `input`. `Line1G` is the `Multi1G` text with
/// every line break replaced by spaces.
pub(crate) fn generate(input: Input) -> Generated {
    let target = input.target_bytes();
    let mut text = String::with_capacity(target + 256);
    let mut line_breaks = 0;
    if input == Input::Cluster10M {
        text.push('a');
        while text.len() < target {
            text.push(COMBINING);
        }
        return Generated { text, line_breaks };
    }
    let breaks = input.is_multi_line();
    let mut rng = Rng(SEED);
    let mut line = 0usize;
    while text.len() < target {
        let len = rng.below(MAX_LINE + 1);
        let start = text.len();
        while text.len() - start < len {
            if rng.below(50) == 0 {
                text.push_str(WIDE[rng.below(WIDE.len())]);
            } else {
                text.push(char::from(ASCII[rng.below(ASCII.len())]));
            }
        }
        let crlf = line % 10 == 9;
        match (breaks, crlf) {
            (true, true) => text.push_str("\r\n"),
            (true, false) => text.push('\n'),
            (false, true) => text.push_str("  "),
            (false, false) => text.push(' '),
        }
        if breaks {
            line_breaks += 1;
        }
        line += 1;
    }
    Generated { text, line_breaks }
}

/// Panics when the generated input is not what the benches assume.
pub(crate) fn check(input: Input, generated: &Generated, rope: &Rope) {
    let name = input.name();
    let target = input.target_bytes();
    let len = generated.text.len();
    assert!(
        len.abs_diff(target) <= target / 100,
        "{name}: {len} bytes, expected about {target}"
    );
    assert_eq!(
        rope.len_bytes(),
        len,
        "{name}: rope and text lengths differ"
    );
    assert_eq!(
        rope.len_lines(),
        generated.line_breaks + 1,
        "{name}: unexpected line count"
    );
    if input.is_multi_line() {
        assert!(generated.text.contains("\r\n"), "{name}: no CRLF");
        assert!(!generated.text.is_ascii(), "{name}: no non-ASCII text");
    } else {
        assert_eq!(rope.len_lines(), 1, "{name}: more than one line");
    }
    if input == Input::Cluster10M {
        assert_eq!(
            next_grapheme_boundary(rope.slice(..), 0),
            rope.len_chars(),
            "{name}: more than one grapheme"
        );
    }
}
