[
  (argument_list)
  (parameters)
  (lambda_parameters)
  (list)
  (tuple)
  (set)
  (dictionary)
  (list_comprehension)
  (set_comprehension)
  (dictionary_comprehension)
  (generator_expression)
  (parenthesized_expression)
  (import_from_statement)
] @indent

(function_definition ":" @indent.after)
(class_definition ":" @indent.after)
(if_statement ":" @indent.after)
(elif_clause ":" @indent.after)
(else_clause ":" @indent.after)
(for_statement ":" @indent.after)
(while_statement ":" @indent.after)
(try_statement ":" @indent.after)
(except_clause ":" @indent.after)
(finally_clause ":" @indent.after)
(with_statement ":" @indent.after)
(match_statement ":" @indent.after)
(case_clause ":" @indent.after)

[
  (string)
  (comment)
] @indent.ignore
