//! Shares a source over plain HTTP, to try the page side (`app/inject`) in any
//! browser: `serve list`, then `serve <id> [fps] [port]`.
//! For development only, the app itself answers inside the webview.

#[cfg(not(windows))]
fn main() {
    eprintln!("only on Windows");
}

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use sharkord_capture::{list_sources, Options, Share, Shares, Subject};
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::Arc;

    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let id = arguments.first().map(String::as_str).unwrap_or("list");

    if id == "list" {
        for source in list_sources() {
            println!(
                "{}\t{}\t{} byte thumbnail",
                source.subject.id(),
                source.title,
                source.thumbnail.len()
            );
        }

        return Ok(());
    }

    let number = |at: usize, default: u32| {
        arguments
            .get(at)
            .and_then(|text| text.parse().ok())
            .unwrap_or(default)
    };
    let subject = match id {
        "screen" => list_sources().first().ok_or("no screen")?.subject,
        _ => Subject::parse(id).ok_or("not a source")?,
    };
    let options = Options {
        max_width: 1920,
        max_height: 1080,
        frame_rate: number(1, 30),
        has_cursor: true,
        has_audio: true,
    };
    let shares = Arc::new(Shares::default());
    let share = Share::start(subject, options)?;
    let has_audio = share.has_audio();
    let key = shares.add("example", share)?;
    let listener = TcpListener::bind(("127.0.0.1", number(2, 8123) as u16))?;

    println!("{{\"key\":\"{key}\",\"hasAudio\":{has_audio}}}");

    for stream in listener.incoming() {
        let mut stream = stream?;
        let shares = shares.clone();

        std::thread::spawn(move || -> std::io::Result<()> {
            let mut reader = BufReader::new(stream.try_clone()?);

            loop {
                let mut request = String::new();

                if reader.read_line(&mut request)? == 0 {
                    return Ok(());
                }

                let mut header = String::new();

                while reader.read_line(&mut header)? > 2 {
                    header.clear();
                }

                let target = request.split(' ').nth(1).unwrap_or("/");
                let (path, query) = target.split_once('?').unwrap_or((target, ""));
                let reply = shares.answer(path, query);

                write!(
                    stream,
                    "HTTP/1.1 {} OK\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\n\r\n",
                    reply.status,
                    reply.body.len()
                )?;
                stream.write_all(&reply.body)?;
            }
        });
    }

    Ok(())
}
