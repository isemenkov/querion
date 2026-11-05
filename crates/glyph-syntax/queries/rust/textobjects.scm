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
