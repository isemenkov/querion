(function_declaration body: (block) @function.inside) @function.around
(function_declaration) @function.around
(function_definition body: (block) @function.inside) @function.around
(function_definition) @function.around

(variable_declaration
  (assignment_statement
    (expression_list . value: (table_constructor) @type.inside))) @type.around
(chunk
  (assignment_statement
    (expression_list . value: (table_constructor) @type.inside)) @type.around)
(block
  (assignment_statement
    (expression_list . value: (table_constructor) @type.inside)) @type.around)

(parameters (_) @parameter.inside)
(arguments (_) @parameter.inside)
(table_constructor (field) @parameter.inside)

(comment) @comment.inside @comment.around

(assignment_statement (variable_list) @key.inside (expression_list) @value.inside) @key.around @value.around
(field name: (_) @key.inside value: (_) @value.inside) @key.around @value.around
