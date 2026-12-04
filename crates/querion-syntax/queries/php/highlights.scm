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

(function_call_expression
  function: [
    (qualified_name (name))
    (relative_name (name))
    (name)
  ] @function.call)
(member_call_expression name: (name) @function.method.call)
(nullsafe_member_call_expression name: (name) @function.method.call)
(scoped_call_expression name: (name) @function.method.call)
