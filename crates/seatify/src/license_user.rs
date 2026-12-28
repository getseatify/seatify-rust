use serde::{Deserialize, Serialize};

/// The person who uses a license. A claim needs the user when the policy binds users.
///
/// Seatify writes the email address and the name only into empty properties of the user. A later claim never
/// changes a value that is already set.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct LicenseUser {
    /// The user ID from your own system. Use the same value every time. The License API compares the
    /// reference as an exact string, and it accepts up to 191 characters.
    pub external_ref: String,

    /// The email address of the person.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,

    /// The first name of the person.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_name: Option<String>,

    /// The last name of the person.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_name: Option<String>,
}

impl LicenseUser {
    /// Creates a user with the user ID from your own system.
    pub fn new(external_ref: impl Into<String>) -> Self {
        Self {
            external_ref: external_ref.into(),
            email: None,
            first_name: None,
            last_name: None,
        }
    }

    /// Sets the email address of the person.
    #[must_use]
    pub fn email(mut self, email: impl Into<String>) -> Self {
        self.email = Some(email.into());
        self
    }

    /// Sets the first name of the person.
    #[must_use]
    pub fn first_name(mut self, first_name: impl Into<String>) -> Self {
        self.first_name = Some(first_name.into());
        self
    }

    /// Sets the last name of the person.
    #[must_use]
    pub fn last_name(mut self, last_name: impl Into<String>) -> Self {
        self.last_name = Some(last_name.into());
        self
    }
}
