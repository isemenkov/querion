(function_declaration name: (identifier) @name) @symbol.function
(function_declaration name: (dot_index_expression) @name) @symbol.function
(function_declaration name: (method_index_expression) @name) @symbol.method
(chunk
  (variable_declaration
    (assignment_statement
      (variable_list . name: (identifier) @name)
      (expression_list . value: (table_constructor)))) @symbol.object)
(chunk
  (assignment_statement
    (variable_list . name: (identifier) @name)
    (expression_list . value: (table_constructor))) @symbol.object)
(chunk
  (variable_declaration
    (assignment_statement
      (variable_list . name: (identifier) @name)
      (expression_list . value: (function_definition)))) @symbol.function)
(chunk
  (assignment_statement
    (variable_list . name: [(identifier) (dot_index_expression)] @name)
    (expression_list . value: (function_definition))) @symbol.function)
(field name: (identifier) @name value: (function_definition)) @symbol.function
