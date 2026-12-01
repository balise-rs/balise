//! A network's latency between the app and PostgreSQL: a proxy that holds each answer of
//! PostgreSQL for a time before passing it on, so that each round trip is that much longer.
//! Threads and `std::thread::sleep`, precise to tens of microseconds, where Tokio's timer
//! rounds to the millisecond.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// The port the app connects to instead of PostgreSQL's.
pub const PORT: u16 = 55435;

/// Listens until the bench ends: its threads stop with the process.
pub fn start(to: u16, latency: Duration) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", PORT))
        .map_err(|e| format!("port {PORT} for the latency proxy: {e}"))?;
    thread::spawn(move || {
        for client in listener.incoming().flatten() {
            if let Ok(server) = TcpStream::connect(("127.0.0.1", to)) {
                connect(client, server, latency);
            }
        }
    });
    Ok(())
}

fn connect(client: TcpStream, server: TcpStream, latency: Duration) {
    let _ = client.set_nodelay(true);
    let _ = server.set_nodelay(true);
    let (Ok(mut to_server), Ok(mut from_client)) = (server.try_clone(), client.try_clone()) else {
        return;
    };
    // What the app sends goes at once.
    thread::spawn(move || {
        let _ = std::io::copy(&mut from_client, &mut to_server);
        let _ = to_server.shutdown(Shutdown::Write);
    });
    // What PostgreSQL answers waits: read as it comes, written once its time has come.
    let (held, due) = mpsc::channel::<(Instant, Vec<u8>)>();
    let mut from_server = server;
    thread::spawn(move || {
        let mut buffer = vec![0; 64 * 1024];
        while let Ok(read) = from_server.read(&mut buffer) {
            if read == 0
                || held
                    .send((Instant::now() + latency, buffer[..read].to_vec()))
                    .is_err()
            {
                break;
            }
        }
    });
    let mut to_client = client;
    thread::spawn(move || {
        for (when, bytes) in due {
            let wait = when.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                thread::sleep(wait);
            }
            if to_client.write_all(&bytes).is_err() {
                break;
            }
        }
        let _ = to_client.shutdown(Shutdown::Write);
    });
}
