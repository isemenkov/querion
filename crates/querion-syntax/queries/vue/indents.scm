(element . (start_tag) (end_tag) .) @indent.tag

; Single-file components keep their script and style flush left.
(template_element) @indent.tag

[
  (comment)
  (quoted_attribute_value)
] @indent.ignore
