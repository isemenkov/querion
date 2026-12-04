(element . (start_tag) (end_tag) .) @indent.tag

[
  (script_element)
  (style_element)
] @indent.tag

[
  (comment)
  (quoted_attribute_value)
] @indent.ignore
