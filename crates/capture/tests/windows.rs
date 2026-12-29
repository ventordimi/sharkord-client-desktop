//! Captures real windows. Runs on Windows, and under Wine for everything but
//! desktop duplication, which falls back to GDI there.
#![cfg(windows)]

use sharkord_capture::{Options, Reply, Share, Shares, SourceKind, Subject};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, MonitorFromWindow, UpdateWindow, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const OPTIONS: Options = Options {
    max_width: 1920,
    max_height: 1080,
    frame_rate: 30,
    has_cursor: false,
    has_audio: false,
};

unsafe extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_DESTROY {
        PostQuitMessage(0);
    }

    DefWindowProcW(window, message, w, l)
}

/// A plain window without a frame, on a thread that keeps it alive.
struct TestWindow(isize);

impl TestWindow {
    fn open(class: windows::core::PCWSTR, bgr: u32, left: i32, top: i32, width: i32, height: i32) -> Self {
        let (sender, receiver) = mpsc::channel();
        let class = class.0 as usize;

        std::thread::spawn(move || unsafe {
            let class = windows::core::PCWSTR(class as *const u16);
            let info = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                lpszClassName: class,
                hbrBackground: CreateSolidBrush(COLORREF(bgr)),
                ..Default::default()
            };

            RegisterClassW(&info);

            let window = CreateWindowExW(
                WS_EX_TOPMOST,
                class,
                w!("test"),
                WS_POPUP | WS_VISIBLE,
                left,
                top,
                width,
                height,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let _ = UpdateWindow(window);

            sender.send(window.0 as isize).unwrap();

            let mut message = MSG::default();

            while GetMessageW(&mut message, None, 0, 0).as_bool() {
                DispatchMessageW(&message);
            }
        });

        let handle = receiver.recv().unwrap();

        std::thread::sleep(Duration::from_millis(500));

        TestWindow(handle)
    }

    fn handle(&self) -> HWND {
        HWND(self.0 as *mut _)
    }

    fn subject(&self) -> Subject {
        Subject {
            kind: SourceKind::Window,
            handle: self.0,
        }
    }

    fn close(&self) {
        unsafe { PostMessageW(Some(self.handle()), WM_CLOSE, WPARAM(0), LPARAM(0)) }.unwrap();
    }
}

struct Frame {
    number: u64,
    width: usize,
    height: usize,
    body: Vec<u8>,
}

impl Frame {
    fn luma(&self, x: usize, y: usize) -> u8 {
        self.body[32 + y * self.width + x]
    }
}

struct Page {
    shares: Shares,
    key: String,
    after: u64,
}

impl Page {
    fn open(subject: Subject, options: Options) -> Self {
        let shares = Shares::default();
        let key = shares
            .add("page", Share::start(subject, options).unwrap())
            .unwrap();

        Page {
            shares,
            key,
            after: 0,
        }
    }

    fn ask(&mut self) -> Reply {
        let reply = self
            .shares
            .answer(&format!("/{}/video", self.key), &format!("after={}", self.after));

        if reply.status == 200 {
            self.after = u64::from_le_bytes(reply.body[..8].try_into().unwrap());
        }

        reply
    }

    fn frame(&mut self) -> Frame {
        let started = Instant::now();

        while started.elapsed() < Duration::from_secs(10) {
            let reply = self.ask();

            assert_ne!(reply.status, 410, "the share ended");

            if reply.status == 200 {
                let number = |at: usize, size: usize| {
                    reply.body[at..at + size]
                        .iter()
                        .rev()
                        .fold(0u64, |all, byte| all << 8 | *byte as u64)
                };
                let frame = Frame {
                    number: number(0, 8),
                    width: number(16, 4) as usize,
                    height: number(20, 4) as usize,
                    body: reply.body,
                };

                return frame;
            }
        }

        panic!("no frame arrived");
    }
}

// one test: the windows share a screen and would cover each other
#[test]
fn captures_windows_and_screens() {
    // red has a luma of 63, blue 32, green 173
    let red = TestWindow::open(w!("red"), 0x0000ff, 40, 40, 320, 200);
    let mut page = Page::open(red.subject(), OPTIONS);
    let frame = page.frame();

    assert_eq!((frame.width, frame.height), (320, 200));
    assert_eq!(
        (frame.luma(0, 0), frame.luma(160, 100), frame.luma(319, 199)),
        (63, 63, 63)
    );

    // what covers the window must never show up in the share
    let blue = TestWindow::open(w!("blue"), 0xff0000, 100, 100, 320, 200);

    for _ in 0..5 {
        let frame = page.frame();

        assert_eq!(
            (frame.luma(0, 0), frame.luma(300, 180)),
            (63, 63),
            "frame {}",
            frame.number
        );
    }

    // a larger window than allowed is scaled down
    let mut small = Page::open(
        blue.subject(),
        Options {
            max_width: 160,
            max_height: 160,
            ..OPTIONS
        },
    );
    let frame = small.frame();

    assert_eq!((frame.width, frame.height, frame.luma(80, 50)), (160, 100, 32));

    // the whole screen shows both, the blue one on top
    let monitor = unsafe { MonitorFromWindow(red.handle(), MONITOR_DEFAULTTOPRIMARY) };
    let mut screen = Page::open(
        Subject {
            kind: SourceKind::Screen,
            handle: monitor.0 as isize,
        },
        OPTIONS,
    );
    let frame = screen.frame();

    assert_eq!((frame.luma(50, 50), frame.luma(200, 200)), (63, 32));

    // moving and resizing goes along
    unsafe { SetWindowPos(red.handle(), None, 10, 10, 400, 300, SWP_NOZORDER) }.unwrap();
    std::thread::sleep(Duration::from_millis(300));
    page.frame();

    let frame = page.frame();

    assert_eq!((frame.width, frame.height, frame.luma(390, 290)), (400, 300, 63));

    // closing the window ends the share
    red.close();

    let started = Instant::now();

    while page.ask().status != 410 {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the share goes on without its window"
        );
    }

    // an ended share is out of reach for everyone but its owner
    screen.shares.end("someone else", &screen.key);
    screen.frame();
    screen.shares.end("page", &screen.key);
    assert_eq!(screen.ask().status, 410);
    blue.close();
}
