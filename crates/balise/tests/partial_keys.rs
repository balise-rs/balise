//! Keys that hold for some rows only (`#[unique(property, when(is_cover = true))]`), on real
//! databases: SQLite in a temporary file, and PostgreSQL when `BALISE_TEST_POSTGRES` holds the
//! URL of a database the tests may empty (`just test-postgres`). In a test binary of its own:
//! the models of a binary are its tables.

use balise::prelude::*;
use balise::{__private::orm::Engine, __private::orm::test_database};

#[derive(Model, Debug)]
#[model(public)]
pub struct Property {
    pub id: PropertyId,
    pub name: String,
}

#[derive(Model, Debug)]
#[model(public)]
#[unique(property, when(is_cover = true))]
pub struct Photo {
    pub id: PhotoId,
    pub property: BelongsTo<Property>,
    pub is_cover: bool,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Enum)]
pub enum Phase {
    Draft,
    Live,
    Archived,
}

/// A page is unique among the live ones, and a slug among those not deleted.
#[derive(Model, Debug)]
#[model(public)]
#[unique(slug, when(deleted_at = None, phase != Phase::Archived))]
#[unique(title, when(phase = Phase::Live))]
#[index(slug, when(phase = Phase::Draft))]
pub struct Page {
    pub id: PageId,
    pub slug: String,
    pub title: String,
    pub phase: Phase,
    pub deleted_at: Option<DateTime>,
}

#[derive(Model, Debug)]
#[model(public)]
#[unique(label, when(retired != true))]
pub struct Badge {
    pub id: BadgeId,
    pub label: String,
    pub retired: Option<bool>,
}

