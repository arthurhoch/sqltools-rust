use super::*;
use std::{
    io::{self, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

const ONE_WAY: Duration = Duration::from_millis(60);

#[derive(Default)]
struct Route {
    online: AtomicBool,
    discard_replies: AtomicBool,
    one_way: Duration,
    sockets: Mutex<Option<[TcpStream; 2]>>,
}

struct Relay {
    port: u16,
    route: Arc<Route>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<io::Result<()>>>,
}

impl Relay {
    fn start(oracle_port: u16) -> io::Result<Self> {
        Self::with_latency(oracle_port, ONE_WAY)
    }

    /// Delays each direction by `one_way`, so a round trip takes twice as long.
    fn with_latency(oracle_port: u16, one_way: Duration) -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let route = Arc::new(Route {
            one_way,
            ..Route::default()
        });
        route.online.store(true, Ordering::Release);
        let stop = Arc::new(AtomicBool::new(false));
        let runner = {
            let route = route.clone();
            let stop = stop.clone();
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let client = stream?;
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    if !route.online.load(Ordering::Acquire) {
                        continue;
                    }
                    let server = TcpStream::connect(("127.0.0.1", oracle_port))?;
                    client.set_nodelay(true)?;
                    server.set_nodelay(true)?;
                    *route.sockets.lock().unwrap() =
                        Some([client.try_clone()?, server.try_clone()?]);
                    thread::scope(|scope| {
                        scope.spawn(|| forward(&client, &server, None, route.one_way));
                        forward(
                            &server,
                            &client,
                            Some(&route.discard_replies),
                            route.one_way,
                        );
                    });
                    route.sockets.lock().unwrap().take();
                    route.discard_replies.store(false, Ordering::Release);
                }
                Ok(())
            })
        };
        Ok(Self {
            port,
            route,
            stop,
            thread: Some(runner),
        })
    }

    fn disconnect(&self) {
        self.route.online.store(false, Ordering::Release);
        if let Some(pair) = &*self.route.sockets.lock().unwrap() {
            for socket in pair {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
    }

    fn restore(&self) -> Instant {
        self.route.discard_replies.store(false, Ordering::Release);
        self.route.online.store(true, Ordering::Release);
        Instant::now()
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.disconnect();
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// Timestamp each arriving chunk so adjacent packets overlap in flight.
fn forward(
    mut from: &TcpStream,
    mut to: &TcpStream,
    discard: Option<&AtomicBool>,
    one_way: Duration,
) {
    let (tx, rx) = mpsc::sync_channel::<(Instant, Vec<u8>)>(16);
    thread::scope(|scope| {
        scope.spawn(move || {
            let mut buf = [0; 32 * 1024];
            while let Ok(count) = from.read(&mut buf) {
                if count == 0
                    || tx
                        .send((Instant::now() + one_way, buf[..count].to_vec()))
                        .is_err()
                {
                    break;
                }
            }
        });
        for (deadline, bytes) in rx {
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
            if discard.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                continue;
            }
            if to.write_all(&bytes).is_err() {
                break;
            }
        }
        let _ = to.shutdown(Shutdown::Write);
    });
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn worksheet_restores_a_silent_idle_connection_before_sending_sql() -> Result<(), Box<dyn Error>> {
    let mut credentials = fixture_credentials()?;
    let relay = Relay::start(credentials.profile.port)?;
    credentials.profile.port = relay.port;
    let worker = Worker::start(|| {})?;
    invoke(
        &worker,
        Task::Connect {
            credentials,
            timeout: 15,
            connect_timeout: 5,
            dbms_output: false,
        },
    )?;
    run(&worker, "SET AUTOCOMMIT ON", 1)?;
    let query = "SELECT SYS_CONTEXT('USERENV', 'SESSIONID') FROM SYS.DUAL";
    let before = run(&worker, query, 1)?;
    let generation = status(&before)?.generation;
    thread::sleep(Duration::from_secs(6));
    let slow_call = run(&worker, "BEGIN SYS.DBMS_SESSION.SLEEP(1); END;\n/", 1)?;
    assert_eq!(status(&slow_call)?.generation, generation);
    relay.route.discard_replies.store(true, Ordering::Release);
    thread::sleep(Duration::from_secs(6));

    let started = Instant::now();
    assert!(worker.submit(worksheet(query, 1, 1), 1));
    let (_, offline) = worker.events.recv_timeout(Duration::from_millis(1600))?;
    assert!(matches!(offline, Event::Status(info) if info.connection.is_none()));
    assert!(matches!(
        worker.events.recv_timeout(Duration::from_secs(1))?.1,
        Event::RestoringConnection
    ));
    let events = collect(&worker)?;
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(8));
    eprintln!("Idle Oracle recovery and query took {elapsed:?}");
    let [Event::Output(_), Event::Status(online), results @ ..] = events.as_slice() else {
        return Err("The worker did not report a restored connection before executing".into());
    };
    assert!(online.connection.is_some() && online.generation != generation && online.autocommit);
    assert_eq!(
        results
            .iter()
            .filter(|event| matches!(event, Event::QueryResult { .. }))
            .count(),
        1
    );
    assert!(grid(&before)?.rows[0][0] != grid(&events)?.rows[0][0]);

    run(&worker, "ALTER SESSION SET CURRENT_SCHEMA = SYS", 1)?;
    relay.route.discard_replies.store(true, Ordering::Release);
    thread::sleep(Duration::from_secs(6));
    let error = run(&worker, query, 1)
        .err()
        .ok_or("The worksheet ran in a different schema")?;
    assert!(error.to_string().contains("different current schema"));
    assert!(
        status(&invoke(&worker, Task::SetSubstitution(false))?)?
            .connection
            .is_none()
    );
    Ok(())
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn a_raised_idle_check_timeout_keeps_a_slow_but_healthy_session() -> Result<(), Box<dyn Error>> {
    // Each direction waits 450 ms, so one round trip outlasts the default check.
    let mut credentials = fixture_credentials()?;
    let relay = Relay::with_latency(credentials.profile.port, Duration::from_millis(450))?;
    credentials.profile.port = relay.port;
    let worker = Worker::start(|| {})?;
    let connected = invoke(
        &worker,
        Task::Connect {
            credentials,
            timeout: 60,
            connect_timeout: 60,
            dbms_output: false,
        },
    )?;
    let session = |events: &[Event]| -> Result<u64, Box<dyn Error>> {
        events
            .iter()
            .rev()
            .find_map(|event| match event {
                Event::Status(info) => Some(info.generation),
                _ => None,
            })
            .ok_or_else(|| "No session status was emitted".into())
    };
    let query = "SELECT SYS_CONTEXT('USERENV', 'SESSIONID') FROM SYS.DUAL";
    let run_after_idle = |idle_probe_timeout_ms: u64| -> Result<Vec<Event>, Box<dyn Error>> {
        thread::sleep(Duration::from_secs(6));
        let events = invoke(&worker, worksheet_with_probe(query, idle_probe_timeout_ms))?;
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, Event::QueryResult { .. }))
                .count(),
            1
        );
        Ok(events)
    };

    let generation = session(&connected)?;
    let replaced = run_after_idle(750)?;
    assert!(
        replaced
            .iter()
            .any(|event| matches!(event, Event::RestoringConnection))
    );
    assert_ne!(session(&replaced)?, generation);

    let kept = run_after_idle(3_000)?;
    assert!(
        !kept
            .iter()
            .any(|event| matches!(event, Event::RestoringConnection))
    );
    assert_eq!(session(&kept)?, session(&replaced)?);
    Ok(())
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn disconnect_finishes_when_the_relay_withholds_oracle_replies() -> Result<(), Box<dyn Error>> {
    let mut credentials = fixture_credentials()?;
    let direct_port = credentials.profile.port;
    let relay = Relay::start(direct_port)?;
    credentials.profile.port = relay.port;
    let worker = Worker::start(|| {})?;
    let connect = |credentials| Task::Connect {
        credentials,
        timeout: 1,
        connect_timeout: 8,
        dbms_output: false,
    };
    assert!(
        status(&invoke(&worker, connect(credentials.clone()))?)?
            .connection
            .is_some()
    );

    relay.route.discard_replies.store(true, Ordering::Release);
    assert!(worker.submit(Task::Disconnect, 1));
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut disconnected = false;
    loop {
        let (_, event) = worker
            .events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))?;
        match event {
            Event::Status(info) => disconnected = info.connection.is_none(),
            Event::Finished => break,
            _ => {}
        }
    }
    assert!(disconnected);
    credentials.profile.port = direct_port;
    assert!(
        status(&invoke(&worker, connect(credentials))?)?
            .connection
            .is_some()
    );
    Ok(())
}

