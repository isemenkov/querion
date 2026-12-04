use std::path::PathBuf;
use std::time::{Duration, Instant};

use querion_editor::{
    Activities, ActivityId, Editor, Invocation, LOADER_DELAY, LOADER_HOLD, LOADER_SECONDS, Loader,
    Origin, Request, ServerId,
};
use querion_remote::Target;

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

const A: ActivityId = ActivityId(1);
const B: ActivityId = ActivityId(2);
const C: ActivityId = ActivityId(3);

fn started(label: &str, at: Instant) -> Activities {
    let mut activities = Activities::default();
    activities.start(A, label.to_owned(), at);
    activities
}

fn run(editor: &mut Editor, command: &str) {
    editor
        .run(command, Invocation::new(Instant::now()))
        .unwrap_or_else(|err| panic!("{err}"));
}

fn label(activities: &Activities) -> Option<&str> {
    activities.loader().map(|loader| loader.label.as_str())
}

#[test]
fn nothing_shows_before_the_delay() {
    let start = Instant::now();
    let mut activities = started("opening a", start);
    assert!(!activities.tick(start));
    assert_eq!(activities.loader(), None);
    assert_eq!(activities.deadline(start), Some(start + LOADER_DELAY));
    assert!(!activities.tick(start + ms(299)));
    assert!(activities.tick(start + LOADER_DELAY));
    assert_eq!(
        activities.loader(),
        Some(&Loader {
            label: "opening a".to_owned(),
            seconds: None,
            others: 0,
            warning: false,
        })
    );
    assert_eq!(activities.deadline(start + LOADER_DELAY), None);
}

#[test]
fn quick_work_never_shows() {
    let start = Instant::now();
    let mut activities = started("opening a", start);
    activities.end(A);
    assert!(!activities.tick(start + ms(10_000)));
    assert_eq!(activities.loader(), None);
    assert_eq!(activities.deadline(start), None);
    assert!(!activities.is_running());
}

#[test]
fn the_loader_is_held_once_shown() {
    let start = Instant::now();
    let shown = start + LOADER_DELAY;
    let mut activities = started("opening a", start);
    activities.tick(shown);
    activities.end(A);
    assert!(!activities.tick(shown + ms(1)));
    assert_eq!(label(&activities), Some("opening a"));
    assert_eq!(
        activities.deadline(shown + ms(1)),
        Some(shown + LOADER_HOLD)
    );
    assert!(!activities.tick(shown + ms(499)));
    assert!(activities.tick(shown + LOADER_HOLD));
    assert_eq!(activities.loader(), None);
    assert_eq!(activities.deadline(shown + LOADER_HOLD), None);
}

#[test]
fn work_shown_long_enough_goes_at_once() {
    let start = Instant::now();
    let mut activities = started("opening a", start);
    activities.tick(start + LOADER_DELAY);
    activities.tick(start + ms(2000));
    activities.end(A);
    assert!(activities.tick(start + ms(2000)));
    assert_eq!(activities.loader(), None);
}

#[test]
fn the_next_job_follows_without_a_gap() {
    let start = Instant::now();
    let mut activities = started("formatting a", start);
    activities.tick(start + LOADER_DELAY);
    let formatted = start + ms(2000);
    activities.end(A);
    activities.tick(formatted);
    assert_eq!(activities.loader(), None, "nothing follows");

    let mut activities = started("formatting a", start);
    activities.tick(start + LOADER_DELAY);
    activities.start(B, "saving a".to_owned(), formatted);
    activities.end(A);
    activities.tick(formatted);
    assert_eq!(label(&activities), Some("formatting a"));
    activities.tick(formatted + ms(299));
    assert_eq!(label(&activities), Some("formatting a"));
    activities.tick(formatted + LOADER_DELAY);
    assert_eq!(label(&activities), Some("saving a"));

    let mut activities = started("formatting a", start);
    activities.tick(start + LOADER_DELAY);
    activities.start(B, "saving a".to_owned(), formatted);
    activities.end(A);
    activities.tick(formatted);
    activities.end(B);
    assert!(activities.tick(formatted + ms(10)), "the save was quick");
    assert_eq!(activities.loader(), None);
}

#[test]
fn a_stream_of_short_jobs_does_not_keep_the_loader() {
    let start = Instant::now();
    let mut activities = started("formatting a", start);
    activities.tick(start + LOADER_DELAY);
    let end = start + ms(2000);
    activities.end(A);
    let mut gone = None;
    for n in 0..20 {
        let at = end + ms(100 * n);
        activities.start(ActivityId(10 + n), "hover".to_owned(), at);
        activities.tick(at);
        if activities.loader().is_none() {
            gone.get_or_insert(at);
        }
        activities.end(ActivityId(9 + n));
    }
    let gone = gone.unwrap_or_else(|| panic!("the loader stayed"));
    assert!(gone <= end + 2 * LOADER_DELAY, "{:?}", gone - end);
}

