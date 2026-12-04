(class_declaration name: (identifier) @type)
(class name: (identifier) @type)
(class_heritage (identifier) @type)
(new_expression constructor: (identifier) @constructor)

(formal_parameters (identifier) @variable.parameter)
(formal_parameters (assignment_pattern left: (identifier) @variable.parameter))
(formal_parameters (rest_pattern (identifier) @variable.parameter))
(arrow_function parameter: (identifier) @variable.parameter)

((identifier) @constant
  (#match? @constant "^[A-Z_][A-Z0-9_]+$"))

(function_declaration name: (identifier) @function)
(generator_function_declaration name: (identifier) @function)
(variable_declarator
  name: (identifier) @function
  value: [(function_expression) (arrow_function)])
