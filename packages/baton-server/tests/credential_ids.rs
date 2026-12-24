use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use baton_server::{AppState, router};
use tower::ServiceExt;

#[tokio::test]
async fn runtime_provider_credential_endpoints_are_retired() {
    let directory = tempfile::tempdir().unwrap();
    let app = router(AppState::new(directory.path().to_owned()));
    for (method, path) in [
        ("GET", "/api/credential-types"),
        ("GET", "/api/credentials"),
        ("GET", "/api/credentials/legacy/models"),
        ("POST", "/api/credentials/legacy/authenticate"),
        ("POST", "/api/credentials/legacy/test-connection"),
        ("DELETE", "/api/credentials/legacy"),
    ] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{method} {path}");
    }
}
