; For one content node the last matching pattern wins; an empty language
; leaves the node plain.

((script_element
  (raw_text) @injection.content)
 (#set! injection.language "javascript"))

((script_element
  (start_tag
    (attribute
      (attribute_name) @_attribute
      [(attribute_value) @_type (quoted_attribute_value (attribute_value) @_type)]))
  (raw_text) @injection.content)
 (#eq? @_attribute "type")
 (#not-any-of? @_type
   "module" "text/javascript" "application/javascript" "text/ecmascript"
   "application/ecmascript" "text/babel" "text/jsx")
 (#set! injection.language ""))

((script_element
  (start_tag
    (attribute
      (attribute_name) @_attribute
      [(attribute_value) @_type (quoted_attribute_value (attribute_value) @_type)]))
  (raw_text) @injection.content)
 (#eq? @_attribute "type")
 (#any-of? @_type "application/json" "application/ld+json" "importmap" "speculationrules")
 (#set! injection.language "json"))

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
 (#eq? @_lang "scss")
 (#set! injection.language "scss"))

; CSS has no declarations outside a block, SCSS has.
((attribute
  (attribute_name) @_attribute
  (quoted_attribute_value (attribute_value) @injection.content))
 (#eq? @_attribute "style")
 (#set! injection.language "scss"))
