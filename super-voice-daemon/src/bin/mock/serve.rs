// SPDX-License-Identifier: GPL-3.0-only
//! How a mock backend serves its router where the daemon expects it: on the
//! Unix socket at `SUPER_VOICE_BACKEND_SOCKET`, or on Windows on the named
//! pipe the daemon made and handed down in `SUPER_VOICE_BACKEND_PIPE_HANDLE`.
//! Shared by `mock_backend` and `mock_tts_backend` through `#[path]`.

use axum::Router;
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;

/// Serve `app` until the daemon stops this process.
#[cfg(unix)]
pub async fn serve(app: Router) {
    let socket = std::env::var("SUPER_VOICE_BACKEND_SOCKET").expect("SUPER_VOICE_BACKEND_SOCKET");
    if let Some(parent) = std::path::Path::new(&socket).parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let _ = std::fs::remove_file(&socket);
    let listener = tokio::net::UnixListener::bind(&socket).expect("bind socket");
    loop {
        let (stream, _) = listener.accept().await.expect("accept");
        connection(app.clone(), stream);
    }
}

/// Serve `app` until the daemon stops this process.
///
/// The daemon makes the pipe's first instance and hands it down, since the
/// sandbox lets this process make only further instances of that pipe. Each
/// next one is made as the last is taken, as a real backend does.
#[cfg(windows)]
pub async fn serve(app: Router) {
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    let name = std::env::var("SUPER_VOICE_BACKEND_SOCKET").expect("SUPER_VOICE_BACKEND_SOCKET");
    let handle: usize = std::env::var("SUPER_VOICE_BACKEND_PIPE_HANDLE")
        .expect("SUPER_VOICE_BACKEND_PIPE_HANDLE")
        .parse()
        .expect("a pipe handle, in decimal");
    // SAFETY: the daemon handed this handle down for this process to serve,
    // and nothing else here owns it.
    let mut next =
        unsafe { NamedPipeServer::from_raw_handle(handle as std::os::windows::io::RawHandle) }
            .expect("the handed-down pipe instance");
    loop {
        next.connect().await.expect("accept");
        let following = ServerOptions::new()
            .create(&name)
            .expect("another instance of the pipe");
        connection(app.clone(), std::mem::replace(&mut next, following));
    }
}

/// Answer one connection's requests on a task of its own. A request may
/// upgrade, as a realtime session does.
fn connection<S>(app: Router, stream: S)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
{
    tokio::spawn(async move {
        let _ = hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(stream), TowerToHyperService::new(app))
            .with_upgrades()
            .await;
    });
}
