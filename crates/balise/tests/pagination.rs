//! Pages on real databases: SQLite in a temporary file, and PostgreSQL when
//! `BALISE_TEST_POSTGRES` holds the URL of a database the tests may empty (`just
//! test-postgres`). In a test binary of its own: the models of a binary are its tables.

use balise::__private::Output;
use balise::__private::orm::{Engine, test_database};
use balise::prelude::*;

#[derive(Model, Debug)]
#[model(public)]
pub struct Author {
    pub id: AuthorId,
    pub name: String,
}

#[derive(Model, Debug)]
#[model(public)]
pub struct Item {
    pub id: ItemId,
    pub author: BelongsTo<Author>,
    pub rank: Option<i64>,
    pub kind: String,
}

/// The databases to run on: a fresh SQLite file, and PostgreSQL when given. `Db` is the one
/// last opened, so each is opened when its turn comes.
fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = std::env::temp_dir().join(format!("balise-pagination-{test}.sqlite3"));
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

/// Two authors and 11 items: ranks with repeats and empty ones, two kinds.
async fn fill(db: Db) -> Vec<AuthorId> {
    let authors = Author::create_many(
        db,
        ["Ann", "Ben"].map(|name| NewAuthor { name: name.into() }),
    )
    .await
    .unwrap();
    let ranks = [
        Some(3),
        None,
        Some(1),
        Some(3),
        None,
        Some(7),
        Some(1),
        Some(5),
        None,
        Some(3),
        Some(2),
    ];
    let items = ranks.iter().enumerate().map(|(i, rank)| NewItem {
        author: authors[i % 2].id.into(),
        rank: *rank,
        kind: if i % 3 == 0 { "book" } else { "disc" }.into(),
    });
    Item::create_many(db, items).await.unwrap();
    authors.iter().map(|a| a.id).collect()
}

fn params(query: &str) -> PageParams {
    PageParams::from_query(query).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn cursors_go_forwards_and_backwards() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("cursors") {
        let db = test_database(engine, &url).await.unwrap();
        fill(db).await;
        let query = || Item::query().order_by(|i| i.rank.desc());
        let ids = |page: &Page<Item>| page.items.iter().map(|i| i.id).collect::<Vec<_>>();

        // Forwards to the end.
        let mut pages = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let asked = match &cursor {
                Some(cursor) => format!("per_page=3&cursor={cursor}"),
                None => "per_page=3".to_string(),
            };
            let page = query().page(db, params(&asked)).await.unwrap();
            assert_eq!(page.prev_cursor.is_some(), cursor.is_some(), "{engine:?}");
            assert_eq!(page.has_more, page.next_cursor.is_some());
            cursor = page.next_cursor.clone();
            pages.push(page);
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(pages.len(), 4);
        let ranks: Vec<Option<i64>> = pages
            .iter()
            .flat_map(|p| p.items.iter().map(|i| i.rank))
            .collect();
        let mut sorted = ranks.clone();
        sorted.sort_by(|a, b| match (a, b) {
            (Some(a), Some(b)) => b.cmp(a),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        });
        assert_eq!(ranks, sorted, "{engine:?}: empty ranks last");

        // Backwards from the last page: the same pages, in reverse.
        let mut cursor = pages[3].prev_cursor.clone();
        for expected in pages[..3].iter().rev() {
            let asked = format!("per_page=3&cursor={}", cursor.unwrap());
            let page = query().page(db, params(&asked)).await.unwrap();
            assert_eq!(ids(&page), ids(expected), "{engine:?}");
            assert!(page.has_more && page.next_cursor.is_some());
            cursor = page.prev_cursor;
        }
        assert!(cursor.is_none(), "the first page has none before it");

        // A count of the whole list, on request.
        let page = query()
            .filter(|i| i.kind.eq("disc"))
            .page(db, params("per_page=3"))
            .with_total()
            .await
            .unwrap();
        assert_eq!(page.total, Some(7), "{engine:?}");
        assert!(!page.total_estimated);
        // An estimate on PostgreSQL, read from its plan without counting; SQLite counts.
        let page = query()
            .filter(|i| i.kind.eq("disc"))
            .page(db, params("per_page=3"))
            .with_estimated_total()
            .await
            .unwrap();
        match engine {
            Engine::Postgres => assert!(page.total_estimated && page.total.is_some()),
            Engine::Sqlite => assert_eq!((page.total, page.total_estimated), (Some(7), false)),
        }
        let mut json = String::new();
        let first = pages.remove(0).map(|i| i.kind);
        first.write_json(&mut json);
        assert!(
            json.ends_with(
                r#""prev_cursor":null,"has_more":true,"total":null,"total_estimated":false}"#
            ),
            "{json}"
        );

        // A numbered page of a list paged with a cursor, and a cursor of the other order.
        let error = query().page(db, params("page=2")).await.unwrap_err();
        assert_eq!(error.status(), 422);
        assert_eq!(error.message(), "Invalid fields: page");
        let other = format!("cursor={}", first.next_cursor.as_deref().unwrap());
        let error = Item::query().page(db, params(&other)).await.unwrap_err();
        assert_eq!(error.status(), 422);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn numbered_pages_count_the_list() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("numbered") {
        let db = test_database(engine, &url).await.unwrap();
        fill(db).await;
        let numbered = |asked: &'static str| {
            Item::query()
                .filter(|i| i.kind.eq("disc"))
                .order_by(|i| i.rank.asc())
                .page_numbered(db, params(asked))
        };
        let first = numbered("per_page=3").await.unwrap();
        assert_eq!(
            (first.page, first.per_page, first.total, first.total_pages),
            (1, 3, 7, 3),
            "{engine:?}"
        );
        assert_eq!(
            first.items.iter().map(|i| i.rank).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(5)]
        );
        let last = numbered("per_page=3&page=3").await.unwrap();
        assert_eq!(last.items.len(), 1);
        let beyond = numbered("per_page=3&page=9").await.unwrap();
        assert!(beyond.items.is_empty());
        assert_eq!(beyond.total, 7);

        let mut json = String::new();
        first.map(|i| i.kind).write_json(&mut json);
        assert!(
            json.ends_with(r#""page":1,"per_page":3,"total":7,"total_pages":3}"#),
            "{json}"
        );
        let error = numbered("cursor=abc").await.unwrap_err();
        assert_eq!(
            (error.status(), error.message()),
            (422, "Invalid fields: cursor")
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_goes_with_a_page_is_read_by_its_ids() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("ids") {
        let db = test_database(engine, &url).await.unwrap();
        let authors = fill(db).await;
        let page = Author::query()
            .order_by(|a| a.name.asc())
            .page(db, params("per_page=10"))
            .await
            .unwrap();
        assert_eq!(page.ids(), authors);
        let mut items = Item::query()
            .filter(|i| i.author.is_in(page.ids()))
            .unbounded("the items of one page of authors")
            .all(db)
            .await
            .unwrap()
            .group_by(|i| i.author.id());
        let counts = page.map(|author| (author.name, items.take(author.id).len()));
        assert_eq!(
            counts.items,
            [("Ann".to_string(), 6), ("Ben".to_string(), 5)],
            "{engine:?}"
        );
    }
}
