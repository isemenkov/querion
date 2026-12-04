(create_table [(keyword_table) (keyword_exists)] . (object_reference name: (identifier) @name)) @symbol.struct
(column_definition name: (identifier) @name) @symbol.field
(create_view [(keyword_view) (keyword_exists)] . (object_reference name: (identifier) @name)) @symbol.interface
(create_materialized_view [(keyword_view) (keyword_exists)] . (object_reference name: (identifier) @name)) @symbol.interface
(create_function (keyword_function) . (object_reference name: (identifier) @name)) @symbol.function
(create_procedure [(keyword_procedure) (keyword_exists)] . (object_reference name: (identifier) @name)) @symbol.function
(create_trigger [(keyword_trigger) (keyword_exists)] . (object_reference name: (identifier) @name)) @symbol.event
(create_index column: (identifier) @name) @symbol.key