#[test]
fn the_oldest_shows_first_and_counts_the_others() {
    let start = Instant::now();
    let mut activities = Activities::default();
    activities.start(B, "second".to_owned(), start + ms(50));
    activities.start(A, "first".to_owned(), start);
    activities.start(C, "young".to_owned(), start + ms(500));
    activities.tick(start + ms(600));
    let loader = activities.loader().unwrap_or_else(|| panic!("no loader"));
    assert_eq!((loader.label.as_str(), loader.others), ("first", 1));
    activities.tick(start + ms(800));
    assert_eq!(activities.loader().map(|loader| loader.others), Some(2));
    activities.end(A);
    activities.tick(start + ms(800));
    let loader = activities.loader().unwrap_or_else(|| panic!("no loader"));
    assert_eq!((loader.label.as_str(), loader.others), ("second", 1));
}

#[test]
fn seconds_count_from_the_third_on() {
    let start = Instant::now();
    let mut activities = started("opening a", start);
    activities.tick(start + ms(2_999));
    assert_eq!(activities.loader().and_then(|loader| loader.seconds), None);
    assert!(activities.tick(start + LOADER_SECONDS));
    let seconds = |activities: &Activities| activities.loader().and_then(|l| l.seconds);
    assert_eq!(seconds(&activities), Some(3));
    assert!(!activities.tick(start + ms(3900)));
    assert!(activities.tick(start + ms(4000)));
    assert_eq!(seconds(&activities), Some(4));
}

#[test]
fn progress_changes_the_label_and_unknown_ids_are_ignored() {
    let start = Instant::now();
    let mut activities = started("git pull", start);
    activities.tick(start + LOADER_DELAY);
    activities.progress(A, "git pull: receiving objects 45%".to_owned());
    assert!(activities.tick(start + ms(400)));
    assert_eq!(label(&activities), Some("git pull: receiving objects 45%"));
    activities.progress(B, "other".to_owned());
    activities.end(B);
    assert!(!activities.tick(start + ms(500)));
    assert!(activities.is_running());
}

#[test]
fn a_question_comes_first_then_a_silent_host_without_a_delay() {
    let since = Instant::now();
    let start = since + ms(7_000);
    let mut activities = started("opening a", start);
    activities.set_silent(Some(("box is not answering".to_owned(), since)));
    activities.tick(start);
    let loader = activities.loader().unwrap_or_else(|| panic!("no loader"));
    assert_eq!(
        (loader.label.as_str(), loader.seconds, loader.warning),
        ("box is not answering", Some(7), true)
    );
    assert_eq!(loader.others, 0, "younger than the delay");
    assert_eq!(activities.silent(), Some(("box is not answering", 7)));
    activities.set_question(Some("box asks a question".to_owned()));
    activities.tick(start + ms(400));
    let loader = activities.loader().unwrap_or_else(|| panic!("no loader"));
    assert_eq!(
        (loader.label.as_str(), loader.seconds, loader.warning),
        ("box asks a question", None, false)
    );
    assert_eq!(loader.others, 1);
    activities.set_question(None);
    activities.set_silent(None);
    assert_eq!(activities.silent(), None);
    activities.end(A);
    assert!(activities.tick(start + ms(401)), "neither is held");
    assert_eq!(activities.loader(), None);
}

#[test]
fn a_project_switch_keeps_what_runs() {
    let start = Instant::now();
    let mut editor = Editor::with_builtin_commands();
    editor
        .activities_mut()
        .start(A, "saving a".to_owned(), start);
    editor.leave_project();
    editor.tick_activities(start + LOADER_DELAY);
    assert_eq!(
        editor.loader().map(|loader| loader.label.as_str()),
        Some("saving a")
    );
}

#[test]
fn a_list_says_it_loads_after_the_delay_from_the_first_look() {
    let start = Instant::now();
    let mut editor = Editor::with_builtin_commands();
    editor.set_picker_preview(false);
    editor.set_directories(PathBuf::from("/w"), PathBuf::from("/w"));
    run(&mut editor, "file_picker");
    let Some(Request::ListFiles { picker, .. }) = editor.take_requests().pop() else {
        panic!("no listing");
    };
    assert!(!editor.tick_activities(start));
    assert!(!editor.list_loading());
    assert!(!editor.is_animated());
    assert_eq!(editor.activity_deadline(start), Some(start + LOADER_DELAY));
    editor.picker_items(picker, vec!["a".to_owned()], false);
    assert!(!editor.tick_activities(start + ms(200)));
    assert!(editor.tick_activities(start + LOADER_DELAY));
    assert!(editor.list_loading() && editor.is_animated());
    assert!(
        !editor.tick_activities(start + LOADER_DELAY + ms(50)),
        "still loading"
    );
    assert_eq!(editor.activity_deadline(start + LOADER_DELAY), None);
    editor.picker_items(picker, Vec::new(), true);
    editor.close_picker();
    assert!(editor.tick_activities(start + ms(400)));
    assert!(!editor.list_loading());
    assert_eq!(editor.activity_deadline(start + ms(400)), None);
}

