use super::*;

fn begin(state: &Restart, labels: &[&str]) -> u64 {
    state
        .begin(labels.iter().map(|label| label.to_string()).collect())
        .unwrap()
}

#[test]
fn restart_requires_each_windows_receipt_and_approval_in_order() {
    let state = Restart::default();
    let id = begin(&state, &["main", "window-2"]);
    assert!(!state.reply("main", id, Reply::Approved));
    assert!(!state.reply("window-2", id, Reply::Received));
    assert!(state.reply("main", id, Reply::Received));
    assert!(state.reply("main", id, Reply::Approved));
    assert!(state.activity("main").is_err());
    assert!(state.reply("window-2", id, Reply::Received));
    assert!(state.reply("window-2", id, Reply::Cancelled));
    assert!(state.commit(id).is_err());
    state.clear(id);
    assert!(state.activity("main").is_ok());
    let next = begin(&state, &["main"]);
    assert!(!state.reply("main", id, Reply::Cancelled));
    assert!(state.reply("main", next, Reply::Received));
    assert!(state.reply("main", next, Reply::Approved));
    state.commit(next).unwrap();
    assert!(state.commit(next).is_err());
    assert!(state.activity("new").is_err());
}

#[test]
fn replacement_or_active_work_stops_install_even_after_last_approval() {
    let state = Restart::default();
    let id = begin(&state, &["main"]);
    state.reply("main", id, Reply::Received);
    let job = state.activity("main").unwrap();
    state.reply("main", id, Reply::Approved);
    drop(job);
    assert!(state.commit(id).is_err());
    state.clear(id);
    let id = begin(&state, &["main"]);
    state.reply("main", id, Reply::Received);
    state.reply("main", id, Reply::Approved);
    state.window_gone("main");
    assert!(state.commit(id).is_err());
}

#[test]
fn bounded_receipt_and_liveness_keep_a_responsive_decision_open_indefinitely() {
    let state = Restart::default();
    let id = begin(&state, &["main"]);
    let now = Instant::now() + Duration::from_secs(3 * 60 * 60);
    {
        let inner = state.lock();
        assert!(Restart::check(inner.attempt.as_ref().unwrap(), now).is_err());
    }
    state.reply("main", id, Reply::Received);
    let mut inner = state.lock();
    let attempt = inner.attempt.as_mut().unwrap();
    assert!(Restart::check(attempt, now).is_err());
    attempt.seen.insert("main".into(), now);
    assert!(Restart::check(attempt, now).is_ok());
}

#[test]
fn an_approved_window_can_invalidate_its_saved_snapshot() {
    let state = Restart::default();
    let id = begin(&state, &["main", "window-2"]);
    state.reply("main", id, Reply::Received);
    state.reply("main", id, Reply::Approved);
    state.reply("window-2", id, Reply::Received);
    assert!(state.reply(
        "main",
        id,
        Reply::Blocked {
            message: "The draft changed".into()
        }
    ));
    assert!(!state.reply("window-2", id, Reply::Approved));
    assert!(state.commit(id).unwrap_err().contains("main"));
}
