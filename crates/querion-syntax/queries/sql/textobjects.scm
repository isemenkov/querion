(statement) @function.around
(block) @function.around
(transaction) @function.around

(statement (create_function (function_body) @function.inside)) @function.around
(statement (create_procedure (procedure_body) @function.inside)) @function.around
(statement (create_table (column_definitions) @function.inside)) @function.around
(statement (create_view (create_query) @function.inside)) @function.around
(statement (create_materialized_view (create_query) @function.inside)) @function.around

(column_definitions (column_definition) @parameter.inside)
(column_definitions (constraints (constraint) @parameter.inside))
(function_arguments (function_argument) @parameter.inside)
(invocation parameter: (_) @parameter.inside)
(list (_) @parameter.inside)
(ordered_columns (_) @parameter.inside)
(index_fields (_) @parameter.inside)
(select_expression (term) @parameter.inside)
(enum_elements (_) @parameter.inside)

[
  (comment)
  (marginalia)
] @comment.inside @comment.around

(assignment left: (_) @key.inside right: (_) @value.inside) @key.around @value.around
(column_definition name: (_) @key.inside type: (_) @value.inside) @key.around @value.around
