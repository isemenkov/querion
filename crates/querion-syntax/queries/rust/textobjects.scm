(function_item body: (_) @function.inside) @function.around
(function_signature_item) @function.around
(closure_expression body: (_) @function.inside) @function.around

(struct_item body: (_) @type.inside) @type.around
(struct_item) @type.around
(enum_item body: (_) @type.inside) @type.around
(union_item body: (_) @type.inside) @type.around
(trait_item body: (_) @type.inside) @type.around
(impl_item body: (_) @type.inside) @type.around
(type_item type: (_) @type.inside) @type.around

(parameters (_) @parameter.inside)
(closure_parameters (_) @parameter.inside)
(arguments (_) @parameter.inside)
(type_parameters (_) @parameter.inside)
(type_arguments (_) @parameter.inside)

[(line_comment) (block_comment)] @comment.inside @comment.around

(let_declaration pattern: (_) @key.inside value: (_) @value.inside) @key.around @value.around
(assignment_expression left: (_) @key.inside right: (_) @value.inside) @key.around @value.around
(compound_assignment_expr left: (_) @key.inside right: (_) @value.inside) @key.around @value.around
(const_item name: (_) @key.inside value: (_) @value.inside) @key.around @value.around
(static_item name: (_) @key.inside value: (_) @value.inside) @key.around @value.around
(field_initializer field: (_) @key.inside value: (_) @value.inside) @key.around @value.around
(field_declaration name: (_) @key.inside type: (_) @value.inside) @key.around @value.around
