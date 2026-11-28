//! `claktory-account delete-account`: an account deleted on the box, as
//! its owner's Delete account deletes it, for one whose emails can't be
//! read any more.

use std::process::Output;

use claktory_account::protocol::*;
use serde_json::json;

use crate::analytics::{check_in, period, start_located, usage};
use crate::support::*;

fn delete_account(instance: &Instance, args: &[&str]) -> Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_claktory-account"))
        .arg("delete-account")
        .arg("--db")
        .arg(&instance.db)
        .args(args)
        .output()
        .expect("ran")
}

fn count(instance: &Instance, sql: &str) -> i64 {
    rusqlite::Connection::open(&instance.db).expect("the database").query_row(sql, [], |row| row.get(0)).expect("a count")
}

fn said(output: &Output) -> (bool, String, String) {
    (output.status.success(), String::from_utf8_lossy(&output.stdout).into_owned(), String::from_utf8_lossy(&output.stderr).into_owned())
}

#[tokio::test]
async fn an_account_deleted_on_the_box_goes_as_with_delete_account_and_only_when_confirmed() {
    let instance = start_located().await;
    let mut claktory = Claktory::new("203.0.113.50");
    let account = instance.sign_in(&mut claktory, "matt@example.com", "Mac mini").await.account_id;
    let phone = Device::new("192.0.2.80");
    instance.sign_in_device(&phone, "matt@example.com", "Matt's iPhone").await;
    let body = check_in(vec![period("period-0000000000000050", instance.now(), vec![usage("claude-opus-4-8", 7000, 0)])]);
    assert_eq!(instance.signed(&claktory, "POST", "/v1/check-in", &body, None).await.status, 200);
    let mut other = Claktory::new("198.51.100.60");
    instance.sign_in(&mut other, "ana@example.com", "Ana's Mac").await;
    let before: PublicStats = instance.send("GET", "/v1/stats/public", Vec::new(), &[]).await.json();
    assert!(before.tokens_total > 0 && before.claktories == 2, "{before:?}");
    let accounts = || count(&instance, "SELECT count(*) FROM accounts");

    // No account has it: refused, and said so.
    let (ok, out, err) = said(&delete_account(&instance, &["--email", "nobody@example.com", "--confirm", "nobody@example.com"]));
    assert!(!ok && out.is_empty() && err.contains("no account has that email"), "{err}");
    // Not confirmed, or confirmed with another address: nothing happens.
    for confirm in [&["--email", "matt@example.com"][..], &["--email", "matt@example.com", "--confirm", "ana@example.com"]] {
        let (ok, out, err) = said(&delete_account(&instance, confirm));
        assert!(!ok && out.is_empty() && err.contains("--confirm must repeat the email"), "{err}");
    }
    // A dry run counts and changes nothing.
    let (ok, out, _) = said(&delete_account(&instance, &["--email", "matt@example.com", "--dry-run"]));
    assert!(ok);
    assert_eq!(out, "Accounts: 1\nClaktories: 1\nDevices: 1\nDry run: nothing deleted.\n");
    assert_eq!(accounts(), 2);

    // The address as written at sign-in, normalized the same way.
    let (ok, out, err) = said(&delete_account(&instance, &["--email", " Matt@Example.com", "--confirm", " Matt@Example.com"]));
    assert!(ok, "{err}");
    assert_eq!(out, "Accounts: 1\nClaktories: 1\nDevices: 1\nDeleted. Its user-level apps are queued to forget it.\n");
    assert!(!(out + &err).to_lowercase().contains("matt@example.com"), "never the email");
    assert_eq!(accounts(), 1, "only Ana's left");
    assert_eq!(count(&instance, "SELECT count(*) FROM claktories WHERE account_id = (SELECT id FROM accounts)"), 1);
    assert_eq!(count(&instance, "SELECT count(*) FROM claktories") + count(&instance, "SELECT count(*) FROM devices"), 1);
    assert_eq!(
        count(&instance, &format!("SELECT count(*) FROM apps_purges WHERE account_id = '{account}'")),
        1,
        "the user-level apps' purge is queued"
    );

    // Its Claktory and its device are refused from now on.
    instance.advance(60);
    assert_eq!(instance.share(&claktory, None).await.expect_err("gone").error(), "unauthorized");
    let assertion = instance.device_signed(&phone, "POST", "/v1/devices/assertion", Some(&json!({"device_key": "C".repeat(64)})), None).await;
    assert_eq!(assertion.status, 401, "{}", assertion.text());
    // The totals stay: its Claktory's tokens count, no longer as a Claktory.
    let after: PublicStats = instance.send("GET", "/v1/stats/public", Vec::new(), &[]).await.json();
    assert_eq!((after.tokens_total, after.claktories), (before.tokens_total, before.claktories - 1));
    // Ana's account is untouched.
    assert!(instance.share(&other, None).await.is_ok());

    // Gone already: refused.
    let (ok, _, err) = said(&delete_account(&instance, &["--email", "matt@example.com", "--confirm", "matt@example.com"]));
    assert!(!ok && err.contains("no account has that email"), "{err}");
}
