//! The plan editor's state machine. Pure: it never touches the network or the page. The page
//! feeds it events and makes the one request it asks for.
//!
//! The owner's text is the only thing here that cannot be rebuilt, so it changes in exactly two
//! ways: the owner types (`Edit`), or a load the owner asked for with Open or Reload succeeds.
//! Everything else (a push from the socket, a failed save, a conflict) leaves it alone.

use crate::diff::{diff, Diff, DiffLine};

/// The five documents the editor may open, the same list the server allows.
pub const DOCS: [&str; 5] = [
    "plan.md",
    "intent.md",
    "ux.md",
    "architecture.md",
    "security.md",
];

pub fn is_doc(name: &str) -> bool {
    DOCS.contains(&name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Clean,
    Dirty,
    /// The diff is shown; Save is enabled only here.
    Reviewed,
    Saving,
    /// The file changed on disk. Save stays disabled until Reload.
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    pub content: String,
    pub hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadError {
    NotUtf8,
    Refused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveError {
    /// The server answered 409: the file on disk is not the one the editor opened.
    Conflict,
    TooLarge,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Start,
    Listed(Vec<String>),
    Open(String),
    Loaded(Result<Loaded, LoadError>),
    /// A reply tagged with the generation of the read it answers; a reply to an older read is
    /// dropped, so a late answer cannot undo a save.
    LoadedAt(u64, Result<Loaded, LoadError>),
    Edit(String),
    Review,
    Save,
    /// The new hash on success.
    Saved(Result<String, SaveError>),
    Reload,
    /// The socket reported a plan or gate change.
    Pushed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    List,
    Read(String),
    Put {
        name: String,
        content: String,
        base_hash: String,
    },
}

/// What the page should show. Built fresh from the editor, never kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub docs: Vec<String>,
    pub current: Option<String>,
    pub state: State,
    pub text: String,
    /// Only while the diff is on show (Reviewed, Saving).
    pub diff: Vec<DiffLine>,
    pub notice: Option<String>,
    pub can_pick: bool,
    pub can_edit: bool,
    pub can_review: bool,
    pub can_save: bool,
    pub can_reload: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pending {
    List,
    Open(String),
    Reload,
    /// A re-read after a push. Dropped if the owner has typed since.
    Refresh,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Doc {
    name: String,
    /// The hash the bytes on disk had when read: what Save compares against.
    base: String,
    disk: String,
    ends: Endings,
}

/// How the file on disk ends its lines. The page's textarea turns CRLF into LF, so an
/// all-CRLF file is edited as LF and written back as CRLF; a file that mixes endings
/// cannot be written back byte for byte and is shown read-only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Endings {
    Lf,
    Crlf,
    Mixed,
}

fn endings_of(text: &str) -> Endings {
    let (cr, crlf) = (text.matches('\r').count(), text.matches("\r\n").count());
    if cr == 0 {
        Endings::Lf
    } else if cr == crlf && text.matches('\n').count() == crlf {
        Endings::Crlf
    } else {
        Endings::Mixed
    }
}

/// A lone CR is a line end too, as the textarea treats it, so it cannot reach the saved bytes
/// bare.
fn to_lf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn to_crlf(text: &str) -> String {
    to_lf(text).replace('\n', "\r\n")
}

#[derive(Debug, Clone)]
pub struct Editor {
    docs: Vec<String>,
    doc: Option<Doc>,
    text: String,
    state: State,
    pending: Option<Pending>,
    /// Counts reads sent; the page tags each reply with the count it was sent under.
    read_gen: u64,
    notice: Option<&'static str>,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            docs: Vec::new(),
            doc: None,
            text: String::new(),
            state: State::Clean,
            pending: None,
            read_gen: 0,
            notice: None,
        }
    }
}

const CONFLICT: &str = "The file changed on disk. Your text is kept below. Use Reload from disk to read the new version; Save stays disabled until then.";
const MIXED: &str = "This file mixes line endings, so it is shown read-only: saving here would rewrite them. Edit it in another editor.";
const CUT_DIFF: &str =
    "The changes are too long and are not shown in full. Check the whole text before you save.";

impl Editor {
    pub fn state(&self) -> State {
        self.state
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The generation of the newest read; the page tags its reply with it.
    pub fn read_generation(&self) -> u64 {
        self.read_gen
    }

    pub fn step(&mut self, event: Event) -> Option<Request> {
        match event {
            Event::Start | Event::Pushed if self.doc.is_none() && self.pending.is_none() => {
                self.pending = Some(Pending::List);
                Some(Request::List)
            }
            Event::Pushed if self.state == State::Clean && self.pending.is_none() => {
                let name = self.doc.as_ref()?.name.clone();
                self.pending = Some(Pending::Refresh);
                self.read_gen += 1;
                Some(Request::Read(name))
            }
            Event::Listed(names) => {
                if self.pending == Some(Pending::List) {
                    self.pending = None;
                }
                // Only the allow-listed names, once each, in the fixed order.
                self.docs = DOCS
                    .iter()
                    .filter(|d| names.iter().any(|n| n == *d))
                    .map(|d| (*d).to_string())
                    .collect();
                None
            }
            Event::Open(name)
                if is_doc(&name)
                    && self.pending.is_none()
                    && self.state == State::Clean
                    && self.docs.contains(&name) =>
            {
                self.notice = None;
                self.pending = Some(Pending::Open(name.clone()));
                self.read_gen += 1;
                Some(Request::Read(name))
            }
            Event::Reload if self.can_reload() => {
                let name = self.doc.as_ref()?.name.clone();
                self.notice = None;
                self.pending = Some(Pending::Reload);
                self.read_gen += 1;
                Some(Request::Read(name))
            }
            Event::Loaded(result) => {
                self.loaded(result);
                None
            }
            Event::LoadedAt(g, result) => {
                if g == self.read_gen {
                    self.loaded(result);
                }
                None
            }
            Event::Edit(text) if self.can_edit() => {
                let doc = self.doc.as_ref()?;
                let disk = &doc.disk;
                let text = if doc.ends == Endings::Crlf {
                    to_lf(&text)
                } else {
                    text
                };
                if self.state != State::Conflict {
                    self.state = if text == *disk {
                        State::Clean
                    } else {
                        State::Dirty
                    };
                }
                self.text = text;
                self.notice = None;
                None
            }
            Event::Review if self.state == State::Dirty => {
                self.state = State::Reviewed;
                None
            }
            Event::Save if self.state == State::Reviewed => {
                let doc = self.doc.as_ref()?;
                self.state = State::Saving;
                self.notice = None;
                // A read still out was asked for before this save; its reply must not replace
                // the text that is being saved.
                if matches!(self.pending, Some(Pending::Refresh | Pending::Reload)) {
                    self.pending = None;
                }
                let content = match doc.ends {
                    Endings::Crlf => to_crlf(&self.text),
                    _ => self.text.clone(),
                };
                Some(Request::Put {
                    name: doc.name.clone(),
                    content,
                    base_hash: doc.base.clone(),
                })
            }
            Event::Saved(result) if self.state == State::Saving => {
                self.saved(result);
                None
            }
            _ => None,
        }
    }

    fn can_edit(&self) -> bool {
        let reading = matches!(
            self.pending,
            Some(Pending::Open(_) | Pending::Reload | Pending::List)
        );
        let read_only = self.doc.as_ref().is_some_and(|d| d.ends == Endings::Mixed);
        self.doc.is_some() && self.state != State::Saving && !reading && !read_only
    }

    fn can_reload(&self) -> bool {
        self.doc.is_some() && self.state != State::Saving && self.pending.is_none()
    }

    fn loaded(&mut self, result: Result<Loaded, LoadError>) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        // A refresh never overwrites text the owner has since changed.
        let wanted = match &pending {
            Pending::Open(_) | Pending::Reload => true,
            Pending::Refresh => self.state == State::Clean,
            Pending::List => false,
        };
        if !wanted {
            return;
        }
        match result {
            Ok(l) => {
                let name = match pending {
                    Pending::Open(n) => n,
                    _ => match &self.doc {
                        Some(d) => d.name.clone(),
                        None => return,
                    },
                };
                let ends = endings_of(&l.content);
                let content = if ends == Endings::Crlf {
                    to_lf(&l.content)
                } else {
                    l.content
                };
                self.text.clone_from(&content);
                self.doc = Some(Doc {
                    name,
                    base: l.hash,
                    disk: content,
                    ends,
                });
                self.state = State::Clean;
                self.notice = None;
            }
            // A failed background refresh is not worth a message; the owner changed nothing.
            Err(_) if pending == Pending::Refresh => {}
            Err(e) => {
                self.notice = Some(match e {
                    LoadError::NotUtf8 => {
                        "This file is not valid UTF-8, so it cannot be edited here."
                    }
                    LoadError::Refused => "The file could not be read.",
                });
            }
        }
    }

    fn saved(&mut self, result: Result<String, SaveError>) {
        match result {
            Ok(hash) => {
                if let Some(d) = self.doc.as_mut() {
                    d.base = hash;
                    d.disk.clone_from(&self.text);
                }
                self.state = State::Clean;
            }
            Err(SaveError::Conflict) => self.state = State::Conflict,
            Err(e) => {
                // The text is kept and the diff stays on show, so the owner can try again.
                self.state = State::Reviewed;
                self.notice = Some(match e {
                    SaveError::TooLarge => "The document is too large to save.",
                    _ => "The save failed. Your text is kept.",
                });
            }
        }
    }

    pub fn view(&self) -> View {
        let Diff {
            lines: diff,
            omitted,
        } = match (&self.doc, self.state) {
            (Some(d), State::Reviewed | State::Saving) => diff(&d.disk, &self.text),
            _ => Diff::default(),
        };
        let mut notices: Vec<&str> = Vec::new();
        if self.state == State::Conflict {
            notices.push(CONFLICT);
        }
        notices.extend(self.notice);
        if omitted > 0 {
            notices.push(CUT_DIFF);
        }
        if self.doc.as_ref().is_some_and(|d| d.ends == Endings::Mixed) {
            notices.push(MIXED);
        }
        View {
            docs: self.docs.clone(),
            current: self.doc.as_ref().map(|d| d.name.clone()),
            state: self.state,
            text: self.text.clone(),
            diff,
            notice: (!notices.is_empty()).then(|| notices.join(" ")),
            can_pick: self.pending.is_none() && self.state == State::Clean,
            can_edit: self.can_edit(),
            can_review: self.state == State::Dirty,
            can_save: self.state == State::Reviewed,
            can_reload: self.can_reload(),
        }
    }
}

#[cfg(test)]
#[path = "editor_tests.rs"]
mod tests;
