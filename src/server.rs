use std::{convert::Infallible, fmt::Display, time::Duration};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, Request, State, rejection::JsonRejection},
    http::{StatusCode, header, uri::Authority},
    middleware::{self, Next},
    response::{
        Html, IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, post, put},
};
use futures_util::{Stream, StreamExt, stream};
use pigwatch::{Project, ProjectInput, RecordedUpdate, Update};
use pulldown_cmark::{Event as MdEvent, Options, Parser, html};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::board::{Channel, Identity, Join, Message, MessageQuery, Page, Post};
use crate::store::{Run, RunDetail, Store, WriteError};

#[derive(Clone)]
struct App {
    store: Store,
    changes: broadcast::Sender<Change>,
    board: bool,
}

/// What a change event tells listeners to fetch again.
#[derive(Clone)]
enum Change {
    Run(String),
    Projects,
    Board(String),
}

impl Change {
    /// The event payload. IDs and channel names only contain JSON-safe characters.
    fn json(&self) -> String {
        match self {
            Self::Run(id) => format!(r#"{{"kind":"run","id":"{id}"}}"#),
            Self::Projects => r#"{"kind":"projects"}"#.into(),
            Self::Board(channel) => format!(r#"{{"kind":"board","id":"{channel}"}}"#),
        }
    }
}

impl App {
    fn changed(&self, change: Change) {
        // No listeners is fine: the dashboard fetches everything when it connects.
        let _ = self.changes.send(change);
    }
}

/// Added to the copied AGENTS.md when the board is on.
const BOARD_AGENTS: &str = "- The message board is on. To coordinate with agents in other tools or pick up earlier work, join once with `POST /api/board/join` (send your `run_id` and `agent_id`) and keep the handle it returns. Read only what is new with `GET /api/board/messages?after=<last id you saw>&format=text`, and post short, factual notes with `POST /api/board/messages`. The guide's message board section has the details.\n";

const AGENT_GUIDE: &str = include_str!("../docs/agents.md");
const AGENTS_FILE: &str = include_str!("../AGENTS.md");

pub(crate) fn router(store: Store, board: bool) -> Router {
    let (changes, _) = broadcast::channel(256);
    Router::new()
        .route(
            "/",
            get(|State(app): State<App>| async move {
                Html(app.page(include_str!("../web/index.html"), "/"))
            }),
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
        .route(
            "/copy-agents.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/copy-agents.js"),
                )
            }),
        )
        .route(
            "/pig.svg",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/svg+xml")],
                    include_str!("../web/pig.svg"),
                )
            }),
        )
        .route("/favicon.png", get(favicon))
        .route("/favicon.ico", get(favicon))
        .route("/AGENTS.md", get(agents_file))
        .route(
            "/board",
            get(|State(app): State<App>| async move {
                Html(app.page(include_str!("../web/board.html"), "/board"))
            }),
        )
        .route(
            "/avatar.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/avatar.js"),
                )
            }),
        )
        .route(
            "/board.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/board.js"),
                )
            }),
        )
        .route("/api/board", get(board_status))
        .route("/api/board/join", post(board_join))
        .route("/api/board/identities", get(board_identities))
        .route("/api/board/messages", get(board_messages).post(board_post))
        .route("/api/updates/batch", post(report_batch))
        .route("/docs", get(agent_guide))
        .route("/docs/agents.md", get(|| async { AGENT_GUIDE }))
        .route("/api/updates", post(report))
        .route("/api/projects", get(projects))
        .route(
            "/api/projects/{id}",
            put(put_project).get(project).delete(delete_project),
        )
        .route("/projects/{id}", get(project_page))
        .route("/projects/{id}/guide.md", get(project_guide))
        .route("/api/runs", get(runs))
        .route("/api/runs/{id}", get(run_detail))
        .route("/api/events", get(events))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn(local_request))
        .with_state(App {
            store,
            changes,
            board,
        })
}

async fn favicon() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "image/png")],
        include_bytes!("../web/favicon.png").as_slice(),
    )
}

const GUIDE_PAGE: &str = include_str!("../web/guide.html");

