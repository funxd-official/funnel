//! The commit message Funnel suggests (22.5): plain rules, no AI.

use funnel_application::services::git::Change;
use funnel_domain::changes::{ChangeKind, ItemKey};

/// `Add Local dev environment`, `Update Create session`, or
/// `Update Create session and 2 more`. Empty when nothing changed.
pub fn suggest(changes: &[Change]) -> String {
    let Some(first) = changes.first() else {
        return String::new();
    };
    let one = phrase(first);
    match changes.len() {
        1 => one,
        2 => format!("{one} and {}", lower_first(&phrase(&changes[1]))),
        n => format!("{one} and {} more", n - 1),
    }
}

fn phrase(c: &Change) -> String {
    let item = &c.item;
    let verb = match item.kind {
        ChangeKind::Added => "Add",
        ChangeKind::Modified => "Update",
        ChangeKind::Deleted => "Remove",
    };
    match &item.key {
        ItemKey::Environment(name) if name.to_lowercase().ends_with("environment") => format!("{verb} {name}"),
        ItemKey::Environment(name) => format!("{verb} {name} environment"),
        ItemKey::Environments => "Update environment variables".into(),
        ItemKey::Collection(_) if item.kind == ChangeKind::Modified => format!("Update {} collection", item.name),
        ItemKey::Collection(_) => format!("{verb} {} collection", item.name),
        ItemKey::Suite(_) => format!("{verb} {} test", item.name),
        ItemKey::Request { .. } | ItemKey::File(_) => format!("{verb} {}", item.name),
    }
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use funnel_domain::changes::ItemChange;

    fn change(kind: ChangeKind, key: ItemKey, name: &str) -> Change {
        Change {
            item: ItemChange {
                kind,
                key,
                badge: String::new(),
                name: name.into(),
                place: String::new(),
                summary: String::new(),
                sections: Vec::new(),
                unchanged: Vec::new(),
            },
            file: String::new(),
            old_file: String::new(),
            new_file: false,
        }
    }

    #[test]
    fn messages_follow_what_changed() {
        let env = change(ChangeKind::Added, ItemKey::Environment("Local dev".into()), "Local dev");
        assert_eq!(suggest(std::slice::from_ref(&env)), "Add Local dev environment");
        let file = change(ChangeKind::Deleted, ItemKey::File("x".into()), "Logout");
        assert_eq!(
            suggest(&[env.clone(), file.clone()]),
            "Add Local dev environment and remove Logout"
        );
        assert_eq!(suggest(&[file.clone(), env.clone(), env]), "Remove Logout and 2 more");
        assert_eq!(suggest(&[]), "");
    }
}
