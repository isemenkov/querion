(class_declaration name: (name) @type)
(interface_declaration name: (name) @type)
(trait_declaration name: (name) @type)
(enum_declaration name: (name) @type)
(base_clause [(name) (qualified_name (name))] @type)
(class_interface_clause [(name) (qualified_name (name))] @type)
(use_declaration [(name) (qualified_name (name))] @type)
(class_constant_access_expression . [(name) (qualified_name (name))] @type)

(enum_case name: (name) @constant)

(simple_parameter name: (variable_name) @variable.parameter)
(variadic_parameter name: (variable_name) @variable.parameter)
(property_promotion_parameter name: (variable_name) @variable.parameter)

(attribute [(name) (qualified_name (name))] @attribute)
