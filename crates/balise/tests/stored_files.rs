//! Stored files end to end: an upload stored in a model's column, sent back by a route with
//! its type and validator, behind the route's guards, through a connection as a browser
//! reads it; replaced and deleted; missing from the disk; and made by a factory. On SQLite,
//! and on PostgreSQL when `BALISE_TEST_POSTGRES` holds the URL of a database the tests may
//! empty.

use std::net::SocketAddr;
use std::sync::Arc;

use balise::__private::orm::{Engine, test_database};
use balise::__private::routes;
use balise::prelude::*;
use balise_core::config::{Config, Environment};
use balise_core::router::Router;
use balise_engine::Server;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

mod shops {
    use balise::prelude::*;

    #[derive(Model, Debug)]
    #[model(public)]
    pub struct Shop {
        pub id: ShopId,
        pub name: String,
        pub logo: Option<StoredFile>,
    }

    #[derive(Input)]
    struct UploadLogo {
        #[input(max_size = "1KB", types("image/png"))]
        logo: File,
    }

    #[derive(AppError)]
    pub enum AccessError {
        #[error(
            status = 401,
            code = "ACC0001",
            message = "Signed out",
            fix = "Sign in first."
        )]
        SignedOut,
    }

    #[derive(AppError)]
    pub enum ShopError {
        #[error(
            status = 404,
            code = "SHP0001",
            message = "This shop has no logo",
            fix = "Upload one first."
        )]
        NoLogo,
    }

    /// The guard of the module: the file is sent only to who signed in.
    #[balise::guard]
    async fn signed_in(user: balise::__private::SessionUser) -> Result<()> {
        match user.0 {
            Some(_) => Ok(()),
            None => Err(AccessError::SignedOut.into()),
        }
    }

    #[put("/shops/{id}/logo")]
    async fn upload(id: Path<ShopId>, db: Db, input: Body<UploadLogo>) -> Result<NoContent> {
        let shop = Shop::get(db, id).for_update().await?;
        let stored = input.logo.store("shops/logos").await?;
        if let Some(old) = &shop.logo {
            old.delete().await?;
        }
        shop.update(db, |s| s.logo = Some(stored)).await?;
        Ok(NoContent)
    }

    #[delete("/shops/{id}/logo")]
    async fn remove(id: Path<ShopId>, db: Db) -> Result<NoContent> {
        let shop = Shop::get(db, id).for_update().await?;
        if let Some(logo) = &shop.logo {
            logo.delete().await?;
        }
        shop.update(db, |s| s.logo = None).await?;
        Ok(NoContent)
    }

    #[get("/shops/{id}/logo")]
    async fn logo(id: Path<ShopId>, db: Db) -> Result<StoredFile> {
        let shop = Shop::get(db, id).await?;
        shop.logo.ok_or_else(|| ShopError::NoLogo.into())
    }
}

use shops::{NewShop, Shop};

#[post("/sign-in")]
async fn sign_in(sessions: Sessions) -> Result<NoContent> {
    sessions.sign_in(&"ann".to_string()).await?;
    Ok(NoContent)
}

/// A PNG as the route checks it: its signature, then anything.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR one logo";

fn storage() -> std::path::PathBuf {
    std::env::temp_dir().join("balise-stored-file-tests")
}

fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = std::env::temp_dir().join(format!("balise-stored-files-{test}.sqlite3"));
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    let mut targets = vec![(Engine::Sqlite, format!("sqlite://{}", path.display()))];
    match std::env::var("BALISE_TEST_POSTGRES") {
        Ok(url) => targets.push((Engine::Postgres, url)),
        Err(_) => {
            eprintln!("PostgreSQL skipped: set BALISE_TEST_POSTGRES, or run `just test-postgres`")
        }
    }
    targets
}

/// One test at a time: they share the database of `Db`.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn start() -> SocketAddr {
    balise_core::file::set_storage(&storage().display().to_string());
    let config = Config::defaults(Environment::Test);
    let router = Router::build(routes(), &config.api_base()).unwrap();
    let server = Arc::new(Server::new(router, &config));
    let listener = balise_engine::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(balise_engine::serve(
        listener,
        server,
        std::future::pending(),
    ));
    address
}

