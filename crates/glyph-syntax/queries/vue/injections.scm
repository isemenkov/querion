; For one content node the last matching pattern wins; an empty language
; leaves the node plain.

((script_element
  (raw_text) @injection.content)
 (#set! injection.language "javascript"))

((script_element
  (start_tag
    (attribute
      (attribute_name) @_attribute
      [(attribute_value) @_lang (quoted_attribute_value (attribute_value) @_lang)]))
  (raw_text) @injection.content)
 (#eq? @_attribute "lang")
 (#any-of? @_lang "ts" "typescript")
 (#set! injection.language "typescript"))

((script_element
  (start_tag
    (attribute
      (attribute_name) @_attribute
      [(attribute_value) @_lang (quoted_attribute_value (attribute_value) @_lang)]))
  (raw_text) @injection.content)
 (#eq? @_attribute "lang")
 (#eq? @_lang "tsx")
 (#set! injection.language "tsx"))

((style_element
  (raw_text) @injection.content)
 (#set! injection.language "css"))

((style_element
  (start_tag
    (attribute
      (attribute_name) @_attribute
      [(attribute_value) @_lang (quoted_attribute_value (attribute_value) @_lang)]))
  (raw_text) @injection.content)
 (#eq? @_attribute "lang")
 (#not-any-of? @_lang "css" "scss")
 (#set! injection.language ""))

((style_element
  (start_tag
    (attribute
      (attribute_name) @_attribute
      [(attribute_value) @_lang (quoted_attribute_value (attribute_value) @_lang)]))
  (raw_text) @injection.content)
 (#eq? @_attribute "lang")
 (#eq? @_lang "scss")
 (#set! injection.language "scss"))

; Template expressions are parsed as TypeScript, which reads every
; JavaScript expression too: a query cannot see the script block's lang
; from inside the template.
((interpolation
  (raw_text) @injection.content)
 (#set! injection.language "typescript"))

((directive_attribute
  (quoted_attribute_value (attribute_value) @injection.content))
 (#set! injection.language "typescript"))

; CSS has no declarations outside a block, SCSS has.
((attribute
  (attribute_name) @_attribute
  (quoted_attribute_value (attribute_value) @injection.content))
 (#eq? @_attribute "style")
 (#set! injection.language "scss"))
