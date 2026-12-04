(tag_name) @tag
(erroneous_end_tag_name) @tag.error
(doctype) @constant
(attribute_name) @attribute
(attribute (attribute_value) @string)
(attribute (quoted_attribute_value) @string)
(comment) @comment
(entity) @escape
"=" @operator

[
  "<"
  ">"
  "</"
  "/>"
] @punctuation.bracket

[
  "["
  "]"
] @punctuation.bracket

; v-if, :class, @click, #footer and their modifiers name the directive,
; the expression in quotes is injected code.
[
  (directive_name)
  (directive_value)
  (directive_modifier)
] @attribute

[
  ":"
  "."
  "@"
  "#"
] @punctuation.special

(dynamic_directive_inner_value) @variable

[
  "{{"
  "}}"
] @punctuation.special
