(function_definition body: (block) @function.inside) @function.around
(lambda body: (_) @function.inside) @function.around

(class_definition body: (block) @type.inside) @type.around

(parameters (_) @parameter.inside)
(lambda_parameters (_) @parameter.inside)
(argument_list (_) @parameter.inside)
(type_parameter (_) @parameter.inside)

(comment) @comment.inside @comment.around

(assignment left: (_) @key.inside right: (_) @value.inside) @key.around @value.around
(assignment left: (_) @key.inside type: (_) @value.inside) @key.around @value.around
(augmented_assignment left: (_) @key.inside right: (_) @value.inside) @key.around @value.around
(pair key: (_) @key.inside value: (_) @value.inside) @key.around @value.around
(keyword_argument name: (_) @key.inside value: (_) @value.inside) @key.around @value.around
