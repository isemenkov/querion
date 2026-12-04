(table [(bare_key) (dotted_key) (quoted_key)] @name) @symbol.object
(table_array_element [(bare_key) (dotted_key) (quoted_key)] @name) @symbol.array

(pair . [(bare_key) (dotted_key) (quoted_key)] @name . (inline_table)) @symbol.object
(pair . [(bare_key) (dotted_key) (quoted_key)] @name . (array)) @symbol.array
(pair . [(bare_key) (dotted_key) (quoted_key)] @name . (string)) @symbol.string
(pair . [(bare_key) (dotted_key) (quoted_key)] @name . [(integer) (float)]) @symbol.number
(pair . [(bare_key) (dotted_key) (quoted_key)] @name . (boolean)) @symbol.boolean
(pair . [(bare_key) (dotted_key) (quoted_key)] @name . [(offset_date_time) (local_date_time) (local_date) (local_time)]) @symbol.string
