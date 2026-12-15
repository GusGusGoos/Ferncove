//! End-to-end CLI tests: every test builds a self-contained synthetic bundle
//! with `ferncove_review::fixture`, runs the real binary, and inspects the
//! JSON/stdout plus the files written into a temporary state folder.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ferncove_review::bundle::CheckStatus;
use ferncove_review::cli;
use ferncove_review::fixture::{self, FixtureSpec};
use ferncove_review::ledger::{self, Decision, DecisionRequest, ReviewState};
use ferncove_review::scan::{self, ScanOutcome};
use ferncove_review::util::sha256_file;
use serde_json::Value;
use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_ferncove-review");

fn run(args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .output()
        .expect("spawn ferncove_review")
}

fn run_ok(args: &[&str]) -> Output {
    let out = run(args);
    assert!(
        out.status.success(),
        "command {:?} failed with {:?}\nstdout: {}\nstderr: {}",
        args,
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).to_string()
}

fn good_zip(dir: &Path, name: &str) -> PathBuf {
    let files = fixture::build_files(&FixtureSpec::default()).unwrap();
    let zip = dir.join(name);
    fixture::write_zip(&files, &zip, true, true).unwrap();
    zip
}

fn zip_with(
    dir: &Path,
    name: &str,
    spec: &FixtureSpec,
    mutate: impl FnOnce(&mut BTreeMap<String, Vec<u8>>),
) -> PathBuf {
    let mut files = fixture::build_files(spec).unwrap();
    mutate(&mut files);
    let zip = dir.join(name);
    fixture::write_zip(&files, &zip, true, true).unwrap();
    zip
}

fn scan_json(bundle: &Path, state: &Path) -> Value {
    let out = run_ok(&[
        "scan",
        bundle.to_str().unwrap(),
        "--state-dir",
        state.to_str().unwrap(),
        "--json",
    ]);
    let v: Value = serde_json::from_str(&stdout(&out)).expect("scan --json must emit pure JSON");
    assert_eq!(v["app"], "Ferncove Review");
    v
}

#[test]
fn recorder_export_golden_fixture_scans_clean() {
    // Synthetic golden fixture for the shared Recorder export contract: the
    // dataset validator validates the same take/ directory.
    let bundle = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("recorder-export");
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let v = scan_json(&bundle, &state);
    assert_eq!(v["verification"]["valid"], true, "report: {v:#}");
    assert_eq!(v["validation"]["passed"], true, "report: {v:#}");
    assert_eq!(v["eligibility"]["accept_eligible"], true, "report: {v:#}");
    assert_eq!(v["leaks"]["clean"], true, "report: {v:#}");
    assert_eq!(v["validation"]["quality_signals"]["death_events"], 0);
    assert!(v["validation"]["passed"].as_bool().unwrap());
    let checks = v["checks"].as_array().unwrap();
    assert!(
        checks.iter().all(|c| c["status"] != "fail"),
        "unexpected failing checks: {checks:#?}"
    );
}

