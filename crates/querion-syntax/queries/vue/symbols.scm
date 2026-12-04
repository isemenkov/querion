((element
  (start_tag
    (attribute
      (attribute_name) @_attribute
      (quoted_attribute_value (attribute_value) @name)))) @symbol.field
 (#eq? @_attribute "id"))
(document (template_element (start_tag (tag_name) @name)) @symbol.module)
(script_element (start_tag (tag_name) @name)) @symbol.module
(style_element (start_tag (tag_name) @name)) @symbol.module
