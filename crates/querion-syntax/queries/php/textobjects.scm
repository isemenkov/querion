(function_definition body: (compound_statement) @function.inside) @function.around
(method_declaration body: (compound_statement) @function.inside) @function.around
(method_declaration) @function.around
(anonymous_function body: (compound_statement) @function.inside) @function.around
(arrow_function body: (_) @function.inside) @function.around

(class_declaration body: (declaration_list) @type.inside) @type.around
(interface_declaration body: (declaration_list) @type.inside) @type.around
(trait_declaration body: (declaration_list) @type.inside) @type.around
(enum_declaration body: (enum_declaration_list) @type.inside) @type.around

(formal_parameters (_) @parameter.inside)
(arguments (_) @parameter.inside)
(array_creation_expression (_) @parameter.inside)

(comment) @comment.inside @comment.around

(assignment_expression left: (_) @key.inside right: (_) @value.inside) @key.around @value.around
(augmented_assignment_expression left: (_) @key.inside right: (_) @value.inside) @key.around @value.around
(array_element_initializer (_) @key.inside . "=>" . (_) @value.inside) @key.around @value.around
(property_element name: (_) @key.inside default_value: (_) @value.inside) @key.around @value.around
(const_element (name) @key.inside (_) @value.inside) @key.around @value.around
