# Keymap

Every key Querion binds by default. The tables under a `[table]` heading
are the default `keymap.toml` tables, and a test checks they list
exactly its bindings; the fixed keys after them belong to pickers,
the explorer, popups and prompts and cannot be changed.

Keys are written in [key notation](architecture/config.md#key-notation):
`C-` is Ctrl, `A-` Alt, `S-` Shift on a named key, and keys separated
by spaces are pressed one after another (`space g c`).

## Design rules

1. **One job per prefix.** `space` opens pickers and runs
   project-wide actions, `space g` is git, `space q` is databases
   (query), `space t` toggles what views show, `g` goes to, `]` / `[`
   go to the next / previous thing, `m` selects by structure, `C-w`
   works on views and docks.
2. **A bracket letter names a kind** and matches its picker where one
   exists: `d` diagnostics (`space d`), `g` changes (`space g g`), `l`
   locations (`space l`), `b` tabs (`space b`), `x` conflicts, `p`
   paragraphs. Upper case goes to the first or last one.
3. **Shift is the stronger or reverse form** of the same letter: `c`
   commit / `C` amend, `p` pull / `P` push, `b` switch / `B` create.
4. **Every built-in command has a key**, `insert_register` aside (it
   runs from `C-r` in insert mode) and experimental `exp_` commands,
   which no default key binds. Repository writes sit behind the
   three-key `space g` prefix, so no single key writes; `git_abort`
   still asks first.
5. **Lists move the same way.** Every list takes `up` / `down`,
   `C-p` / `C-n`, and lists without a text input also `k` / `j`;
   `esc` leaves, `ret` acts.

The core editing letters (`h j k l`, `w b e`, `f t`, `d c y p`,
`u U`, `i a o`, `/ ? n N`, `x`, `v`, `%`, `;`) stay where Vim, Helix
and Kakoune users expect them.

## Counts and registers

Not in `keymap.toml`; no binding may start with them.

| Keys | What it does |
|---|---|
| `1`–`9`, then `0`–`9` | Normal and select mode: a count for the next command (`3 j`) |
| `"` then a register name | Normal and select mode: the register for the next command (`"a y`) |
| `C-r` then a register name | Insert mode: insert that register (`insert_register`) |

## Normal mode (`[normal]`)

### Move

| Keys | Command | What it does |
|---|---|---|
| `h`, `left` | `move_char_left` | Move each cursor one grapheme left within its line |
| `j`, `down` | `move_line_down` | Move each cursor one line down |
| `k`, `up` | `move_line_up` | Move each cursor one line up |
| `l`, `right` | `move_char_right` | Move each cursor one grapheme right within its line |
| `home`, `g h` | `goto_line_start` | Move each cursor to the start of its line |
| `end`, `g l` | `goto_line_end` | Move each cursor to the end of its line's content |
| `g s` | `goto_first_nonwhitespace` | Move each cursor to the first non-blank character of its line |
| `C-f`, `pagedown` | `page_down` | Scroll a page down, the cursors moving with the text |
| `C-b`, `pageup` | `page_up` | Scroll a page up, the cursors moving with the text |
| `C-d` | `page_cursor_half_down` | Scroll half a page down, the cursors moving with the text |
| `C-u` | `page_cursor_half_up` | Scroll half a page up, the cursors moving with the text |
| `w` | `move_next_word_start` | Select to the start of the next word |
| `b` | `move_prev_word_start` | Select back to the start of the previous word |
| `e` | `move_next_word_end` | Select to the end of the next word |
| `W` | `move_next_long_word_start` | Select to the start of the next WORD (words and punctuation joined) |
| `B` | `move_prev_long_word_start` | Select back to the start of the previous WORD |
| `E` | `move_next_long_word_end` | Select to the end of the next WORD |
| `f` | `find_next_char` | Select to the next occurrence of the character typed next |
| `t` | `till_next_char` | Select up to before the next occurrence of the character typed next |
| `F` | `find_prev_char` | Select back to the previous occurrence of the character typed next |
| `T` | `till_prev_char` | Select back to after the previous occurrence of the character typed next |
| `A-.` | `repeat_last_motion` | Repeat the last `f` `t` `F` `T`, `] p` `[ p`, `m i` or `m a` with its character and count |

### Go to (`g`)

| Keys | Command | What it does |
|---|---|---|
| `g g` | `goto_file_start` | Go to the first line, or to line count |
| `G` | `goto_line` | Go to line count, or to the last line |
| `g e` | `goto_last_line` | Go to the last line |
| `g t` | `goto_window_top` | Go to the top line on screen, or count lines below it |
| `g c` | `goto_window_center` | Go to the middle line on screen |
| `g b` | `goto_window_bottom` | Go to the bottom line on screen, or count lines above it |
| `g n` | `buffer_next` | Show the next tab's document, or count tabs on |
| `g p` | `buffer_previous` | Show the previous tab's document, or count tabs back |
| `g d` | `goto_definition` | Go to the definition of the symbol under the cursor; several open a picker |
| `g D` | `goto_declaration` | Go to the declaration of the symbol under the cursor |
| `g y` | `goto_type_definition` | Go to the definition of the type of the symbol under the cursor |
| `g i` | `goto_implementation` | Go to the implementations of the symbol under the cursor |
| `g r` | `goto_references` | Pick from the references to the symbol under the cursor |
| `g w` | `goto_label` | Jump to a place on screen: type its first two characters, then its label |

### Next and previous (`]` / `[`)

| Keys | Command | What it does |
|---|---|---|
| `] p` | `goto_next_paragraph` | Select to the start of the next paragraph |
| `[ p` | `goto_prev_paragraph` | Select back to the start of the paragraph |
| `] d` | `goto_next_diagnostic` | Select the next diagnostic, wrapping at the end |
| `[ d` | `goto_prev_diagnostic` | Select the previous diagnostic, wrapping at the start |
| `] g` | `goto_next_change` | Move each cursor to the start of the next changed hunk |
| `[ g` | `goto_prev_change` | Move each cursor to the start of the previous changed hunk |
| `] G` | `goto_last_change` | Move the cursor to the start of the last changed hunk |
| `[ G` | `goto_first_change` | Move the cursor to the start of the first changed hunk |
| `] x` | `git_conflict_next` | Move each cursor to the start of the next merge conflict |
| `[ x` | `git_conflict_prev` | Move each cursor to the start of the previous merge conflict |
| `] l` | `next_location` | Go to the next kept location, wrapping |
| `[ l` | `prev_location` | Go to the previous kept location, wrapping |
| `] b` | `buffer_next` | Show the next tab's document, or count tabs on |
| `[ b` | `buffer_previous` | Show the previous tab's document, or count tabs back |

### Select by structure (`m`)

| Keys | Command | What it does |
|---|---|---|
| `m m` | `match_brackets` | Go to the bracket matching the one under the cursor |
| `m i` | `select_textobject_inner` | Select inside the text object of the character typed next |
| `m a` | `select_textobject_around` | Select the text object of the character typed next, with its delimiters or spacing |
| `m n` | `select_node_label` | Label every syntax node around the primary selection; a label selects its node |
| `m s` | `surround_add` | Wrap each selection in the pair of the character typed next |
| `m d` | `surround_delete` | Delete the pair of the character typed next around each selection |
| `m r` | `surround_replace` | Replace the pair of the character typed first with the pair of the one typed second |
| `m g` | `git_select_hunk` | Select the lines of the changed hunks each selection touches |
| `A-o`, `A-up` | `expand_selection` | Grow each selection to the syntax node around it |
| `A-i`, `A-down` | `shrink_selection` | Shrink each selection back to where expanding started |

### Selections

| Keys | Command | What it does |
|---|---|---|
| `x` | `extend_line_below` | Select each cursor's whole line; again, extend by a line |
| `%` | `select_all` | Select the whole text |
| `v` | `select_mode` | Enter select mode, where motions extend each selection |
| `;` | `collapse_selection` | Make each selection the block at its cursor |
| `A-;` | `flip_selections` | Swap the anchor and the cursor of each selection |
| `,` | `keep_primary_selection` | Drop every selection but the primary one |
| `A-,` | `remove_primary_selection` | Drop the primary selection; the next one becomes primary |
| `)` | `rotate_selections_forward` | Make the next selection primary |
| `(` | `rotate_selections_backward` | Make the previous selection primary |
| `C` | `copy_selection_on_next_line` | Add a copy of each selection on the next line it fits |
| `A-C` | `copy_selection_on_prev_line` | Add a copy of each selection on the previous line it fits |
| `A-s` | `split_selection_on_newline` | Split each selection into one per line |
| `s` | `select_regex` | Select the matches of a regex inside each selection |
| `S` | `split_selection` | Split each selection on the matches of a regex |
| `K` | `keep_selections` | Keep the selections that match a regex |
| `A-K` | `remove_selections` | Drop the selections that match a regex |

### Edit

| Keys | Command | What it does |
|---|---|---|
| `i` | `insert_mode` | Insert before each selection |
| `a` | `append_mode` | Insert after each selection |
| `o` | `open_below` | Open an indented line below each cursor and insert there |
| `d` | `delete_selection` | Delete each selection |
| `A-d` | `delete_selection_noyank` | Delete each selection without yanking it |
| `c` | `change_selection` | Delete each selection and insert in its place |
| `A-c` | `change_selection_noyank` | Delete each selection without yanking it and insert in its place |
| `y` | `yank` | Copy each selection into the register |
| `p` | `paste_after` | Paste the register after each selection |
| `P` | `paste_before` | Paste the register before each selection |
| `R` | `replace_with_yanked` | Replace each selection with the register |
| `=` | `format_selections` | Format each selected range through the language server |
| `A-k` | `move_text_up` | Move the lines of each selection up, reindented; a run of moves undoes at once |
| `A-j` | `move_text_down` | Move the lines of each selection down, reindented |
| `A-h` | `move_text_left` | Move a selection left inside its line; for a cursor or selected lines, dedent them |
| `A-l` | `move_text_right` | Move a selection right inside its line; for a cursor or selected lines, indent them |
| `u` | `undo` | Undo the last change |
| `U` | `redo` | Redo the last undone change |
| `esc` | `normal_mode` | Return to normal mode |

### Search

| Keys | Command | What it does |
|---|---|---|
| `/` | `search` | Search for a regex after the selection |
| `?` | `rsearch` | Search for a regex before the selection |
| `n` | `search_next` | Select the next match of the last search; in select mode add it |
| `N` | `search_prev` | Select the previous match of the last search; in select mode add it |
| `*` | `search_selection_detect_word_boundaries` | Search for the selected texts, as whole words where they are words |
| `A-*` | `search_selection` | Search for the selected texts |

### Jumps, marks and files

| Keys | Command | What it does |
|---|---|---|
| `C-o` | `jump_backward` | Go back to the place jumped from, or count places back |
| `C-i`, `tab` | `jump_forward` | Go forward again through the places jumped from |
| `M` | `set_mark` | Keep the selection under the letter typed next |
| `'` | `goto_mark` | Go to the selection kept under the letter typed next |
| `C-s` | `write` | Save the document to its file |
| `:` | `command_mode` | Read a command in the minibuffer |

### Leader (`space`)

| Keys | Command | What it does |
|---|---|---|
| `space f` | `file_picker` | Pick a file under the project root to open |
| `space b` | `buffer_picker` | Pick an open document to show |
| `space o` | `project_picker` | Open a recent project in a new Querion |
| `space O` | `ssh_connect` | Start a Querion whose files are on an ssh host |
| `space R` | `ssh_reconnect` | Connect this Querion to its ssh host again |
| `space ?` | `command_palette` | Open the command palette |
| `space j` | `jump_picker` | Pick a place from the jump list |
| `space J` | `save_selection` | Add the selection to the jump list |
| `space '` | `marks_picker` | Pick a mark |
| `space .` | `picker_resume` | Open the last closed picker again with its query, selection and marks |
| `space /` | `global_search` | Search the text of the files under the project root |
| `space s` | `symbol_picker` | Pick from the focused file's symbols, shown as its outline |
| `space S` | `workspace_symbol_picker` | Search the symbols of the workspace through the language server |
| `space e` | `file_explorer` | Browse the project in the file explorer, where it was left last |
| `space E` | `file_explorer_in_current_buffer_directory` | Browse the focused document's directory in the file explorer |
| `space d` | `problems_panel` | Show the problems of the open files |
| `space D` | `copy_diagnostic` | Copy the diagnostic under the cursor |
| `space l` | `locations_panel` | Show the kept locations |
| `space L` | `lsp_messages` | List the language servers, their states and their messages |
| `space k` | `hover` | Show the diagnostics and the language server's documentation under the cursor |
| `space K` | `open_diagnostic_docs` | Open the documentation link of the diagnostic under the cursor |
| `space r` | `rename_symbol` | Rename the symbol under the cursor in every file |
| `space a` | `code_action` | Pick from the language server's code actions at the selection |
| `space =` | `format` | Format the whole document with its formatter or language server |
| `space y` | `yank_to_clipboard` | Copy each selection to the system clipboard |
| `space Y` | `copy_location` | Copy where each selection is as `path:line` or `path:start-end` |
| `space p` | `paste_clipboard_after` | Paste the system clipboard after each selection |
| `space P` | `paste_clipboard_before` | Paste the system clipboard before each selection |
| `space x` | `buffer_close` | Close the document; its views show another one |
| `space h` | `dashboard` | Show the start dashboard over the panes |
| `space [` | `toggle_left_dock` | Show or hide the left dock |
| `space ]` | `toggle_right_dock` | Show or hide the right dock |
| `space -` | `toggle_bottom_dock` | Show or hide the bottom dock |

### Toggles (`space t`)

`space t w` and `space t b` flip a `config.toml` setting until the
next reload; `space t d` and `space t c` last for the rest of the run;
`space t h` changes the focused file alone.

| Keys | Command | What it does |
|---|---|---|
| `space t w` | `toggle_soft_wrap` | Wrap lines wider than the view, or stop wrapping them |
| `space t b` | `toggle_code_blocks` | Tint blocks of code by depth, or stop tinting them |
| `space t d` | `toggle_inline_diagnostics` | Show diagnostics inside the text, or stop showing them there |
| `space t c` | `toggle_color_preview` | Show swatches before the colors written in files, or stop showing them |
| `space t h` | `hex_toggle` | Read the file again as its hex dump, or from the dump back as text |

### Databases (`space q`)

| Keys | Command | What it does |
|---|---|---|
| `space q f` | `database_open` | Open a SQLite file |
| `space q c` | `database_connect` | Pick a connection of `databases.toml` to open |
| `space q ,` | `database_config` | Open `databases.toml`, made with a commented example when missing |
| `space q b` | `database_bind` | Pick a connection to bind to this project, or unbind from it |
| `space q N` | `database_add` | Add a connection to `databases.toml`, bound to this project, in a form |
| `space q o` | `database_docker` | Pick a running container that holds a database and connect to it |
| `space q O` | `database_docker_save` | Open the connection made by `database_docker` in the form, bound to this project |
| `space q C` | `database_edit` | Pick a connection to change in a form |
| `space q D` | `database_remove` | Pick a connection to remove from `databases.toml` or from this project |
| `space q q` | `database_console` | Pick a connection and open its console, connected |
| `space q a` | `database_attach` | Pick a connection for the focused document's statements to run in |
| `space q r` | `database_run` | Run the selected statements, else the statement under the cursor |
| `space q R` | `database_run_all` | Run every statement of the document, stopping at the first error |
| `space q i` | `database_statement` | Run one SQL statement in the focused console's database, else the one opened last |
| `space q e` | `database_export` | Write the rows of the focused grid's statement, or of the table selected in the Database panel, to a file as CSV, TSV, JSON or SQL |
| `space q n` | `database_more` | Read the next page of the result, or count pages |
| `space q x` | `database_cancel` | Cancel the statement of the focused console or result, else the newest running one |
| `space q p` | `database_pin` | Keep the focused result when the console runs again, or no longer |
| `space q w` | `database_commit` | Commit the open transaction of the focused console's database |
| `space q u` | `database_rollback` | Roll back the open transaction of the focused console's database |
| `space q m` | `database_commit_mode` | Switch the focused console's database between manual and auto commit |
| `space q t` | `database_tree` | Show the Database panel: the connections' schemas as a tree |
| `space q d` | `database_disconnect` | Close the database of the focused console or result, else the one opened last |
| `space q k` | `database_forget_password` | Pick a database password in the keyring to delete |
| `space q X` | `database_restart` | Stop the database helper, closing every connection; the next open starts it again |

### Git (`space g`)

| Keys | Command | What it does |
|---|---|---|
| `space g g` | `git_status` | List the changed files to open, stage and unstage them |
| `space g l` | `git_log` | Show the git log of the focused document's repository |
| `space g s` | `git_stage_hunk` | Stage the changed hunks the selections touch |
| `space g u` | `git_unstage_hunk` | Unstage the changed hunks the selections touch |
| `space g r` | `git_revert_hunk` | Revert the changed hunks the selections touch (undoable) |
| `space g d` | `git_diff_toggle` | Show or hide the file's changes in the view |
| `space g c` | `git_commit` | Open a commit message for the staged changes; saving it commits |
| `space g C` | `git_commit_amend` | Open the last commit's message to amend it; saving it amends |
| `space g f` | `git_fetch` | Fetch the branch's remote, or every remote without one |
| `space g p` | `git_pull` | Pull the branch's upstream, fast-forward only |
| `space g P` | `git_push` | Push the branch to its upstream; without one, pick a remote |
| `space g x` | `git_cancel` | Stop the running push, pull or fetch |
| `space g b` | `git_switch` | Switch to a branch, a remote branch or a tag |
| `space g B` | `git_branch_create` | Create a branch at HEAD and switch to it |
| `space g o` | `git_conflict_ours` | Resolve the conflicts the selections touch with our side |
| `space g t` | `git_conflict_theirs` | Resolve the conflicts the selections touch with their side |
| `space g O` | `git_conflict_both` | Resolve with our side, then theirs |
| `space g T` | `git_conflict_both_reverse` | Resolve with their side, then ours |
| `space g m` | `git_conflict_base` | Resolve the conflicts the selections touch with the merge base |
| `space g ret` | `git_continue` | Continue the merge, rebase, cherry-pick or revert |
| `space g A` | `git_abort` | Abort the merge, rebase, cherry-pick or revert, after asking |

### Views, windows and docks (`C-w`)

Each `C-w` letter also works with the second key held with `C-`.

| Keys | Command | What it does |
|---|---|---|
| `C-w v`, `C-w C-v` | `vsplit` | Split the view, the new one to the right |
| `C-w s`, `C-w C-s` | `hsplit` | Split the view, the new one below |
| `C-w q`, `C-w C-q` | `wclose` | Close the view; the last one stays |
| `C-w o`, `C-w C-o` | `wonly` | Close every other view |
| `C-w n`, `C-w C-n` | `new_window` | Open another window on this project, showing the same documents |
| `C-w w`, `C-w C-w` | `rotate_view` | Focus the next view |
| `C-w h`, `C-w C-h`, `C-w left` | `jump_view_left` | Focus the view, or the dock, to the left |
| `C-w j`, `C-w C-j`, `C-w down` | `jump_view_down` | Focus the view, or the dock, below |
| `C-w k`, `C-w C-k`, `C-w up` | `jump_view_up` | Focus the view, or the dock, above |
| `C-w l`, `C-w C-l`, `C-w right` | `jump_view_right` | Focus the view, or the dock, to the right |
| `C-w >`, `C-w +` | `grow_dock` | Make the focused or last focused dock bigger |
| `C-w <`, `C-w -` | `shrink_dock` | Make the focused or last focused dock smaller |

## Select mode (`[select]`)

Every normal-mode key works in select mode too, motions extending the
selections; `[select]` adds or replaces keys there.

| Keys | Command | What it does |
|---|---|---|
| `v` | `normal_mode` | Return to normal mode |

## Insert mode (`[insert]`)

Keys without a binding, `C-` or `A-` type their text.

| Keys | Command | What it does |
|---|---|---|
| `esc` | `normal_mode` | Return to normal mode |
| `backspace` | `delete_char_backward` | Delete the grapheme before each cursor |
| `del` | `delete_char_forward` | Delete the grapheme after each cursor |
| `ret` | `insert_newline` | Insert a line break at each cursor and indent the new line |
| `tab` | `insert_tab` | Insert one indentation step at each cursor: a tab, or spaces to the next indent stop |
| `left` | `move_char_left` | Move each cursor one grapheme left |
| `down` | `move_line_down` | Move each cursor one line down |
| `up` | `move_line_up` | Move each cursor one line up |
| `right` | `move_char_right` | Move each cursor one grapheme right |
| `home` | `goto_line_start` | Move each cursor to the start of its line |
| `end` | `goto_line_end` | Move each cursor to the end of its line |
| `pagedown` | `page_down` | Scroll a page down, the cursors moving with the text |
| `pageup` | `page_up` | Scroll a page up, the cursors moving with the text |
| `C-space`, `C-x` | `completion` | Show completions at the cursor: a directory's entries after a path, the language server's, then words from open documents |
| `C-k` | `signature_help` | Show the signature of the call around the cursor |
| `C-s` | `write` | Save the document to its file |

## Panels (`[panel]`)

While a panel (problems, locations) has the focus. Keys the table
leaves free run the normal-mode keys of commands that do not edit
text, so `space f` and `C-w` work there; no count, no register.

| Keys | Command | What it does |
|---|---|---|
| `j`, `down`, `C-n` | `panel_down` | Select the next panel row |
| `k`, `up`, `C-p` | `panel_up` | Select the previous panel row |
| `g g`, `home` | `panel_first` | Select the first panel row |
| `G`, `end` | `panel_last` | Select the last panel row |
| `C-d`, `pagedown` | `panel_page_down` | Select the panel row a page down |
| `C-u`, `pageup` | `panel_page_up` | Select the panel row a page up |
| `l`, `right` | `panel_expand` | Expand the selected group |
| `h`, `left` | `panel_collapse` | Collapse the selected group, or the selected item's |
| `ret` | `panel_open` | Go to the selected place, or expand or collapse the group |
| `/` | `panel_filter` | Filter the panel's rows |
| `tab` | `panel_next_tab` | Show the dock's next panel |
| `S-tab` | `panel_prev_tab` | Show the dock's previous panel |
| `q` | `panel_close` | Hide the panel's dock |
| `esc` | `panel_leave` | Return to the last focused view |

The panel filter line edits as the `:` line does and takes `down` /
`C-n`, `up` / `C-p` to move; `ret` keeps the filter, `esc` and `C-c`
clear it.

## Git log (`[git-log]`)

Looked up first while the focused view shows the git log, in normal
and select mode; keys it leaves free are the mode's own, so motions,
search and `space` keys work in the log. A `[git-log]` key hides a
longer mode key starting with it there (`p` hides a `p x` of yours).
The command palette shows these keys after the others, marked
`(git log)`.

| Keys | Command | What it does |
|---|---|---|
| `ret` | `git_log_details` | Show the details of the commit under the cursor |
| `y` | `git_log_copy_hash` | Copy the full hash of the commit under each cursor |
| `r` | `git_log_refresh` | Load the log again if a branch, tag or HEAD moved |
| `p` | `git_log_branches` | Pick a branch or tag and go to its commit |
| `P` | `git_log_filter` | Pick a branch or tag and show only its history |
| `o` | `git_log_order` | Switch between topological and date order |
| `c` | `git_log_switch` | Switch to the branch or tag on the commit, or detach `HEAD` there |
| `d` | `git_log_files` | Pick a file the commit changed and open it as it was in that commit |
| `R` | `git_log_reword` | Change the message of a commit of the current branch |

`esc` stops a jump that is still loading the commit it goes to.

## Schema tree (`[database-tree]`)

Looked up before the `[panel]` keys while the Database panel is focused;
the panel keys move, open and fold the tree. `a`, `e`, `D` and `B` act
on the selected row's connection.

| Keys | Command | What it does |
|---|---|---|
| `o` | `database_tree_rows` | Show the selected table's or view's rows in a grid |
| `c` | `database_tree_console` | Open the console of the selected row's connection |
| `y` | `database_tree_copy_name` | Copy the selected object's name, quoted where needed |
| `d` | `database_tree_ddl` | Show the statement that makes the selected object |
| `r` | `database_tree_refresh` | Read the selected node's part of the schema again |
| `s` | `database_tree_system` | Show or hide the system schemas and tables |
| `A` | `database_tree_all` | Show every connection, or only this project's |
| `a` | `database_add` | Add a connection |
| `e` | `database_edit` | Edit the selected row's connection |
| `D` | `database_remove` | Remove the selected row's connection |
| `B` | `database_bind` | Bind the selected row's connection to this project, or unbind it |

## Result grid (`[database-grid]`)

Looked up first while the focused view shows a result grid, in normal
and select mode, as `[git-log]` is in the log. The grid is read-only, so
the mode keys it hides only edit text there, but for `x`, `y` and `K`,
whose grid forms mean the same, and `tab` (`jump_forward` is still
`C-i`); `space y` still copies the text as shown. The command palette
marks these keys `(result)`.

| Keys | Command | What it does |
|---|---|---|
| `tab` | `database_cell_next` | Select the next cell, on to the next row |
| `S-tab` | `database_cell_prev` | Select the previous cell, back to the row before |
| `J` | `database_cell_down` | Select the cell below |
| `K` | `database_cell_up` | Select the cell above |
| `x` | `database_row_select` | Select the rows the selections are on |
| `X` | `database_column_select` | Select the cursor's column in every read row, 10 000 at most |
| `y` | `database_copy_tsv` | Copy the cells the selections touch as tab-separated values |
| `Y` | `database_copy_csv` | Copy them as comma-separated values |
| `A-y` | `database_copy_tsv_with_header` | Copy them as tab-separated values, the column names first |
| `A-Y` | `database_copy_csv_with_header` | Copy them as comma-separated values, the column names first |
| `ret` | `database_show_cell` | Show the whole value of the cell under the cursor |
| `=` | `database_column_fit` | Fit the cursor's column to its read values |
| `>` | `database_column_widen` | Widen the cursor's column by 4 cells, times the count |
| `<` | `database_column_narrow` | Narrow the cursor's column by 4 cells, times the count |

Going to the last row (`g e`, `G`) reads the result on to its end; `esc`
stops it.

## Fixed keys

### Label jump

While `g w` shows labels ([label jump](architecture/editing-model.md#label-jump)).

| Keys | What it does |
|---|---|
| a character, then a second | Label the visible places with that pair; with one place, or with the rest fitting the safe labels, jump to the nearest at once |
| `ret` as the second | The places where the first character ends a line |
| `ret` as the first | The last pair again |
| a label | Jump to its place |
| `space` / `backspace` | Next / previous group of labels, when they do not all fit |
| `esc`, `C-c` | Drop the labels |
| any other key | Drop the labels; after a jump to the nearest place it runs as a command there |

### Search labels

With `search-labels = true` in `config.toml` (default off), while a `/`
or `?` line is open.

| Keys | What it does |
|---|---|
| a label after a visible match | Accept the search at that match; in select mode add it as the primary selection |
| any other key | Edit the search line; label characters never continue a visible match |

### Node labels

While `m n` shows labels ([node labels](architecture/editing-model.md#node-labels)).

| Keys | What it does |
|---|---|
| a label | Select its node |
| `space` / `backspace` | Next / previous group of labels, when they do not all fit |
| `esc`, `C-c` | Drop the labels |
| any other key | Drop the labels |

### Text objects and surround

The character after `m i` or `m a` names the object, the one after
`m s`, `m d` or `m r` the pair ([text objects](architecture/editing-model.md#text-objects),
[surround](architecture/editing-model.md#surround)).

| Character | Text object (`m i`, `m a`) |
|---|---|
| `f` / `t` / `a` / `c` | Function / type / argument / comment, from the grammar |
| `w`, `W` | Word, WORD |
| `p` | Paragraph |
| `(` `)`, `[` `]`, `{` `}`, `<` `>` | That bracket pair |
| `"` `'` `` ` `` | That quote pair on the line |
| `m` | The nearest bracket pair of any kind |
| `q` | The nearest quote pair of any kind |
| `k` / `v` | Key / value of a pair or assignment |
| `i` | Indentation block |
| `s` | Subword (`camel`, `Case`, `snake`) |
| `n` | Number |
| `u` | URL |
| `x` | HTML / XML element |

| Character | Pair (`m s`, `m d`, `m r`) |
|---|---|
| `(` `)`, `[` `]`, `{` `}`, `<` `>` | That bracket pair |
| `t` | An HTML / XML tag; adding and replacing ask for its name |
| `m` | Delete and replace only: the nearest bracket pair of any kind |
| other punctuation and symbols (`"` `'` `` ` `` `*` `_` `\|` …) | The character on both sides |

### Pickers

Every key goes to an open picker.

| Keys | What it does |
|---|---|
| printable text | Type into the query |
| `backspace` `del`, `left` `right`, `home` / `C-a`, `end` / `C-e`, `C-u`, `C-w` | Edit the query; `backspace` at the start of a prefixed query goes back to files |
| `down` / `C-n`, `up` / `C-p` | Next / previous row, wrapping |
| `pagedown` / `pageup` | A page of rows down / up |
| `tab` / `S-tab` | Mark the row and move down / up; only move where rows cannot be marked |
| `A-a` | Mark every row shown, or unmark them all |
| `C-up` / `C-down` | Older / newer query of this kind |
| `A-p` | Preview on / off |
| `S-up` `S-down`, `S-pageup` `S-pagedown` | Scroll the preview by a line, by a page |
| `esc`, `C-c` | Close |

A file picker query (`space f`) starting with one of these characters
switches the picker; `backspace` at its start goes back to files, and
`\` before the character searches for it as a file name.

| First character | Picker |
|---|---|
| `>` | Commands |
| `/` | Search the text of the project's files |
| `:` | Go to a line of the focused file |
| `@` | Symbols of the focused file (outline) |
| `#` | Symbols of the workspace |
| `?` | List these prefixes |

The actions of each kind (`ret` first; with marked rows, an action
marked *many* applies to all of them):

| Picker | Keys |
|---|---|
| Files (`space f`) | `ret` open, `C-v` / `C-s` open in a split right / below (many) |
| Tabs (`space b`) | `ret` show, `C-v` / `C-s` split, `A-d` close, `A-w` save (many) |
| Commands (`space ?`) | `ret` run |
| Jumps (`space j`), marks (`space '`) | `ret` go to, `C-v` / `C-s` split, `C-q` keep in Locations, `A-d` remove / delete |
| Projects (`space o`) | `ret` switch this Querion to it, `C-o` open in a new window, `A-d` forget |
| Locations, references | `ret` go to, `C-v` / `C-s` split, `C-q` keep in Locations; `A-J` / `A-K` first row of the next / previous file |
| Code actions (`space a`) | `ret` apply |
| Symbols (`space s`, `space S`) | `ret` go to, `C-v` / `C-s` split; outline: `A-h` / `A-l` fold / unfold the symbol, `A-H` / `A-L` fold / unfold all |
| Project search (`space /`) | `ret` go to, `C-v` / `C-s` split, `C-q` keep in Locations; `A-r` regex, `A-c` case, `A-w` whole word, `A-f` freeze / search again; `A-J` / `A-K` first match of the next / previous file |
| Git status (`space g g`) | `ret` open, `C-v` / `C-s` split, `A-s` stage, `A-u` unstage (many; a folder row takes its files); `A-h` / `A-l` fold / unfold the folder, `A-H` / `A-L` fold / unfold all; `A-j` / `A-k` next / previous group; `A-J` / `A-K` next / previous file |
| Commit files (log `d`) | `ret` open (a folder: fold); `A-h` / `A-l` fold / unfold the folder, `A-H` / `A-L` fold / unfold all; `A-J` / `A-K` next / previous file |
| Branches (`space g b`, log `p`, `P`) | `ret` switch / go to / show |
| Remotes (`space g P` without upstream) | `ret` push |
| Connections (`space q c`, `space q q`, `space q a`, `space q C`, `space q D`) | `ret` connect / open the console / attach / edit / remove; `A-o` every connection or the project's again, `A-b` bind / unbind, `A-n` add, `A-e` edit, `A-d` remove |
| Bind (`space q b`) | `ret` bind to this project or unbind |
| Export formats (`space q e`) | `ret` export in that format |
| Containers (`space q o`) | `ret` connect, through a connection of `databases.toml` on the container when there is one |
| Connection form (`space q N`, `space q C`) | `ret` change the field, `A-s` save, `A-t` test, `A-k` type the password, `A-u` fill from a URL, `A-v` fill from the project's `.env`; `esc` asks before dropping changes |
| Line, prefixes | `ret` go to / type |

### Explorer

| Keys | What it does |
|---|---|
| `j` `down` `C-n`, `k` `up` `C-p` | Next / previous row |
| `g g` `home`, `G` `end` | First / last row |
| `C-d` / `C-u`, `pagedown` / `pageup` | Half a page / a page down, up |
| `l` `right` `ret` | Enter a directory; open a file |
| `C-v` / `C-s` | Open a file in a split right / below |
| `h` `left` `backspace` | Up to the parent; out of the deep search |
| `/` | Filter the rows |
| `tab` | Deep search on / off |
| `v`, `A-p` | Preview on / off |
| `S-up` `S-down`, `S-pageup` `S-pagedown` | Scroll the preview |
| `.` | Hidden and ignored entries on / off |
| `~` / `-` / `_` | Home / the focused document's directory / the project root |
| `?` | List these keys in the rows until the next key |
| `a` | New entry; a name ending in `/` makes a directory |
| `r` / `R` | Rename, the caret before the extension / at the end |
| `space`, `A-a` | Mark the row and step; mark every row shown, or none |
| `y` / `x` | Take the marked rows, else the row, to copy / to move |
| `p` | Paste what was taken here |
| `d` | Move the marked rows, else the row, to the trash, after asking |
| `q`, `esc`, `C-c` | Close; `esc` first leaves a rename, then clears the filter, then the taken entries and marks |

### Dashboard

| Keys | What it does |
|---|---|
| `j` `down` `tab` `C-n`, `k` `up` `S-tab` `C-p` | Next / previous row, wrapping |
| `ret` | Run the selected row |
| `f` `e` `o` `p` `n` `q`, `1`–`9` | Run that row: find file, explorer, recent projects, palette, new file, quit, a recent project (switching this Querion to it) |
| `C-o` | Open the selected recent project in a new window |
| `esc` | Close |

### Popups

| Keys | What it does |
|---|---|
| `C-d` / `C-u` | Hover: scroll half a page down / up; any other key closes it |
| `down` / `C-n`, `up` / `C-p` | Completion menu: next / previous item |
| `tab` | Completion menu: insert the item |
| `ret` | Completion menu: insert the item once one was chosen, else a line break |
| `tab` / `S-tab` | Snippet (experiment `snippets`, no menu open): next / previous tabstop; from the last, to the snippet's end. Its commands `exp_snippets_next`, `exp_snippets_prev`, `exp_snippets_end` take no default key |
| `A-n` / `A-p` | Signature help: next / previous signature |
| `esc` | Close the completion menu or signature help |

### The `:` line and other prompts

| Keys | What it does |
|---|---|
| `ret` | Run the line, search, rename or answer |
| `esc`, `C-c` | Close without running |
| `backspace` / `del` | Delete before / after the cursor; `backspace` on an empty line closes |
| `left` `right`, `home` / `C-a`, `end` / `C-e` | Move the cursor |
| `C-u` / `C-w` | Delete to the start / the word before the cursor |
| `up` / `down` | Older / newer line of the history (`:` and search only) |
| `tab` / `S-tab` | Complete the command name, or the theme after `theme`, forward / back (`:` only) |
| `C-v`, `C-V` | Paste the system clipboard at the cursor, as one line |
| `C-r` then a register | Insert that register at the cursor, as one line; `esc` / `C-c` after `C-r` drop the `C-r` only |

### Questions

| Question | Keys |
|---|---|
| Quit with unsaved files | `y` save and quit, `n` quit without saving, `esc` / `C-c` stay |
| Restore unsaved documents from a crash | `y` restore, `n` discard, `esc` / `C-c` later (the files stay) |
| A file operation (overwrite, move to trash) | `y` yes, any other key no |
| Abort the merge, rebase, … | `y` abort, any other key keeps it |
| Git asks (password, passphrase) | Type or paste (`C-v`, `C-r`) the answer, `ret` sends it, `esc` refuses, `C-c` refuses and stops the job |

### Mouse

| Where | What it does |
|---|---|
| Text | Click: place the cursor; double click: select the word; triple click: select the line; drag: select, scrolling past the edge |
| Text, with `S-` / `A-` | Click: extend the primary selection to it / add a selection there |
| Gutter | Click or drag: select whole lines |
| Wheel | Scroll the view, popup, picker or panel under the pointer; `S-` wheel or a sideways swipe scrolls sideways |
| Scrollbars | Click the track: jump there; drag the thumb: scroll |
| Tab bar | Click: show the document; middle click: close it; `…`: show the first hidden tab |
| Breadcrumbs | Click a symbol: the outline with it selected; a directory or the file: the explorer there |
| Status line | Click: focus the view |
| Dock | Click a tab: show that panel; click a row: select it, again: open it; drag the edge: resize |
| Pickers, explorer | Click: select the row; double click: as `ret` |
| Dashboard | Click: run the row; `C-` click a project: open it in a new window |

## Typed commands (`:`)

Typed after `:`; `!` after a name forces where noted. Any command in
the tables above also runs by its name (`:move_text_up`), without an
argument.

| Command | Short | What it does |
|---|---|---|
| `open` *file* | `o` | Open a file in the focused view |
| `write` [*path*] | `w` | Save the document, to a new path if given; `!` saves over a file changed on disk |
| `write-all` | `wa` | Save every modified document with a file; `!` as above |
| `write-quit` | `wq` | Save, then close as `quit` does; `!` saves over a changed file and quits whatever is unsaved |
| `quit` | `q` | Close the view; on a window's last view the window, else quit, asking about unsaved documents; `!` does not ask |
| `quit-all` | `qa` | Quit, asking about unsaved documents; `!` does not ask |
| `buffer-next` | `bn` | Show the next tab's document |
| `buffer-previous` | `bp` | Show the previous tab's document |
| `buffer-close` | `bc` | Close the document; `!` closes it unsaved |
| `vsplit` [*file*] | `vs` | Split the view, the new one to the right |
| `hsplit` [*file*] | `hs` | Split the view, the new one below |
| `new-window` | | Open another window on this project |
| `goto` *number* | `g` | Go to that line; past the end, the last line |
| `replace` `/pattern/replacement/` | `s` | Replace each regex match inside each selection; any delimiter, `$1` and `${name}` for groups |
| `grep` *text* | | Search the text of the files under the project root |
| `format` | `fmt` | Format the document with its formatter or language server |
| `copy-location` | | Copy each selection as `path:line` or `path:start-end` |
| `picker-resume` | | Open the last closed picker again |
| `problems` / `locations` | | Show the problems / the kept locations |
| `explorer-new` *path* | | Create an empty file and open it, or a directory for a path ending in `/` |
| `explorer-move` *path* | | Move or rename the file |
| `explorer-copy` *path* | | Copy the file as saved on disk |
| `explorer-delete` | | Move the file to the trash, after asking |
| `git-add` *glob* | | Stage the changed files the glob matches from the repository root |
| `git-unstage` *glob* | | Unstage the staged files the glob matches |
| `lsp-restart` | | Start the file's language server again |
| `config-reload` | | Read `config.toml`, the theme, `keymap.toml` and `languages.toml` again |
| `theme` [*name*] | | Use a theme until the next reload; without a name show the one in use |
| `recover` | | Look for unsaved documents a crash left and offer to restore them |
| `log` | | Open the log file |
| `profile` | | Show how long frames and background jobs took since the last report |

## Changing keys

Put a `keymap.toml` next to `config.toml` ([config.md](architecture/config.md#keymaptoml)).
Each table above takes `"keys" = "command"`; your entry replaces the
default for those keys, and `""` removes one:

```toml
[normal]
"space g g" = ""
"space G" = "git_status"

[git-log]
i = "git_log_details"
```

A key cannot both run a command and start a longer sequence in the
same table. Keys outside the tables above are fixed.

## Planned keys

Keys that planned changes bind, so later changes do not take them.
Each moves into the tables above when its change lands.

None now: changes 131 and 134 landed theirs above.

## Not yet a command

Useful keys other editors have that wait for a command first; each
would be its own change:

- Insert mode: delete the word before the cursor (`C-w`).
- Replace each selected character with the one typed next (`r`).
- Toggle line comments (`space c`, Helix's key).
- Extend the selection by the line above.
