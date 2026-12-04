[
  "@at-root"
  "@debug"
  "@each"
  "@else"
  "@error"
  "@extend"
  "@for"
  "@forward"
  "@function"
  "@if"
  "@include"
  "@mixin"
  "@return"
  "@use"
  "@warn"
  "@while"
  "through"
  "in"
] @keyword

(js_comment) @comment

[">=" "<=" "==" "!="] @operator

(mixin_statement name: (identifier) @function)
(function_statement name: (identifier) @function)
(include_statement (identifier) @function.call)
(function_name) @function.call

(parameters (parameter) @variable.parameter)
(arguments (variable) @variable.parameter)

(placeholder) @type

(interpolation ["#{" "}"] @punctuation.bracket)

((property_name) @variable
 (#match? @variable "^--"))
