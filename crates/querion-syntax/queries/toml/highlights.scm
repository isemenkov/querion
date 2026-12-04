(comment) @comment

(table [(bare_key) (dotted_key) (quoted_key)] @type)
(table_array_element [(bare_key) (dotted_key) (quoted_key)] @type)
(pair [(bare_key) (dotted_key) (quoted_key)] @property)

(escape_sequence) @escape
(string) @string
(boolean) @constant.builtin
[(integer) (float)] @number
[(offset_date_time) (local_date_time) (local_date) (local_time)] @string.special

["." ","] @punctuation.delimiter
"=" @operator
["[" "]" "[[" "]]" "{" "}"] @punctuation.bracket
