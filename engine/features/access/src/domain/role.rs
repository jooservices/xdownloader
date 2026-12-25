//! What a stored role means.

use xd_api_kit::Role;

/// The user of the local computer. A session that a start code opened belongs to it; it has no
/// row in `access_user`.
pub const LOCAL: &str = "local";

/// The role of a user. A stored text that is not known is the weakest role. A user without a row
/// is the local admin when it is the local user, and nobody otherwise.
#[must_use]
pub fn of(stored: Option<&str>, user: &str) -> Option<Role> {
    match stored {
        Some("admin") => Some(Role::Admin),
        Some("member") => Some(Role::Member),
        Some(_) => Some(Role::Viewer),
        None => (user == LOCAL).then_some(Role::Admin),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_role_is_read_and_an_unknown_one_is_the_weakest() {
        assert_eq!(of(Some("admin"), "u1"), Some(Role::Admin));
        assert_eq!(of(Some("member"), "u1"), Some(Role::Member));
        assert_eq!(of(Some("viewer"), "u1"), Some(Role::Viewer));
        assert_eq!(of(Some("boss"), "u1"), Some(Role::Viewer));
    }

    #[test]
    fn a_user_without_a_row_is_the_local_admin_or_nobody() {
        assert_eq!(of(None, LOCAL), Some(Role::Admin));
        assert_eq!(of(None, "u1"), None);
    }
}
