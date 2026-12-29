//! Controller integration tests: handshake, event intake, and disconnect behavior.

use std::io::{BufRead as _, BufReader, ErrorKind, Read as _, Write as _};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use karva_diagnostic::{TestCaseOutcome, TestCaseResult};
use karva_python_semantic::{ModulePath, QualifiedFunctionName, QualifiedTestName, TestCacheKey};
use rstest::rstest;

use crate::protocol::{WireMessage, WorkerEvent, WorkerSelection};
use crate::selectors::{FunctionSelector, TestSelectors};
use crate::transport::ControllerStream;
use crate::worker::WorkerClient;

use super::{ControllerServer, WorkerConnectionClose, is_clean_disconnect};

// Receipt: two seconds is 200 background flush intervals and remains a
// practical deadlock tripwire on loaded CI runners.
const BUFFERED_EVENT_TIMEOUT: Duration = Duration::from_secs(2);

fn selectors<T: Into<Arc<str>>>(functions: Vec<T>) -> TestSelectors {
    let mut selectors = TestSelectors::default();
    for function in functions {
        let position = selectors.add_function(FunctionSelector {
            selector: function.into(),
            counted_cases: None,
        });
        selectors.push(position, None);
    }
    selectors
}

fn selection(test_paths: Vec<String>) -> WorkerSelection {
    WorkerSelection {
        configuration: Arc::default(),
        coverage_data_file: None,
        resume_attempts: Vec::new(),
        tests: selectors(test_paths),
        resume_skip: Vec::new(),
        releasable: false,
    }
}

fn accept_connections(server: &mut ControllerServer, count: usize) {
    while server.reader_count() < count {
        server.accept_pending().expect("accept worker");
        thread::yield_now();
    }
}

#[test]
fn retains_attributed_worker_checkpoint_after_disconnect() {
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    server
        .register_worker_selection(7, selection(vec!["mod::test".to_string()]))
        .expect("register worker selection");
    let address = server.endpoint();
    let worker = thread::spawn(move || {
        let (client, selection, _) =
            WorkerClient::connect(&address, "run-id", 7).expect("connect worker");
        assert_eq!(selection.tests, selectors(vec!["mod::test"]));
        let test_name = QualifiedTestName::new(QualifiedFunctionName::new(
            "test".to_string(),
            ModulePath::new_with_name("mod.py", "mod".to_string()),
        ));
        client.checkpoint(&test_name).expect("send checkpoint");
        client
    });

    accept_connections(&mut server, 1);
    let client = worker.join().expect("join worker");
    drop(client);
    server.finish().expect("finish readers");
    let checkpoint = server
        .take_worker_checkpoint(7)
        .expect("read checkpoint")
        .expect("active checkpoint");

    assert_eq!(checkpoint.name, "mod::test");
    assert_eq!(
        checkpoint.cache_key,
        TestCacheKey::function_name("mod::test")
    );
    assert_eq!(server.reader_count(), 0);
}

#[test]
fn compressed_cases_preserve_results_and_refined_crash_identity() {
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    server
        .register_worker_selection(7, selection(Vec::new()))
        .expect("register worker");
    let address = server.endpoint();
    let worker = thread::spawn(move || {
        let (client, _, _) = WorkerClient::connect(&address, "run-id", 7).expect("connect worker");
        let function = QualifiedFunctionName::new(
            "test_example".to_string(),
            ModulePath::new_with_name("test.py", "tests.tést".to_string()),
        );
        let first = QualifiedTestName::with_parameters(function.clone(), "value='é'".to_string())
            .with_case_index(Some(0));
        client.checkpoint(&first).expect("checkpoint first case");
        let result = TestCaseResult::new(
            &first,
            TestCaseOutcome::Passed,
            Duration::from_micros(17),
            None,
        );
        client
            .send_test_finished(&first.cache_key(), &result)
            .expect("complete first case");
        let second = QualifiedTestName::new(function).with_case_index(Some(1));
        client.checkpoint(&second).expect("checkpoint second case");
        client
            .checkpoint(&second.with_resolved_parameters("value='λ'".to_string()))
            .expect("refine second case");
        result
    });
    accept_connections(&mut server, 1);
    let expected = worker.join().expect("join worker");
    server.finish().expect("finish readers");
    let event = server
        .try_recv()
        .expect("read completion")
        .expect("completed event");
    assert!(
        matches!(*event.event, WorkerEvent::TestFinished { cache_key, result }
        if cache_key == TestCacheKey::function_name("tests.tést::test_example[0]") && *result == expected)
    );
    let checkpoint = server
        .take_worker_checkpoint(7)
        .expect("read checkpoint")
        .expect("active case");
    assert_eq!(
        checkpoint.cache_key,
        TestCacheKey::function_name("tests.tést::test_example[1]")
    );
    assert_eq!(checkpoint.name, "tests.tést::test_example(value='λ')");
}

