(class_definition name: (identifier) @name) @symbol.class
(function_definition name: (identifier) @name) @symbol.function
(module (expression_statement (assignment left: (identifier) @name) @symbol.variable))
(module
  (expression_statement
    (assignment left: (identifier) @name) @symbol.constant)
  (#match? @name "^_*[A-Z][A-Z0-9_]*$"))
