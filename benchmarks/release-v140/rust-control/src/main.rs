use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Method, Request, Response, StatusCode, body::Incoming, server::conn::http1, service::service_fn};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use std::{convert::Infallible, error::Error, sync::{Arc, Mutex}, time::Duration};
use tokio::{net::TcpListener, signal::unix::{SignalKind, signal}, sync::Semaphore, task::{JoinHandle, JoinSet}};
use tokio_postgres::{Client, NoTls, types::ToSql};

type Fallible<T> = Result<T, Box<dyn Error + Send + Sync>>;
type Reply = Response<Full<Bytes>>;

const DSN: &str = "postgresql://postgres@127.0.0.1/postgres?sslmode=disable";
const SELECT: &str = "SELECT name, email FROM users WHERE email = $1";
const INSERT: &str = "INSERT INTO users (name, email) VALUES ($1, $2)";
const CAPACITY: usize = 10;

struct Session {
    client: Client,
    driver: JoinHandle<()>,
}

impl Session {
    async fn connect() -> Fallible<Self> {
        let (client, connection) = tokio_postgres::connect(DSN, NoTls).await?;
        let driver = tokio::spawn(async move { let _result = connection.await; });
        Ok(Self { client, driver })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.driver.abort();
    }
}

struct Pool {
    idle: Mutex<Vec<Session>>,
    capacity: Semaphore,
}

impl Pool {
    async fn run(&self, work: Operation) -> Fallible<Option<User>> {
        let _permit = self.capacity.acquire().await?;
        let previous = self.idle.lock().unwrap().pop();
        let session = match previous {
            Some(session) if !session.client.is_closed() => session,
            _ => Session::connect().await?,
        };
        let result = tokio::time::timeout(Duration::from_secs(10), work.run(&session.client)).await;
        // Complete the same server-side reset before another request can
        // lease this session. Retire sessions after interrupted operations.
        if result.is_ok() {
            tokio::time::timeout(Duration::from_secs(1), session.client.batch_execute("DISCARD ALL")).await??;
            self.idle.lock().unwrap().push(session);
        }
        result?
    }
}

#[derive(Deserialize, Serialize)]
struct User {
    name: String,
    email: String,
}

enum Operation {
    Read(String),
    Write(User),
}

impl Operation {
    async fn run(self, client: &Client) -> Fallible<Option<User>> {
        match self {
            Self::Read(email) => {
                let query = client.prepare(SELECT).await?;
                let values: &[&(dyn ToSql + Sync)] = &[&email];
                let rows = client.query(&query, values).await?;
                Ok(rows.first().map(|row| User { name: row.get("name"), email: row.get("email") }))
            }
            Self::Write(user) => {
                let query = client.prepare(INSERT).await?;
                client.execute(&query, &[&user.name, &user.email]).await?;
                Ok(None)
            }
        }
    }
}

fn reply(status: StatusCode, value: impl Serialize) -> Reply {
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(serde_json::to_vec(&value).unwrap())))
        .unwrap()
}

async fn handle(request: Request<Incoming>, pool: Arc<Pool>) -> Result<Reply, Infallible> {
    let operation = match (request.method(), request.uri().path()) {
        (&Method::POST, "/users/") => {
            let body = Limited::new(request.into_body(), 1024 * 1024).collect().await;
            let user = body.ok().and_then(|body| serde_json::from_slice(&body.to_bytes()).ok());
            match user {
                Some(user) => Operation::Write(user),
                None => return Ok(reply(StatusCode::UNPROCESSABLE_ENTITY, "invalid request")),
            }
        }
        (&Method::GET, path) if path.starts_with("/users/") => {
            Operation::Read(path["/users/".len()..].into())
        }
        _ => return Ok(reply(StatusCode::NOT_FOUND, "not found")),
    };
    let result = tokio::time::timeout(Duration::from_secs(10), pool.run(operation)).await;
    Ok(match result {
        Ok(Ok(value)) => reply(StatusCode::OK, value),
        _ => reply(StatusCode::INTERNAL_SERVER_ERROR, "database operation failed"),
    })
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Fallible<()> {
    let address = std::env::args().nth(1).ok_or("missing local listen address")?;
    let initial = Session::connect().await?;
    let pool = Arc::new(Pool { idle: Mutex::new(vec![initial]), capacity: Semaphore::new(CAPACITY) });
    let listener = TcpListener::bind(address).await?;
    let mut shutdown = signal(SignalKind::terminate())?;
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            _ = shutdown.recv() => break,
            Ok((stream, _)) = listener.accept() => {
                stream.set_nodelay(true)?;
                let pool = pool.clone();
                tasks.spawn(async move {
                    let _result = http1::Builder::new().serve_connection(
                        TokioIo::new(stream), service_fn(move |request| handle(request, pool.clone()))
                    ).await;
                });
            }
            Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
        }
    }
    drop(listener);
    while tasks.join_next().await.is_some() {}
    Ok(())
}
