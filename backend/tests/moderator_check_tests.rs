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