#[test]
fn closing_worker_connection_publishes_its_active_checkpoint() {
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    server
        .register_worker_selection(7, selection(vec!["mod::test".to_string()]))
        .expect("register worker selection");
    let address = server.endpoint();
    let worker = thread::spawn(move || {
        let (client, _, _) = WorkerClient::connect(&address, "run-id", 7).expect("connect worker");
        let test_name = QualifiedTestName::new(QualifiedFunctionName::new(
            "test".to_string(),
            ModulePath::new_with_name("mod.py", "mod".to_string()),
        ));
        client.checkpoint(&test_name).expect("send checkpoint");
        client
    });

    accept_connections(&mut server, 1);
    let retained_connection = worker.join().expect("join worker");
    while server.worker_event_count(7) == 0 {
        server.try_recv().expect("receive handshake");
        thread::yield_now();
    }

    let close = server
        .close_worker_connection(7)
        .expect("close worker connection");
    let checkpoint = server
        .take_worker_checkpoint(7)
        .expect("read checkpoint")
        .expect("active checkpoint");

    assert_eq!(close, WorkerConnectionClose::Forced);
    assert_eq!(checkpoint.name, "mod::test");
    assert_eq!(server.reader_count(), 0);
    drop(retained_connection);
}

#[test]
fn closing_worker_connection_interrupts_a_blocked_selection_write() {
    // Receipt: one million selectors is the existing selection stress case and
    // exceeds local socket buffers by orders of magnitude.
    let path: Arc<str> = "mod::test".into();
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    server
        .register_worker_selection(
            7,
            WorkerSelection {
                configuration: Arc::default(),
                coverage_data_file: None,
                resume_attempts: Vec::new(),
                tests: selectors(vec![path; 1_000_000]),
                resume_skip: Vec::new(),
                releasable: false,
            },
        )
        .expect("register worker selection");
    let mut worker = ControllerStream::connect(&server.endpoint()).expect("connect worker");
    serde_json::to_writer(
        &mut worker,
        &WireMessage::Hello {
            run_id: "run-id".to_string(),
            worker_id: 7,
        },
    )
    .expect("write handshake");
    worker.write_all(b"\n").expect("frame handshake");
    worker.flush().expect("flush handshake");
    accept_connections(&mut server, 1);
    let deadline = Instant::now() + BUFFERED_EVENT_TIMEOUT;
    while !server.worker_started(7).expect("read worker state") {
        assert!(
            Instant::now() < deadline,
            "worker did not begin its selection handshake"
        );
        thread::yield_now();
    }

    let (close_result, wait_for_close) = mpsc::channel();
    let closer = thread::spawn(move || {
        close_result
            .send(server.close_worker_connection(7))
            .expect("report connection close");
    });
    let result = match wait_for_close.recv_timeout(BUFFERED_EVENT_TIMEOUT) {
        Ok(result) => result,
        Err(error) => {
            let shutdown = worker.shutdown();
            closer.join().expect("join connection close");
            panic!(
                "controller did not interrupt a blocked selection write: {error} (client shutdown: {shutdown:?})"
            );
        }
    };

    assert_eq!(
        result.expect("close worker connection"),
        WorkerConnectionClose::Forced
    );
    closer.join().expect("join connection close");
}

