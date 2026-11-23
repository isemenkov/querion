[
  (element)
  (template_element)
  (script_element)
  (style_element)
] @type.around

(start_tag [(attribute) (directive_attribute)] @parameter.inside)
(self_closing_tag [(attribute) (directive_attribute)] @parameter.inside)

(comment) @comment.inside @comment.around

(attribute
  (attribute_name) @key.inside
  [(attribute_value) (quoted_attribute_value)] @value.inside) @key.around @value.around

(directive_attribute
  [(directive_name) (directive_value)] @key.inside
  (quoted_attribute_value) @value.inside) @key.around @value.around
