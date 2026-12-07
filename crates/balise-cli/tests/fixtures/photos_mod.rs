//! Photos downloaded from a URL, in a request and in a task.

use balise::prelude::*;

#[cfg(test)]
mod tests;

const PHOTO: &str = "https://photos.example.com/house.jpg";
const TYPES: &[&str] = &["image/jpeg", "image/png", "image/webp"];

#[derive(AppError)]
pub enum PhotoError {
    #[error(
        status = 404,
        code = "PHO0001",
        message = "No photo yet",
        fix = "Ask for one first."
    )]
    None,
}

#[balise::state]
fn kept() -> Shared<Vec<StoredFile>> {
    Shared::new(Vec::new())
}

#[get("/photos/now")]
async fn now(http: Http) -> Result<StoredFile> {
    let bytes = http.get(PHOTO).max_size(1024).bytes().await?;
    StoredFile::from_bytes("photos", &bytes, TYPES).await
}

#[post("/photos/later")]
async fn later() -> NoContent {
    balise::spawn(async move |http: Http, kept: State<Shared<Vec<StoredFile>>>| {
        let bytes = http.get(PHOTO).max_size(1024).bytes().await?;
        let photo = StoredFile::from_bytes("photos", &bytes, TYPES).await?;
        kept.write().await.push(photo);
        Ok(())
    });
    NoContent
}

#[get("/photos/last")]
async fn last(kept: State<Shared<Vec<StoredFile>>>) -> Result<StoredFile> {
    let kept = kept.read().await;
    match kept.last() {
        Some(photo) => Ok(photo.clone()),
        None => Err(PhotoError::None.into()),
    }
}
