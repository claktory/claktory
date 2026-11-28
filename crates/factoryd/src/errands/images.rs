//! An image on the page, saved as a file the way a person saves it: one of
//! the web is fetched by its address, as browser_download fetches any
//! file; one the page made itself (a blob: of the page's own origin, or a
//! data:image) is saved from the reader's own world by a link that never
//! joins the page's document, so the page can't see or change it.

use serde_json::{Value, json};

use super::Page;

impl Page {
    /// Saves the image `target` of `document` shows: Some(its address) to
    /// fetch, or None once the reader asked Chrome to save it.
    pub(crate) async fn save_image(&self, document: &str, target: &str) -> Result<Option<String>, (String, String)> {
        let place = self.place_of(document, target).await?;
        let image = self.op_at(&place, json!({"op": "image", "target": target})).await?;
        match image["kind"].as_str() {
            Some("web") => match image["src"].as_str() {
                Some(src) => Ok(Some(src.to_owned())),
                None => Err(super::unreadable()),
            },
            Some("made") if place.frame.is_none() => {
                self.op_at(&place, json!({"op": "save", "target": target})).await.map(|_: Value| None)
            }
            Some("made") => Err(("unsupported_target".to_owned(), "an image a frame made can't be saved: see it with browser_screenshot".to_owned())),
            Some("none") => Err(("unsupported_target".to_owned(), "that isn't an image: give an image's ref from browser_read".to_owned())),
            _ => Err(("unsupported_target".to_owned(), "that image can't be saved as a file: see it with browser_screenshot".to_owned())),
        }
    }
}
