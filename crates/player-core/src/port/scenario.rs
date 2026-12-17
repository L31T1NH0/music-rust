use super::{
    Cancellation, Track,
    player::{Session, bass_command},
    task::TaskControl,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::{net::UnixListener, process::CommandExt},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};
#[derive(Default, Deserialize)]
#[serde(default)]
struct Scenario {
    op: String,
    mode: String,
    kind: String,
    data: Option<Value>,
    error: String,
    enabled: bool,
    steps: Vec<String>,
}
pub(super) fn run(input: &str) -> Result<String, String> {
    let s: Scenario = serde_json::from_str(input).map_err(|_| "entrada inválida")?;
    let value = match s.op.as_str() {
        "bass" => json!(bass_command(s.enabled)),
        "task" => {
            let c = TaskControl::new(Cancellation::default());
            let count = Arc::new(AtomicUsize::new(0));
            let mut states = Vec::new();
            for step in s.steps {
                match step.as_str() {
                    "resource" => {
                        let count = count.clone();
                        c.set_resource_cleanup(move || {
                            count.fetch_add(1, Ordering::SeqCst);
                        });
                    }
                    "finish" => c.finish(),
                    "adopt" => c.adopt_resource(),
                    "cancel" => c.cancel_only(),
                    "cleanup" => c.cleanup_unadopted_resource(),
                    "wait" => c.cancel_and_wait(Duration::ZERO),
                    _ => {}
                }
                states.push(json!({"done":c.is_finished(),"canceled":c.cancellation().check().is_err(),"cleaned":count.load(Ordering::SeqCst)}));
            }
            json!(states)
        }
        "ipc" | "poll" => {
            let dir = tempfile::Builder::new()
                .prefix("mpv-rs-")
                .tempdir()
                .map_err(|e| e.to_string())?;
            let listener =
                UnixListener::bind(dir.path().join("ipc.sock")).map_err(|e| e.to_string())?;
            listener.set_nonblocking(true).map_err(|e| e.to_string())?;
            let child = Command::new("sleep")
                .arg("10")
                .process_group(0)
                .spawn()
                .map_err(|e| e.to_string())?;
            let session =
                Session::from_child(42, Track::default(), child, dir).map_err(|e| e.to_string())?;
            let halt = Arc::new(AtomicUsize::new(0));
            let worker_halt = halt.clone();
            let mode = s.mode.clone();
            let error = s.error.clone();
            let data = Some(s.data.clone().unwrap_or(Value::Null));
            let poll = s.op == "poll";
            let worker = thread::spawn(move || {
                let mut attempts = 0;
                while attempts < 2 && worker_halt.load(Ordering::SeqCst) == 0 {
                    let (conn, _) = match listener.accept() {
                        Ok(pair) => pair,
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(1));
                            continue;
                        }
                        Err(_) => return,
                    };
                    let _ = conn.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut reader = BufReader::new(conn);
                    let attempt = attempts;
                    attempts += 1;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            break;
                        }
                        let Ok(req) = serde_json::from_str::<Value>(&line) else {
                            break;
                        };
                        let id = req["request_id"].as_u64().unwrap_or(0);
                        if mode == "disconnect" || (mode == "retry" && attempt == 0) {
                            break;
                        }
                        if mode == "oversize" {
                            let _ = writeln!(reader.get_mut(), "{}", "x".repeat(65536));
                            break;
                        }
                        if mode == "noise" {
                            let _ = writeln!(
                                reader.get_mut(),
                                "not json\n{{\"event\":\"tick\"}}\n{}",
                                json!({"request_id":id+99,"error":"success","data":999})
                            );
                        }
                        let mut err = if error.is_empty() { "success" } else { &error };
                        let mut value = data.clone();
                        if poll {
                            match req["command"][1].as_str() {
                                Some("pause") => value = Some(json!(true)),
                                Some("volume") => value = Some(json!(151.7)),
                                _ => {
                                    if mode == "unavailable" {
                                        err = "property unavailable"
                                    }
                                }
                            }
                        }
                        let mut response = json!({"request_id":id,"error":err});
                        if let Some(v) = value {
                            response["data"] = v;
                        }
                        if writeln!(reader.get_mut(), "{response}").is_err() {
                            break;
                        }
                    }
                }
            });
            let result: Result<Value, String> = if poll {
                session.poll().map(|status| json!(status))
            } else {
                match s.kind.as_str() {
                    "float" => session.get_float("test").map(|v| json!(v)),
                    "bool" => session.get_bool("test").map(|v| json!(v)),
                    _ => session
                        .call(&[json!("get_property"), json!("test")])
                        .map(|r| r.data.unwrap_or(Value::Null)),
                }
            };
            let (data, error) = match result {
                Ok(v) => (v, Value::Null),
                Err(e) => (
                    Value::Null,
                    json!(if e.starts_with("propriedade ") {
                        "invalid property".into()
                    } else {
                        e
                    }),
                ),
            };
            let requests = session.request_count();
            session.stop_process(Duration::from_secs(1));
            halt.store(1, Ordering::SeqCst);
            let _ = worker.join();
            // Failed poll messages contain zero fields, as in the Go message type.
            let data = if poll && !error.is_null() {
                json!({"id":42,"position":0,"duration":0,"paused":false,"volume":0})
            } else {
                data
            };
            json!({"data":if error.is_null(){data}else{Value::Null},"error":error,"requests":requests})
        }
        _ => return Err("operação desconhecida".into()),
    };
    canonical(value)
}

fn canonical(mut value: Value) -> Result<String, String> {
    fn numbers(v: &mut Value) {
        match v {
            Value::Number(n) => {
                if let Some(f) = n.as_f64()
                    && f.fract() == 0.0
                    && f.abs() < 9007199254740992.0
                {
                    *v = json!(f as i64);
                }
            }
            Value::Array(a) => a.iter_mut().for_each(numbers),
            Value::Object(m) => m.values_mut().for_each(numbers),
            _ => {}
        }
    }
    numbers(&mut value);
    serde_json::to_string(&value).map_err(|e| e.to_string())
}
