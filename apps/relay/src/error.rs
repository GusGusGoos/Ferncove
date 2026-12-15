//! Small shared HTTP/API error type. Messages are static codes, never data.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiError {
    BadRequest(&'static str),
    Unauthorized,
    Forbidden(&'static str),
    NotFound,
    MethodNotAllowed,
    Conflict(&'static str),
    TooLarge(&'static str),
    RateLimited,
    Internal,
}

impl ApiError {
    pub fn status(self) -> u16 {
        match self {
            ApiError::BadRequest(_) => 400,
            ApiError::Unauthorized => 401,
            ApiError::Forbidden(_) => 403,
            ApiError::NotFound => 404,
            ApiError::MethodNotAllowed => 405,
            ApiError::Conflict(_) => 409,
            ApiError::TooLarge(_) => 413,
            ApiError::RateLimited => 429,
            ApiError::Internal => 500,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            ApiError::BadRequest(s)
            | ApiError::Forbidden(s)
            | ApiError::Conflict(s)
            | ApiError::TooLarge(s) => s,
            ApiError::Unauthorized => "unauthorized",
            ApiError::NotFound => "not_found",
            ApiError::MethodNotAllowed => "method_not_allowed",
            ApiError::RateLimited => "rate_limited",
            ApiError::Internal => "internal",
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HTTP {} ({})", self.status(), self.code())
    }
}

impl std::error::Error for ApiError {}
