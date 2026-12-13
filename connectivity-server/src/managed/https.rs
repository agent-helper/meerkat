use super::{Error, INVALID, Managed, UNAVAILABLE};
use http::{Method, Response, StatusCode, header};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    body::{Bytes, Incoming},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::TokioIo;
use std::{convert::Infallible, sync::Arc, time::Duration};
use tokio::{
    net::TcpListener,
    sync::{OwnedSemaphorePermit, Semaphore},
    task::JoinSet,
};
use tokio_rustls::TlsAcceptor;

const MAX_CONNECTIONS: usize = 64;
const MAX_REQUEST_BYTES: usize = 16 * 1024;
const REQUEST_BUDGET: Duration = Duration::from_secs(5);

pub(crate) async fn serve(
    listener: TcpListener,
    tls: rustls::ServerConfig,
    managed: Arc<Managed>,
) -> Result<(), Error> {
    let tls = TlsAcceptor::from(Arc::new(tls));
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            _ = connections.join_next(), if !connections.is_empty() => {}
            stream = listener.accept() => {
                let (stream, _) = stream.map_err(|_| Error::Start)?;
                let Ok(slot) = slots.clone().try_acquire_owned() else { continue; };
                let tls = tls.clone();
                let managed = managed.clone();
                let slot = Arc::new(slot);
                connections.spawn(async move {
                    let _ = tokio::time::timeout(REQUEST_BUDGET, async {
                        if let Ok(stream) = tls.accept(stream).await {
                            let service = service_fn(|request| {
                                handle(request, managed.clone(), slot.clone())
                            });
                            let _ = http1::Builder::new()
                                .keep_alive(false)
                                .max_buf_size(MAX_REQUEST_BYTES)
                                .serve_connection(TokioIo::new(stream), service)
                                .await;
                        }
                    }).await;
                });
            }
        }
    }
}

async fn handle(
    request: hyper::Request<Incoming>,
    managed: Arc<Managed>,
    slot: Arc<OwnedSemaphorePermit>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let (parts, body) = request.into_parts();
    let result = if parts.method != Method::POST {
        Err(StatusCode::METHOD_NOT_ALLOWED)
    } else if parts.uri.query().is_some() {
        Err(INVALID)
    } else if let Some(operation) = parts.uri.path().strip_prefix("/v1/managed/") {
        match Limited::new(body, MAX_REQUEST_BYTES).collect().await {
            Ok(body) => {
                let operation = operation.to_owned();
                tokio::task::spawn_blocking(move || {
                    let _slot = slot;
                    managed.dispatch(&operation, &parts.headers, &body.to_bytes())
                })
                .await
                .unwrap_or(Err(UNAVAILABLE))
            }
            Err(_) => Err(StatusCode::PAYLOAD_TOO_LARGE),
        }
    } else {
        Err(StatusCode::NOT_FOUND)
    };
    let (status, body) = match result {
        Ok(data) => (StatusCode::OK, data.to_string()),
        Err(status) => (status, "{}".to_owned()),
    };
    Ok(Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Full::new(Bytes::from(body)))
        .expect("static response headers"))
}
