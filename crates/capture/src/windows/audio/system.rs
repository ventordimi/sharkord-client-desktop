//! What Windows says about processes and who plays sound.

use crate::processes::{Process, Processes};
use crate::windows::window;
use windows::core::{Interface, BOOL};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HWND, LPARAM};
use windows::Win32::Media::Audio::{
    eRender, AudioSessionStateExpired, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
    MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::EnumChildWindows;

/// Zero when it is not known.
fn start_time(id: u32) -> u64 {
    let mut created = FILETIME::default();
    let mut unused = [FILETIME::default(); 3];
    let [exited, kernel, user] = &mut unused;

    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) else {
            return 0;
        };
        let result = GetProcessTimes(process, &mut created, exited, kernel, user);
        let _ = CloseHandle(process);

        if result.is_err() {
            return 0;
        }
    }

    (created.dwHighDateTime as u64) << 32 | created.dwLowDateTime as u64
}

pub fn processes() -> Processes {
    let mut list = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };

    unsafe {
        if let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut result = Process32FirstW(snapshot, &mut entry);

            while result.is_ok() {
                let length = entry.szExeFile.iter().position(|unit| *unit == 0).unwrap_or(0);

                list.push(Process {
                    id: entry.th32ProcessID,
                    parent: entry.th32ParentProcessID,
                    name: String::from_utf16_lossy(&entry.szExeFile[..length]).to_lowercase(),
                    started: start_time(entry.th32ProcessID),
                });
                result = Process32NextW(snapshot, &mut entry);
            }

            let _ = CloseHandle(snapshot);
        }
    }

    Processes::new(list)
}

/// The processes with sound open on any output, playing right now or not.
pub fn playing() -> windows::core::Result<Vec<u32>> {
    let mut ids = Vec::new();

    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;

        for index in 0..devices.GetCount()? {
            // one broken output must not silence the others
            let sessions = devices
                .Item(index)
                .and_then(|device| device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None))
                .and_then(|manager| manager.GetSessionEnumerator());
            let Ok(sessions) = sessions else {
                continue;
            };

            for index in 0..sessions.GetCount()? {
                let Ok(session) = sessions.GetSession(index) else {
                    continue;
                };

                if session.GetState() == Ok(AudioSessionStateExpired) {
                    continue;
                }

                if let Ok(id) = session
                    .cast::<IAudioSessionControl2>()
                    .and_then(|session| session.GetProcessId())
                {
                    ids.push(id);
                }
            }
        }
    }

    ids.sort_unstable();
    ids.dedup();
    // the sounds of Windows itself
    ids.retain(|id| *id != 0);

    Ok(ids)
}

/// The process behind a window. Store apps are shown in a window of the
/// system, the app itself is a part of that.
pub fn program_of(target: HWND) -> u32 {
    struct Search {
        frame: u32,
        app: Option<u32>,
    }

    unsafe extern "system" fn visit(child: HWND, search: LPARAM) -> BOOL {
        let search = &mut *(search.0 as *mut Search);
        let id = window::process_id(child);

        if id != search.frame && id != 0 {
            search.app = Some(id);
        }

        search.app.is_none().into()
    }

    let frame = window::process_id(target);

    if processes().name(frame) != "applicationframehost.exe" {
        return frame;
    }

    let mut search = Search { frame, app: None };

    unsafe {
        let _ = EnumChildWindows(
            Some(target),
            Some(visit),
            LPARAM(&mut search as *mut Search as isize),
        );
    }

    search.app.unwrap_or(frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_this_process_and_who_started_it() {
        let id = std::process::id();
        let processes = processes();

        assert!(
            processes.name(id).starts_with("sharkord"),
            "{}",
            processes.name(id)
        );
        assert!(start_time(id) > 0);
        // it is Sharkord, so there is nothing to record
        assert!(processes.to_record(Some(id), &[id], &[]).is_empty());
    }

    #[test]
    fn lists_who_has_sound_open() {
        let _ = wasapi::initialize_mta();

        // a computer without any output is fine too
        if let Ok(ids) = playing() {
            assert!(!ids.contains(&0));
        }
    }
}
