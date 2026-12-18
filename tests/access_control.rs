//! The API used as a library by an application with access control and endpoints of its own.
//! Like the endpoint tests, these need a planetary ephemeris file and are skipped otherwise.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use astro_calc_api::axum::body::Body;
use astro_calc_api::axum::extract::{Extension, MatchedPath, Request, State};
use astro_calc_api::axum::http::{StatusCode, header::AUTHORIZATION};
use astro_calc_api::axum::middleware::{Next, from_fn, from_fn_with_state};
use astro_calc_api::axum::response::Response;
use astro_calc_api::axum::routing::get;
use astro_calc_api::axum::Router;
use astro_calc_api::error::ApiError;
use astro_calc_api::limits::Limits;
use astro_calc_api::reply::{Json, moment};
use astro_calc_api::{AppState, routes};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

fn state() -> Option<Arc<AppState>> {
    static STATE: OnceLock<Option<Arc<AppState>>> = OnceLock::new();
    STATE
        .get_or_init(|| {
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../astro-calc-core/data");
            let planetary = astro_calc_core::scan_dir(&dir).is_ok_and(|files| files.iter().any(|f| f.is_planetary()));
            planetary.then(|| Arc::new(AppState::load(dir).unwrap()))
        })
        .clone()
}

/// The application's own idea of a caller, which the library knows nothing about.
#[derive(Clone)]
struct Caller {
    name: &'static str,
    bulk: bool,
    limits: Limits,
}