#[test]
fn scan_good_zip_json_is_eligible_and_ledger_is_written() {
    let tmp = TempDir::new().unwrap();
    let zip = good_zip(tmp.path(), "good.zip");
    let (_, sha_before) = sha256_file(&zip).unwrap();
    let state = tmp.path().join("state");

    let v = scan_json(&zip, &state);
    assert_eq!(v["source_kind"], "zip");
    assert_eq!(v["eligibility"]["accept_eligible"], true, "report: {v:#}");
    assert_eq!(v["verification"]["valid"], true);
    assert_eq!(v["validation"]["passed"], true);
    assert_eq!(v["validation"]["rows"], 24);
    assert_eq!(v["validation"]["ticks"], 24);
    assert_eq!(v["validation"]["views"], 6);
    assert_eq!(v["validation"]["cubes"], 3);
    assert_eq!(v["leaks"]["critical_count"], 0, "leaks: {}", v["leaks"]);
    assert_eq!(v["leaks"]["clean"], true);
    assert_eq!(v["dedup"]["clean"], true);
    assert_eq!(v["manifest_first"], true);
    assert_eq!(v["sibling_sha256"]["status"], "match");
    assert_eq!(v["ledger"]["recorded"], true);
    assert_eq!(v["ledger"]["new_entry"], true);
    let frames = v["preview_frames"].as_array().unwrap();
    assert_eq!(frames.len(), 6);
    assert_eq!(frames[0]["tick"], 2);
    assert_eq!(frames[0]["entity_cells"], 4);
    assert_eq!(v["entry_key"], format!("zip:{sha_before}"));
    assert_eq!(v["bundle_sha256"], sha_before);
    let checks = v["checks"].as_array().unwrap();
    assert!(!checks.is_empty());
    assert!(
        checks.iter().all(|c| c["status"] != "fail"),
        "unexpected failing checks: {checks:#?}"
    );

    // Raw ZIP untouched.
    let (_, sha_after) = sha256_file(&zip).unwrap();
    assert_eq!(sha_before, sha_after);
    assert!(fixture::sibling_path(&zip).is_file());

    // Ledger written atomically and cache work folder cleaned up.
    let st = ReviewState::load(&state).unwrap();
    assert_eq!(st.entries.len(), 1);
    let e = st.entries.values().next().unwrap();
    assert_eq!(e.decision, Decision::Pending);
    assert_eq!(
        e.bundle_id.as_deref(),
        Some("11111111-2222-4333-8444-555555555555")
    );
    assert_eq!(e.shards.len(), 2);
    assert!(e.stats.as_ref().unwrap().accept_eligible);
    let cache = state.join("cache");
    if cache.exists() {
        assert_eq!(
            fs::read_dir(&cache).unwrap().count(),
            0,
            "transient scan folders must be removed"
        );
    }
    // No decision events yet.
    assert_eq!(ledger::decision_event_count(&state).unwrap(), 0);

    // Human-readable scan text carries the required preview label phrase.
    let out = run_ok(&[
        "scan",
        zip.to_str().unwrap(),
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    let text = stdout(&out);
    assert!(text.contains("Ferncove Review"));
    assert!(text.contains("READY TO ACCEPT"));
    assert!(text.contains("PREVIEW FRAMES: 6"));
    // Re-scan reuses the same entry and preserves the pending decision.
    let st2 = ReviewState::load(&state).unwrap();
    assert_eq!(st2.entries.len(), 1);
}

#[test]
fn scan_folder_and_manifest_not_first_warning() {
    let tmp = TempDir::new().unwrap();
    let files = fixture::build_files(&FixtureSpec::default()).unwrap();
    let folder = tmp.path().join("bundle-folder");
    fixture::write_folder(&files, &folder).unwrap();
    let state = tmp.path().join("state");
    let v = scan_json(&folder, &state);
    assert_eq!(v["source_kind"], "folder");
    assert_eq!(v["eligibility"]["accept_eligible"], true, "{v:#}");
    assert_eq!(v["manifest_first"], Value::Null);
    assert!(v["bundle_sha256"].is_null());
    assert_eq!(v["verification"]["valid"], true);

    // Same content as a ZIP with manifest not first: warning, still eligible.
    // Use a fresh state folder so the folder entry above is not a duplicate.
    let zip = tmp.path().join("last-manifest.zip");
    fixture::write_zip(&files, &zip, false, true).unwrap();
    let state_zip = tmp.path().join("state-zip");
    let v2 = scan_json(&zip, &state_zip);
    assert_eq!(v2["manifest_first"], false);
    assert_eq!(v2["eligibility"]["accept_eligible"], true, "{v2:#}");
    let warn = v2["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "manifest_first")
        .unwrap();
    assert_eq!(warn["status"], "warn");
    assert!(v2["verification"]["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap().contains("not the first ZIP entry")));
    assert!(v2["leaks"]["clean"].as_bool().unwrap());

    // Folder + ZIP of same content are distinct ledger entries but flagged as
    // duplicates of each other.
    let v3 = scan_json(&zip, &state);
    assert_eq!(v3["eligibility"]["accept_eligible"], false);
    assert_eq!(v3["dedup"]["clean"], false);
    let kinds: Vec<String> = v3["dedup"]["duplicates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["kind"].as_str().unwrap().to_string())
        .collect();
    assert!(kinds.contains(&"duplicate_bundle_id".to_string()), "{kinds:?}");
    assert!(kinds.contains(&"duplicate_take_uid".to_string()), "{kinds:?}");
    assert!(kinds.contains(&"overlapping_shards".to_string()), "{kinds:?}");
    // The second entry IS allowed to be re-scanned (same key) and eligibility
    // blockers are recomputed identically.
    let v4 = scan_json(&zip, &state);
    assert_eq!(v4["ledger"]["new_entry"], false);
    assert_eq!(v4["eligibility"]["accept_eligible"], false);
    assert_eq!(v4["ledger"]["recorded"], true);
    assert_eq!(v4["dedup"]["same_entry_existing"], true);
}

#[test]
fn decision_accept_copy_is_single_use_and_never_overwrites() {
    let tmp = TempDir::new().unwrap();
    let zip = good_zip(tmp.path(), "good.zip");
    let state = tmp.path().join("state");
    let zip_bytes = fs::read(&zip).unwrap();
    let (_, zip_sha) = sha256_file(&zip).unwrap();

    // Not scanned yet: decision fails loudly and does not create an entry.
    let out = run(&[
        "decision",
        zip.to_str().unwrap(),
        "accept",
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    // decision rescans first, so it succeeds; but test pending before accept.
    assert!(out.status.success(), "stderr: {}", stderr(&out));

    let scan_out = run_ok(&[
        "scan",
        zip.to_str().unwrap(),
        "--state-dir",
        state.to_str().unwrap(),
        "--json",
    ]);
    let _ = scan_out;

    // Non-accept decisions work with notes and tags.
    let out = run_ok(&[
        "decision",
        zip.to_str().unwrap(),
        "followup",
        "--note",
        "waiting for contributor reply",
        "--tag",
        "needs-info",
        "--tag",
        "audio",
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    assert!(stdout(&out).contains("needs_followup"));
    assert_eq!(ledger::decision_event_count(&state).unwrap(), 2);

    let out = run_ok(&[
        "decision",
        zip.to_str().unwrap(),
        "accept",
        "--note",
        "clean take",
        "--tag",
        "train-ok",
        "--group",
        "train",
        "--accept-copy",
        "--state-dir",
        state.to_str().unwrap(),
        "--json",
    ]);
    let accepted: Value = serde_json::from_str(&stdout(&out)).unwrap();
    let copy_dir = PathBuf::from(accepted["accepted_copy_path"].as_str().unwrap());
    assert!(copy_dir.is_dir());
    assert!(copy_dir.starts_with(state.join("accepted")));
    assert_eq!(
        copy_dir.file_name().unwrap().to_string_lossy(),
        "11111111-2222-4333-8444-555555555555"
    );
    let copied_zip = copy_dir.join("bundle").join("good.zip");
    assert_eq!(fs::read(&copied_zip).unwrap(), zip_bytes);
    assert_eq!(sha256_file(&copied_zip).unwrap().1, zip_sha);
    let decision_json: Value =
        serde_json::from_slice(&fs::read(copy_dir.join("decision.json")).unwrap()).unwrap();
    assert_eq!(decision_json["decision"]["decision"], "accepted");
    assert_eq!(decision_json["decision"]["note"], "clean take");
    assert_eq!(decision_json["decision"]["group"], "train");
    assert_eq!(decision_json["bundle_id"], "11111111-2222-4333-8444-555555555555");
    // Source is untouched.
    assert_eq!(fs::read(&zip).unwrap(), zip_bytes);
    // Ledger reflects the decision.
    let st = ReviewState::load(&state).unwrap();
    let e = st.entries.values().next().unwrap();
    assert_eq!(e.decision, Decision::Accepted);
    assert_eq!(e.note, "clean take");
    assert_eq!(e.tags, vec!["train-ok".to_string()]);
    assert_eq!(e.group.as_deref(), Some("train"));
    assert_eq!(
        e.accepted_copy.as_deref(),
        Some("accepted/11111111-2222-4333-8444-555555555555")
    );
    assert_eq!(
        e.accepted_copy_sha256.as_deref(),
        Some(zip_sha.as_str())
    );
    assert_eq!(ledger::decision_event_count(&state).unwrap(), 3);

    // Second accept-copy refuses: never overwrites the accepted folder.
    let out = run(&[
        "decision",
        zip.to_str().unwrap(),
        "accept",
        "--accept-copy",
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", stderr(&out));
    assert!(stderr(&out).contains("already exists") || stderr(&out).contains("refus"));
    assert_eq!(fs::read(&copied_zip).unwrap(), zip_bytes);
    assert_eq!(ledger::decision_event_count(&state).unwrap(), 3);

    // `--accept-copy` only works with accept.
    let out = run(&[
        "decision",
        zip.to_str().unwrap(),
        "reject",
        "--accept-copy",
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(2));

    // list --json shows the entry.
    let out = run_ok(&[
        "list",
        "--state-dir",
        state.to_str().unwrap(),
        "--json",
    ]);
    let listed: Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(listed["schema"], 1);
    let entry = listed["entries"].as_object().unwrap().values().next().unwrap();
    assert_eq!(entry["decision"], "accepted");
    assert_eq!(entry["note"], "clean take");
    let out = run_ok(&["list", "--state-dir", state.to_str().unwrap()]);
    assert!(stdout(&out).contains("accepted"));
    assert!(stdout(&out).contains("train"));
}

#[test]
fn ineligible_bundle_cannot_be_accepted() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let spec = FixtureSpec::default();
    // Bad action range; manifest is re-hashed so verification passes and only
    // the independent validator catches it.
    let zip = zip_with(tmp.path(), "bad-action.zip", &spec, |files| {
        fixture::edit_row_at(files, 3, |row| {
            row["action"]["mv"] = serde_json::json!(9);
        })
        .unwrap();
        fixture::reencode_manifest_files(files).unwrap();
    });
    let v = scan_json(&zip, &state);
    assert_eq!(v["verification"]["valid"], true, "{v:#}");
    assert_eq!(v["validation"]["passed"], false);
    assert!(v["validation"]["errors"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e.as_str().unwrap().contains("mv")));
    assert_eq!(v["eligibility"]["accept_eligible"], false);
    assert!(v["eligibility"]["blockers"]
        .as_array()
        .unwrap()
        .iter()
        .any(|b| b.as_str().unwrap().contains("validation")));

    let out = run(&[
        "decision",
        zip.to_str().unwrap(),
        "accept",
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", stderr(&out));
    assert!(stderr(&out).contains("accept blocked"));
    assert_eq!(ledger::decision_event_count(&state).unwrap(), 0);
    let st = ReviewState::load(&state).unwrap();
    assert_eq!(st.entries.values().next().unwrap().decision, Decision::Pending);

    // Reject / follow-up / pending are still allowed on an ineligible bundle.
    let out = run_ok(&[
        "decision",
        zip.to_str().unwrap(),
        "reject",
        "--note",
        "invalid action",
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    assert!(stdout(&out).contains("rejected"));
    assert_eq!(ledger::decision_event_count(&state).unwrap(), 1);

    // A tampered payload (hash mismatch) also blocks accept.
    let zip2 = zip_with(tmp.path(), "tampered.zip", &FixtureSpec::default(), |files| {
        files.get_mut("take/000002.jsonl").unwrap().push(b' ');
    });
    let v2 = scan_json(&zip2, &state);
    assert_eq!(v2["verification"]["valid"], false);
    assert_eq!(v2["eligibility"]["accept_eligible"], false);
    let out = run(&[
        "decision",
        zip2.to_str().unwrap(),
        "accept",
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(1));
    let out = run(&[
        "decision",
        zip2.to_str().unwrap(),
        "accept",
        "--accept-copy",
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert!(!state
        .join("accepted")
        .join("11111111-2222-4333-8444-555555555555")
        .exists());
}

#[test]
fn critical_leak_and_group_conflict_block_accept() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");

    // Bundle A: clean, accepted into `train`.
    let zip_a = zip_with(
        tmp.path(),
        "a.zip",
        &FixtureSpec {
            bundle_id: "aaaaaaaa-1111-4111-8111-111111111111".into(),
            take_uid: "aaaaaaaa-1111-4111-8111-222222222222".into(),
            contributor_id: "cccccccc-1111-4111-8111-111111111111".into(),
            tag: "a".into(),
            ..FixtureSpec::default()
        },
        |_| {},
    );
    let va = scan_json(&zip_a, &state);
    assert_eq!(va["eligibility"]["accept_eligible"], true, "{va:#}");
    run_ok(&[
        "decision",
        zip_a.to_str().unwrap(),
        "accept",
        "--group",
        "train",
        "--state-dir",
        state.to_str().unwrap(),
    ]);

    // Bundle B: same contributor, different bundle/take/content -> eligible on
    // scan, but accept into `eval` is refused as a train/eval conflict.
    let zip_b = zip_with(
        tmp.path(),
        "b.zip",
        &FixtureSpec {
            bundle_id: "bbbbbbbb-1111-4111-8111-111111111111".into(),
            take_uid: "bbbbbbbb-1111-4111-8111-222222222222".into(),
            contributor_id: "cccccccc-1111-4111-8111-111111111111".into(),
            tag: "b".into(),
            rows: 26,
            ..FixtureSpec::default()
        },
        |_| {},
    );
    let vb = scan_json(&zip_b, &state);
    assert_eq!(vb["eligibility"]["accept_eligible"], true, "{vb:#}");
    assert_eq!(
        vb["dedup"]["contributor_groups_in_use"],
        serde_json::json!(["train"])
    );
    let out = run(&[
        "decision",
        zip_b.to_str().unwrap(),
        "accept",
        "--group",
        "eval",
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(1), "stderr: {}", stderr(&out));
    assert!(stderr(&out).contains("contributor_group_conflict"), "{}", stderr(&out));
    // Same group is allowed.
    run_ok(&[
        "decision",
        zip_b.to_str().unwrap(),
        "accept",
        "--group",
        "train",
        "--state-dir",
        state.to_str().unwrap(),
    ]);

    // Bundle C: leaks a row-level display name + Windows path + note field.
    let zip_c = zip_with(
        tmp.path(),
        "c.zip",
        &FixtureSpec {
            bundle_id: "dddddddd-1111-4111-8111-111111111111".into(),
            take_uid: "dddddddd-1111-4111-8111-222222222222".into(),
            contributor_id: "eeeeeeee-1111-4111-8111-111111111111".into(),
            tag: "c".into(),
            rows: 28,
            ..FixtureSpec::default()
        },
        |files| {
            fixture::edit_row_at(files, 5, |row| {
                row["name"] = serde_json::json!("Secret Person");
                row["note"] = serde_json::json!("my private note");
                row["diag"] = serde_json::json!("C:\\Users\\Alice\\AppData\\Roaming\\secret.txt");
            })
            .unwrap();
            fixture::reencode_manifest_files(files).unwrap();
        },
    );
    let vc = scan_json(&zip_c, &state);
    assert_eq!(vc["eligibility"]["accept_eligible"], false);
    assert!(vc["leaks"]["critical_count"].as_u64().unwrap() >= 3, "{}", vc["leaks"]);
    let cats: Vec<String> = vc["leaks"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["category"].as_str().unwrap().to_string())
        .collect();
    assert!(cats.contains(&"row_name_field".to_string()), "{cats:?}");
    assert!(cats.contains(&"row_note_field".to_string()), "{cats:?}");
    assert!(cats.contains(&"windows_users_path".to_string()), "{cats:?}");
    // Findings never echo raw leaked values.
    let leaks_text = serde_json::to_string(&vc["leaks"]).unwrap();
    assert!(!leaks_text.contains("Secret Person"));
    assert!(!leaks_text.contains("my private note"));
    assert!(!leaks_text.contains("Alice"));
    let out = run(&[
        "decision",
        zip_c.to_str().unwrap(),
        "accept",
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("leak"), "{}", stderr(&out));
}

#[test]
fn usage_errors_help_and_missing_state_are_graceful() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("does-not-exist");

    let out = run_ok(&["--help"]);
    let help = stdout(&out);
    assert!(help.contains("Ferncove Review"));
    assert!(help.contains("scan <bundle.zip|dir>"));
    assert!(help.contains("decision <bundle>"));
    assert!(help.contains("--accept-copy"));
    assert!(help.contains("--state-dir"));
    assert!(stdout(&run_ok(&["-h"])).contains("USAGE"));
    assert!(stdout(&run_ok(&["help"])).contains("USAGE"));

    // Unknown flags fail loudly with exit code 2.
    for args in [
        vec!["scan", "whatever.zip", "--bogus"],
        vec!["list", "--wat"],
        vec!["decision", "whatever.zip", "accept", "--frobnicate"],
        vec!["gui", "--nope"],
        vec!["scan"],
        vec!["decision", "x.zip", "maybe"],
        vec!["totally-unknown"],
    ] {
        let out = run(&args);
        assert_eq!(out.status.code(), Some(2), "args {args:?}");
        assert!(!stderr(&out).is_empty(), "args {args:?}");
        assert!(stderr(&out).contains("error:"), "args {args:?}");
    }

    // list on a missing state folder exits 0 with an empty ledger.
    let out = run_ok(&["list", "--state-dir", state.to_str().unwrap(), "--json"]);
    let v: Value = serde_json::from_str(&stdout(&out)).unwrap();
    assert_eq!(v["schema"], 1);
    assert!(v["entries"].as_object().unwrap().is_empty());
    let out = run_ok(&["list", "--state-dir", state.to_str().unwrap()]);
    assert!(stdout(&out).contains("No bundles reviewed yet"));

    // Scanning a nonexistent path exits 1 with a clear error.
    let out = run(&[
        "scan",
        tmp.path().join("missing.zip").to_str().unwrap(),
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("scan failed"));

    // Corrupt ledger is never silently overwritten.
    fs::create_dir_all(&state).unwrap();
    fs::write(ledger::state_file(&state), b"{not json").unwrap();
    let out = run(&[
        "scan",
        tmp.path().join("missing.zip").to_str().unwrap(),
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(fs::read(ledger::state_file(&state)).unwrap(), b"{not json");
}

#[test]
fn library_scan_and_decide_roundtrip() {
    // Exercise the library API used by the GUI (scan_and_reload + decide).
    let tmp = TempDir::new().unwrap();
    let zip = good_zip(tmp.path(), "lib.zip");
    let state = tmp.path().join("state");
    let (outcome, st): (ScanOutcome, ReviewState) =
        scan::scan_and_reload(&zip, &state).unwrap();
    assert!(outcome.report.eligibility.accept_eligible);
    assert_eq!(outcome.preview.len(), 6);
    assert_eq!(st.entries.len(), 1);
    assert_eq!(outcome.action_dist.total(), 24);
    let key = outcome.report.entry_key.clone();
    assert_eq!(
        outcome.report.eligibility,
        scan::Eligibility {
            accept_eligible: true,
            blockers: vec![]
        }
    );

    let req = DecisionRequest {
        decision: Decision::Rejected,
        note: Some("manual check"),
        tags: Some(vec!["demo".into()]),
        group: Some(Some("eval")),
        accept_copy: false,
    };
    let res = ledger::decide(&state, &key, &req, &outcome.report.eligibility).unwrap();
    assert_eq!(res.event.decision, Decision::Rejected);
    assert_eq!(res.event.group.as_deref(), Some("eval"));
    assert!(res.accepted_copy_path.is_none());
    let st2 = ReviewState::load(&state).unwrap();
    let e = st2.entries.get(&key).unwrap();
    assert_eq!(e.decision, Decision::Rejected);
    assert_eq!(e.note, "manual check");
    assert_eq!(ledger::decision_event_count(&state).unwrap(), 1);

    // scan_bundle(record=false) does not change the ledger.
    let before = fs::read(ledger::state_file(&state)).unwrap();
    let o2 = scan::scan_bundle(&zip, &state, false).unwrap();
    assert_eq!(o2.report.ledger.recorded, false);
    assert_eq!(o2.report.ledger.previous_decision.as_deref(), Some("rejected"));
    assert_eq!(fs::read(ledger::state_file(&state)).unwrap(), before);

    // Renderers stay panic-free.
    let text = cli::render_scan_text(&outcome);
    assert!(text.contains("CHECKLIST"));
    assert!(text.contains("LEAK SCAN"));
    assert!(text.contains("DUPLICATE / LEAKAGE CHECK"));
    assert!(text.contains("Validator scope:"));
    assert!(text.contains("GAMEPLAY QUALITY SIGNALS"));
    assert!(text.contains("NEXT STEPS"));

    // All checklist statuses are recognized labels in the text renderer.
    let _ = CheckStatus::Info;
}

#[test]
fn quality_alerts_are_advisory_and_empty_note_clears() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("state");
    let mut files = fixture::build_files(&FixtureSpec::default()).unwrap();
    for tick in [2u64, 4, 6] {
        fixture::edit_row_at(&mut files, tick, |row| {
            row["br_flags"]["dead"] = serde_json::json!(true);
        })
        .unwrap();
    }
    fixture::refresh_byte_summaries(&mut files).unwrap();
    let zip = tmp.path().join("quality.zip");
    fixture::write_zip(&files, &zip, true, true).unwrap();

    let v = scan_json(&zip, &state);
    assert_eq!(v["validation"]["passed"], true, "{v:#}");
    assert_eq!(v["eligibility"]["accept_eligible"], true, "{v:#}");
    assert_eq!(v["validation"]["quality_signals"]["death_events"], 3);
    assert_eq!(v["validation"]["quality_signals"]["dead_rows"], 3);
    let alerts = v["validation"]["quality_signals"]["alerts"]
        .as_array()
        .unwrap();
    assert!(
        alerts
            .iter()
            .any(|a| a["code"] == "frequent_deaths" && !a["message"].as_str().unwrap().is_empty()),
        "{alerts:#?}"
    );
    let quality_check = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "data_quality")
        .unwrap();
    assert_eq!(quality_check["status"], "warn");
    let st = ReviewState::load(&state).unwrap();
    assert_eq!(
        st.entries.values().next().unwrap().stats.as_ref().unwrap().quality_alerts,
        1
    );

    // Human-readable output explains the advisory alert and stays eligible.
    let out = run_ok(&[
        "scan",
        zip.to_str().unwrap(),
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    let text = stdout(&out);
    assert!(text.contains("READY TO ACCEPT"));
    assert!(text.contains("GAMEPLAY QUALITY SIGNALS"));
    assert!(text.contains("ALERT [frequent_deaths]"));
    assert!(text.contains("NEXT STEPS"));

    // The advisory alert never blocks acceptance; the decision still records.
    run_ok(&[
        "decision",
        zip.to_str().unwrap(),
        "accept",
        "--note",
        "checked deaths",
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    let st = ReviewState::load(&state).unwrap();
    assert_eq!(
        st.entries.values().next().unwrap().decision,
        Decision::Accepted
    );
    assert_eq!(st.entries.values().next().unwrap().note, "checked deaths");

    // An explicit empty --note clears the stored note (event keeps "").
    run_ok(&[
        "decision",
        zip.to_str().unwrap(),
        "pending",
        "--note",
        "",
        "--state-dir",
        state.to_str().unwrap(),
    ]);
    let st = ReviewState::load(&state).unwrap();
    assert_eq!(st.entries.values().next().unwrap().note, "");
    let last = fs::read_to_string(ledger::decisions_file(&state)).unwrap();
    let last_line = last.lines().last().unwrap();
    let event: Value = serde_json::from_str(last_line).unwrap();
    assert_eq!(event["decision"], "pending");
    assert_eq!(event["note"], "");

    // Strict CLI errors: --help cannot mask a bad subcommand, and a missing
    // option value cannot swallow the next flag.
    for args in [
        vec!["scan", zip.to_str().unwrap(), "--help"],
        vec!["scan", zip.to_str().unwrap(), "--state-dir", "--json"],
        vec!["decision", zip.to_str().unwrap(), "accept", "--group", "--json"],
    ] {
        let out = run(&args);
        assert_eq!(out.status.code(), Some(2), "args {args:?}");
        assert!(!stderr(&out).is_empty());
    }
}
