//! Lets the user choose what to share, in the window of `overlay.rs`.

use base64::prelude::{Engine, BASE64_STANDARD};
use serde::Serialize;
use sharkord_capture::{Source, SourceKind};
use std::sync::Mutex;
use tokio::sync::oneshot;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Offer {
    id: String,
    is_screen: bool,
    /// Whose sound to share, where the picture was chosen elsewhere.
    is_sound: bool,
    title: String,
    thumbnail: Option<String>,
}

impl From<&Source> for Offer {
    fn from(source: &Source) -> Self {
        let thumbnail = (!source.thumbnail.is_empty()).then(|| {
            format!(
                "data:image/jpeg;base64,{}",
                BASE64_STANDARD.encode(&source.thumbnail)
            )
        });

        Offer {
            id: source.subject.id(),
            is_screen: source.subject.kind == SourceKind::Screen,
            is_sound: false,
            title: source.title.clone(),
            thumbnail,
        }
    }
}

/// The id of the choice to share the sound of every program but Sharkord.
#[cfg(target_os = "linux")]
pub const ALL_SOUND: &str = "all";

#[cfg(target_os = "linux")]
impl Offer {
    /// `all` comes first, the screen has the words for it.
    pub fn sounds(programs: &[sharkord_capture::Program]) -> Vec<Offer> {
        let offer = |id: String, title: &str| Offer {
            id,
            is_screen: false,
            is_sound: true,
            title: title.into(),
            thumbnail: None,
        };
        let programs = programs
            .iter()
            .map(|program| offer(format!("program:{}", program.id), &program.title));

        std::iter::once(offer(ALL_SOUND.into(), ""))
            .chain(programs)
            .collect()
    }
}

struct Pending {
    offers: Vec<Offer>,
    answer: oneshot::Sender<String>,
}

/// One question at a time, a new one cancels the last.
#[derive(Default)]
pub struct Picker {
    pending: Mutex<Option<Pending>>,
}

impl Picker {
    fn replace(&self, pending: Option<Pending>) -> Option<Pending> {
        let mut current = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        std::mem::replace(&mut current, pending)
    }

    /// The receiver fails when nothing is chosen.
    /// Otherwise it gets the id of the offer.
    pub fn ask(&self, offers: Vec<Offer>) -> oneshot::Receiver<String> {
        let (answer, receiver) = oneshot::channel();

        self.replace(Some(Pending { offers, answer }));

        receiver
    }

    /// None while there is nothing to choose.
    pub fn offers(&self) -> Option<Vec<Offer>> {
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        pending.as_ref().map(|pending| pending.offers.clone())
    }

    /// Only takes what was offered.
    pub fn choose(&self, id: &str) {
        let Some(pending) = self.replace(None) else {
            return;
        };
        let is_offered = pending.offers.iter().any(|offer| offer.id == id);

        if is_offered {
            let _ = pending.answer.send(id.to_string());
        }
    }

    pub fn cancel(&self) {
        self.replace(None);
    }

    pub fn is_open(&self) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharkord_capture::Subject;

    fn offer(handle: isize) -> Offer {
        Offer::from(&Source {
            subject: Subject {
                kind: SourceKind::Window,
                handle,
            },
            title: "Notes".into(),
            thumbnail: Vec::new(),
        })
    }

    #[test]
    fn answers_with_an_offered_source_only() {
        let picker = Picker::default();
        let mut answer = picker.ask(vec![offer(1)]);

        picker.choose("window:1");
        assert_eq!(answer.try_recv().unwrap(), "window:1");

        let mut answer = picker.ask(vec![offer(1)]);

        picker.choose("window:2");
        assert!(answer.try_recv().is_err());
    }

    #[test]
    fn a_new_question_cancels_the_last() {
        let picker = Picker::default();
        let mut first = picker.ask(vec![offer(1)]);
        let _second = picker.ask(vec![offer(2)]);

        assert!(matches!(
            first.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        assert!(picker.is_open());
        picker.cancel();
        assert!(!picker.is_open());
    }
}