#[test]
fn an_ssh_question_behind_a_picker_says_so_until_it_opens() {
    let start = Instant::now();
    let target = Target::parse(b"ssh://box").unwrap_or_else(|err| panic!("{err}"));
    let mut editor = Editor::with_builtin_commands();
    editor.set_remote(Some(&target));
    run(&mut editor, "buffer_picker");
    editor.ssh_ask(1, "password:".to_owned());
    editor.tick_activities(start);
    assert_eq!(
        editor.loader().map(|loader| loader.label.as_str()),
        Some("box asks a question, close this to answer")
    );
    editor.close_picker();
    assert!(editor.prompt().is_some());
    editor.tick_activities(start + ms(1));
    assert_eq!(editor.loader(), None);
}

#[test]
fn a_remote_querion_keeps_the_reason_it_is_not_connected() {
    use querion_editor::remote::RemoteStatus;
    let target = Target::parse(b"ssh://box").unwrap_or_else(|err| panic!("{err}"));
    let mut editor = Editor::with_builtin_commands();
    assert_eq!(editor.connection_line(), None, "a local Querion");
    editor.set_remote(Some(&target));
    let line = |editor: &Editor| editor.connection_line();
    assert_eq!(
        line(&editor),
        Some(("connecting to box…".to_owned(), false))
    );
    editor.set_remote_error("cannot connect to box: no route".to_owned());
    editor.set_remote_status(RemoteStatus::Down);
    let failed = (
        "cannot connect to box: no route; :ssh_reconnect tries again".to_owned(),
        true,
    );
    assert_eq!(line(&editor), Some(failed));
    editor.set_remote_status(RemoteStatus::Connecting);
    assert_eq!(
        line(&editor),
        Some(("connecting to box…".to_owned(), false))
    );
    editor.set_remote_status(RemoteStatus::Connected);
    assert_eq!(
        line(&editor),
        Some(("connecting to box…".to_owned(), false))
    );
    editor.set_remote_error("cannot open box: denied".to_owned());
    assert_eq!(
        line(&editor),
        Some(("cannot open box: denied".to_owned(), true))
    );
    editor.set_remote_placed();
    assert_eq!(line(&editor), None);
}

#[test]
fn a_picker_and_an_explorer_opened_before_the_place_list_after_it() {
    let target = Target::parse(b"ssh://box").unwrap_or_else(|err| panic!("{err}"));
    let placed = |command: &str| {
        let mut editor = Editor::with_builtin_commands();
        editor.set_remote(Some(&target));
        run(&mut editor, command);
        editor.take_requests();
        editor.set_directories(PathBuf::from("/srv/app/src"), PathBuf::from("/srv/app"));
        editor.set_remote_placed();
        editor.take_requests()
    };
    assert!(placed("file_picker").iter().any(|request| matches!(
        request,
        Request::ListFiles { root, .. } if root == &PathBuf::from("/srv/app")
    )));
    let listed = |requests: &[Request], wanted: &str| {
        requests.iter().any(|request| {
            matches!(request, Request::ListDir { dir, .. } if dir == &PathBuf::from(wanted))
        })
    };
    assert!(listed(&placed("file_explorer"), "/srv/app"));
    assert!(listed(
        &placed("file_explorer_in_current_buffer_directory"),
        "/srv/app/src"
    ));
    assert!(
        !placed("buffer_picker")
            .iter()
            .any(|request| matches!(request, Request::ListFiles { .. } | Request::ListDir { .. }))
    );
}

#[test]
fn a_failed_connect_ends_what_waits_for_the_place_with_its_reason() {
    let target = Target::parse(b"ssh://box").unwrap_or_else(|err| panic!("{err}"));
    let mut editor = Editor::with_builtin_commands();
    editor.set_remote(Some(&target));
    run(&mut editor, "file_explorer");
    editor.remote_place_failed("cannot connect to box: no route");
    let explorer = editor.explorer().unwrap_or_else(|| panic!("no explorer"));
    assert!(!explorer.is_stale());
    assert_eq!(explorer.error(), Some("cannot connect to box: no route"));
    editor.close_explorer();
    run(&mut editor, "file_picker");
    editor.remote_place_failed("cannot connect to box: no route");
    assert!(editor.picker().is_some_and(|picker| !picker.is_stale()));
    assert_eq!(
        editor.message(),
        Some("cannot list files: cannot connect to box: no route")
    );
}

