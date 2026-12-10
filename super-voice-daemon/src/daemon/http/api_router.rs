// SPDX-License-Identifier: GPL-3.0-only
//! Registering a route, with its `OpenAPI` documentation or without it.
//!
//! Every `/v1` route is registered once, through [`routes!`], which reads the
//! path and methods off the `#[utoipa::path]` attribute on the handler it
//! names. What it is registered on is the caller's choice of [`ApiRouter`]:
//!
//! 1. An [`OpenApiRouter`] collects each route's documentation as the route is
//!    registered. `gen_openapi` and the contract tests build the document this
//!    way.
//! 2. An [`axum::Router`] takes the path and methods and nothing else. The
//!    daemon serves this one. It never builds the document, and since nothing
//!    it runs reaches the code that would, the linker leaves that code out of
//!    its binary.
//!
//! Both are built from the same registrations, so the daemon serves the routes
//! the document describes and no others.

use axum::extract::Request;
use axum::handler::Handler;
use axum::response::IntoResponse;
use axum::routing::{MethodRouter, Route};
use std::convert::Infallible;
use tower::{Layer, Service};
use utoipa_axum::PathItemExt;
use utoipa_axum::router::{OpenApiRouter, UtoipaMethodRouter};

/// A router that takes routes from [`routes!`]: an [`OpenApiRouter`], which
/// documents them too, or an [`axum::Router`], which only serves them.
pub(crate) trait ApiRouter<S>: Sized {
    /// An empty router.
    fn new() -> Self;

    /// An empty router whose document starts from `D`'s.
    fn with_openapi<D: utoipa::OpenApi>() -> Self;

    /// Register the handlers one [`routes!`] names.
    fn routes<D, U>(self, routes: Routes<D, U>) -> Self
    where
        D: FnOnce() -> UtoipaMethodRouter<S>,
        U: FnOnce() -> Undocumented<S>;

    /// [`axum::Router::merge`].
    #[must_use]
    fn merge(self, other: Self) -> Self;

    /// [`axum::Router::nest`].
    #[must_use]
    fn nest(self, path: &str, other: Self) -> Self;

    /// [`axum::Router::layer`].
    #[must_use]
    fn layer<L>(self, layer: L) -> Self
    where
        L: Layer<Route> + Clone + Send + Sync + 'static,
        L::Service: Service<Request> + Clone + Send + Sync + 'static,
        <L::Service as Service<Request>>::Response: IntoResponse + 'static,
        <L::Service as Service<Request>>::Error: Into<Infallible> + 'static,
        <L::Service as Service<Request>>::Future: Send + 'static;
}

/// What one [`routes!`] names, both ways: `documented` is what
/// [`utoipa_axum::routes!`] makes of it, and `undocumented` only the paths and
/// one [`MethodRouter`] serving every handler. Neither is made until a router
/// asks, so each router's code reaches only its own.
pub(crate) struct Routes<D, U> {
    documented: D,
    undocumented: U,
}

impl<D, U> Routes<D, U> {
    /// Called by [`routes!`].
    pub(crate) fn new(documented: D, undocumented: U) -> Self {
        Self {
            documented,
            undocumented,
        }
    }
}

/// The routes one [`routes!`] names, without their documentation: each path a
/// handler declares, and one [`MethodRouter`] serving every handler.
pub(crate) struct Undocumented<S> {
    paths: Vec<String>,
    method_router: MethodRouter<S>,
}

impl<S> Undocumented<S>
where
    S: Clone + Send + Sync + 'static,
{
    /// Called by [`routes!`].
    pub(crate) fn new() -> Self {
        Self {
            paths: Vec::new(),
            method_router: MethodRouter::new(),
        }
    }

    /// Add `handler` on the path and methods its `#[utoipa::path]` declares,
    /// which `P` carries. Called by [`routes!`] for each handler it names.
    #[must_use]
    pub(crate) fn handler<P, H, T>(mut self, handler: &H) -> Self
    where
        P: utoipa::Path,
        H: Handler<T, S>,
        T: 'static,
    {
        for method in P::methods() {
            self.method_router = self
                .method_router
                .on(method.to_method_filter(), handler.clone());
        }
        let path = P::path();
        if !self.paths.contains(&path) {
            self.paths.push(path);
        }
        self
    }
}

