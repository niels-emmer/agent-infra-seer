//! HTTP auth tests: every path except GET /healthz requires the bearer token.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use seer::app::{build_router, build_state};
use std::time::Duration;
use tower::ServiceExt;

const TOKEN: &str = "test-token-0123456789abcdef";

fn app() -> axum::Router {
    let state = build_state(
        "http://127.0.0.1:1".to_string(),
        TOKEN.to_string(),
        "http://192.0.2.10:8797",
        2000,
        262_144,
        Duration::from_secs(1),
    );
    build_router(state)
}

async fn status_of(req: Request<Body>) -> StatusCode {
    app().oneshot(req).await.expect("response").status()
}

#[tokio::test]
async fn healthz_is_open() {
    let req = Request::builder()
        .uri("/healthz")
        .body(Body::empty())
        .unwrap();
    assert_eq!(status_of(req).await, StatusCode::OK);
}

#[tokio::test]
async fn every_other_path_requires_a_bearer_token() {
    for uri in [
        "/",
        "/openapi.json",
        "/v1/sources",
        "/v1/logs?container=web",
        "/v1/search?container=web&pattern=error",
    ] {
        let req = Request::builder().uri(uri).body(Body::empty()).unwrap();
        assert_eq!(
            status_of(req).await,
            StatusCode::UNAUTHORIZED,
            "{uri} should be 401 without a token"
        );
    }

    let mcp = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("content-type", "application/json")
        .body(Body::from("{}"))
        .unwrap();
    assert_eq!(status_of(mcp).await, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn wrong_token_is_rejected_and_right_token_passes() {
    let wrong = Request::builder()
        .uri("/openapi.json")
        .header("authorization", "Bearer not-the-right-token-value")
        .body(Body::empty())
        .unwrap();
    assert_eq!(status_of(wrong).await, StatusCode::UNAUTHORIZED);

    let right = Request::builder()
        .uri("/openapi.json")
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .unwrap();
    assert_eq!(status_of(right).await, StatusCode::OK);
}

#[tokio::test]
async fn mcp_get_and_delete_are_405_with_a_token() {
    for method in ["GET", "DELETE"] {
        let req = Request::builder()
            .method(method)
            .uri("/mcp")
            .header("authorization", format!("Bearer {TOKEN}"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(
            status_of(req).await,
            StatusCode::METHOD_NOT_ALLOWED,
            "{method} /mcp should be 405"
        );
    }
}