const LOADS: &str = "Initializing JS/TS language features…";

fn server(id: u64, name: &str) -> Origin {
    Origin::Server {
        id: ServerId(id),
        name: name.to_owned(),
    }
}

fn definition(servers: &[u64]) -> Origin {
    Origin::Request {
        what: "definition".to_owned(),
        servers: servers.iter().copied().map(ServerId).collect(),
    }
}

fn shown(activities: &Activities) -> Option<(&str, usize)> {
    activities
        .loader()
        .map(|loader| (loader.label.as_str(), loader.others))
}

#[test]
fn own_work_comes_before_older_progress_and_both_are_counted() {
    let start = Instant::now();
    let mut activities = Activities::default();
    activities.start_from(A, "Indexing  45%".to_owned(), server(1, "ra"), start);
    activities.tick(start + LOADER_DELAY);
    assert_eq!(shown(&activities), Some(("ra: Indexing  45%", 0)));
    activities.progress(A, "Indexing  46%".to_owned());
    activities.tick(start + ms(310));
    assert_eq!(shown(&activities), Some(("ra: Indexing  46%", 0)));
    activities.start_from(C, String::new(), server(2, "gopls"), start + ms(320));
    activities.start(B, "saving a".to_owned(), start + ms(400));
    activities.tick(start + ms(700));
    assert_eq!(shown(&activities), Some(("saving a", 2)));
    activities.set_question(Some("?".to_owned()));
    activities.tick(start + ms(700));
    assert_eq!(shown(&activities), Some(("?", 3)));
    activities.set_question(None);
    activities.end(B);
    activities.end(A);
    activities.tick(start + ms(2_000));
    assert_eq!(shown(&activities), Some(("gopls", 0)));
}

#[test]
fn a_request_is_one_entry_with_the_progress_of_its_servers() {
    let start = Instant::now();
    let mut activities = Activities::default();
    activities.start_from(A, LOADS.to_owned(), server(2, "ts"), start);
    let asked = start + ms(5_000);
    activities.start_from(B, "vue: definition".to_owned(), definition(&[1, 2]), asked);
    activities.tick(asked + ms(299));
    assert_eq!(shown(&activities), Some((&*format!("ts: {LOADS}"), 0)));
    activities.tick(asked + LOADER_DELAY);
    let joined = format!("definition: {LOADS}");
    assert_eq!(shown(&activities), Some((&*joined, 0)));
    assert_eq!(activities.loader().and_then(|l| l.seconds), None);
    activities.tick(asked + ms(12_000));
    assert_eq!(activities.loader().and_then(|l| l.seconds), Some(12));

    let mut ended = activities.clone();
    ended.end(A);
    ended.tick(asked + ms(12_000));
    assert_eq!(shown(&ended), Some(("vue: definition", 0)));

    activities.end(B);
    activities.tick(asked + ms(12_000));
    assert_eq!(shown(&activities), Some((&*format!("ts: {LOADS}"), 0)));
}

#[test]
fn joined_progress_is_counted_once_and_other_progress_on_its_own() {
    let start = Instant::now();
    let mut activities = Activities::default();
    activities.start(A, "saving a".to_owned(), start);
    activities.start_from(B, "x: definition".to_owned(), definition(&[1]), start);
    activities.start_from(C, LOADS.to_owned(), server(1, "x"), start);
    let at = start + ms(1_000);
    activities.tick(at);
    assert_eq!(shown(&activities), Some(("saving a", 1)));
    let hover = ActivityId(4);
    activities.start_from(hover, "x: hover".to_owned(), definition(&[1]), start);
    activities.tick(at);
    assert_eq!(shown(&activities), Some(("saving a", 2)), "two requests");
    activities.end(hover);
    activities.start_from(
        ActivityId(5),
        "Checking".to_owned(),
        server(1, "x"),
        start + ms(1),
    );
    activities.tick(at);
    assert_eq!(shown(&activities), Some(("saving a", 2)), "its second work");
    activities.end(A);
    activities.tick(at);
    let joined = format!("definition: {LOADS}");
    assert_eq!(shown(&activities), Some((&*joined, 1)), "the oldest work");
}

#[test]
fn progress_of_another_documents_server_is_not_joined() {
    let start = Instant::now();
    let mut activities = Activities::default();
    activities.start_from(A, "Indexing".to_owned(), server(3, "ra"), start);
    activities.start_from(B, "vue: definition".to_owned(), definition(&[1, 2]), start);
    activities.tick(start + LOADER_DELAY);
    assert_eq!(shown(&activities), Some(("vue: definition", 1)));
}
