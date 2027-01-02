// Keep the orphaned children as zombies until this separate test executable exits.
#![cfg(target_os = "linux")]
mod common;
use common::{gateway, tool_call, tools, Home, Live};
use serde_json::json;
use std::time::{Duration, Instant};

#[test]
fn zombies_neither_delay_stop_nor_count_as_background_services() {
    rustix::process::set_child_subreaper(Some(rustix::process::getpid())).unwrap();
    for (cmd, stop) in [
        ("sh -c 'sleep 0.05 & exit 0'; sleep 0.3; echo done", false),
        ("sh -c 'touch ready; sleep 20; true'; true", true),
    ] {
        let home = Home::new();
        let mut replies = vec![tools(vec![tool_call("a", "bash", json!({"command":cmd}))])];
        if !stop {
            replies.push(common::text("ok"));
        }
        let (url, server) = gateway(replies);
        let mut live = Live::start_env(&home, &url, &[("PATH", "/usr/bin:/bin"), ("SHVIA_SANDBOX", "off")]);
        live.send(json!({"type":"approval","level":"auto"}));
        live.send(json!({"type":"user","text":"go"}));
        live.wait_for(|e| e["type"] == "gate_request");
        live.send(json!({"decision":"approve"}));
        let wait = Instant::now();
        while stop && !home.0.join("ready").exists() {
            assert!(wait.elapsed() < Duration::from_secs(4));
            std::thread::sleep(Duration::from_millis(10));
        }
        let start = Instant::now();
        if stop {
            live.send(json!({"type":"cancel"}));
        }
        let result = live.wait_for(|e| e["type"] == "tool_result");
        let elapsed = start.elapsed();
        live.wait_for(|e| e["type"] == "turn_done");
        live.finish();
        server.join().unwrap();
        let answer = result["content"].as_str().unwrap();
        eprintln!("stop={stop} {elapsed:?} {answer}");
        assert!(!answer.contains("segundo plano") && !answer.contains("força"));
        if stop {
            assert!(elapsed < Duration::from_millis(500) && answer.contains("interrompeu"));
        } else {
            assert!(answer.ends_with("[exit 0]"));
        }
    }
}