fn databases(test: &str) -> Vec<(Engine, String)> {
    let path = std::env::temp_dir().join(format!("balise-partial-{test}.sqlite3"));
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

fn photo(property: PropertyId, is_cover: bool, url: &str) -> NewPhoto {
    NewPhoto {
        property: property.into(),
        is_cover,
        url: url.into(),
    }
}

async fn set_cover(db: Db, id: PhotoId, cover: bool) -> Result<Photo, Error> {
    db.transaction(async move |db| {
        let row = Photo::get(db, id).for_update().await?;
        row.update(db, |p| p.is_cover = cover).await
    })
    .await
}

async fn delete_page(db: Db, id: PageId) -> Result<Page, Error> {
    db.transaction(async move |db| {
        let row = Page::get(db, id).for_update().await?;
        row.update(db, |p| p.deleted_at = Some(DateTime::now()))
            .await
    })
    .await
}

fn page(slug: &str, title: &str, phase: Phase) -> NewPage {
    NewPage {
        slug: slug.into(),
        title: title.into(),
        phase,
        deleted_at: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_cover_is_refused_and_a_second_photo_is_not() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("cover") {
        let db = test_database(engine, &url).await.unwrap();
        let mut ids = Vec::new();
        for name in ["House", "Flat"] {
            let created = Property::create(db, NewProperty { name: name.into() })
                .await
                .unwrap();
            ids.push(created.id);
        }
        let cover = Photo::create(db, photo(ids[0], true, "a.jpg"))
            .await
            .unwrap();
        // Photos that are not the cover, and the cover of another property: accepted.
        Photo::create(db, photo(ids[0], false, "b.jpg"))
            .await
            .unwrap();
        Photo::create(db, photo(ids[0], false, "c.jpg"))
            .await
            .unwrap();
        Photo::create(db, photo(ids[1], true, "d.jpg"))
            .await
            .unwrap();

        let error = Photo::create(db, photo(ids[0], true, "e.jpg"))
            .await
            .unwrap_err();
        assert_eq!(
            (error.status(), error.code()),
            (409, "DB0027"),
            "{engine:?}"
        );
        assert_eq!(
            error.message(),
            "A `Photo` with this `property` already exists while `is_cover` is true",
            "{engine:?}"
        );
        let body = String::from_utf8(error.into_response("r", true).body).unwrap();
        assert!(
            body.contains(r#""property":{"code":"DB0027""#),
            "{engine:?}: {body}"
        );
        assert!(
            body.contains(r#""is_cover":{"code":"DB0027""#),
            "{engine:?}: {body}"
        );
        assert!(
            body.contains(r#""params":{"model":"Photo","fields":["property"],"when":"while `is_cover` is true"}"#),
            "{engine:?}: {body}"
        );

        // Making a second photo the cover is the same violation, by an update.
        let other = Photo::create(db, photo(ids[1], false, "f.jpg"))
            .await
            .unwrap();
        let error = set_cover(db, other.id, true).await.unwrap_err();
        assert_eq!(error.code(), "DB0027", "{engine:?}");
        // The cover leaves, another takes its place.
        set_cover(db, cover.id, false).await.unwrap();
        Photo::create(db, photo(ids[0], true, "g.jpg"))
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn conditions_on_none_and_on_variants() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("conditions") {
        let db = test_database(engine, &url).await.unwrap();
        let first = Page::create(db, page("home", "Home", Phase::Draft))
            .await
            .unwrap();
        // The same slug while the first is a draft, not deleted, not archived: refused.
        let error = Page::create(db, page("home", "Other", Phase::Draft))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0027", "{engine:?}");
        assert_eq!(
            error.message(),
            "A `Page` with this `slug` already exists while `deleted_at` is empty and `phase` is not archived",
            "{engine:?}"
        );
        // Archived pages are out of the key.
        Page::create(db, page("home", "Old", Phase::Archived))
            .await
            .unwrap();
        Page::create(db, page("home", "Older", Phase::Archived))
            .await
            .unwrap();
        // The title is unique among the live pages only.
        Page::create(db, page("a", "Shared", Phase::Live))
            .await
            .unwrap();
        Page::create(db, page("b", "Shared", Phase::Draft))
            .await
            .unwrap();
        let error = Page::create(db, page("c", "Shared", Phase::Live))
            .await
            .unwrap_err();
        assert_eq!(
            error.message(),
            "A `Page` with this `title` already exists while `phase` is live",
            "{engine:?}"
        );
        // A deleted page leaves the key.
        delete_page(db, first.id).await.unwrap();
        Page::create(db, page("home", "New", Phase::Draft))
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_difference_on_an_optional_field_keeps_the_rows_where_it_is_empty() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("distinct") {
        let db = test_database(engine, &url).await.unwrap();
        let badge = |retired| NewBadge {
            label: "gold".into(),
            retired,
        };
        Badge::create(db, badge(None)).await.unwrap();
        // `retired != true` holds for an empty `retired`: SQL's `!=` alone would not.
        let error = Badge::create(db, badge(Some(false))).await.unwrap_err();
        assert_eq!(error.code(), "DB0027", "{engine:?}");
        Badge::create(db, badge(Some(true))).await.unwrap();
        Badge::create(db, badge(Some(true))).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_partial_key_is_not_a_key_to_upsert_on() {
    let _one = ONE.lock().await;
    for (engine, url) in databases("upsert") {
        let db = test_database(engine, &url).await.unwrap();
        let house = Property::create(
            db,
            NewProperty {
                name: "House".into(),
            },
        )
        .await
        .unwrap();
        let error = Photo::upsert(db, photo(house.id, true, "a.jpg"), |p| p.property)
            .await
            .unwrap_err();
        assert_eq!(error.code(), "DB0031", "{engine:?}");
    }
}

#[test]
fn the_schema_has_the_partial_keys() {
    use balise_orm::tables;
    let postgres = tables(Engine::Postgres).unwrap();
    let photos = postgres.iter().find(|t| t.name == "photos").unwrap();
    let key = photos
        .indexes
        .iter()
        .find(|i| i.unique)
        .expect("a unique key");
    assert_eq!(key.name, "photos_property_id_when_is_cover_true_key");
    assert_eq!(key.when.as_deref(), Some("is_cover = true"));
    // The foreign key has its own index: a partial key cannot serve it.
    assert!(photos.indexes.iter().any(|i| !i.unique && i.when.is_none()));
    let sqlite = tables(Engine::Sqlite).unwrap();
    let photos = sqlite.iter().find(|t| t.name == "photos").unwrap();
    let key = photos.indexes.iter().find(|i| i.unique).unwrap();
    assert_eq!(key.when.as_deref(), Some("is_cover = 1"));
}
