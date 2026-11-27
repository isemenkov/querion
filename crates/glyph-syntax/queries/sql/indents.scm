[
  (column_definitions)
  (ordered_columns)
  (parenthesized_expression)
  (subquery)
  (list)
  (index_fields)
  (function_arguments)
  (enum_elements)
  (window_specification)
] @indent

[
  (case)
  (block)
] @indent.tag

(procedure_body . (keyword_begin) (keyword_end) .) @indent.tag

(function_body (keyword_begin) @indent.after)
(procedure_body (keyword_as) (keyword_begin) @indent.after)
(invocation "(" @indent.after)
(cte "(" @indent.after)

(ERROR "(" @indent.after)
(ERROR (keyword_begin) @indent.after)
(ERROR (keyword_case) @indent.after)

[
  (literal)
  (comment)
  (marginalia)
] @indent.ignore