/// The application's own state: who may call, by token.
#[derive(Clone)]
struct Callers(Arc<Vec<(&'static str, Caller)>>);

fn callers() -> Callers {
    let small = Limits { max_records: Some(3), max_upload_bytes: Some(200), ..Limits::default() };
    Callers(Arc::new(vec![
        ("free-token", Caller { name: "free", bulk: false, limits: Limits::default() }),
        ("small-token", Caller { name: "small", bulk: true, limits: small }),
        ("large-token", Caller { name: "large", bulk: true, limits: Limits { max_records: Some(usize::MAX), ..Limits::default() } }),
    ]))
}

async fn guard(State(callers): State<Callers>, mut request: Request, next: Next) -> Result<Response, ApiError> {
    let token = request.headers().get(AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
    let token = token.ok_or_else(|| ApiError::unauthorized("a token is required"))?;
    let caller = callers.0.iter().find(|(t, _)| *t == token).map(|(_, c)| c.clone()).ok_or_else(|| ApiError::unauthorized("unknown token"))?;
    let is_bulk = request.extensions().get::<MatchedPath>().is_some_and(|p| p.as_str().starts_with("/bulk/"));
    if is_bulk && !caller.bulk {
        return Err(ApiError::forbidden("no bulk access"));
    }
    request.extensions_mut().insert(caller.limits);
    request.extensions_mut().insert(caller);
    Ok(next.run(request).await)
}

/// An endpoint of the application's own, with its own state, that knows the caller.
async fn who(State(greeting): State<&'static str>, Extension(caller): Extension<Caller>) -> Json<Value> {
    Json(json!({ "greeting": greeting, "name": caller.name, "seen": [moment(2_451_545.0)] }))
}

fn app(state: &Arc<AppState>) -> Router {
    let own = Router::new().route("/who", get(who)).with_state("hello");
    let guarded = routes::calculations().merge(routes::bulk()).merge(own).route_layer(from_fn_with_state(callers(), guard));
    routes::serve(routes::information().merge(guarded), state.clone())
}

async fn send(app: Router, request: Request) -> (StatusCode, Value) {
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

fn request(method: &str, path: &str, token: Option<&str>) -> astro_calc_api::axum::http::request::Builder {
    let builder = Request::builder().method(method).uri(path);
    if let Some(token) = token { builder.header(AUTHORIZATION, format!("Bearer {token}")) } else { builder }
}

async fn fetch(state: &Arc<AppState>, path: &str, token: Option<&str>) -> (StatusCode, Value) {
    send(app(state), request("GET", path, token).body(Body::empty()).unwrap()).await
}

async fn post(state: &Arc<AppState>, path: &str, token: Option<&str>, records: usize) -> (StatusCode, Value) {
    let list: Vec<Value> = (0..records).map(|i| json!({ "ref": format!("r{i}"), "lat": 51.5, "lng": 0, "jd": 2_451_545.0 + i as f64 })).collect();
    let request = request("POST", path, token).header("content-type", "application/json");
    send(app(state), request.body(Body::from(json!(list).to_string())).unwrap()).await
}

async fn upload(state: &Arc<AppState>, token: Option<&str>, rows: usize) -> (StatusCode, Value) {
    let rows: String = (0..rows).map(|i| format!("r{i},2000-01-0{},51.5,0\r\n", i % 9 + 1)).collect();
    let form = format!("--X\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.csv\"\r\n\r\nref,date,lat,lng\r\n{rows}\r\n--X--\r\n");
    let request = request("POST", "/bulk/charts/sheet?bodies=su", token).header("content-type", "multipart/form-data; boundary=X");
    send(app(state), request.body(Body::from(form)).unwrap()).await
}

#[tokio::test]
async fn a_guard_decides_who_gets_in() {
    let Some(s) = state() else { return };
    // Groups left outside the guard stay open, and an unknown path is a plain 404.
    assert_eq!(fetch(&s, "/bodies", None).await.0, StatusCode::OK);
    assert_eq!(fetch(&s, "/nope", None).await.0, StatusCode::NOT_FOUND);
    // Everything else needs a token; the error is in the API's own form.
    let (status, body) = fetch(&s, "/positions?bodies=su&ps=geo", None).await;
    assert_eq!((status, &body["valid"], &body["error"]), (StatusCode::UNAUTHORIZED, &json!(false), &json!("a token is required")));
    assert_eq!(fetch(&s, "/positions?bodies=su&ps=geo", Some("forged")).await.0, StatusCode::UNAUTHORIZED);
    let (status, body) = fetch(&s, "/positions?bodies=su&ps=geo&jd=2451545", Some("free-token")).await;
    assert_eq!(status, StatusCode::OK);
    // A guarded answer is the same as an open one.
    let open = send(astro_calc_api::router(s.clone()), request("GET", "/positions?bodies=su&ps=geo&jd=2451545", None).body(Body::empty()).unwrap()).await;
    assert_eq!(body, open.1);
    // The plan decides about bulk requests, before their body is looked at.
    assert_eq!(post(&s, "/bulk/charts", Some("free-token"), 1).await.0, StatusCode::FORBIDDEN);
    assert_eq!(upload(&s, None, 2).await.0, StatusCode::UNAUTHORIZED);
    let unread = Body::from_stream(Unread);
    assert_eq!(send(app(&s), request("POST", "/bulk/charts", None).body(unread).unwrap()).await.0, StatusCode::UNAUTHORIZED);
}

/// A body that fails the test if anything reads it.
struct Unread;

impl futures_core::Stream for Unread {
    type Item = Result<Vec<u8>, std::io::Error>;

    fn poll_next(self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> std::task::Poll<Option<Self::Item>> {
        panic!("the body was read before the guard refused the request");
    }
}

#[tokio::test]
async fn every_calculation_is_behind_the_guard() {
    let Some(s) = state() else { return };
    let index = fetch(&s, "/", None).await.1;
    for path in index["endpoints"].as_array().unwrap() {
        let path = path.as_str().unwrap();
        let open = ["/bodies", "/stars"].contains(&path);
        assert_eq!(fetch(&s, path, None).await.0 == StatusCode::UNAUTHORIZED, !open, "{path}");
    }
    for path in ["charts", "aspects/pairs", "aspects/one-to-many", "aspects/many-to-many"] {
        assert_eq!(post(&s, &format!("/bulk/{path}"), None, 1).await.0, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(post(&s, &format!("/bulk/{path}/sheet"), None, 1).await.0, StatusCode::UNAUTHORIZED, "{path}/sheet");
    }
    assert_eq!(post(&s, "/bulk/sheet/preview", None, 1).await.0, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn limits_come_with_the_request() {
    let Some(s) = state() else { return };
    let charts = "/bulk/charts?bodies=su";
    assert_eq!(post(&s, charts, Some("small-token"), 3).await.0, StatusCode::OK);
    let (status, body) = post(&s, charts, Some("small-token"), 4).await;
    assert_eq!((status, &body["error"]), (StatusCode::PAYLOAD_TOO_LARGE, &json!("too many records: 4 (limit 3)")));
    assert_eq!(post(&s, charts, Some("large-token"), 4).await.0, StatusCode::OK);
    // `max_records` holds for the many-to-many search too, and a pair counts as two.
    assert_eq!(post(&s, "/bulk/aspects/many-to-many", Some("small-token"), 4).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    // A limit can only be lowered.
    assert_eq!(post(&s, "/bulk/aspects/many-to-many?bodies=su&aspects=0:1", Some("large-token"), 5_001).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    // Spreadsheets: by rows, then by size.
    assert_eq!(upload(&s, Some("small-token"), 3).await.0, StatusCode::OK);
    let (status, body) = upload(&s, Some("small-token"), 4).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body}");
    let (status, body) = upload(&s, Some("small-token"), 30).await;
    assert!(status == StatusCode::PAYLOAD_TOO_LARGE && body["error"].as_str().unwrap().starts_with("the file is too large"), "{body}");
    assert_eq!(upload(&s, Some("large-token"), 30).await.0, StatusCode::OK);
}

#[tokio::test]
async fn own_endpoints_join_in() {
    let Some(s) = state() else { return };
    assert_eq!(fetch(&s, "/who", None).await.0, StatusCode::UNAUTHORIZED);
    // The caller comes from the guard, the greeting from the endpoint's own state, and times
    // are written as `df` asks.
    let (status, body) = fetch(&s, "/who?df=iso", Some("small-token")).await;
    assert_eq!((status, &body["greeting"], &body["name"]), (StatusCode::OK, &json!("hello"), &json!("small")));
    assert_eq!(body["seen"][0], json!({ "utc": "2000-01-01T12:00:00Z" }));
    // Each group can have a guard of its own, or be left out.
    async fn closed(_: Request, _: Next) -> Result<Response, ApiError> {
        Err(ApiError::forbidden("closed"))
    }
    let app = routes::serve(routes::calculations().merge(routes::bulk().route_layer(from_fn(closed))), s.clone());
    let get = |path: &'static str| send(app.clone(), request("GET", path, None).body(Body::empty()).unwrap());
    assert_eq!(get("/bodies").await.0, StatusCode::NOT_FOUND);
    assert_eq!(get("/ayanamsha?aya=lh").await.0, StatusCode::OK);
    let refused = send(app.clone(), request("POST", "/bulk/charts", None).body(Body::empty()).unwrap()).await;
    assert_eq!(refused.0, StatusCode::FORBIDDEN);
}
