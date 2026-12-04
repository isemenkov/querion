(function_declaration body: (block) @function.inside) @function.around
(method_declaration body: (block) @function.inside) @function.around
(func_literal body: (block) @function.inside) @function.around
(function_declaration) @function.around
(method_elem) @function.around

(type_declaration (type_spec type: (struct_type (field_declaration_list) @type.inside))) @type.around
(type_declaration (type_spec type: (interface_type) @type.inside)) @type.around
(type_declaration (type_alias type: (_) @type.inside)) @type.around
(type_declaration) @type.around

(parameter_list (_) @parameter.inside)
(argument_list (_) @parameter.inside)
(type_parameter_list (_) @parameter.inside)
(type_arguments (_) @parameter.inside)
(literal_value (_) @parameter.inside)

(comment) @comment.inside @comment.around

(short_var_declaration left: (_) @key.inside right: (_) @value.inside) @key.around @value.around
(assignment_statement left: (_) @key.inside right: (_) @value.inside) @key.around @value.around
(var_spec name: (_) @key.inside value: (_) @value.inside) @key.around @value.around
(const_spec name: (_) @key.inside value: (_) @value.inside) @key.around @value.around
(keyed_element key: (_) @key.inside value: (_) @value.inside) @key.around @value.around
(field_declaration name: (_) @key.inside type: (_) @value.inside) @key.around @value.around
