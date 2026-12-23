//! Serves the remote router below `--base-path`.

use axum::Router;
use axum::extract::Request;
use axum::http::header::LOCATION;
use axum::http::uri::PathAndQuery;
use axum::http::{HeaderValue, Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Response};

use super::{refuse_secret_query, secure_headers};
use crate::server::ApiError;

/// What a request path means below a base path.
#[derive(Debug, PartialEq, Eq)]
enum Placed {
    /// The base path itself, without the final slash.
    Bare,
    /// The path and query that the router sees.
    Inside(PathAndQuery),
    Outside,
}

/// Compares bytes and decodes nothing: `/%65zdl`, `/EZDL` and `/x/../ezdl` are outside `/ezdl`.
fn place(base: &str, uri: &Uri) -> Placed {
    let Some(rest) = uri.path().strip_prefix(base) else {
        return Placed::Outside;
    };
    if rest.is_empty() {
        return Placed::Bare;
    }
    if !rest.starts_with('/') {
        return Placed::Outside;
    }
    let inner = uri
        .query()
        .map_or_else(|| rest.parse(), |query| format!("{rest}?{query}").parse());
    inner.map_or(Placed::Outside, Placed::Inside)
}

fn not_found() -> Response {
    secure_headers(ApiError::not_found("not found").into_response())
}

/// Wraps `inner` so that it is reachable only below `base`, which must be a valid base path.
///
/// The prefix is removed once, before `inner` routes the request. Routing, the Web UI,
/// authentication and the route policy therefore see the same path as without a base path.
pub(crate) fn mount(inner: Router, base: &str) -> Router {
    let base: std::sync::Arc<str> = base.into();
    let strip = move |mut req: Request, next: Next| {
        let base = std::sync::Arc::clone(&base);
        async move {
            // `inner` checks this too, but never sees the requests answered here.
            if let Some(refusal) = refuse_secret_query(req.uri()) {
                return refusal;
            }
            match place(&base, req.uri()) {
                Placed::Inside(path_and_query) => {
                    let mut parts = req.uri().clone().into_parts();
                    parts.path_and_query = Some(path_and_query);
                    let Ok(uri) = Uri::from_parts(parts) else {
                        return not_found();
                    };
                    *req.uri_mut() = uri;
                    next.run(req).await
                }
                Placed::Bare if matches!(*req.method(), Method::GET | Method::HEAD) => {
                    redirect_to_slash(&base)
                }
                Placed::Bare | Placed::Outside => not_found(),
            }
        }
    };
    // The outer router has no routes of its own, so the layer runs before any routing.
    Router::new()
        .fallback_service(inner)
        .layer(axum::middleware::from_fn(strip))
}

/// `/ezdl` -> `/ezdl/`, on the same origin and without the query.
fn redirect_to_slash(base: &str) -> Response {
    let Ok(location) = HeaderValue::from_str(&format!("{base}/")) else {
        return not_found();
    };
    let mut resp = StatusCode::TEMPORARY_REDIRECT.into_response();
    resp.headers_mut().insert(LOCATION, location);
    secure_headers(resp)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_prefix_is_removed_once_and_never_decoded() {
        let inside = |path: &str| Placed::Inside(path.parse().unwrap());
        for (path, expected) in [
            ("/ezdl", Placed::Bare),
            ("/ezdl?a=b", Placed::Bare),
            ("/ezdl/", inside("/")),
            ("/ezdl/v1/health", inside("/v1/health")),
            ("/ezdl/v1/events?a=%2f", inside("/v1/events?a=%2f")),
            ("/ezdl/ezdl/v1/health", inside("/ezdl/v1/health")),
            ("/ezdl//v1/health", inside("//v1/health")),
            ("/ezdl/../v1/health", inside("/../v1/health")),
            ("/", Placed::Outside),
            ("/v1/health", Placed::Outside),
            ("/ezdl-evil/v1/health", Placed::Outside),
            ("/ezdlv1/health", Placed::Outside),
            ("/EZDL/v1/health", Placed::Outside),
            ("/%65zdl/v1/health", Placed::Outside),
            ("/ezdl%2fv1/health", Placed::Outside),
            ("//ezdl/v1/health", Placed::Outside),
            ("/./ezdl/v1/health", Placed::Outside),
            ("/x/../ezdl/v1/health", Placed::Outside),
            ("*", Placed::Outside),
        ] {
            assert_eq!(place("/ezdl", &path.parse().unwrap()), expected, "{path}");
        }
        // HTTP/2 requests carry scheme and authority; only the path counts.
        let absolute = "https://ezdl.example/ezdl/v1/health".parse().unwrap();
        assert_eq!(place("/ezdl", &absolute), inside("/v1/health"));
    }
}
