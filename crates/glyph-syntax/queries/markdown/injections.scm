; The block grammar leaves the text of a paragraph, heading or table cell
; to the inline one. Each such node is a layer of its own: emphasis and
; code spans do not cross blocks, and an edit reparses one paragraph.
; The host's anonymous tokens are the text itself, so they stay in.

([(inline) (pipe_table_cell)] @injection.content
 (#set! injection.language "markdown_inline")
 (#set! injection.include-unnamed-children))

(fenced_code_block
  (info_string
    (language) @injection.language)
  (code_fence_content) @injection.content
  (#set! injection.include-unnamed-children))

((html_block) @injection.content
 (#set! injection.language "html")
 (#set! injection.include-unnamed-children))

((plus_metadata) @injection.content
 (#set! injection.language "toml")
 (#set! injection.include-unnamed-children))
