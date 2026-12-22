use balise::prelude::*;
use balise::test::*;

use super::{NewNote, Note};

#[balise::test]
async fn a_note_reaches_the_subscribers_of_its_room(app: TestApp) -> Result<()> {
    let mut kitchen = app.subscribe("/rooms/kitchen/notes").await;
    kitchen.assert_status(200);
    let note = NewNote { text: "hello".into() };
    app.post("/rooms/kitchen/notes").body(note).send().await.assert_status(204);
    let note: Note = kitchen.next().await.expect("a note").json();
    assert_eq!(note.text, "hello");

    let elsewhere = NewNote { text: "not here".into() };
    app.post("/rooms/garden/notes").body(elsewhere).send().await.assert_status(204);
    assert!(kitchen.next().await.is_none());

    app.post("/rooms/kitchen/later").send().await.assert_status(204);
    let later: Note = kitchen.next().await.expect("the task's note").json();
    assert_eq!(later.text, "later");
    Ok(())
}

#[balise::test]
async fn a_private_room_refuses_its_subscribers(app: TestApp) -> Result<()> {
    app.subscribe("/rooms/private/notes").await.assert_status(403);
    Ok(())
}

#[balise::test]
async fn a_source_starts_and_stops_with_its_subscribers(app: TestApp) -> Result<()> {
    assert!(app.sources().is_empty());
    let mut one = app.subscribe("/rooms/kitchen/feed").await;
    let two = app.subscribe("/rooms/kitchen/feed").await;
    assert_eq!(app.sources(), ["/rooms/kitchen/feed"]);
    let note: Note = one.next().await.expect("a note").json();
    assert_eq!(note.text, "in the kitchen");
    assert_eq!(app.mails().await.len(), 1);
    two.close().await;
    assert_eq!(app.sources(), ["/rooms/kitchen/feed"]);
    one.close().await;
    assert!(app.sources().is_empty());
    Ok(())
}

#[balise::test]
async fn a_source_that_fails_says_why(app: TestApp) -> Result<()> {
    let mut live = app.subscribe("/rooms/broken/feed").await;
    live.assert_status(200);
    let error = live.error().await;
    assert_eq!(error.code(), "ROOM0001");
    assert!(app.sources().is_empty());
    Ok(())
}
