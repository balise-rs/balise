//! Notes posted to a room, live to those who subscribed to it.

use balise::prelude::*;

#[cfg(test)]
mod tests;

#[derive(Output)]
pub struct Note {
    pub text: String,
}

#[derive(Input)]
pub struct NewNote {
    pub text: String,
}

#[derive(AppError)]
pub enum RoomError {
    #[error(
        status = 403,
        code = "ROOM0001",
        message = "This room is private",
        fix = "Subscribe to another room."
    )]
    Private,
}

/// The notes of a room, as they are posted.
#[channel("/rooms/{room}/notes")]
async fn room_notes(room: Path<String>) -> Result<Channel<Note>> {
    if room == "private" {
        return Err(RoomError::Private.into());
    }
    Ok(Channel::open())
}

#[post("/rooms/{room}/notes")]
async fn post_note(room: Path<String>, input: Body<NewNote>, channels: Channels) -> Result<NoContent> {
    channels.publish(room_notes(room), Note { text: input.text });
    Ok(NoContent)
}

/// Posts a note from a task, after the response.
#[post("/rooms/{room}/later")]
async fn post_later(room: Path<String>) -> Result<NoContent> {
    balise::spawn(async move |channels: Channels| {
        channels.publish(room_notes(room), Note { text: "later".into() });
        Ok(())
    });
    Ok(NoContent)
}

fn line(room: &str) -> Result<String> {
    match room {
        "broken" => Err(RoomError::Private.into()),
        room => Ok(format!("in the {room}")),
    }
}

/// What happens in a room, read for as long as someone watches.
#[channel("/rooms/{room}/feed")]
async fn room_feed(room: Path<String>) -> Result<Channel<Note>> {
    Ok(Channel::fed_by(async move |channels: Channels, mailer: Mailer| {
        mailer
            .send(Mail {
                to: "keeper@example.com".into(),
                subject: "Someone watches".into(),
                text: room.to_string(),
                html: None,
            })
            .await?;
        // Nothing but `?` ends it: no `Ok(())` to write.
        loop {
            let text = line(&room)?;
            channels.publish(room_feed(room.clone()), Note { text });
            balise::sleep(std::time::Duration::from_millis(10)).await;
        }
    }))
}
