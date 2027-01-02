// The real NDJSON loop, a scripted gateway and disposable Git repositories.
#![cfg(target_os = "linux")]
mod common;
use common::{gateway, text, tool_call, tools, Home, Live};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn repo() -> Home {
    let dir = Home::new();
    let p = &dir.0;
    git(p, &["init", "-q"]);
    git(p, &["config", "user.email", "fixture@example.invalid"]);
    git(p, &["config", "user.name", "Fixture"]);
    fs::write(p.join("big.slow"), "x\n").unwrap();
    fs::write(p.join(".gitattributes"), "*.slow filter=slow\n").unwrap();
    git(p, &["config", "filter.slow.clean", "touch filtering; sleep 6; cat"]);
    dir
}

fn approve(live: &mut Live) {
    live.send(json!({"type":"user","text":"run"}));
    live.wait_for(|e| e["type"] == "gate_request");
    live.send(json!({"decision":"approve"}));
}

fn result(live: &mut Live) -> String {
    let r = live.wait_for(|e| e["type"] == "tool_result");
    live.wait_for(|e| e["type"] == "turn_done");
    r["content"].as_str().unwrap().to_owned()
}

fn wait_for_file(path: &Path) {
    let start = Instant::now();
    while !path.exists() {
        assert!(start.elapsed() < Duration::from_secs(4), "{path:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn staging(stop: bool) {
    let home = Home::new();
    let project = repo();
    let p = &project.0;
    let (url, _server) = gateway(vec![
        tools(vec![tool_call(
            "a",
            "git_commit",
            json!({"message":"fixture","add_all":true}),
        )]),
        text("ok"),
    ]);
    let mut live = Live::start_in(
        &home,
        p,
        &url,
        &[
            ("PATH", "/usr/bin:/bin"),
            ("SHVIA_SANDBOX", "off"),
            ("SHVIA_BASH_TIMEOUT", if stop { "60" } else { "2" }),
        ],
    );
    approve(&mut live);
    wait_for_file(&p.join("filtering"));
    let lock = p.join(".git/index.lock");
    assert!(lock.exists());
    if stop {
        live.send(json!({"type":"cancel"}));
    }
    let answer = result(&mut live);
    live.finish();
    eprintln!("Git stop={stop} index.lock={} {answer}", lock.exists());
    assert!(answer.contains(if stop { "interrompido" } else { "timeout" }));
    assert!(!lock.exists());
    git(p, &["config", "filter.slow.clean", "cat"]);
    git(p, &["add", "-A"]);
    eprintln!("Git stop={stop} next add OK");
}

#[test]
fn stop_releases_git_index() {
    staging(true);
}

#[test]
fn deadline_releases_git_index() {
    staging(false);
}

#[test]
fn stop_between_approval_and_mutation_preserves_the_next_checkpoint() {
    let home = Home::new();
    let project = repo();
    let p = &project.0;
    fs::create_dir(p.join("keep")).unwrap();
    fs::write(p.join("keep/work.txt"), "original").unwrap();
    let (url, server) = gateway(vec![
        tools(vec![tool_call("a", "bash", json!({"command":"rm -rf keep"}))]),
        tools(vec![tool_call(
            "b",
            "write_file",
            json!({"path":"new.txt","content":"two"}),
        )]),
        text("ok"),
    ]);
    let mut live = Live::start_in(
        &home,
        p,
        &url,
        &[("PATH", "/usr/bin:/bin"), ("TMPDIR", home.0.to_str().unwrap())],
    );
    approve(&mut live);
    wait_for_file(&p.join("filtering"));
    let lock = fs::read_dir(&home.0)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name().unwrap().to_string_lossy().starts_with("anna-ckpt-index-")
                && p.extension().is_some_and(|e| e == "lock")
        })
        .unwrap();
    live.send(json!({"type":"cancel"}));
    let answer = result(&mut live);
    let kept = p.join("keep/work.txt").exists();
    eprintln!("checkpoint kept={kept} lock={} {answer}", lock.exists());
    // Simulate a previous hard stop leaving both private files behind.
    fs::write(&lock, "stale").unwrap();
    fs::write(lock.with_extension(""), "stale").unwrap();
    git(p, &["config", "filter.slow.clean", "cat"]);
    approve(&mut live);
    let next = result(&mut live);
    live.finish();
    server.join().unwrap();
    eprintln!(
        "checkpoint next={next} lock={} ref={}",
        lock.exists(),
        p.join(".git/refs/anna/checkpoint").exists()
    );
    assert!(kept && answer.contains("interromp") && answer.contains("ponto de volta"));
    assert!(!lock.exists() && !lock.with_extension("").exists());
    assert!(p.join("new.txt").exists() && !next.contains("sem ponto de volta"));
    assert_eq!(git(p, &["show", "refs/anna/checkpoint:keep/work.txt"]), "original");
}

