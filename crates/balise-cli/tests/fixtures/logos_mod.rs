//! A route that takes files, and the tests that send them.

#[cfg(test)]
mod tests;

use balise::prelude::*;

#[derive(Input)]
struct UploadLogo {
    caption: Option<String>,
    #[input(max_size = "1KB", types("image/png"))]
    logo: File,
    #[input(max_size = "1KB", types("application/pdf", "text/csv"), max_count = 2)]
    documents: Vec<File>,
}

#[derive(Output)]
struct Uploaded {
    caption: Option<String>,
    logo: String,
    documents: Vec<String>,
}

#[post("/logos")]
async fn upload(input: Body<UploadLogo>) -> Uploaded {
    Uploaded {
        caption: input.caption,
        logo: format!("{} {}", input.logo.name(), input.logo.content_type()),
        documents: input
            .documents
            .iter()
            .map(|d| d.content_type().to_string())
            .collect(),
    }
}

