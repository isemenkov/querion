//! The questions ssh and the database helper ask in the minibuffer,
//! one at a time, oldest first.

use std::collections::VecDeque;

use querion_config::{KeyCode, Modifiers};
use querion_db_protocol::{AskId, SessionId};
use zeroize::Zeroizing;

use crate::editor::Editor;
use crate::input::{KeyPress, has_command_modifier, printable};
use crate::prompt::{Prompt, PromptKind};
use crate::request::Request;

/// The text typed as an answer: shown by `Debug` as `Answer(..)`, so it
/// never reaches a log, and overwritten when dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct Answer(Zeroizing<String>);

impl Answer {
    #[must_use]
    pub fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The bytes, moved and not copied.
    #[must_use]
    pub fn into_bytes(mut self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(std::mem::take(&mut *self.0).into_bytes())
    }
}

impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Answer(..)")
    }
}

/// Who asks a question, with its number there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asker {
    /// The database helper, for a session.
    Database { session: SessionId, ask: AskId },
    /// The ssh of a database's tunnel, in its connect attempt.
    DatabaseSsh { attempt: u64, ask: u64 },
}

#[derive(Debug, Clone)]
struct Question {
    asker: Asker,
    kind: PromptKind,
    label: String,
}

impl Question {
    /// Of ssh, with the text it prompts with.
    fn of_ssh(asker: Asker, prompt: String) -> Self {
        let kind = if is_secret(&prompt) {
            PromptKind::Secret
        } else {
            PromptKind::Answer
        };
        let mut label = prompt;
        label.truncate(label.trim_end().len());
        label.push(' ');
        Self { asker, kind, label }
    }
}

/// The question a prompt shown asks.
#[derive(Debug, Clone)]
struct Asking {
    prompt: u64,
    question: Question,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Questions {
    /// Waiting for the minibuffer, oldest first.
    questions: VecDeque<Question>,
    asking: Option<Asking>,
}

impl Editor {
    /// The ssh of a database's tunnel asks `prompt` in connect attempt
    /// `attempt`; `Request::DatabaseSshAnswer` answers, opened in the
    /// minibuffer at once, or once the open prompt, picker or explorer
    /// closes.
    pub fn database_ssh_ask(&mut self, attempt: u64, ask: u64, prompt: String) {
        self.ask(Question::of_ssh(
            Asker::DatabaseSsh { attempt, ask },
            prompt,
        ));
    }

    /// Connect attempt `attempt` of a database's tunnel ended: its
    /// questions are dropped, the open one's prompt closed.
    pub fn database_ssh_questions_end(&mut self, attempt: u64) {
        self.drop_questions(
            |asker| matches!(asker, Asker::DatabaseSsh { attempt: of, .. } if of == attempt),
        );
    }

    /// The database helper asks for the password of `session`; the answer
    /// goes back as `Request::DatabaseAnswer`, opened as
    /// `database_ssh_ask`'s.
    pub(crate) fn database_ask(&mut self, session: SessionId, ask: AskId, label: String) {
        self.ask(Question {
            asker: Asker::Database { session, ask },
            kind: PromptKind::Secret,
            label,
        });
    }

    /// The database helper asks whether to keep the password of
    /// `session`; `Request::DatabaseKeep` answers.
    pub(crate) fn database_ask_to_keep(&mut self, session: SessionId, ask: AskId, label: String) {
        self.ask(Question {
            asker: Asker::Database { session, ask },
            kind: PromptKind::KeepPassword,
            label,
        });
    }

    fn ask(&mut self, question: Question) {
        self.questions.questions.push_back(question);
        self.open_offer();
    }

    /// Whether a window shows the prompt.
    fn prompt_shown(&self, id: u64) -> bool {
        self.all_windows()
            .filter_map(|window| window.prompt.as_ref())
            .any(|prompt| prompt.id() == id)
    }

    /// Opens the oldest waiting question when nothing else is open here
    /// and no window shows one; true when one opened.
    pub(crate) fn open_question(&mut self) -> bool {
        if self.window.prompt.is_some()
            || self.window.picker.is_some()
            || self.window.explorer.is_some()
        {
            return false;
        }
        if let Some(asking) = &self.questions.asking {
            if self.prompt_shown(asking.prompt) {
                return false;
            }
            self.put_question_back();
        }
        let Some(question) = self.questions.questions.pop_front() else {
            return false;
        };
        let prompt = Prompt::new(question.kind.clone(), question.label.clone());
        let id = prompt.id();
        self.open_prompt(prompt);
        self.questions.asking = Some(Asking {
            prompt: id,
            question,
        });
        true
    }

    fn put_question_back(&mut self) {
        if let Some(asking) = self.questions.asking.take() {
            self.questions.questions.push_front(asking.question);
        }
    }

    /// The question open here is put back first in line when something
    /// else takes the minibuffer.
    pub(crate) fn displace_question(&mut self) {
        let open = self.window.prompt.as_ref().map(Prompt::id);
        if let Some(asking) = &self.questions.asking
            && open == Some(asking.prompt)
        {
            self.put_question_back();
        }
    }

