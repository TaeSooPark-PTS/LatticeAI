//! Turns the errors of the libraries into errors of a pack.

use std::error::Error;

use lattice_pack_sdk::{ErrorCode, PackError};

/// The [`PackError`] that started a chain of library errors, or a complaint about the file `name`.
///
/// A library that fails because the application stopped the action wraps that reason several
/// times; the caller has to see `cancelled` and not `invalid_input`.
pub fn fail(name: &str, error: &(dyn Error + 'static)) -> PackError {
    original(error).unwrap_or_else(|| {
        let text = error.to_string();
        let code = if text.contains("emory") && text.contains("alloc") {
            ErrorCode::LimitExceeded
        } else {
            ErrorCode::InvalidInput
        };
        PackError::new(code, format!("`{name}`: {text}"))
    })
}

fn original(error: &(dyn Error + 'static)) -> Option<PackError> {
    let mut next = Some(error);
    while let Some(error) = next {
        if let Some(found) = error.downcast_ref::<PackError>() {
            return Some(found.clone());
        }
        let inner = error
            .downcast_ref::<std::io::Error>()
            .and_then(std::io::Error::get_ref);
        next = match inner {
            Some(inner) => Some(inner),
            None => error.source(),
        };
    }
    None
}

/// The answer to an action that its caller no longer wants.
pub fn stopped() -> PackError {
    PackError::new(ErrorCode::Cancelled, "stopped")
}

#[cfg(test)]
mod tests {
    use arrow::error::ArrowError;

    use super::*;

    #[test]
    fn finds_the_reason_under_library_errors() {
        let io = std::io::Error::other(stopped());
        let arrow = ArrowError::IoError("read".into(), io);
        assert_eq!(fail("a.arrow", &arrow).code, ErrorCode::Cancelled);
        let external = ArrowError::ExternalError(Box::new(stopped()));
        assert_eq!(fail("a.arrow", &external).code, ErrorCode::Cancelled);
    }

    #[test]
    fn names_the_file_otherwise() {
        let error = fail("a.arrow", &ArrowError::ParseError("no footer".into()));
        assert_eq!(error.code, ErrorCode::InvalidInput);
        assert!(error.message.contains("a.arrow"));
    }
}
