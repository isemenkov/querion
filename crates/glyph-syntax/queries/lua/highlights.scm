(identifier) @variable

((identifier) @constant
  (#match? @constant "^[A-Z][A-Z0-9_]*$"))

((identifier) @variable.builtin
  (#eq? @variable.builtin "self"))

((identifier) @variable.builtin
  (#any-of? @variable.builtin "_G" "_ENV" "_VERSION"))

(attribute (identifier) @attribute)

(dot_index_expression field: (identifier) @property)
(field name: (identifier) @property)

(parameters name: (identifier) @variable.parameter)
(vararg_expression) @variable.parameter

(label_statement (identifier) @label)
(goto_statement (identifier) @label)

(function_declaration
  name: [
    (identifier) @function
    (dot_index_expression field: (identifier) @function)
  ])

(function_declaration
  name: (method_index_expression method: (identifier) @function.method))

(assignment_statement
  (variable_list
    .
    name: [
      (identifier) @function
      (dot_index_expression field: (identifier) @function)
    ])
  (expression_list
    .
    value: (function_definition)))

(field
  name: (identifier) @function
  value: (function_definition))

(function_call
  name: [
    (identifier) @function.call
    (dot_index_expression field: (identifier) @function.call)
  ])

(function_call
  name: (method_index_expression method: (identifier) @function.method.call))

(function_call
  name: (identifier) @function.builtin
  (#any-of? @function.builtin
    "assert" "collectgarbage" "dofile" "error" "getfenv" "getmetatable" "ipairs" "load" "loadfile" "loadstring" "module" "next" "pairs" "pcall" "print" "rawequal" "rawget" "rawlen" "rawset" "require" "select" "setfenv" "setmetatable" "tonumber" "tostring" "type" "unpack" "xpcall"))

[
  "and"
  "do"
  "else"
  "elseif"
  "end"
  "for"
  "function"
  "global"
  "goto"
  "if"
  "in"
  "local"
  "not"
  "or"
  "repeat"
  "return"
  "then"
  "until"
  "while"
] @keyword

(break_statement) @keyword

[
  "+"
  "-"
  "*"
  "/"
  "%"
  "^"
  "#"
  "=="
  "~="
  "<="
  ">="
  "<"
  ">"
  "="
  "&"
  "~"
  "|"
  "<<"
  ">>"
  "//"
  ".."
] @operator

["(" ")" "[" "]" "{" "}"] @punctuation.bracket
["," ";" "." ":" "::"] @punctuation.delimiter

(nil) @constant.builtin

[
  (false)
  (true)
] @constant.builtin

(number) @number

(string) @string
(escape_sequence) @escape

(comment) @comment
(hash_bang_line) @comment
