[
  (element)
  (script_element)
  (style_element)
] @type.around

(start_tag (attribute) @parameter.inside)
(self_closing_tag (attribute) @parameter.inside)

(comment) @comment.inside @comment.around

(attribute
  (attribute_name) @key.inside
  [(attribute_value) (quoted_attribute_value)] @value.inside) @key.around @value.around