#[test]
fn closing_finished_reader_does_not_mark_queued_disconnect_as_forced() {
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    server
        .register_worker_selection(7, selection(vec!["mod::test".to_string()]))
        .expect("register worker selection");
    let address = server.endpoint();
    let worker = thread::spawn(move || {
        let (client, _, _) = WorkerClient::connect(&address, "run-id", 7).expect("connect worker");
        let test_name = QualifiedTestName::new(QualifiedFunctionName::new(
            "test".to_string(),
            ModulePath::new_with_name("mod.py", "mod".to_string()),
        ));
        client.checkpoint(&test_name).expect("send checkpoint");
    });

    accept_connections(&mut server, 1);
    worker.join().expect("join worker");
    let deadline = Instant::now() + BUFFERED_EVENT_TIMEOUT;
    while !server.worker_reader_finished(7) {
        assert!(
            Instant::now() < deadline,
            "worker reader did not finish after peer disconnect"
        );
        thread::yield_now();
    }
    assert!(!server.worker_disconnected(7));

    let close = server
        .close_worker_connection(7)
        .expect("close worker connection");
    let checkpoint = server
        .take_worker_checkpoint(7)
        .expect("read checkpoint")
        .expect("active checkpoint");

    assert_eq!(close, WorkerConnectionClose::Complete);
    assert_eq!(checkpoint.name, "mod::test");
    assert_eq!(server.reader_count(), 0);
}

#[test]
fn controller_finish_closes_unauthenticated_reader() {
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    let retained_connection =
        ControllerStream::connect(&server.endpoint()).expect("connect unauthenticated client");
    accept_connections(&mut server, 1);

    let (finish_result, wait_for_finish) = mpsc::channel();
    let finisher = thread::spawn(move || {
        finish_result
            .send(server.finish())
            .expect("report controller finish");
    });
    let result = match wait_for_finish.recv_timeout(BUFFERED_EVENT_TIMEOUT) {
        Ok(result) => result,
        Err(error) => {
            let shutdown = retained_connection.shutdown();
            finisher.join().expect("join controller finish");
            panic!(
                "controller finish did not stop its unauthenticated reader: {error} (client shutdown: {shutdown:?})"
            );
        }
    };
    result.expect("finish readers");
    finisher.join().expect("join controller finish");
    drop(retained_connection);
}

#[test]
fn dropping_controller_closes_accepted_readers() {
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    let mut retained_connection =
        ControllerStream::connect(&server.endpoint()).expect("connect unauthenticated client");
    accept_connections(&mut server, 1);

    let (drop_finished, wait_for_drop) = mpsc::channel();
    let dropper = thread::spawn(move || {
        drop(server);
        drop_finished.send(()).expect("report controller drop");
    });
    if let Err(error) = wait_for_drop.recv_timeout(BUFFERED_EVENT_TIMEOUT) {
        let shutdown = retained_connection.shutdown();
        dropper.join().expect("join controller drop");
        panic!("controller drop did not join its readers: {error} (client shutdown: {shutdown:?})");
    }
    dropper.join().expect("join controller drop");

    retained_connection
        .set_nonblocking(true)
        .expect("configure client stream");
    let mut byte = [0_u8];
    let deadline = Instant::now() + BUFFERED_EVENT_TIMEOUT;
    let read = loop {
        let read = retained_connection.read(&mut byte);
        if !matches!(&read, Err(error) if error.kind() == ErrorKind::WouldBlock)
            || Instant::now() >= deadline
        {
            break read;
        }
        thread::yield_now();
    };
    assert!(
        match &read {
            Ok(0) => true,
            Err(error) => matches!(
                error.kind(),
                ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
            ),
            Ok(_) => false,
        },
        "controller drop left its accepted connection open: {read:?}"
    );
}

#[test]
fn worker_can_disconnect_before_handshake() {
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    server
        .register_worker_selection(7, selection(vec!["mod::test".to_string()]))
        .expect("register worker selection");
    let worker = ControllerStream::connect(&server.endpoint()).expect("connect worker");
    drop(worker);

    accept_connections(&mut server, 1);
    server.finish().expect("finish readers");

    assert!(server.try_recv().expect("drain events").is_none());
    assert!(!server.worker_started(7).expect("read worker state"));
}

#[test]
fn retired_startup_selection_rejects_a_late_handshake_cleanly() {
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    server
        .register_worker_selection(7, selection(vec!["mod::test".to_string()]))
        .expect("register worker selection");
    server
        .retire_worker_startup(7)
        .expect("retire worker startup");
    let address = server.endpoint();
    let worker = thread::spawn(move || {
        assert!(WorkerClient::connect(&address, "run-id", 7).is_err());
    });

    accept_connections(&mut server, 1);
    worker.join().expect("join worker");
    server.finish().expect("finish readers");

    assert!(server.try_recv().expect("drain events").is_none());
    assert!(!server.worker_started(7).expect("read worker state"));
}