impl App {
    /// Fills in the page switcher shared by every page. `current` is the path
    /// of the page being served, or "" when it is none of the listed pages.
    fn page(&self, template: &str, current: &str) -> String {
        let mut nav = String::from(r#"<nav class="topbar-nav" aria-label="Pages">"#);
        let pages = [("/", "Dashboard", true), ("/board", "Board", self.board), ("/docs", "Guide", true)];
        for (path, label, shown) in pages {
            if shown {
                let marker = if path == current { r#" aria-current="page""# } else { "" };
                nav += &format!(r#"<a href="{path}"{marker}>{label}</a>"#);
            }
        }
        nav += "</nav>";
        template.replacen("<!-- NAV -->", &nav, 1)
    }
}

fn raw_link(url: &str) -> String {
    format!(
        r#"<p class="guide-raw"><a href="{}">Plain-text version</a> for agents and scripts.</p>"#,
        escape(url)
    )
}
/// Guides are read on each request; refuse anything implausibly large.
const MAX_GUIDE_BYTES: u64 = 2 * 1024 * 1024;

/// Renders Markdown to HTML. Raw HTML in the source is shown as text, since
/// project guides are files that agents edit.
fn markdown(source: &str) -> String {
    let events = Parser::new_ext(source, Options::ENABLE_TABLES | Options::ENABLE_HEADING_ATTRIBUTES).map(|event| match event {
        MdEvent::Html(text) | MdEvent::InlineHtml(text) => MdEvent::Text(text),
        event => event,
    });
    let mut content = String::new();
    html::push_html(&mut content, events);
    content
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

async fn agent_guide(State(app): State<App>) -> Html<String> {
    Html(
        app.page(GUIDE_PAGE, "/docs")
            .replacen("<!-- RAW -->", &raw_link("/docs/agents.md"), 1)
            .replacen("<!-- GUIDE -->", &markdown(AGENT_GUIDE), 1),
    )
}

async fn projects(State(app): State<App>) -> Result<Json<Vec<Project>>, ApiError> {
    let projects = tokio::task::spawn_blocking(move || app.store.projects())
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
    Ok(Json(projects))
}

async fn find_project(app: App, id: String) -> Result<Project, ApiError> {
    tokio::task::spawn_blocking(move || app.store.project(&id))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "project not found".into()))
}

async fn project(
    State(app): State<App>,
    Path(id): Path<String>,
) -> Result<Json<Project>, ApiError> {
    Ok(Json(find_project(app, id).await?))
}

async fn put_project(
    State(app): State<App>,
    Path(id): Path<String>,
    input: Result<Json<ProjectInput>, JsonRejection>,
) -> Result<Json<Project>, ApiError> {
    let Json(input) = input.map_err(|error| ApiError(error.status(), error.body_text()))?;
    let project = tokio::task::spawn_blocking(move || {
        let project = app.store.put_project(&id, input)?;
        app.changed(Change::Projects);
        Ok::<_, WriteError>(project)
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::write)?;
    Ok(Json(project))
}

async fn delete_project(
    State(app): State<App>,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let deleted = tokio::task::spawn_blocking(move || {
        let deleted = app.store.delete_project(&id)?;
        app.changed(Change::Projects);
        Ok::<_, anyhow::Error>(deleted)
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::internal)?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError(StatusCode::NOT_FOUND, "project not found".into()))
    }
}

/// Reads the project's guide file. `Ok(None)` means the project has no guide.
async fn read_guide(project: &Project) -> Result<Option<String>, ApiError> {
    let Some(path) = project.guide_path.clone() else {
        return Ok(None);
    };
    let missing = || {
        ApiError(
            StatusCode::NOT_FOUND,
            format!("the guide file {path} could not be read"),
        )
    };
    let file = path.clone();
    let read = tokio::task::spawn_blocking(move || {
        if std::fs::metadata(&file)?.len() > MAX_GUIDE_BYTES {
            return Ok(None);
        }
        std::fs::read_to_string(&file).map(Some)
    })
    .await
    .map_err(ApiError::internal)?;
    match read {
        Ok(Some(text)) => Ok(Some(text)),
        Ok(None) => Err(ApiError(
            StatusCode::PAYLOAD_TOO_LARGE,
            "the guide file is larger than 2 MiB".into(),
        )),
        Err(_) => Err(missing()),
    }
}

async fn project_guide(
    State(app): State<App>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let project = find_project(app, id).await?;
    let guide = read_guide(&project)
        .await?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "this project has no guide".into()))?;
    Ok(([(header::CONTENT_TYPE, "text/markdown; charset=utf-8")], guide).into_response())
}

