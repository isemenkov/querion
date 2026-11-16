((identifier) @constant
  (#match? @constant "^[A-Z_][A-Z0-9_]+$"))

(arrow_function parameter: (identifier) @variable.parameter)

(function_declaration name: (identifier) @function)
(generator_function_declaration name: (identifier) @function)
(function_signature name: (identifier) @function)
(variable_declarator
  name: (identifier) @function
  value: [(function_expression) (arrow_function)])

(method_signature name: (property_identifier) @function.method)
(abstract_method_signature name: (property_identifier) @function.method)

(enum_declaration name: (identifier) @type)
(enum_body name: (property_identifier) @constant)
(enum_assignment name: (property_identifier) @constant)

(internal_module name: (identifier) @module)
(module name: (identifier) @module)
