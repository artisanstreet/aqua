use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use aqua_transport::inspector::{MAX_CONNECTIONS, MAX_LINE_BYTES};
use aqua_transport::{FrameRecord, Inspector, InspectorError, InspectorServer};

fn loopback() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

fn connect(server: &InspectorServer) -> (TcpStream, BufReader<TcpStream>) {
    let stream = TcpStream::connect(server.local_addr()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let reader = BufReader::new(stream.try_clone().unwrap());
    (stream, reader)
}

fn ask(stream: &mut TcpStream, reader: &mut BufReader<TcpStream>, command: &str) -> String {
    writeln!(stream, "{command}").unwrap();
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    line
}

fn record(frame: u64) -> FrameRecord {
    FrameRecord {
        frame,
        extent: (1280, 720),
        passes: 3,
        instances: 40,
        gpu_micros: Some(210),
        ..FrameRecord::default()
    }
}

#[test]
fn stats_and_tree_answer_with_one_json_line_each() {
    let inspector = Inspector::new();
    inspector.update(|s| {
        s.frames_presented = 7;
        s.tracks = 2;
        s.last = Some(record(7));
        s.last_error = Some("a \"quoted\"\nerror".into());
        s.tree_json = Some("{\"role\":\"window\"}".into());
    });
    let server = InspectorServer::bind(inspector, loopback()).unwrap();
    let (mut stream, mut reader) = connect(&server);

    let stats = ask(&mut stream, &mut reader, "stats");
    assert!(stats.contains("\"frames_presented\":7"), "{stats}");
    assert!(stats.contains("\"gpu_micros\":210"), "{stats}");
    assert!(stats.contains("\"width\":1280"), "{stats}");
    assert!(stats.contains("a \\\"quoted\\\"\\nerror"), "{stats}");
    assert!(stats.ends_with("}\n"));

    let tree = ask(&mut stream, &mut reader, "tree");
    assert_eq!(tree, "{\"tree\":{\"role\":\"window\"}}\n");

    let unknown = ask(&mut stream, &mut reader, "dance");
    assert!(unknown.contains("unknown command"));
}

#[test]
fn watch_streams_a_line_per_published_change() {
    let inspector = Inspector::new();
    let server = InspectorServer::bind(inspector.clone(), loopback()).unwrap();
    let (mut stream, mut reader) = connect(&server);
    writeln!(stream, "watch").unwrap();
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert!(line.contains("\"frames_presented\":0"), "{line}");

    for frame in 1..=3u64 {
        inspector.update(|s| {
            s.frames_presented = frame;
            s.last = Some(record(frame));
        });
        std::thread::sleep(Duration::from_millis(60));
    }
    let mut seen = Vec::new();
    while seen.len() < 3 {
        line.clear();
        reader.read_line(&mut line).unwrap();
        seen.push(line.clone());
    }
    assert!(seen.last().unwrap().contains("\"frames_presented\":3"));
    assert!(seen.windows(2).all(|pair| pair[0] != pair[1]));
}

#[test]
fn only_loopback_addresses_are_accepted() {
    let any: SocketAddr = "0.0.0.0:0".parse().unwrap();
    match InspectorServer::bind(Inspector::new(), any) {
        Err(InspectorError::NotLoopback(addr)) => assert_eq!(addr, any),
        Err(other) => panic!("unexpected error: {other}"),
        Ok(_) => panic!("a public address must be refused"),
    }
}

#[test]
fn dropping_the_server_closes_open_connections() {
    let server = InspectorServer::bind(Inspector::new(), loopback()).unwrap();
    let (mut stream, mut reader) = connect(&server);
    assert!(ask(&mut stream, &mut reader, "stats").contains("frames_presented"));
    drop(server);
    let mut line = String::new();
    assert_eq!(reader.read_line(&mut line).unwrap(), 0);
}

#[test]
fn oversized_line_is_rejected_and_closes_connection() {
    let server = InspectorServer::bind(Inspector::new(), loopback()).unwrap();

    // A line of exact length MAX_LINE_BYTES (including trailing '\n') is accepted.
    let (mut ok_stream, mut ok_reader) = connect(&server);
    let exact = format!("{}stats\n", " ".repeat(MAX_LINE_BYTES - "stats\n".len()));
    assert_eq!(exact.len(), MAX_LINE_BYTES);
    ok_stream.write_all(exact.as_bytes()).unwrap();
    let mut response = String::new();
    ok_reader.read_line(&mut response).unwrap();
    assert!(response.contains("\"frames_presented\":0"), "{response}");

    // A line exceeding MAX_LINE_BYTES is rejected with an error and closes the socket.
    let (mut stream, mut reader) = connect(&server);
    let mut oversized = vec![b'a'; MAX_LINE_BYTES];
    oversized.push(b'\n');
    stream.write_all(&oversized).unwrap();

    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line, "{\"error\":\"line too long\"}\n");

    line.clear();
    assert_eq!(reader.read_line(&mut line).unwrap(), 0);
}

#[test]
fn slow_partial_reads_still_enforce_line_limit() {
    let server = InspectorServer::bind(Inspector::new(), loopback()).unwrap();
    let (mut stream, mut reader) = connect(&server);

    // Send chunks separated by > 25 ms (exceeding the server's read timeout)
    // so the server hits WouldBlock/TimedOut between chunks.
    let chunk = vec![b'a'; 400];
    for _ in 0..3 {
        if stream.write_all(&chunk).is_err() {
            break;
        }
        std::thread::sleep(Duration::from_millis(40));
    }

    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line, "{\"error\":\"line too long\"}\n");

    line.clear();
    assert_eq!(reader.read_line(&mut line).unwrap(), 0);
}

