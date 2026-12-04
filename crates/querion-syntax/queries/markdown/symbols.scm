(section
  (atx_heading
    heading_content: (_) @name)) @symbol.string

; The grammar opens no section at a setext heading.
(setext_heading
  heading_content: (_) @name) @symbol.string
