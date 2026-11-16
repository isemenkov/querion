(rule_set (block) @type.inside) @type.around
(media_statement (block) @type.inside) @type.around
(supports_statement (block) @type.inside) @type.around
(at_rule (block) @type.inside) @type.around
(keyframes_statement (keyframe_block_list) @type.inside) @type.around
(keyframe_block (block) @type.inside) @type.around

(arguments (_) @parameter.inside)
(selectors (_) @parameter.inside)

[(comment) (js_comment)] @comment.inside @comment.around

(declaration
  (property_name) @key.inside
  .
  ":"
  .
  (_) @value.inside) @key.around @value.around
