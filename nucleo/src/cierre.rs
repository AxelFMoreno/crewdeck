//! Cerrar sin esperas: las conexiones que se quedan abiertas a propósito (avisos en directo y órdenes de los equipos)
//! terminan al detener Crewdeck. Lo demás (subidas, respuestas a medias) sí se deja acabar.
use axum::body::{Body, BodyDataStream, Bytes};
use axum::extract::Request;
use axum::http::header::CONTENT_TYPE;
use axum::middleware::Next;
use axum::response::Response;
use std::future::Future;
use std::pin::Pin;
use std::sync::LazyLock;
use std::task::{Context, Poll};
use tokio::sync::watch;
use tokio_stream::Stream;

static CERRANDO: LazyLock<watch::Sender<bool>> = LazyLock::new(|| watch::channel(false).0);

pub fn empezar() {
    CERRANDO.send_replace(true);
}

/// Termina cuando Crewdeck empieza a cerrarse.
pub async fn esperar() {
    let _ = CERRANDO.subscribe().wait_for(|c| *c).await;
}

struct Hasta<F> {
    cuerpo: BodyDataStream,
    fin: Pin<Box<F>>,
}

impl<F: Future<Output = ()>> Stream for Hasta<F> {
    type Item = Result<Bytes, axum::Error>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.fin.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        Pin::new(&mut self.cuerpo).poll_next(cx)
    }
}

fn cortar(r: Response, fin: impl Future<Output = ()> + Send + 'static) -> Response {
    let en_directo = r.headers().get(CONTENT_TYPE).is_some_and(|v| v.as_bytes().starts_with(b"text/event-stream"));
    if !en_directo {
        return r;
    }
    r.map(|c| Body::from_stream(Hasta { cuerpo: c.into_data_stream(), fin: Box::pin(fin) }))
}

/// Capa de todo el servidor: corta los avisos en directo al cerrar.
pub async fn capa(req: Request, next: Next) -> Response {
    cortar(next.run(req).await, esperar())
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use std::time::Duration;

    fn sin_fin(tipo: &str) -> Response {
        let s = tokio_stream::StreamExt::chain(tokio_stream::once(Ok::<_, std::io::Error>("data: hola\n\n")), tokio_stream::pending());
        Response::builder().header(CONTENT_TYPE, tipo).body(Body::from_stream(s)).unwrap()
    }

    async fn leer(r: Response) -> Option<Bytes> {
        tokio::time::timeout(Duration::from_millis(500), axum::body::to_bytes(r.into_body(), 1000)).await.ok().map(|b| b.unwrap())
    }

    #[tokio::test]
    async fn los_avisos_en_directo_terminan_al_cerrar() {
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let r = cortar(sin_fin("text/event-stream"), async { let _ = rx.await; });
        tokio::spawn(async move { tokio::time::sleep(Duration::from_millis(50)).await; let _ = tx.send(()); });
        assert_eq!(leer(r).await.as_deref(), Some(&b"data: hola\n\n"[..]), "llega lo enviado y acaba");
        assert!(leer(cortar(sin_fin("text/event-stream"), std::future::pending())).await.is_none(), "sin cerrar, sigue abierta");
    }

    #[tokio::test]
    async fn una_descarga_no_se_corta() {
        assert!(leer(cortar(sin_fin("application/octet-stream"), std::future::ready(()))).await.is_none());
    }
}
