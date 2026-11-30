//! Shared HTTP access to the VariantValidator REST API.
use reqwest::blocking::{Client, Response};

/// Errors that mean "the service is unavailable", as opposed to "this variant is invalid".
pub(crate) const SERVICE_ERROR_PREFIX: &str = "Variant Validator service problem: ";

pub(crate) fn is_service_error(msg: &str) -> bool {
    msg.starts_with(SERVICE_ERROR_PREFIX)
}

fn service_error(detail: impl std::fmt::Display) -> String {
    format!("{SERVICE_ERROR_PREFIX}{detail}")
}

/// GET `url` with the shared client (which has the timeouts). Returns the response only for 2xx.
pub(crate) fn get_ok(client: &Client, url: &str) -> Result<Response, String> {
    let response = client.get(url).send().map_err(|e| {
        if e.is_timeout() {
            service_error("the request timed out")
        } else if e.is_connect() {
            service_error("could not connect to the server (check your internet connection)")
        } else {
            service_error(e)
        }
    })?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    Err(match status.as_u16() {
        429 => service_error("too many requests (rate limited); please wait and try again"),
        500 | 502 | 503 | 504 => {
            service_error(format!("the server is unavailable or overloaded (HTTP {status})"))
        }
        _ => format!("Variant Validator returned HTTP {status}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn service_errors_are_recognized() {
        assert!(is_service_error(&service_error("timed out")));
        assert!(!is_service_error("Missing gene_symbol"));
    }
}