use querion_config::{Key, KeyCode, Modifiers};

use super::{ConnectionPick, PickerKind};
use crate::layout::Axis;

/// What an action does; what that means depends on the kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionId {
    /// Open, show, run, go to or apply the row.
    Accept,
    /// As `Accept`, into a new view split off the focused one.
    Split(Axis),
    CloseBuffer,
    SaveBuffer,
    /// Open the form of a new connection.
    AddConnection,
    /// Open the form of the row's connection.
    EditConnection,
    /// Remove the row's connection, asking first.
    RemoveConnection,
    /// Ask for the value of the form's field, or step a choice.
    ChangeField,
    /// Write the form's connection into `databases.toml`.
    SaveConnection,
    /// Ask for the form's password.
    GivePassword,
    /// Open a session with the form's values and close it.
    TestConnection,
    /// Fill the form from a connection URL.
    FillFromUrl,
    /// Fill the form from a `.env` file.
    FillFromEnv,
    /// Find the database servers of the form's ssh host, to fill it.
    FindServers,
}

/// The rows an action applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marks {
    /// The selected row.
    One,
    /// The marked rows when any are marked, else the selected row.
    Many,
}

/// A key of a picker kind and what it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Action {
    pub key: Key,
    /// What the hint row says it does.
    pub label: &'static str,
    pub id: ActionId,
    pub marks: Marks,
    /// Whether the picker stays open with its items rebuilt.
    pub stays_open: bool,
}

const fn key(code: KeyCode, mods: Modifiers) -> Key {
    Key::new(code, mods)
}

const RET: Key = key(KeyCode::Enter, Modifiers::NONE);
const C_V: Key = key(KeyCode::Char('v'), Modifiers::CTRL);
const C_S: Key = key(KeyCode::Char('s'), Modifiers::CTRL);
const A_D: Key = key(KeyCode::Char('d'), Modifiers::ALT);
const A_W: Key = key(KeyCode::Char('w'), Modifiers::ALT);
const A_S: Key = key(KeyCode::Char('s'), Modifiers::ALT);
const A_U: Key = key(KeyCode::Char('u'), Modifiers::ALT);
const A_N: Key = key(KeyCode::Char('n'), Modifiers::ALT);
const A_E: Key = key(KeyCode::Char('e'), Modifiers::ALT);
const A_K: Key = key(KeyCode::Char('k'), Modifiers::ALT);
const A_T: Key = key(KeyCode::Char('t'), Modifiers::ALT);
const A_V: Key = key(KeyCode::Char('v'), Modifiers::ALT);
const A_F: Key = key(KeyCode::Char('f'), Modifiers::ALT);

const fn action(key: Key, label: &'static str, id: ActionId, marks: Marks) -> Action {
    Action {
        key,
        label,
        id,
        marks,
        stays_open: false,
    }
}

const fn staying(key: Key, label: &'static str, id: ActionId, marks: Marks) -> Action {
    Action {
        stays_open: true,
        ..action(key, label, id, marks)
    }
}

const SPLITS_MANY: [Action; 2] = [
    action(C_V, "split", ActionId::Split(Axis::Vertical), Marks::Many),
    action(C_S, "split", ActionId::Split(Axis::Horizontal), Marks::Many),
];

const FILES: [Action; 3] = [
    action(RET, "open", ActionId::Accept, Marks::Many),
    SPLITS_MANY[0],
    SPLITS_MANY[1],
];

const BUFFERS: [Action; 5] = [
    action(RET, "show", ActionId::Accept, Marks::Many),
    SPLITS_MANY[0],
    SPLITS_MANY[1],
    staying(A_D, "close", ActionId::CloseBuffer, Marks::Many),
    staying(A_W, "save", ActionId::SaveBuffer, Marks::Many),
];

const COMMANDS: [Action; 1] = [action(RET, "run", ActionId::Accept, Marks::One)];

const LINE: [Action; 1] = [action(RET, "go to", ActionId::Accept, Marks::One)];

const PREFIXES: [Action; 1] = [action(RET, "type", ActionId::Accept, Marks::One)];

const PASSWORDS: [Action; 1] = [action(RET, "forget", ActionId::Accept, Marks::One)];
const CONTAINERS: [Action; 1] = [action(RET, "connect", ActionId::Accept, Marks::One)];
const SERVERS: [Action; 1] = [action(RET, "fill", ActionId::Accept, Marks::One)];
const EXPORT_FORMATS: [Action; 1] = [action(RET, "export", ActionId::Accept, Marks::One)];

/// The connections picker's actions: `ret` for its pick, then the keys
/// every one has.
const fn connections(ret: Action) -> [Action; 4] {
    [
        ret,
        staying(A_N, "add", ActionId::AddConnection, Marks::One),
        staying(A_E, "edit", ActionId::EditConnection, Marks::One),
        staying(A_D, "remove", ActionId::RemoveConnection, Marks::One),
    ]
}

const CONNECT: Action = action(RET, "connect", ActionId::Accept, Marks::One);
const EDIT: Action = action(RET, "edit", ActionId::Accept, Marks::One);
const REMOVE: Action = action(RET, "remove", ActionId::Accept, Marks::One);
const CONNECTIONS: [Action; 4] = connections(CONNECT);
const EDIT_CONNECTIONS: [Action; 4] = connections(EDIT);
const REMOVE_CONNECTIONS: [Action; 4] = connections(REMOVE);

