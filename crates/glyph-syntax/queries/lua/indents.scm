[
  (function_declaration)
  (function_definition)
  (if_statement)
  (for_statement)
  (while_statement)
  (do_statement)
  (table_constructor)
  (arguments)
  (parameters)
  (parenthesized_expression)
] @indent

(repeat_statement "repeat" @indent.after)

(ERROR "then" @indent.after)
(ERROR "else" @indent.after)
(ERROR "do" @indent.after)
(ERROR "repeat" @indent.after)
(ERROR "{" @indent.after)
(ERROR "(" @indent.after)
(ERROR (parameters) @indent.after)

[
  (string)
  (comment)
] @indent.ignore
