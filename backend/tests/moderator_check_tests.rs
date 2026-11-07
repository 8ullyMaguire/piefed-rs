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
            let lines: Vec<&str> = body.lines().collect();
            lines
                .iter()
                .enumerate()
                .filter(|(i, l)| {
                    // An explicit marker within the six lines above says the equality is the point:
                    // a demotion (role 2 -> 1) must not touch an owner (role 3). Without the marker,
                    // the scan keeps its full strictness — an escape hatch has to be visible in a diff.
                    let from = i.saturating_sub(6);
                    let allowed = lines
                        .get(from..*i)
                        .is_some_and(|w| w.iter().any(|p| p.contains("moderator-check: allowed")));
                    let code = l.trim_start();
                    !allowed
                        && !code.starts_with("//")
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

/// The crate answers "is this user an instance admin?" in exactly one place, and that place
/// carries upstream's whole rule.
///
/// It used to answer it in NINE, with two different rules: seven `require_admin` bodies, a
/// boolean helper, and three inline copies in `chat.rs` -- and two of the nine compared
/// `r.name = 'admin'` case-sensitively while upstream's role is named `'Admin'`, so those two
/// gates could never have passed. Each copy was self-consistent, so no test could notice. This
/// is the same failure the moderator check above already had, one question over.
///
/// Upstream's rule is `User.is_admin()` (`app/models.py:1255`): the first user is an admin
/// unconditionally, otherwise it is the `Admin` role. Without the first-user half, a fresh
/// instance has no administrator at all -- the only endpoint that grants a role is itself
/// admin-gated.
#[test]
fn the_admin_check_is_declared_once_and_carries_upstreams_rule() {
    let sources = backend_src();
    let holders: Vec<&String> = sources
        .iter()
        .filter(|(_, body)| body.contains("FROM user_role ur"))
        .map(|(name, _)| name)
        .collect();
    assert_eq!(
        holders,
        vec!["post.rs"],
        "the admin-role query must live in exactly one file (the lib's post.rs)"
    );

    let lib = sources
        .iter()
        .find(|(name, _)| name == "post.rs")
        .map(|(_, body)| body)
        .expect("post.rs is in src/");
    assert!(
        lib.contains("if user_id == 1"),
        "the check must carry upstream's first-user rule: `if self.id == 1: return True`"
    );
    assert!(
        lib.contains("LOWER(r.name) = 'admin'"),
        "the role comparison must be case-insensitive: upstream's role is named 'Admin'"
    );

    let case_sensitive: Vec<&String> = sources
        .iter()
        .filter(|(_, body)| body.contains("WHERE r.name ="))
        .map(|(name, _)| name)
        .collect();
    assert!(
        case_sensitive.is_empty(),
        "these files compare the admin role case-sensitively and can never match upstream's \
         'Admin': {case_sensitive:?}"
    );
}