async fn project_page(
    State(app): State<App>,
    Path(id): Path<String>,
) -> Result<Html<String>, ApiError> {
    let template = app.page(GUIDE_PAGE, "");
    let project = find_project(app, id).await?;
    let mut header = format!(
        r#"<section class="project-card"><p class="project-kicker">Project · <code>{}</code></p><h1>{}</h1>"#,
        escape(&project.id),
        escape(&project.name)
    );
    if !project.description.is_empty() {
        header += &format!("<p>{}</p>", escape(&project.description));
    }
    let body = match (&project.guide_path, read_guide(&project).await) {
        (Some(path), Ok(Some(guide))) => {
            header += &format!(
                "<p>Agents in this project read <code>{}</code> before starting.</p>",
                escape(path)
            );
            markdown(&guide)
        }
        (_, Err(ApiError(_, message))) => format!("<p>{}</p>", escape(&message)),
        _ => "<p>This project has no guide file.</p>".into(),
    };
    header += &format!(
        r#"<p><a href="/?project={}">View this project's runs</a></p>"#,
        escape(&project.id)
    );
    header += "</section>";
    let raw = project.guide_url.as_deref().map(raw_link).unwrap_or_default();
    Ok(Html(
        template
            .replacen(
                "<title>Agent integration guide · Pigwatch</title>",
                &format!("<title>{} · Pigwatch</title>", escape(&project.name)),
                1,
            )
            .replacen("<!-- RAW -->", &raw, 1)
            .replacen("<!-- GUIDE -->", &(header + &body), 1),
    ))
}

async fn report(
    State(app): State<App>,
    update: Result<Json<Update>, JsonRejection>,
) -> Result<(StatusCode, Json<RecordedUpdate>), ApiError> {
    let Json(update) = update.map_err(|error| ApiError(error.status(), error.body_text()))?;
    let recorded = tokio::task::spawn_blocking(move || {
        let recorded = app.store.record(update)?;
        app.changed(Change::Run(recorded.run_id.clone()));
        Ok::<_, WriteError>(recorded)
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::write)?;
    Ok((StatusCode::CREATED, Json(recorded)))
}

/// Stores several reports from one request, in order. Reports before an
/// invalid one stay stored; the error names the one that failed.
async fn report_batch(
    State(app): State<App>,
    updates: Result<Json<Vec<Update>>, JsonRejection>,
) -> Result<(StatusCode, Json<Vec<RecordedUpdate>>), ApiError> {
    let Json(updates) = updates.map_err(|error| ApiError(error.status(), error.body_text()))?;
    if updates.is_empty() || updates.len() > 50 {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "send between 1 and 50 updates".into(),
        ));
    }
    let recorded = tokio::task::spawn_blocking(move || {
        let mut recorded = Vec::with_capacity(updates.len());
        let mut failure = None;
        for (index, update) in updates.into_iter().enumerate() {
            match app.store.record(update) {
                Ok(update) => recorded.push(update),
                Err(error) => {
                    failure = Some((index, error));
                    break;
                }
            }
        }
        let mut runs: Vec<&str> = recorded.iter().map(|update| update.run_id.as_str()).collect();
        runs.dedup();
        for run in runs {
            app.changed(Change::Run(run.into()));
        }
        match failure {
            None => Ok(recorded),
            Some((index, error)) => Err((index, error)),
        }
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(|(index, error)| {
        let ApiError(status, message) = ApiError::write(error);
        ApiError(status, format!("update {index}: {message}"))
    })?;
    Ok((StatusCode::CREATED, Json(recorded)))
}

async fn agents_file(State(app): State<App>) -> String {
    if app.board {
        format!("{AGENTS_FILE}{BOARD_AGENTS}")
    } else {
        AGENTS_FILE.into()
    }
}

#[derive(Serialize)]
struct BoardStatus {
    enabled: bool,
    channels: Vec<Channel>,
}

impl App {
    fn require_board(&self) -> Result<(), ApiError> {
        if self.board {
            Ok(())
        } else {
            Err(ApiError(
                StatusCode::NOT_FOUND,
                "the message board is off; the operator turns it on with `pigwatch serve --board`"
                    .into(),
            ))
        }
    }
}

async fn board_status(State(app): State<App>) -> Result<Json<BoardStatus>, ApiError> {
    let enabled = app.board;
    let channels = if enabled {
        tokio::task::spawn_blocking(move || app.store.channels())
            .await
            .map_err(ApiError::internal)?
            .map_err(ApiError::internal)?
    } else {
        Vec::new()
    };
    Ok(Json(BoardStatus { enabled, channels }))
}

async fn board_join(
    State(app): State<App>,
    join: Result<Json<Join>, JsonRejection>,
) -> Result<Json<Identity>, ApiError> {
    app.require_board()?;
    let Json(join) = join.map_err(|error| ApiError(error.status(), error.body_text()))?;
    let identity = tokio::task::spawn_blocking(move || app.store.join_board(join))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::write)?;
    Ok(Json(identity))
}