    /// Drops the questions of the askers `of` picks, closing the prompt
    /// of one that is shown.
    fn drop_questions(&mut self, of: impl Fn(Asker) -> bool) {
        self.questions
            .questions
            .retain(|question| !of(question.asker));
        if let Some(Asking { prompt, .. }) = self
            .questions
            .asking
            .take_if(|asking| of(asking.question.asker))
        {
            for window in self.all_windows_mut() {
                window.prompt.take_if(|open| open.id() == prompt);
            }
        }
    }

    /// A session of the database helper closed, or every one with `None`.
    pub(crate) fn database_questions_end(&mut self, of: Option<SessionId>) {
        self.drop_questions(|asker| {
            matches!(asker, Asker::Database { session, .. } if of.is_none_or(|of| of == session))
        });
    }

    /// A key in the question whether to keep a password: `y` keeps, `n`
    /// and `esc` do not, others do nothing, as it opens by itself.
    pub(crate) fn keep_password_key(&mut self, press: &KeyPress) {
        for key in std::iter::once(press.key).chain(press.fallback) {
            let plain = key.mods.is_empty();
            let keep = match key.code {
                KeyCode::Char('y') if plain => true,
                KeyCode::Char('n') | KeyCode::Esc if plain => false,
                KeyCode::Char('c') if key.mods == Modifiers::CTRL => false,
                _ => continue,
            };
            if let Some(question) = self.close_question()
                && let Asker::Database { ask, .. } = question.asker
            {
                self.requests.push(Request::DatabaseKeep { ask, keep });
            }
            return;
        }
    }

    /// A key in a question's prompt: `ret` answers, `esc` refuses, `C-c`
    /// stops the job; the line keys edit.
    pub(crate) fn question_key(&mut self, press: &KeyPress) {
        for key in std::iter::once(press.key).chain(press.fallback) {
            let plain = key.mods.is_empty();
            let ctrl = key.mods == Modifiers::CTRL;
            let Some(prompt) = &mut self.window.prompt else {
                return;
            };
            match key.code {
                KeyCode::Enter if plain => {
                    let answer = Answer::new(prompt.input().to_owned());
                    self.answer_question(Some(answer), false);
                }
                KeyCode::Esc if plain => self.answer_question(None, false),
                KeyCode::Char('c') if ctrl => self.answer_question(None, true),
                KeyCode::Backspace if plain => prompt.backspace(),
                KeyCode::Delete if plain => prompt.delete(),
                KeyCode::Left if plain => prompt.left(),
                KeyCode::Right if plain => prompt.right(),
                KeyCode::Home if plain => prompt.home(),
                KeyCode::Char('a') if ctrl => prompt.home(),
                KeyCode::End if plain => prompt.end(),
                KeyCode::Char('e') if ctrl => prompt.end(),
                KeyCode::Char('u') if ctrl => prompt.clear_to_start(),
                KeyCode::Char('w') if ctrl => prompt.delete_word_back(),
                _ if key == press.key && !has_command_modifier(key) => {
                    match printable(press.text.as_deref()) {
                        Some(text) => prompt.insert(text),
                        None => continue,
                    }
                }
                _ => continue,
            }
            return;
        }
    }

    /// Closes the prompt open here and gives the question it asked.
    fn close_question(&mut self) -> Option<Question> {
        let open = self.window.prompt.take()?.id();
        let asking = self
            .questions
            .asking
            .take_if(|asking| asking.prompt == open)?;
        Some(asking.question)
    }

    /// Closes the question's prompt with `answer`, `None` refusing;
    /// `stop` also stops its job.
    fn answer_question(&mut self, answer: Option<Answer>, stop: bool) {
        let Some(question) = self.close_question() else {
            return;
        };
        match question.asker {
            Asker::DatabaseSsh { ask, .. } => self.requests.push(Request::DatabaseSshAnswer {
                ask,
                answer: answer.filter(|_| !stop),
            }),
            Asker::Database { ask, session } => {
                self.test_answered(session, answer.as_ref());
                self.requests.push(Request::DatabaseAnswer { ask, answer });
            }
        }
    }
}

/// Whether an askpass prompt asks for a secret: it names a password,
/// passphrase, PIN or token. Usernames and host-key questions are not.
#[must_use]
pub fn is_secret(prompt: &str) -> bool {
    prompt
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .any(|word| {
            word == "pin"
                || word.starts_with("password")
                || word.starts_with("passphrase")
                || word.starts_with("token")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_told_from_plain_questions() {
        for prompt in [
            "Password for 'https://me@github.com': ",
            "Enter passphrase for key '/home/me/.ssh/id_ed25519': ",
            "Enter PIN for 'ECDSA-SK key': ",
            "Personal access token: ",
            "me@host's password: ",
        ] {
            assert!(is_secret(prompt), "{prompt}");
        }
        for prompt in [
            "Username for 'https://github.com': ",
            "Are you sure you want to continue connecting (yes/no/[fingerprint])? ",
            "Typing pins: ",
        ] {
            assert!(!is_secret(prompt), "{prompt}");
        }
    }
}
