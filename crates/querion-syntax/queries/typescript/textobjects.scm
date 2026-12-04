(function_signature) @function.around
(method_signature) @function.around
(abstract_method_signature) @function.around

(abstract_class_declaration body: (class_body) @type.inside) @type.around
(interface_declaration body: (interface_body) @type.inside) @type.around
(type_alias_declaration value: (_) @type.inside) @type.around
(enum_declaration body: (enum_body) @type.inside) @type.around

(type_parameters (_) @parameter.inside)
(type_arguments (_) @parameter.inside)

(public_field_definition name: (_) @key.inside value: (_) @value.inside) @key.around @value.around
(property_signature name: (_) @key.inside type: (type_annotation (_) @value.inside)) @key.around @value.around
