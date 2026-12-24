#[path = "common/product_controls.rs"]
mod product_controls;

use axum::http::{Method, StatusCode};
use lattice_platform::workspaceos::appearance::{router, AppearanceState};
use product_controls::{product, request};
use serde_json::{json, Value};

#[tokio::test]
async fn everyone_keeps_their_own_appearance() {
    let folder = tempfile::tempdir().unwrap();
    let (state, tokens) = product(folder.path(), &["a@lattice.test", "b@lattice.test"]);
    let app = || router(AppearanceState::new(state.auth.clone(), folder.path()));
    let path = "/api/appearance";
    let theme = json!({"schema": "lattice.theme.v1", "name": "Night", "modes": {"dark": {"bg": "0 0% 5%"}}});
    let save = |bundle: Value| {
        let (app, token) = (app(), tokens[0].clone());
        async move {
            let request = axum::http::Request::put(path)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(axum::body::Body::from(
                    json!({ "bundle": bundle }).to_string(),
                ))
                .unwrap();
            tower::ServiceExt::oneshot(app, request)
                .await
                .unwrap()
                .status()
        }
    };
    let read = |who: usize| {
        let (app, token) = (app(), tokens[who].clone());
        async move {
            request(&app, Method::GET, path, &token, None, Value::Null)
                .await
                .2
        }
    };
    assert_eq!(read(0).await, json!({"chosen": false, "bundle": null}));
    assert_eq!(save(theme.clone()).await, StatusCode::NO_CONTENT);
    assert_eq!(read(0).await, json!({"chosen": true, "bundle": theme}));
    assert_eq!(read(1).await["chosen"], false);
    assert_eq!(
        save(json!({"name": "x"})).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(save(Value::Null).await, StatusCode::NO_CONTENT);
    assert_eq!(read(0).await, json!({"chosen": true, "bundle": null}));
    let (status, ..) = request(&app(), Method::GET, path, "wrong", None, Value::Null).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
