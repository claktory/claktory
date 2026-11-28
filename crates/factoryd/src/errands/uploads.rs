//! browser_upload through a button or link that opens a file chooser (as
//! most sites' "Add photo" does now, the file input itself hidden): while
//! the upload runs, and only then, Chrome hands Claktory the chooser
//! instead of showing it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::cdp::Error;
use super::reader::Page;

/// How long after the click the chooser may take to open, a script's own
/// after the click included.
pub(crate) const CHOOSER: Duration = Duration::from_secs(3);

/// The page's file choosers caught, until it's dropped: then they show
/// again (to no one, in Claktory's browser), on every path out.
pub(crate) struct Armed(Arc<Page>);

impl Armed {
    pub(crate) async fn arm(page: Arc<Page>) -> Result<Armed, Error> {
        page.call("Page.setInterceptFileChooserDialog", json!({"enabled": true})).await?;
        Ok(Armed(page))
    }
}

impl Drop for Armed {
    fn drop(&mut self) {
        let page = self.0.clone();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                if let Err(error) = page.call("Page.setInterceptFileChooserDialog", json!({"enabled": false})).await {
                    tracing::warn!(%error, "couldn't stop catching the page's file choosers");
                }
            });
        }
    }
}
