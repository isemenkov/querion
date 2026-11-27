//! Git command lines and the parsing of their output. Nothing here runs
//! a process or touches the file system; the binary does, so this stays
//! plain data in, plain data out.

mod blob;
mod branch;
mod commit;
mod commit_files;
mod graph;
mod index;
mod log;
mod operation;
mod refs;
mod repo;
mod reword;
mod show;
mod status;
mod sync;

pub use blob::{
    CHECK_ARGS, Check, ObjectId, Rev, TEXT_HEAD, check_line, oid_line, parse_check, read_args, text,
};
pub use branch::{
    Head, SHORT_HEAD_ARGS, SwitchTo, branch_exists_args, check_branch_args, parse_head_state,
    split_remote, switch_args, switch_error, valid_branch,
};
pub use commit::{
    BRANCH_ARGS, COMMENT_CHAR_ARGS, COMMITTED_ARGS, CONFLICTED_ARGS, CommentChar,
    LAST_MESSAGE_ARGS, MERGE_MESSAGE_FILE, MESSAGE_FILE, REFLOG_MESSAGES_ARGS, SEQUENCE_HEADS,
    STAGED_ARGS, Staged, Template, block_range, commit_args, heading, parse_comment_char,
    parse_hash_text, parse_messages, parse_paths, parse_staged, strip,
};
pub use commit_files::{ChangedFile, FileChange, FileSide, commit_files_args, parse_commit_files};
pub use graph::{
    COLORS, CUT_ROWS, Cut, CutKind, Edge, Graph, Half, LANE_CAP, Row, RowKind, RowSet, Segment,
    UP_ROWS,
};
pub use index::{
    Entry, MODE_EXECUTABLE, MODE_FILE, entries_args, hash_args, parse_entries, parse_hash,
    remove_args, update_args,
};
pub use log::{
    Commit, HEAD_CHAIN_ARGS, IdReader, LogReader, Order, Ref, RefKind, Scope, log_args, parse_refs,
};
pub use operation::{
    Operation, REBASE_APPLY_DIR, REBASE_CONTINUE_ARGS, REBASE_ENV, REBASE_MERGE_DIR,
    operation_error, read_operation,
};
pub use refs::{HEAD_ARGS, REFS_ARGS, RefEntry, parse_head, parse_ref_list};
pub use repo::{DISCOVER_ARGS, Failure, Repo, classify, parse_discover};
pub use reword::{
    Author, FULL_BRANCH_ARGS, RAW_COMMITS_ARGS, REWORD_FILE, RawCommit, RewordTemplate, SIGN_ARGS,
    ancestor_args, author_args, commit_tree_args, later_args, message_args, parse_author,
    parse_ids, parse_raw_commits, parse_sign, pushed_args, reword_head_args, subject,
    update_ref_args,
};
pub use show::{Details, FileStat, SHOWN_FILES, parse_show, show_args};
pub use status::{
    ADD_ARGS, EntryKind, REMOVE_CACHED_ARGS, RESTORE_ARGS, Status, StatusEntry, StatusReader,
    diff_args, parse_status, pathspec_input, status_args,
};
pub use sync::{
    PULL_ARGS, REMOTES_ARGS, Remote, SYNC_ENV, SyncCommand, SyncOutput, UPSTREAM_ARGS, Upstream,
    count_args, fetch_args, is_secret, parse_progress, parse_remotes, parse_upstream, push_args,
};

/// Set for every call: reads never take `index.lock`, nothing prompts,
/// Git LFS fetches nothing, and messages stay in English for `classify`.
pub const ENV: &[(&str, &str)] = &[
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_LFS_SKIP_SMUDGE", "1"),
    ("GIT_LITERAL_PATHSPECS", "1"),
    ("LC_ALL", "C"),
];

/// Set for a read whose pathspec uses magic such as `:(glob)`: `ENV`
/// with literal pathspecs off, which would take the magic as part of the
/// path.
pub const GLOB_ENV: &[(&str, &str)] = &[
    ("GIT_OPTIONAL_LOCKS", "0"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_LFS_SKIP_SMUDGE", "1"),
    ("GIT_LITERAL_PATHSPECS", "0"),
    ("LC_ALL", "C"),
];

/// Set for calls that write the index: `ENV` without
/// `GIT_OPTIONAL_LOCKS`, which only reads may skip.
pub const WRITE_ENV: &[(&str, &str)] = &[
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_LFS_SKIP_SMUDGE", "1"),
    ("GIT_LITERAL_PATHSPECS", "1"),
    ("LC_ALL", "C"),
];

/// Set for `git commit`: nothing prompts, while hooks run in the
/// user's locale.
pub const COMMIT_ENV: &[(&str, &str)] = &[("GIT_TERMINAL_PROMPT", "0")];

/// Removed for every call, so an environment inherited from a git hook
/// or a shell cannot point the calls at another repository.
pub const ENV_REMOVE: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_PAGER",
];
