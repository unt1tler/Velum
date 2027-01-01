use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

fn velum_bin() -> &'static str {
    env!("CARGO_BIN_EXE_velum")
}

#[test]
fn askpass_secret_env_prints_secret_and_exits_zero() {
    let start = Instant::now();
    let out = Command::new(velum_bin())
        .arg("Password for test:")
        .env("VELUM_ASKPASS_SECRET", "test-secret-123")
        .output()
        .expect("spawn velum");
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "process took too long"
    );
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(stdout.trim(), "test-secret-123");
}

#[test]
fn git_askpass_flag_roundtrip_and_missing_env_behavior() {
    let no_env = Command::new(velum_bin())
        .arg("--velum-git-askpass")
        .env_remove("VELUM_ASKPASS_ADDR")
        .env_remove("VELUM_ASKPASS_TOKEN")
        .output()
        .expect("spawn velum --velum-git-askpass");
    assert_ne!(no_env.status.code(), Some(0));

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind tcp");
    let addr = listener.local_addr().expect("local addr").to_string();
    let token = "tok-e2e-check-01";
    let srv = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut req = String::new();
        stream.read_to_string(&mut req).expect("read req");
        assert!(req.starts_with("tok-e2e-check-01\n"));
        stream
            .write_all(b"OK\ntest-secret-123")
            .expect("write resp");
        stream.flush().expect("flush");
    });

    let ok_out = Command::new(velum_bin())
        .arg("--velum-git-askpass")
        .arg("Password:")
        .env("VELUM_ASKPASS_ADDR", addr)
        .env("VELUM_ASKPASS_TOKEN", token)
        .output()
        .expect("spawn velum --velum-git-askpass roundtrip");
    srv.join().expect("server join");
    assert_eq!(ok_out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&ok_out.stdout).trim(),
        "test-secret-123"
    );
}

#[test]
fn git_seq_editor_invalid_or_missing_file_exits_nonzero() {
    let start = Instant::now();
    let missing_arg = Command::new(velum_bin())
        .arg("--velum-git-seq-editor")
        .env_remove("VELUM_GIT_SEQ_TODO")
        .env_remove("VELUM_GIT_SEQ_TODO_FILE")
        .output()
        .expect("spawn velum --velum-git-seq-editor");
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_ne!(missing_arg.status.code(), Some(0));

    let missing_todo = Command::new(velum_bin())
        .arg("--velum-git-seq-editor")
        .arg("C:\\nonexistent_dir_velum_e2e\\missing_todo_file")
        .env_remove("VELUM_GIT_SEQ_TODO")
        .env_remove("VELUM_GIT_SEQ_TODO_FILE")
        .output()
        .expect("spawn velum --velum-git-seq-editor with missing path");
    assert_ne!(missing_todo.status.code(), Some(0));

    let bad_dest = Command::new(velum_bin())
        .arg("--velum-git-seq-editor")
        .arg("C:\\nonexistent_dir_velum_e2e\\sub\\git-rebase-todo")
        .env("VELUM_GIT_SEQ_TODO", "pick deadbeef test")
        .output()
        .expect("spawn velum --velum-git-seq-editor with unwritable path");
    assert_ne!(bad_dest.status.code(), Some(0));
}

#[test]
fn empty_path_env_exits_cleanly_without_hanging() {
    let start = Instant::now();
    let out_askpass = Command::new(velum_bin())
        .arg("--velum-git-askpass")
        .env("PATH", "")
        .env_remove("VELUM_ASKPASS_ADDR")
        .env_remove("VELUM_ASKPASS_TOKEN")
        .output()
        .expect("spawn velum --velum-git-askpass with empty PATH");
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_ne!(out_askpass.status.code(), Some(0));

    let out_secret = Command::new(velum_bin())
        .env("PATH", "")
        .env("VELUM_ASKPASS_SECRET", "test-secret-123")
        .output()
        .expect("spawn velum with VELUM_ASKPASS_SECRET and empty PATH");
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(out_secret.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out_secret.stdout).trim(),
        "test-secret-123"
    );
}

#[test]
fn setup_pack_creates_valid_overlay_payload() {
    let setup_bin = env!("CARGO_BIN_EXE_velum-setup");
    let velum_bin = env!("CARGO_BIN_EXE_velum");
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system time")
        .as_nanos();
    let out_path = std::env::temp_dir().join(format!(
        "velum_e2e_setup_pack_{}_{}.exe",
        std::process::id(),
        nanos
    ));
    let _ = std::fs::remove_file(&out_path);

    let out = Command::new(setup_bin)
        .arg("--pack")
        .arg(velum_bin)
        .arg(&out_path)
        .output()
        .expect("spawn velum-setup --pack");
    assert_eq!(
        out.status.code(),
        Some(0),
        "velum-setup --pack failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let setup_len = std::fs::metadata(setup_bin)
        .expect("stat velum-setup")
        .len();
    let packed = std::fs::read(&out_path).expect("read packed installer");
    let _ = std::fs::remove_file(&out_path);

    assert!(
        packed.len() as u64 > setup_len,
        "packed size {} should exceed stub size {}",
        packed.len(),
        setup_len
    );
    assert!(
        packed.ends_with(b"VLMPACK1"),
        "packed installer should end with VLMPACK1 footer"
    );
}
