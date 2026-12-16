use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn entry<T>(generation: u64, token: &str, actions: &[&str], toast: T) -> ActiveEntry<T> {
    ActiveEntry {
        generation,
        token: token.into(),
        actions: actions.iter().map(|id| (*id).into()).collect(),
        toast,
    }
}

fn temp_store(name: &str) -> (PathBuf, TokenStore) {
    let dir = std::env::temp_dir().join(format!(
        "aqua-toast-token-store-test-{}-{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let path = dir.join("test.tokens");
    (dir, TokenStore::new(path))
}

#[test]
fn activation_claim_is_single_use_and_rejects_replaced_or_withdrawn_generations() {
    let active = Arc::new(Mutex::new(HashMap::from([(
        "thread".into(),
        entry(2, "tok-2", &[], "current"),
    )])));
    assert!(!remove_current(&active, "thread", 1));
    assert!(remove_current(&active, "thread", 2));
    assert!(!remove_current(&active, "thread", 2));
    assert!(!remove_current(&active, "missing", 3));
}

#[test]
fn completed_notification_is_released_after_the_registry_lock() {
    struct Payload {
        registry: std::sync::Weak<Mutex<HashMap<String, ActiveEntry<Payload>>>>,
        released: Arc<AtomicUsize>,
    }
    impl Drop for Payload {
        fn drop(&mut self) {
            assert!(self.registry.upgrade().unwrap().try_lock().is_ok());
            self.released.fetch_add(1, Ordering::SeqCst);
        }
    }
    let active = Arc::new(Mutex::new(HashMap::new()));
    let released = Arc::new(AtomicUsize::new(0));
    active.lock().unwrap().insert(
        "thread".into(),
        entry(
            4,
            "tok-4",
            &["open"],
            Payload {
                registry: Arc::downgrade(&active),
                released: released.clone(),
            },
        ),
    );
    assert!(remove_current(&active, "thread", 4));
    assert_eq!(released.load(Ordering::SeqCst), 1);

    active.lock().unwrap().insert(
        "thread-claim".into(),
        entry(
            5,
            "tok-5",
            &["open"],
            Payload {
                registry: Arc::downgrade(&active),
                released: released.clone(),
            },
        ),
    );
    assert!(claim_activation(
        &active,
        "thread-claim",
        "tok-5",
        Some("open")
    ));
    assert_eq!(released.load(Ordering::SeqCst), 2);
}

#[test]
fn generate_token_produces_distinct_128_bit_hex_tokens() {
    let first = generate_token().unwrap();
    let second = generate_token().unwrap();
    assert_eq!(first.len(), 32);
    assert_eq!(second.len(), 32);
    assert!(first.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(second.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_ne!(first, second);
}

#[test]
fn constant_time_eq_matches_identical_and_rejects_different_bytes() {
    assert!(constant_time_eq(b"abcdef0123456789", b"abcdef0123456789"));
    assert!(!constant_time_eq(b"abcdef0123456789", b"abcdef0123456788"));
    assert!(!constant_time_eq(b"abcdef", b"abcdef0"));
    assert!(!constant_time_eq(b"", b"a"));
    assert!(constant_time_eq(b"", b""));
}

#[test]
fn warm_claim_requires_valid_token_and_registered_action_and_rejects_replay() {
    let active = Arc::new(Mutex::new(HashMap::from([
        (
            "thread-1".into(),
            entry(1, "secret-token-1", &["approve", "open"], "toast-1"),
        ),
        (
            "thread-2".into(),
            entry(2, "secret-token-2", &[], "toast-2"),
        ),
    ])));

    // Forged tag is rejected.
    assert!(!claim_activation(
        &active,
        "forged-tag",
        "secret-token-1",
        None
    ));
    // Wrong token is rejected and does NOT consume the legitimate entry.
    assert!(!claim_activation(
        &active,
        "thread-1",
        "wrong-token-00",
        Some("approve")
    ));
    // Unknown action_id is rejected and does NOT consume the legitimate entry.
    assert!(!claim_activation(
        &active,
        "thread-1",
        "secret-token-1",
        Some("delete-all")
    ));
    assert!(!claim_activation(
        &active,
        "thread-2",
        "secret-token-2",
        Some("approve")
    ));

    // Valid token + registered action succeeds once; replay is rejected.
    assert!(claim_activation(
        &active,
        "thread-1",
        "secret-token-1",
        Some("approve")
    ));
    assert!(!claim_activation(
        &active,
        "thread-1",
        "secret-token-1",
        Some("approve")
    ));
    assert!(!claim_activation(
        &active,
        "thread-1",
        "secret-token-1",
        None
    ));

    // Valid token + body click (action_id = None) succeeds once; replay is rejected.
    assert!(claim_activation(
        &active,
        "thread-2",
        "secret-token-2",
        None
    ));
    assert!(!claim_activation(
        &active,
        "thread-2",
        "secret-token-2",
        None
    ));
}

#[test]
fn duplicate_delivery_between_winrt_and_protocol_claims_at_most_once() {
    let active = Arc::new(Mutex::new(HashMap::from([
        (
            "winrt-first".into(),
            entry(1, "tok-a", &["open"], "toast-a"),
        ),
        (
            "protocol-first".into(),
            entry(2, "tok-b", &["open"], "toast-b"),
        ),
    ])));

    assert!(remove_current(&active, "winrt-first", 1));
    assert!(!claim_activation(
        &active,
        "winrt-first",
        "tok-a",
        Some("open")
    ));

    assert!(claim_activation(
        &active,
        "protocol-first",
        "tok-b",
        Some("open")
    ));
    assert!(!remove_current(&active, "protocol-first", 2));
}

#[test]
fn persisted_token_store_authenticates_cold_launch_and_rejects_forgery_replay_and_expiry() {
    let (dir, store) = temp_store("cold-launch");
    let actions: HashSet<String> = ["approve".into(), "open\twith\nspecial,chars".into()].into();
    let tag = "host/thread\t1\nline";

    store.record(tag, "tok-1", &actions, 1_000, 60).unwrap();

    // Forged tag, wrong token, and unknown action are all rejected without consuming.
    assert!(!store.verify_and_consume("forged-tag", "tok-1", None, 1_010));
    assert!(!store.verify_and_consume(tag, "wrong", Some("approve"), 1_010));
    assert!(!store.verify_and_consume(tag, "tok-1", Some("unknown"), 1_010));

    // Valid token + registered action succeeds once and consumes the token.
    assert!(store.verify_and_consume(tag, "tok-1", Some("open\twith\nspecial,chars"), 1_010));
    // Replay is rejected.
    assert!(!store.verify_and_consume(tag, "tok-1", Some("open\twith\nspecial,chars"), 1_010));
    assert!(!store.path().exists());

    // Overwrite replaces the old token and cleans up expired entries.
    store
        .record("expired-tag", "tok-exp", &HashSet::new(), 1_000, 10)
        .unwrap();
    store.record(tag, "tok-old", &actions, 1_000, 60).unwrap();
    store
        .record(tag, "tok-new", &HashSet::new(), 1_020, 60)
        .unwrap();

    assert!(!store.verify_and_consume("expired-tag", "tok-exp", None, 1_020));
    assert!(!store.verify_and_consume(tag, "tok-old", None, 1_025));
    // Old action is no longer registered after overwrite.
    assert!(!store.verify_and_consume(tag, "tok-new", Some("approve"), 1_025));
    // Expired at exact boundary (expires_at == 1_080 <= now).
    assert!(!store.verify_and_consume(tag, "tok-new", None, 1_080));
    assert!(!store.path().exists());

    // Withdraw removes the persisted token.
    store
        .record(tag, "tok-withdraw", &actions, 2_000, 60)
        .unwrap();
    store.remove_tag(tag, 2_010).unwrap();
    assert!(!store.verify_and_consume(tag, "tok-withdraw", None, 2_015));
    assert!(!store.path().exists());

    // Filename derivation never allows path traversal.
    let hostile = store_filename("../../etc/passwd");
    assert!(!hostile.contains('/'));
    assert!(!hostile.contains('\\'));
    assert!(!hostile.contains(".."));
    assert!(hostile.ends_with(".tokens"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn concurrent_cold_activations_claim_a_token_once() {
    let (dir, store) = temp_store("concurrent");
    store
        .record("thread", "secret", &HashSet::new(), 1, 30)
        .unwrap();
    let results = std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| store.verify_and_consume("thread", "secret", None, 2)))
            .collect();
        jobs.into_iter()
            .filter_map(|job| job.join().unwrap().then_some(()))
            .count()
    });
    assert_eq!(results, 1);
    fs::remove_dir_all(dir).unwrap();
}
