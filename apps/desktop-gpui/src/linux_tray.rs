//! Transport to the optional X11/StatusNotifier helper. Close stays ordinary
//! until the private host watcher acknowledges registration.
use crate::workspace::Workspace;
use gpui::{App, WindowHandle};
use std::{
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

pub fn install(path: &Path, window: WindowHandle<Workspace>, cx: &mut App) -> std::io::Result<()> {
    let icon = crate::brand::tray_pixels().map_err(std::io::Error::other)?;
    let mut child = Command::new(path)
        .arg(std::process::id().to_string())
        .arg(icon)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let input = child.stdin.take().expect("piped stdin");
    let output = child.stdout.take().expect("piped stdout");
    let (send, receive) = std::sync::mpsc::sync_channel::<&'static str>(4);
    let ready = Arc::new(AtomicBool::new(false));
    let reader_ready = ready.clone();
    let path = path.to_owned();
    thread::spawn(move || {
        let mut hidden = false;
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            match line.as_str() {
                "READY" => reader_ready.store(true, Ordering::Release),
                "LOST" => reader_ready.store(false, Ordering::Release),
                "HIDDEN" => hidden = true,
                "SHOWN" => hidden = false,
                _ => {}
            }
        }
        reader_ready.store(false, Ordering::Release);
        let _ = child.wait();
        if hidden {
            let _ = Command::new(path)
                .arg("--restore")
                .arg(std::process::id().to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    });
    thread::spawn(move || {
        let mut input = input;
        while let Ok(command) = receive.recv() {
            if writeln!(input, "{command}").is_err() || input.flush().is_err() {
                break;
            }
        }
    });
    window
        .update(cx, move |_, native, cx| {
            native.on_window_should_close(cx, move |window, cx| {
                if let Some(Some(app)) = window.root::<Workspace>() {
                    app.update(cx, |app, cx| {
                        app.end_voice(None);
                        app.persist_workspace(cx);
                    });
                }
                !ready.load(Ordering::Acquire) || send.try_send("HIDE").is_err()
            });
        })
        .map_err(std::io::Error::other)?;
    Ok(())
}
