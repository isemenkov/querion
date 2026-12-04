(class_declaration name: (identifier) @name) @symbol.class
(function_declaration name: (identifier) @name) @symbol.function
(generator_function_declaration name: (identifier) @name) @symbol.function
(method_definition name: (_) @name) @symbol.method
(method_definition name: (property_identifier) @name (#eq? @name "constructor")) @symbol.constructor
(field_definition property: (_) @name) @symbol.property
(program (lexical_declaration (variable_declarator name: (identifier) @name) @symbol.variable))
(program (variable_declaration (variable_declarator name: (identifier) @name) @symbol.variable))
(program
  (export_statement
    declaration: (lexical_declaration (variable_declarator name: (identifier) @name) @symbol.variable)))
(variable_declarator
  name: (identifier) @name
  value: [(arrow_function) (function_expression) (generator_function)]) @symbol.function
(pair
  key: (property_identifier) @name
  value: [(arrow_function) (function_expression)]) @symbol.method