async fn board_identities(State(app): State<App>) -> Result<Json<Vec<Identity>>, ApiError> {
    app.require_board()?;
    let identities = tokio::task::spawn_blocking(move || app.store.identities())
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
    Ok(Json(identities))
}

async fn board_post(
    State(app): State<App>,
    post: Result<Json<Post>, JsonRejection>,
) -> Result<(StatusCode, Json<Message>), ApiError> {
    app.require_board()?;
    let Json(post) = post.map_err(|error| ApiError(error.status(), error.body_text()))?;
    let message = tokio::task::spawn_blocking(move || {
        let message = app.store.post(post)?;
        app.changed(Change::Board(message.channel.clone()));
        Ok::<_, WriteError>(message)
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(ApiError::write)?;
    Ok((StatusCode::CREATED, Json(message)))
}

/// `YYYY-MM-DD HH:MM` in UTC for a Unix time in milliseconds.
fn utc_minute(milliseconds: i64) -> String {
    let minutes = milliseconds.div_euclid(60_000);
    let (days, minute_of_day) = (minutes.div_euclid(1440), minutes.rem_euclid(1440));
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        minute_of_day / 60,
        minute_of_day % 60
    )
}

/// One line of header per message, then its body: compact for agents to read.
fn page_text(page: &Page) -> String {
    let mut text = String::new();
    for message in &page.messages {
        let reply = message
            .reply_to
            .map_or(String::new(), |id| format!(" re #{id}"));
        text += &format!(
            "#{} [{}] {}{reply} {} UTC\n{}\n\n",
            message.id,
            message.channel,
            message.author,
            utc_minute(message.created_at),
            message.body.trim_end()
        );
    }
    text += &format!(
        "last_id={}{}\n",
        page.last_id,
        if page.more { " more=true" } else { "" }
    );
    text
}

async fn board_messages(
    State(app): State<App>,
    Query(query): Query<MessageQuery>,
) -> Result<Response, ApiError> {
    app.require_board()?;
    let text = query.format.as_deref() == Some("text");
    let page = tokio::task::spawn_blocking(move || app.store.messages(&query))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
    Ok(if text {
        (
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            page_text(&page),
        )
            .into_response()
    } else {
        Json(page).into_response()
    })
}

async fn runs(State(app): State<App>) -> Result<Json<Vec<Run>>, ApiError> {
    let runs = tokio::task::spawn_blocking(move || app.store.runs())
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?;
    Ok(Json(runs))
}

#[derive(Deserialize)]
struct DetailQuery {
    /// Only return updates newer than this update ID.
    after: Option<i64>,
}

async fn run_detail(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(query): Query<DetailQuery>,
) -> Result<Json<RunDetail>, ApiError> {
    let detail = tokio::task::spawn_blocking(move || app.store.detail(&id, query.after))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::internal)?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "run not found".into()))?;
    Ok(Json(detail))
}

async fn events(State(app): State<App>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let receiver = app.changes.subscribe();
    let event = |data: String| Ok(Event::default().event("change").data(data));
    // "all" tells a client to fetch everything: on connecting, on reconnecting,
    // and when it fell too far behind to be told each change.
    let everything = || r#"{"kind":"all"}"#.to_string();
    let updates = stream::unfold(receiver, move |mut receiver| async move {
        let data = match receiver.recv().await {
            Ok(change) => change.json(),
            Err(broadcast::error::RecvError::Lagged(_)) => everything(),
            Err(broadcast::error::RecvError::Closed) => return None,
        };
        Some((event(data), receiver))
    });
    Sse::new(stream::once(async move { event(everything()) }).chain(updates))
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
    fn write(error: WriteError) -> Self {
        match error {
            WriteError::Invalid(message) => Self(StatusCode::UNPROCESSABLE_ENTITY, message.into()),
            WriteError::Storage(error) => Self::internal(error),
        }
    }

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
