//! `dps150 web`: browser UI and JSON API for all devices.
//!
//! | method | path                              | body                     |
//! |--------|-----------------------------------|--------------------------|
//! | GET    | /api/devices                      |                          |
//! | POST   | /api/devices/{id}/output          | `{"on": true}`           |
//! | POST   | /api/devices/{id}/setpoint        | `{"voltage": 5, "current": 1}` (either optional) |
//! | GET    | /api/devices/{id}/presets         |                          |
//! | POST   | /api/devices/{id}/presets/{n}     | `{"voltage": .., "current": ..}` |
//! | POST   | /api/devices/{id}/presets/{n}/load|                          |
//! | POST   | /api/devices/{id}/save            |                          |
//! | POST   | /api/devices/{id}/scpi            | `{"command": "MEAS:ALL?"}` |
//! | POST   | /api/devices/{id}/firmware        | the image (`application/octet-stream`) |
//! | POST   | /api/devices/{id}/firmware/latest | (downloads the latest GitHub release) |
//! | GET    | /api/firmware/latest              | latest release: `{"tag", "url", "size"}` |
//!
//! A firmware update answers when the device is back (up to about a minute) with
//! `{"old_version": .., "new_version": ..}`.
//!
//! Errors: HTTP 400 with `{"error": "..."}`.

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::Result;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};

use crate::backend::{Backend, ErrorBody, OutputBody, ScpiBody, ScpiReply, SetBody};
use crate::firmware;

type Shared = Arc<dyn Backend>;

struct ApiError(anyhow::Error);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (StatusCode::BAD_REQUEST, Json(ErrorBody { error: format!("{:#}", self.0) })).into_response()
    }
}

type ApiResult<T> = std::result::Result<Json<T>, ApiError>;

/// Runs a blocking backend call off the async runtime.
async fn blocking<T: Send + 'static>(
    b: Shared,
    f: impl FnOnce(&dyn Backend) -> Result<T> + Send + 'static,
) -> ApiResult<T> {
    match tokio::task::spawn_blocking(move || f(b.as_ref())).await {
        Ok(Ok(v)) => Ok(Json(v)),
        Ok(Err(e)) => Err(ApiError(e)),
        Err(e) => Err(ApiError(anyhow::anyhow!("internal error: {e}"))),
    }
}

pub fn router(b: Shared) -> Router {
    Router::new()
        .route("/", get(|| async { Html(INDEX_HTML) }))
        .route("/api/devices", get(|State(b): State<Shared>| blocking(b, |b| b.devices())))
        .route(
            "/api/devices/{id}/output",
            post(|State(b): State<Shared>, Path(id): Path<String>, Json(o): Json<OutputBody>| {
                blocking(b, move |b| b.set_output(&id, o.on))
            }),
        )
        .route(
            "/api/devices/{id}/setpoint",
            post(|State(b): State<Shared>, Path(id): Path<String>, Json(s): Json<SetBody>| {
                blocking(b, move |b| b.set_setpoint(&id, s.voltage, s.current))
            }),
        )
        .route(
            "/api/devices/{id}/presets",
            get(|State(b): State<Shared>, Path(id): Path<String>| blocking(b, move |b| b.presets(&id))),
        )
        .route(
            "/api/devices/{id}/presets/{n}",
            post(|State(b): State<Shared>, Path((id, n)): Path<(String, u8)>, Json(s): Json<SetBody>| {
                blocking(b, move |b| b.set_preset(&id, n, s.voltage, s.current))
            }),
        )
        .route(
            "/api/devices/{id}/presets/{n}/load",
            post(|State(b): State<Shared>, Path((id, n)): Path<(String, u8)>| blocking(b, move |b| b.load_preset(&id, n))),
        )
        .route(
            "/api/devices/{id}/save",
            post(|State(b): State<Shared>, Path(id): Path<String>| blocking(b, move |b| b.save(&id))),
        )
        .route(
            "/api/devices/{id}/scpi",
            post(|State(b): State<Shared>, Path(id): Path<String>, Json(c): Json<ScpiBody>| {
                blocking(b, move |b| b.scpi(&id, &c.command).map(|reply| ScpiReply { reply }))
            }),
        )
        .route(
            "/api/devices/{id}/firmware",
            post(|State(b): State<Shared>, Path(id): Path<String>, image: Bytes| {
                blocking(b, move |b| b.update_firmware(&id, &image, &|m| eprintln!("update {id}: {m}")))
            }),
        )
        .route(
            "/api/devices/{id}/firmware/latest",
            post(|State(b): State<Shared>, Path(id): Path<String>| {
                blocking(b, move |b| {
                    let r = firmware::latest_release()?;
                    eprintln!("update {id}: downloading {}", r.tag);
                    let image = firmware::download(&r)?;
                    b.update_firmware(&id, &image, &|m| eprintln!("update {id}: {m}"))
                })
            }),
        )
        .route("/api/firmware/latest", get(|State(b): State<Shared>| blocking(b, |_| firmware::latest_release())))
        .with_state(b)
}

pub fn serve(b: Shared, addr: SocketAddr) -> Result<()> {
    if !addr.ip().is_loopback() {
        eprintln!(
            "warning: listening on {addr}: everyone who can reach this address can switch the outputs (there is no login)"
        );
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(addr).await?;
        eprintln!("DPS-150 web UI on http://{addr}/  (Ctrl+C to stop)");
        axum::serve(listener, router(b))
            .with_graceful_shutdown(async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await?;
        Ok(())
    })
}

/// Starts the server on a background thread (for `dps150 tui --web`).
pub fn spawn(b: Shared, addr: SocketAddr) -> Result<()> {
    let std_listener = std::net::TcpListener::bind(addr)?;
    std_listener.set_nonblocking(true)?;
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime");
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(std_listener).expect("listener");
            let _ = axum::serve(listener, router(b)).await;
        });
    });
    Ok(())
}

const INDEX_HTML: &str = include_str!("web/index.html");
