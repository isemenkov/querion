(function_declaration body: (statement_block) @function.inside) @function.around
(function_expression body: (statement_block) @function.inside) @function.around
(generator_function_declaration body: (statement_block) @function.inside) @function.around
(generator_function body: (statement_block) @function.inside) @function.around
(arrow_function body: (_) @function.inside) @function.around
(method_definition body: (statement_block) @function.inside) @function.around

(class_declaration body: (class_body) @type.inside) @type.around
(class body: (class_body) @type.inside) @type.around

(formal_parameters (_) @parameter.inside)
(arguments (_) @parameter.inside)

(comment) @comment.inside @comment.around

(variable_declarator name: (_) @key.inside value: (_) @value.inside) @key.around @value.around
(assignment_expression left: (_) @key.inside right: (_) @value.inside) @key.around @value.around
(augmented_assignment_expression left: (_) @key.inside right: (_) @value.inside) @key.around @value.around
(pair key: (_) @key.inside value: (_) @value.inside) @key.around @value.around
