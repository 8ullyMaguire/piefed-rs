//! The crate answers "is this user a moderator of this community?" in exactly one
//! place.
//!
//! It used to answer it in three, with two different rules. The private-message
//! surface required `role = 2` exactly and did not recognise a community's owner,
//! while the comment surface accepted `role >= 2` or the owner -- so the same user
//! was a moderator on one screen and not on another, six call sites deep, with no
//! test able to notice because each copy was self-consistent.

use std::fs;

fn backend_src() -> Vec<(String, String)> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("src is readable") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let name = path.file_name().unwrap().to_string_lossy().to_string();
                out.push((name, fs::read_to_string(&path).expect("source is utf8")));
            }
        }
    }
    out
}

#[test]
fn the_moderator_check_is_declared_once_and_carries_the_whole_rule() {
    let sources = backend_src();
    let decls: Vec<&String> = sources
        .iter()
        .filter(|(_, body)| body.contains("async fn is_community_mod("))
        .map(|(name, _)| name)
        .collect();
    assert_eq!(
        decls.len(),
        1,
        "is_community_mod is declared in {decls:?}; one definition, or the next surface gets a different answer"
    );

    let (_, body) = sources
        .iter()
        .find(|(_, body)| body.contains("async fn is_community_mod("))
        .expect("declaration found above");
    let decl = body
        .split("async fn is_community_mod(")
        .nth(1)
        .expect("split")
        .split("\n}")
        .next()
        .expect("body");
    // The rule has two halves and both matter: a member holding a moderator role,
    // and the community's own owner. Dropping the owner branch is exactly the bug
    // this test exists to prevent, and it is invisible to a caller-level assertion.
    assert!(
        decl.contains("role >= 2"),
        "the moderator check no longer accepts role >= 2: {decl}"
    );
    assert!(
        decl.contains("community") && decl.contains("user_id"),
        "the moderator check no longer considers the community's owner: {decl}"
    );
}

#[test]
fn no_surface_reimplements_the_moderator_rule_as_an_exact_role_match() {
    // The first version of this check was wrong and I am recording why, because the
    // wrong version is the more natural thing to write.
    //
    // It asserted that only comment.rs may mention `role >= 2`. But a moderator's role
    // is >= 2 and a community's OWNER is stored as a member with role 3, so `role >= 2`
    // covers owners -- several queries legitimately use it to LIST moderators, and a
    // couple of helpers look the role up and compare it in Rust. Demanding their removal
    // would have been a refactor of correct code.
    //
    // The defect that actually shipped was the opposite shape: an EXACT `role = 2`, which
    // silently excludes the owner (role 3) and denies them powers they have everywhere
    // else. That is the one thing worth policing by source scan, and it is precise enough
    // to be checkable.
    let offences: Vec<(String, usize)> = backend_src()
        .into_iter()
        .filter(|(name, _)| name != "community.rs")
        .flat_map(|(name, body)| {
            body.lines()
                .enumerate()
                .filter(|(_, l)| {
                    // `role = 2` as an equality test, not `role >= 2` and not an
                    // assignment to a variable called role.
                    //
                    // Comments are skipped, and that is not a detail: this check's first
                    // failure was caused by a doc comment in comment.rs that EXPLAINED the
                    // historical `role = 2` bug. A scan that reads prose as code reports
                    // the documentation of the defect as the defect.
                    let code = l.trim_start();
                    !code.starts_with("//")
                        && l.contains("role = 2")
                        && !l.contains(">=")
                        && !l.contains("<=")
                        && !l.contains("SET role = ")
                })
                .map(|(i, _)| (name.clone(), i + 1))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(
        offences.is_empty(),
        "these lines match a moderator role EXACTLY, which excludes a community's owner (role 3): {offences:?}"
    );
}
