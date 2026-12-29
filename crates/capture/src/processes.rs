//! Decides whose sound goes into a share.
//!
//! Programs are recorded one by one, the way OBS does it for a single
//! application. Nothing is ever recorded "except Sharkord": Windows 10 does
//! not do that dependably. Sharkord simply never gets on the list, and
//! neither does a program that could have it inside.

use std::collections::{HashMap, HashSet};

/// Runs web pages for other programs, for this app as well.
const WEBVIEW: &str = "msedgewebview2.exe";
/// Any version of the client, the Electron one included.
const OWN_NAME: &str = "sharkord";

#[derive(Debug, Clone)]
pub struct Process {
    pub id: u32,
    pub parent: u32,
    /// Of the program file, in lower case.
    pub name: String,
    /// When it was started, zero when Windows does not tell.
    pub started: u64,
}

pub struct Processes {
    by_id: HashMap<u32, Process>,
}

impl Processes {
    pub fn new(list: Vec<Process>) -> Self {
        Processes {
            by_id: list.into_iter().map(|process| (process.id, process)).collect(),
        }
    }

    pub fn name(&self, id: u32) -> &str {
        self.by_id
            .get(&id)
            .map(|process| process.name.as_str())
            .unwrap_or("?")
    }

    /// None when it is gone. Its number may belong to a newer process by then.
    fn parent(&self, process: &Process) -> Option<&Process> {
        self.by_id.get(&process.parent).filter(|parent| {
            let is_older = parent.started <= process.started || process.started == 0;

            parent.id != process.id && parent.id != 0 && is_older
        })
    }

    /// The process itself first, then who started it, and so on.
    fn line(&self, id: u32) -> Vec<&Process> {
        let mut line: Vec<&Process> = Vec::new();
        let mut next = self.by_id.get(&id);

        while let Some(process) = next.filter(|next| line.iter().all(|seen| seen.id != next.id)) {
            line.push(process);
            next = self.parent(process);
        }

        line
    }

    fn is_inside(&self, id: u32, root: u32) -> bool {
        self.line(id).iter().any(|process| process.id == root)
    }

    /// Everything that belongs to Sharkord. `known` are this process and the
    /// browser processes of its webviews.
    fn own(&self, known: &[u32]) -> HashSet<u32> {
        let is_own = |id: u32| {
            let line = self.line(id);
            let is_ours = line
                .iter()
                .any(|process| known.contains(&process.id) || process.name.contains(OWN_NAME));
            // whose webview it is can not be told, so it could be ours
            let is_stray = line.iter().all(|process| process.name == WEBVIEW);

            is_ours || is_stray
        };

        self.by_id.keys().copied().filter(|id| is_own(*id)).collect()
    }

