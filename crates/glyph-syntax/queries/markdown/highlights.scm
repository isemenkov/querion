; Inline text is a layer of its own (markdown_inline); where it captures
; nothing these colors show through.

(atx_heading (atx_h1_marker)) @markup.heading.1
(atx_heading (atx_h2_marker)) @markup.heading.2
(atx_heading (atx_h3_marker)) @markup.heading.3
(atx_heading (atx_h4_marker)) @markup.heading.4
(atx_heading (atx_h5_marker)) @markup.heading.5
(atx_heading (atx_h6_marker)) @markup.heading.6
(setext_heading (setext_h1_underline)) @markup.heading.1
(setext_heading (setext_h2_underline)) @markup.heading.2

(block_quote) @markup.quote

[
  (block_quote_marker)
  (block_continuation)
] @punctuation.special

[
  (list_marker_plus)
  (list_marker_minus)
  (list_marker_star)
  (list_marker_dot)
  (list_marker_parenthesis)
] @markup.list

(task_list_marker_unchecked) @markup.list.unchecked
(task_list_marker_checked) @markup.list.checked

(thematic_break) @punctuation.special

(indented_code_block) @markup.raw.block

; A fence with a language takes that language's colors.
(fenced_code_block
  !info_string
  (code_fence_content) @markup.raw.block)

(fenced_code_block_delimiter) @punctuation.delimiter

(info_string) @label

(link_reference_definition
  (link_label) @markup.link.label)

(link_destination) @markup.link.url

(link_title) @string

(pipe_table_header
  (pipe_table_cell) @markup.heading)

(pipe_table_delimiter_row) @punctuation.special

"|" @punctuation.delimiter

[
  (minus_metadata)
  (plus_metadata)
] @comment

(backslash_escape) @escape

[
  (entity_reference)
  (numeric_character_reference)
] @escape