#[test]
fn rejects_wrong_run_id() {
    let mut server = ControllerServer::bind("expected").expect("bind controller");
    let address = server.endpoint();
    let worker = thread::spawn(move || {
        let error = WorkerClient::connect(&address, "wrong", 0)
            .err()
            .expect("wrong run id should close connection");
        assert!(
            error
                .to_string()
                .contains("before sending worker configuration and test paths")
        );
    });

    accept_connections(&mut server, 1);
    worker.join().expect("join worker");
    server.finish().expect("finish readers");
    let Err(error) = server.try_recv() else {
        panic!("wrong run id should be rejected");
    };

    assert!(error.to_string().contains("expected `expected`"));
}

#[test]
fn rejects_event_before_handshake() {
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    let address = server.endpoint();
    let (release_worker, wait_for_release) = mpsc::channel();
    let worker = thread::spawn(move || {
        let mut stream = ControllerStream::connect(&address).expect("connect worker");
        serde_json::to_writer(
            &mut stream,
            &WireMessage::Event(Box::new(WorkerEvent::TestSlow)),
        )
        .expect("write event before handshake");
        stream.write_all(b"\n").expect("frame event");
        stream.flush().expect("flush event");
        wait_for_release
            .recv()
            .expect("release worker after controller rejection");
    });

    accept_connections(&mut server, 1);
    let deadline = Instant::now() + BUFFERED_EVENT_TIMEOUT;
    let result = loop {
        if let Err(error) = server.try_recv() {
            break error;
        }
        assert!(
            Instant::now() < deadline,
            "controller did not reject event before handshake"
        );
        thread::yield_now();
    };
    release_worker
        .send(())
        .expect("release worker after controller rejection");
    worker.join().expect("join worker");
    server.finish().expect("finish readers");

    assert!(
        result
            .to_string()
            .contains("Karva worker sent an event before its handshake")
    );
}

#[test]
fn reset_connections_are_clean_disconnects() {
    for kind in [ErrorKind::ConnectionReset, ErrorKind::ConnectionAborted] {
        let error = serde_json::Error::io(std::io::Error::from(kind));
        assert!(is_clean_disconnect(&error));
    }

    let error = serde_json::Error::io(std::io::Error::from(ErrorKind::InvalidData));
    assert!(!is_clean_disconnect(&error));
}

#[test]
fn completion_closes_connection_after_terminal_event() {
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    server
        .register_worker_selection(7, selection(Vec::new()))
        .expect("register worker selection");
    let address = server.endpoint();
    let worker = thread::spawn(move || {
        let (client, selection, _) =
            WorkerClient::connect(&address, "run-id", 7).expect("connect worker");
        assert_eq!(selection.tests, TestSelectors::default());
        client.complete().expect("complete worker");
    });

    accept_connections(&mut server, 1);
    worker.join().expect("join worker");
    server.finish().expect("finish readers");
    let event = server
        .try_recv()
        .expect("receive event")
        .expect("queued event");

    assert_eq!(event.worker_id, 7);
    assert!(matches!(*event.event, WorkerEvent::WorkerFinished));
}

#[test]
fn maximum_worker_id_is_not_treated_as_an_unauthenticated_reader() {
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    server
        .register_worker_selection(usize::MAX, selection(Vec::new()))
        .expect("register worker selection");
    let address = server.endpoint();
    let worker = thread::spawn(move || {
        let (client, _, _) = WorkerClient::connect(&address, "run-id", usize::MAX)
            .expect("connect maximum-id worker");
        client.complete().expect("complete worker");
    });

    accept_connections(&mut server, 1);
    worker.join().expect("join worker");
    server.finish().expect("finish readers");
    let event = server
        .try_recv()
        .expect("receive event")
        .expect("queued event");

    assert_eq!(event.worker_id, usize::MAX);
    assert!(matches!(*event.event, WorkerEvent::WorkerFinished));
}

#[test]
fn transfers_resume_skip_cases() {
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    server
        .register_worker_selection(
            7,
            WorkerSelection {
                configuration: Arc::default(),
                coverage_data_file: None,
                resume_attempts: Vec::new(),
                tests: selectors(vec!["mod::test"]),
                resume_skip: vec![TestCacheKey::function_name("mod::test[1]")],
                releasable: false,
            },
        )
        .expect("register worker selection");
    let address = server.endpoint();
    let worker = thread::spawn(move || {
        let (client, selection, _) =
            WorkerClient::connect(&address, "run-id", 7).expect("connect worker");
        assert_eq!(
            selection.resume_skip,
            [TestCacheKey::function_name("mod::test[1]")]
        );
        client.complete().expect("complete worker");
    });

    accept_connections(&mut server, 1);
    worker.join().expect("join worker");
    server.finish().expect("finish readers");
}