    /// The processes to record, each with everything it started. `target` is
    /// the program of the shared window, none for a screen. `playing` are the
    /// processes that have sound open.
    pub fn to_record(&self, target: Option<u32>, playing: &[u32], known: &[u32]) -> Vec<u32> {
        let own = self.own(known);
        // such as the desktop itself, from which Sharkord was started
        let is_clean = |root: u32| {
            self.by_id.contains_key(&root)
                && !own.contains(&root)
                && !own.iter().any(|id| self.is_inside(*id, root))
        };

        if let Some(target) = target {
            // the desktop starts most programs, a folder's window has no sound of theirs
            if self.name(target).eq_ignore_ascii_case("explorer.exe") {
                return Vec::new();
            }

            if is_clean(target) {
                return vec![target];
            }
        }

        let candidates: Vec<u32> = playing
            .iter()
            .copied()
            .filter(|id| target.is_none_or(|target| self.is_inside(*id, target)))
            .filter(|id| is_clean(*id))
            .collect();
        // one that is recorded along with another would be heard twice
        let mut roots: Vec<u32> = candidates
            .iter()
            .copied()
            .filter(|id| {
                !self.line(*id)[1..]
                    .iter()
                    .any(|above| candidates.contains(&above.id))
            })
            .collect();

        roots.sort_unstable();
        roots.dedup();

        roots
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPLORER: u32 = 10;
    const APP: u32 = 20;
    const APP_BROWSER: u32 = 21;
    const APP_SOUND: u32 = 22;
    const GAME: u32 = 30;
    const CHROME: u32 = 40;
    const CHROME_SOUND: u32 = 41;
    const OTHER_HOST: u32 = 50;
    const OTHER_SOUND: u32 = 52;
    const PLAYING: [u32; 6] = [EXPLORER, APP_SOUND, GAME, CHROME, CHROME_SOUND, OTHER_SOUND];

    fn process(id: u32, parent: u32, name: &str, started: u64) -> Process {
        Process {
            id,
            parent,
            name: name.into(),
            started,
        }
    }

    fn list() -> Vec<Process> {
        vec![
            process(EXPLORER, 0, "explorer.exe", 1),
            process(APP, EXPLORER, "client.exe", 2),
            process(APP_BROWSER, APP, WEBVIEW, 3),
            process(APP_SOUND, APP_BROWSER, WEBVIEW, 4),
            process(GAME, EXPLORER, "game.exe", 5),
            process(CHROME, EXPLORER, "chrome.exe", 6),
            process(CHROME_SOUND, CHROME, "chrome.exe", 7),
            process(OTHER_HOST, EXPLORER, "teams.exe", 8),
            process(51, OTHER_HOST, WEBVIEW, 9),
            process(OTHER_SOUND, 51, WEBVIEW, 10),
        ]
    }

    #[test]
    fn a_window_brings_only_its_own_program() {
        let processes = Processes::new(list());

        assert_eq!(processes.to_record(Some(GAME), &PLAYING, &[APP]), [GAME]);
        assert_eq!(processes.to_record(Some(CHROME), &PLAYING, &[APP]), [CHROME]);
    }

    #[test]
    fn a_screen_brings_everyone_but_sharkord() {
        let processes = Processes::new(list());

        // the explorer started Sharkord, recording it would record Sharkord too
        assert_eq!(
            processes.to_record(None, &PLAYING, &[APP]),
            [GAME, CHROME, OTHER_SOUND]
        );
    }

    #[test]
    fn a_folder_window_does_not_bring_what_was_started_from_the_desktop_with_sharkord() {
        let recorded = Processes::new(list()).to_record(Some(EXPLORER), &PLAYING, &[APP]);

        assert!(!recorded.contains(&EXPLORER) && !recorded.contains(&APP_SOUND));
    }

    #[test]
    fn sharkord_is_never_recorded_even_when_asked_for() {
        let processes = Processes::new(list());

        for target in [APP, APP_BROWSER, APP_SOUND] {
            assert!(processes.to_record(Some(target), &PLAYING, &[APP]).is_empty());
        }
    }

    #[test]
    fn a_webview_without_a_known_program_counts_as_sharkord() {
        let mut list = list();

        // the link to the app is missing
        list.iter_mut()
            .find(|process| process.id == APP_BROWSER)
            .unwrap()
            .parent = 999;

        let processes = Processes::new(list);

        assert!(!processes.to_record(None, &PLAYING, &[APP]).contains(&APP_SOUND));
        assert!(!processes
            .to_record(None, &PLAYING, &[APP, APP_BROWSER])
            .contains(&APP_SOUND));
    }

    #[test]
    fn the_electron_client_counts_as_sharkord() {
        let mut list = list();

        list.push(process(60, EXPLORER, "sharkord.exe", 11));
        list.push(process(61, 60, "sharkord.exe", 12));

        assert!(!Processes::new(list)
            .to_record(None, &[61, GAME], &[APP])
            .contains(&61));
    }

    #[test]
    fn a_reused_number_is_no_parent() {
        // the real parent of the app is gone, the game got its number later
        let list = vec![
            process(APP, GAME, "client.exe", 2),
            process(GAME, 0, "game.exe", 5),
        ];

        assert_eq!(
            Processes::new(list).to_record(Some(GAME), &[GAME], &[APP]),
            [GAME]
        );
    }

    #[test]
    fn a_circle_of_parents_ends() {
        let list = vec![process(1, 2, "a.exe", 0), process(2, 1, "b.exe", 0)];

        assert_eq!(Processes::new(list).to_record(Some(1), &[1, 2], &[APP]), [1]);
    }
}
