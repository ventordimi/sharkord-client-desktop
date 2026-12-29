//! Files of the app for the servers' pages: the noise filter and the plugins.
//! `http://files.localhost/noise-filter/worker.js`, `…/plugins/<id>.js`

use crate::plugins;
use tauri::http::{Request, Response, StatusCode};
use tauri::{AppHandle, UriSchemeContext, UriSchemeResponder};

pub const SCHEME: &str = "files";

pub fn answer(
    context: UriSchemeContext<'_, tauri::DynRuntime>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let app = context.app_handle().clone();
    let path = request.uri().path().trim_start_matches('/').to_string();

    tauri::async_runtime::spawn_blocking(move || {
        // nothing in them is a secret, any page may read them
        let builder = Response::builder().header("Access-Control-Allow-Origin", "*");
        let response = match find(&app, &path) {
            Some((kind, bytes)) => builder.header("Content-Type", kind).body(bytes),
            None => builder.status(StatusCode::NOT_FOUND).body(Vec::new()),
        };

        if let Ok(response) = response {
            responder.respond(response);
        }
    });
}

fn find(app: &AppHandle, path: &str) -> Option<(String, Vec<u8>)> {
    if let Some(id) = path
        .strip_prefix("plugins/")
        .and_then(|name| name.strip_suffix(".js"))
    {
        return Some(("text/javascript".into(), plugins::script(id)?));
    }

    if !path.starts_with("noise-filter/") {
        return None;
    }

    let asset = app.asset_resolver().get(path.to_string())?;

    Some((asset.mime_type, asset.bytes))
}
