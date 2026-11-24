; The tags of one paragraph are one HTML document, so a start tag meets
; its end tag.
((html_tag) @injection.content
 (#set! injection.language "html")
 (#set! injection.combined)
 (#set! injection.include-unnamed-children))