#[test]
#[ignore = "requires a disposable Oracle Free database"]
fn vpn_recovery_and_progressive_page_at_120_ms() -> Result<(), Box<dyn Error>> {
    let observer = connected_worker()?;
    let mut credentials = fixture_credentials()?;
    let relay = Relay::start(credentials.profile.port)?;
    credentials.profile.port = relay.port;
    credentials.profile.autocommit = true;
    let client = Worker::start(|| {})?;
    invoke(
        &client,
        Task::Connect {
            credentials,
            timeout: 15,
            connect_timeout: 8,
            dbms_output: false,
        },
    )?;
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let table = format!("ST_VPN_{}", &suffix[..12]);
    let fixtures = [(
        format!(
            "CREATE TABLE {table} AS SELECT LEVEL id, RPAD('x', 30, 'x') name, DATE '2026-01-01' created_on, 0 amount, 'A' status, TIMESTAMP '2026-01-01 00:00:00' updated_at FROM dual CONNECT BY LEVEL <= 1001"
        ),
        format!("DROP TABLE {table} PURGE"),
    )];
    with_fixtures(&observer, &fixtures, || {
        let write = format!("UPDATE {table} SET amount = amount + 1 WHERE id = 1");
        let count = format!("SELECT amount FROM {table} WHERE id = 1");
        let page = format!(
            "SELECT id, name, created_on, amount, status, updated_at FROM {table} ORDER BY id"
        );
        for sample in 1..=5 {
            run(&client, &write, 1)?;
            relay.route.discard_replies.store(true, Ordering::Release);
            assert!(client.submit(worksheet(&write, 1, 1), 1));
            // Prove the write committed before cutting the connection that lost its reply.
            let expected = (2 * sample).to_string();
            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                if grid(&run(&observer, &count, 1)?)?.rows[0][0].text() == expected {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err("The observer did not see the submitted write".into());
                }
                thread::sleep(Duration::from_millis(20));
            }
            relay.disconnect();
            let error = collect(&client)
                .err()
                .ok_or("Missing interrupted-write error")?;
            assert!(error.to_string().contains("previous write"));
            assert!(status(&invoke(&client, Task::SetSubstitution(false))?)?.unconfirmed_write);
            let start = relay.restore();
            assert!(run(&client, &count, 1).is_err());
            let reconnected = invoke(&client, Task::Reconnect)?;
            assert!(reconnected.iter().any(|e| matches!(e, Event::Output(text) if text.contains("previous write is unconfirmed"))));
            let login = start.elapsed();
            assert!(grid(&run(&client, &count, 1)?)?.rows[0][0].text() == expected);
            let usable = start.elapsed();
            let query_start = Instant::now();
            assert!(client.submit(
                Task::Run {
                    source: page.clone(),
                    start_line: 1,
                    rows: 1000,
                    statistics: false,
                    halt_on_error: true,
                    progressive: true,
                    idle_probe_timeout_ms: 750
                },
                1
            ));
            let mut first = None;
            let mut full = None;
            let mut rows = 0;
            loop {
                let (_, event) = client.events.recv_timeout(Duration::from_secs(15))?;
                match event {
                    Event::QueryResult { grid, filling, .. } => {
                        first = Some(query_start.elapsed());
                        assert!(filling && grid.rows.len() == 64 && grid.columns.len() == 6);
                        rows = grid.rows.len();
                    }
                    Event::QueryPage { grid, .. } => {
                        full = Some(query_start.elapsed());
                        rows += grid.rows.len();
                        assert!(grid.rows.last().is_some_and(|row| row[0].text() == "1000"));
                    }
                    Event::Error { .. } => return Err("Page query failed".into()),
                    Event::Finished => break,
                    _ => {}
                }
            }
            assert_eq!(rows, 1000);
            eprintln!(
                "VPN sample {sample} (ms): login={} usable={} first={} page={}",
                login.as_millis(),
                usable.as_millis(),
                first.ok_or("missing first batch")?.as_millis(),
                full.ok_or("missing page")?.as_millis()
            );
        }
        Ok(())
    })
}
