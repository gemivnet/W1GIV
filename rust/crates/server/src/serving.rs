//! The listener and how long a client may take. `axum::serve` has no limits; Node, which the TypeScript server runs on,
//! closes a connection whose headers do not arrive within 60 s. A request body is given up on when nothing of it has come
//! for a while (an upload that keeps moving goes on, however long), and may be no bigger than the 20 MB the TypeScript
//! server reads. Answers have no limit: event streams, the long poll of `/api/vna/agent` and sound streams stay open.
//!
//! Tests shorten the limits with `W1GIV_HEADER_TIMEOUT_MS` and `W1GIV_BODY_IDLE_MS`.

use crate::respond::{Asked, Reply, finish};
use crate::routes::write::MAX_BODY;
use crate::state::AppState;
use axum::body::{Body, Bytes, HttpBody};
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, Response};
use axum::{Extension, Router};
use http_body::{Frame, SizeHint};
use http_body_util::BodyExt;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::time::Sleep;

fn limit(app: &AppState, name: &str, dflt: u64) -> Duration {
    let ms = app
        .settings
        .var(name)
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|ms| *ms > 0)
        .unwrap_or(dflt);
    Duration::from_millis(ms)
}

/// The time the headers of a request may take (Node's `headersTimeout`).
pub fn header_timeout(app: &AppState) -> Duration {
    limit(app, "W1GIV_HEADER_TIMEOUT_MS", 60_000)
}

/// Accept connections for ever, HTTP/1 with a limit on the headers.
pub async fn accept(listener: TcpListener, router: Router, headers_within: Duration) {
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                // out of file handles and the like: wait, do not spin
                tracing::error!("accept: {e}");
                tokio::time::sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        let _ = stream.set_nodelay(true);
        let service = TowerToHyperService::new(
            router
                .clone()
                .layer(Extension(ConnectInfo::<SocketAddr>(peer))),
        );
        tokio::spawn(async move {
            let mut http = hyper::server::conn::http1::Builder::new();
            http.timer(TokioTimer::new())
                .header_read_timeout(headers_within)
                // a client may shut its sending side after its request and still wait for the answer
                .half_close(true);
            // an error here is the client's: a broken or slow request
            let _ = http.serve_connection(TokioIo::new(stream), service).await;
        });
    }
}

/// Request bodies held in memory at once, in KiB: six of the largest size.
pub const BODY_ROOM_KIB: usize = 6 * MAX_BODY / 1024;
/// Large bodies being worked on at once, in KiB: parsed, one takes many times its size (an import's records six), so
/// one of the largest, or several that add up to it. Measured, not a bound: 24 imports of 15 MB at once peaked at
/// 453 MB in the reviewer's debug build, at 248 MB (273 after a 12,000-contact import) in another run of one. What
/// stays afterwards is glibc's: about 100 MB resident 3 s later, its arenas holding 75 to 85 MB nearly all free
/// (`malloc_info`), and `malloc_trim` gave 22 to 35 MB of it back.
pub const WORK_ROOM_KIB: usize = MAX_BODY / 1024;
/// Bodies up to this size never wait for room (what commands the radio is far smaller).
const ALWAYS_ROOM: usize = 1 << 20;
/// A body that holds room arrives at least this fast on average (bytes a second), after [`GRACE_MS`]: 15 MB at
/// 50 KB a second passes, a sender dripping bytes does not keep others out.
const MIN_RATE: u64 = 30 * 1024;
const GRACE_MS: u64 = 60_000;

/// What an accepted write holds until it is answered.
pub struct Held {
    _room: Option<tokio::sync::OwnedSemaphorePermit>,
    _work: Option<tokio::sync::OwnedSemaphorePermit>,
    _writing: Writing,
}

/// Counts a write whose body is here: a stop waits for it.
struct Writing(Arc<AppState>);

