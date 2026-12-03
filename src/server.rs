use std::{convert::Infallible, fmt::Display, time::Duration};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Request, State, rejection::JsonRejection},
    http::{StatusCode, header, uri::Authority},
    middleware::{self, Next},
    response::{
        Html, IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, post},
};
use futures_util::{Stream, StreamExt, stream};
use pigwatch::{RecordedUpdate, Update};
use pulldown_cmark::{Options, Parser, html};
use serde::Serialize;
use tokio::sync::watch;

use crate::store::{Run, RunDetail, Store, WriteError};

#[derive(Clone)]
struct App {
    store: Store,
    changes: watch::Sender<()>,
}

const AGENT_GUIDE: &str = include_str!("../docs/agents.md");

pub(crate) fn router(store: Store) -> Router {
    let (changes, _) = watch::channel(());
    Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../web/index.html")) }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/app.js"),
                )
            }),
        )
        .route(
            "/styles.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/styles.css"),
                )
            }),
        )
        .route("/docs", get(agent_guide))
        .route("/docs/agents.md", get(|| async { AGENT_GUIDE }))
        .route("/api/updates", post(report))
        .route("/api/runs", get(runs))
        .route("/api/runs/{id}", get(run_detail))
        .route("/api/events", get(events))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn(local_request))
        .with_state(App { store, changes })
}

async fn agent_guide() -> Html<String> {
    let mut content = String::new();
    html::push_html(
        &mut content,
        Parser::new_ext(AGENT_GUIDE, Options::ENABLE_TABLES),
    );
    Html(include_str!("../web/guide.html").replacen("<!-- GUIDE -->", &content, 1))
}

async fn report(
    State(app): State<App>,
    update: Result<Json<Update>, JsonRejection>,
) -> Result<(StatusCode, Json<RecordedUpdate>), ApiError> {
    let Json(update) = update.map_err(|error| ApiError(error.status(), error.body_text()))?;
    let recorded = tokio::task::spawn_blocking(move || {
        let recorded = app.store.record(update)?;
        app.changes.send_replace(());
        Ok::<_, WriteError>(recorded)
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(|error| match error {
        WriteError::Invalid(message) => ApiError(StatusCode::UNPROCESSABLE_ENTITY, message.into()),
        WriteError::Storage(error) => ApiError::internal(error),
    })?;
    Ok((StatusCode::CREATED, Json(recorded)))
}

async fn runs(State(app): State<App>) -> Result<Json<Vec<Run>>, ApiError> {
    let runs = tokio::task::spawn_blocking(move || app.store.runs())
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
    Ok(Json(runs))
}

async fn run_detail(
    State(app): State<App>,
    Path(id): Path<String>,
) -> Result<Json<RunDetail>, ApiError> {
    let detail = tokio::task::spawn_blocking(move || app.store.detail(&id))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "run not found".into()))?;
    Ok(Json(detail))
}

async fn events(State(app): State<App>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let receiver = app.changes.subscribe();
    // A reconnect triggers the same refresh as an update, so clients can recover missed events.
    let changed = || Ok(Event::default().event("change").data("refresh"));
    let updates = stream::unfold(receiver, move |mut receiver| async move {
        receiver.changed().await.ok()?;
        Some((changed(), receiver))
    });
    Sse::new(stream::once(async move { changed() }).chain(updates))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

async fn local_request(request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
    let valid_host = host
        .and_then(|value| value.parse::<Authority>().ok())
        .is_some_and(|authority| matches!(authority.host(), "127.0.0.1" | "localhost"));
    if !valid_host {
        return ApiError(StatusCode::FORBIDDEN, "use 127.0.0.1 or localhost".into())
            .into_response();
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let same_origin = origin
            .to_str()
            .ok()
            .and_then(|value| value.strip_prefix("http://"))
            == host;
        if !same_origin {
            return ApiError(
                StatusCode::FORBIDDEN,
                "origin must match the local server".into(),
            )
            .into_response();
        }
    }

    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
            .parse()
            .unwrap(),
    );
    response
}

struct ApiError(StatusCode, String);

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

impl ApiError {
    fn internal(error: impl Display) -> Self {
        eprintln!("Pigwatch storage error: {error}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "could not access the database".into(),
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(ErrorBody { error: self.1 })).into_response()
    }
}
