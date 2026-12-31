use std::{
    fs,
    net::TcpListener,
    sync::mpsc::{self, Receiver},
    time::Instant,
};

use handos_model::{
    Code,
    event::Reply,
    service::{HttpRequest, Note, ProviderCall, Voice},
};
use serde_json::json;

use super::*;

const LONG: Duration = Duration::from_secs(30);

fn config(dir: &Path) -> Config {
    Config {
        store_dir: dir.join("store"),
        blob_dir: dir.join("blobs"),
        secrets_file: dir.join("secrets.yaml"),
        providers: BTreeMap::new(),
        audio_max: Duration::from_secs(60),
        sound: false,
    }
}

fn answer() -> (Done, Receiver<Result<Reply, ApiError>>) {
    let (tx, rx) = mpsc::channel();
    let done: Done = Box::new(move |result| {
        let _ = tx.send(result);
    });
    (done, rx)
}

fn sh(script: &str, timeout: Duration) -> Job {
    Job::Exec {
        command: "sh".into(),
        args: vec!["-c".into(), script.into()],
        timeout,
    }
}

#[test]
fn the_services_can_be_shared_between_threads() {
    fn shared<T: Send + Sync>() {}
    shared::<HostServices>();
}

#[test]
fn a_command_that_takes_too_long_times_out_and_its_whole_group_ends() {
    let dir = tempfile::tempdir().unwrap();
    let services = HostServices::new(config(dir.path()));
    let pid = dir.path().join("pid");
    let script = format!("sleep 60 & echo $! > {}; wait", pid.display());
    let (done, rx) = answer();
    services.start(Id(1), sh(&script, Duration::from_millis(400)), done);
    let err = rx.recv_timeout(LONG).unwrap().unwrap_err();
    assert_eq!(err.code, Code::Timeout);
    drop(services);
    let pid = fs::read_to_string(pid).unwrap().trim().parse().unwrap();
    assert!(!process::alive(pid));
}

#[test]
fn dropping_the_services_ends_everything_without_an_answer() {
    let dir = tempfile::tempdir().unwrap();
    let services = HostServices::new(config(dir.path()));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let request = HttpRequest {
        url: format!("http://127.0.0.1:{port}/"),
        method: "GET".into(),
        headers: Vec::new(),
        body: Vec::new(),
        timeout: LONG,
    };
    let (http, http_answer) = answer();
    let (exec, exec_answer) = answer();
    services.start(Id(1), Job::Http(request), http);
    services.start(Id(2), sh("sleep 60", LONG), exec);
    let _connection = listener.accept().unwrap();
    let start = Instant::now();
    drop(services);
    assert!(start.elapsed() < Duration::from_secs(4));
    assert!(http_answer.recv().is_err());
    assert!(exec_answer.recv().is_err());
}

#[test]
fn an_unconfigured_provider_answers_through_done() {
    let dir = tempfile::tempdir().unwrap();
    let services = HostServices::new(config(dir.path()));
    let (done, rx) = answer();
    let call = ProviderCall {
        provider: "stt".into(),
        method: "transcribe".into(),
        params: json!({}),
        blobs: Vec::new(),
        timeout: LONG,
    };
    services.start(Id(1), Job::Provider(call), done);
    let err = rx.recv_timeout(LONG).unwrap().unwrap_err();
    assert_eq!(err.code, Code::ProviderError);
}

#[test]
fn a_provider_added_by_new_settings_can_be_called() {
    let dir = tempfile::tempdir().unwrap();
    let services = HostServices::new(config(dir.path()));
    let script = "while read -r line; do \
                  id=${line#*'\"id\":'}; id=${id%%[,\\}]*}; \
                  echo \"{\\\"jsonrpc\\\":\\\"2.0\\\",\\\"id\\\":$id,\\\"result\\\":{\\\"text\\\":\\\"hi\\\"}}\"; \
                  done";
    let mut changed = config(dir.path());
    changed.providers.insert(
        "stt".into(),
        Provider {
            command: vec!["sh".into(), "-c".into(), script.into()],
            secrets: Vec::new(),
        },
    );
    services.reconfigure(changed);
    let (done, rx) = answer();
    let call = ProviderCall {
        provider: "stt".into(),
        method: "transcribe".into(),
        params: json!({}),
        blobs: Vec::new(),
        timeout: LONG,
    };
    services.start(Id(1), Job::Provider(call), done);
    match rx.recv_timeout(LONG).unwrap().unwrap() {
        Reply::Json(value) => assert_eq!(value, json!({"text": "hi"})),
        other => panic!("{other:?}"),
    }
}

#[test]
fn unknown_ids_are_ignored_and_muted_sound_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let services = HostServices::new(config(dir.path()));
    services.cancel(Id(7));
    assert!(services.stop_recording(Id(7)).is_err());
    let note = Note {
        voice: Voice::String,
        pitch: 440.0,
        gain: 1.0,
        pan: 0.0,
        decay: 1.0,
        bright: 0.5,
    };
    services.play(Sound::Note(note), Owner::Host).unwrap();
}

#[test]
fn leftover_blobs_go_when_the_services_start() {
    let dir = tempfile::tempdir().unwrap();
    let blobs = dir.path().join("blobs");
    fs::create_dir(&blobs).unwrap();
    let old = blobs.join("handos-0123456789abcdef0123456789abcdef.wav");
    fs::write(&old, "x").unwrap();
    fs::write(blobs.join("mine.wav"), "x").unwrap();
    let _services = HostServices::new(config(dir.path()));
    assert!(!old.exists());
    assert!(blobs.join("mine.wav").exists());
}
