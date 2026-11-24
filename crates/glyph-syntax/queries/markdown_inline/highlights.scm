(emphasis) @markup.italic

(strong_emphasis) @markup.strong

(strikethrough) @markup.strikethrough

[
  (emphasis_delimiter)
  (code_span_delimiter)
] @punctuation.delimiter

[
  (code_span)
  (latex_block)
] @markup.raw

[
  (link_text)
  (image_description)
] @markup.link.text

(link_label) @markup.link.label

[
  (link_destination)
  (uri_autolink)
  (email_autolink)
] @markup.link.url

(link_title) @string

(image
  "!" @punctuation.special)

(image ["[" "]" "(" ")"] @punctuation.bracket)

(inline_link ["[" "]" "(" ")"] @punctuation.bracket)

(shortcut_link ["[" "]"] @punctuation.bracket)

[
  (backslash_escape)
  (hard_line_break)
  (entity_reference)
  (numeric_character_reference)
] @escape