/// A response as the connection sent it: its status, its headers in lowercase, its body.
struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    fn code(&self) -> String {
        let body = String::from_utf8_lossy(&self.body);
        body.split(r#""code":""#)
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap_or_default()
            .to_string()
    }
}

async fn send(address: SocketAddr, head: &str, headers: &[&str], body: &[u8]) -> Answer {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let mut raw = format!("{head} HTTP/1.1\r\nHost: test\r\nConnection: close\r\n");
    for header in headers {
        raw.push_str(header);
        raw.push_str("\r\n");
    }
    raw.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    stream.write_all(raw.as_bytes()).await.unwrap();
    stream.write_all(body).await.unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.unwrap();
    let split = response
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("a response head");
    let head = String::from_utf8_lossy(&response[..split]).to_string();
    let mut lines = head.lines();
    let status = lines.next().unwrap()[9..12].parse().unwrap();
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    Answer {
        status,
        headers,
        body: response[split + 4..].to_vec(),
    }
}

/// The cookie of a session, as a browser sends it back.
async fn session(address: SocketAddr) -> String {
    let signed = send(address, "POST /api/sign-in", &[], b"").await;
    assert_eq!(signed.status, 204);
    let set = signed.header("set-cookie").expect("a cookie");
    format!("Cookie: {}", set.split(';').next().unwrap())
}

async fn upload(address: SocketAddr, cookie: &str, shop: &Shop, content: &[u8]) -> Answer {
    let mut body = b"--b\r\nContent-Disposition: form-data; name=\"logo\"; filename=\"logo.png\"\r\nContent-Type: image/png\r\n\r\n".to_vec();
    body.extend_from_slice(content);
    body.extend_from_slice(b"\r\n--b--\r\n");
    let head = format!("PUT /api/shops/{}/logo", shop.id);
    let content_type = "Content-Type: multipart/form-data; boundary=b";
    send(address, &head, &[content_type, cookie], &body).await
}

