(array (_) @parameter.inside)
(inline_table (_) @parameter.inside)

(comment) @comment.inside @comment.around

(pair . [(bare_key) (dotted_key) (quoted_key)] @key.inside . (_) @value.inside) @key.around @value.around
