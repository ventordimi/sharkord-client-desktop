//! Pictures of a server behind a proxy, for the app's own screens. Those have
//! no proxy, so the app fetches for them.

use crate::server_info;
use crate::servers;
use crate::state::AppState;
use crate::views::SHELL;
use std::time::Duration;
use tauri::http::{Request, Response, StatusCode};
use tauri::{AppHandle, Manager, UriSchemeContext, UriSchemeResponder};
use url::Url;

pub const SCHEME: &str = "media";

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BYTES: u64 = 32 * 1024 * 1024;

struct Picture {
    kind: String,
    bytes: Vec<u8>,
}

/// `http://media.localhost/<server id>?url=<address of the picture>`
pub fn answer(
    context: UriSchemeContext<'_, tauri::DynRuntime>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let app = context.app_handle().clone();
    let is_shell = context.webview_label() == SHELL;

    tauri::async_runtime::spawn(async move {
        let picture = if is_shell {
            fetch(&app, &request.uri().to_string()).await
        } else {
            None
        };
        let response = match picture {
            Some(Picture { kind, bytes }) => Response::builder().header("Content-Type", kind).body(bytes),
            None => Response::builder().status(StatusCode::NOT_FOUND).body(Vec::new()),
        };

        if let Ok(response) = response {
            responder.respond(response);
        }
    });
}

async fn fetch(app: &AppHandle, request: &str) -> Option<Picture> {
    let request = Url::parse(request).ok()?;
    let id = request.path_segments()?.next()?;
    let (_, address) = request.query_pairs().find(|(name, _)| name == "url")?;
    let address = Url::parse(&address).ok()?;
    let server = app.state::<AppState>().server(id)?;

    if address.origin() != Url::parse(&server.url).ok()?.origin() {
        return None;
    }

    let port = servers::relay(app, &server).await.ok()?;
    let response = server_info::client(port, TIMEOUT)
        .ok()?
        .get(address)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let kind = response.headers().get("Content-Type")?.to_str().ok()?.to_string();

    if !kind.starts_with("image/") {
        return None;
    }

    Some(Picture {
        kind,
        bytes: server_info::body(response, MAX_BYTES as usize).await?,
    })
}
