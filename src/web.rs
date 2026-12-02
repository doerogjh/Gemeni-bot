//! Serves embedded PWA assets generated at compile time by `build.rs`.

use axum::{
    body::Body,
    extract::Path,
    http::{header, HeaderMap, Response, StatusCode},
    response::IntoResponse,
};

include!(concat!(env!("OUT_DIR"), "/assets.rs"));

pub fn build_id() -> &'static str {
    BUILD_ID
}

pub async fn index_handler(headers: HeaderMap) -> Response<Body> {
    serve_asset("/index.html", &headers)
}

pub async fn sw_handler(headers: HeaderMap) -> Response<Body> {
    serve_asset("/sw.js", &headers)
}

pub async fn manifest_handler(headers: HeaderMap) -> Response<Body> {
    serve_asset("/manifest.json", &headers)
}

pub async fn asset_handler(Path(rest): Path<String>, headers: HeaderMap) -> Response<Body> {
    let url = format!("/{}", rest.trim_start_matches('/'));
    serve_asset(&url, &headers)
}

fn serve_asset(url: &str, req_headers: &HeaderMap) -> Response<Body> {
    let Some((_, bytes, mime)) = ASSETS.iter().find(|(u, _, _)| *u == url) else {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    };

    let etag = format!("\"{}\"", BUILD_ID);
    let is_no_cache = url == "/index.html" || url == "/sw.js";

    if !is_no_cache {
        if let Some(inm) = req_headers
            .get(header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
        {
            if inm == etag {
                return Response::builder()
                    .status(StatusCode::NOT_MODIFIED)
                    .header(header::ETAG, etag)
                    .body(Body::empty())
                    .unwrap();
            }
        }
    }

    let cache_ctrl = if is_no_cache {
        "no-cache, must-revalidate"
    } else if url.starts_with("/fonts/") {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600, must-revalidate"
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, *mime)
        .header(header::CACHE_CONTROL, cache_ctrl)
        .header(header::ETAG, etag)
        .body(Body::from(*bytes))
        .unwrap()
}