#[test]
fn invalid_utf8_line_returns_error_and_closes_connection() {
    let server = InspectorServer::bind(Inspector::new(), loopback()).unwrap();
    let (mut stream, mut reader) = connect(&server);

    stream.write_all(b"\xff\xfe\n").unwrap();
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    assert_eq!(line, "{\"error\":\"invalid utf-8\"}\n");

    line.clear();
    assert_eq!(reader.read_line(&mut line).unwrap(), 0);

    // Server continues serving valid requests on new connections.
    let (mut ok_stream, mut ok_reader) = connect(&server);
    assert!(ask(&mut ok_stream, &mut ok_reader, "stats").contains("\"frames_presented\":0"));
}

#[test]
fn excess_concurrent_connections_are_rejected_and_slot_reclaimed() {
    let server = InspectorServer::bind(Inspector::new(), loopback()).unwrap();

    // Fill all MAX_CONNECTIONS slots and confirm each is active.
    let mut active = Vec::with_capacity(MAX_CONNECTIONS);
    for _ in 0..MAX_CONNECTIONS {
        let (mut stream, mut reader) = connect(&server);
        assert!(ask(&mut stream, &mut reader, "stats").contains("\"frames_presented\":0"));
        active.push((stream, reader));
    }

    // Additional connections beyond MAX_CONNECTIONS must be closed immediately.
    let (mut extra_stream, mut extra_reader) = connect(&server);
    let _ = extra_stream.write_all(b"stats\n");
    let mut line = String::new();
    match extra_reader.read_line(&mut line) {
        Ok(0) => {}
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe
            ) => {}
        other => panic!("expected excess connection to be closed, got {other:?} ({line:?})"),
    }

    // Release active connections and verify slots are reclaimed.
    drop(active);

    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let (mut stream, mut reader) = connect(&server);
        if stream.write_all(b"stats\n").is_ok() {
            let mut reply = String::new();
            if matches!(reader.read_line(&mut reply), Ok(n) if n > 0) {
                assert!(reply.contains("\"frames_presented\":0"), "{reply}");
                break;
            }
        }
        assert!(
            Instant::now() < deadline,
            "server did not reclaim connection slots after clients disconnected"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn stress_oversized_8mib_line_and_128_idle_connections() {
    let server = InspectorServer::bind(Inspector::new(), loopback()).unwrap();

    // 1. Send an 8 MiB line of 'a' bytes + '\n' and verify it is rejected/closed
    //    rather than buffered and answered with {"error":"unknown command"}.
    let (mut big_stream, mut big_reader) = connect(&server);
    big_stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let chunk = vec![b'a'; 64 * 1024];
    let mut write_aborted = false;
    for _ in 0..(8 * 1024 * 1024 / chunk.len()) {
        if big_stream.write_all(&chunk).is_err() {
            write_aborted = true;
            break;
        }
    }
    if !write_aborted {
        let _ = big_stream.write_all(b"\n");
    }
    let mut reply = String::new();
    match big_reader.read_line(&mut reply) {
        Ok(0) => {}
        Ok(_) => {
            assert_eq!(reply, "{\"error\":\"line too long\"}\n");
            reply.clear();
            assert_eq!(big_reader.read_line(&mut reply).unwrap_or(0), 0);
        }
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::BrokenPipe
            ) => {}
        Err(error) => panic!("unexpected read error after 8 MiB line: {error}"),
    }
    drop((big_stream, big_reader));

    // 2. Open 128 concurrent idle TcpStream connections and confirm the server
    //    caps active connections and OS threads well below 128.
    let mut idle = Vec::with_capacity(128);
    for _ in 0..128 {
        if let Ok(stream) = TcpStream::connect(server.local_addr()) {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(20)));
            idle.push(stream);
        }
    }
    assert_eq!(idle.len(), 128);

    // Give accept_loop time to process the listen backlog.
    std::thread::sleep(Duration::from_millis(100));

    #[cfg(target_os = "linux")]
    {
        let thread_count = std::fs::read_dir("/proc/self/task").unwrap().count();
        assert!(
            thread_count < 64,
            "expected OS thread count well below 128, got {thread_count}"
        );
    }

    let mut still_open = 0usize;
    let mut byte = [0u8; 1];
    for stream in &mut idle {
        match stream.read(&mut byte) {
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                still_open += 1;
            }
            Ok(0) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::ConnectionReset
                        | ErrorKind::ConnectionAborted
                        | ErrorKind::BrokenPipe
                ) => {}
            other => panic!("unexpected idle read result: {other:?}"),
        }
    }
    assert!(
        still_open <= MAX_CONNECTIONS,
        "expected at most {MAX_CONNECTIONS} open connections, got {still_open}"
    );

    // 3. Close all idle connections and verify valid stats requests succeed.
    drop(idle);

    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let (mut stream, mut reader) = connect(&server);
        if stream.write_all(b"stats\n").is_ok() {
            let mut line = String::new();
            if matches!(reader.read_line(&mut line), Ok(n) if n > 0) {
                assert!(line.contains("\"frames_presented\":0"), "{line}");
                break;
            }
        }
        assert!(
            Instant::now() < deadline,
            "server did not recover after 128 idle connections closed"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}