impl Drop for Writing {
    fn drop(&mut self) {
        self.0.writing.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Room for `size` bytes of a large body in one of the semaphores.
async fn take(
    room: &Arc<tokio::sync::Semaphore>,
    size: usize,
) -> Option<tokio::sync::OwnedSemaphorePermit> {
    let kib = u32::try_from(size.min(MAX_BODY).div_ceil(1024)).unwrap_or(u32::MAX);
    room.clone().acquire_many_owned(kib).await.ok()
}

/// Read the body of a write into memory. A large one first waits for room (Err, the answer to give, when none came
/// free within a minute), must keep coming at [`MIN_RATE`], and then waits its turn to be worked on.
pub async fn read_write_body(
    app: &Arc<AppState>,
    headers: &axum::http::HeaderMap,
    mut body: Body,
) -> Result<(Vec<u8>, Held), Box<Response<Body>>> {
    let declared = headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok());
    // no length given: it may grow to the most
    let size = declared.unwrap_or_else(|| {
        if headers.contains_key("transfer-encoding") {
            MAX_BODY
        } else {
            0
        }
    });
    let large = size > ALWAYS_ROOM;
    let room = if large {
        let wait = limit(app, "W1GIV_BODY_ROOM_WAIT_MS", 60_000);
        match tokio::time::timeout(wait, take(&app.body_room, size)).await {
            Ok(Some(p)) => Some(p),
            _ => {
                return Err(Box::new(refusal(
                    503,
                    "too many large requests at once; try again in a moment",
                )));
            }
        }
    } else {
        None
    };
    let grace = limit(app, "W1GIV_BODY_GRACE_MS", GRACE_MS);
    let rate = app
        .settings
        .var("W1GIV_BODY_MIN_RATE")
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|r| *r > 0)
        .unwrap_or(MIN_RATE);
    let started = tokio::time::Instant::now();
    // room for all of it at once, so that no second copy is made
    let mut bytes = Vec::with_capacity(declared.unwrap_or(0).min(MAX_BODY));
    loop {
        let next = body.frame();
        let frame = if large {
            let allowed = grace + Duration::from_millis(bytes.len() as u64 * 1000 / rate);
            match tokio::time::timeout_at(started + allowed, next).await {
                Ok(f) => f,
                Err(_) => return Err(Box::new(too_slow())),
            }
        } else {
            next.await
        };
        match frame {
            None => break,
            Some(Ok(f)) => {
                if let Ok(data) = f.into_data() {
                    if bytes.len() + data.len() > MAX_BODY {
                        return Err(Box::new(too_big()));
                    }
                    bytes.extend_from_slice(&data);
                }
            }
            Some(Err(e)) if timed_out(&e) => return Err(Box::new(too_slow())),
            Some(Err(_)) => return Err(Box::new(too_big())),
        }
    }
    app.writing.fetch_add(1, Ordering::SeqCst);
    let writing = Writing(app.clone());
    let work = if large {
        // bounded too: what is ahead may be waiting for a busy log
        let wait = limit(app, "W1GIV_BODY_ROOM_WAIT_MS", 60_000);
        match tokio::time::timeout(wait, take(&app.work_room, bytes.len())).await {
            Ok(Some(p)) => Some(p),
            _ => {
                return Err(Box::new(refusal(
                    503,
                    "too many large requests at once; try again in a moment",
                )));
            }
        }
    } else {
        None
    };
    Ok((
        bytes,
        Held {
            _room: room,
            _work: work,
            _writing: writing,
        },
    ))
}

/// A request body stopped coming.
#[derive(Debug)]
pub struct TimedOut;

impl std::fmt::Display for TimedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the request body took too long")
    }
}

impl std::error::Error for TimedOut {}

/// A request body grew past [`MAX_BODY`].
#[derive(Debug)]
pub struct TooBig;

impl std::fmt::Display for TooBig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("body too large")
    }
}

impl std::error::Error for TooBig {}

/// The 413 for it; the connection is closed, the rest of the body is not read.
pub fn too_big() -> Response<Body> {
    refusal(413, "body too large")
}

fn refusal(status: u16, error: &str) -> Response<Body> {
    let asked = Asked {
        method: Method::POST,
        if_none_match: None,
        accept_encoding: None,
    };
    let mut res = finish(
        &asked,
        Reply::json(status, &serde_json::json!({ "error": error })),
    );
    res.headers_mut()
        .insert("connection", axum::http::HeaderValue::from_static("close"));
    res
}

/// Whether an error from reading a body, or from passing it on, is [`TimedOut`].
pub fn timed_out(e: &(dyn std::error::Error + 'static)) -> bool {
    caused_by::<TimedOut>(e)
}

/// Whether it is [`TooBig`].
pub fn grew_too_big(e: &(dyn std::error::Error + 'static)) -> bool {
    caused_by::<TooBig>(e)
}

fn caused_by<T: std::error::Error + 'static>(e: &(dyn std::error::Error + 'static)) -> bool {
    let mut at = Some(e);
    while let Some(e) = at {
        if e.is::<T>() {
            return true;
        }
        at = e.source();
    }
    false
}

/// The 408 for it; the connection is closed, the rest of the body is not waited for.
pub fn too_slow() -> Response<Body> {
    refusal(408, "the request took too long")
}

struct Timed {
    inner: Body,
    idle: Duration,
    /// What has come so far.
    got: usize,
    /// Armed while the next piece is awaited.
    wait: Option<Pin<Box<Sleep>>>,
}

impl HttpBody for Timed {
    type Data = Bytes;
    type Error = Box<dyn std::error::Error + Send + Sync>;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        if let Poll::Ready(frame) = Pin::new(&mut self.inner).poll_frame(cx) {
            self.wait = None;
            if let Some(Ok(f)) = &frame {
                self.got += f.data_ref().map_or(0, |d| d.len());
                if self.got > MAX_BODY {
                    return Poll::Ready(Some(Err(Box::new(TooBig))));
                }
            }
            return Poll::Ready(frame.map(|r| r.map_err(Into::into)));
        }
        let idle = self.idle;
        let wait = self
            .wait
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(idle)));
        match wait.as_mut().poll(cx) {
            Poll::Ready(()) => Poll::Ready(Some(Err(Box::new(TimedOut)))),
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

/// The request with its body under the limits: every read of it, here or passing it on.
pub fn timed_body(app: &AppState, req: Request<Body>) -> Request<Body> {
    if req.body().is_end_stream() {
        return req;
    }
    let idle = limit(app, "W1GIV_BODY_IDLE_MS", 60_000);
    req.map(|inner| {
        Body::new(Timed {
            inner,
            idle,
            got: 0,
            wait: None,
        })
    })
}