async fn logo(address: SocketAddr, cookie: &str, shop: &Shop, headers: &[&str]) -> Answer {
    let head = format!("GET /api/shops/{}/logo", shop.id);
    let headers: Vec<&str> = headers.iter().copied().chain([cookie]).collect();
    send(address, &head, &headers, b"").await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stored_file_is_sent_by_its_route() {
    let _one = ONE.lock().await;
    let address = start().await;
    for (engine, url) in databases("sent") {
        let db = test_database(engine, &url).await.unwrap();
        let cookie = session(address).await;
        let shop = Shop::create(
            db,
            NewShop {
                name: "Ann's".into(),
                logo: None,
            },
        )
        .await
        .unwrap();
        let none = logo(address, &cookie, &shop, &[]).await;
        assert_eq!((none.status, none.code().as_str()), (404, "SHP0001"));

        assert_eq!(
            upload(address, &cookie, &shop, PNG).await.status,
            204,
            "{engine:?}"
        );
        let stored = Shop::get(db, shop.id).await.unwrap().logo.unwrap();
        assert!(
            stored.path().starts_with("shops/logos/"),
            "{}",
            stored.path()
        );
        assert_eq!(stored.content_type(), "image/png");
        assert_eq!(stored.read().await.unwrap(), PNG);

        let sent = logo(address, &cookie, &shop, &[]).await;
        assert_eq!(sent.status, 200);
        assert_eq!(sent.body, PNG);
        assert_eq!(sent.header("content-type"), Some("image/png"));
        let length = PNG.len().to_string();
        assert_eq!(sent.header("content-length"), Some(length.as_str()));
        assert_eq!(sent.header("cache-control"), Some("private, no-cache"));
        assert_eq!(sent.header("x-content-type-options"), Some("nosniff"));
        let etag = sent.header("etag").unwrap().to_string();
        assert!(etag.starts_with('"') && etag.len() == 34, "{etag}");

        // A browser that has it asks again with its validator.
        let fresh = logo(
            address,
            &cookie,
            &shop,
            &[&format!("If-None-Match: {etag}")],
        )
        .await;
        assert_eq!((fresh.status, fresh.body.len()), (304, 0));
        assert_eq!(fresh.header("etag"), Some(etag.as_str()));

        // The guard of the module runs first.
        let head = format!("GET /api/shops/{}/logo", shop.id);
        let refused = send(address, &head, &[], b"").await;
        assert_eq!((refused.status, refused.code().as_str()), (401, "ACC0001"));

        // Replaced: the old file is deleted, and the validator changes.
        let other = [PNG, b" again"].concat();
        assert_eq!(upload(address, &cookie, &shop, &other).await.status, 204);
        assert!(!storage().join(stored.path()).exists());
        let sent = logo(
            address,
            &cookie,
            &shop,
            &[&format!("If-None-Match: {etag}")],
        )
        .await;
        assert_eq!((sent.status, sent.body), (200, other));

        // Deleted with its row's column.
        let current = Shop::get(db, shop.id).await.unwrap().logo.unwrap();
        let head = format!("DELETE /api/shops/{}/logo", shop.id);
        assert_eq!(send(address, &head, &[&cookie], b"").await.status, 204);
        assert!(!storage().join(current.path()).exists());
        assert!(Shop::get(db, shop.id).await.unwrap().logo.is_none());
        // Deleting a file already gone is no error.
        current.delete().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_missing_from_the_disk_is_an_error_of_the_server() {
    let _one = ONE.lock().await;
    let address = start().await;
    for (engine, url) in databases("missing") {
        let db = test_database(engine, &url).await.unwrap();
        let cookie = session(address).await;
        let shop = Shop::create(
            db,
            NewShop {
                name: "Bob's".into(),
                logo: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(upload(address, &cookie, &shop, PNG).await.status, 204);
        let stored = Shop::get(db, shop.id).await.unwrap().logo.unwrap();
        std::fs::remove_file(storage().join(stored.path())).unwrap();
        let missing = logo(address, &cookie, &shop, &[]).await;
        assert_eq!(
            (missing.status, missing.code().as_str()),
            (500, "FILE0007"),
            "{engine:?}"
        );
        assert_eq!(stored.read().await.unwrap_err().code(), "FILE0007");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_that_was_not_stored_is_not_read_back() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("path") {
        let db = test_database(engine, &url).await.unwrap();
        let shop = Shop::create(
            db,
            NewShop {
                name: "Cid's".into(),
                logo: None,
            },
        )
        .await
        .unwrap();
        // Written by hand, outside the app.
        let sql = "UPDATE shops SET logo = '../../etc/passwd'";
        db.execute(sql, ()).await.unwrap();
        let error = Shop::get(db, shop.id).await.unwrap_err();
        assert_eq!(error.code(), "DB0018", "{engine:?}");
        assert!(
            error.to_string().contains("not the path of a stored file"),
            "{error}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sample_file_is_an_image_a_page_shows() {
    let _one = ONE.lock().await;
    let address = start().await;
    for (engine, url) in databases("fake") {
        let db = test_database(engine, &url).await.unwrap();
        let cookie = session(address).await;
        // A file is added after its row: a factory leaves it empty.
        assert!(Shop::fake().create(db).await.unwrap().logo.is_none());
        let shop = Shop::fake()
            .set(|s| s.logo = Some(StoredFile::sample("logo.png")))
            .create(db)
            .await
            .unwrap();
        let sent = logo(address, &cookie, &shop, &[]).await;
        assert_eq!(sent.status, 200, "{engine:?}");
        assert_eq!(sent.header("content-type"), Some("image/png"));
        assert!(sent.body.starts_with(b"\x89PNG"), "{:?}", sent.body);
    }
}

#[test]
fn a_route_that_sends_a_file_is_described_so() {
    use balise::__private::describe::{self, Type, Types};
    let route = routes().iter().find(|r| r.function == "logo").unwrap();
    let described = describe::route(route, &mut Types::default()).unwrap();
    let answer = &described.answers[0];
    assert_eq!((answer.status, &answer.ty), (200, &Some(Type::StoredFile)));
}