#[test]
fn checkpoint_failure_is_reported_and_the_real_lock_is_untouched() {
    let home = Home::new();
    let project = repo();
    let p = &project.0;
    git(p, &["config", "filter.slow.required", "true"]);
    git(p, &["config", "filter.slow.clean", "false"]);
    fs::write(p.join(".git/index.lock"), "another Git").unwrap();
    let (url, server) = gateway(vec![
        tools(vec![tool_call(
            "b",
            "write_file",
            json!({"path":"new.txt","content":"two"}),
        )]),
        text("ok"),
    ]);
    let mut live = Live::start_in(
        &home,
        p,
        &url,
        &[("PATH", "/usr/bin:/bin"), ("TMPDIR", home.0.to_str().unwrap())],
    );
    approve(&mut live);
    let answer = result(&mut live);
    live.finish();
    server.join().unwrap();
    assert_eq!(fs::read_to_string(p.join(".git/index.lock")).unwrap(), "another Git");
    assert!(
        p.join("new.txt").exists() && answer.contains("sem ponto de volta"),
        "{answer}"
    );
}

#[test]
fn background_lifetime_follows_the_card_or_full() {
    use rustix::process::{kill_process, test_kill_process, Pid, Signal};
    for level in ["manual", "full", "edit"] {
        let home = Home::new();
        let bin = Home::new();
        let script = bin.0.join("cargo");
        fs::write(&script, "#!/bin/sh\nsleep 60 >/dev/null 2>&1 & echo $! > pid\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let path = format!("{}:/usr/bin:/bin", bin.0.display());
        let (url, server) = gateway(vec![
            tools(vec![tool_call("bg", "bash", json!({"command":"cargo test"}))]),
            text("ok"),
        ]);
        let mut live = Live::start_env(&home, &url, &[("PATH", &path), ("SHVIA_SANDBOX", "off")]);
        live.send(json!({"type":"approval","level":level}));
        if level == "manual" {
            approve(&mut live);
        } else {
            live.send(json!({"type":"user","text":"go"}));
        }
        let answer = result(&mut live);
        live.finish();
        server.join().unwrap();
        let pid = Pid::from_raw(fs::read_to_string(home.0.join("pid")).unwrap().trim().parse().unwrap()).unwrap();
        let alive = test_kill_process(pid).is_ok();
        if alive {
            let _ = kill_process(pid, Signal::KILL);
        }
        eprintln!("background {level} alive={alive} {answer}");
        assert_eq!(alive, level != "edit");
        assert!(answer.ends_with("[exit 0]") && answer.contains("segundo plano"));
        if !alive {
            assert!(answer.contains("aprovação") && answer.contains("encerrou"));
        }
    }
}

#[test]
fn forced_stop_warns_and_preserves_the_lock() {
    let home = Home::new();
    let bin = Home::new();
    let script = bin.0.join("git");
    fs::write(
        &script,
        r#"#!/bin/sh
case "$1" in
    add) trap '' TERM; mkdir -p .git; echo busy > .git/index.lock; exec sleep 10 ;;
    *) echo changed ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.0.display());
    let (url, _server) = gateway(vec![tools(vec![tool_call(
        "a",
        "git_commit",
        json!({"message":"fixture","add_all":true}),
    )])]);
    let mut live = Live::start_env(&home, &url, &[("PATH", &path), ("SHVIA_SANDBOX", "off")]);
    approve(&mut live);
    let lock = home.0.join(".git/index.lock");
    wait_for_file(&lock);
    let start = Instant::now();
    live.send(json!({"type":"cancel"}));
    let answer = result(&mut live);
    let elapsed = start.elapsed();
    live.finish();
    eprintln!("forced {elapsed:?} {answer}");
    assert!(elapsed >= Duration::from_secs(2) && elapsed < Duration::from_secs(5));
    assert_eq!(fs::read_to_string(lock).unwrap(), "busy\n");
    assert!(answer.contains("força") && answer.contains(".git/index.lock"));
}

