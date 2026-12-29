//! The thread that turns a source into frames for the page.

use super::grabber::{Grab, Grabber};
use crate::frame::{renumber, Packer};
use crate::mailbox::Mailbox;
use crate::share::{Options, Subject};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

/// An unchanged picture is still sent this often: someone who starts watching
/// a still screen only sees it once the encoder gets a frame.
const REPEAT_AFTER: Duration = Duration::from_millis(250);
/// The page that asked for the share is gone when it stops asking.
const ABANDONED_AFTER: Duration = Duration::from_secs(15);
/// Failures in a row before giving up, a switch to the lock screen is over sooner.
const MAX_FAILURE_TIME: Duration = Duration::from_secs(60);

pub fn start(subject: Subject, options: Options, mailbox: Arc<Mailbox>) -> Result<(), String> {
    let (ready_sender, ready) = mpsc::channel();

    std::thread::Builder::new()
        .name("share-video".into())
        .spawn(move || {
            // every size in here is in real pixels, whatever the scaling
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };

            let grabber = Grabber::new(subject, options.has_cursor);
            let _ = ready_sender.send(grabber.as_ref().map(|_| ()).map_err(Clone::clone));

            if let Ok(grabber) = grabber {
                run(grabber, options, &mailbox);
            }

            mailbox.end();
        })
        .map_err(|error| error.to_string())?;

    ready
        .recv()
        .map_err(|_| "the capture thread stopped".to_string())?
}

fn run(mut grabber: Grabber, options: Options, mailbox: &Mailbox) {
    let interval = Duration::from_secs(1) / options.frame_rate.clamp(1, 240);
    let limits = (options.max_width, options.max_height);
    let started = Instant::now();
    let mut packer = Packer::default();
    let mut last_packet: Vec<u8> = Vec::new();
    let mut sent_at = started;
    let mut worked_at = started;
    let mut tick = started;

    loop {
        if !mailbox.wait_for_demand(ABANDONED_AFTER) {
            if !mailbox.is_ended() {
                log::info!("nobody collects the share anymore");
            }

            return;
        }

        let now = Instant::now();

        if now < tick {
            std::thread::sleep(tick - now);
        }

        // after a delay go on from here instead of catching up
        tick = (tick + interval).max(Instant::now());

        let grab = match grabber.grab() {
            Ok(grab) => {
                worked_at = Instant::now();

                grab
            }
            Err(error) => {
                if worked_at.elapsed() > MAX_FAILURE_TIME {
                    log::error!("the share ends: {error}");

                    return;
                }

                log::debug!("no picture this time: {error}");

                Grab::Same
            }
        };
        let time_us = started.elapsed().as_micros() as u64;

        match grab {
            Grab::Gone => return,
            Grab::Changed => mailbox.publish_frame(|number| {
                last_packet = packer.pack(grabber.canvas().picture(), limits, number, time_us);

                last_packet.clone()
            }),
            Grab::Same if !last_packet.is_empty() && sent_at.elapsed() >= REPEAT_AFTER => mailbox
                .publish_frame(|number| {
                    renumber(&mut last_packet, number, time_us);

                    last_packet.clone()
                }),
            Grab::Same => continue,
        }

        sent_at = Instant::now();
    }
}
