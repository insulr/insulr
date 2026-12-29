#![no_main]

//! What the insulrd of another machine sends over an attached connection,
//! read as `insulr terminal attach` reads it: a line of JSON that replies
//! to the attach, then frames of output, the program's exit status and who
//! has the size. The same bytes are read as the frames a client sends
//! insulrd, and as what crosses a connection's `remote_sh` command once the
//! relay there runs (`remote::Frame`), and the lines a far machine prints
//! for a link, an application pane or its usage.

use std::io::{BufRead, BufReader, Cursor, Read};

use insulr_core::api::Reply;
use insulr_core::hosts::Ready;
use insulr_core::remote;
use insulr_core::report::{self, Reading};
use insulr_core::terminals::{self, Size};
use libfuzzer_sys::fuzz_target;

/// The frames after the reply, as `attach` takes them, each written again
/// as it came.
fn frames(stream: &mut impl BufRead) {
    loop {
        match terminals::read_frame(stream) {
            Ok(Some((kind, payload))) => {
                assert!(payload.len() <= terminals::MAX_FRAME);
                let written = terminals::frame(kind, &payload);
                let header: [u8; 5] = written[..5].try_into().unwrap();
                assert_eq!(terminals::frame_length(&header).ok(), Some(payload.len()));
                match kind {
                    terminals::EXIT => {
                        if let Some(status) = terminals::status_in(&payload) {
                            assert_eq!(terminals::exit_frame(status), written);
                            let _ = terminals::shell_status(status);
                        }
                        // A client's resize has the same number, as insulrd
                        // reads it.
                        if let Some(size) = Size::from_bytes(&payload) {
                            assert_eq!(terminals::resize_frame(size), written);
                        }
                    }
                    terminals::SIZED => {
                        if let Some(sizing) = terminals::sizing_in(&payload) {
                            let again = terminals::sized_frame(&sizing);
                            assert_eq!(terminals::sizing_in(&again[5..]), Some(sizing));
                        }
                    }
                    _ => {}
                }
            }
            Ok(None) | Err(_) => return,
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let mut stream = BufReader::new(Cursor::new(data));
    let mut line = String::new();
    if stream.read_line(&mut line).is_ok() {
        let _ = serde_json::from_str::<Reply>(&line);
        frames(&mut stream);
    }
    frames(&mut Cursor::new(data));

    let mut relay = Cursor::new(data);
    while let Some(frame) = remote::Frame::read(&mut relay) {
        assert!(frame.data.len() <= 4 * remote::MOST);
        let start = relay.position() as usize - 9 - frame.data.len();
        let written = remote::Frame::encode(frame.kind, frame.channel, &frame.data);
        assert_eq!(&data[start..relay.position() as usize], &written[..]);
    }
    let mut rest = Vec::new();
    let _ = relay.read_to_end(&mut rest);

    let text = String::from_utf8_lossy(data);
    for app in remote::apps(&text) {
        assert!(!app.name.is_empty() && !app.command.is_empty());
    }
    let _ = remote::installed(&text);
    for line in text.lines() {
        let _ = remote::Refused::parse(line).map(|refused| refused.text("there"));
        let _ = serde_json::from_str::<Ready>(line.trim());
        if let Some(reading) = line.strip_prefix(report::LINE).and_then(Reading::parse) {
            assert!(!reading.host.is_empty() && reading.host.chars().count() <= 64, "{reading:?}");
            assert!(!reading.host.contains(char::is_control), "{reading:?}");
            assert!(reading.cpu.is_finite() && reading.cpu >= 0.0 && reading.load.is_finite() && reading.load >= 0.0);
        }
    }
});
