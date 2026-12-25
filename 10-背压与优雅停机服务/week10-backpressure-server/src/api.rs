use crate::service::{MetricsSnapshot, ServiceHandle, SubmitError, SubmitMode};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Clone)]
struct AppState {
    service: ServiceHandle,
}

#[derive(Deserialize)]
struct JobRequest {
    work_ms: u64,
    should_fail: bool,
    wait: bool,
}

#[derive(Serialize)]
struct AcceptedResponse {
    job_id: u64,
}

#[derive(Serialize)]
struct ErrorResponse {
    error: String,
}

struct ApiError {
    status: StatusCode,
    message: String,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        (
            self.status,
            Json(ErrorResponse {
                error: self.message,
            }),
        )
            .into_response()
    }
}

fn map_submit_error(error: SubmitError) -> ApiError {
    match error {
        SubmitError::QueueFull => ApiError {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: error.to_string(),
        },
        SubmitError::ShuttingDown => ApiError {
            status: StatusCode::SERVICE_UNAVAILABLE,
            message: error.to_string(),
        },
    }
}

async fn submit_job(
    State(state): State<AppState>,
    Json(request): Json<JobRequest>,
) -> Result<(StatusCode, Json<AcceptedResponse>), ApiError> {
    if request.work_ms == 0 {
        return Err(ApiError {
            status: StatusCode::BAD_REQUEST,
            message: "work_ms 必须大于 0".to_owned(),
        });
    }

    let mode = if request.wait {
        SubmitMode::Backpressure
    } else {
        SubmitMode::Reject
    };

    let job_id = state
        .service
        .submit(
            Duration::from_millis(request.work_ms),
            request.should_fail,
            mode,
        )
        .await
        .map_err(map_submit_error)?;

    Ok((StatusCode::ACCEPTED, Json(AcceptedResponse { job_id })))
}

async fn metrics(State(state): State<AppState>) -> Json<MetricsSnapshot> {
    Json(state.service.metrics())
}

pub fn router(service: ServiceHandle) -> Router {
    Router::new()
        .route("/jobs", post(submit_job))
        .route("/metrics", get(metrics))
        .with_state(AppState { service })
}
