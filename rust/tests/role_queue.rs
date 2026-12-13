use serde_json::json;
use std::sync::Arc;
use tower::features::mailman;

#[test]
fn a_role_notice_held_over_the_weekend_is_queued_once_however_many_times_it_is_sent() {
    let _sb = tower::testkit::sandbox();
    let _guard = tower::testkit::fresh();
    mailman::test_hooks::set_env(Some(mailman::Env { primary: Arc::new(|| false), ..mailman::Env::stub() }));
    let start = || json!({ "kind": "role", "role": "orchestrator", "ids": ["role-orchestrator"], "text": "Aviso del tablero: arranca la orquestadora." });
    for _ in 0..5 {
        mailman::test_hooks::queue_role(start());
    }
    assert_eq!(mailman::test_hooks::queued_roles(), 1);
    mailman::test_hooks::queue_role(json!({ "kind": "role", "role": "orchestrator", "ids": ["role-orchestrator"], "text": "otro aviso" }));
    mailman::test_hooks::queue_role(json!({ "kind": "role", "role": "reporter", "ids": ["role-reporter"], "text": "Aviso del tablero: arranca la orquestadora." }));
    assert_eq!(mailman::test_hooks::queued_roles(), 3);
    mailman::test_hooks::set_env(None);
}
