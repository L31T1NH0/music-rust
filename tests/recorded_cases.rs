use serde_json::{Value, json};
#[test]
fn recorded_model_transitions_match_go_with_authorized_ui_changes()
-> Result<(), Box<dyn std::error::Error>> {
    let known: Vec<Value> = include_str!("../known-diffs.jsonl")
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    let mut used = std::collections::HashSet::new();
    let mut failures = Vec::new();
    let mut count = 0;
    for line in include_str!("../cases.jsonl").lines() {
        let case: Value = serde_json::from_str(line)?;
        let input = case["args"][0].as_str().ok_or("input")?;
        let actual = match music_app::port::app_case(input.into()) {
            Ok(v) => json!({"ok":v}),
            Err(e) => json!({"error":e}),
        };
        let expected = if case.get("error").is_some() {
            json!({"error":case["error"]})
        } else {
            json!({"ok":case["ok"]})
        };
        let expected = if let Some((index, diff)) = known
            .iter()
            .enumerate()
            .find(|(_, d)| d["fn"] == case["fn"] && d["args"] == case["args"])
        {
            assert_ne!(actual, expected, "stale authorized difference");
            used.insert(index);
            diff["actual"].clone()
        } else {
            expected
        };
        if actual != expected {
            failures.push(format!(
                "case {count} {input}\nGo {expected}\nRust {actual}"
            ));
        }
        count += 1;
    }
    assert!(count >= 480);
    assert_eq!(used.len(), known.len(), "unused authorized differences");
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures
            .iter()
            .take(4)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    Ok(())
}