#[test]
fn truncated_terminal_event_is_a_worker_disconnect() {
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    server
        .register_worker_selection(7, selection(vec!["mod::test".to_string()]))
        .expect("register worker selection");
    let address = server.endpoint();
    let worker = thread::spawn(move || {
        let mut stream = ControllerStream::connect(&address).expect("connect worker");
        serde_json::to_writer(
            &mut stream,
            &WireMessage::Hello {
                run_id: "run-id".to_string(),
                worker_id: 7,
            },
        )
        .expect("write handshake");
        stream.write_all(b"\n").expect("frame handshake");
        stream.flush().expect("flush handshake");

        let mut selection = String::new();
        BufReader::new(stream.try_clone().expect("clone stream"))
            .read_line(&mut selection)
            .expect("read selection");
        assert_ne!(selection, "");

        stream.write_all(br#"{"C""#).expect("write truncated event");
        stream.flush().expect("flush truncated event");
        stream.shutdown().expect("close worker write stream");
        let mut drain = Vec::new();
        stream
            .read_to_end(&mut drain)
            .expect("drain controller stream");
    });

    accept_connections(&mut server, 1);
    worker.join().expect("join worker");
    server.finish().expect("finish readers");
    assert!(server.try_recv().expect("drain events").is_none());
    assert!(server.worker_started(7).expect("read worker state"));
    assert!(server.worker_disconnected(7));
}

#[rstest]
fn transfers_large_worker_selection(#[values(50_000, 1_000_000)] path_count: usize) {
    // Receipt: 50,000 is the reported workload; 1,000,000 is the requested stress case.
    let mut test_paths = Vec::with_capacity(path_count);
    for index in 0..path_count {
        test_paths.push(format!("tests/test_{index}.py::test_case"));
    }

    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    server
        .register_worker_selection(0, selection(test_paths))
        .expect("register worker selection");
    let address = server.endpoint();
    let worker = thread::spawn(move || {
        let (client, selection, _) =
            WorkerClient::connect(&address, "run-id", 0).expect("connect worker");
        let test_paths = selection.tests.functions();
        assert_eq!(test_paths.len(), path_count);
        assert_eq!(
            test_paths
                .first()
                .map(|function| function.selector.as_ref()),
            Some("tests/test_0.py::test_case")
        );
        let last_path = format!("tests/test_{}.py::test_case", path_count - 1);
        assert_eq!(
            test_paths.last().map(|function| function.selector.as_ref()),
            Some(last_path.as_str())
        );
        client.complete().expect("complete worker");
    });

    accept_connections(&mut server, 1);
    worker.join().expect("join worker");
    server.finish().expect("finish readers");
}

#[test]
fn buffered_event_reaches_controller_before_worker_completes() {
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    server
        .register_worker_selection(7, selection(Vec::new()))
        .expect("register worker selection");
    let address = server.endpoint();
    let (event_received, wait_for_event) = mpsc::channel();
    let worker = thread::spawn(move || {
        let (client, selection, _) =
            WorkerClient::connect(&address, "run-id", 7).expect("connect worker");
        assert_eq!(selection.tests, TestSelectors::default());
        client
            .send_event(WorkerEvent::TestSlow)
            .expect("send event");
        wait_for_event
            .recv_timeout(BUFFERED_EVENT_TIMEOUT)
            .expect("controller should receive buffered event");
        client.complete().expect("complete worker");
    });

    accept_connections(&mut server, 1);
    let deadline = Instant::now() + BUFFERED_EVENT_TIMEOUT;
    let event = loop {
        if let Some(event) = server.try_recv().expect("receive event") {
            break event;
        }
        assert!(Instant::now() < deadline, "buffered event was not flushed");
        thread::yield_now();
    };

    assert_eq!(event.worker_id, 7);
    assert!(matches!(*event.event, WorkerEvent::TestSlow));
    event_received.send(()).expect("release worker");
    worker.join().expect("join worker");
    server.finish().expect("finish readers");
}

#[test]
fn transfers_worker_configuration_after_authentication() {
    let configuration = Arc::new(crate::WorkerConfiguration {
        mutation: None,
        color: Some(karva_logging::TerminalColor::Never),
        verbosity: karva_logging::VerbosityLevel::Trace,
        options: serde_json::from_value(serde_json::json!({
            "src": {"respect-ignore-files": false},
            "terminal": {"status-level": "none", "output-format": "concise"},
            "test": {
                "test-function-prefix": "check", "strict-tags": true,
                "max-fail": 3, "retry": 2, "flaky-result": "fail",
                "timeout": 0.5, "slow-timeout": 0.25, "fail-slow": 1.5,
            },
            "junit": {"flaky-fail-status": "success"},
            "coverage": {
                "sources": ["", "package with spaces"], "branch": true,
                "exclude-lines": ["# ignored"], "partial-branches": ["# partial"],
                "context": "CI context",
            },
            "overrides": [
                {"filter": "tag(slow)", "timeout": 0.0, "retries": 0,
                 "junit": {"flaky-fail-status": "failure"}},
                {"filter": "test(check)", "timeout": 2.5, "flaky-result": "pass"},
            ],
        }))
        .expect("valid worker options"),
        tags: [("slow".to_owned(), "Slow tests".to_owned())].into(),
        filter_expressions: vec!["tag(slow) | test(check)".to_owned()],
        run_ignored: karva_metadata::RunIgnoredMode::All,
        coverage_test_contexts: true,
    });
    let expected = Arc::clone(&configuration);
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    server
        .register_worker_selection(
            7,
            WorkerSelection {
                configuration,
                coverage_data_file: Some(".coverage.worker-7".into()),
                ..selection(vec!["mod::check".to_owned()])
            },
        )
        .expect("register worker configuration");
    let address = server.endpoint();
    let worker = thread::spawn(move || {
        let (client, selection, _) =
            WorkerClient::connect(&address, "run-id", 7).expect("connect worker");
        assert_eq!(
            selection.coverage_data_file.as_deref(),
            Some(camino::Utf8Path::new(".coverage.worker-7"))
        );
        let received = selection.configuration;
        assert_eq!(received.color, expected.color);
        assert_eq!(received.verbosity, expected.verbosity);
        assert_eq!(received.options, expected.options);
        assert_eq!(received.tags, expected.tags);
        assert_eq!(received.filter_expressions, expected.filter_expressions);
        assert_eq!(received.run_ignored, expected.run_ignored);
        assert!(received.coverage_test_contexts);
        let settings = received.options.to_settings();
        let context = karva_metadata::filter::EvalContext {
            test_name: "mod::check",
            tags: &["slow"],
        };
        assert!(settings.test().strict_tags);
        assert_eq!(settings.test().test_function_prefix, "check");
        assert!(!settings.src().respect_ignore_files);
        assert_eq!(settings.retry_for(&context), 0);
        assert_eq!(settings.timeout_for(&context), None);
        assert_eq!(
            settings.flaky_result_for(&context),
            karva_metadata::FlakyResult::Pass
        );
        client.complete().expect("complete worker");
    });
    accept_connections(&mut server, 1);
    worker.join().expect("join worker");
    server.finish().expect("finish readers");
}

#[test]
fn waiting_ends_when_a_worker_disconnects_but_not_for_its_events() {
    let mut server = ControllerServer::bind("run-id").expect("bind controller");
    server
        .register_worker_selection(7, selection(vec!["mod::test".to_string()]))
        .expect("register worker selection");
    let address = server.endpoint();
    let worker = thread::spawn(move || {
        let (client, _, _) = WorkerClient::connect(&address, "run-id", 7).expect("connect worker");
        client
            .send_event(WorkerEvent::TestSlow)
            .expect("send event");
        client.flush().expect("flush event");
        client
    });

    accept_connections(&mut server, 1);
    let client = worker.join().expect("join worker");
    while server.worker_event_count(7) == 0 {
        thread::yield_now();
    }

    let quiet = Duration::from_millis(50);
    let started = Instant::now();
    server.wait_for_disconnect(quiet);
    assert!(started.elapsed() >= quiet);

    client.complete().expect("complete worker");
    let started = Instant::now();
    server.wait_for_disconnect(BUFFERED_EVENT_TIMEOUT);
    assert!(started.elapsed() < BUFFERED_EVENT_TIMEOUT);
}