impl<S> ApiRouter<S> for OpenApiRouter<S>
where
    S: Clone + Send + Sync + 'static,
{
    fn new() -> Self {
        OpenApiRouter::new()
    }

    fn with_openapi<D: utoipa::OpenApi>() -> Self {
        OpenApiRouter::with_openapi(D::openapi())
    }

    fn routes<D, U>(self, routes: Routes<D, U>) -> Self
    where
        D: FnOnce() -> UtoipaMethodRouter<S>,
        U: FnOnce() -> Undocumented<S>,
    {
        OpenApiRouter::routes(self, (routes.documented)())
    }

    fn merge(self, other: Self) -> Self {
        OpenApiRouter::merge(self, other)
    }

    fn nest(self, path: &str, other: Self) -> Self {
        OpenApiRouter::nest(self, path, other)
    }

    fn layer<L>(self, layer: L) -> Self
    where
        L: Layer<Route> + Clone + Send + Sync + 'static,
        L::Service: Service<Request> + Clone + Send + Sync + 'static,
        <L::Service as Service<Request>>::Response: IntoResponse + 'static,
        <L::Service as Service<Request>>::Error: Into<Infallible> + 'static,
        <L::Service as Service<Request>>::Future: Send + 'static,
    {
        OpenApiRouter::layer(self, layer)
    }
}

impl<S> ApiRouter<S> for axum::Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    fn new() -> Self {
        axum::Router::new()
    }

    fn with_openapi<D: utoipa::OpenApi>() -> Self {
        axum::Router::new()
    }

    /// The same routes [`OpenApiRouter::routes`] registers: the one
    /// [`MethodRouter`] on every path the handlers declare, an empty path
    /// standing for `/`.
    fn routes<D, U>(self, routes: Routes<D, U>) -> Self
    where
        D: FnOnce() -> UtoipaMethodRouter<S>,
        U: FnOnce() -> Undocumented<S>,
    {
        let Undocumented {
            paths,
            method_router,
        } = (routes.undocumented)();
        paths.iter().fold(self, |router, path| {
            let path = if path.is_empty() { "/" } else { path };
            router.route(path, method_router.clone())
        })
    }

    fn merge(self, other: Self) -> Self {
        axum::Router::merge(self, other)
    }

    fn nest(self, path: &str, other: Self) -> Self {
        axum::Router::nest(self, path, other)
    }

    fn layer<L>(self, layer: L) -> Self
    where
        L: Layer<Route> + Clone + Send + Sync + 'static,
        L::Service: Service<Request> + Clone + Send + Sync + 'static,
        <L::Service as Service<Request>>::Response: IntoResponse + 'static,
        <L::Service as Service<Request>>::Error: Into<Infallible> + 'static,
        <L::Service as Service<Request>>::Future: Send + 'static,
    {
        axum::Router::layer(self, layer)
    }
}

/// Name handlers for an [`ApiRouter`]'s `routes`, each served on the path and
/// methods its `#[utoipa::path]` declares. Handlers named together share one
/// [`MethodRouter`], as with [`utoipa_axum::routes!`].
macro_rules! routes {
    ($($($segment:ident)::+),+ $(,)?) => {
        $crate::daemon::http::api_router::Routes::new(
            || ::utoipa_axum::routes!($($($segment)::+),+),
            || {
                $crate::daemon::http::api_router::Undocumented::new()
                    $(.handler::<$crate::daemon::http::api_router::path_struct!([] $($segment)::+), _, _>(
                        &$($segment)::+
                    ))+
            },
        )
    };
}
pub(crate) use routes;

/// The type `#[utoipa::path]` declares for the handler at `a::b::handler`:
/// `a::b::__path_handler`.
macro_rules! path_struct {
    ([$($module:ident)*] $handler:ident) => {
        ::utoipa_axum::paste! { $($module::)* [<__path_ $handler>] }
    };
    ([$($module:ident)*] $first:ident :: $($rest:ident)::+) => {
        $crate::daemon::http::api_router::path_struct!([$($module)* $first] $($rest)::+)
    };
}
pub(crate) use path_struct;