const CONNECTION_FORM: [Action; 7] = [
    staying(RET, "change", ActionId::ChangeField, Marks::One),
    staying(A_S, "save", ActionId::SaveConnection, Marks::One),
    staying(A_T, "test", ActionId::TestConnection, Marks::One),
    staying(A_K, "password", ActionId::GivePassword, Marks::One),
    staying(A_U, "URL", ActionId::FillFromUrl, Marks::One),
    staying(A_V, ".env", ActionId::FillFromEnv, Marks::One),
    staying(A_F, "find", ActionId::FindServers, Marks::One),
];

impl PickerKind {
    /// The kind's actions, `ret` first.
    #[must_use]
    pub const fn actions(&self) -> &'static [Action] {
        match self {
            Self::Files { .. } => &FILES,
            Self::Buffers => &BUFFERS,
            Self::Commands { .. } => &COMMANDS,
            Self::Line { .. } => &LINE,
            Self::Prefixes => &PREFIXES,
            Self::Passwords => &PASSWORDS,
            Self::Containers { .. } => &CONTAINERS,
            Self::Servers { .. } => &SERVERS,
            Self::ExportFormat => &EXPORT_FORMATS,
            Self::Connections { pick } => match pick {
                ConnectionPick::Open => &CONNECTIONS,
                ConnectionPick::Edit => &EDIT_CONNECTIONS,
                ConnectionPick::Remove => &REMOVE_CONNECTIONS,
            },
            Self::ConnectionForm { .. } => &CONNECTION_FORM,
        }
    }

    /// The action `key` runs.
    #[must_use]
    pub fn action(&self, key: Key) -> Option<&'static Action> {
        self.actions().iter().find(|action| action.key == key)
    }

    /// Whether rows can be marked: some action applies to marked rows.
    #[must_use]
    pub fn marks(&self) -> bool {
        self.actions()
            .iter()
            .any(|action| action.marks == Marks::Many)
    }

    /// The hint row: each action's keys, `/`-joined for one label, and
    /// its label; `tab mark` after `ret` and the splits when rows can be
    /// marked.
    #[must_use]
    pub fn hints(&self) -> String {
        let mut parts: Vec<(String, &str)> = Vec::new();
        let mut marked = !self.marks();
        for action in self.actions() {
            let opening = matches!(action.id, ActionId::Accept | ActionId::Split(_));
            if !opening && !marked {
                parts.push(("tab".to_owned(), "mark"));
                marked = true;
            }
            match parts.last_mut() {
                Some((keys, label)) if *label == action.label => {
                    keys.push('/');
                    keys.push_str(&action.key.to_string());
                }
                _ => parts.push((action.key.to_string(), action.label)),
            }
        }
        if !marked {
            parts.push(("tab".to_owned(), "mark"));
        }
        parts
            .iter()
            .map(|(keys, label)| format!("{keys} {label}"))
            .collect::<Vec<_>>()
            .join("  ")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use super::*;
    use crate::document::DocumentId;

    fn kinds() -> [PickerKind; 10] {
        [
            PickerKind::Files {
                root: PathBuf::from("/r"),
            },
            PickerKind::Buffers,
            PickerKind::Commands {
                count: None,
                register: None,
            },
            PickerKind::Line {
                document: DocumentId(1),
            },
            PickerKind::Prefixes,
            PickerKind::Passwords,
            PickerKind::Connections {
                pick: ConnectionPick::Open,
            },
            PickerKind::Connections {
                pick: ConnectionPick::Edit,
            },
            PickerKind::Connections {
                pick: ConnectionPick::Remove,
            },
            PickerKind::ConnectionForm {
                title: "New connection".to_owned(),
            },
        ]
    }

    /// Keys the picker itself handles before or beside the actions.
    const RESERVED: [&str; 25] = [
        "esc",
        "C-c",
        "tab",
        "S-tab",
        "A-a",
        "C-up",
        "C-down",
        "down",
        "up",
        "C-n",
        "C-p",
        "pagedown",
        "pageup",
        "backspace",
        "del",
        "left",
        "right",
        "home",
        "end",
        "C-a",
        "C-e",
        "C-u",
        "C-w",
        "space",
        "a",
    ];

    #[test]
    fn every_key_is_unique_in_its_kind_and_no_picker_key() {
        let reserved: Vec<Key> = RESERVED
            .iter()
            .map(|text| Key::parse(text).unwrap_or_else(|err| panic!("{text}: {err}")))
            .collect();
        for kind in kinds() {
            let keys: BTreeSet<Key> = kind.actions().iter().map(|action| action.key).collect();
            assert_eq!(keys.len(), kind.actions().len(), "{kind:?}");
            assert_eq!(kind.actions()[0].key, RET, "{kind:?}");
            for key in &keys {
                assert!(!reserved.contains(key), "{kind:?}: {key}");
            }
        }
    }

    #[test]
    fn marks_per_kind() {
        let marking: Vec<bool> = kinds().iter().map(PickerKind::marks).collect();
        assert_eq!(
            marking,
            [
                true, true, false, false, false, false, false, false, false, false
            ]
        );
    }

    #[test]
    fn hints_group_keys_of_one_label() {
        let hints: Vec<String> = kinds().iter().map(PickerKind::hints).collect();
        assert_eq!(
            hints,
            [
                "ret open  C-v/C-s split  tab mark",
                "ret show  C-v/C-s split  tab mark  A-d close  A-w save",
                "ret run",
                "ret go to",
                "ret type",
                "ret forget",
                "ret connect  A-n add  A-e edit  A-d remove",
                "ret edit  A-n add  A-e edit  A-d remove",
                "ret remove  A-n add  A-e edit  A-d remove",
                "ret change  A-s save  A-t test  A-k password  A-u URL  A-v .env  A-f find",
            ]
        );
    }
}
