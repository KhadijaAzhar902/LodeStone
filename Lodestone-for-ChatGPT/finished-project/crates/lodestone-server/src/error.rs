use axum::Json;
use axum::extract::{FromRequest, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;
use serde_json::json;

use lodestone_core::Error;

/// An error as the API reports it: `{"error": {"code": ..., "message": ...}}`.
#[derive(Debug)]
pub struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self { status, code, message: message.into() }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_request", message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", message)
    }
}

impl From<Error> for ApiError {
    fn from(e: Error) -> Self {
        let (status, code) = match &e {
            Error::Dimension { .. }
            | Error::NonFinite { .. }
            | Error::ZeroVector { .. }
            | Error::Invalid(_) => (StatusCode::BAD_REQUEST, "invalid_request"),
            Error::Filter(_) => (StatusCode::BAD_REQUEST, "invalid_filter"),
            Error::NoTextIndex => (StatusCode::BAD_REQUEST, "no_text_index"),
            Error::NoSuchCollection(_) => (StatusCode::NOT_FOUND, "collection_not_found"),
            Error::CollectionExists(_) => (StatusCode::CONFLICT, "collection_exists"),
            Error::Compacted { .. } => (StatusCode::GONE, "compacted"),
            Error::Corrupt { .. } | Error::Io(_) | Error::Json(_) => {
                (StatusCode::INTERNAL_SERVER_ERROR, "internal")
            }
        };
        if status.is_server_error() {
            tracing::error!(error = %e, "request failed");
        }
        Self::new(status, code, e.to_string())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Json(json!({ "error": { "code": self.code, "message": self.message } }));
        (self.status, body).into_response()
    }
}

/// `axum::Json`, but malformed bodies get the API's error format.
pub struct JsonBody<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for JsonBody<T> {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(req, state).await {
            Ok(Json(v)) => Ok(Self(v)),
            Err(rejection) => {
                let status = rejection.status();
                let text = rejection.body_text();
                // Filters are parsed while the body is deserialised; report them as filter errors.
                if let Some(at) = text.find("invalid filter: ") {
                    let msg = &text[at..];
                    let msg = msg.rfind(" at line ").map_or(msg, |end| &msg[..end]);
                    return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid_filter", msg));
                }
                let code =
                    if status == StatusCode::PAYLOAD_TOO_LARGE { "body_too_large" } else { "invalid_json" };
                Err(ApiError::new(status, code, text))
            }
        }
    }
}
