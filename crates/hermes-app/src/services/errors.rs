//! Conversion of domain errors into [`UserFacingError`] (localized by the UI).

use std::fmt::Display;

use hermes_core::jobs::{ErrorAction, UserFacingError};
use hermes_core::{Localize, Message};

/// Wraps a domain error: the message comes from its [`Localize`] impl, the title is generic.
pub fn user_error<E: Localize + Display>(err: &E) -> UserFacingError {
    UserFacingError {
        title: Message::new("error-title-generic"),
        message: err.message(),
        actions: vec![ErrorAction::Retry],
        technical: err.to_string(),
    }
}

/// Builds an error from a title/message pair and the technical detail.
pub fn user_error_from(title: Message, message: Message, technical: impl Into<String>) -> UserFacingError {
    UserFacingError { title, message, actions: Vec::new(), technical: technical.into() }
}

/// Error for a background task that panicked or was aborted.
pub fn internal_error(detail: impl Display) -> UserFacingError {
    UserFacingError {
        title: Message::new("error-title-generic"),
        message: Message::new("error-internal"),
        actions: vec![ErrorAction::Retry],
        technical: detail.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_error_keeps_localized_message() {
        let e = hermes_instance::InstanceError::Running;
        let u = user_error(&e);
        assert_eq!(u.message.id, "instance-error-running");
        assert_eq!(u.technical, "the instance is running");
    }
}