#[test]
fn keep_service_requires_a_fresh_card() {
    use rustix::process::{kill_process, test_kill_process, Pid, Signal};
    for (level, command, sandbox) in [
        ("auto", "sh serve.sh", "off"),
        ("edit", "make test", "off"),
        ("auto", "make test", "on"),
    ] {
        let home = Home::new();
        fs::write(
            home.0.join("serve.sh"),
            "readlink /proc/self/ns/pid > namespace\nsleep 60 >/dev/null 2>&1 & echo $! > pid\n",
        )
        .unwrap();
        fs::write(home.0.join("Makefile"), "test:\n\t@sh serve.sh\n").unwrap();
        let call = |id: &str, retry: bool| {
            tools(vec![tool_call(
                id,
                "bash",
                json!({"command":command,"why":"dev server","outside_sandbox":retry}),
            )])
        };
        let (url, server) = gateway(vec![
            call("first", false),
            call("deny", true),
            call("allow", true),
            text("ok"),
        ]);
        let mut live = Live::start_env(&home, &url, &[("PATH", "/usr/bin:/bin"), ("SHVIA_SANDBOX", sandbox)]);
        live.send(json!({"type":"approval","level":level}));
        live.send(json!({"type":"user","text":"go"}));
        for round in 0..3 {
            let mut gate = None;
            let answer = loop {
                let e = live.wait_for(|e| e["type"] == "gate_request" || e["type"] == "tool_result");
                if e["type"] == "tool_result" {
                    break e["content"].as_str().unwrap().to_owned();
                }
                gate = Some(e);
                live.send(json!({"decision":if round==1 {"reject"}else{"approve"}}));
            };
            let path = home.0.join("pid");
            let ran = path.exists();
            let mut alive = false;
            // A PID reported inside an isolated namespace is not a host PID.
            if ran
                && fs::read_to_string(home.0.join("namespace")).unwrap().trim()
                    == fs::read_link("/proc/self/ns/pid").unwrap().to_str().unwrap()
            {
                let pid = Pid::from_raw(fs::read_to_string(&path).unwrap().trim().parse().unwrap()).unwrap();
                alive = test_kill_process(pid).is_ok();
                if alive {
                    let _ = kill_process(pid, Signal::KILL);
                }
            }
            if ran {
                fs::remove_file(path).unwrap();
            }
            eprintln!("{level} {command} sandbox={sandbox} round={round} ran={ran} alive={alive} {answer}");
            if round == 0 {
                assert!(ran && !alive && answer.contains("outside_sandbox=true"));
            } else {
                let gate = gate.unwrap();
                assert_eq!(gate["policy"], "always");
                assert_eq!(gate["preview"]["outside_sandbox"], true);
                assert_eq!((ran, alive), (round == 2, round == 2));
            }
        }
        live.wait_for(|e| e["type"] == "turn_done");
        live.finish();
        server.join().unwrap();
    }
}

#[test]
fn missing_repo_warns_once_but_each_failed_snapshot_warns() {
    for repo_present in [false, true] {
        let home = Home::new();
        let project = if repo_present { repo() } else { Home::new() };
        if repo_present {
            git(&project.0, &["config", "filter.slow.required", "true"]);
            git(&project.0, &["config", "filter.slow.clean", "false"]);
        }
        let write = |id: &str| tools(vec![tool_call(id, "write_file", json!({"path":id,"content":"data"}))]);
        let (url, server) = gateway(vec![write("one"), text("ok"), write("two"), text("ok")]);
        let mut live = Live::start_in(
            &home,
            &project.0,
            &url,
            &[("PATH", "/usr/bin:/bin"), ("TMPDIR", home.0.to_str().unwrap())],
        );
        for id in ["one", "two"] {
            approve(&mut live);
            let answer = result(&mut live);
            eprintln!("repo={repo_present} {id} {answer}");
            assert!(project.0.join(id).exists());
            assert_eq!(answer.contains("ponto de volta"), repo_present || id == "one");
            assert_eq!(answer.contains("não usa Git"), !repo_present && id == "one");
        }
        live.finish();
        server.join().unwrap();
    }
}
